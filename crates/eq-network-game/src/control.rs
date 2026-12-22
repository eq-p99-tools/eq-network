//! The server's hold on the player: a stun, a charm, its own control of the
//! player on `EQMac`'s servers, and a warrior's berserk.
//!
//! A stun (`OP_Stun`) comes only to the stunned player, with its length, and
//! may receive 0 from a server trying to end it; one that runs out sends
//! nothing. Received zero is not a portable release rule: Titanium's
//! own-player handler clamps it to one second and ignores it during an
//! active stun. The session interprets the raw value for its server. A charm
//! (`OP_Charm`) comes to the whole zone as a player's charm takes hold or
//! ends, and as the server gives a player back the control it took for a
//! charm or a fear. `EQMac`'s servers say when they take the player's
//! control and give it back (`OP_FreezeClientControl`,
//! `OP_UnfreezeClientControl`, `OP_ReturnClientControl`); `EQEmu` tells a
//! Titanium client with the player's own posture instead
//! ([`PostureState::Frozen`](crate::world::PostureState::Frozen)). TAKP and
//! Quarm tell a warrior as they go berserk and calm down
//! (`OP_BerserkStart`, `OP_BerserkEnd`), and the Titanium program knows such a
//! pair too, which `EQEmu` never sends.
//!
//! Layout references: `EQEmu`'s Titanium `Stun_Struct` and `Charm_Struct`
//! (`common/patches/titanium_structs.h`) and TAKP's
//! (`common/eq_packet_structs.h`); the senders are `Client::Stun` and
//! `Client::UnStun` (`zone/spells.cpp`), `Client::AI_Start` and
//! `Client::AI_Stop` (`zone/mob_ai.cpp`), the charm effect and its fade
//! (`zone/spell_effects.cpp`) and TAKP's `Client::SendBerserkState`
//! (`zone/client.cpp`).
use crate::read::{each, half, word};
use anyhow::{bail, ensure, Context, Result};
use serde::Serialize;
use std::time::Duration;

impl crate::GameDialect {
    /// Whether this program's signed HP controls unconscious posture and
    /// voluntary input. Only Titanium's entry/recovery rules are established;
    /// Mac and later generations remain unread.
    #[must_use]
    pub const fn models_unconscious(self) -> bool {
        match self {
            Self::Titanium => true,
            Self::EqMac | Self::Rof2 => false,
        }
    }
}

/// A received own-HP report and the equipped item HP the host counted from
/// complete current inventory facts, plus separately counted local damage
/// already submitted to transport. This is not server-confirmed damage or death.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct HitPointBasis {
    /// Signed current HP exactly as received, before equipped item HP.
    pub reported_current: i32,
    /// Maximum HP exactly as received, to identify the report being counted.
    pub reported_maximum: i32,
    /// Equipped item HP, counted by the host from the worker inventory.
    pub item_hit_points: i64,
    /// Worker inventory revision used for the equipment count.
    pub inventory_revision: u64,
    /// Successfully submitted local environmental damage since this report.
    /// A fresh server HP report replaces it, even when its value repeats.
    pub local_damage: u64,
    /// Stored base after applying each submitted local damage delta, before
    /// equipped HP. None before local damage; this is not a server HP receipt.
    pub local_base: Option<i32>,
    /// Native pre-damage cutoff (-10 minus effect 328), when the host can
    /// resolve that effect total. None preserves the unknown total.
    pub damage_floor: Option<i64>,
}

impl HitPointBasis {
    /// Full signed current HP; None for inconsistent or overflowing host input.
    #[must_use]
    pub fn current(self) -> Option<i64> {
        let base = match (self.local_damage, self.local_base) {
            (0, None) => self.reported_current,
            (damage, Some(base)) if damage != 0 && (-32768..=10_000_000).contains(&base) => base,
            _ => return None,
        };
        i64::from(base).checked_add(self.item_hit_points)
    }
}

/// Applies one Titanium local damage delta to the stored base (0x41ab7e).
/// Clamp after every delta, before adding equipped HP; clamping a cumulative
/// subtraction loses earlier upper-clamp adjustments.
///
/// # Panics
/// The conversion can only panic if these internal bounds stop fitting i32.
#[must_use]
pub fn subtract_local_hit_points(base: i32, damage: u32) -> i32 {
    i32::try_from((i64::from(base) - i64::from(damage)).clamp(-32768, 10_000_000))
        .expect("stored HP bounds fit i32")
}

/// `OP_Stun`: the raw stun length in milliseconds, including zero.
pub const STUN_OPCODE: u16 = 0x1e51;
/// `EQMac`'s `OP_Stun`, the same four bytes.
pub const EQMAC_STUN_OPCODE: u16 = 0x5b41;
/// `OP_Charm`: the owner, the charmed spawn and the command, each 32 bits.
pub const CHARM_OPCODE: u16 = 0x12e5;
/// `EQMac`'s `OP_Charm`: the same fields, each 16 bits.
pub const EQMAC_CHARM_OPCODE: u16 = 0x4442;
/// `EQMac`'s `OP_FreezeClientControl`: the server takes the player's control.
pub const EQMAC_FREEZE_OPCODE: u16 = 0x6a40;
/// `EQMac`'s `OP_UnfreezeClientControl`: the server gives it back.
pub const EQMAC_UNFREEZE_OPCODE: u16 = 0x6b40;
/// `EQMac`'s `OP_ReturnClientControl`, which follows the unfreeze at once.
pub const EQMAC_RETURN_OPCODE: u16 = 0xb040;
/// Titanium's word that the player goes berserk: `eqgame.exe`'s dispatcher
/// 0x45b8f0 raises the player's strength and offence on it (0x45bb9f). It
/// reads no payload. That the state is the warrior's berserk is inferred from
/// what it adds and from `EQMac`'s pair; `EQEmu` names neither message.
pub const TITANIUM_BERSERK_START_OPCODE: u16 = 0x02fe;
/// Titanium's word that the berserk ends (0x45df15), without a payload too.
pub const TITANIUM_BERSERK_END_OPCODE: u16 = 0x5225;
/// `EQMac`'s `OP_BerserkStart`: the player, a warrior, goes berserk.
pub const EQMAC_BERSERK_START_OPCODE: u16 = 0xa941;
/// `EQMac`'s `OP_BerserkEnd`: the berserk ends.
pub const EQMAC_BERSERK_END_OPCODE: u16 = 0xaa41;

/// The session's established own-player stun state, separate from roots,
/// death, charm and other control conditions. Absence of a projected state
/// means that this admission has not established these semantics.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum StunState {
    /// No stun timer is active.
    Clear,
    /// The verified own-player stun timer is active.
    Stunned,
}

/// The length of `EQMac`'s freeze and unfreeze: the player's own name, which
/// the session has from its entry, in 65 bytes.
const EQMAC_FREEZE_LENGTH: usize = 65;

/// The races whose charm the Titanium program ignores: its `OP_Charm` handler
/// (eqgame.exe 0x453d7b) does nothing when the pet spawn's race is one of
/// these (read R49-22a). The handler also ignores a pet whose byte +0x1b3 is
/// set; which spawn field that is stays unread (row 22a-i).
pub const CHARM_IGNORED_RACES: [u32; 3] = [0x6c, 0xd8, 0x1d8];

/// A charm taking hold or ending, as the whole zone hears it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct Charm {
    /// The player who charmed the spawn, or whose charm ended; none when the
    /// server gives a player back the control it took (`Client::AI_Stop`),
    /// whether for a charm or a fear.
    pub owner_id: Option<u16>,
    /// The charmed spawn, or the player given back their control.
    pub pet_id: u16,
    /// True as the charm takes hold, false as it ends. The servers send a
    /// player's charm as it takes hold only when a player cast it; an NPC
    /// charming a player sends nothing until the player's control returns.
    pub charmed: bool,
}

impl Charm {
    /// The owner's ID after applying this message to the named existing
    /// spawn. An ownerless control return does not name a pet relationship.
    /// Release from an old owner cannot remove a newer owner's charm.
    #[must_use]
    pub fn pet_owner(self, current: Option<u16>) -> Option<u16> {
        match self
            .owner_id
            .filter(|owner| *owner != 0 && *owner != self.pet_id)
        {
            Some(owner) if self.charmed => Some(owner),
            Some(owner) if current == Some(owner) => None,
            _ => current,
        }
    }
}

/// Decodes a stun on either generation: its length, or None for received zero.
/// This raw value does not itself establish the client's release behavior.
///
/// `EQEmu` sends every stun to the player, even one shorter than the stun
/// it keeps running, and TAKP and Quarm every one, though they don't chain
/// a player's stuns; TAKP's and Quarm's crippling blow staggers a player
/// with a stun of 0. A stun that runs out sends nothing.
///
/// # Errors
/// Rejects any length other than four bytes.
pub fn stun(body: &[u8]) -> Result<Option<Duration>> {
    let bytes: [u8; 4] = body.try_into().context("invalid stun length")?;
    let milliseconds = u32::from_le_bytes(bytes);
    Ok((milliseconds != 0).then(|| Duration::from_millis(milliseconds.into())))
}

/// Decodes Titanium's charm: the owner, the charmed spawn and the command,
/// each 32 bits.
///
/// # Errors
/// Rejects any length other than 12 bytes, a spawn beyond 16 bits, no
/// charmed spawn, and a command other than 0 or 1.
pub fn titanium_charm(body: &[u8]) -> Result<Charm> {
    ensure!(body.len() == 12, "invalid charm length");
    let [owner, pet, command] = each(|index| word(body, index * 4))?;
    charm(
        u16::try_from(owner).context("charm owner beyond any spawn")?,
        u16::try_from(pet).context("charmed spawn beyond any spawn")?,
        command,
    )
}

/// Decodes `EQMac`'s charm: the owner, the charmed spawn and the command,
/// each 16 bits.
///
/// # Errors
/// Rejects any length other than six bytes, no charmed spawn, and a command
/// other than 0 or 1.
pub fn eqmac_charm(body: &[u8]) -> Result<Charm> {
    ensure!(body.len() == 6, "invalid EQMac charm length");
    let [owner, pet, command] = each(|index| half(body, index * 2))?;
    charm(owner, pet, command.into())
}

fn charm(owner: u16, pet: u16, command: u32) -> Result<Charm> {
    ensure!(pet != 0, "charm without a charmed spawn");
    let charmed = match command {
        0 => false,
        1 => true,
        _ => bail!("unknown charm command"),
    };
    Ok(Charm {
        owner_id: (owner != 0).then_some(owner),
        pet_id: pet,
        charmed,
    })
}

/// Decodes `EQMac`'s word that the server took the player's control (true)
/// or gave it back (false), from a charm, a fear or link death: its freeze,
/// and the unfreeze and return that end it back to back. Quarm sends the
/// unfreeze and return to every player as a zone shuts down, whether it
/// holds them or not. None for another opcode.
///
/// # Errors
/// Rejects a freeze or unfreeze of a length other than 65 bytes, and a
/// return with a body.
pub fn eqmac_control(opcode: u16, body: &[u8]) -> Result<Option<bool>> {
    let (controlled, length) = match opcode {
        EQMAC_FREEZE_OPCODE => (true, EQMAC_FREEZE_LENGTH),
        EQMAC_UNFREEZE_OPCODE => (false, EQMAC_FREEZE_LENGTH),
        EQMAC_RETURN_OPCODE => (false, 0),
        _ => return Ok(None),
    };
    ensure!(body.len() == length, "invalid EQMac control length");
    Ok(Some(controlled))
}

/// Decodes `EQMac`'s word that the player, a warrior, went berserk (true) or
/// calmed down (false): TAKP and Quarm send it as their health falls below
/// 35% and rises above 45% (their rules `Combat:BerserkerFrenzyStart` and
/// `End`). None for another opcode.
///
/// # Errors
/// Rejects either with a body.
pub fn eqmac_berserk(opcode: u16, body: &[u8]) -> Result<Option<bool>> {
    let berserk = match opcode {
        EQMAC_BERSERK_START_OPCODE => true,
        EQMAC_BERSERK_END_OPCODE => false,
        _ => return Ok(None),
    };
    ensure!(body.is_empty(), "invalid EQMac berserk length");
    Ok(Some(berserk))
}

/// What the host reports about the player's own life. Each arrives under
/// one [`Stamp`](crate::stamp::Stamp) in a
/// [`Stamped`](crate::stamp::Stamped) envelope, and each grows stale with age.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VitalsCommand {
    /// Count a received own-HP report with the equipped item HP the host
    /// derived from complete worker inventory facts. Titanium's unconscious
    /// transition belongs to the existing posture owner; no death is inferred.
    /// The worker refuses a basis that does not match its latest HP report.
    HitPoints {
        /// Received report and the equipment contribution, never predicted HP.
        basis: HitPointBasis,
    },
    /// Report that the player bled out: the server left their death to the
    /// client, and their HP, with what equipped items add, reached its
    /// threshold ([`crate::world::WorldEvent::DeathThreshold`]) on the
    /// server's report, with no death named for them. A host sends it once;
    /// the player is then dead, as if the server had said so.
    BledOut,
}

impl VitalsCommand {
    /// The command's name, without any payload, for diagnostics.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::HitPoints { .. } => "OwnHitPoints",
            Self::BledOut => "BledOut",
        }
    }
}

/// What the session tells of the player's own stun and consciousness, each for
/// one admission in an [`Admitted`](crate::stamp::Admitted) envelope.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum ControlAnswer {
    /// The session's interpreted own-player stun state. Revisions increase
    /// within this admission, including expiry, so a delayed projection
    /// cannot restore an old hold or release.
    Stun {
        /// Monotonic state revision within this admission.
        revision: u64,
        /// A verified stun state, not generic control ownership.
        state: StunState,
    },
    /// The posture owner's accepted HP count and unconscious state. Only
    /// Titanium has this rule; death remains separate server lifecycle news.
    Unconscious {
        /// Increases on each unconscious/awake transition this admission.
        revision: u64,
        /// Whether the accepted signed HP count is below 1.
        unconscious: bool,
        /// The accepted received report and host equipment contribution.
        basis: HitPointBasis,
    },
    /// The Titanium program's own stun roll on a bash or a kick (its hit
    /// routine 0x41c905, read R49-50) was saved by one of the player's stun
    /// resists, which the program says in colour 10. The session rolls it,
    /// as the program does, and sends nothing for it.
    StunSaved {
        /// The line: 0x1679 for the frontal stun resist, 0x2375 for the
        /// stun resist.
        string_id: u32,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_hp_delta_clamps_the_stored_base_before_the_equipment_bonus() {
        let basis = HitPointBasis {
            reported_current: 10_000_010,
            reported_maximum: 10_000_020,
            item_hit_points: -20,
            inventory_revision: 1,
            local_damage: 1,
            local_base: Some(subtract_local_hit_points(10_000_010, 1)),
            damage_floor: None,
        };
        assert_eq!(basis.current(), Some(9_999_980));
        let lower = HitPointBasis {
            reported_current: -32760,
            reported_maximum: 100,
            item_hit_points: -50,
            local_damage: 100,
            local_base: Some(subtract_local_hit_points(-32760, 100)),
            ..basis
        };
        // The final value can be below the stored-base bound.
        assert_eq!(lower.current(), Some(-32818));
        // Merely receiving a report does not apply the delta routine's clamp.
        assert_eq!(
            HitPointBasis {
                local_damage: 0,
                local_base: None,
                ..basis
            }
            .current(),
            Some(9_999_990)
        );
    }

    #[test]
    fn repeated_local_damage_starts_from_the_previously_clamped_base() {
        let first = subtract_local_hit_points(10_000_010, 1);
        let second = subtract_local_hit_points(first, 1);
        assert_eq!(first, 10_000_000);
        assert_eq!(second, 9_999_999);
        assert_ne!(second, subtract_local_hit_points(10_000_010, 2));
    }

    #[test]
    fn counted_local_damage_requires_a_bounded_stored_base() {
        let basis = HitPointBasis {
            reported_current: 5,
            reported_maximum: 100,
            item_hit_points: 0,
            inventory_revision: 1,
            local_damage: 1,
            local_base: Some(4),
            damage_floor: None,
        };
        assert_eq!(basis.current(), Some(4));
        for local_base in [None, Some(-32769), Some(10_000_001)] {
            assert_eq!(
                HitPointBasis {
                    local_base,
                    ..basis
                }
                .current(),
                None
            );
        }
        assert_eq!(
            HitPointBasis {
                local_damage: 0,
                ..basis
            }
            .current(),
            None
        );
    }

    #[test]
    fn stuns_carry_their_length_and_preserve_received_zero() {
        assert_eq!(
            stun(&2500u32.to_le_bytes()).unwrap(),
            Some(Duration::from_millis(2500))
        );
        assert_eq!(stun(&[0; 4]).unwrap(), None);
        for body in [&[][..], &[0; 3], &[0; 5]] {
            assert!(stun(body).is_err());
        }
    }

    #[test]
    fn charms_read_each_generation_s_layout() {
        let mut titanium = [0u8; 12];
        titanium[..4].copy_from_slice(&553u32.to_le_bytes());
        titanium[4..8].copy_from_slice(&581u32.to_le_bytes());
        titanium[8..].copy_from_slice(&1u32.to_le_bytes());
        let held = Charm {
            owner_id: Some(553),
            pet_id: 581,
            charmed: true,
        };
        assert_eq!(titanium_charm(&titanium).unwrap(), held);
        let mut eqmac = [0u8; 6];
        eqmac[..2].copy_from_slice(&553u16.to_le_bytes());
        eqmac[2..4].copy_from_slice(&581u16.to_le_bytes());
        eqmac[4..].copy_from_slice(&1u16.to_le_bytes());
        assert_eq!(eqmac_charm(&eqmac).unwrap(), held);
        // The server gives the player back their control: no owner.
        titanium[..4].copy_from_slice(&0u32.to_le_bytes());
        titanium[8..].copy_from_slice(&0u32.to_le_bytes());
        eqmac[..2].copy_from_slice(&0u16.to_le_bytes());
        eqmac[4..].copy_from_slice(&0u16.to_le_bytes());
        let returned = Charm {
            owner_id: None,
            pet_id: 581,
            charmed: false,
        };
        assert_eq!(titanium_charm(&titanium).unwrap(), returned);
        assert_eq!(eqmac_charm(&eqmac).unwrap(), returned);
        // An unknown command, no charmed spawn, a spawn beyond 16 bits and
        // the wrong lengths are refused.
        titanium[8..].copy_from_slice(&2u32.to_le_bytes());
        assert!(titanium_charm(&titanium).is_err());
        titanium[8..].copy_from_slice(&0u32.to_le_bytes());
        titanium[4..8].copy_from_slice(&65536u32.to_le_bytes());
        assert!(titanium_charm(&titanium).is_err());
        eqmac[2..4].copy_from_slice(&0u16.to_le_bytes());
        assert!(eqmac_charm(&eqmac).is_err());
        assert!(titanium_charm(&[0; 6]).is_err());
        assert!(eqmac_charm(&[0; 12]).is_err());
    }

    #[test]
    fn eqmac_control_and_berserk_read_their_opcodes_alone() {
        let name = [0u8; 65];
        assert_eq!(
            eqmac_control(EQMAC_FREEZE_OPCODE, &name).unwrap(),
            Some(true)
        );
        assert_eq!(
            eqmac_control(EQMAC_UNFREEZE_OPCODE, &name).unwrap(),
            Some(false)
        );
        assert_eq!(
            eqmac_control(EQMAC_RETURN_OPCODE, &[]).unwrap(),
            Some(false)
        );
        assert_eq!(eqmac_control(EQMAC_STUN_OPCODE, &[]).unwrap(), None);
        assert!(eqmac_control(EQMAC_FREEZE_OPCODE, &name[..64]).is_err());
        assert!(eqmac_control(EQMAC_RETURN_OPCODE, &[0]).is_err());
        assert_eq!(
            eqmac_berserk(EQMAC_BERSERK_START_OPCODE, &[]).unwrap(),
            Some(true)
        );
        assert_eq!(
            eqmac_berserk(EQMAC_BERSERK_END_OPCODE, &[]).unwrap(),
            Some(false)
        );
        assert_eq!(eqmac_berserk(EQMAC_RETURN_OPCODE, &[]).unwrap(), None);
        assert!(eqmac_berserk(EQMAC_BERSERK_END_OPCODE, &[0]).is_err());
    }
}
