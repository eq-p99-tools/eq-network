//! Opt-in replies to server-driven P99 presence polls.
//!
//! The 3..=60 second delay is application policy, not evidence of native
//! timing, human behavior, server acceptance or detection properties.

use super::{actions, servers::ServerType, ClientCommand, Events};
use anyhow::Result;
use eq_network_game::list_poll::{self, Poll};
use eq_network_game::{settings::SettingCommand, stamp::Stamp, stamp::Stamped};
use rand::Rng;
use std::{
    cell::Cell,
    time::{Duration, Instant},
};

const SHORTEST_REPLY: u64 = 3;
const LONGEST_REPLY: u64 = 60;

/// Per-zone reply state. Dropping it cancels the owed reply.
#[derive(Default)]
pub(super) struct Replies {
    due: Option<Instant>,
}

impl Replies {
    /// Applies the runtime preference before ordinary lifecycle/action gates.
    pub(super) fn configure(
        &mut self,
        server: &dyn ServerType,
        command: &ClientCommand,
        session_id: u64,
        enabled: &Cell<bool>,
        log: &mut Events<'_>,
    ) -> Result<bool> {
        let ClientCommand::Setting(Stamped {
            stamp: Stamp {
                session_id: requested,
                ..
            },
            command: SettingCommand::ListPolls { enabled: choice },
        }) = command
        else {
            return Ok(false);
        };
        if *requested != session_id {
            actions::refuse(
                command,
                "The command belongs to another zone admission",
                log,
            )?;
        } else if !server.rules().list_polls.value {
            actions::refuse(command, "Not available on this server", log)?;
        } else {
            enabled.set(*choice);
            if !choice {
                self.due = None;
            }
        }
        Ok(true)
    }

    /// Decodes messages even when automatic replies are disabled. A population
    /// notice never joins a list or owes a presence reply.
    pub(super) fn observe(
        &mut self,
        server: &dyn ServerType,
        allowed: bool,
        opcode: u16,
        body: &[u8],
        now: Instant,
        log: &mut Events<'_>,
    ) -> Result<bool> {
        if opcode != list_poll::OPCODE || !server.rules().list_polls.value {
            return Ok(false);
        }
        self.due = None;
        match list_poll::decode(body) {
            Some(Poll::Population { players }) => log.diagnostic(format!(
                "/list population: {players}; joining requires an explicit player action."
            ))?,
            Some(Poll::Presence) => {
                log.diagnostic("Received a /list presence poll.".into())?;
                if allowed {
                    let wait = rand::thread_rng().gen_range(SHORTEST_REPLY..=LONGEST_REPLY);
                    self.due = Some(now + Duration::from_secs(wait));
                }
            }
            None => {
                log.gap(
                    opcode,
                    Some("a /list message"),
                    body,
                    crate::client::GapKind::Unreadable {
                        part: "/list message".to_owned(),
                        error: "unrecognized".to_owned(),
                    },
                )?;
                log.diagnostic(format!(
                    "Unrecognized /list message ({} bytes); no reply scheduled.",
                    body.len()
                ))?;
            }
            Some(_) => {}
        }
        Ok(true)
    }

    /// Sends at most once; disabling, death or transfer cancels the owed reply.
    pub(super) fn tick(
        &mut self,
        now: Instant,
        allowed: bool,
        session: &mut dyn eq_network_transport::Transport,
        log: &mut Events<'_>,
    ) -> Result<()> {
        if !allowed {
            self.due = None;
        }
        if self.due.is_some_and(|due| due <= now) {
            self.due = None;
            let reply = list_poll::present();
            session.send(reply.opcode, &reply.body)?;
            log.diagnostic("Sent a /list presence reply; server acceptance is unverified.".into())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
