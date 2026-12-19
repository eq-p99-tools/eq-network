//! Binding wounds, as the official client's Bind Wound ability does: the
//! player bandages themselves, or another player close by, using up one of
//! the bandages they carry. `EQEmu` takes the bandage as the bandaging
//! starts and judges it ten seconds later, healing a little if the one
//! bandaged is still close and below the share of their hit points a
//! bandage reaches (`Client::BindWound`, `zone/client.cpp`).
//!
//! Layout reference: `BindWound_Struct` (`common/patches/titanium_structs.h`):
//! the spawn bandaged and a type, each in a four-byte word. The client asks
//! with type 0. The native receiver reads the full second word.
use crate::command::EncodedCommand;
use crate::read::word;
use anyhow::{bail, ensure, Result};
use serde::Serialize;
use std::time::Duration;

/// The original user input that reaches the common bandaging request.
/// A host must choose this before dispatch; the SDK request has no input origin.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BandageInput {
    /// A direct assigned skill button, without a cast veto.
    SkillButton,
    /// A hotbutton deliberately remains usable during casting.
    Hotbutton,
    /// The `/doability` command, with its active-spell check.
    DoAbility,
}

impl BandageInput {
    /// The installed string ID for this input's local casting refusal, if any.
    /// `active` means a valid active spell. Only the qualifying class-8 spell
    /// sets `exempt`. The host checks unrelated pending requests separately.
    /// Other readiness, inventory and session checks remain independent.
    #[must_use]
    pub const fn cast_refusal(
        self,
        options: crate::spells::CastingOptions,
        active: bool,
        exempt: bool,
    ) -> Option<u32> {
        match self {
            Self::DoAbility if !exempt && options.holds_courtesy(active) => Some(12938),
            Self::SkillButton | Self::Hotbutton | Self::DoAbility => None,
        }
    }
}

/// `OP_Bind_Wound`, both ways.
pub const OPCODE: u16 = 0x601d;

/// How long a bandaging takes: `EQEmu`'s `bindwound_timer`.
pub const DURATION: Duration = Duration::from_secs(10);

/// How far apart, in units, the bandager and the one bandaged may be when
/// the bandaging ends: `EQEmu` judges it a failure beyond that, after the
/// bandage is gone, so the session asks only within it.
pub const REACH: f32 = 20.0;

/// The item type of a bandage (`EQ::item::ItemTypeBandage`).
pub const BANDAGE: u8 = 18;

/// The official client's strings (`eqstr_us.txt`) for Bind Wound, which a
/// host with the installed strings shows in place of this library's words.
pub mod strings {
    /// Refusing a target that is not a player.
    pub const NOT_A_PLAYER: u32 = 144;
    /// Refusing without a bandage.
    pub const NO_BANDAGES: u32 = 146;
    /// Both Titanium and TAKP name the player who is too far away to bandage.
    pub const TOO_FAR: u32 = 420;
    /// Starting on the player themselves.
    pub const STARTED_ON_SELF: u32 = 12436;
    /// Starting on another player, who is its one argument.
    pub const STARTED_ON_OTHER: u32 = 12437;
}

/// Where a bandaging stands.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub enum BindWoundUpdate {
    /// The session asked the server to bandage someone: another player,
    /// by name, or the player themselves.
    Started {
        /// Whom, if not the player.
        target: Option<String>,
    },
    /// A local self-bandage request was sent. The server's result is pending.
    RequestedSelf,
    /// The server lets the player act again: as a bandaging starts, and
    /// after one failed.
    Unlocked,
    /// The server reported bandaging without ending the local attempt.
    Bandaged,
    /// The server released the attempt without a completion or interruption report.
    Released,
    /// The local waiting period elapsed while the result remained unknown.
    Unconfirmed {
        /// The attempt ended without covering inventory evidence for its stock.
        stock_uncertain: bool,
    },
    /// The bandaging ended, and how. What it healed arrives as hit points.
    Ended(BindWoundEnd),
}

/// How a bandaging ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum BindWoundEnd {
    /// It is done.
    Complete,
    /// The one bandaged died.
    Died,
    /// The one bandaged left the zone.
    Left,
    /// The one bandaged moved too far away.
    TheyMoved,
    /// The player moved: sitting or standing ends a bandaging. `EQEmu` also
    /// answers this way when the player has no bandage.
    YouMoved,
}

impl BindWoundEnd {
    /// The official client's string (`eqstr_us.txt`) for this ending.
    #[must_use]
    pub const fn string_id(self) -> u32 {
        match self {
            Self::Complete => 1432,
            Self::Died => 1433,
            Self::Left => 1434,
            Self::TheyMoved => 1435,
            Self::YouMoved => 1436,
        }
    }

    /// This ending in this library's words.
    #[must_use]
    pub const fn text(self) -> &'static str {
        match self {
            Self::Complete => "The bandage is on.",
            Self::Died => "The one you were bandaging died.",
            Self::Left => "The one you were bandaging is gone.",
            Self::TheyMoved => "The one you were bandaging moved too far away.",
            Self::YouMoved => "You moved, so the bandaging failed.",
        }
    }
}

/// The request to bandage the spawn with this ID: the player's own to
/// bandage themselves.
#[must_use]
pub fn encode(target: u16) -> EncodedCommand {
    let mut body = u32::from(target).to_le_bytes().to_vec();
    body.resize(8, 0);
    EncodedCommand {
        opcode: OPCODE,
        body,
    }
}

/// The server's answer about a bandaging, if this is one.
///
/// # Errors
/// Rejects a malformed answer or one of a type no server is known to send.
pub fn decode(opcode: u16, body: &[u8]) -> Result<Option<BindWoundUpdate>> {
    if opcode != OPCODE {
        return Ok(None);
    }
    answer(body).map(Some)
}

/// Reads the server's answer about a bandaging, the 8-byte
/// `BindWound_Struct` stock `EQEmu` sends Titanium and `RoF2` alike with no
/// encoder (`Client::BindWound`): the one bandaged, then the type.
///
/// # Errors
/// Rejects any length but 8 and a type no server is known to send.
pub(crate) fn answer(body: &[u8]) -> Result<BindWoundUpdate> {
    ensure!(body.len() == 8, "invalid bind wound length");
    let ended = BindWoundUpdate::Ended;
    Ok(match word(body, 4)? {
        0 => BindWoundUpdate::Bandaged,
        1 => ended(BindWoundEnd::Complete),
        3 => BindWoundUpdate::Unlocked,
        4 => ended(BindWoundEnd::Died),
        5 => ended(BindWoundEnd::Left),
        6 => ended(BindWoundEnd::TheyMoved),
        7 => ended(BindWoundEnd::YouMoved),
        8 => BindWoundUpdate::Released,
        other => bail!("unknown bind wound answer {other}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_origins_keep_hotbuttons_available_and_only_gate_doability() {
        let cases = [
            (false, false, None),
            (false, true, None),
            (true, false, Some(12938)),
            (true, true, None),
        ];
        for enabled in [false, true] {
            let options = crate::spells::CastingOptions {
                act_while_casting: enabled,
            };
            for (active, exempt, command) in cases {
                assert_eq!(
                    BandageInput::SkillButton.cast_refusal(options, active, exempt),
                    None
                );
                assert_eq!(
                    BandageInput::Hotbutton.cast_refusal(options, active, exempt),
                    None
                );
                assert_eq!(
                    BandageInput::DoAbility.cast_refusal(options, active, exempt),
                    if enabled { None } else { command }
                );
            }
        }
    }

    #[test]
    fn the_request_names_the_one_bandaged_and_answers_say_how_it_went() {
        assert_eq!(
            encode(0x1234),
            EncodedCommand {
                opcode: OPCODE,
                body: vec![0x34, 0x12, 0, 0, 0, 0, 0, 0],
            }
        );
        let answer = |kind: u8| decode(OPCODE, &[0, 0, 0, 0, kind, 0, 0, 0]);
        assert_eq!(answer(0).unwrap(), Some(BindWoundUpdate::Bandaged));
        assert_eq!(answer(3).unwrap(), Some(BindWoundUpdate::Unlocked));
        assert_eq!(
            answer(1).unwrap(),
            Some(BindWoundUpdate::Ended(BindWoundEnd::Complete))
        );
        assert_eq!(
            answer(7).unwrap(),
            Some(BindWoundUpdate::Ended(BindWoundEnd::YouMoved))
        );
        assert!(answer(2).is_err());
        assert_eq!(answer(8).unwrap(), Some(BindWoundUpdate::Released));
        assert!(decode(OPCODE, &[0, 0, 0, 0, 1, 0, 1, 0]).is_err());
        assert!(decode(OPCODE, &[0; 6]).is_err());
        assert_eq!(decode(0x1234, &[0; 8]).unwrap(), None);
    }

    #[test]
    fn the_endings_take_the_official_strings_in_order() {
        let endings = [
            BindWoundEnd::Complete,
            BindWoundEnd::Died,
            BindWoundEnd::Left,
            BindWoundEnd::TheyMoved,
            BindWoundEnd::YouMoved,
        ];
        for (index, ending) in endings.into_iter().enumerate() {
            assert_eq!(ending.string_id(), 1432 + u32::try_from(index).unwrap());
        }
        // Each says something of its own in this library's words too.
        let texts: std::collections::BTreeSet<_> = endings.map(BindWoundEnd::text).into();
        assert_eq!(texts.len(), endings.len());
    }
}
