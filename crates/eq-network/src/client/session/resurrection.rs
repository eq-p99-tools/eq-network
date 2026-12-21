//! Being resurrected. The session offers one answer to the admitted player
//! for the server's exact packet. Movement and recovery come from the server,
//! but for TAKP's completion of an accepted offer, which moves the player as
//! the `EQMac` program's own transfer request (6.596).
use super::{
    confirmations::{closed, interrupted, Pending, TITANIUM_TIMEOUT},
    feature::{Feature, Handled, Out, Refused, World},
    ClientCommand, ClientEvent,
};
use crate::client::GapKind;
use anyhow::Result;
use eq_network_game::{confirmations::AnswerCommand, stamp::Stamped};
use eq_network_game::{
    confirmations::{ConsentClosure, ConsentKind, ConsentOffer},
    message::Message,
    request::Request,
    resurrection::{ResurrectionOffer, EQMAC_COMPLETE_OPCODE},
    world::WorldEvent,
};
use std::time::{Duration, Instant};

/// Answers offers to resurrect the player.
pub(super) struct Resurrection {
    pending: Pending<ResurrectionOffer>,
    p99: bool,
    /// How long a question stays open before the session declines it.
    timeout: Duration,
    /// Whether the server may send its completion of an accepted offer for
    /// the client to follow (`EQMac`).
    follows_completion: bool,
    /// The offer this admission accepted, until its completion, a transfer,
    /// the player's death or its deadline.
    accepted: Option<ConsentOffer<ResurrectionOffer>>,
}

impl Default for Resurrection {
    fn default() -> Self {
        Self {
            pending: Pending::default(),
            p99: false,
            timeout: TITANIUM_TIMEOUT,
            follows_completion: false,
            accepted: None,
        }
    }
}

impl Resurrection {
    /// Uses Titanium consent for ordinary addressed P99 resurrection spells.
    pub(super) fn project1999() -> Self {
        Self {
            p99: true,
            ..Self::default()
        }
    }

    /// TAKP and Quarm: `EQMac`'s packets (6.596), a question left open an
    /// hour, and TAKP's completion followed only for the accepted offer.
    pub(super) fn eqmac(timeout: Duration) -> Self {
        Self {
            timeout,
            follows_completion: true,
            ..Self::default()
        }
    }

    /// Follows a completion of the offer this admission accepted, and
    /// records any other as a gap.
    fn complete(
        &mut self,
        completed: &ResurrectionOffer,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let reason = if !self.follows_completion {
            "a resurrection completion this server is not known to send"
        } else if let Some(accepted) = self.accepted.take_if(|accepted| {
            accepted.id.session_id == world.session_id() && out.now < accepted.expires_at
        }) {
            if let Some(go) = accepted.offer.eqmac_move(completed) {
                world.happened(Message::ZoneOffer(go));
                return Ok(());
            }
            "a resurrection completion unlike the offer accepted"
        } else {
            "a resurrection completion with no offer accepted in this admission"
        };
        out.log.gap(
            EQMAC_COMPLETE_OPCODE,
            Some("OP_RezzComplete"),
            completed.wire_identity(),
            GapKind::Unread {
                reason: reason.to_owned(),
            },
        )
    }
}

impl Feature for Resurrection {
    #[cfg(test)]
    fn kept_rules(&self) -> Vec<(&'static str, String)> {
        vec![
            (
                "resurrection_question",
                if self.p99 { "Addressed" } else { "Any" }.into(),
            ),
            (
                "resurrection_yes",
                if self.follows_completion {
                    "ClientFollows"
                } else {
                    "ServerMoves"
                }
                .into(),
            ),
            ("resurrection_wait", format!("{:?}", self.timeout)),
        ]
    }

    fn capabilities(&self) -> Vec<crate::world::Capability> {
        vec![crate::world::Capability::Resurrection]
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(
            command,
            ClientCommand::Answer(Stamped {
                command: AnswerCommand::Resurrection { .. },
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
        let ClientCommand::Answer(Stamped {
            command:
                AnswerCommand::Resurrection {
                    offer_id, accept, ..
                },
            ..
        }) = *command
        else {
            return Ok(());
        };
        self.tick(out.now, world, out)?;
        let Some(question) = self.pending.take(offer_id, world) else {
            return Err(Refused::because("That resurrection offer is no longer current.").into());
        };
        // The question is spent either way: the answer is the server's due.
        out.request_or_end(&Request::AnswerResurrection {
            offer: question.offer.clone(),
            accept,
        })?;
        if self.follows_completion && accept {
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
                Message::Resurrection(_) | Message::ResurrectionCompleted(_)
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
        if let Message::ResurrectionCompleted(completed) = message {
            return self.complete(completed, world, out);
        }
        let Message::Resurrection(offer) = message else {
            return Ok(());
        };
        if self.p99 && !offer.valid_p99_question() {
            return out
                .log
                .dropped("a resurrection offer whose fields ask no question");
        }
        if world
            .player
            .as_ref()
            .is_none_or(|player| !player.name.eq_ignore_ascii_case(&offer.recipient))
        {
            return out.log.dropped("a resurrection offer to another player");
        }
        match self.pending.open(
            offer,
            world,
            ConsentKind::Resurrection,
            out.now + self.timeout,
            self.p99.then(|| offer.wire_identity()),
        ) {
            Ok(question) => out
                .log
                .send(ClientEvent::World(WorldEvent::Resurrection(question))),
            Err(why) => out.log.dropped(why),
        }
    }

    fn tick(&mut self, now: Instant, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        if world.lifecycle.blocks_motion()
            || self
                .accepted
                .as_ref()
                .is_some_and(|accepted| now >= accepted.expires_at)
        {
            self.accepted = None;
        }
        if let Some(ConsentOffer { id, offer, .. }) = self.pending.elapsed(now, world, out)? {
            out.request_or_end(&Request::AnswerResurrection {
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
