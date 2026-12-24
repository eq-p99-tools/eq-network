//! Casting: spells from the memorized gems and items' click effects, each held
//! until the server answers it.
use super::{
    actions::Resource,
    feature::{Feature, Handled, Out, Refused, World},
    ClientCommand, ClientEvent,
};
use anyhow::Result;
use eq_network_game::buffs::BuffCommand;
use eq_network_game::inventory::InventoryAnswer;
use eq_network_game::inventory::InventoryCommand;
use eq_network_game::{
    bandolier::BeltUse,
    inventory::{InventorySlot, ItemUse},
    message::Message,
    request::Request,
    spells::{SpellUpdate, ITEM_CAST_SLOT},
    world::{PostureState, WorldEvent},
};
use eq_network_game::{spells::CastCommand, stamp::Stamp, stamp::Stamped};
use eq_network_game::{
    spells::{CastAnswer, CastProducerKey, CastProducerOutcome},
    stamp::Admitted,
};
use std::time::{Duration, Instant};

mod disciplines;
mod knights;
pub(super) mod producer;
mod stopped;
use eq_network_game::knights::KnightAbility;

/// This library's words for a cast refused while the player lies.
const LYING: &str = "You can't cast lying down";

/// Local retry policy, not a protocol timeout. Never resends a request automatically.
const ACK_TIMEOUT: Duration = Duration::from_secs(5);

/// The server answers two requests about as far apart as they were sent. This
/// is how much later than that the second answer may still come.
const ANSWER_SPREAD: Duration = Duration::from_millis(250);

/// The longest a cast waits for its own answer after one came that a stopped
/// cast may have had.
const SHARED_ANSWER_WAIT: Duration = Duration::from_secs(1);

/// Whether a cast or an item's effect may be aimed at this spawn: the player,
/// one the player can see, or none at all (0), which the Titanium program
/// sends where nothing is targeted (0x413605, read R48b a). What a spell
/// needs of its target is the host's to judge from its spell data.
fn target_available(world: &World, target_id: u16) -> bool {
    target_id == 0 || world.visible(target_id)
}

/// The line the program refuses a cast with while the player lies, if it
/// does (read R19 d and R19cd 2): every spell cast passes 0x411f3d's
/// posture check, gems and the knights' specials read, item clicks inferred.
/// The program lets a spell whose record sets its byte at +0x1fc through;
/// the session has no spell table, so it refuses every one (stricter;
/// recording checklist 6.455). A discipline is not refused: no posture
/// check was found on its path (6.455).
fn lying_refusal(world: &World, out: &Out<'_, '_>) -> Option<u32> {
    out.wire
        .dialect()
        .lying()
        .casting_refusal
        .filter(|_| world.posture.current() == Some(PostureState::Lying))
}

/// Reports only cast rejections, preserving the caller's admission for host filtering.
pub(super) fn rejected(command: &ClientCommand, reason: &str) -> Option<crate::world::WorldEvent> {
    let (session_id, spell_id) = match *command {
        ClientCommand::Casting(Stamped {
            stamp: Stamp { session_id, .. },
            command: CastCommand::Spell { spell_id, .. } | CastCommand::Discipline { spell_id, .. },
        }) => (session_id, spell_id),
        ClientCommand::Casting(Stamped {
            stamp: Stamp { session_id, .. },
            command: CastCommand::KnightAbility { ability, .. },
        }) => (session_id, ability.spell()),
        _ => return None,
    };
    Some(crate::world::WorldEvent::CastAnswer(Admitted {
        session_id,
        event: CastAnswer::Rejected {
            spell_id,
            reason: reason.into(),
            string_id: None,
        },
    }))
}

enum Phase {
    Awaiting {
        spell: u32,
        submitted: Instant,
        shared: Option<Shared>,
    },
    /// The server began a cast: the spell it names, and the one asked for,
    /// which it can name differently. TAKP begins a Luclin port as spell
    /// 2935 (`Mob::DoCastSpell`) and ends it naming the port.
    Casting { spell: u32, requested: Option<u32> },
}

/// Answers that came while a cast waited for its first, and that are either a
/// stopped cast's or this cast's refusal.
struct Shared {
    answers: Vec<SpellUpdate>,
    /// Once the cast has had no other answer by then, they were its own.
    until: Instant,
}

#[derive(Clone, Copy)]
pub(super) enum Source {
    Gem(u8),
    Item,
    /// An item used from the potion belt, answered on its own slot.
    Belt,
    Knight(KnightAbility),
    Discipline,
}

impl Source {
    /// Match a different server spell ID only for the knight request that
    /// can receive that rank.
    fn matches_rank(source: Option<Self>, spell: u32) -> bool {
        matches!(source, Some(Self::Knight(ability)) if ability.matches_spell(spell))
    }

    fn accepts_refresh(source: Option<Self>, slot: u32) -> bool {
        source.is_none_or(|source| match source {
            Self::Gem(gem) => slot == u32::from(gem),
            Self::Item => slot == u32::from(ITEM_CAST_SLOT),
            // Only the belt's own slot is this cast's (6.568 B5).
            Self::Belt => slot == u32::from(eq_network_game::spells::BELT_CAST_SLOT),
            // EQEmu's ServerToTitaniumCastingSlot falls back to the
            // discipline slot for its internal Ability slot.
            Self::Knight(_) => {
                slot == u32::from(eq_network_game::knights::CAST_SLOT)
                    || slot == u32::from(eq_network_game::disciplines::CAST_SLOT)
            }
            Self::Discipline => slot == u32::from(eq_network_game::disciplines::CAST_SLOT),
        })
    }
}

#[derive(Default)]
pub(super) struct CastGuard {
    phase: Option<Phase>,
    source: Option<Source>,
    luclin_port_begins: bool,
    /// Request provenance survives the acknowledgement wait without holding casting.
    unconfirmed: Option<(u32, Option<Source>)>,
    stopped: stopped::StoppedCasts,
    /// The connection's round trip when the last request went out: zero where
    /// it isn't measured.
    round_trip: Duration,
}

impl CastGuard {
    /// Whether the shared action table refuses this command while a cast is held;
    /// movement and posture interruption stay available.
    #[cfg(test)]
    pub fn blocks(&self, command: &ClientCommand) -> bool {
        self.active()
            && super::actions::needs(command)
                .iter()
                .any(|resource| matches!(resource, Resource::Casting | Resource::CastingCourtesy))
    }

    /// A duration reaching zero does not authorize another cast: await a server result.
    pub fn active(&self) -> bool {
        self.phase.is_some()
    }

    /// What a cast in flight holds.
    pub fn hold(&self) -> Option<(Resource, &'static str)> {
        self.active().then_some((
            Resource::Casting,
            "Wait for the current cast to finish or interrupt it",
        ))
    }

    /// Records a request only after successful transport submission.
    pub fn submitted(&mut self, spell: u32, source: Option<Source>, now: Instant) {
        self.phase = Some(Phase::Awaiting {
            spell,
            submitted: now,
            shared: None,
        });
        self.source = source;
        self.unconfirmed = None;
        self.stopped.submitted(spell, now);
    }

    /// The spell named by the current hold.
    fn held_spell(&self) -> Option<u32> {
        match self.phase {
            Some(Phase::Awaiting { spell, .. } | Phase::Casting { spell, .. }) => Some(spell),
            None => None,
        }
    }

    /// The unacknowledged request, distinct from a server-confirmed cast.
    pub fn pending(&self) -> Option<u32> {
        match self.phase {
            Some(Phase::Awaiting { spell, .. }) => Some(spell),
            _ => None,
        }
    }

    /// Lets go of the held cast as a song stop goes out, and keeps it and the
    /// song apart from the next cast. Says which cast was held.
    fn stop(&mut self, song: u32, now: Instant) -> Option<u32> {
        if !self.answers(song) {
            self.stopped.stop(
                stopped::StoppedCast {
                    spell: song,
                    requested: None,
                    source: None,
                    start_owed: false,
                    asked: now,
                },
                now,
            );
        }
        let (spell, requested, start_owed, asked) = match self.phase {
            Some(Phase::Awaiting {
                spell, submitted, ..
            }) => (spell, None, true, submitted),
            Some(Phase::Casting { spell, requested }) => (spell, requested, false, now),
            None => return None,
        };
        self.stopped.stop(
            stopped::StoppedCast {
                spell,
                requested,
                source: self.source,
                start_owed,
                asked,
            },
            now,
        );
        self.release();
        Some(spell)
    }

    /// Allows a fresh user attempt after silence; ordinary begun casts stay held.
    pub fn expire(&mut self, now: Instant) -> Option<u32> {
        self.stopped.expire(now);
        let Some(Phase::Awaiting {
            spell, submitted, ..
        }) = self.phase
        else {
            return None;
        };
        if now.saturating_duration_since(submitted) < ACK_TIMEOUT {
            return None;
        }
        let source = self.source;
        self.release();
        self.unconfirmed = Some((spell, source));
        Some(spell)
    }

    /// Why this update is kept from the host and the rest of the session: it
    /// is the answer to a cast that a song stop let go of, and would be taken
    /// for the cast sent since.
    fn withholds(
        &mut self,
        own_id: u16,
        update: &SpellUpdate,
        now: Instant,
    ) -> Option<&'static str> {
        match *update {
            SpellUpdate::Began {
                caster_id,
                spell_id,
                ..
            } if caster_id == own_id => self
                .stopped
                .takes_start(u32::from(spell_id))
                .then_some("the start of a cast let go by a song stop"),
            // These name no cast.
            SpellUpdate::Interrupted { caster_id, .. } if caster_id == u32::from(own_id) => {
                self.withholds_unnamed(update, now)
            }
            SpellUpdate::Mana {
                spell_id: u32::MAX,
                keep_casting: false,
            } => self.withholds_unnamed(update, now),
            SpellUpdate::Mana {
                spell_id,
                keep_casting: false,
            } => {
                let asked = self.stopped.takes_end(spell_id, None)?;
                if self.awaits(spell_id) {
                    self.share(update, asked, now);
                } else {
                    // This end tells whose the ones that named none were.
                    self.unshare();
                }
                Some(STOPPED_CASTS_END)
            }
            // Another spell's refresh still says when its own gem is ready.
            SpellUpdate::BarRefresh { slot, spell_id, .. } => {
                let asked = self.stopped.takes_end(spell_id, Some(slot))?;
                if !self.awaits(spell_id) {
                    return None;
                }
                self.share(update, asked, now);
                Some(STOPPED_CASTS_END)
            }
            _ => None,
        }
    }

    fn withholds_unnamed(&mut self, update: &SpellUpdate, now: Instant) -> Option<&'static str> {
        self.pending()?;
        let asked = self.stopped.may_answer()?;
        self.share(update, asked, now);
        Some(STOPPED_CASTS_END)
    }

    /// Whether the cast held waits for its first answer, and this spell's
    /// could be it.
    fn awaits(&self, spell: u32) -> bool {
        self.pending().is_some() && self.answers(spell)
    }

    /// Keeps an answer that is a stopped cast's, whose request went out at
    /// `asked`, or else the refusal of the cast held. If it is the stopped
    /// one's, the held cast's own follows it as the requests did, and no sooner
    /// than a round trip after the press.
    fn share(&mut self, update: &SpellUpdate, asked: Instant, now: Instant) {
        if let Some(Phase::Awaiting {
            submitted, shared, ..
        }) = &mut self.phase
        {
            let apart = submitted.saturating_duration_since(asked) + ANSWER_SPREAD;
            let soonest = *submitted + self.round_trip + ANSWER_SPREAD;
            let until = (now + apart).max(soonest).min(now + SHARED_ANSWER_WAIT);
            let shared = shared.get_or_insert_with(|| Shared {
                answers: Vec::new(),
                until,
            });
            shared.answers.push(update.clone());
            shared.until = until;
        }
    }

    fn unshare(&mut self) {
        if let Some(Phase::Awaiting { shared, .. }) = &mut self.phase {
            *shared = None;
        }
    }

    /// The answers kept from the session that were the held cast's after all,
    /// since no other came in time: the server refused it. From here on nothing
    /// that could be this cast's is a stopped one's.
    fn own_answers(&mut self, now: Instant) -> Vec<SpellUpdate> {
        let Some(Phase::Awaiting { spell, shared, .. }) = &mut self.phase else {
            return Vec::new();
        };
        let Some(shared) = shared.take_if(|shared| now >= shared.until) else {
            return Vec::new();
        };
        self.stopped.passed([Some(*spell), None]);
        shared.answers
    }

    /// Whether a result for this spell answers the cast held: the spell
    /// requested, or the one the server began.
    fn answers(&self, spell_id: u32) -> bool {
        match self.phase {
            Some(Phase::Awaiting { spell, .. }) => {
                spell == spell_id || Source::matches_rank(self.source, spell_id)
            }
            Some(Phase::Casting { spell, requested }) => {
                spell == spell_id || requested == Some(spell_id)
            }
            None => false,
        }
    }

    /// Clears state when this character dies or the owning zone session ends.
    pub fn clear(&mut self) {
        self.release();
        self.unconfirmed = None;
        self.stopped.clear();
    }

    /// Settles the observed hold independently of any timed-out request.
    fn release(&mut self) {
        self.phase = None;
        self.source = None;
    }

    fn matches_late_begin(&self, requested: u32, received: u32) -> bool {
        requested == received
            || self.unconfirmed.is_some_and(|(_, source)| Source::matches_rank(source, received))
            // EQMacEmu Mob::DoCastSpell reports IsLuclinPortSpell as 2935.
            // An exact 2935 request is handled by the first comparison.
            || (self.luclin_port_begins && received == 2935 && matches!(requested, 2062 | 2706..=2709))
    }

    /// Follows own starts and interruptions and matching spell results.
    /// Returns the request a start answers after its wait was given up, for the
    /// host to hear before the received update.
    fn observe(&mut self, own_id: u16, update: &SpellUpdate) -> Option<u32> {
        match *update {
            SpellUpdate::Began {
                caster_id,
                spell_id,
                ..
            } if caster_id == own_id => {
                let spell = u32::from(spell_id);
                if let Some((requested, source)) = self
                    .unconfirmed
                    .filter(|&(requested, _)| self.matches_late_begin(requested, spell))
                {
                    self.unconfirmed = None;
                    self.stopped.passed([Some(spell), Some(requested)]);
                    self.source = source;
                    self.phase = Some(Phase::Casting {
                        spell,
                        requested: Some(requested),
                    });
                    return Some(requested);
                }
                let requested = match self.phase {
                    Some(Phase::Awaiting { spell, .. }) => Some(spell),
                    Some(Phase::Casting {
                        spell: active,
                        requested,
                    }) if active == spell => requested,
                    _ => {
                        self.source = None;
                        None
                    }
                };
                self.stopped.passed([Some(spell), requested]);
                self.phase = Some(Phase::Casting { spell, requested });
            }
            SpellUpdate::Interrupted { caster_id, .. } if caster_id == u32::from(own_id) => {
                // This message has no spell ID to settle a timed-out request.
                self.release();
            }
            SpellUpdate::Mana {
                spell_id,
                keep_casting: false,
            } => {
                if self.answers(spell_id) {
                    self.stopped.passed([Some(spell_id), self.held_spell()]);
                    self.release();
                }
                if self.unconfirmed.is_some_and(|(spell, source)| {
                    spell == spell_id || Source::matches_rank(source, spell_id)
                }) {
                    self.unconfirmed = None;
                }
            }
            SpellUpdate::BarRefresh { slot, spell_id, .. } => {
                if self.answers(spell_id) && Source::accepts_refresh(self.source, slot) {
                    self.stopped.passed([Some(spell_id), self.held_spell()]);
                    self.release();
                }
                if self.unconfirmed.is_some_and(|(spell, source)| {
                    (spell == spell_id || Source::matches_rank(source, spell_id))
                        && Source::accepts_refresh(source, slot)
                }) {
                    self.unconfirmed = None;
                }
            }
            _ => (),
        }
        None
    }
}

/// The program's song state (actor +0xf98 and +0x104c, read R16): the spell
/// of the player's own last cast start, and whether an item cast it. No song
/// ends on its own; the server's cast update, a stop, or a new cast ends it.
/// A gem's song is kept only over 100 ms once the player's own cast start
/// says its time. Under the Titanium program's rules (`SongRules`), a
/// forget's answer stops it and a memorize's leaves it (read R49-21c).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Song {
    spell: u32,
    item: bool,
    /// A gem's song whose own cast start has not come yet: only that first
    /// start decides it (6.542).
    awaiting_start: bool,
    /// For an item's song, the host's word from installed spell data on
    /// whether its spell is the class's (`ItemUse::installed_class_spell`);
    /// `None` falls back to the memorized test.
    installed_class_spell: Option<bool>,
}

/// The longest cast the program does not keep as a song: a cast is the
/// song only over 100 ms (0x411f3d, read R16).
const SONG_CAST_MS: u32 = 100;

/// Casts spells and item effects for the player, one at a time.
#[derive(Default)]
pub(super) struct Casting {
    guard: CastGuard,
    awaiting_producer: Option<CastProducerKey>,
    options: eq_network_game::spells::CastingOptions,
    options_at: Option<Instant>,
    song: Option<Song>,
    /// The program's item-cast flag (+0x104c, read R49-21e): an item cast
    /// of over 100 ms is in flight. Under the Titanium rules, the server's
    /// end of it for a Bard's non-song ends the song here.
    item_cast: bool,
    song_rules: SongRules,
    /// The song the host was last told a Bard sings (`eq_network_game::spells::CastAnswer::Singing`).
    told_singing: Option<u32>,
    song_stop: bool,
    cast_stop: bool,
    melody: MelodyUse,
    knights: Option<knights::Reuse>,
    disciplines: disciplines::DisciplineState,
    use_disciplines: DisciplineUse,
    belt_use: BeltUses,
    item_recasts: ItemRecasts,
}

/// The Titanium program's item recast stamps (0x411f3d step 6, set by
/// 0x4bac0d, read R49-34 k): seconds on its wall clock, `time()` at a base
/// tick plus the ticks since. An item with a recast is refused with 0xec
/// until the later of its own stamp and its recast type's.
#[derive(Default)]
struct ItemRecasts {
    /// Each item's stamp from this session's sends, by its slot and item.
    items: std::collections::BTreeMap<(InventorySlot, u32), u64>,
    /// The type timers 0-19.
    types: [u64; ITEM_RECAST_TYPES],
}

/// The program's recast types, 0 to 19 (0x5f0b70).
const ITEM_RECAST_TYPES: usize = 20;

impl ItemRecasts {
    /// When the item may be used again: the later of the server's own
    /// stamp for the instance ([I]: that the serialized recast timestamp is
    /// the program's item +0x54), this session's stamp for it, and its
    /// type's.
    fn ready(&self, slot: InventorySlot, item: &eq_network_game::inventory::InventoryItem) -> u64 {
        let Some(effect) = item.activation.effect.as_ref() else {
            return 0;
        };
        let own = self
            .items
            .get(&(slot, item.details.id))
            .copied()
            .unwrap_or(0);
        let kind = usize::try_from(effect.recast_type)
            .ok()
            .and_then(|kind| self.types.get(kind))
            .copied()
            .unwrap_or(0);
        u64::from(item.activation.recast_timestamp)
            .max(own)
            .max(kind)
    }

    /// The program stamps the item and its type at the send: now plus the
    /// recast delay.
    fn sent(
        &mut self,
        slot: InventorySlot,
        item: &eq_network_game::inventory::InventoryItem,
        now: u64,
    ) {
        let Some(effect) = item.activation.effect.as_ref() else {
            return;
        };
        if effect.recast_delay_seconds == 0 {
            return;
        }
        let ready = now + u64::from(effect.recast_delay_seconds);
        self.items.insert((slot, item.details.id), ready);
        if let Some(kind) = usize::try_from(effect.recast_type)
            .ok()
            .and_then(|kind| self.types.get_mut(kind))
        {
            *kind = ready;
        }
    }
}

/// The program's wall clock in seconds (0x576e80).
fn wall_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// The program's line for an item used before its recast (colour 0x121).
const ITEM_RECAST_LINE: u32 = 0xec;

/// Which wire's disciplines the server type takes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum DisciplineUse {
    #[default]
    Unoffered,
    /// The listed spells, cast with the discipline slot (read R48).
    Titanium,
    /// Any spell the host names, in the same packet; the server alone judges
    /// it ([`ServerRules::disciplines_by_name`](eq_network_game::server_rules::ServerRules::disciplines_by_name)).
    TitaniumByName,
    /// TAKP's and Quarm's numbered `OP_Discipline` (6.603 G1).
    EqMac,
}

/// Whose program's song rules the session follows (read R49-21; 6.442,
/// 6.542).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum SongRules {
    /// Today's holds: a song holds what any cast holds, a gem click casts,
    /// and the spell book's answers leave the song alone. The Mac-era
    /// program is unread.
    #[default]
    Held,
    /// The Titanium program's (read R49-21): a song holds nothing a song
    /// doesn't, a gem click stops it and casts nothing, a forget's answer
    /// stops it, and an item cast goes alongside it.
    Titanium,
}

/// Whether the server type takes a Bard's `/melody` (read R49-33 c).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum MelodyUse {
    #[default]
    Unoffered,
    Offered,
}

/// Whether the server type takes items used from the potion belt (6.568).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum BeltUses {
    #[default]
    Unoffered,
    Offered,
}

const BARD_CLASS: u32 = 8;

/// What became of an item use, as the host is told.
fn item_use_answer(
    session_id: u64,
    request_id: u64,
    error: Option<String>,
    string_id: Option<u32>,
) -> ClientEvent {
    ClientEvent::World(WorldEvent::InventoryAnswer(Admitted {
        session_id,
        event: InventoryAnswer::ItemUse {
            request_id,
            error,
            string_id,
        },
    }))
}

impl Casting {
    pub(super) fn with_song_stop() -> Self {
        Self {
            song_stop: true,
            ..Self::default()
        }
    }

    /// Titanium policies with the class ability casting slot.
    pub(super) fn with_titanium_combat(
        song_stop: bool,
        knight_estimate: impl Into<Option<Duration>>,
    ) -> Self {
        let mut casting = if song_stop {
            Self::with_song_stop()
        } else {
            Self::default()
        };
        casting.knights = knight_estimate.into().map(knights::Reuse::new);
        casting.use_disciplines = DisciplineUse::Titanium;
        casting.song_rules = SongRules::Titanium;
        casting
    }

    /// Takes a Titanium discipline whether the server listed it or not, where
    /// the server's rules say so.
    pub(super) fn with_disciplines_by_name(mut self, by_name: bool) -> Self {
        if by_name {
            self.use_disciplines = DisciplineUse::TitaniumByName;
        }
        self
    }

    /// Takes TAKP's and Quarm's `/disc` by number, from their own
    /// `Handle_OP_Discipline` (6.603 G1, source-derived, not yet live).
    pub(super) fn with_eqmac_disciplines(mut self) -> Self {
        self.use_disciplines = DisciplineUse::EqMac;
        self
    }

    /// Offers Titanium's `/stopcast`, ending a cast without moving. Both
    /// Titanium policies offer it; deployed P99 verification remains pending.
    pub(super) fn with_cast_stop(mut self) -> Self {
        self.cast_stop = true;
        self
    }

    /// Offers a Bard's `/melody` (read R49-33 c), which the host runs with
    /// `StopSong` and gem casts. The Titanium server types (P99 and stock
    /// `EQEmu`) take it; the Mac-era program is unread.
    pub(super) fn with_melody(mut self) -> Self {
        self.melody = MelodyUse::Offered;
        self
    }

    /// Takes items used from the potion belt, once its live rows pass
    /// (6.568); P99 never.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "offered on stock EQEmu once rows 6.568 pass")
    )]
    pub(super) fn with_belt_use(mut self) -> Self {
        self.belt_use = BeltUses::Offered;
        self
    }

    /// Takes the start of some Luclin ports under another number, where the
    /// server sends it so.
    pub(super) fn with_luclin_port_begins(renamed: bool) -> Self {
        Self {
            guard: CastGuard {
                luclin_port_begins: renamed,
                ..CastGuard::default()
            },
            ..Self::default()
        }
    }

    /// Installs only a current admission's latest local choice, then reports it.
    fn set_options(
        &mut self,
        stamp: Stamp,
        request_id: u64,
        act_while_casting: bool,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        if stamp.session_id != world.session_id() {
            return Err(Refused::because("That was meant for an earlier zone visit").into());
        }
        if self
            .options_at
            .is_some_and(|applied| stamp.created < applied)
        {
            return Err(
                Refused::because("A newer casting option request was already applied").into(),
            );
        }
        self.options.act_while_casting = act_while_casting;
        self.options_at = Some(stamp.created);
        out.log
            .send(ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                session_id: world.session_id(),
                event: CastAnswer::OptionsApplied {
                    request_id,
                    options: self.options,
                },
            })))?;
        Ok(())
    }

    /// Stops a Bard's song as the program does (0x47020e, 0x40f06d mode 0;
    /// read R16): a song of the class's spell, from a gem or an item, sends
    /// the empty stop and ends here, whatever else is being cast; another
    /// song, from an item, ends here only; with no song nothing happens.
    /// Other classes stop nothing.
    fn stop_song(&mut self, world: &World, out: &mut Out<'_, '_>) -> Result<()> {
        if !self.song_stop {
            return out
                .log
                .diagnostic("Stopping songs is unavailable on this server".into());
        }
        if world
            .player
            .as_ref()
            .is_none_or(|p| p.class != Some(BARD_CLASS))
        {
            return out.log.diagnostic("Only Bards can stop a song".into());
        }
        let Some(song) = self.song else {
            return out.log.diagnostic("No song is playing".into());
        };
        if !class_song(song, world) {
            // Not a song by the program's test (0x40db0b), so 0x40f06d
            // takes its non-song path: no send and no line (read R49-21e).
            self.song = None;
            self.item_cast = false;
            return out
                .log
                .diagnostic("A song not of the class stops here only; nothing is sent".into());
        }
        out.request_or_end(&Request::StopSong)?;
        self.song = None;
        self.item_cast = false;
        self.report_song_stopped(song, world, out)?;
        // The program forgets the cast here too (0x40f06d), so the next one
        // waits for no answer to this one.
        let released = self.guard.stop(song.spell, out.now);
        report_unconfirmed_stop(world.session_id(), released, out)?;
        producer::settle(
            world.session_id(),
            self.awaiting_producer.take(),
            CastProducerOutcome::Unconfirmed,
            out.log,
        )
    }

    /// Titanium's `/stopcast` (0x46a75a, read R45): with the player's own
    /// spawn present, a Bard stops the song as `/stopsong` does, and anyone
    /// else sends the empty `OP_ManaChange`, the same body as the song stop.
    /// The cast ends when the server answers (R25), as before. Without the
    /// own spawn the host shows the program's line. The program also
    /// refuses a mounted player, which this doesn't decode: the host must
    /// refuse `/stopcast` for one (6.487).
    fn stop_cast(&mut self, world: &World, out: &mut Out<'_, '_>) -> Result<()> {
        if !self.cast_stop {
            return out
                .log
                .diagnostic("Stopping casts is unavailable on this server".into());
        }
        let Some(player) = world.player.as_ref().filter(|_| world.own_spawn.is_some()) else {
            return out
                .log
                .diagnostic("No own spawn to stop casting; nothing is sent".into());
        };
        if player.class == Some(BARD_CLASS) {
            return self.stop_song(world, out);
        }
        out.request_or_end(&Request::StopSong)
    }

    /// The song a Bard is singing, under the Titanium program's rules
    /// (0x4eb9b7, read R49-21b): a song kept whose spell is the class's.
    /// A gem's song counts once its own cast start has kept it.
    fn singing(&self, world: &World) -> Option<Song> {
        if self.song_rules != SongRules::Titanium {
            return None;
        }
        world
            .player
            .as_ref()
            .filter(|player| player.class == Some(BARD_CLASS))?;
        self.song
            .filter(|song| !song.awaiting_start && class_song(*song, world))
    }

    /// Tells the host when the song a Bard sings changes, so its own gates
    /// can follow the session's.
    fn report_singing(&mut self, world: &World, out: &mut Out<'_, '_>) -> Result<()> {
        let singing = self.singing(world).map(|song| song.spell);
        if singing == self.told_singing {
            return Ok(());
        }
        self.told_singing = singing;
        out.log
            .send(ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                session_id: world.session_id(),
                event: CastAnswer::Singing { spell_id: singing },
            })))
    }

    /// Tells the host a song stopped under the Titanium program's rules, with
    /// the line the program prints at the stop (0x40f06d, read R49-21): a
    /// stop of mode 0 (the player's) or 3 (the server's cast update) says
    /// 0x318f. The Mac-era program is unread, so it says nothing there.
    fn report_song_stopped(&self, song: Song, world: &World, out: &mut Out<'_, '_>) -> Result<()> {
        self.report_song_line(song, SONG_STOP_LINE, world, out)
    }

    /// Tells the host a song stopped with this line, under the Titanium
    /// program's rules, for a Bard only.
    fn report_song_line(
        &self,
        song: Song,
        string_id: u32,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        // Only a Bard sings: the program's song test (0x40db0b) needs class
        // 8, so another class's cast end is no song stop and says no line
        // (6.542), however the server's cast update ends it.
        let bard = world
            .player
            .as_ref()
            .is_some_and(|player| player.class == Some(BARD_CLASS));
        if self.song_rules != SongRules::Titanium || !bard {
            return Ok(());
        }
        out.log
            .send(ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                session_id: world.session_id(),
                event: CastAnswer::SongStopped {
                    spell_id: song.spell,
                    string_id,
                },
            })))
    }

    /// The program's local clear on its own hit roll's interrupt (mode 1 of
    /// 0x40f8a0, reads R49-50 and R49-21d), of what +0xf98 holds: the song,
    /// else the cast in flight. Spells 859 to 1023 are exempt. A Bard's
    /// song of the class's spell says 0x318e; anything else clears with no
    /// line. Nothing is sent, so the server keeps the cast or song going,
    /// as with the original. A cast the guard holds is released and the
    /// host told (`CastAnswer::Cleared`), so the next gem press casts.
    fn hit_interrupt(&mut self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        let Some(spell) = self
            .song
            .map(|song| song.spell)
            .or_else(|| self.guard.held_spell())
        else {
            return Ok(());
        };
        if HIT_EXEMPT_SPELLS.contains(&spell) {
            return Ok(());
        }
        if let Some(song) = self.song.take() {
            self.item_cast = false;
            if class_song(song, world) {
                self.report_song_line(song, SONG_ENDS_ABRUPTLY_LINE, world, out)?;
            }
        }
        if self.guard.held_spell() == Some(spell) {
            let pending = self.guard.pending().is_some();
            self.guard.release();
            if pending {
                out.log
                    .send(ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                        session_id: world.session_id(),
                        event: CastAnswer::Pending {
                            gem: None,
                            spell_id: None,
                        },
                    })))?;
            }
            out.log
                .send(ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                    session_id: world.session_id(),
                    event: CastAnswer::Cleared { spell_id: spell },
                })))?;
            producer::after_state(self.awaiting_producer.take(), world);
        }
        Ok(())
    }

    /// The server's cast update for a spell, keep-casting clear, ends the
    /// song as the program's 0x40f06d does (read R16): the current one for
    /// spell -1; any song for a spell of the player's class, or for another
    /// class's player; and for a Bard a song from an item, or the very spell
    /// named. A memorized spell is taken as the class's (6.442). Under the
    /// Titanium rules, a Bard's non-song also ends it while the item-cast
    /// flag is set, with nothing sent; an instant one leaves it (read
    /// R49-21e). The flag clears either way.
    fn song_reported(&mut self, spell: u32, world: &World) -> Option<Song> {
        let item_cast = std::mem::take(&mut self.item_cast);
        let song = self.song?;
        let player = world.player.as_ref();
        let bard = player.is_some_and(|p| p.class == Some(BARD_CLASS));
        let class_spell = player.is_some_and(|p| p.memorized_spells.contains(&Some(spell)));
        let item_cast = item_cast && self.song_rules == SongRules::Titanium;
        if spell == u32::MAX
            || !bard
            || class_spell
            || song.item
            || song.spell == spell
            || item_cast
        {
            self.song = None;
            // The program's stop (0x40f06d, mode 3) says its line only for
            // a song; a Bard's non-song, the item cast's end among them,
            // clears it with no line (read R49-21e). A Bard's memorized
            // spell is taken as a song ([I], 6.442), another spell as not:
            // an item's own spell is one only where it is the class's.
            // Another class's cast end clears it too, and
            // `report_song_stopped` says no line for it (6.542).
            let ends_a_song = if song.spell == spell {
                class_song(song, world)
            } else {
                spell == u32::MAX || class_spell || !bard
            };
            return ends_a_song.then_some(song);
        }
        None
    }

    /// The player's own cast start, with the cast time the server sends
    /// (`EQEmu`'s base time, `Mob::DoCastSpell`), keeps a gem's song only over
    /// 100 ms, as 0x411f3d keeps a cast (read R16). Until it comes, a gem
    /// cast is taken as a song; with none, it stays one. For a Bard's song
    /// every adjustment is 0, so the program compares the base time too
    /// (read R49-21a). Only
    /// the first own start of that spell after the gem's send decides; a
    /// later one, such as an item's click of the same spell, changes
    /// nothing. An item's song was decided by its record's own cast time.
    fn song_begun(&mut self, spell: u32, duration_ms: u32) {
        let Some(song) = self.song.as_mut() else {
            return;
        };
        if song.item || song.spell != spell || !song.awaiting_start {
            return;
        }
        song.awaiting_start = false;
        if duration_ms <= SONG_CAST_MS {
            self.song = None;
        }
    }

    /// Casts a memorized spell at a target the player can see, or at none.
    fn cast(
        &mut self,
        command: &ClientCommand,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let ClientCommand::Casting(Stamped {
            stamp: Stamp { session_id, .. },
            command:
                CastCommand::Spell {
                    gem,
                    spell_id,
                    target_id,
                    ..
                },
        }) = command
        else {
            return Ok(());
        };
        // A gem click while singing stops the song and casts nothing
        // (0x4ecb56, read R49-21c). The gem timers the stop resets are the
        // host's (6.542).
        if self.singing(world).is_some() {
            self.stop_song(world, out)?;
            // The press stopped a song instead of starting another cast.
            // Publish any singing change before retiring this press alone.
            self.report_singing(world, out)?;
            producer::settle(
                *session_id,
                producer::key(command).map(|key| key.event),
                CastProducerOutcome::NoCastWait,
                out.log,
            )?;
            return out.log.diagnostic(SONG_STOPPED.into());
        }
        // The program refuses a cast while the player lies, and neither
        // stands them nor casts (read R19 d, 0x411f3d).
        if let Some(string_id) = lying_refusal(world, out) {
            out.log
                .send(ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                    session_id: *session_id,
                    event: CastAnswer::Rejected {
                        spell_id: *spell_id,
                        reason: LYING.into(),
                        string_id: Some(string_id),
                    },
                })))?;
            producer::refused(command, LYING, out.log)?;
            return out.log.diagnostic("Refused a cast: the player lies".into());
        }
        let ready = target_available(world, *target_id)
            && world.player.as_ref().is_some_and(|player| {
                player.memorized_spells.get(usize::from(*gem)) == Some(&Some(*spell_id))
            });
        let refusal = if ready {
            match out.encode_command(command) {
                Ok(packet) => {
                    out.send(&packet)?;
                    // A gem cast is taken as a song until the player's own
                    // cast start says its time (`song_begun`, 6.442).
                    self.song = Some(Song {
                        spell: *spell_id,
                        item: false,
                        awaiting_start: true,
                        installed_class_spell: None,
                    });
                    return self.submitted(
                        *spell_id,
                        Source::Gem(*gem),
                        producer::key(command).map(|key| key.event),
                        world,
                        out,
                    );
                }
                Err(refused) => (
                    refused.reason().to_owned(),
                    format!(
                        "Rejected invalid outbound client command: {}",
                        refused.reason()
                    ),
                ),
            }
        } else {
            (
                "The spell gem changed, or the target is unavailable".into(),
                "Rejected an unavailable spell or target".into(),
            )
        };
        if let Some(event) = rejected(command, &refusal.0) {
            out.log.send(ClientEvent::World(event))?;
        }
        producer::refused(command, &refusal.0, out.log)?;
        out.log.diagnostic(refusal.1)
    }

    /// Uses the item a belt slot names from the first slot the player wears
    /// it in or carries it in a pack, by the whole item-click path (6.568
    /// B3). A bag is not a click slot (`check_item_cast`), nor the cursor
    /// or a bank (B4); the order is inferred until read R49-45 c.
    fn use_belt_item(
        &mut self,
        session_id: u64,
        request: &BeltUse,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        match belt_item_slot(request, world) {
            Ok(slot) => {
                let item = ItemUse {
                    request_id: request.request_id,
                    revision: world.inventory.revision(),
                    slot,
                    target_id: request.target_id,
                    installed_class_spell: request.installed_class_spell,
                };
                self.use_item(session_id, &item, Source::Belt, world, out)
            }
            Err(error) => Self::item_refused(
                session_id,
                request.request_id,
                Source::Belt,
                error,
                None,
                out,
            ),
        }
    }

    /// The existing item-use validation and encoding, before any send or state change.
    fn item_packet(
        request: &ItemUse,
        source: Source,
        world: &World,
        out: &Out<'_, '_>,
    ) -> Result<(u32, eq_network_game::command::EncodedCommand), Refused> {
        let target_available = world.player.is_some() && target_available(world, request.target_id);
        world
            .player
            .as_ref()
            .ok_or_else(|| Refused::because("Character level is unavailable"))
            .and_then(|player| {
                world
                    .inventory
                    .check_item_use(request, player.level, target_available)
            })
            .and_then(|spell_id| {
                let (slot, target_id) = (request.slot, request.target_id);
                // A slot the packet cannot carry is refused as the item's
                // own rules refuse.
                let packet = out.encode(&if matches!(source, Source::Belt) {
                    Request::CastBeltItem {
                        spell_id,
                        slot,
                        target_id,
                    }
                } else {
                    Request::CastItem {
                        spell_id,
                        slot,
                        target_id,
                    }
                })?;
                Ok((spell_id, packet))
            })
    }

    fn item_refused(
        session_id: u64,
        request_id: u64,
        source: Source,
        reason: &str,
        string_id: Option<u32>,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        out.log.send(item_use_answer(
            session_id,
            request_id,
            Some(reason.into()),
            string_id,
        ))?;
        producer::settle(
            session_id,
            producer::item_key(source, request_id),
            CastProducerOutcome::Refused {
                reason: reason.into(),
            },
            out.log,
        )
    }

    /// Casts an item's click effect at a target the player can see, or at
    /// none.
    fn use_item(
        &mut self,
        session_id: u64,
        request: &ItemUse,
        source: Source,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if let Some(string_id) = lying_refusal(world, out) {
            return Self::item_refused(
                session_id,
                request.request_id,
                source,
                LYING,
                Some(string_id),
                out,
            );
        }
        // Titanium's program reads its item recasts first (step 6); the
        // Mac-era and RoF2 programs' aren't read.
        let program_lines = match out.wire.dialect() {
            eq_network_game::GameDialect::Titanium => true,
            eq_network_game::GameDialect::EqMac | eq_network_game::GameDialect::Rof2 => false,
        };
        let item = world.inventory.items().get(&request.slot).cloned();
        let now = wall_seconds();
        let recasting = item.as_ref().is_some_and(|item| {
            item.activation
                .effect
                .as_ref()
                .is_some_and(|effect| effect.recast_delay_seconds != 0)
                && now < self.item_recasts.ready(request.slot, item)
        });
        if program_lines && recasting {
            return Self::item_refused(
                session_id,
                request.request_id,
                source,
                "The item is not ready to use again yet",
                Some(ITEM_RECAST_LINE),
                out,
            );
        }
        let prepared = Self::item_packet(request, source, world, out);
        let refused = match prepared {
            Ok((spell_id, packet)) => {
                out.send(&packet)?;
                if let Some(item) = item.as_ref().filter(|_| program_lines) {
                    self.item_recasts.sent(request.slot, item, now);
                }
                let timed = world
                    .inventory
                    .click_cast_time_ms(request.slot)
                    .is_some_and(|ms| ms > SONG_CAST_MS);
                // While a Bard sings, a belt item's cast goes alongside the
                // song, which stays kept (0x411f3d's item path, read
                // R49-21d). Any other item use waits for the song's end.
                let singing = self.singing(world).is_some();
                self.item_cast = timed;
                if timed && !singing {
                    self.song = Some(Song {
                        spell: spell_id,
                        item: true,
                        awaiting_start: false,
                        installed_class_spell: request.installed_class_spell,
                    });
                }
                self.submitted(
                    spell_id,
                    source,
                    producer::item_key(source, request.request_id),
                    world,
                    out,
                )?;
                None
            }
            Err(refused) => Some(refused),
        };
        // Titanium's own line for a refusal its cast start says (read
        // R49-34 e 8).
        let string_id = refused
            .as_ref()
            .and_then(Refused::official)
            .filter(|_| program_lines);
        if let Some(refused) = refused {
            Self::item_refused(
                session_id,
                request.request_id,
                source,
                refused.reason(),
                string_id,
                out,
            )
        } else {
            out.log.send(item_use_answer(
                session_id,
                request.request_id,
                None,
                string_id,
            ))
        }
    }

    /// Holds casting until the server answers the request.
    fn submitted(
        &mut self,
        spell_id: u32,
        source: Source,
        producer: Option<CastProducerKey>,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        self.guard.submitted(spell_id, Some(source), out.now);
        self.guard.round_trip = out.sink.ping_times().map_or(Duration::ZERO, |times| {
            // The latest one is measured only every 30 seconds.
            Duration::from_millis(u64::from(times.last.max(times.reliable_average)))
        });
        out.log
            .send(ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                session_id: world.session_id(),
                event: CastAnswer::Pending {
                    spell_id: Some(spell_id),
                    gem: match source {
                        Source::Gem(gem) => Some(gem),
                        _ => None,
                    },
                },
            })))?;
        // A prior allowed song/item Awaiting may be replaced. Publish the new
        // Pending successfully before retiring the displaced local key.
        let previous = std::mem::replace(&mut self.awaiting_producer, producer);
        producer::settle(
            world.session_id(),
            previous,
            CastProducerOutcome::StatePublished,
            out.log,
        )
    }
}

/// The slot a belt use casts from: the belt mirror's item, in the first
/// worn slot (0 to 21) or pack (22 to 29) holding it whose custody is
/// known (inferred until read R49-45 c).
fn belt_item_slot(request: &BeltUse, world: &World) -> Result<InventorySlot, &'static str> {
    let belt = world
        .belt
        .as_ref()
        .ok_or("Your potion belt is not known; it is read again when you zone.")?;
    let held = belt
        .get(usize::from(request.belt_slot))
        .ok_or("Choose a belt slot from 1 to 4.")?
        .as_ref()
        .ok_or("That belt slot is empty.")?;
    let inventory = &world.inventory;
    if !inventory.received() || inventory.stale() {
        return Err("Wait for current inventory contents");
    }
    (0..=29)
        .map(InventorySlot)
        .find(|slot| {
            inventory
                .items()
                .get(slot)
                .is_some_and(|item| item.details.id == held.item_id)
        })
        .filter(|slot| inventory.custody_known(*slot))
        .ok_or("You carry that item nowhere it can be used from the belt.")
}

impl Feature for Casting {
    #[cfg(test)]
    fn kept_rules(&self) -> Vec<(&'static str, String)> {
        vec![
            (
                "knight_reuse",
                format!("{:?}", self.knights.as_ref().map(knights::Reuse::estimate)),
            ),
            (
                "luclin_port_begins",
                self.guard.luclin_port_begins.to_string(),
            ),
        ]
    }

    fn capabilities(&self) -> Vec<crate::world::Capability> {
        use crate::world::Capability;
        let mut offered = vec![Capability::Casting];
        if self.song_stop {
            offered.push(Capability::StoppingSongs);
        }
        if self.cast_stop {
            offered.push(Capability::StoppingCasts);
        }
        if self.melody == MelodyUse::Offered {
            offered.push(Capability::Melody);
        }
        // A Bard's refresh starts no recovery (read R49-21 c), with the
        // rest of the Titanium song rules.
        if self.song_rules == SongRules::Titanium {
            offered.push(Capability::BardRefreshTimers);
        }
        if self.knights.is_some() {
            offered.push(Capability::KnightAbilities);
        }
        match self.use_disciplines {
            DisciplineUse::Unoffered => {}
            DisciplineUse::Titanium => offered.push(Capability::UsingDisciplines),
            DisciplineUse::TitaniumByName | DisciplineUse::EqMac => {
                offered.extend([Capability::UsingDisciplines, Capability::DisciplineReuse]);
            }
        }
        if self.belt_use == BeltUses::Offered {
            offered.push(Capability::UsingPotionBelt);
        }
        offered
    }

    /// A cast in flight holds casting; a Bard's own song, under the
    /// Titanium program's rules, holds only what a song holds (read
    /// R49-21d). An item cast alongside the song holds as any cast.
    /// A request the server hasn't acknowledged also holds the program's
    /// pending action, which a gem's forget waits on (read R49-34 d).
    fn holds(&self, world: &World, _now: Instant) -> Vec<(Resource, &'static str)> {
        let Some(hold) = self.guard.hold() else {
            return Vec::new();
        };
        let pending = self.guard.pending().map(|_| {
            (
                Resource::PendingCast,
                "Wait for the server to acknowledge the cast",
            )
        });
        let cast = if self
            .singing(world)
            .is_some_and(|song| self.guard.held_spell() == Some(song.spell))
        {
            (Resource::Song, hold.1)
        } else {
            hold
        };
        let courtesy = (cast.0 == Resource::Casting
            && (self.guard.pending().is_some() || self.options.holds_courtesy(true)))
        .then_some((Resource::CastingCourtesy, hold.1));
        let book = [
            (
                eq_network_game::spells::SpellbookAction::Memorize,
                Resource::MemorizeCourtesy,
            ),
            (
                eq_network_game::spells::SpellbookAction::Scribe,
                Resource::ScribeCourtesy,
            ),
        ]
        .into_iter()
        .filter_map(|(action, resource)| {
            self.options
                .holds_spellbook_courtesy(
                    // The ordinary courtesy hold already protects option OFF
                    // and unacknowledged requests. Add only the posture gate
                    // for an acknowledged cast whose courtesy was released.
                    cast.0 == Resource::Casting && courtesy.is_none(),
                    action,
                    world.posture.current(),
                    *world.book_options,
                )
                .then_some((resource, hold.1))
        });
        std::iter::once(cast)
            .chain(courtesy)
            .chain(book)
            .chain(pending)
            .collect()
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        if matches!(
            command,
            ClientCommand::Inventory(Stamped {
                command: InventoryCommand::UseBelt(_),
                ..
            })
        ) {
            return self.belt_use == BeltUses::Offered;
        }
        matches!(
            command,
            ClientCommand::Casting(_)
                | ClientCommand::Inventory(Stamped {
                    command: InventoryCommand::Use(_),
                    ..
                })
                | ClientCommand::Buff(Stamped {
                    command: BuffCommand::DropInvisibility { .. },
                    ..
                })
        )
    }

    fn hears(&self, message: &Message, _world: &World) -> bool {
        match message {
            Message::KnightRefresh(_) => self.knights.is_some(),
            Message::Event(WorldEvent::Spell(SpellUpdate::BarRefresh { slot, .. })) => {
                self.knights.is_some() && *slot == u32::from(eq_network_game::knights::CAST_SLOT)
            }
            Message::Event(
                WorldEvent::DisciplineReuse(_)
                | WorldEvent::LinkedReuse(_)
                | WorldEvent::Discipline(_),
            ) => true,
            _ => false,
        }
    }

    fn admit(&mut self, message: &Message, world: &mut World, now: Instant) -> Result<()> {
        if let (Some(reuse), Message::KnightRefresh(remaining)) = (&mut self.knights, message) {
            reuse.received(*remaining, now);
        }
        // The server's refresh of gem 9 starts the program's local wait
        // (R49-29 b, 0x458ed8).
        if let (
            Some(reuse),
            Message::Event(WorldEvent::Spell(SpellUpdate::BarRefresh { slot, spell_id, .. })),
        ) = (&mut self.knights, message)
        {
            if *slot == u32::from(eq_network_game::knights::CAST_SLOT) {
                reuse.refreshed(*spell_id, |spell| world.sight.recast(spell), now);
            }
        }
        let own = matches!(
            self.use_disciplines,
            DisciplineUse::Titanium | DisciplineUse::TitaniumByName
        )
        .then(|| {
            world
                .player
                .as_ref()
                .map(|player| player.spawn_id)
                .or(*world.own_spawn)
        })
        .flatten();
        self.disciplines.observe(message, own, now, !world.ready());
        Ok(())
    }

    fn admitted(&mut self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        self.report_knight_reuse(out.now, world, out)?;
        self.disciplines.report(world.session_id(), out)
    }

    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        let handled = match command {
            ClientCommand::Casting(Stamped {
                stamp,
                command:
                    CastCommand::SetOptions {
                        request_id,
                        act_while_casting,
                    },
            }) => return self.set_options(*stamp, *request_id, *act_while_casting, world, out),
            ClientCommand::Casting(Stamped {
                command: CastCommand::StopSong,
                ..
            }) => self.stop_song(world, out),
            ClientCommand::Casting(Stamped {
                command: CastCommand::Stop,
                ..
            }) => self.stop_cast(world, out),
            ClientCommand::Casting(Stamped {
                command:
                    CastCommand::KnightAbility {
                        ability, target, ..
                    },
                ..
            }) => self.knight(command, *ability, *target, out.now, world, out),
            ClientCommand::Casting(Stamped {
                command: CastCommand::AskDisciplineReuse,
                ..
            }) => self.ask_discipline_reuse(command, world, out),
            ClientCommand::Casting(Stamped {
                command:
                    CastCommand::Discipline {
                        spell_id,
                        timer,
                        target_id,
                        timed_self,
                        ..
                    },
                ..
            }) => self.use_discipline(
                command,
                (*spell_id, *timer, *target_id, *timed_self),
                world,
                out,
            ),
            ClientCommand::Inventory(Stamped {
                stamp,
                command: InventoryCommand::Use(request),
            }) => self.use_item(stamp.session_id, request, Source::Item, world, out),
            ClientCommand::Inventory(Stamped {
                stamp,
                command: InventoryCommand::UseBelt(request),
            }) => self.use_belt_item(stamp.session_id, request, world, out),
            ClientCommand::Buff(Stamped {
                command: BuffCommand::DropInvisibility { steps, .. },
                ..
            }) => drop_invisibility(steps, out),
            _ => self.cast(command, world, out),
        };
        handled?;
        Ok(self.report_singing(world, out)?)
    }

    /// Releases a local hold when the server sends no matching reply.
    fn tick(&mut self, now: Instant, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        self.report_singing(world, out)?;
        for answer in self.guard.own_answers(now) {
            world.happened(Message::Event(WorldEvent::Spell(answer)));
        }
        let Some(spell_id) = self.guard.expire(now) else {
            return Ok(());
        };
        out.log
            .send(ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                session_id: world.session_id(),
                event: CastAnswer::RequestUnconfirmed { spell_id },
            })))?;
        producer::settle(
            world.session_id(),
            self.awaiting_producer.take(),
            CastProducerOutcome::Unconfirmed,
            out.log,
        )?;
        out.log
            .diagnostic("Cast acknowledgement timed out; a manual retry is available".into())
    }

    /// Withholds the answers to a cast that a song stop let go of from every
    /// reader, so none takes them for the cast sent since.
    fn explain(&mut self, message: &mut Message, world: &World, now: Instant) {
        let Message::Event(WorldEvent::Spell(update)) = message else {
            return;
        };
        let Some(own) = world.player.as_ref().map(|player| player.spawn_id) else {
            return;
        };
        if let Some(reason) = self.guard.withholds(own, update, now) {
            *message = Message::Dropped(reason);
        }
    }

    /// Follows the player's own casts; dying ends any cast.
    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        self.admit(message, world, out.now)?;
        if let Message::Event(WorldEvent::Spell(SpellUpdate::Mana {
            spell_id,
            keep_casting: false,
        })) = message
        {
            if let Some(song) = self.song_reported(*spell_id, world) {
                self.report_song_stopped(song, world, out)?;
            }
        }
        // A forget's answer stops the song as the program's 0x308e
        // handler does (kind 2, 0x4eb9b7, read R49-21c); a memorize's
        // leaves it.
        if let Message::Event(WorldEvent::Spell(SpellUpdate::Slot { mode: 2, .. })) = message {
            if self.singing(world).is_some() {
                self.stop_song(world, out)?;
            }
        }
        if let Message::Event(WorldEvent::Spell(SpellUpdate::Began {
            caster_id,
            spell_id,
            duration_ms,
        })) = message
        {
            if world.is_player(*caster_id) {
                self.song_begun(u32::from(*spell_id), *duration_ms);
            }
        }
        match message {
            Message::HitInterrupt => self.hit_interrupt(world, out)?,
            Message::KnightRefresh(_) => self.report_knight_reuse(out.now, world, out)?,
            Message::Event(WorldEvent::Spell(update)) => {
                let Some(own) = world.player.as_ref().map(|player| player.spawn_id) else {
                    return Ok(());
                };
                let pending = self.guard.pending();
                let event = match self.guard.observe(own, update) {
                    Some(requested_spell) => Some(WorldEvent::CastAnswer(Admitted {
                        session_id: world.session_id(),
                        event: CastAnswer::LateBegin { requested_spell },
                    })),
                    None if pending.is_some() && self.guard.pending().is_none() => {
                        Some(WorldEvent::CastAnswer(Admitted {
                            session_id: world.session_id(),
                            event: CastAnswer::Pending {
                                gem: None,
                                spell_id: None,
                            },
                        }))
                    }
                    None => None,
                };
                if let Some(event) = event {
                    out.log.send(ClientEvent::World(event))?;
                }
                if pending.is_some() && self.guard.pending().is_none() {
                    producer::after_state(self.awaiting_producer.take(), world);
                }
            }
            Message::Event(event) if world.owns_death(event) => {
                self.disciplines.clear_active();
                self.guard.clear();
                self.awaiting_producer = None;
            }
            _ => (),
        }
        self.report_singing(world, out)
    }
}

/// Whether a song kept is of the class's spell: the host's installed word
/// for an item's song (6.542), else a memorized spell (6.442). A gem's song
/// is always the class's: only the class's spells memorize [I], and the
/// gem may have been forgotten since.
fn class_song(song: Song, world: &World) -> bool {
    song.installed_class_spell.unwrap_or_else(|| {
        !song.item
            || world
                .player
                .as_ref()
                .is_some_and(|p| p.memorized_spells.contains(&Some(song.spell)))
    })
}

/// Why an end is kept from the session: it answers a cast a song stop let go.
const STOPPED_CASTS_END: &str = "the end of a cast let go by a song stop";

/// What the log says when a gem click stopped the song instead; the host
/// is told by `eq_network_game::spells::CastAnswer::SongStopped`.
const SONG_STOPPED: &str = "The song stopped; the gem did not cast";

/// The program's line at a song stop of mode 0 or 3 (0x40f06d, read R49-21).
const SONG_STOP_LINE: u32 = 0x318f;

/// The program's line at a song stop of mode 1, its own hit roll's
/// interrupt (0x40f06d, reads R49-21d and R49-50).
const SONG_ENDS_ABRUPTLY_LINE: u32 = 0x318e;

/// The spells the program's hit roll never interrupts (0x35b to 0x3ff,
/// read R49-50).
const HIT_EXEMPT_SPELLS: std::ops::RangeInclusive<u32> = 859..=1023;

fn report_unconfirmed_stop(
    session_id: u64,
    spell_id: Option<u32>,
    out: &mut Out<'_, '_>,
) -> Result<()> {
    out.log
        .send(ClientEvent::World(WorldEvent::CastAnswer(Admitted {
            session_id,
            event: CastAnswer::SongStopUnconfirmed { spell_id },
        })))
}

/// Sends the steps of an invisibility drop in the host's order, where the
/// client generation sends them. Every step is encoded before any is sent,
/// so a generation that sends none, or a step it cannot carry, sends
/// nothing and is only noted.
fn drop_invisibility(
    steps: &[eq_network_game::buffs::InvisibilityStep],
    out: &mut Out<'_, '_>,
) -> Result<()> {
    let packets: Result<Vec<_>, Refused> = steps
        .iter()
        .map(|step| out.encode(&Request::DropInvisibility(*step)))
        .collect();
    match packets {
        Ok(packets) => packets.iter().try_for_each(|packet| out.send(packet)),
        Err(refused) => out
            .log
            .diagnostic(format!("Invisibility not dropped: {}", refused.reason())),
    }
}

#[cfg(test)]
mod song_stop_tests;

#[cfg(test)]
mod song_rules_tests;

#[cfg(test)]
mod cast_stop_tests;
#[cfg(test)]
mod hit_interrupt_tests;

#[cfg(test)]
mod tests;
