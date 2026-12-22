//! The choices a player makes for their character that the server keeps or
//! the session answers by: the chat filters, automatic list presence
//! replies, the helm and armor shown and looking for a group.

/// What the player chooses for their character on the server. Each arrives
/// under one [`Stamp`](crate::stamp::Stamp) in a
/// [`Stamped`](crate::stamp::Stamped) envelope, and none grows stale with
/// age.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingCommand {
    /// Change the current character's server filters. Every later zone-in
    /// sends them; where the server type takes a change mid-zone
    /// ([`crate::world::Capability::ServerFiltersAtOnce`]) they are sent at
    /// once too. When the official client sends them again is unread
    /// (recording checklist 6.494c).
    ServerFilters {
        /// The character's filters.
        filters: crate::filters::ServerFilters,
    },
    /// Enable or disable automatic P99 list presence replies for this
    /// character until returning to character selection. Disabling cancels
    /// an owed reply, including while dead or transferring zones.
    ListPolls {
        /// Whether future presence polls may be answered automatically.
        enabled: bool,
    },
    /// Show or hide the player's helm to others: the Titanium client's
    /// option, sent on every change of it.
    ShowHelm {
        /// Whether the helm shows.
        show: bool,
    },
    /// Whether other players hear of a change to the armor the player wears
    /// from the neck down; they always hear of the head and hands. The
    /// Titanium client tells them where its character draws with one of the
    /// newer models (Luclin's), and never with a classic one (program read
    /// of 0x4845d8). Each admission starts with false.
    TellArmor {
        /// Whether others hear of it.
        on: bool,
    },
    /// Say the player looks for a group, or no longer: `/lfg`. `on` sets
    /// it; None turns it the other way (checklist 6.515, the word forms
    /// pending R49-6i).
    LookForGroup {
        /// The state asked for, or None to turn it over.
        on: Option<bool>,
    },
}

impl SettingCommand {
    /// The command's name, without any payload, for diagnostics.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::ServerFilters { .. } => "SetServerFilters",
            Self::ListPolls { .. } => "AnswerListPolls",
            Self::ShowHelm { .. } => "ShowHelm",
            Self::TellArmor { .. } => "TellArmor",
            Self::LookForGroup { .. } => "LookForGroup",
        }
    }
}
