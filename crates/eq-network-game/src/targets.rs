//! The player's target as the server sets it, and whom that target targets.
//!
//! The servers set the player's target themselves at times, with
//! `OP_TargetCommand`: `EQEmu` as a sense spell or a corpse locator picks a
//! spawn (`zone/spell_effects.cpp`, `Client::LocateCorpse`) and from Perl's
//! `SendTargetCommand`; TAKP and Quarm as they refuse a mouse target,
//! putting back the last target or none, and they echo the player's own
//! `OP_TargetMouse` as the player clears their target
//! (`Client::Handle_OP_TargetCommand`). `EQEmu` tells the player whom their
//! target targets (`OP_TargetHoTT`) as the player's target changes and as
//! the target's own does (`EntityList::UpdateHoTT`).
//!
//! Layout reference: `ClientTarget_Struct`, a 32-bit spawn on Titanium
//! (`EQEmu`'s `common/eq_packet_structs.h`) and a 16-bit one on `EQMac`
//! (TAKP's).
use anyhow::{Context, Result};

/// Session-owned target identity. A new revision invalidates queued actions,
/// even when the selected spawn ID has returned to the same value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct TargetState {
    /// Monotonic within one zone admission; not a wire acknowledgment.
    pub revision: u64,
    /// The raw selected ID, including an unresolved server selection.
    pub spawn_id: Option<u16>,
    /// Whether the selection names the current visible incarnation, or none.
    pub available: bool,
}

impl Default for TargetState {
    fn default() -> Self {
        Self {
            revision: 0,
            spawn_id: None,
            available: true,
        }
    }
}

/// `OP_TargetCommand`: the target the server sets, or 0 for none.
pub const TARGET_COMMAND_OPCODE: u16 = 0x1477;
/// `EQMac`'s `OP_TargetCommand`.
pub const EQMAC_TARGET_COMMAND_OPCODE: u16 = 0xfe41;
/// `EQMac`'s `OP_TargetMouse`, the player's own, which TAKP and Quarm echo
/// as the player clears their target.
pub const EQMAC_TARGET_MOUSE_OPCODE: u16 = 0x6241;
/// `OP_TargetHoTT`: whom the player's target targets, or 0 for no one.
pub const TARGET_OF_TARGET_OPCODE: u16 = 0x6a12;

/// Decodes Titanium's target: a spawn in 32 bits, none for 0.
///
/// # Errors
/// Rejects any length other than four bytes, and a spawn beyond 16 bits.
pub fn titanium_target(body: &[u8]) -> Result<Option<u16>> {
    let bytes: [u8; 4] = body.try_into().context("invalid target length")?;
    let spawn = u16::try_from(u32::from_le_bytes(bytes)).context("target beyond any spawn")?;
    Ok((spawn != 0).then_some(spawn))
}

/// Decodes `EQMac`'s target: a spawn in 16 bits, none for 0.
///
/// # Errors
/// Rejects any length other than two bytes.
pub fn eqmac_target(body: &[u8]) -> Result<Option<u16>> {
    let bytes: [u8; 2] = body.try_into().context("invalid EQMac target length")?;
    let spawn = u16::from_le_bytes(bytes);
    Ok((spawn != 0).then_some(spawn))
}

/// What a client generation's program refuses or hides by a spawn's body
/// type ([`crate::world::SpawnState::body_type`]). A spawn whose body type
/// is unknown is never refused, kept from use or hidden.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TargetRules {
    /// The body types the program's target setter will not take: it puts
    /// the previous target back, with no line and nothing sent.
    refused: &'static [u32],
    /// The body types the program will not interact with.
    no_interaction: &'static [u32],
    /// The program hides every body type above this one.
    hidden_above: u32,
}

/// Titanium's rules (program read R44).
///
/// - Refused: 11, 60, 65 and 67. The target setter 0x4a6f0e (a left click on
///   the world, 0x4a91a4, and the use key) puts the previous target back at
///   0x4a6fd5-0x4a6ff7, and so does the view pick of key command 0x1b
///   (0x4c9585).
/// - No interaction: 11, 65 and 67. Interaction 0x4a7356 returns at once for
///   them.
/// - Hidden: above 64. The per-spawn visibility and name update 0x480409
///   returns early for them.
pub const TITANIUM_TARGETING: TargetRules = TargetRules {
    refused: &[11, 60, 65, 67],
    no_interaction: &[11, 65, 67],
    hidden_above: 0x40,
};

/// The Mac-era client's rules, as far as its servers show them. The program
/// itself is unread.
///
/// - Refused: 11, 60, 66 and 67, mostly the unseen triggers a zone works
///   with. TAKP and Quarm undo the choice of one and record the player for a
///   possible hack (`Client::Handle_OP_TargetCommand` and
///   `Mob::IsUnTargetable`), so the program is taken not to send it
///   (inferred). They let one of type 66 pass if its race is not the
///   invisible man's (127). TAKP's data has four such, by their names
///   helpers too, and this rule refuses them as well.
/// - No interaction and hidden: open, so neither is claimed.
pub const EQMAC_TARGETING: TargetRules = TargetRules {
    refused: &[11, 60, 66, 67],
    no_interaction: &[],
    hidden_above: u32::MAX,
};

impl TargetRules {
    /// Whether the program's target setter refuses a spawn of this body type.
    #[must_use]
    pub fn refuses(&self, body_type: Option<u32>) -> bool {
        body_type.is_some_and(|body| self.refused.contains(&body))
    }

    /// Whether the program will interact with a spawn of this body type.
    #[must_use]
    pub fn interacts(&self, body_type: Option<u32>) -> bool {
        !body_type.is_some_and(|body| self.no_interaction.contains(&body))
    }

    /// Whether the program hides a spawn of this body type: no name label
    /// and no per-frame visibility update.
    #[must_use]
    pub const fn hides(&self, body_type: Option<u32>) -> bool {
        matches!(body_type, Some(body) if body > self.hidden_above)
    }
}

/// What the player does about a target. Each arrives under one
/// [`Stamp`](crate::stamp::Stamp) in a [`Stamped`](crate::stamp::Stamped)
/// envelope. Removing a local fixture's NPC grows stale with age; a
/// choice of target never does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TargetCommand {
    /// Select or clear a target in the current zone session, without attacking.
    /// A host whose cast moves the target sends this after the cast, as the
    /// Titanium program tells the server of every change of target, whoever
    /// made it (0x4223fa).
    Select {
        /// Host selection sequence; correlates results with pending intent.
        request_id: u64,
        /// None clears the target; zero is not a valid selected spawn.
        spawn_id: Option<u16>,
        /// For `/pet target` and a pet's spell, the owned pet this choice was
        /// made for.
        /// Ordinary target choices leave this unset.
        expected_pet: Option<crate::pets::PetIdentity>,
    },
    /// Remove the selected NPC in a network-constrained local `EQEmu` fixture.
    DepopLocalNpc {
        /// The available target and its reconciled selection revision.
        target: TargetState,
    },
}

impl TargetCommand {
    /// Whether the command grows stale with age. Every command is named, so
    /// a new one must choose.
    #[must_use]
    pub const fn expires(&self) -> bool {
        match self {
            Self::DepopLocalNpc { .. } => true,
            Self::Select { .. } => false,
        }
    }

    /// The command's name, without any payload, for diagnostics.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Select { .. } => "SelectTarget",
            Self::DepopLocalNpc { .. } => "DepopLocalNpc",
        }
    }
}

/// What the session answers about the player's target, each for one admission
/// in an [`Admitted`](crate::stamp::Admitted) envelope.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub enum TargetAnswer {
    /// Selection request was handed to transport; this is not a server acknowledgment.
    Sent {
        /// Host choice whose submission completed.
        request_id: u64,
        /// Session target after submission, not server acceptance.
        state: TargetState,
    },
    /// Admission-scoped session projection of a server-directed target, a
    /// correlated assist selection, or a change to the selected incarnation.
    /// Never echo this as a request.
    Changed {
        /// Last local choice processed before this update.
        request_id: u64,
        /// Raw ID, availability and command-freshness revision.
        state: TargetState,
    },
    /// Local validation rejected a target request before transmission.
    Rejected {
        /// Host choice rejected locally.
        request_id: u64,
        /// Requested selection, or clearing the current target.
        spawn_id: Option<u16>,
        /// Still-current session target, when the target owner supplied it.
        state: Option<TargetState>,
        /// Validation reason; this is not a server rejection packet.
        reason: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_read_each_generations_width_and_zero_is_none() {
        assert_eq!(titanium_target(&581u32.to_le_bytes()).unwrap(), Some(581));
        assert_eq!(titanium_target(&[0; 4]).unwrap(), None);
        assert!(titanium_target(&65536u32.to_le_bytes()).is_err());
        assert_eq!(eqmac_target(&581u16.to_le_bytes()).unwrap(), Some(581));
        assert_eq!(eqmac_target(&[0; 2]).unwrap(), None);
        for body in [&[0u8; 2][..], &[0; 5]] {
            assert!(titanium_target(body).is_err());
        }
        for body in [&[0u8; 1][..], &[0; 4]] {
            assert!(eqmac_target(body).is_err());
        }
    }

    #[test]
    fn titanium_refuses_hides_and_keeps_from_use_the_body_types_it_reads() {
        let rules = TITANIUM_TARGETING;
        for body in [11, 60, 65, 67] {
            assert!(rules.refuses(Some(body)), "{body}");
        }
        for body in [0, 1, 10, 12, 21, 33, 59, 61, 64, 66, 68] {
            assert!(!rules.refuses(Some(body)), "{body}");
        }
        for body in [11, 65, 67] {
            assert!(!rules.interacts(Some(body)), "{body}");
        }
        assert!(rules.interacts(Some(60)) && rules.interacts(Some(1)));
        assert!(!rules.hides(Some(64)) && rules.hides(Some(65)));
        assert!(!rules.hides(Some(11)) && !rules.hides(Some(60)));
        assert!(rules.hides(Some(u32::MAX)));
    }

    #[test]
    fn the_mac_client_refuses_the_targets_its_servers_take_for_a_hack() {
        let rules = EQMAC_TARGETING;
        for body in 0..=255 {
            // `Mob::IsUnTargetable` in TAKP's and Quarm's zone/mob.cpp.
            let refused = matches!(body, 11 | 60 | 66 | 67);
            assert_eq!(rules.refuses(Some(body)), refused, "{body}");
            assert!(rules.interacts(Some(body)), "{body}");
            assert!(!rules.hides(Some(body)), "{body}");
        }
    }

    #[test]
    fn an_unknown_body_type_is_never_refused_kept_from_use_or_hidden() {
        for rules in [TITANIUM_TARGETING, EQMAC_TARGETING] {
            assert!(!rules.refuses(None));
            assert!(rules.interacts(None));
            assert!(!rules.hides(None));
        }
    }
}
