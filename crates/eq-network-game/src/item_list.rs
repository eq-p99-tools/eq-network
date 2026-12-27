//! Project 1999 item lists. Only the player may join a list, type an
//! answer or confirm a check. The session never transmits the number.
use crate::command::EncodedCommand;
use serde::Serialize;

/// A player action under the current zone admission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemListCommand {
    /// Ask for the population with a bare /list.
    Status,
    /// Respond to the population dialog.
    Join {
        /// The population prompt being answered.
        prompt_id: u64,
        /// True only when the player explicitly accepts.
        accept: bool,
    },
    /// Supply the player's locally typed /list afk number.
    Answer {
        /// The current presence prompt.
        prompt_id: u64,
        /// The number the player typed.
        number: u32,
    },
    /// The player acknowledged the presence dialog.
    Confirm {
        /// The exact prompt the player dismissed.
        prompt_id: u64,
    },
}

impl ItemListCommand {
    /// The exact dialog this request refers to, if any.
    #[must_use]
    pub const fn prompt_id(&self) -> Option<u64> {
        match self {
            Self::Status => None,
            Self::Join { prompt_id, .. }
            | Self::Answer { prompt_id, .. }
            | Self::Confirm { prompt_id } => Some(*prompt_id),
        }
    }
}
/// A dialog or local result for the current admission. Resolving a dialog
/// says nothing about the server's decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum ItemListEvent {
    /// Show this offer in place of any older offer.
    Population {
        /// Use this ID for the player's decision.
        prompt_id: u64,
        /// The number the server reported.
        players: u32,
    },
    /// Show this check in place of any earlier check.
    Check {
        /// Use this ID for both typing and confirming.
        prompt_id: u64,
        /// If present, ask the player to type this number before confirming.
        number: Option<u32>,
    },
    /// A plain check was confirmed by the player's explicit preference.
    /// Supersedes any earlier check in this admission, never a join offer.
    Confirmed {
        /// The plain check the host may now dismiss.
        prompt_id: u64,
    },
    /// Dismiss the corresponding offer or check.
    Resolved {
        /// The dialog the player finished.
        prompt_id: u64,
    },
    /// The player acknowledged a missed check. Show the local removal notice.
    Removed {
        /// The missed check to dismiss.
        prompt_id: u64,
    },
    /// A request could not be processed. Keep any current prompt open.
    Refused {
        /// The request's dialog, or None for a status request.
        prompt_id: Option<u64>,
        /// Why this request was refused.
        reason: String,
    },
}

/// Request the local list population.
#[must_use]
pub fn status() -> EncodedCommand {
    EncodedCommand {
        opcode: OPCODE,
        body: vec![1, 0, 0, 0, 0],
    }
}

/// Ask to join after the player accepts the population dialog.
#[must_use]
pub fn join() -> EncodedCommand {
    EncodedCommand {
        opcode: OPCODE,
        body: vec![1, 1, 0, 0, 0],
    }
}

/// The fixed action for a second check while the first is pending.
#[must_use]
pub fn repeat() -> EncodedCommand {
    EncodedCommand {
        opcode: OPCODE,
        body: vec![3, 0, 0, 0, 0],
    }
}

/// Application opcode for Project 1999 item lists.
pub const OPCODE: u16 = 0x1253;

/// A recognized server list message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Poll {
    /// A population notice offering the player a separate join confirmation.
    Population {
        /// Number of players reported on the list.
        players: u32,
    },
    /// A presence check. The session chooses whether to show a number.
    Presence,
}

/// Reads the population or presence check from an item list message.
///
/// Mode 1 needs a four-byte little-endian population after its mode byte;
/// mode 2 consumes only its mode byte. Trailing bytes are ignored.
/// Unknown modes and truncated populations return `None`.
#[must_use]
pub fn decode(body: &[u8]) -> Option<Poll> {
    let (&kind, rest) = body.split_first()?;
    match kind {
        1 => Some(Poll::Population {
            players: u32::from_le_bytes(rest.get(..4)?.try_into().ok()?),
        }),
        2 => Some(Poll::Presence),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn population_is_not_a_presence_challenge_or_captcha() {
        assert_eq!(
            decode(&[1, 0x39, 0x30, 0, 0]),
            Some(Poll::Population { players: 12_345 })
        );
        assert_eq!(
            decode(&[1, 0, 0, 0, 0]),
            Some(Poll::Population { players: 0 })
        );
        assert_eq!(decode(&[2]), Some(Poll::Presence));
        assert_eq!(decode(&[2, 9, 9, 9, 9]), Some(Poll::Presence));
    }

    #[test]
    fn unknown_and_truncated_messages_are_not_promoted_to_polls() {
        for body in [&[][..], &[3, 0, 0, 0, 0], &[255], &[1], &[1, 0, 0]] {
            assert_eq!(decode(body), None);
        }
    }

    #[test]
    fn a_repeat_is_distinct_from_status_and_explicit_join() {
        assert_eq!(status().opcode, OPCODE);
        assert_eq!(status().body, [1, 0, 0, 0, 0]);
        assert_eq!(join().opcode, OPCODE);
        assert_eq!(join().body, [1, 1, 0, 0, 0]);
        assert_eq!(
            decode(&[1, 7, 0, 0, 0, 5]),
            Some(Poll::Population { players: 7 })
        );
        assert_eq!(
            decode(&[1, 255, 255, 255, 255]),
            Some(Poll::Population { players: u32::MAX })
        );
        assert_eq!(
            repeat(),
            EncodedCommand {
                opcode: OPCODE,
                body: vec![3, 0, 0, 0, 0],
            }
        );
    }
}
