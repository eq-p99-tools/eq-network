//! A duel as the Titanium program keeps one (read R49-6 a, e and h:
//! handlers 0x453231, `/duel` at 0x472a67, `OP_Death` at 0x4a8cd5).
//!
//! The program has no challenge window: a challenge is a chat line, and the
//! player accepts by `/duel` at the challenger. It keeps three facts, the
//! challenge the player sent, the one waiting for them and whether a duel
//! is on, and turns a challenge down on its own (0x3ea0) when the player is
//! busy. It has no decline command, no time-out and no distance test.
//!
//! The host may also show a question for a waiting challenge (a `QoL`
//! departure the host owns, on by default in eq-client): its yes sends what
//! `/duel` sends, and its no forgets the challenge here and sends nothing.
//!
//! The program's side of the duel, [0x9238d8], is the one the player
//! challenged or accepted; it alone decides a death (0x4a8cd5), a refusal
//! (0x3ea0, 0x45d5af) and a departure (`OP_DeleteSpawn`, 0x4581b7), by read
//! R49-6d. When the player kills the opponent, or the opponent leaves during
//! the duel, the program sends 0x3bad, 8 bytes, the opponent then the
//! player; `EQEmu` drops it, taking 0x3bad as its 12-byte decline.
//!
//! The ignore list's refusal (reason 0) is not sent: the session keeps no
//! ignore list, so an ignored player's challenge is asked about like any
//! other.
//!
//! The `EQMac` program (TAKP program reads 11g and 11h: `/duel` at 0x4fca55,
//! a challenge at 0x4e31b7, a refusal at 0x4e9fa3, a death at 0x528e16,
//! `/decline` at 0x4fc966) keeps the same three facts ([0x798674],
//! [0x798676], [0x798678]) and the same lines, with these differences:
//! - `/duel` takes any spawn that isn't a corpse, NPCs included, and tests
//!   for no target before the player themselves;
//! - its own refusals go as `OP_DuelResponse`, 6 bytes, and the one
//!   challenged turns a challenge down with it too;
//! - it has `/decline`, which sends that refusal with reason 0;
//! - its word for a won duel is 0x415e, 4 bytes, and only after a kill;
//! - nothing happens when the opponent leaves the zone, or when the player
//!   dies (zoning clears it).
//!
//! The host's question works the same on both: its no stays local.
use super::{
    actions,
    confirmations::closed,
    feature::{Feature, Handled, Out, Refused, World},
    ClientCommand,
};
use anyhow::Result;
use eq_network_game::GameDialect;
use eq_network_game::{confirmations::DuelCommand, stamp::Stamp, stamp::Stamped};
use eq_network_game::{
    confirmations::{ConsentClosure, ConsentId, ConsentKind},
    message::Message,
    request::Request,
    socials::{DuelAutoDecline, DuelNews, DuelQuestion, DuelRefusal, DuelUpdate},
    world::{SpawnKind, WorldEvent},
};

/// The program's duel state, and the host's question about a waiting
/// challenge. The addresses are the Titanium program's; the `EQMac`
/// program's are in the module's notes.
#[derive(Debug)]
pub(super) struct ProgramDuel {
    /// Whose duel this is: the `EQMac` program's or Titanium's.
    program: GameDialect,
    /// The player the player challenged (the program's 0x9238d8).
    outgoing: Option<u16>,
    /// The challenge waiting for the player, or their opponent (0x9238dc).
    incoming: Option<u16>,
    /// Whether a duel is on (0x9238e0).
    active: bool,
    /// The question about the waiting challenge, if the host was asked.
    question: Option<DuelQuestion>,
    sequence: u64,
}

impl ProgramDuel {
    /// The program's duel: Titanium's, or the `EQMac` program's (TAKP
    /// program reads 11g and 11h).
    pub(super) const fn new(program: GameDialect) -> Self {
        Self {
            program,
            outgoing: None,
            incoming: None,
            active: false,
            question: None,
            sequence: 0,
        }
    }

    const fn eqmac(&self) -> bool {
        match self.program {
            GameDialect::EqMac => true,
            // RoF2's duel is not read.
            GameDialect::Titanium | GameDialect::Rof2 => false,
        }
    }

    /// The program clears its duel state at death, zone-in and setup.
    fn clear(&mut self, out: &mut Out<'_, '_>) -> Result<()> {
        self.outgoing = None;
        self.incoming = None;
        self.active = false;
        self.close_question(out, ConsentClosure::Interrupted)
    }

    fn close_question(&mut self, out: &mut Out<'_, '_>, closure: ConsentClosure) -> Result<()> {
        if let Some(question) = self.question.take() {
            closed(out, question.id, closure)?;
        }
        Ok(())
    }

    fn news(out: &mut Out<'_, '_>, news: DuelNews) -> Result<()> {
        out.log
            .send(super::ClientEvent::World(WorldEvent::DuelNews(news)))
    }

    /// Whether the spawn is the player's side of the duel, [0x9238d8]: the
    /// one challenged, or accepted, and in a duel always the opponent.
    fn partner(&self, spawn: u16) -> bool {
        self.outgoing == Some(spawn)
    }

    /// A challenge reaching the player, as 0x453231 takes it.
    fn challenged(&mut self, from: u16, world: &World, out: &mut Out<'_, '_>) -> Result<()> {
        if world.is_player(from) || world.spawns.get(from).is_none() {
            return Ok(());
        }
        if self.active {
            // Titanium tests its 0x9238dc, `EQMac` its opponent [0x798674]
            // (read 11h); a duel sets both to the opponent.
            let opponent = if self.eqmac() {
                self.outgoing
            } else {
                self.incoming
            };
            if opponent != Some(from) {
                out.request_or_end(&Request::AutoDeclineDuel {
                    challenger: from,
                    reason: DuelAutoDecline::Dueling,
                })?;
            }
            return Ok(());
        }
        if self.outgoing == Some(from) {
            // The one the player challenged accepted: the duel is on, and
            // nothing is sent.
            self.active = true;
            self.incoming = Some(from);
            return Self::news(out, DuelNews::Begun { with: from });
        }
        match (self.outgoing, self.incoming) {
            (None, None) => {
                self.incoming = Some(from);
                Self::news(out, DuelNews::Challenged { by: from })?;
                self.ask(from, world, out)
            }
            (None, Some(waiting)) if waiting == from => Ok(()),
            _ => out.request_or_end(&Request::AutoDeclineDuel {
                challenger: from,
                reason: DuelAutoDecline::Considering,
            }),
        }
    }

    /// Opens the host's question about the waiting challenge.
    fn ask(&mut self, challenger: u16, world: &World, out: &mut Out<'_, '_>) -> Result<()> {
        let Some(sequence) = self.sequence.checked_add(1) else {
            return Ok(());
        };
        self.sequence = sequence;
        let question = DuelQuestion {
            id: ConsentId {
                session_id: world.session_id(),
                kind: ConsentKind::Duel,
                sequence,
            },
            challenger,
        };
        self.question = Some(question);
        out.log
            .send(super::ClientEvent::World(WorldEvent::DuelOffer(question)))
    }

    /// `/duel` at the target, as 0x472a67 takes it; 0 is no target.
    fn duel(&mut self, target: u16, world: &World, out: &mut Out<'_, '_>) -> Result<()> {
        let kind = world.spawns.get(target).map(|spawn| spawn.kind);
        if self.eqmac() {
            // `EQMac` (read 11g): no target or a corpse, then the player.
            // An NPC is challenged as the program does. Neither server acts
            // on it: TAKP's `Handle_OP_RequestDuel` returns when the one
            // named isn't a client (44afcbf), and Quarm's passes nothing on
            // and says nothing for one (fc75fcf); neither kicks.
            let corpse = matches!(kind, Some(SpawnKind::PlayerCorpse | SpawnKind::NpcCorpse));
            if target == 0 || kind.is_none() || corpse {
                return Self::news(out, DuelNews::NoPlayerTarget);
            }
            if world.is_player(target) {
                return Self::news(out, DuelNews::NotYourself);
            }
        } else {
            if world.is_player(target) {
                return Self::news(out, DuelNews::NotYourself);
            }
            if target == 0 || kind != Some(SpawnKind::Player) {
                return Self::news(out, DuelNews::NoPlayerTarget);
            }
        }
        if self.active {
            let opponent = if self.eqmac() {
                self.outgoing
            } else {
                self.incoming
            };
            return Self::news(
                out,
                DuelNews::AlreadyDueling {
                    at_opponent: opponent == Some(target),
                },
            );
        }
        match self.incoming {
            Some(challenger) if challenger == target => self.accept(target, out),
            Some(_) => Self::news(out, DuelNews::ConsideringAnother),
            None => {
                // A second challenge replaces the first, with no test.
                out.request_or_end(&Request::DuelRequest { other: target })?;
                self.outgoing = Some(target);
                Self::news(out, DuelNews::Challenging { target })
            }
        }
    }

    /// Accepts the waiting challenge: `OP_RequestDuel`, then
    /// `OP_DuelAccept`, each naming the challenger, then the player.
    fn accept(&mut self, challenger: u16, out: &mut Out<'_, '_>) -> Result<()> {
        out.request_or_end(&Request::DuelRequest { other: challenger })?;
        out.request_or_end(&Request::AnswerDuel {
            challenger,
            accept: true,
        })?;
        self.active = true;
        self.outgoing = Some(challenger);
        self.close_question(out, ConsentClosure::AnswerSent { accept: true })?;
        Self::news(out, DuelNews::Accepting { challenger })
    }

    /// The host's answer to its question.
    fn answer(
        &mut self,
        command: &ClientCommand,
        (offer_id, accept): (ConsentId, bool),
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let current = self.question.filter(|question| {
            question.id == offer_id
                && offer_id.session_id == world.session_id()
                && self.incoming == Some(question.challenger)
                && !self.active
                // Ours: `EQEmu` looks the one named up without checking
                // they exist, so the card never names one gone from the
                // zone. `/duel` reaches only a target in it.
                && world.spawns.get(question.challenger).is_some()
        });
        let Some(question) = current else {
            return actions::refuse(
                command,
                "That challenge to a duel is no longer current.",
                out.log,
            );
        };
        if accept {
            return self.accept(question.challenger, out);
        }
        // The program has no decline: the challenge is forgotten here and
        // nothing is sent.
        self.incoming = None;
        self.close_question(out, ConsentClosure::AnswerSent { accept: false })
    }

    /// `EQMac`'s `/decline` (0x4fc966, read 11h): during a duel it only
    /// says so; otherwise it turns the waiting challenge down with reason 0
    /// and forgets it, or says there is none. Inferred: the duel test comes
    /// first, since a duel keeps the opponent waiting in [0x798676].
    fn decline(&mut self, out: &mut Out<'_, '_>) -> Result<()> {
        if self.active {
            return Self::news(out, DuelNews::DecliningWhileDueling);
        }
        let Some(challenger) = self.incoming.take() else {
            return Self::news(out, DuelNews::NothingToDecline);
        };
        out.request_or_end(&Request::AnswerDuel {
            challenger,
            accept: false,
        })?;
        self.close_question(out, ConsentClosure::AnswerSent { accept: false })?;
        Self::news(out, DuelNews::Declining { challenger })
    }

    /// `OP_Death` (0x4a8cd5): the partner's death ends it. The program
    /// tests [0x9238d8] alone, so a challenge the player sent that was never
    /// accepted ends too (0x2f45), and a challenger's death changes nothing
    /// (R49-6d).
    fn died(
        &mut self,
        (dead, killer): (u16, u32),
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if !self.partner(dead) {
            return Ok(());
        }
        let by_player = u16::try_from(killer).is_ok_and(|killer| world.is_player(killer));
        let news = if by_player && self.active {
            out.request_or_end(&Request::DuelOver { opponent: dead })?;
            DuelNews::Won { over: dead }
        } else {
            DuelNews::Ended { opponent: dead }
        };
        self.clear(out)?;
        Self::news(out, news)
    }

    /// Another program's own refusal (0x45d5af): only from the one the
    /// player challenged. It ends the player's side and the duel, and
    /// keeps a challenge waiting for the player (R49-6d).
    fn turned_down(
        &mut self,
        by: u16,
        reason: Option<DuelAutoDecline>,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if !self.partner(by) {
            return Ok(());
        }
        self.active = false;
        self.outgoing = None;
        Self::news(out, DuelNews::TurnedDown { by, reason })
    }

    /// The partner leaving the zone (`OP_DeleteSpawn`, 0x4581b7): during
    /// the duel the player wins and the program says so to the server;
    /// before it the challenge lapses. Either way all is forgotten
    /// (R49-6d). The `EQMac` program has no such case (read 11h).
    fn departed(&mut self, spawn: u16, out: &mut Out<'_, '_>) -> Result<()> {
        if self.eqmac() {
            return Ok(());
        }
        if !self.partner(spawn) {
            // Our question cannot be answered once its challenger is gone.
            // Release it locally so another challenge can be considered.
            if self.incoming == Some(spawn) {
                return self.clear(out);
            }
            return Ok(());
        }
        let news = if self.active {
            out.request_or_end(&Request::DuelOver { opponent: spawn })?;
            DuelNews::Forfeited { opponent: spawn }
        } else {
            DuelNews::Lapsed { target: spawn }
        };
        self.clear(out)?;
        Self::news(out, news)
    }
}

impl Feature for ProgramDuel {
    fn capabilities(&self) -> Vec<crate::world::Capability> {
        let mut offered = vec![crate::world::Capability::Dueling];
        if self.eqmac() {
            offered.push(crate::world::Capability::DecliningDuels);
        }
        offered
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(command, ClientCommand::Duel(_))
    }

    fn admitted(&mut self, _world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        self.clear(out)
    }

    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        // Ours: outside a zone there's no one to send to. The program has no
        // posture or motion test for `/duel`, so none is made here.
        if !world.ready() {
            return Err(Refused::because("You can't do that now.").into());
        }
        match *command {
            ClientCommand::Duel(Stamped {
                stamp: Stamp { session_id, .. },
                command: DuelCommand::Answer { offer_id, accept },
            }) if session_id == world.session_id() => {
                Ok(self.answer(command, (offer_id, accept), world, out)?)
            }
            ClientCommand::Duel(Stamped {
                stamp: Stamp { session_id, .. },
                command: DuelCommand::Challenge { target, .. },
            }) if session_id == world.session_id() => Ok(self.duel(target, world, out)?),
            ClientCommand::Duel(Stamped {
                stamp: Stamp { session_id, .. },
                command: DuelCommand::Decline,
            }) if session_id == world.session_id() && self.eqmac() => Ok(self.decline(out)?),
            ClientCommand::Duel(Stamped {
                command: DuelCommand::Decline,
                ..
            }) if !self.eqmac() => {
                Err(Refused::because("This server's client has no /decline.").into())
            }
            _ => Err(Refused::because("That is for another session.").into()),
        }
    }

    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        match message {
            Message::ZoneOffer(_)
            | Message::ZoneAnswer(_)
            | Message::Handoff(_)
            | Message::LoggedOut => self.clear(out),
            Message::Event(WorldEvent::Death(death)) => {
                let Ok(dead) = u16::try_from(death.spawn_id) else {
                    return Ok(());
                };
                if world.is_player(dead) {
                    // The `EQMac` program keeps it; zoning clears it.
                    return if self.eqmac() {
                        Ok(())
                    } else {
                        self.clear(out)
                    };
                }
                self.died((dead, death.killer_id), world, out)
            }
            Message::Event(WorldEvent::Duel(DuelUpdate::Challenge { from })) => {
                self.challenged(*from, world, out)
            }
            Message::Event(WorldEvent::Duel(DuelUpdate::AutoDeclined { by, reason })) => {
                self.turned_down(*by, *reason, out)
            }
            // `EQMac`'s refusal (0x4e9fa3, read 11h), which TAKP relays.
            Message::Event(WorldEvent::Duel(DuelUpdate::Refused { from, reason })) => {
                let reason = match reason {
                    DuelRefusal::Declined => Some(DuelAutoDecline::Ignored),
                    DuelRefusal::Dueling => Some(DuelAutoDecline::Dueling),
                    DuelRefusal::Considering => Some(DuelAutoDecline::Considering),
                    DuelRefusal::Other(_) => None,
                };
                self.turned_down(*from, reason, out)
            }
            Message::Event(WorldEvent::Despawn(spawn)) => self.departed(*spawn, out),
            // The program has no case for `OP_DuelAccept`, and Titanium
            // carries no client's refusal.
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests;
