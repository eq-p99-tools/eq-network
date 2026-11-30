//! The spellbook and the memorized spells: scribing scrolls, memorizing and
//! forgetting spells, and deleting or swapping book entries.
//!
//! Scribing and memorizing sit the player and wait first, as the game
//! requires, and anything that disturbs the player meanwhile cancels them. A
//! waiting request is checked again against the book and cursor when it goes
//! out, and each submitted change holds the book until it is answered or
//! retired unconfirmed.
mod consumption;
mod edits;

use super::{
    actions::Resource,
    feature::{Feature, Out, World},
    ClientCommand, ClientEvent,
};
use anyhow::{bail, ensure, Context, Result};
use consumption::ScribeConsumption;
use edits::BookEdits;
use eq_network_game::command::PostureCommand;
use eq_network_game::inventory::InventoryCommand;
use eq_network_game::movement::StepCommand;
use eq_network_game::spells::CastCommand;
use eq_network_game::{
    command::Posture,
    inventory::{Inventory, InventoryUpdate},
    message::Message,
    request::Request,
    spells::{
        self, BookActionStatus, MemorizationCountdown, MemorizationInputs, MemorizationProgress,
        SpellBook, SpellUpdate,
    },
    world::{PostureState, WorldEvent},
};
use eq_network_game::{spells::CastAnswer, stamp::Admitted};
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

/// A scribe or memorization waiting for the player to sit.
struct PendingBookAction {
    started: Instant,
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
fn edit_request(command: &ClientCommand, book: Option<&SpellBook>, busy: bool) -> Result<Request> {
    ensure!(!busy, "book edit is busy");
    let book = book.context("spellbook unavailable")?;
    Ok(match *command {
        ClientCommand::Spellbook(Stamped {
            command: SpellbookCommand::Delete { slot, spell_id, .. },
            ..
        }) => {
            book.check_delete(slot, spell_id)?;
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
            book.check_swap(from, to, from_spell, to_spell)?;
            Request::SwapSpells { from, to }
        }
        _ => bail!("not a spellbook edit"),
    })
}

/// Tells the host how a spellbook change stands.
fn report(status: BookActionStatus, out: &mut Out<'_, '_>) -> Result<()> {
    out.log
        .send(ClientEvent::World(WorldEvent::BookAction(status)))
}

/// The player's spellbook and the changes to it in flight.
#[derive(Default)]
pub(super) struct Spellbook {
    /// What the server type lets the player do to the book's entries, as
    /// checked on that kind of server.
    edits: Edits,
    memorize_without_sitting: bool,
    /// The book as the server last described it.
    book: Option<SpellBook>,
    /// A scribe or memorization waiting for the player to sit.
    pending: Option<PendingBookAction>,
    /// The change waiting for the server's answer.
    answers: BookEdits,
    /// A scribe whose scroll the server takes from the cursor.
    consumption: ScribeConsumption,
}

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
            ..Self::default()
        }
    }

    /// Sits the player to scribe or memorize, once the request holds against
    /// the book (and, for a scroll, the cursor) as they are now.
    fn prepare(
        &mut self,
        intent: BookIntent,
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
        let fast = self.memorize_without_sitting && matches!(intent, BookIntent::Memorize { .. });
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
        let started = Instant::now();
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
            requires_sitting: !fast,
            delay,
            intent,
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
            self.submit(Instant::now(), world, out)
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
    fn edit(&mut self, command: &ClientCommand, out: &mut Out<'_, '_>) -> Result<()> {
        let status = match edit_request(command, self.book.as_ref(), self.pending.is_some()) {
            Ok(request) => {
                out.request(&request)?;
                self.answers.sent(command, Instant::now());
                BookActionStatus::AwaitingReply
            }
            Err(error) => BookActionStatus::Rejected(error.to_string()),
        };
        report(status, out)
    }

    /// Requests a gem clear and holds the book until the matching update.
    fn forget(
        &mut self,
        command: &ClientCommand,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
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
                out.request(&Request::Forget { gem, spell_id })?;
                self.answers.sent(command, Instant::now());
                report(BookActionStatus::Submitted, out)
            }
            Err(error) => {
                report(BookActionStatus::Rejected(error.to_string()), out)?;
                out.log
                    .diagnostic(format!("Rejected forgetting spell: {error}"))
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
                out.request(&request)?;
                self.answers.prepared_sent(&pending.intent, now);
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

    /// Follows the server's changes to the book and gems, settling the change
    /// each one answers; the player starting a cast cancels a scribe or
    /// memorization still waiting.
    fn spell(
        &mut self,
        update: &SpellUpdate,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let answer = self.answers.observe(update);
        self.consumption
            .observe(update, answer == Some(BookActionStatus::Confirmed));
        // The character feature keeps the gems on the player's record.
        if let Some(book) = self.book.as_mut() {
            book.apply(update);
        }
        if let Some(status) = answer {
            report(status, out)?;
        }
        if matches!(update, SpellUpdate::Began { caster_id, .. } if world.is_player(*caster_id)) {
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
        if !self.answers.refused() {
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
}

impl Feature for Spellbook {
    fn capabilities(&self) -> Vec<crate::world::Capability> {
        use crate::world::Capability;
        let mut offered = vec![Capability::Spellbook];
        if self.edits.deleting {
            offered.push(Capability::DeletingSpells);
        }
        if self.edits.moving {
            offered.push(Capability::MovingSpells);
        }
        offered
    }

    /// The book arrives with the player's profile, before the zone admits them.
    fn admit(&mut self, message: &Message, _world: &mut World) -> Result<()> {
        if let Message::Event(WorldEvent::SpellBook(book)) = message {
            self.book = Some(book.clone());
        }
        Ok(())
    }

    fn admitted(&mut self, _world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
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
        let scribing = self.answers.scribing()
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
        if awaiting_cursor || self.pending.is_some() || self.answers.outstanding() {
            held.push((Resource::Spellbook, "Wait for the current spellbook change"));
        }
        held
    }

    /// Moving, casting or changing posture cancels a scribe or memorization
    /// still waiting for the player to sit.
    fn notice(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let ground_moves = match command {
            ClientCommand::Step(Stamped {
                command: StepCommand::Ground { request, state },
                ..
            }) => {
                state.forward()
                    || state.velocity().iter().any(|value| *value != 0.0)
                    || world.body.position() != Some(request.position)
            }
            _ => false,
        };
        if ground_moves
            || matches!(
                command,
                ClientCommand::Step(Stamped {
                    command: StepCommand::Move(_) | StepCommand::Swim { .. },
                    ..
                }) | ClientCommand::Casting(Stamped {
                    command: CastCommand::Spell { .. }
                        | CastCommand::KnightAbility { .. }
                        | CastCommand::Discipline { .. },
                    ..
                }) | ClientCommand::Inventory(Stamped {
                    command: InventoryCommand::Use(_) | InventoryCommand::UseBelt(_),
                    ..
                }) | ClientCommand::Posture(Stamped {
                    command: PostureCommand::Set { .. },
                    ..
                })
            )
        {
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
                    | SpellbookCommand::Poll,
                ..
            }) => true,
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

    fn handle(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if self.answers.ambiguous(command) {
            report(
                BookActionStatus::Rejected(
                    "An earlier edit could have the same reply. Re-enter the zone to retry this edit."
                        .into(),
                ),
                out,
            )?;
            return out.log.diagnostic(format!(
                "Rejected {}: an earlier unanswered edit could have the same reply",
                command.name()
            ));
        }
        if let ClientCommand::Spellbook(Stamped {
            stamp: Stamp { created, .. },
            command: SpellbookCommand::Memorize { .. } | SpellbookCommand::Scribe { .. },
        }) = command
        {
            if let Some(reason) = world.control.input_refusal(*created) {
                return report(BookActionStatus::Rejected(reason.into()), out);
            }
        }
        match *command {
            ClientCommand::Spellbook(Stamped {
                stamp:
                    Stamp {
                        session_id,
                        created,
                    },
                command: SpellbookCommand::Poll,
            }) => {
                if session_id == world.session_id() {
                    self.poll(created, world, out)
                } else {
                    Ok(())
                }
            }
            ClientCommand::Spellbook(Stamped {
                stamp: Stamp { session_id, .. },
                command:
                    SpellbookCommand::SetOptions {
                        memorize_without_sitting,
                    },
            }) => {
                if session_id == world.session_id()
                    && self.memorize_without_sitting != memorize_without_sitting
                {
                    self.cancel("Spellbook preparation option changed", out)?;
                    self.memorize_without_sitting = memorize_without_sitting;
                }
                Ok(())
            }
            ClientCommand::Spellbook(Stamped {
                command:
                    SpellbookCommand::Scribe {
                        revision,
                        slot,
                        spell_id,
                        ..
                    },
                ..
            }) => self.prepare(
                BookIntent::Scribe {
                    revision,
                    slot,
                    spell_id,
                },
                None,
                world,
                out,
            ),
            ClientCommand::Spellbook(Stamped {
                command:
                    SpellbookCommand::Memorize {
                        gem,
                        spell_id,
                        preparation,
                        ..
                    },
                ..
            }) => self.prepare(
                BookIntent::Memorize { gem, spell_id },
                preparation,
                world,
                out,
            ),
            ClientCommand::Spellbook(Stamped {
                command: SpellbookCommand::Forget { .. },
                ..
            }) => self.forget(command, world, out),
            _ => self.edit(command, out),
        }
    }

    /// Reports an unanswered edit, cancels unsent work on death or zoning,
    /// and submits an eligible prepared request.
    fn tick(&mut self, now: Instant, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        // Silence ends this local wait. Only distinguishable requests can
        // take a new reply. A scribe's cursor custody ends with it
        // (inferred, recording checklist 6.462): the stream is ordered and
        // reliable, so 30 s of silence on a live link means the server has
        // handled the request and is not using up the scroll, and the
        // program itself holds nothing after a scribe click, so releasing
        // is never more permissive than the original. A consumption that
        // still comes is applied as the server's word.
        if let Some(timed_out) = self.answers.timeout(now) {
            if let edits::TimedOut::Scribe { slot, spell_id } = timed_out {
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
    fn explain(&mut self, message: &mut Message, world: &World) {
        if let Message::Event(WorldEvent::Inventory(update)) = message {
            let received = std::mem::replace(update, InventoryUpdate::Invalidated);
            *update = self
                .consumption
                .reconcile(&world.inventory, received, Instant::now());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{actions::Held, feature::testing};
    use super::*;
    use eq_network_game::items::ItemCommand;
    use eq_network_game::targets::TargetCommand;
    use eq_network_game::{inventory::InventorySlot, world::Position, zoning};

    fn native_memorizing(skill: u32) -> (Spellbook, World, Instant) {
        let (mut book, mut world) = admitted(Some(73));
        let mut player = testing::player(7);
        player.class = Some(2);
        player.level = 10;
        player.skills = Some(vec![0; 32]);
        player.skills.as_mut().unwrap()[31] = skill;
        world.player.admit(player);
        let command = ClientCommand::Spellbook(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(SpellbookCommand::Memorize {
                preparation: Some(MemorizationInputs {
                    spell_level: Some(10),
                    bard: None,
                }),
                gem: 2,
                spell_id: 73,
            }),
        );
        let output = testing::run(|out| book.handle(&command, &mut world, out));
        output.result.unwrap();
        assert_eq!(output.sent.len(), 1, "only the sitting packet is sent");
        assert!(output.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                event: CastAnswer::Memorization {
                    progress: Some(MemorizationProgress {
                        remaining: 92,
                        approximate: false,
                        ..
                    }),
                    ..
                },
                ..
            }))
        )));
        let start = book.pending.as_ref().unwrap().started;
        (book, world, start)
    }

    fn gauge_poll(
        book: &mut Spellbook,
        world: &mut World,
        now: Instant,
    ) -> testing::Outcome<Result<()>> {
        testing::run(|out| {
            book.handle(
                &ClientCommand::Spellbook(
                    Stamp {
                        session_id: 5,
                        created: now,
                    }
                    .on(SpellbookCommand::Poll),
                ),
                world,
                out,
            )
        })
    }

    #[test]
    fn update_driven_memorization_sends_once_at_zero_and_still_waits_for_confirmation() {
        for hz in [30_u64, 60] {
            let (mut book, mut world, start) = native_memorizing(200);
            // An elapsed worker timer cannot submit a native countdown by itself.
            let untouched =
                testing::run(|out| book.tick(start + Duration::from_secs(20), &mut world, out));
            untouched.result.unwrap();
            assert_eq!(untouched.sent, []);
            assert_eq!(
                book.pending.as_ref().unwrap().progress().unwrap().remaining,
                92
            );
            let mut sent = Vec::new();
            let mut gauges = Vec::new();
            for frame in 0..=120 {
                let now = start
                    + Duration::from_secs(20)
                    + Duration::from_nanos(frame * 1_000_000_000 / hz);
                let result = gauge_poll(&mut book, &mut world, now);
                result.result.unwrap();
                sent.extend(result.sent);
                gauges.extend(result.events.into_iter().filter_map(|event| match event {
                    ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                        event:
                            CastAnswer::Memorization {
                                progress: Some(progress),
                                ..
                            },
                        ..
                    })) => Some(progress.remaining),
                    _ => None,
                }));
            }
            assert_eq!(gauges, [69, 46, 23, 0]);
            assert_eq!(sent, [spells::titanium_memorize(2, 73)]);
            assert!(book.pending.is_none());
            assert!(book.answers.outstanding());
            let answer = Message::Event(WorldEvent::Spell(SpellUpdate::Slot {
                slot: 2,
                spell_id: 73,
                mode: 1,
            }));
            let result = testing::run(|out| book.observe(&answer, &mut world, out));
            result.result.unwrap();
            assert_eq!(statuses(&result.events), [&BookActionStatus::Confirmed]);
            assert!(!book.answers.outstanding());
        }
    }

    #[test]
    fn update_countdown_has_strict_threshold_stalls_cancel_and_ignore_idle_polls() {
        let (mut book, mut world, start) = native_memorizing(0);
        for elapsed in [
            Duration::ZERO,
            Duration::from_millis(500),
            Duration::from_secs(30),
        ] {
            let result = gauge_poll(&mut book, &mut world, start + elapsed);
            result.result.unwrap();
            assert_eq!(result.sent, []);
        }
        assert_eq!(
            book.pending.as_ref().unwrap().progress().unwrap().remaining,
            84
        );
        let movement = ClientCommand::Posture(
            Stamp {
                session_id: 5,
                created: start + Duration::from_secs(31),
            }
            .on(PostureCommand::Set {
                spawn_id: 7,
                posture: Posture::Standing,
            }),
        );
        let result = testing::run(|out| book.notice(&movement, &mut world, out));
        result.result.unwrap();
        assert!(book.pending.is_none());
        assert!(matches!(
            statuses(&result.events).as_slice(),
            [BookActionStatus::Cancelled(_)]
        ));
        let idle = gauge_poll(&mut book, &mut world, start + Duration::from_secs(60));
        idle.result.unwrap();
        assert_eq!(idle.sent, []);
        assert!(idle.events.is_empty());
    }

    /// A book with spell 73 in its first slot, or an empty one.
    fn book(spell: Option<u32>) -> SpellBook {
        let mut profile = vec![0; 19592];
        if let Some(spell) = spell {
            profile[2312..2316].copy_from_slice(&spell.to_le_bytes());
        }
        SpellBook::titanium_profile(&profile).unwrap()
    }

    /// The spellbook of admitted player 7.
    fn admitted(spell: Option<u32>) -> (Spellbook, World) {
        let mut spellbook = Spellbook::default();
        let mut world = World::new(5);
        spellbook
            .admit(
                &Message::Event(WorldEvent::SpellBook(book(spell))),
                &mut world,
            )
            .unwrap();
        *world.own_spawn = Some(7);
        world.player.admit(testing::player(7));
        (spellbook, world)
    }

    fn memorize(gem: u8) -> ClientCommand {
        ClientCommand::Spellbook(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(SpellbookCommand::Memorize {
                preparation: None,
                gem,
                spell_id: 73,
            }),
        )
    }

    /// Player 7 sitting to memorize spell 73 into gem 2.
    fn memorizing() -> (Spellbook, World) {
        let (mut spellbook, mut world) = admitted(Some(73));
        testing::run(|out| spellbook.handle(&memorize(2), &mut world, out))
            .result
            .unwrap();
        (spellbook, world)
    }

    /// The spellbook statuses among the host's events.
    fn statuses(events: &[ClientEvent]) -> Vec<&BookActionStatus> {
        events
            .iter()
            .filter_map(|event| match event {
                ClientEvent::World(WorldEvent::BookAction(status)) => Some(status),
                _ => None,
            })
            .collect()
    }

    fn cancelled(reason: &str) -> BookActionStatus {
        BookActionStatus::Cancelled(reason.into())
    }

    #[test]
    fn deleting_and_moving_are_taken_and_offered_only_where_the_server_type_has_them() {
        use crate::world::Capability;
        let delete = ClientCommand::Spellbook(
            Stamp {
                session_id: 1,
                created: Instant::now(),
            }
            .on(SpellbookCommand::Delete {
                slot: 0,
                spell_id: 73,
            }),
        );
        let swap = ClientCommand::Spellbook(
            Stamp {
                session_id: 1,
                created: Instant::now(),
            }
            .on(SpellbookCommand::Swap {
                from: 0,
                to: 1,
                from_spell: 73,
                to_spell: None,
            }),
        );
        let unchecked = Spellbook::new(Edits::default());
        assert!(!unchecked.owns(&delete));
        assert!(!unchecked.owns(&swap));
        assert_eq!(unchecked.capabilities(), [Capability::Spellbook]);
        let deleting = Spellbook::new(Edits {
            deleting: true,
            moving: false,
        });
        assert!(deleting.owns(&delete));
        assert!(!deleting.owns(&swap));
        assert_eq!(
            deleting.capabilities(),
            [Capability::Spellbook, Capability::DeletingSpells]
        );
        let both = Spellbook::new(Edits {
            deleting: true,
            moving: true,
        });
        assert!(both.owns(&delete) && both.owns(&swap));
        assert_eq!(
            both.capabilities(),
            [
                Capability::Spellbook,
                Capability::DeletingSpells,
                Capability::MovingSpells
            ]
        );
    }

    #[test]
    fn memorizing_sits_the_player_and_asks_once_they_have_sat_long_enough() {
        let (mut spellbook, mut world) = admitted(Some(73));
        let outcome = testing::run(|out| spellbook.handle(&memorize(2), &mut world, out));
        outcome.result.unwrap();
        assert_eq!(
            outcome.sent,
            [eq_network_game::command::titanium_posture(7, Posture::Sitting).unwrap()]
        );
        assert_eq!(statuses(&outcome.events), [&BookActionStatus::Preparing]);
        assert_eq!(
            spellbook.holds(&world, Instant::now()),
            [(Resource::Spellbook, "Wait for the current spellbook change")]
        );
        let sat = Instant::now();
        let outcome = testing::run(|out| spellbook.tick(sat, &mut world, out));
        outcome.result.unwrap();
        assert!(
            outcome.sent.is_empty(),
            "expected nothing sent, got {:?}",
            outcome.sent
        );
        let outcome = testing::run(|out| spellbook.tick(sat + SITTING, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent.len(), 1);
        assert_eq!(outcome.sent[0].opcode, spells::MEMORIZE_OPCODE);
        assert_eq!(
            statuses(&outcome.events),
            [&BookActionStatus::AwaitingReply]
        );
        // The server's answer releases the book; the character feature fills
        // the gem.
        let answer = Message::Event(WorldEvent::Spell(SpellUpdate::Slot {
            slot: 2,
            spell_id: 73,
            mode: 1,
        }));
        let outcome = testing::run(|out| spellbook.observe(&answer, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(statuses(&outcome.events), [&BookActionStatus::Confirmed]);
        assert!(
            spellbook.holds(&world, Instant::now()).is_empty(),
            "a hold remains: {:?}",
            spellbook.holds(&world, Instant::now())
        );
    }

    #[test]
    fn takps_256_slot_book_memorizes_in_takps_own_packets() {
        let eqmac = &super::super::wire::EqMac;
        // TAKP's unpacked profile, spell 73 in the book's first slot.
        let mut profile = vec![0; 8460];
        profile[1846..1848].copy_from_slice(&73i16.to_le_bytes());
        let book = SpellBook::eqmac_profile(&profile).unwrap();
        assert_eq!(book.slots().len(), 256);
        let mut spellbook = Spellbook::default();
        let mut world = World::new(5);
        spellbook
            .admit(&Message::Event(WorldEvent::SpellBook(book)), &mut world)
            .unwrap();
        *world.own_spawn = Some(7);
        world.player.admit(testing::player(7));
        let outcome = testing::run_on(eqmac, |out| spellbook.handle(&memorize(2), &mut world, out));
        outcome.result.unwrap();
        assert_eq!(
            outcome.sent,
            [eq_network_game::quarm::posture(7, Posture::Sitting).unwrap()]
        );
        let sat = Instant::now();
        let outcome = testing::run_on(eqmac, |out| spellbook.tick(sat + SITTING, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent, [spells::eqmac_memorize(2, 73)]);
        // TAKP answers with the same packet, which releases the book.
        let answers =
            eq_network_game::message::eqmac(spells::EQMAC_MEMORIZE_OPCODE, &outcome.sent[0].body);
        assert_eq!(answers.len(), 1);
        let outcome = testing::run_on(eqmac, |out| spellbook.observe(&answers[0], &mut world, out));
        outcome.result.unwrap();
        assert_eq!(statuses(&outcome.events), [&BookActionStatus::Confirmed]);
        assert_eq!(
            spellbook.holds(&world, Instant::now()),
            Vec::<(Resource, &str)>::new()
        );
    }

    #[test]
    fn a_request_the_book_cannot_take_is_refused_without_sitting() {
        let (mut spellbook, mut world) = admitted(None);
        let outcome = testing::run(|out| spellbook.handle(&memorize(2), &mut world, out));
        outcome.result.unwrap();
        assert!(
            outcome.sent.is_empty(),
            "expected nothing sent, got {:?}",
            outcome.sent
        );
        assert!(matches!(
            statuses(&outcome.events)[..],
            [BookActionStatus::Rejected(_)]
        ));
        assert!(
            spellbook.holds(&world, Instant::now()).is_empty(),
            "a hold remains: {:?}",
            spellbook.holds(&world, Instant::now())
        );
    }

    #[test]
    fn the_player_moving_casting_or_standing_cancels_a_waiting_request_once() {
        let created = Instant::now();
        for command in [
            ClientCommand::Posture(
                Stamp {
                    session_id: 5,
                    created,
                }
                .on(PostureCommand::Set {
                    spawn_id: 7,
                    posture: Posture::Standing,
                }),
            ),
            ClientCommand::Casting(
                Stamp {
                    session_id: 5,
                    created,
                }
                .on(CastCommand::Spell {
                    gem: 0,
                    spell_id: 202,
                    target_id: 7,
                }),
            ),
        ] {
            let (mut spellbook, mut world) = memorizing();
            for expected in [
                vec![cancelled("Movement, casting or posture changed")],
                vec![],
            ] {
                let outcome = testing::run(|out| spellbook.notice(&command, &mut world, out));
                outcome.result.unwrap();
                assert_eq!(
                    statuses(&outcome.events),
                    expected.iter().collect::<Vec<_>>()
                );
            }
        }
        // Commands that leave the player seated change nothing.
        let (mut spellbook, mut world) = memorizing();
        let target = ClientCommand::Target(Stamp::now(5).on(TargetCommand::Select {
            request_id: 1,
            spawn_id: Some(9),
            expected_pet: None,
        }));
        let outcome = testing::run(|out| spellbook.notice(&target, &mut world, out));
        assert!(
            statuses(&outcome.events).is_empty(),
            "expected no status, got {:?}",
            statuses(&outcome.events)
        );
    }

    #[test]
    fn the_server_disturbing_the_player_cancels_a_waiting_request() {
        let player = |event| Message::Event(event);
        let relocation = Message::ZoneOffer(zoning::ZoneOffer {
            zone_id: 2,
            instance_id: 0,
            position: Position::default(),
            reason: 0,
            to_bind: false,
            solicited: true,
        });
        for (message, reason) in [
            (
                player(WorldEvent::Posture {
                    spawn_id: 7,
                    posture: PostureState::Standing,
                }),
                "Server changed character posture",
            ),
            (
                player(WorldEvent::Position {
                    spawn_id: 7,
                    position: Position::default(),
                    velocity: [0.0; 3],
                    forward: 0.0,
                }),
                "Server corrected character position",
            ),
            (
                player(WorldEvent::Death(zoning::Death {
                    spawn_id: 7,
                    killer_id: 0,
                    corpse_id: 8,
                    bind_zone_id: 2,
                    corpse_name: None,
                })),
                "Character died",
            ),
            (
                player(WorldEvent::Spell(SpellUpdate::Began {
                    caster_id: 7,
                    spell_id: 202,
                    duration_ms: 0,
                })),
                "Casting started",
            ),
            (relocation, "Server relocated character"),
        ] {
            let (mut spellbook, mut world) = memorizing();
            *world.zone = (2, 0);
            let outcome = testing::run(|out| spellbook.observe(&message, &mut world, out));
            outcome.result.unwrap();
            assert_eq!(statuses(&outcome.events), [&cancelled(reason)], "{reason}");
            assert!(
                spellbook.holds(&world, Instant::now()).is_empty(),
                "a hold remains for {reason}: {:?}",
                spellbook.holds(&world, Instant::now())
            );
        }
        // Others standing, and the player sitting, leave the request waiting.
        let (mut spellbook, mut world) = memorizing();
        for (spawn_id, posture) in [(8, PostureState::Standing), (7, PostureState::Sitting)] {
            let message = player(WorldEvent::Posture { spawn_id, posture });
            let outcome = testing::run(|out| spellbook.observe(&message, &mut world, out));
            assert!(
                statuses(&outcome.events).is_empty(),
                "expected no status for {posture:?}, got {:?}",
                statuses(&outcome.events)
            );
        }
        assert!(
            !spellbook.holds(&world, Instant::now()).is_empty(),
            "another spawn's posture must not release the hold"
        );
    }

    #[test]
    fn dying_or_zoning_cancels_a_waiting_request_before_it_goes_out() {
        let later = Instant::now() + SITTING;
        let (mut spellbook, mut world) = memorizing();
        world.lifecycle.mark_dead();
        let outcome = testing::run(|out| spellbook.tick(later, &mut world, out));
        outcome.result.unwrap();
        assert!(
            outcome.sent.is_empty(),
            "expected nothing sent, got {:?}",
            outcome.sent
        );
        assert_eq!(statuses(&outcome.events), [&cancelled("Character died")]);

        let (mut spellbook, mut world) = memorizing();
        world
            .lifecycle
            .offer(
                zoning::ZoneOffer {
                    zone_id: 3,
                    instance_id: 0,
                    position: Position::default(),
                    reason: 0,
                    to_bind: false,
                    solicited: true,
                },
                Instant::now(),
            )
            .unwrap();
        let outcome = testing::run(|out| spellbook.tick(later, &mut world, out));
        outcome.result.unwrap();
        assert!(
            outcome.sent.is_empty(),
            "expected nothing sent, got {:?}",
            outcome.sent
        );
        assert_eq!(
            statuses(&outcome.events),
            [&cancelled("Zone transfer started")]
        );
    }

    #[test]
    fn a_scribed_scroll_holds_the_inventory_until_the_server_uses_it_up() {
        let (mut spellbook, mut world) = admitted(None);
        *world.inventory = consumption::tests::scroll_on_cursor().into();
        let scribe = ClientCommand::Spellbook(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(SpellbookCommand::Scribe {
                revision: world.inventory.revision(),
                slot: 2,
                spell_id: 73,
            }),
        );
        testing::run(|out| spellbook.handle(&scribe, &mut world, out))
            .result
            .unwrap();
        let held = Held::new(spellbook.holds(&world, Instant::now()));
        let pickup = ClientCommand::Item(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(ItemCommand::PickUp { drop_id: 71 }),
        );
        assert_eq!(held.conflict(&pickup), Some("Wait for scribing to finish"));
        assert_eq!(
            held.conflict(&memorize(0)),
            Some("Wait for the current spellbook change")
        );
        let outcome = testing::run(|out| spellbook.tick(Instant::now() + SITTING, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent.len(), 1);
        let answer = Message::Event(WorldEvent::Spell(SpellUpdate::Slot {
            slot: 2,
            spell_id: 73,
            mode: 0,
        }));
        testing::run(|out| spellbook.observe(&answer, &mut world, out))
            .result
            .unwrap();
        // Answered, but the scroll is still on the cursor until the server
        // takes it.
        let held = Held::new(spellbook.holds(&world, Instant::now()));
        assert_eq!(held.conflict(&pickup), Some("Wait for scribing to finish"));
        let mut removal = Message::Event(WorldEvent::Inventory(InventoryUpdate::Remove(
            InventorySlot(30),
        )));
        spellbook.explain(&mut removal, &world);
        assert!(matches!(
            removal,
            Message::Event(WorldEvent::Inventory(InventoryUpdate::Consume {
                slot: InventorySlot(30),
                charge: false
            }))
        ));
        assert!(
            spellbook.holds(&world, Instant::now()).is_empty(),
            "a hold remains: {:?}",
            spellbook.holds(&world, Instant::now())
        );
    }

    #[test]
    fn an_unanswered_scribe_releases_the_book_and_the_cursor_and_a_late_answer_still_counts() {
        let (mut spellbook, mut world) = admitted(Some(42));
        *world.inventory = consumption::tests::scroll_on_cursor().into();
        let scribe = ClientCommand::Spellbook(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(SpellbookCommand::Scribe {
                revision: world.inventory.revision(),
                slot: 2,
                spell_id: 73,
            }),
        );
        testing::run(|out| spellbook.handle(&scribe, &mut world, out))
            .result
            .unwrap();
        let submitted = Instant::now() + SITTING;
        let output = testing::run(|out| spellbook.tick(submitted, &mut world, out));
        output.result.unwrap();
        assert_eq!(output.sent.len(), 1);
        let timed_out = submitted + Duration::from_secs(31);
        let output = testing::run(|out| spellbook.tick(timed_out, &mut world, out));
        output.result.unwrap();
        assert_eq!(output.sent, []);
        assert_eq!(statuses(&output.events), [&BookActionStatus::Unconfirmed]);
        // Silence frees the cursor (6.462), but the same scribe stays
        // refused until the next admission.
        assert_eq!(spellbook.holds(&world, timed_out), []);
        assert!(spellbook.answers.ambiguous(&scribe));

        spellbook.memorize_without_sitting = true;
        let memorize = ClientCommand::Spellbook(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(SpellbookCommand::Memorize {
                preparation: None,
                gem: 0,
                spell_id: 42,
            }),
        );
        let output = testing::run(|out| spellbook.handle(&memorize, &mut world, out));
        output.result.unwrap();
        assert_eq!(output.sent.len(), 1);
        // The scribe's late answer settles nothing outstanding, but it is
        // the server's word that the scroll is going: the cursor is held
        // again for its removal.
        let scribed = Message::Event(WorldEvent::Spell(SpellUpdate::Slot {
            slot: 2,
            spell_id: 73,
            mode: 0,
        }));
        let output = testing::run(|out| spellbook.observe(&scribed, &mut world, out));
        output.result.unwrap();
        assert!(output.events.is_empty());
        assert!(spellbook.answers.outstanding());
        assert_eq!(spellbook.book.as_ref().unwrap().slots()[2], Some(73));
        let now = Instant::now();
        assert_eq!(
            spellbook.holds(&world, now),
            [
                (Resource::Inventory, "Wait for scribing to finish"),
                (Resource::Spellbook, "Wait for the current spellbook change")
            ]
        );
        // The model still holds the scroll on the cursor, so the removal is
        // the server using it up.
        let mut removal = Message::Event(WorldEvent::Inventory(InventoryUpdate::Remove(
            InventorySlot(30),
        )));
        spellbook.explain(&mut removal, &world);
        let Message::Event(WorldEvent::Inventory(update)) = removal else {
            panic!("not an inventory update");
        };
        assert_eq!(
            update,
            InventoryUpdate::Consume {
                slot: InventorySlot(30),
                charge: false
            }
        );
        let mut inventory = world.inventory.clone();
        inventory.apply(update);
        assert!(!inventory.items().contains_key(&InventorySlot(30)));
        assert!(!inventory.stale());
        assert_eq!(
            spellbook.holds(&world, now),
            [(Resource::Spellbook, "Wait for the current spellbook change")]
        );
    }

    #[test]
    fn a_late_scribe_answer_after_the_player_moved_items_marks_the_inventory_stale() {
        let (mut spellbook, mut world) = admitted(None);
        *world.inventory = consumption::tests::scroll_on_cursor().into();
        let scribe = ClientCommand::Spellbook(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(SpellbookCommand::Scribe {
                revision: world.inventory.revision(),
                slot: 2,
                spell_id: 73,
            }),
        );
        testing::run(|out| spellbook.handle(&scribe, &mut world, out))
            .result
            .unwrap();
        let submitted = Instant::now() + SITTING;
        testing::run(|out| spellbook.tick(submitted, &mut world, out))
            .result
            .unwrap();
        let timed_out = submitted + Duration::from_secs(31);
        testing::run(|out| spellbook.tick(timed_out, &mut world, out))
            .result
            .unwrap();
        assert_eq!(spellbook.holds(&world, timed_out), []);
        // The player puts the scroll back in the bag meanwhile.
        let mut inventory = world.inventory.clone();
        let mut scroll = inventory.items()[&InventorySlot(30)].clone();
        scroll.slot = InventorySlot(22);
        inventory.apply(InventoryUpdate::Remove(InventorySlot(30)));
        inventory.apply(InventoryUpdate::Set(vec![scroll]));
        *world.inventory = inventory.into();
        let scribed = Message::Event(WorldEvent::Spell(SpellUpdate::Slot {
            slot: 2,
            spell_id: 73,
            mode: 0,
        }));
        testing::run(|out| spellbook.observe(&scribed, &mut world, out))
            .result
            .unwrap();
        let mut removal = Message::Event(WorldEvent::Inventory(InventoryUpdate::Remove(
            InventorySlot(30),
        )));
        spellbook.explain(&mut removal, &world);
        let Message::Event(WorldEvent::Inventory(update)) = removal else {
            panic!("not an inventory update");
        };
        assert_eq!(update, InventoryUpdate::Invalidated);
        let mut inventory = world.inventory.clone();
        inventory.apply(update);
        assert!(inventory.stale());
        // Its custody is spent; a later cursor removal is just a removal.
        let mut removal = Message::Event(WorldEvent::Inventory(InventoryUpdate::Remove(
            InventorySlot(30),
        )));
        spellbook.explain(&mut removal, &world);
        assert!(matches!(
            removal,
            Message::Event(WorldEvent::Inventory(InventoryUpdate::Remove(
                InventorySlot(30)
            )))
        ));
    }

    /// Player 7 with a scroll for spell 73 on the cursor and its scribe
    /// into book slot 2 sent.
    fn scribe_sent() -> (Spellbook, World, ClientCommand) {
        let (mut spellbook, mut world) = admitted(None);
        *world.inventory = consumption::tests::scroll_on_cursor().into();
        let scribe = ClientCommand::Spellbook(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(SpellbookCommand::Scribe {
                revision: world.inventory.revision(),
                slot: 2,
                spell_id: 73,
            }),
        );
        testing::run(|out| spellbook.handle(&scribe, &mut world, out))
            .result
            .unwrap();
        let output = testing::run(|out| spellbook.tick(Instant::now() + SITTING, &mut world, out));
        output.result.unwrap();
        assert_eq!(output.sent.len(), 1);
        (spellbook, world, scribe)
    }

    fn level_refusal() -> Message {
        Message::BookLevelRefused {
            arguments: vec!["5".into(), "Synthetic spell".into()],
        }
    }

    fn refused(arguments: &str) -> BookActionStatus {
        BookActionStatus::Rejected(format!("server line 12048 ({arguments})"))
    }

    #[test]
    fn the_servers_level_refusal_ends_a_scribe_and_frees_the_cursor() {
        let (mut spellbook, mut world, scribe) = scribe_sent();
        assert_eq!(
            spellbook.holds(&world, Instant::now()),
            [
                (Resource::Inventory, "Wait for scribing to finish"),
                (Resource::Spellbook, "Wait for the current spellbook change")
            ]
        );
        // EQEmu's OPMemorizeSpell answers only with SPELL_LEVEL_TO_LOW.
        let mut line = vec![0; 12];
        line[4..8].copy_from_slice(&spells::LEVEL_REFUSAL.to_le_bytes());
        line[8..12].copy_from_slice(&13u32.to_le_bytes());
        line.extend_from_slice(b"255\0Synthetic song\0\0");
        let messages = eq_network_game::message::titanium(spells::TITANIUM_FORMATTED_OPCODE, &line);
        assert!(
            matches!(&messages[..], [Message::BookLevelRefused { arguments }] if arguments == &["255", "Synthetic song"])
        );
        let output = testing::run(|out| spellbook.observe(&messages[0], &mut world, out));
        output.result.unwrap();
        assert_eq!(statuses(&output.events), [&refused("255, Synthetic song")]);
        assert!(
            spellbook.holds(&world, Instant::now()).is_empty(),
            "a hold remains: {:?}",
            spellbook.holds(&world, Instant::now())
        );
        // The scroll is still the player's: a later removal is not the
        // server using it up.
        let mut removal = Message::Event(WorldEvent::Inventory(InventoryUpdate::Remove(
            InventorySlot(30),
        )));
        spellbook.explain(&mut removal, &world);
        assert!(matches!(
            removal,
            Message::Event(WorldEvent::Inventory(InventoryUpdate::Remove(
                InventorySlot(30)
            )))
        ));
        // A refusal answered the request, so the same scribe can go again.
        assert!(!spellbook.answers.ambiguous(&scribe));
        let output = testing::run(|out| spellbook.handle(&scribe, &mut world, out));
        output.result.unwrap();
        assert_eq!(statuses(&output.events), [&BookActionStatus::Preparing]);
    }

    #[test]
    fn the_servers_level_refusal_ends_a_memorization() {
        let (mut spellbook, mut world) = memorizing();
        let output = testing::run(|out| spellbook.tick(Instant::now() + SITTING, &mut world, out));
        output.result.unwrap();
        assert_eq!(output.sent.len(), 1);
        let output = testing::run(|out| spellbook.observe(&level_refusal(), &mut world, out));
        output.result.unwrap();
        assert_eq!(statuses(&output.events), [&refused("5, Synthetic spell")]);
        assert_eq!(spellbook.holds(&world, Instant::now()), []);
        assert!(!spellbook.answers.ambiguous(&memorize(2)));
    }

    #[test]
    fn a_level_refusal_with_nothing_outstanding_changes_nothing() {
        // Nothing sent yet: the player is still sitting.
        let (mut spellbook, mut world) = memorizing();
        let output = testing::run(|out| spellbook.observe(&level_refusal(), &mut world, out));
        output.result.unwrap();
        assert!(output.events.is_empty());
        assert_eq!(
            spellbook.holds(&world, Instant::now()),
            [(Resource::Spellbook, "Wait for the current spellbook change")]
        );
        // A confirmed scribe awaiting its cursor removal keeps custody.
        let (mut spellbook, mut world, _) = scribe_sent();
        let answer = Message::Event(WorldEvent::Spell(SpellUpdate::Slot {
            slot: 2,
            spell_id: 73,
            mode: 0,
        }));
        testing::run(|out| spellbook.observe(&answer, &mut world, out))
            .result
            .unwrap();
        let output = testing::run(|out| spellbook.observe(&level_refusal(), &mut world, out));
        output.result.unwrap();
        assert!(output.events.is_empty());
        assert_eq!(
            spellbook.holds(&world, Instant::now()),
            [
                (Resource::Inventory, "Wait for scribing to finish"),
                (Resource::Spellbook, "Wait for the current spellbook change")
            ]
        );
    }

    #[test]
    fn book_edits_need_an_idle_admitted_book() {
        let now = Instant::now();
        let book = book(Some(42));
        for command in [
            ClientCommand::Spellbook(
                Stamp {
                    session_id: 7,
                    created: now,
                }
                .on(SpellbookCommand::Swap {
                    from: 0,
                    to: 1,
                    from_spell: 42,
                    to_spell: None,
                }),
            ),
            ClientCommand::Spellbook(
                Stamp {
                    session_id: 7,
                    created: now,
                }
                .on(SpellbookCommand::Delete {
                    slot: 0,
                    spell_id: 42,
                }),
            ),
        ] {
            assert!(edit_request(&command, Some(&book), false).is_ok());
            assert!(edit_request(&command, Some(&book), true).is_err());
            assert!(edit_request(&command, None, false).is_err());
        }
    }

    #[test]
    fn fast_memorization_skips_local_delay_but_keeps_book_and_reply_authority() {
        let (mut spellbook, mut world) = admitted(Some(73));
        let option = ClientCommand::Spellbook(Stamp::now(5).on(SpellbookCommand::SetOptions {
            memorize_without_sitting: true,
        }));
        let output = testing::run(|out| {
            spellbook.handle(&option, &mut world, out)?;
            spellbook.handle(&memorize(2), &mut world, out)
        });
        output.result.unwrap();
        assert_eq!(output.sent, [spells::titanium_memorize(2, 73)]);
        assert!(spellbook.pending.is_none());
        assert!(
            spellbook.answers.outstanding(),
            "submission is not a confirmed gem change"
        );
        assert_eq!(
            statuses(&output.events),
            [
                &BookActionStatus::Preparing,
                &BookActionStatus::AwaitingReply
            ]
        );
        let (mut spellbook, mut world) = admitted(None);
        spellbook.memorize_without_sitting = true;
        let output = testing::run(|out| spellbook.handle(&memorize(2), &mut world, out));
        output.result.unwrap();
        assert_eq!(output.sent, []);
        assert!(!spellbook.answers.outstanding());
    }

    #[test]
    fn disabling_fast_memorization_restores_preparation_and_scribing_is_unchanged() {
        let (mut spellbook, mut world) = admitted(Some(73));
        spellbook.memorize_without_sitting = true;
        let output = testing::run(|out| {
            spellbook.handle(
                &ClientCommand::Spellbook(Stamp::now(5).on(SpellbookCommand::SetOptions {
                    memorize_without_sitting: false,
                })),
                &mut world,
                out,
            )?;
            spellbook.handle(&memorize(2), &mut world, out)
        });
        output.result.unwrap();
        assert_eq!(
            output.sent,
            [eq_network_game::command::titanium_posture(7, Posture::Sitting).unwrap()]
        );
        assert_eq!(spellbook.pending.as_ref().unwrap().delay, SITTING);
        let output = testing::run(|out| {
            spellbook.handle(
                &ClientCommand::Spellbook(Stamp::now(5).on(SpellbookCommand::SetOptions {
                    memorize_without_sitting: true,
                })),
                &mut world,
                out,
            )
        });
        output.result.unwrap();
        assert!(spellbook.pending.is_none());
        assert_eq!(output.sent, []);
        let (mut spellbook, mut world) = admitted(None);
        spellbook.memorize_without_sitting = true;
        *world.inventory = consumption::tests::scroll_on_cursor().into();
        let scribe = ClientCommand::Spellbook(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(SpellbookCommand::Scribe {
                revision: world.inventory.revision(),
                slot: 0,
                spell_id: 73,
            }),
        );
        let output = testing::run(|out| spellbook.handle(&scribe, &mut world, out));
        output.result.unwrap();
        assert_eq!(
            output.sent,
            [eq_network_game::command::titanium_posture(7, Posture::Sitting).unwrap()]
        );
        assert_eq!(
            spellbook.pending.as_ref().unwrap().delay,
            titanium_scribe_wait()
        );
    }

    #[test]
    fn a_titanium_scribe_goes_out_at_the_gauges_31st_draw_at_60_a_second() {
        assert_eq!(titanium_scribe_wait(), Duration::from_secs(31) / 60);
        let (mut spellbook, mut world) = admitted(None);
        *world.inventory = consumption::tests::scroll_on_cursor().into();
        let scribe = ClientCommand::Spellbook(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(SpellbookCommand::Scribe {
                revision: world.inventory.revision(),
                slot: 2,
                spell_id: 73,
            }),
        );
        testing::run(|out| spellbook.handle(&scribe, &mut world, out))
            .result
            .unwrap();
        let started = spellbook.pending.as_ref().unwrap().started;
        // The 30th draw leaves 2 on the gauge: nothing yet.
        let early = started + Duration::from_secs(30) / 60;
        let output = testing::run(|out| spellbook.tick(early, &mut world, out));
        output.result.unwrap();
        assert_eq!(output.sent, []);
        let output =
            testing::run(|out| spellbook.tick(started + titanium_scribe_wait(), &mut world, out));
        output.result.unwrap();
        assert_eq!(output.sent.len(), 1);
        // The Mac-era program's wait isn't read: it keeps this library's.
        let (mut spellbook, mut world) = admitted(None);
        *world.inventory = consumption::tests::scroll_on_cursor().into();
        testing::run_on(&super::super::wire::EqMac, |out| {
            spellbook.handle(&scribe, &mut world, out)
        })
        .result
        .unwrap();
        assert_eq!(spellbook.pending.as_ref().unwrap().delay, SITTING);
    }

    #[test]
    fn a_timed_out_forget_does_not_own_the_next_edit_on_the_same_gem() {
        let mut character = super::super::character::Character::default();
        let (mut spellbook, mut world) = admitted(Some(73));
        spellbook.memorize_without_sitting = true;
        let mut player = world.player.as_ref().unwrap().clone();
        player.memorized_spells[2] = Some(73);
        world.player.admit(player);
        let forget = |spell_id| {
            ClientCommand::Spellbook(
                Stamp {
                    session_id: 5,
                    created: Instant::now(),
                }
                .on(SpellbookCommand::Forget { gem: 2, spell_id }),
            )
        };
        let output = testing::run(|out| spellbook.handle(&forget(73), &mut world, out));
        output.result.unwrap();
        assert_eq!(output.sent.len(), 1);
        assert_eq!(statuses(&output.events), [&BookActionStatus::Submitted]);

        let late = Instant::now() + Duration::from_secs(31);
        let output = testing::run(|out| spellbook.tick(late, &mut world, out));
        output.result.unwrap();
        assert_eq!(output.sent, []);
        assert_eq!(statuses(&output.events), [&BookActionStatus::Unconfirmed]);
        assert_eq!(spellbook.holds(&world, late), []);

        let refresh = |spellbook: &mut Spellbook,
                       character: &mut super::super::character::Character,
                       world: &mut World,
                       spell_id,
                       mode| {
            let update = Message::Event(WorldEvent::Spell(SpellUpdate::Slot {
                slot: 2,
                spell_id,
                mode,
            }));
            let output = testing::run(|out| {
                character.observe(&update, world, out)?;
                spellbook.observe(&update, world, out)
            });
            output.result.unwrap();
            output.events
        };
        let _ = refresh(&mut spellbook, &mut character, &mut world, 74, 1);
        assert_eq!(world.player.as_ref().unwrap().memorized_spells[2], Some(74));
        let refused = testing::run(|out| spellbook.handle(&forget(74), &mut world, out));
        refused.result.unwrap();
        assert_eq!(refused.sent, []);
        assert!(matches!(
            statuses(&refused.events)[..],
            [BookActionStatus::Rejected(_)]
        ));

        assert!(refresh(&mut spellbook, &mut character, &mut world, 73, 2).is_empty());
        assert_eq!(world.player.as_ref().unwrap().memorized_spells[2], None);
        let output = testing::run(|out| spellbook.handle(&memorize(2), &mut world, out));
        output.result.unwrap();
        assert_eq!(output.sent.len(), 1);
        assert_eq!(
            statuses(&output.events),
            [
                &BookActionStatus::Preparing,
                &BookActionStatus::AwaitingReply
            ]
        );
        for spell_id in [73, 73, 0xffff] {
            assert!(refresh(&mut spellbook, &mut character, &mut world, spell_id, 2).is_empty());
            assert_eq!(world.player.as_ref().unwrap().memorized_spells[2], None);
            assert!(spellbook.answers.outstanding());
        }
        let settled = refresh(&mut spellbook, &mut character, &mut world, 73, 1);
        assert_eq!(statuses(&settled), [&BookActionStatus::Confirmed]);
        assert_eq!(spellbook.holds(&world, late), []);
        assert_eq!(world.player.as_ref().unwrap().memorized_spells[2], Some(73));
    }

    #[test]
    fn a_live_forget_matches_the_requested_spell_or_an_empty_sentinel() {
        for confirmation in [73, 0xffff] {
            let (mut spellbook, mut world) = admitted(Some(73));
            world.player.corrected().unwrap().memorized_spells[2] = Some(73);
            let command = ClientCommand::Spellbook(
                Stamp {
                    session_id: 5,
                    created: Instant::now(),
                }
                .on(SpellbookCommand::Forget {
                    gem: 2,
                    spell_id: 73,
                }),
            );
            testing::run(|out| spellbook.handle(&command, &mut world, out))
                .result
                .unwrap();
            let update = Message::Event(WorldEvent::Spell(SpellUpdate::Slot {
                slot: 2,
                spell_id: 74,
                mode: 2,
            }));
            let output = testing::run(|out| spellbook.observe(&update, &mut world, out));
            output.result.unwrap();
            assert!(output.events.is_empty());
            assert!(spellbook.answers.outstanding());
            let update = Message::Event(WorldEvent::Spell(SpellUpdate::Slot {
                slot: 2,
                spell_id: confirmation,
                mode: 2,
            }));
            let output = testing::run(|out| spellbook.observe(&update, &mut world, out));
            output.result.unwrap();
            assert_eq!(statuses(&output.events), [&BookActionStatus::Confirmed]);
        }
    }

    #[test]
    fn both_prepared_and_fast_memorization_retain_stun_gates() {
        for fast in [false, true] {
            let (mut spellbook, mut world) = admitted(Some(73));
            spellbook.memorize_without_sitting = fast;
            testing::run(|out| {
                super::super::control::Stuns::observe_at(
                    &Message::Event(WorldEvent::Stun(None)),
                    Instant::now(),
                    &mut world,
                    out,
                )
            })
            .result
            .unwrap();
            let output = testing::run(|out| spellbook.handle(&memorize(2), &mut world, out));
            output.result.unwrap();
            assert_eq!(output.sent, []);
            assert!(matches!(
                statuses(&output.events)[..],
                [BookActionStatus::Rejected(_)]
            ));
        }
    }

    #[test]
    fn a_waiting_request_is_checked_against_the_book_when_it_goes_out() {
        let now = Instant::now();
        let pending = PendingBookAction {
            started: now,
            requires_sitting: true,
            delay: SITTING,
            memorization: None,
            intent: BookIntent::Memorize {
                gem: 2,
                spell_id: 73,
            },
        };
        assert!(!pending.ready(now));
        assert!(!pending.ready(now + Duration::from_millis(4999)));
        assert!(pending.ready(now + SITTING));
        assert!(!pending.ready(now.checked_sub(Duration::from_secs(1)).unwrap()));
        let mut book = book(Some(73));
        let inventory = Inventory::default();
        assert_eq!(
            pending.request(&book, &inventory).unwrap(),
            Request::Memorize {
                gem: 2,
                spell_id: 73
            }
        );
        book.apply(&SpellUpdate::Slot {
            slot: 0,
            spell_id: 0xffff,
            mode: 0,
        });
        assert!(pending.request(&book, &inventory).is_err());
    }
}
