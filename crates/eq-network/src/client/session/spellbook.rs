//! The spellbook and the memorized spells: scribing scrolls, memorizing and
//! forgetting spells, and deleting or swapping book entries.
//!
//! Scribing and memorizing sit the player and wait first, as the game
//! requires, and anything that disturbs the player meanwhile cancels them. A
//! waiting request is checked again against the book and cursor when it goes
//! out, and each submitted change holds the book until it is answered or its
//! time runs out.
mod consumption;
mod edits;
mod meditation;

use super::{
    actions::Resource,
    feature::{Feature, Handled, NotDone, Out, Refused, World},
    waiting::Waiting,
    ClientCommand, ClientEvent,
};
use anyhow::{Context, Result};
use consumption::ScribeConsumption;
use edits::Edit;
use eq_network_game::command::PostureCommand;
use eq_network_game::inventory::InventoryCommand;
use eq_network_game::spells::CastCommand;
use eq_network_game::{
    command::Posture,
    inventory::{Inventory, InventoryUpdate},
    message::Message,
    request::Request,
    spells::{
        self, BookActionStatus, MemorizationCountdown, MemorizationInputs, MemorizationProgress,
        SpellBook, SpellUpdate, SpellbookAction, SpellbookAnswer, SpellbookOptions,
    },
    world::{PostureState, WorldEvent},
};
use eq_network_game::{spells::CastAnswer, stamp::Admitted, waits::WaitedRequest};
use eq_network_game::{spells::SpellbookCommand, stamp::Stamp, stamp::Stamped};
use std::time::{Duration, Instant};

/// How long the player sits before a memorization goes out, and a scribe on
/// a session whose program's scribe wait isn't read; not yet measured
/// against a live client.
const SITTING: Duration = Duration::from_secs(5);

/// Titanium's scribe gauge (0x55721c's worker, read R49-34 b): it starts at
/// 92 and loses 3 at each draw of the gauge more than 1 ms after the last,
/// so the scribe goes out at the 31st draw, the first to take it to 0 or
/// below ([I]: the end test as read, ≤ 0).
const SCRIBE_GAUGE: u32 = 92;
const SCRIBE_STEP: u32 = 3;
/// [I] The draws at 60 a second, the frame clock the program's frame pacing
/// keeps (reviewer Q1: a 60-step clock, not this host's frame rate).
const SCRIBE_DRAWS_PER_SECOND: u32 = 60;

/// Titanium's scribe wait: 31 draws at 60 a second, about 0.52 s.
fn titanium_scribe_wait() -> Duration {
    Duration::from_secs(u64::from(SCRIBE_GAUGE.div_ceil(SCRIBE_STEP))) / SCRIBE_DRAWS_PER_SECOND
}

/// What a scribe or memorization will ask for once the player has sat.
enum BookIntent {
    Memorize {
        gem: u8,
        spell_id: u32,
    },
    Scribe {
        revision: u64,
        slot: u16,
        spell_id: u32,
    },
}

impl BookIntent {
    fn action(&self) -> SpellbookAction {
        match self {
            Self::Memorize { .. } => SpellbookAction::Memorize,
            Self::Scribe { .. } => SpellbookAction::Scribe,
        }
    }
}

/// A scribe or memorization waiting for the player to sit.
struct PendingBookAction {
    started: Instant,
    requested: Instant,
    intent: BookIntent,
    requires_sitting: bool,
    delay: Duration,
    memorization: Option<MemorizationCountdown>,
}

impl PendingBookAction {
    /// Whether the player has sat long enough.
    fn ready(&self, now: Instant) -> bool {
        if let Some(countdown) = &self.memorization {
            return countdown.ready();
        }
        now.checked_duration_since(self.started)
            .is_some_and(|elapsed| elapsed >= self.delay)
    }

    fn progress(&self) -> Option<MemorizationProgress> {
        let BookIntent::Memorize { gem, spell_id } = self.intent else {
            return None;
        };
        Some(self.memorization.as_ref()?.progress(gem, spell_id))
    }

    /// The request, checked against the book and cursor as they are now
    /// rather than as they were when the player asked.
    fn request(&self, book: &SpellBook, inventory: &Inventory) -> Result<Request> {
        Ok(match self.intent {
            BookIntent::Memorize { gem, spell_id } => {
                book.check_memorize(gem, spell_id)?;
                Request::Memorize { gem, spell_id }
            }
            BookIntent::Scribe {
                revision,
                slot,
                spell_id,
            } => {
                book.check_scribe(inventory, revision, slot, spell_id)?;
                Request::Scribe { slot, spell_id }
            }
        })
    }
}

/// A book entry deleted, or two swapped, checked against the book as it is.
fn edit_request(
    command: &ClientCommand,
    book: Option<&SpellBook>,
    busy: bool,
) -> Result<Request, Refused> {
    Refused::unless(!busy, "book edit is busy")?;
    let book = book.ok_or("spellbook unavailable")?;
    Ok(match *command {
        ClientCommand::Spellbook(Stamped {
            command: SpellbookCommand::Delete { slot, spell_id, .. },
            ..
        }) => {
            book.check_delete(slot, spell_id)
                .map_err(Refused::by_rule)?;
            Request::DeleteSpell { slot }
        }
        ClientCommand::Spellbook(Stamped {
            command:
                SpellbookCommand::Swap {
                    from,
                    to,
                    from_spell,
                    to_spell,
                    ..
                },
            ..
        }) => {
            book.check_swap(from, to, from_spell, to_spell)
                .map_err(Refused::by_rule)?;
            Request::SwapSpells { from, to }
        }
        _ => return Err(Refused::because("not a spellbook edit")),
    })
}

/// Tells the host how a spellbook change stands.
fn report(status: BookActionStatus, out: &mut Out<'_, '_>) -> Result<()> {
    out.log
        .send(ClientEvent::World(WorldEvent::BookAction(status)))
}

/// The player's spellbook and the changes to it in flight.
pub(super) struct Spellbook {
    /// What the server type lets the player do to the book's entries, as
    /// checked on that kind of server.
    edits: Edits,
    meditation: Option<meditation::Meditation>,
    options_at: Option<(Stamp, u64, SpellbookOptions)>,
    /// The book as the server last described it.
    book: Option<SpellBook>,
    /// A scribe or memorization waiting for the player to sit.
    pending: Option<PendingBookAction>,
    /// The change waiting for the server's answer: one at a time, since it
    /// holds the book.
    answers: Waiting<Edit>,
    /// A scribe whose scroll the server takes from the cursor.
    consumption: ScribeConsumption,
}

/// Only this feature installs the admission's preparation policy.
pub(super) struct Owner;

/// What a server type lets the player do to the spellbook's entries
/// besides scribing them: each only once it has been checked on that kind
/// of server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Edits {
    /// Deleting a spell from the book.
    pub(super) deleting: bool,
    /// Moving a spell to another place in the book.
    pub(super) moving: bool,
}

impl Spellbook {
    pub(super) fn new(edits: Edits) -> Self {
        Self {
            edits,
            meditation: None,
            options_at: None,
            book: None,
            pending: None,
            answers: Waiting::new(WaitedRequest::SpellbookEdit),
            consumption: ScribeConsumption::default(),
        }
    }

    pub(super) fn report_meditation(&mut self, last: std::rc::Rc<std::cell::Cell<bool>>) {
        self.meditation = Some(meditation::Meditation::new(last));
    }

    /// Install one ordered, admission-scoped choice before acknowledging it.
    fn set_options(
        &mut self,
        stamp: Stamp,
        request_id: u64,
        options: SpellbookOptions,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        Refused::unless(
            stamp.session_id == world.session_id(),
            "That was meant for an earlier zone visit",
        )?;
        if let Some((last, id, installed)) = self.options_at {
            let duplicate = stamp == last && request_id == id && options == installed;
            Refused::unless(
                duplicate || (stamp.created >= last.created && request_id > id),
                "A newer spellbook option request was already applied",
            )?;
        }
        if *world.book_options != options {
            self.cancel("Spellbook preparation option changed", out)?;
            *world.book_options.write(&Owner) = options;
        }
        self.options_at = Some((stamp, request_id, options));
        out.log
            .send(ClientEvent::World(WorldEvent::SpellbookAnswer(Admitted {
                session_id: world.session_id(),
                event: SpellbookAnswer::OptionsApplied {
                    request_id,
                    options: *world.book_options,
                },
            })))?;
        Ok(())
    }

    /// Sits the player to scribe or memorize, once the request holds against
    /// the book (and, for a scroll, the cursor) as they are now.
    fn prepare(
        &mut self,
        intent: BookIntent,
        requested: Instant,
        inputs: Option<MemorizationInputs>,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let (unavailable, starting, refused) = match intent {
            BookIntent::Memorize { .. } => (
                "memorization is unavailable",
                "Memorizing spell",
                "memorization",
            ),
            BookIntent::Scribe { .. } => ("scribing is unavailable", "Scribing scroll", "scribing"),
        };
        let requires_sitting = intent.action().requires_sitting(*world.book_options);
        let fast = !requires_sitting;
        // Titanium's scribe gauge; the Mac-era and RoF2 programs' scribe
        // waits aren't read, so they keep this library's.
        let gauge = match out.wire.dialect() {
            eq_network_game::GameDialect::Titanium => true,
            eq_network_game::GameDialect::EqMac | eq_network_game::GameDialect::Rof2 => false,
        };
        let delay = match intent {
            _ if fast => Duration::ZERO,
            BookIntent::Scribe { .. } if gauge => titanium_scribe_wait(),
            BookIntent::Scribe { .. } | BookIntent::Memorize { .. } => SITTING,
        };
        let started = out.now;
        let memorization = inputs
            .filter(|_| !fast && matches!(intent, BookIntent::Memorize { .. }))
            .and_then(|inputs| {
                let player = world.player.as_ref()?;
                Some(MemorizationCountdown::new(
                    gauge,
                    inputs,
                    player.class,
                    player.level,
                    player
                        .skills
                        .as_ref()
                        .and_then(|skills| skills.get(31))
                        .copied(),
                    started,
                ))
            });
        let pending = PendingBookAction {
            started,
            requested,
            intent,
            requires_sitting,
            delay,
            memorization,
        };
        let checked = self
            .book
            .as_ref()
            .filter(|_| self.pending.is_none())
            .context(unavailable)
            .and_then(|book| pending.request(book, &world.inventory));
        if let Err(error) = checked {
            report(BookActionStatus::Rejected(error.to_string()), out)?;
            return out.log.diagnostic(format!("Rejected {refused}: {error}"));
        }
        let Some(spawn_id) = world.player.as_ref().map(|player| player.spawn_id) else {
            return Ok(());
        };
        if pending.requires_sitting {
            world.posture.set(spawn_id, Posture::Sitting, out)?;
        }
        self.pending = Some(pending);
        report(BookActionStatus::Preparing, out)?;
        if let Some(progress) = self.pending.as_ref().and_then(PendingBookAction::progress) {
            out.log
                .send(ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                    session_id: world.session_id(),
                    event: CastAnswer::Memorization {
                        progress: Some(progress),
                    },
                })))?;
        }
        if fast {
            self.submit(out.now, world, out)
        } else if self.titanium_memorizing(out.wire.dialect()) {
            out.log.diagnostic(starting.into())
        } else {
            out.log
                .diagnostic(format!("{starting}; movement or posture changes cancel it"))
        }
    }

    /// One normal host update. Idle polling does nothing and emits no traffic;
    /// readiness and the displayed gauge come from this same countdown.
    fn poll(&mut self, now: Instant, world: &World, out: &mut Out<'_, '_>) -> Result<()> {
        let changed = self.pending.as_mut().is_some_and(|pending| {
            pending.memorization.as_mut().is_some_and(|countdown| {
                if let Some(player) = world.player.as_ref() {
                    countdown.update_character(
                        player.class,
                        player.level,
                        player
                            .skills
                            .as_ref()
                            .and_then(|skills| skills.get(31))
                            .copied(),
                    );
                }
                countdown.poll(now)
            })
        });
        if changed {
            if let Some(progress) = self.pending.as_ref().and_then(PendingBookAction::progress) {
                out.log
                    .send(ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                        session_id: world.session_id(),
                        event: CastAnswer::Memorization {
                            progress: Some(progress),
                        },
                    })))?;
            }
        }
        self.submit(now, world, out)
    }

    /// Deletes or swaps book entries at once.
    fn edit(&mut self, command: &ClientCommand, world: &World, out: &mut Out<'_, '_>) -> Handled {
        let checked = edit_request(command, self.book.as_ref(), self.pending.is_some());
        let status = match checked.and_then(|request| {
            let edit = Edit::command(command).ok_or("not a spellbook edit")?;
            Ok((edit, request))
        }) {
            Ok((edit, request)) => {
                self.answers.ask(edit, &request, world.session_id(), out)?;
                BookActionStatus::AwaitingReply
            }
            Err(refused) => BookActionStatus::Rejected(refused.reason().to_owned()),
        };
        Ok(report(status, out)?)
    }

    /// Requests a gem clear and holds the book until the matching update.
    fn forget(&mut self, command: &ClientCommand, world: &World, out: &mut Out<'_, '_>) -> Handled {
        let ClientCommand::Spellbook(Stamped {
            command: SpellbookCommand::Forget { gem, spell_id, .. },
            ..
        }) = *command
        else {
            return Ok(());
        };
        let checked = world
            .player
            .as_ref()
            .context("forget request is unavailable")
            .and_then(|player| spells::check_forget(&player.memorized_spells, gem, spell_id));
        match checked {
            Ok(()) => {
                self.answers.ask(
                    Edit::Forget(gem, spell_id),
                    &Request::Forget { gem, spell_id },
                    world.session_id(),
                    out,
                )?;
                Ok(report(BookActionStatus::Submitted, out)?)
            }
            Err(error) => {
                report(BookActionStatus::Rejected(error.to_string()), out)?;
                Ok(out
                    .log
                    .diagnostic(format!("Rejected forgetting spell: {error}"))?)
            }
        }
    }

    /// Sends the scribe or memorization the player has sat long enough for.
    fn submit(&mut self, now: Instant, world: &World, out: &mut Out<'_, '_>) -> Result<()> {
        if self
            .pending
            .as_ref()
            .is_some_and(|pending| world.control.input_refusal(pending.started).is_some())
        {
            return self.cancel("Stun state changed during preparation", out);
        }
        let Some(pending) = self.pending.take_if(|pending| pending.ready(now)) else {
            return Ok(());
        };
        let request = self
            .book
            .as_ref()
            .context("spellbook unavailable")
            .and_then(|book| pending.request(book, &world.inventory));
        match request {
            Ok(request) => {
                let edit = Edit::prepared(&pending.intent);
                self.answers
                    .ask(edit, &request, world.session_id(), out)
                    .map_err(NotDone::ends_session)?;
                self.consumption.sent(&pending.intent);
                report(BookActionStatus::AwaitingReply, out)
            }
            Err(error) => {
                report(BookActionStatus::Cancelled(error.to_string()), out)?;
                out.log
                    .diagnostic(format!("Cancelled spellbook action: {error}"))
            }
        }
    }

    /// Follows the server's changes to the book and gems, settling the
    /// matching operation. Titanium continues an open book's memorization
    /// when another spell begins (0x4ecb56 -> 0x411f3d).
    fn spell(
        &mut self,
        update: &SpellUpdate,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        // An answer after the limit is still the server's word on the book
        // and the scroll, but the host has been told how that edit ended.
        let answer = self
            .answers
            .answered(|edit| edit.settled_by(update))
            .filter(|answered| answered.in_time)
            .map(|_| edits::outcome(update));
        self.consumption
            .observe(update, answer == Some(BookActionStatus::Confirmed), out.now);
        // The character feature keeps the gems on the player's record.
        if let Some(book) = self.book.as_mut() {
            book.apply(update);
        }
        if let Some(status) = answer {
            report(status, out)?;
        }
        if matches!(update, SpellUpdate::Began { caster_id, .. } if world.is_player(*caster_id))
            && !self.titanium_memorizing(out.wire.dialect())
        {
            self.cancel("Casting started", out)?;
        }
        Ok(())
    }

    /// Ends the scribe or memorization the server refused for the player's
    /// level, releasing the book and the cursor: the server answers with only
    /// the refusal line, before it touches either.
    /// The status carries the server's own line, by its string and
    /// arguments, rather than words of ours; the host shows the line itself.
    fn refused(&mut self, arguments: &[String], out: &mut Out<'_, '_>) -> Result<()> {
        let refused = self.answers.answered(|edit| edit.needs_level());
        if !refused.is_some_and(|refused| refused.in_time) {
            return Ok(());
        }
        self.consumption.refused();
        let reason = format!(
            "server line {} ({})",
            spells::LEVEL_REFUSAL,
            arguments.join(", ")
        );
        out.log
            .diagnostic(format!("Spellbook change refused: {reason}"))?;
        report(BookActionStatus::Rejected(reason), out)
    }

    /// Drops a scribe or memorization still waiting to go out, telling the
    /// host why.
    fn cancel(&mut self, reason: &str, out: &mut Out<'_, '_>) -> Result<()> {
        if self.pending.take().is_none() {
            return Ok(());
        }
        report(BookActionStatus::Cancelled(reason.into()), out)
    }

    fn titanium_memorizing(&self, dialect: eq_network_game::GameDialect) -> bool {
        match dialect {
            eq_network_game::GameDialect::Titanium => {
                self.pending.as_ref().is_some_and(|pending| {
                    pending.memorization.is_some()
                        && matches!(pending.intent, BookIntent::Memorize { .. })
                })
            }
            eq_network_game::GameDialect::EqMac | eq_network_game::GameDialect::Rof2 => false,
        }
    }

    /// A close applies to preparation requested by the time of the input.
    /// Keep any submitted edit's reply custody.
    fn close(&mut self, created: Instant, out: &mut Out<'_, '_>) -> Result<()> {
        if self.titanium_memorizing(out.wire.dialect())
            && self
                .pending
                .as_ref()
                .is_some_and(|pending| pending.requested <= created)
        {
            self.cancel("Spellbook closed", out)?;
        }
        Ok(())
    }
}

impl Feature for Spellbook {
    fn capabilities(&self) -> Vec<crate::world::Capability> {
        use crate::world::Capability;
        let mut offered = vec![Capability::Spellbook];
        if self.meditation.is_some() {
            offered.push(Capability::Meditation);
        }
        if self.edits.deleting {
            offered.push(Capability::DeletingSpells);
        }
        if self.edits.moving {
            offered.push(Capability::MovingSpells);
        }
        offered
    }

    fn hears(&self, message: &Message, world: &World) -> bool {
        match message {
            Message::Event(WorldEvent::SpellBook(_)) => true,
            Message::BookLevelRefused { .. } => world.ready(),
            _ => false,
        }
    }

    /// The book arrives with the player's profile, before the zone admits them.
    fn admit(&mut self, message: &Message, _world: &mut World, _now: Instant) -> Result<()> {
        if let Message::Event(WorldEvent::SpellBook(book)) = message {
            self.book = Some(book.clone());
        }
        Ok(())
    }

    fn admitted(&mut self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        if let Some(meditation) = &mut self.meditation {
            meditation.stop(world, out)?;
        }
        match &self.book {
            Some(book) => out
                .log
                .send(ClientEvent::World(WorldEvent::SpellBook(book.clone()))),
            None => Ok(()),
        }
    }

    /// A scroll being scribed holds the inventory, since the server takes it
    /// from the cursor when it answers; any change in flight holds the book.
    fn holds(&self, _world: &World, now: Instant) -> Vec<(Resource, &'static str)> {
        let mut held = Vec::new();
        let awaiting_cursor = self.consumption.awaiting_cursor(now);
        let scribing = self.answers.active().any(|edit| edit.scribes())
            || awaiting_cursor
            || self.consumption.unconfirmed()
            || self
                .pending
                .as_ref()
                .is_some_and(|pending| matches!(pending.intent, BookIntent::Scribe { .. }));
        if scribing {
            // Moving items meanwhile desynchronized P99's inventory and
            // logged the character out.
            held.push((Resource::Inventory, "Wait for scribing to finish"));
        }
        if awaiting_cursor || self.pending.is_some() || self.answers.is_active() {
            held.push((Resource::Spellbook, "Wait for the current spellbook change"));
        }
        held
    }

    /// A normal Titanium gem cast and its stand are independent of ongoing
    /// memorization. Keep the other preparation interruption rules.
    fn notice(
        &mut self,
        command: &ClientCommand,
        _: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let cancel = match command {
            // Among the steps only one the player asked for, which stands
            // them; what else moves them leaves them seated.
            ClientCommand::Step(step) => step.command.asked(),
            ClientCommand::Casting(Stamped {
                command: CastCommand::Spell { .. },
                ..
            })
            | ClientCommand::Posture(Stamped {
                command:
                    PostureCommand::Set {
                        posture: Posture::Standing,
                        ..
                    },
                ..
            }) => !self.titanium_memorizing(out.wire.dialect()),
            ClientCommand::Casting(Stamped {
                command: CastCommand::KnightAbility { .. } | CastCommand::Discipline { .. },
                ..
            })
            | ClientCommand::Inventory(Stamped {
                command: InventoryCommand::Use(_) | InventoryCommand::UseBelt(_),
                ..
            })
            | ClientCommand::Posture(Stamped {
                command: PostureCommand::Set { .. },
                ..
            }) => true,
            _ => false,
        };
        if cancel {
            self.cancel("Movement, casting or posture changed", out)?;
        }
        Ok(())
    }

    /// Deleting and moving a book's spells only where the server type has
    /// them checked; the zone session refuses them elsewhere.
    fn owns(&self, command: &ClientCommand) -> bool {
        match command {
            ClientCommand::Spellbook(Stamped {
                command:
                    SpellbookCommand::Scribe { .. }
                    | SpellbookCommand::Memorize { .. }
                    | SpellbookCommand::Forget { .. }
                    | SpellbookCommand::SetOptions { .. }
                    | SpellbookCommand::Poll
                    | SpellbookCommand::Close,
                ..
            }) => true,
            ClientCommand::Spellbook(Stamped {
                command: SpellbookCommand::Meditate { .. },
                ..
            }) => self.meditation.is_some(),
            ClientCommand::Spellbook(Stamped {
                command: SpellbookCommand::Delete { .. },
                ..
            }) => self.edits.deleting,
            ClientCommand::Spellbook(Stamped {
                command: SpellbookCommand::Swap { .. },
                ..
            }) => self.edits.moving,
            _ => false,
        }
    }

    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        if let Some(edit) = Edit::command(command) {
            if let Err(refused) = self.answers.check(|asked| asked.shares_reply(edit)) {
                let reason = refused.reason().to_owned();
                out.log
                    .diagnostic(format!("Rejected {}: {reason}", command.name()))?;
                return Ok(report(BookActionStatus::Rejected(reason), out)?);
            }
        }
        if let ClientCommand::Spellbook(Stamped {
            stamp: Stamp { created, .. },
            command: SpellbookCommand::Memorize { .. } | SpellbookCommand::Scribe { .. },
        }) = command
        {
            if let Some(reason) = world.control.input_refusal(*created) {
                return Ok(report(BookActionStatus::Rejected(reason.into()), out)?);
            }
        }
        let ClientCommand::Spellbook(Stamped {
            stamp,
            command: book_command,
        }) = command
        else {
            return self.edit(command, world, out);
        };
        match *book_command {
            SpellbookCommand::Poll | SpellbookCommand::Close
                if stamp.session_id != world.session_id() =>
            {
                Ok(())
            }
            SpellbookCommand::Meditate {
                request_id,
                enabled,
            } => self
                .meditation
                .as_mut()
                .ok_or_else(|| Refused::because("Meditation is unavailable"))?
                .button(*stamp, request_id, enabled, world, out),
            SpellbookCommand::Poll => Ok(self.poll(stamp.created, world, out)?),
            SpellbookCommand::Close => {
                if let Some(meditation) = &mut self.meditation {
                    meditation.close(stamp.created, world, out)?;
                }
                Ok(self.close(stamp.created, out)?)
            }
            SpellbookCommand::SetOptions {
                request_id,
                memorize_without_sitting,
            } => self.set_options(
                *stamp,
                request_id,
                SpellbookOptions {
                    memorize_without_sitting,
                },
                world,
                out,
            ),
            SpellbookCommand::Scribe {
                revision,
                slot,
                spell_id,
            } => Ok(self.prepare(
                BookIntent::Scribe {
                    revision,
                    slot,
                    spell_id,
                },
                stamp.created,
                None,
                world,
                out,
            )?),
            SpellbookCommand::Memorize {
                gem,
                spell_id,
                preparation,
            } => Ok(self.prepare(
                BookIntent::Memorize { gem, spell_id },
                stamp.created,
                preparation,
                world,
                out,
            )?),
            SpellbookCommand::Forget { .. } => Ok(self.forget(command, world, out)?),
            SpellbookCommand::Delete { .. } | SpellbookCommand::Swap { .. } => {
                Ok(self.edit(command, world, out)?)
            }
        }
    }

    /// Reports an unanswered edit, cancels unsent work on death or zoning,
    /// and submits an eligible prepared request.
    fn tick(&mut self, now: Instant, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        if let Some(meditation) = &mut self.meditation {
            meditation.tick(world, out)?;
        }
        // Silence ends this local wait. A scribe's cursor custody ends with
        // it (inferred, recording checklist 6.462): the stream is ordered
        // and reliable, so this much silence on a live link means the server
        // has handled the request and is not using up the scroll, and the
        // program itself holds nothing after a scribe click, so releasing
        // is never more permissive than the original. A consumption that
        // still comes is applied as the server's word.
        let edit = self.answers.active().next().copied();
        if self.answers.tick(now, world.session_id(), out)? {
            if let Some(Edit::Slot {
                slot,
                spell_id,
                mode: 0,
            }) = edit
            {
                self.consumption.timed_out(slot, spell_id);
            }
            report(BookActionStatus::Unconfirmed, out)?;
        }
        if world.lifecycle.is_dead() {
            self.cancel("Character died", out)
        } else if world.lifecycle.pending().is_some() {
            self.cancel("Zone transfer started", out)
        } else {
            self.submit(now, world, out)
        }
    }

    /// The server's changes to the book and gems, and whatever the server
    /// does to the player that cancels a scribe or memorization still waiting.
    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        match message {
            Message::Event(WorldEvent::SpellBook(book)) => {
                self.book = Some(book.clone());
                Ok(())
            }
            Message::Event(WorldEvent::Spell(update)) => self.spell(update, world, out),
            Message::BookLevelRefused { arguments } => self.refused(arguments, out),
            Message::Event(WorldEvent::Posture { spawn_id, posture })
                if world.is_player(*spawn_id)
                    && *posture != PostureState::Sitting
                    && !(*posture == PostureState::Standing
                        && self.titanium_memorizing(out.wire.dialect()))
                    && self
                        .pending
                        .as_ref()
                        .is_some_and(|pending| pending.requires_sitting) =>
            {
                self.cancel("Server changed character posture", out)
            }
            Message::Event(WorldEvent::Position { spawn_id, .. }) if world.is_player(*spawn_id) => {
                self.cancel("Server corrected character position", out)
            }
            Message::Event(event) if world.owns_death(event) => self.cancel("Character died", out),
            Message::ZoneOffer(offer) if offer.local_position(*world.zone).is_some() => {
                self.cancel("Server relocated character", out)
            }
            _ => Ok(()),
        }
    }

    /// A confirmed scribe's cursor removal is the server using up the scroll.
    fn explain(&mut self, message: &mut Message, world: &World, now: Instant) {
        if let Message::Event(WorldEvent::Inventory(update)) = message {
            let received = std::mem::replace(update, InventoryUpdate::Invalidated);
            *update = self.consumption.reconcile(&world.inventory, received, now);
        }
    }
}

#[cfg(test)]
mod tests;
