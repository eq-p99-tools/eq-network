//! The stamp a host puts on what it asks of one zone admission, and the
//! envelopes that carry it once for a feature's whole group of commands or
//! answers, instead of once in every variant.

use serde::Serialize;
use std::time::Instant;

/// The zone admission a command was made in, and when the host made it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    /// Current zone admission.
    pub session_id: u64,
    /// When the host made the command. Whether a command grows stale with
    /// age is its group's rule, not the stamp's.
    pub created: Instant,
}

impl Stamp {
    /// A stamp for an admission, made now: for a host that asks at once.
    #[must_use]
    pub fn now(session_id: u64) -> Self {
        Self {
            session_id,
            created: Instant::now(),
        }
    }

    /// Stamps one of a feature's commands.
    #[must_use]
    pub const fn on<C>(self, command: C) -> Stamped<C> {
        Stamped {
            stamp: self,
            command,
        }
    }
}

/// One of a feature's commands under the stamp every such command carries.
/// The session judges the stamp once, before the feature sees the command.
#[derive(Clone, Debug, PartialEq)]
pub struct Stamped<C> {
    /// The admission the command was made in, and when.
    pub stamp: Stamp,
    /// What is asked.
    pub command: C,
}

/// The session's answer to something the host asked in one zone admission.
/// A front end checks the admission once and drops an answer meant for an
/// earlier one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Admitted<E> {
    /// Admission from the request.
    pub session_id: u64,
    /// The answer.
    pub event: E,
}
