//! The requests a session waits for an answer to, and how each wait stands.
//!
//! A server may answer late, and refuses some requests without a word. The
//! session waits a limited time for each kind of request, so none can hold
//! its feature for the rest of a zone stay. It tells the host how each kind
//! stands, so that an interface and a script can tell "still waiting" from
//! "the server never answered".

use serde::Serialize;

/// A kind of request the session waits for an answer to.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitedRequest {
    /// Asking a guildmaster to train.
    TrainingOpening,
    /// Practicing a skill or a language.
    Practice,
    /// Memorizing, forgetting, scribing, moving or deleting a spell.
    SpellbookEdit,
    /// Buying from a merchant or selling to one.
    MerchantTrade,
    /// Opening a crafting station.
    StationOpening,
    /// Closing a crafting station.
    StationClosing,
    /// Combining a container's contents.
    Combine,
    /// Asking for the target of another player.
    Assist,
    /// Bandaging oneself.
    Bandage,
    /// Putting a poison on a weapon.
    Poison,
    /// Begging, or picking a pocket.
    Ask,
    /// Joining a group by accepting an invitation to it.
    GroupJoin,
    /// Asking an adventure merchant for a list of what they sell.
    AdventureOpening,
}

impl WaitedRequest {
    /// Its name in a log record.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::TrainingOpening => "training_opening",
            Self::Practice => "practice",
            Self::SpellbookEdit => "spellbook_edit",
            Self::MerchantTrade => "merchant_trade",
            Self::StationOpening => "station_opening",
            Self::StationClosing => "station_closing",
            Self::Combine => "combine",
            Self::Assist => "assist",
            Self::Bandage => "bandage",
            Self::Poison => "poison",
            Self::Ask => "ask",
            Self::GroupJoin => "group_join",
            Self::AdventureOpening => "adventure_opening",
        }
    }
}

/// How the requests of one kind stand together.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WaitState {
    /// None is unanswered, or those that are no longer matter: the same may
    /// be asked again.
    #[default]
    Settled,
    /// One waits for its answer, within the time it may take.
    Waiting,
    /// None waits any more, but the server left one unanswered so lately
    /// that it may yet carry it out. Whether the same may be asked again
    /// meanwhile depends on the kind.
    Late,
}

/// News of how the requests of one kind stand.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct RequestWait {
    /// The kind of request.
    pub request: WaitedRequest,
    /// How its requests stand now.
    pub state: WaitState,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kind_is_logged_and_serialized_under_one_name() {
        for request in [
            WaitedRequest::TrainingOpening,
            WaitedRequest::Practice,
            WaitedRequest::SpellbookEdit,
            WaitedRequest::MerchantTrade,
            WaitedRequest::StationOpening,
            WaitedRequest::StationClosing,
            WaitedRequest::Combine,
            WaitedRequest::Assist,
            WaitedRequest::Bandage,
            WaitedRequest::Poison,
            WaitedRequest::Ask,
            WaitedRequest::GroupJoin,
            WaitedRequest::AdventureOpening,
        ] {
            assert_eq!(serde_json::to_value(request).unwrap(), request.name());
        }
    }
}
