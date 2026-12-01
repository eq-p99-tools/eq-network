//! The two ways a command is not carried out: it is refused, or the session
//! is over.
//!
//! A refusal is an answer. The command's caller hears why, and the session
//! goes on. The end of a session is an `anyhow::Error`, as everywhere in
//! this crate: the connection failed, the host's handler failed, or the
//! server broke the protocol.
//!
//! The types keep the two apart. A function that decides whether a command
//! may be carried out returns `Result<_, Refused>`. [`Refused`] is not an
//! [`std::error::Error`], so `?` cannot move one into an `anyhow::Result`,
//! and an `anyhow::Error` does not turn into a [`Refused`] by itself: a
//! function that can end the session has to say what it does with a
//! refusal, and a rule cannot swallow a lost connection. A feature's
//! [`carry_out`](super::feature::Feature::carry_out) returns [`Handled`],
//! where `?` takes both and keeps which one it was.

pub(super) use eq_network_game::refusal::Refused;

/// Why a feature did not carry a command out.
#[derive(Debug)]
pub(super) enum NotDone {
    /// The command was refused. Its caller hears why and the session goes
    /// on.
    Refused(Refused),
    /// The session cannot go on.
    Fatal(anyhow::Error),
}

impl NotDone {
    /// What this comes to where nothing can hear a refusal: it ends the
    /// session too.
    pub(super) fn ends_session(self) -> anyhow::Error {
        match self {
            Self::Refused(refused) => refused.to_error(),
            Self::Fatal(error) => error,
        }
    }
}

impl From<Refused> for NotDone {
    fn from(refused: Refused) -> Self {
        Self::Refused(refused)
    }
}

impl From<anyhow::Error> for NotDone {
    fn from(error: anyhow::Error) -> Self {
        Self::Fatal(error)
    }
}

/// What carrying out a command comes to: done, refused, or the session's
/// end.
pub(super) type Handled = Result<(), NotDone>;
