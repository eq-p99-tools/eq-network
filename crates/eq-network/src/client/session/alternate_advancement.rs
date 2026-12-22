//! Admission-scoped AA facts for local `EQEmu` (selections, definitions,
//! points, AA experience and reuse timers, checklist 6.547) and local TAKP
//! (ranks, points, AA experience and timers, 6.548); and Titanium's AA
//! requests, training, activating and the experience split (6.556), and
//! `EQMac`'s, of which only the split goes yet (6.562). No server type lists
//! the requests until their own local live rows pass. Every Titanium
//! session reads the facts, unlisted, for the air counter (6.491).
use super::{
    feature::{Feature, Handled, Out, Refused, World},
    ClientCommand, ClientEvent,
};
use anyhow::Result;
use eq_network_game::{alternate_advancement::AdvancementAnswer, stamp::Admitted};
use eq_network_game::{alternate_advancement::AdvancementCommand, stamp::Stamped};
use eq_network_game::{
    alternate_advancement::{Action, Rank, Refusal, Update},
    message::Message,
    request::Request,
    world::WorldEvent,
    GameDialect,
};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

const MAX_STAGED: usize = 4096;
/// What an overflow stages in place of the lost facts: every staged kind of
/// either generation is withdrawn, points and experience too.
const OVERFLOW: [Update; 8] = [
    Update::Selections(None),
    Update::DefinitionsUnknown,
    Update::Points(None),
    Update::Progress(None),
    Update::MacRanks(None),
    Update::MacSelections(None),
    Update::MacPoints(None),
    Update::MacProgress(None),
];
/// The most definitions the view keeps, as many as staging: one past it is
/// not kept, so a train for it is refused, never sent blind.
const MAX_DEFINITIONS: usize = MAX_STAGED;
/// How long a train waits for the server's answer before another may go
/// (ours, inferred: the boat take's wait). `EQEmu` answers a purchase with
/// the next rank, `OP_RespondAA` and then `OP_AAExpUpdate`
/// (`Client::FinishAlternateAdvancementPurchase`), and a refused one with
/// nothing.
const TRAIN_WAIT: Duration = Duration::from_secs(5);
/// The least time between activations, and between split changes (ours,
/// inferred), so that a held key cannot flood the server.
const PACE: Duration = Duration::from_secs(1);

/// What this admission's published facts say, kept only to check a request
/// before it goes; never published itself.
#[derive(Default)]
struct View {
    /// The definitions the table offered, by id, at most [`MAX_DEFINITIONS`].
    definitions: HashMap<u32, Rank>,
    /// The latest selections' ids: exact owned ranks in `OP_RespondAA`, an
    /// ability's first rank in the profile (`EQEmu`'s `LoadAlternateAdvancement`).
    selections: Option<HashSet<u32>>,
    /// The latest unspent points, from the profile or the latest
    /// `OP_AAExpUpdate`, whichever came last.
    unspent: Option<u32>,
}

impl View {
    /// Follows a published fact, withdrawals too.
    fn apply(&mut self, update: &Update) {
        match update {
            Update::Unknown => *self = Self::default(),
            Update::Selections(selections) => {
                self.selections = selections
                    .as_ref()
                    .map(|selections| selections.iter().map(|selection| selection.id).collect());
            }
            Update::Definition {
                id,
                rank: Some(rank),
            } => {
                if self.definitions.len() < MAX_DEFINITIONS || self.definitions.contains_key(id) {
                    self.definitions.insert(*id, rank.clone());
                }
            }
            Update::Definition { id, rank: None } => {
                self.definitions.remove(id);
            }
            Update::DefinitionsUnknown => self.definitions.clear(),
            Update::Points(points) => self.unspent = points.as_ref().map(|points| points.aapoints),
            Update::Progress(progress) => {
                self.unspent = progress
                    .as_ref()
                    .map(|progress| u32::from(progress.unspent));
            }
            Update::Timer(_)
            | Update::MacRanks(_)
            | Update::MacSelections(_)
            | Update::MacPoints(_)
            | Update::MacProgress(_)
            | Update::MacTimer(_) => {}
        }
    }

    /// Whether the player owns this rank, as far as the facts tell. `EQEmu`'s
    /// table offers each ability's owned rank and the next, or its first
    /// (`Client::SendAlternateAdvancementTable`), so a rank another offered
    /// rank follows is owned; otherwise the selections say, by the exact id
    /// either form names for it. A maxed ability above rank one has no
    /// follower and the profile names only its first rank, so it reads as
    /// unowned until `OP_RespondAA` names it.
    fn owned(&self, rank: &Rank) -> Option<bool> {
        let id = i64::from(rank.id);
        if self
            .definitions
            .values()
            .any(|other| i64::from(other.last_id) == id)
        {
            return Some(true);
        }
        self.selections
            .as_ref()
            .map(|selections| selections.contains(&rank.id))
    }

    /// Why a rank may not be bought now, if it may not: each check is one
    /// `EQEmu` makes too (`Mob::CanPurchaseAlternateAdvancementRank`), and
    /// what is not known refuses. Prerequisite abilities are the server's.
    fn train(&self, rank_id: u32, world: &World) -> Option<Refusal> {
        let Some(rank) = self.definitions.get(&rank_id) else {
            return Some(Refusal::NotOffered);
        };
        match self.owned(rank) {
            None => return Some(Refusal::Unknown),
            Some(true) => return Some(Refusal::Owned),
            Some(false) => {}
        }
        // Titanium checks ownership only for positive previous-rank IDs.
        if let Ok(previous) = u32::try_from(rank.last_id) {
            if previous != 0 && !self.definitions.contains_key(&previous) {
                return Some(Refusal::PreviousNotOwned);
            }
        }
        let player = world.player.as_ref();
        let (Some(unspent), Some(level), Some(class)) = (
            self.unspent,
            player.map(|player| player.level).filter(|level| *level > 0),
            player.and_then(|player| player.class),
        ) else {
            return Some(Refusal::Unknown);
        };
        if rank.cost > unspent {
            return Some(Refusal::TooFewPoints);
        }
        if rank.required_level > u32::from(level) {
            return Some(Refusal::LevelTooLow);
        }
        if rank.classes & 1u32.checked_shl(class).unwrap_or(0) == 0 {
            return Some(Refusal::WrongClass);
        }
        None
    }

    /// Why a rank's ability may not be used now, if it may not.
    fn activate(&self, rank_id: u32) -> Option<Refusal> {
        let Some(rank) = self.definitions.get(&rank_id) else {
            return Some(Refusal::NotOffered);
        };
        match self.owned(rank) {
            None => Some(Refusal::Unknown),
            Some(false) => Some(Refusal::NotActivatable),
            Some(true) => (rank.spellid == -1).then_some(Refusal::NotActivatable),
        }
    }
}

/// A train in flight: when it went, and whether `OP_RespondAA` has come.
struct Training {
    sent: Instant,
    listed: bool,
}

#[derive(Default)]
pub(super) struct AlternateAdvancement {
    staged: Vec<Update>,
    overflowed: bool,
    /// Whether the session lists the AA requests. Only local `EQEmu` and
    /// local TAKP sessions do, until their live rows pass (6.556, 6.562;
    /// checklist 6.581).
    sends: bool,
    view: View,
    training: Option<Training>,
    activated: Option<Instant>,
    split: Option<Instant>,
}

impl AlternateAdvancement {
    /// The feature with its requests listed: offered only to local
    /// sessions, behind the same gate as the facts (checklist 6.581).
    /// On the Mac client only the split goes; Train and Activate stay
    /// refused until the client's AA data (R49-41b).
    pub(super) fn listed() -> Self {
        Self {
            sends: true,
            ..Self::default()
        }
    }

    fn publish(
        &mut self,
        updates: Vec<Update>,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        for update in &updates {
            self.view.apply(update);
            if let Some(training) = &mut self.training {
                match update {
                    Update::Selections(_) => training.listed = true,
                    // The answer's last packet.
                    Update::Progress(_) if training.listed => self.training = None,
                    _ => {}
                }
            }
        }
        if updates.is_empty() {
            return Ok(());
        }
        out.log
            .send(ClientEvent::World(WorldEvent::AdvancementAnswer(
                Admitted {
                    session_id: world.session_id(),
                    event: AdvancementAnswer::Updated { updates },
                },
            )))
    }

    fn waiting(&self, now: Instant) -> bool {
        self.training
            .as_ref()
            .is_some_and(|training| now.saturating_duration_since(training.sent) < TRAIN_WAIT)
    }
}

/// The least level at which the `EQMac` split may be turned on (inferred
/// from TAKP's `Client::SetEXP`, read R49-41).
const MAC_SPLIT_LEVEL: u8 = 51;

/// Why a Mac AA id can't be named, if it can't: TAKP's `OP_RespondAA` holds
/// ids 1 to 226.
fn mac_id(rank_id: u32) -> Option<Refusal> {
    let slots =
        u32::try_from(eq_network_game::alternate_advancement::EQMAC_RANK_SLOTS).unwrap_or(u32::MAX);
    (!(1..=slots).contains(&rank_id)).then_some(Refusal::NotOffered)
}

/// The library's words for a refusal; a host may word it itself.
const fn words(refusal: Refusal) -> &'static str {
    match refusal {
        Refusal::NotOffered => "That ability isn't offered to you.",
        Refusal::Owned => "You already have that ability.",
        Refusal::PreviousNotOwned => "Train the rank before it first.",
        Refusal::Unknown => "Your abilities aren't known yet.",
        Refusal::TooFewPoints => "You don't have enough ability points.",
        Refusal::LevelTooLow => "You aren't high enough level for that ability.",
        Refusal::WrongClass => "That ability isn't for your class.",
        Refusal::AwaitingAnswer => "Wait for the answer to the last training.",
        Refusal::NotActivatable => "You don't have that ability to use.",
        Refusal::TooSoon => "Wait a moment before trying again.",
        Refusal::OutOfRange => "That value is out of range.",
    }
}

fn refuse(command: &ClientCommand, refusal: Refusal, out: &mut Out<'_, '_>) -> Result<()> {
    let reason = words(refusal);
    out.log
        .send(ClientEvent::World(WorldEvent::AdvancementAnswer(
            Admitted {
                session_id: command.session_id().unwrap_or_default(),
                event: AdvancementAnswer::Refused {
                    reason: reason.to_owned(),
                    refusal: Some(refusal),
                },
            },
        )))?;
    out.log
        .diagnostic(format!("Rejected {} command: {reason}", command.name()))
}

impl Feature for AlternateAdvancement {
    fn capabilities(&self) -> Vec<crate::world::Capability> {
        if self.sends {
            vec![crate::world::Capability::AlternateAdvancement]
        } else {
            Vec::new()
        }
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        self.sends && matches!(command, ClientCommand::Advancement(_))
    }

    fn hears(&self, message: &Message, _world: &World) -> bool {
        matches!(message, Message::AlternateAdvancement(_))
    }

    fn admit(&mut self, message: &Message, _world: &mut World, _now: Instant) -> Result<()> {
        if let Message::AlternateAdvancement(update) = message {
            if self.staged.len() == MAX_STAGED {
                self.staged.clear();
                self.staged.extend(OVERFLOW);
                self.overflowed = true;
            } else if !self.overflowed {
                self.staged.push(update.clone());
            }
        }
        Ok(())
    }

    /// A new admission's view starts from its own staged facts.
    fn admitted(&mut self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        self.view = View::default();
        self.training = None;
        self.activated = None;
        self.split = None;
        let staged = std::mem::take(&mut self.staged);
        self.publish(staged, world, out)
    }

    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if let Message::AlternateAdvancement(update) = message {
            self.publish(vec![update.clone()], world, out)?;
        }
        Ok(())
    }

    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        let dialect = out.wire.dialect();
        let action = match *command {
            ClientCommand::Advancement(Stamped {
                command: AdvancementCommand::Train { rank_id, .. },
                ..
            }) => {
                if self.waiting(out.now) {
                    return Ok(refuse(command, Refusal::AwaitingAnswer, out)?);
                }
                let refusal = match dialect {
                    GameDialect::Titanium => self.view.train(rank_id, world),
                    // TAKP's buy checks neither level nor class, which the
                    // Mac client keeps itself (read R49-41b): until the
                    // session has them, nothing is bought.
                    GameDialect::EqMac => Some(mac_id(rank_id).unwrap_or(Refusal::Unknown)),
                    GameDialect::Rof2 => Some(Refusal::NotOffered),
                };
                if let Some(refusal) = refusal {
                    return Ok(refuse(command, refusal, out)?);
                }
                Action::Train { rank_id }
            }
            ClientCommand::Advancement(Stamped {
                command:
                    AdvancementCommand::Activate {
                        rank_id, target, ..
                    },
                ..
            }) => {
                if self
                    .activated
                    .is_some_and(|at| out.now.saturating_duration_since(at) < PACE)
                {
                    return Ok(refuse(command, Refusal::TooSoon, out)?);
                }
                if target == Some(0) {
                    return Ok(refuse(command, Refusal::OutOfRange, out)?);
                }
                let refusal = match dialect {
                    GameDialect::Titanium => self.view.activate(rank_id),
                    // TAKP's text names no target, and the session's
                    // selection does not prove the server's stored one.
                    // Which ids are passive is the Mac client's (R49-41b),
                    // and TAKP answers a passive one with a line while the
                    // player sits, feigns or rides a boat: nothing goes
                    // until the session knows.
                    GameDialect::EqMac if target.is_some() => Some(Refusal::OutOfRange),
                    GameDialect::EqMac => Some(mac_id(rank_id).unwrap_or(Refusal::Unknown)),
                    GameDialect::Rof2 => Some(Refusal::NotOffered),
                };
                if let Some(refusal) = refusal {
                    return Ok(refuse(command, refusal, out)?);
                }
                Action::Activate { rank_id, target }
            }
            ClientCommand::Advancement(Stamped {
                command: AdvancementCommand::SetSplit { percentage, .. },
                ..
            }) => {
                if self
                    .split
                    .is_some_and(|at| out.now.saturating_duration_since(at) < PACE)
                {
                    return Ok(refuse(command, Refusal::TooSoon, out)?);
                }
                // `EQEmu` would quietly set 0 instead; the program's own
                // bounds, and any level floor, are read R49-39c.
                if percentage > 100 {
                    return Ok(refuse(command, Refusal::OutOfRange, out)?);
                }
                let refusal = match dialect {
                    GameDialect::Titanium => None,
                    GameDialect::EqMac if percentage == 0 => None,
                    // TAKP takes `on N` at any level and turns it off again
                    // below 51 at the next experience change
                    // (`Client::SetEXP`); the program's own floor is read
                    // R49-41, so ours is 51, inferred.
                    GameDialect::EqMac => match world.player.as_ref().map(|player| player.level) {
                        None | Some(0) => Some(Refusal::Unknown),
                        Some(level) if level < MAC_SPLIT_LEVEL => Some(Refusal::LevelTooLow),
                        Some(_) => None,
                    },
                    GameDialect::Rof2 => Some(Refusal::NotOffered),
                };
                if let Some(refusal) = refusal {
                    return Ok(refuse(command, refusal, out)?);
                }
                Action::Split { percentage }
            }
            _ => return Err(Refused::because("Not an AA request").into()),
        };
        out.request(&Request::AlternateAdvancement(action))?;
        let now = out.now;
        match action {
            Action::Train { .. } => {
                self.training = Some(Training {
                    sent: now,
                    listed: false,
                });
            }
            Action::Activate { .. } => self.activated = Some(now),
            Action::Split { .. } => self.split = Some(now),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
