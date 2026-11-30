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
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stamped<C> {
    /// The admission the command was made in, and when.
    pub stamp: Stamp,
    /// What is asked.
    pub command: C,
}

impl<C> Stamped<C> {
    /// The same stamp over a borrow of the command, for a reader that
    /// needs both and keeps neither.
    #[must_use]
    pub const fn as_ref(&self) -> Stamped<&C> {
        Stamped {
            stamp: self.stamp,
            command: &self.command,
        }
    }

    /// The same stamp over what `change` makes of the command.
    #[must_use]
    pub fn map<D>(self, change: impl FnOnce(C) -> D) -> Stamped<D> {
        Stamped {
            stamp: self.stamp,
            command: change(self.command),
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_borrowed_or_changed_command_keeps_its_stamp() {
        let stamp = Stamp::now(7);
        let stamped = stamp.on(String::from("step"));
        let borrowed = stamped.as_ref();
        assert_eq!(borrowed.stamp, stamp);
        assert_eq!(borrowed.command, "step");
        let changed = stamped.map(|command| command.len());
        assert_eq!(changed, stamp.on(4));
    }
}
