//! Feign Death and the lying posture, as each client generation's program
//! handles them. Read for Titanium in program reads R19, R19b and R19cd
//! (`eqgame.exe`); the Mac-era client keeps this library's earlier rules
//! until its own program is read.
//!
//! On the reference server (`EQEmu`) a feign is one flag
//! (`Mob::SetFeigned`). It sends nothing when the feign succeeds, so the
//! player lies down only by the client's own posture report, and it clears
//! the flag when the client reports any other posture, never when the player
//! is hit. Another server may clear it or stand the player itself; the
//! session follows such a stand through the posture report, as the program
//! does.
use crate::command::EncodedCommand;
use anyhow::{ensure, Result};
use std::time::{Duration, Instant};

/// Titanium's `OP_FeignDeath`.
pub const TITANIUM_OPCODE: u16 = 0x7489;

/// Titanium's `OP_SpawnAppearance`.
const TITANIUM_APPEARANCE: u16 = 0x7c32;

/// The posture appearance type, and the lying posture's value.
const POSTURE_TYPE: u16 = 14;
const LYING: u32 = 115;

/// How a client generation's program treats Feign Death and a player who
/// lies on the ground.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LyingRules {
    /// The press turns auto attack off between the lying posture and the
    /// feign request (Titanium R19 a: 0x4a2f7a(0)). It sends nothing of its
    /// own (R19b 3).
    pub press_ends_attack: bool,
    /// A lying player's own movement moves nothing, and nothing the player
    /// moves stands them up: forward, back, strafe, keyboard turning and
    /// jump wait on the can-move flag, which is off unless the player stands
    /// or ducks (Titanium R19 c, 0x4a1d74). Turning by mouse look in the
    /// chase views goes on. Off, a move stands the player first.
    pub holds_still: bool,
    /// Any `OP_Damage` record or submitted local environmental report of more
    /// than 0 to the player stands them when they sit or kneel to loot;
    /// lying and ducking are left alone
    /// (Titanium R19 b and R19b 2, 0x4a56e3, rechecked 11-10). Whatever
    /// the damage's type. The local reporter calls the same handler (R31 /
    /// 6.475, 0x41c905).
    pub hit_stands: bool,
    /// The line that refuses a cast while the player lies, if the program
    /// refuses one (Titanium R19 d, 0x411f3d: `eqstr_us.txt` 0x3099).
    pub casting_refusal: Option<u32>,
}

/// Titanium's rules (program reads R19 and R19b).
pub const TITANIUM: LyingRules = LyingRules {
    press_ends_attack: true,
    holds_still: true,
    hit_stands: true,
    casting_refusal: Some(0x3099),
};

/// The Mac-era client's rules: unread, so this library's earlier ones,
/// where a move stands a lying player and nothing else changes.
pub const EQMAC: LyingRules = LyingRules {
    press_ends_attack: false,
    holds_still: false,
    hit_stands: false,
    casting_refusal: None,
};

/// How a client generation's sit/stand toggle (the sit key and `/sit`)
/// chooses, beyond sitting a standing or ducking player and standing a
/// seated one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SitToggle {
    /// The toggle stands a player who lies or kneels to loot (Titanium
    /// 0x49dcfa, read R19: anything but standing or ducking stands). Frozen
    /// keeps the earlier choice of nothing, that branch unread on its own
    /// (recording checklist 6.455).
    pub stands_lying_and_looting: bool,
    /// The line the toggle refuses with while a buff carries effect 31,
    /// mesmerize (Titanium read R19b 5: `eqstr_us.txt` 0x3050).
    pub mesmerize_refusal: Option<u32>,
}

/// Titanium's sit toggle (program reads R19 and R19b).
pub const TITANIUM_SIT_TOGGLE: SitToggle = SitToggle {
    stands_lying_and_looting: true,
    mesmerize_refusal: Some(0x3050),
};

/// The Mac-era client's sit toggle: unread, so this library's earlier one,
/// which leaves a lying or looting player as they are and never refuses.
pub const EQMAC_SIT_TOGGLE: SitToggle = SitToggle {
    stands_lying_and_looting: false,
    mesmerize_refusal: None,
};

/// What a client generation's program does with the player's own posture
/// as the zone is set up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EntryStand {
    /// The player always stands after entry: Titanium's zone setup
    /// (0x4aba14 at 0x4ac28c) calls the posture routine with 100 on the
    /// player's own spawn, after the spawn took its record's posture
    /// (program read R24). Without it the own posture stays unknown until
    /// the player or the server sets one.
    pub stands: bool,
    /// That stand also sends the standing report when the posture it
    /// replaces wasn't standing; the routine returns at once for an
    /// unchanged posture (read R19), so a standing record sends nothing.
    pub sends_when_changed: bool,
}

/// Titanium's zone entry: the player stands after the setup, sending the
/// standing report when the posture before it wasn't standing (program
/// reads R24 and R24b). The send path, the own-player pointer (+0x218) set
/// as the own spawn is created (0x4850a0, 0x4852f4) and the gate's test of
/// it (0x47c31a) are read. Two links are inferred (recording checklist
/// 6.461): that the own spawn exists before the call at 0x4ac28c, and that
/// the gate's virtual call returns the character. The call acts on that
/// spawn, so it can act at all only if both hold.
pub const TITANIUM_ENTRY: EntryStand = EntryStand {
    stands: true,
    sends_when_changed: true,
};

/// The Mac-era client's zone entry: unread, so this library's earlier rule
/// of an unknown posture until one is set (recording checklist 6.461).
pub const EQMAC_ENTRY: EntryStand = EntryStand {
    stands: false,
    sends_when_changed: false,
};

/// How a client generation's program treats a ducking player who moves or
/// jumps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct DuckRules {
    /// A ducking player moves ducked: nothing stands them for forward,
    /// back, strafe or autorun, and auto-stand stands only a seated player
    /// (Titanium 0x4a1d74, Mac 0x53f337; ducked move/jump read 2026-11-24).
    /// The ducked speeds are supplied by
    /// [`crate::movement::SpeedState::ducking`]. Off, a move
    /// stands the player first.
    pub moves_ducked: bool,
    /// A ducked jump asks the geometry-owning host to try a clearance-tested
    /// stand at launch, then launches even if that stand fails (Titanium
    /// 0x4aba14, Mac 0x53df6e; ducked move/jump read 2026-11-24). This is not
    /// permission for the session to stand the player itself: the jump
    /// command carries the host's answer.
    pub jump_attempts_stand: bool,
}

/// Titanium's ducked input (0x4a1d74/0x4aba14, read 2026-11-24).
/// Headroom and the jump's stand attempt belong to the host; a refused
/// stand leaves the jump ducked and does not cancel it.
pub const TITANIUM_DUCK: DuckRules = DuckRules {
    moves_ducked: true,
    jump_attempts_stand: true,
};

/// Mac's ducked input follows the same read rule (0x53f337/0x53df6e).
pub const EQMAC_DUCK: DuckRules = DuckRules {
    moves_ducked: true,
    jump_attempts_stand: true,
};

/// Which postures a client generation's program lets the player jump from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct JumpGate {
    /// Only a standing or ducking player jumps: the jump waits on the
    /// can-move flag, which is off unless the posture is 100 or 0x6f
    /// (Titanium read R19 c, 0x4a1d74). A seated player's or a looter's press
    /// does nothing and stands no one; auto-stand stands a seated player for
    /// forward only (option 0x9254f7). Lying has its own rule
    /// ([`LyingRules::holds_still`]). Off, any posture jumps.
    pub only_standing_or_ducking: bool,
    /// The program takes a jump only when more than this has passed since
    /// the last take-off (Titanium 0x4a1d74 against the time 0x4aba14 sets;
    /// `EQMac` 0x53f337 and 0x53df6e; program reads 11-03). None where it is
    /// unread. The session holds the host to it, so a host cannot stack one
    /// jump's rise on another's.
    pub spacing: Option<Duration>,
}

impl JumpGate {
    /// Whether a jump at `now` comes too soon after the one at `last`.
    #[must_use]
    pub fn too_soon(self, last: Option<Instant>, now: Instant) -> bool {
        self.spacing
            .zip(last)
            .is_some_and(|(spacing, last)| now.saturating_duration_since(last) <= spacing)
    }
}

/// Titanium's jump gate (program read R19 c).
pub const TITANIUM_JUMP: JumpGate = JumpGate {
    only_standing_or_ducking: true,
    spacing: Some(Duration::from_millis(1500)),
};

/// The Mac-era client's jump gate. Its spacing is read; its postures are
/// unread, so inferred from Titanium's and
/// the owner's word that a jump never stands a seated player (Adam 11-23,
/// recording checklist 6.599). A read of the Mac program's jump start is
/// requested.
pub const EQMAC_JUMP: JumpGate = JumpGate {
    only_standing_or_ducking: true,
    spacing: Some(Duration::from_millis(1500)),
};

/// Titanium's lying posture report, which the press sends before the feign
/// request (R19 a): `OP_SpawnAppearance` {u16 spawn id, u16 type 14, u32
/// 115}.
///
/// # Errors
/// Rejects a zero spawn ID.
pub fn titanium_posture(spawn_id: u16) -> Result<EncodedCommand> {
    ensure!(spawn_id != 0, "the lying posture needs the player's spawn");
    let mut body = spawn_id.to_le_bytes().to_vec();
    body.extend(POSTURE_TYPE.to_le_bytes());
    body.extend(LYING.to_le_bytes());
    Ok(EncodedCommand {
        opcode: TITANIUM_APPEARANCE,
        body,
    })
}

/// Titanium's feign request, 12 bytes as the program builds it (R19 a):
/// {u32 own spawn id, u32 `[0x923848]`, u8 0}, and three bytes this library
/// sends as zeros (unread). `[0x923848]` is written only by the program's own
/// damage reports (falls, lava, door contact, drowning), whose source is 0
/// (R19b 1 and its recheck), so it is sent as 0: inferred, recording
/// checklist 6.455.
///
/// # Errors
/// Rejects a zero spawn ID.
pub fn titanium_request(own_id: u16) -> Result<EncodedCommand> {
    ensure!(own_id != 0, "feign death needs the player's spawn");
    let mut body = u32::from(own_id).to_le_bytes().to_vec();
    body.extend([0; 8]);
    Ok(EncodedCommand {
        opcode: TITANIUM_OPCODE,
        body,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titanium_lies_down_with_its_posture_report() {
        let sent = titanium_posture(0x1234).unwrap();
        assert_eq!(sent.opcode, 0x7c32);
        assert_eq!(sent.body, [0x34, 0x12, 14, 0, 115, 0, 0, 0]);
        assert!(titanium_posture(0).is_err());
    }

    #[test]
    fn titanium_feigns_with_the_programs_twelve_bytes() {
        let sent = titanium_request(0x1234).unwrap();
        assert_eq!(sent.opcode, 0x7489);
        assert_eq!(sent.body, [0x34, 0x12, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert!(titanium_request(0).is_err());
    }

    #[test]
    fn the_lying_request_goes_out_on_both_generations() {
        let sender = crate::request::Sender {
            name: "Player",
            spawn_id: Some(7),
        };
        let request = crate::request::Request::FeignDeathPosture;
        assert_eq!(
            crate::request::titanium(&request, sender).unwrap(),
            titanium_posture(7).unwrap()
        );
        assert_eq!(
            crate::request::eqmac(&request, sender).unwrap(),
            crate::abilities::eqmac::feign_posture(7).unwrap()
        );
    }

    #[test]
    fn only_titanium_is_read() {
        assert_eq!(
            TITANIUM,
            LyingRules {
                press_ends_attack: true,
                holds_still: true,
                hit_stands: true,
                casting_refusal: Some(0x3099),
            }
        );
        assert_eq!(
            EQMAC,
            LyingRules {
                press_ends_attack: false,
                holds_still: false,
                hit_stands: false,
                casting_refusal: None,
            }
        );
    }
}
