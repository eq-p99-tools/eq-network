//! The server's questions the player answers: a sacrifice, which takes the
//! player's life for the caster's gain, and a translocate, which moves them.
//! Resurrection, sacrifice and translocate carry admission-scoped identities. The
//! server still owns the outcome, and transfers follow its movement messages.
//! A challenge to a duel is the program's own ([`super::duel`]).
use super::{
    feature::{Feature, Handled, Out, Refused, World},
    ClientCommand, ClientEvent,
};
use anyhow::Result;
use eq_network_game::{confirmations::ConsentCommand, stamp::Stamped};
use eq_network_game::{
    confirmations::{
        ConsentClosure, ConsentId, ConsentKind, ConsentOffer, SacrificeOffer, TranslocateOffer,
    },
    message::Message,
    request::Request,
    world::WorldEvent,
};

use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

/// Titanium's five-minute consent window. `eqgame.exe` opens translocate at
/// 0x4561bd and resurrection at 0x459b61. The timer at 0x547f0a dismisses
/// with result 2 (0x547eff). Both callback branches send a decline
/// (translocate at 0x499ef3 and resurrection at 0x499f3a).
pub(super) const TITANIUM_TIMEOUT: Duration = Duration::from_secs(300);

/// Sacrifice's distinct hour-long question (`eqgame.exe` 0x453062 passes
/// 3,600,000 to the confirmation manager, with callback 0x499a49 case 0x65).
pub(super) const TITANIUM_SACRIFICE_TIMEOUT: Duration = Duration::from_secs(3600);

/// Bound the replay history without ever evicting an identity that could replay.
const MAX_ISSUED_CONSENT: usize = 1024;

/// The latest live question of one kind in a zone feature.
pub(super) struct Pending<T> {
    sequence: u64,
    current: Option<ConsentOffer<T>>,
    /// Exact P99 packets already issued as questions during this admission.
    issued_wire: BTreeSet<Box<[u8]>>,
}

impl<T> Default for Pending<T> {
    fn default() -> Self {
        Self {
            sequence: 0,
            current: None,
            issued_wire: BTreeSet::new(),
        }
    }
}

impl<T: Clone + PartialEq> Pending<T> {
    /// Registers a new question. A duplicate of the pending packet retains
    /// its identity and deadline. P99 supplies an exact wire identity because
    /// no established nonce distinguishes a replay from a fresh identical offer.
    ///
    /// # Errors
    /// Returns why the offer is no new question, in fixed words for its gap.
    pub(super) fn open(
        &mut self,
        offer: &T,
        world: &World,
        kind: ConsentKind,
        deadline: Instant,
        wire_identity: Option<&[u8]>,
    ) -> Result<ConsentOffer<T>, &'static str> {
        if !world.ready() || world.lifecycle.blocks_motion() {
            return Err("an offer during death or a zone transfer");
        }
        if self
            .current
            .as_ref()
            .is_some_and(|current| current.offer == *offer)
        {
            return Err("an offer already open, sent again");
        }
        let past_the_most = "an offer past the most one zone visit asks";
        let next_sequence = self.sequence.checked_add(1).ok_or(past_the_most)?;
        if let Some(bytes) = wire_identity {
            if self.issued_wire.contains(bytes) {
                return Err("an offer like one already asked in this zone visit");
            }
            if self.issued_wire.len() >= MAX_ISSUED_CONSENT {
                return Err(past_the_most);
            }
            self.issued_wire.insert(bytes.into());
        }
        self.sequence = next_sequence;
        let question = ConsentOffer {
            id: ConsentId {
                session_id: world.session_id(),
                kind,
                sequence: self.sequence,
            },
            offer: offer.clone(),
            expires_at: deadline,
        };
        self.current = Some(question.clone());
        Ok(question)
    }

    /// Consumes the exact offer once. A stale answer leaves its replacement.
    pub(super) fn take(&mut self, id: ConsentId, world: &World) -> Option<ConsentOffer<T>> {
        if id.session_id != world.session_id() || !world.ready() || world.lifecycle.blocks_motion()
        {
            return None;
        }
        self.current.take_if(|current| current.id == id)
    }

    /// Discards consent across death, zoning and logout.
    pub(super) fn invalidate(
        &mut self,
        message: &Message,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if let Some(current) = self.current.take_if(|_| interrupted(message, world)) {
            closed(out, current.id, ConsentClosure::Interrupted)?;
        }
        Ok(())
    }

    /// Takes an elapsed question once, or interrupts it if the admission
    /// can no longer answer.
    pub(super) fn elapsed(
        &mut self,
        now: Instant,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Result<Option<ConsentOffer<T>>> {
        if world.lifecycle.blocks_motion() {
            if let Some(current) = self.current.take() {
                closed(out, current.id, ConsentClosure::Interrupted)?;
            }
            return Ok(None);
        }
        Ok(self.current.take_if(|current| now >= current.expires_at))
    }
}

/// Both open questions and accepted continuations lose their admission
/// context on any transfer or own death.
pub(super) fn interrupted(message: &Message, world: &World) -> bool {
    world.lifecycle.blocks_motion()
        || matches!(
            message,
            Message::ZoneOffer(_)
                | Message::ZoneAnswer(_)
                | Message::Handoff(_)
                | Message::LoggedOut
        )
        || matches!(message, Message::Event(event) if world.owns_death(event))
}

pub(super) fn closed(out: &mut Out<'_, '_>, id: ConsentId, closure: ConsentClosure) -> Result<()> {
    out.log.send(ClientEvent::World(WorldEvent::ConsentClosed {
        id,
        closure,
    }))
}

/// Answers one exact, current sacrifice question. Raw observations alone
/// never authorize an answer; an explicit Yes still belongs to the player.
pub(super) struct Sacrifice {
    pending: Pending<SacrificeOffer>,
    timeout: Duration,
}

impl Sacrifice {
    pub(super) fn new(timeout: Duration) -> Self {
        Self {
            pending: Pending::default(),
            timeout,
        }
    }

    /// A reused feature must not carry consent into another admission,
    /// including a reset before that admission has yielded a player.
    fn scope(&mut self, world: &World, out: &mut Out<'_, '_>) -> Result<()> {
        if let Some(question) = self
            .pending
            .current
            .take_if(|question| question.id.session_id != world.session_id() || !world.ready())
        {
            closed(out, question.id, ConsentClosure::Interrupted)?;
        }
        Ok(())
    }
}

impl Feature for Sacrifice {
    #[cfg(test)]
    fn kept_rules(&self) -> Vec<(&'static str, String)> {
        vec![("sacrifice_wait", format!("{:?}", self.timeout))]
    }

    fn capabilities(&self) -> Vec<crate::world::Capability> {
        vec![crate::world::Capability::Sacrifice]
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(
            command,
            ClientCommand::Consent(Stamped {
                command: ConsentCommand::Sacrifice { .. },
                ..
            })
        )
    }

    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        let ClientCommand::Consent(Stamped {
            command: ConsentCommand::Sacrifice { offer_id, accept },
            ..
        }) = *command
        else {
            return Ok(());
        };
        self.tick(out.now, world, out)?;
        let Some(question) = self.pending.take(offer_id, world) else {
            return Err(Refused::because("That sacrifice offer is no longer current.").into());
        };
        out.request_or_end(&Request::AnswerSacrifice {
            offer: question.offer,
            accept,
        })?;
        Ok(closed(
            out,
            offer_id,
            ConsentClosure::AnswerSent { accept },
        )?)
    }

    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        self.scope(world, out)?;
        self.pending.invalidate(message, world, out)?;
        let Message::Event(WorldEvent::SacrificeOffer(offer)) = message else {
            return Ok(());
        };
        // Every received application offer replaces, even an identical one.
        // Reliable transport duplicate suppression is not consent identity.
        // Do not decline the replaced offer: the server may await the new one.
        let previous = self.pending.current.take();
        match self.pending.open(
            offer,
            world,
            ConsentKind::Sacrifice,
            out.now + self.timeout,
            None,
        ) {
            Ok(question) => out
                .log
                .send(ClientEvent::World(WorldEvent::SacrificeQuestion(question))),
            Err(why) => {
                if let Some(previous) = previous {
                    closed(out, previous.id, ConsentClosure::Interrupted)?;
                }
                out.log.dropped(why)
            }
        }
    }

    fn connection_ended(&mut self, _world: &mut World) {
        // No answer or timeout survives the transport that owned the offer.
        // Keep the sequence so a reused feature cannot revive an old identity.
        self.pending.current = None;
    }

    fn tick(&mut self, now: Instant, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        self.scope(world, out)?;
        if let Some(question) = self
            .pending
            .current
            .take_if(|_| world.lifecycle.blocks_motion())
        {
            return closed(out, question.id, ConsentClosure::Interrupted);
        }
        // 0x547f0a expires strictly after the stored deadline, not at equality.
        // Keep the other consent kinds' existing deadline rules unchanged.
        if let Some(ConsentOffer { id, offer, .. }) = self
            .pending
            .current
            .take_if(|question| now > question.expires_at)
        {
            // Native dialog expiry yields result 2, hence No (0x547ed0,
            // 0x499a49). It can never turn a timeout into an acceptance.
            out.request_or_end(&Request::AnswerSacrifice {
                offer,
                accept: false,
            })?;
            closed(out, id, ConsentClosure::Expired)?;
        }
        Ok(())
    }
}

/// Answers offers to translocate the player.
pub(super) struct Translocate {
    pending: Pending<TranslocateOffer>,
    timeout: Duration,
    p99: bool,
    /// One explicit Yes awaiting a matching received continuation.
    accepted: Option<ConsentOffer<TranslocateOffer>>,
}

impl Translocate {
    pub(super) fn new(timeout: Duration) -> Self {
        Self {
            pending: Pending::default(),
            timeout,
            p99: false,
            accepted: None,
        }
    }

    /// P99's Titanium continuation requires the same accepted offer.
    pub(super) fn project1999() -> Self {
        Self {
            p99: true,
            ..Self::new(TITANIUM_TIMEOUT)
        }
    }

    /// Follows one received completion for a still-current acceptance.
    ///
    /// # Errors
    /// Returns why the completion moves nobody, in fixed words for its gap.
    fn complete(
        &mut self,
        completed: &TranslocateOffer,
        world: &mut World,
        now: Instant,
    ) -> Result<(), &'static str> {
        let nothing_accepted = "a translocate completion with no offer accepted";
        let accepted = self.accepted.as_ref().ok_or(nothing_accepted)?;
        let (_, position) = world.player_at().ok_or(nothing_accepted)?;
        if now >= accepted.expires_at || accepted.id.session_id != world.session_id() {
            self.accepted = None;
            return Err(nothing_accepted);
        }
        let move_offer = accepted
            .offer
            .p99_completion(completed, *world.zone, position.heading)
            .ok_or("a translocate completion unlike the offer accepted")?;
        self.accepted = None;
        world.happened(Message::ZoneOffer(move_offer));
        Ok(())
    }
}

impl Feature for Translocate {
    #[cfg(test)]
    fn kept_rules(&self) -> Vec<(&'static str, String)> {
        vec![
            (
                "translocate_question",
                if self.p99 { "Addressed" } else { "Any" }.into(),
            ),
            (
                "translocate_yes",
                if self.p99 {
                    "ClientFollows"
                } else {
                    "ServerMoves"
                }
                .into(),
            ),
            ("translocate_wait", format!("{:?}", self.timeout)),
        ]
    }

    fn capabilities(&self) -> Vec<crate::world::Capability> {
        vec![crate::world::Capability::Translocate]
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(
            command,
            ClientCommand::Consent(Stamped {
                command: ConsentCommand::Translocate { .. },
                ..
            })
        )
    }

    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        let ClientCommand::Consent(Stamped {
            command:
                ConsentCommand::Translocate {
                    offer_id, accept, ..
                },
            ..
        }) = *command
        else {
            return Ok(());
        };
        self.tick(out.now, world, out)?;
        let Some(question) = self.pending.take(offer_id, world) else {
            return Err(Refused::because("That translocate offer is no longer current.").into());
        };
        // The question is spent either way: the answer is the server's due.
        out.request_or_end(&Request::AnswerTranslocate {
            offer: question.offer.clone(),
            accept,
        })?;
        if self.p99 && accept {
            self.accepted = Some(question);
        }
        Ok(closed(
            out,
            offer_id,
            ConsentClosure::AnswerSent { accept },
        )?)
    }

    fn hears(&self, message: &Message, world: &World) -> bool {
        world.ready()
            && matches!(
                message,
                Message::TranslocateOffer(_) | Message::TranslocateCompleted(_)
            )
    }

    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        self.pending.invalidate(message, world, out)?;
        if interrupted(message, world) {
            self.accepted = None;
        }
        if let Message::TranslocateCompleted(completed) = message {
            let completed = if self.p99 {
                self.complete(completed, world, out.now)
            } else {
                Err("a translocate completion this server is not known to send")
            };
            return completed.or_else(|why| out.log.dropped(why));
        }
        let Message::TranslocateOffer(offer) = message else {
            return Ok(());
        };
        if self.p99 && self.accepted.is_some() {
            return out
                .log
                .dropped("a translocate offer while an accepted one is under way");
        }
        if self.p99 && !offer.valid_p99_question() {
            return out
                .log
                .dropped("a translocate offer whose fields ask no question");
        }
        match self.pending.open(
            offer,
            world,
            ConsentKind::Translocate,
            out.now + self.timeout,
            self.p99.then(|| offer.wire_identity()),
        ) {
            Ok(question) => out
                .log
                .send(ClientEvent::World(WorldEvent::TranslocateOffer(question))),
            Err(why) => out.log.dropped(why),
        }
    }

    fn tick(&mut self, now: Instant, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        if world.lifecycle.blocks_motion()
            || self
                .accepted
                .as_ref()
                .is_some_and(|question| now >= question.expires_at)
        {
            self.accepted = None;
        }
        if let Some(ConsentOffer { id, offer, .. }) = self.pending.elapsed(now, world, out)? {
            out.request_or_end(&Request::AnswerTranslocate {
                offer,
                accept: false,
            })?;
            closed(out, id, ConsentClosure::Expired)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod sacrifice_tests;
