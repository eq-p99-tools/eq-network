//! Titanium's guarded `/spellscribe` utility. This is not the spellbook's
//! cursor-item scribe action. No inventory change or success is inferred.

use crate::{command::EncodedCommand, rules::WorldRules, GameDialect};
use anyhow::{ensure, Result};

/// The Titanium command's outgoing opcode. Server support is independent
/// of the world's command gate; stock `EQEmu` has no mapped handler for it.
pub const TITANIUM_OPCODE: u16 = 0x425c;

/// Native aggregate that can replace an active Titanium profile in-zone.
/// Only its envelope is recognized; its profile and spawn are not decoded.
pub const TITANIUM_PROFILE_TRANSITION_OPCODE: u16 = 0x12b2;

/// The envelope's raw spawn identity. Its minimum length is not enough to
/// decode or authorize a replacement profile.
pub(crate) fn transition_spawn(body: &[u8]) -> Result<u32> {
    ensure!(
        body.len() >= 389,
        "short Titanium profile-transition envelope"
    );
    let spawn_id = crate::read::word(body, 0)?;
    ensure!(spawn_id != 0, "zero profile-transition spawn");
    Ok(spawn_id)
}

/// The native command's two independent checks, when their inputs are
/// known. A missing input stays unknown; it is not a received zero.
/// `profile_type` must come from the active profile, not account status.
/// Other generations have no established mapping.
#[must_use]
pub fn eligibility(
    dialect: GameDialect,
    rules: Option<&WorldRules>,
    profile_type: Option<u32>,
) -> Option<bool> {
    match dialect {
        GameDialect::Titanium => (),
        GameDialect::EqMac | GameDialect::Rof2 => return None,
    }
    let world = rules.and_then(|rules| rules.spell_scribe_selector);
    if world.is_some_and(|selector| !selector.enabled())
        || profile_type.is_some_and(|kind| kind != 0)
    {
        return Some(false);
    }
    world.zip(profile_type).map(|_| true)
}

/// Encodes the native request after its world and active-profile guards.
/// Both name fields contain the local player's name. The parsed command
/// arguments and selected target do not change the final packet.
///
/// # Errors
/// Rejects an absent or unrepresentable local name. Encoding alone says
/// nothing about server acceptance, spell ownership or inventory custody.
#[expect(
    clippy::indexing_slicing,
    reason = "the checked name fits both 64-byte fields in the sized body"
)]
pub fn titanium_request(player: &str) -> Result<EncodedCommand> {
    ensure!(
        !player.is_empty()
            && player.len() < 64
            && player.bytes().all(|byte| byte.is_ascii_graphic()),
        "a spellscribe request needs the local player's plain name"
    );
    let mut body = vec![0; 136];
    body[..player.len()].copy_from_slice(player.as_bytes());
    body[64..64 + player.len()].copy_from_slice(player.as_bytes());
    body[128..132].copy_from_slice(&4_u32.to_le_bytes());
    Ok(EncodedCommand {
        opcode: TITANIUM_OPCODE,
        body,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::SpellScribeSelector;

    #[test]
    fn aggregate_envelope_preserves_identity_but_never_decodes_or_restores_a_profile() {
        use crate::message::{self, Message};
        let mut body = vec![0; 389];
        for raw in [7_u32, 0x1_0007, u32::MAX] {
            body[..4].copy_from_slice(&raw.to_le_bytes());
            assert!(
                matches!(message::titanium(TITANIUM_PROFILE_TRANSITION_OPCODE, &body).as_slice(),
                [Message::TitaniumProfileTransition(id)] if *id == raw)
            );
        }
        for length in [0, 3, 4, 388] {
            assert!(transition_spawn(&body[..length]).is_err());
        }
        body[..4].fill(0);
        assert!(transition_spawn(&body).is_err());
        body[..4].copy_from_slice(&7_u32.to_le_bytes());
        body.resize(19977, 0);
        assert!(matches!(
            message::titanium(TITANIUM_PROFILE_TRANSITION_OPCODE, &body).as_slice(),
            [Message::TitaniumProfileTransition(7)]
        ));
        for messages in [
            message::eqmac(TITANIUM_PROFILE_TRANSITION_OPCODE, &body),
            message::rof2(TITANIUM_PROFILE_TRANSITION_OPCODE, &body),
        ] {
            assert!(!messages
                .iter()
                .any(|message| matches!(message, Message::TitaniumProfileTransition(_))));
        }
    }

    #[test]
    fn guards_distinguish_unknown_zero_enabled_and_active_profile_type() {
        let rules = |raw| WorldRules {
            spell_scribe_selector: Some(SpellScribeSelector(raw)),
            ..WorldRules::default()
        };
        assert_eq!(eligibility(GameDialect::Titanium, None, Some(0)), None);
        assert_eq!(
            eligibility(GameDialect::Titanium, Some(&WorldRules::default()), Some(0)),
            None
        );
        assert_eq!(
            eligibility(GameDialect::Titanium, Some(&rules(0)), None),
            Some(false)
        );
        for raw in [1, 0x100, u32::MAX] {
            for kind in [0, 1, 2, 3, u32::MAX] {
                assert_eq!(
                    eligibility(GameDialect::Titanium, Some(&rules(raw)), Some(kind)),
                    Some(kind == 0)
                );
            }
            assert_eq!(
                eligibility(GameDialect::Titanium, Some(&rules(raw)), None),
                None
            );
            for dialect in [GameDialect::EqMac, GameDialect::Rof2] {
                assert_eq!(eligibility(dialect, Some(&rules(raw)), Some(0)), None);
            }
        }
    }

    #[test]
    fn request_names_only_the_local_player_and_leaves_the_reserved_tail_zero() {
        for name in ["Tester".to_owned(), "A".repeat(63)] {
            let packet = titanium_request(&name).unwrap();
            assert_eq!(packet.opcode, TITANIUM_OPCODE);
            assert_eq!(packet.body.len(), 136);
            let mut expected = vec![0; 136];
            expected[..name.len()].copy_from_slice(name.as_bytes());
            expected[64..64 + name.len()].copy_from_slice(name.as_bytes());
            expected[128] = 4;
            assert_eq!(packet.body, expected);
        }
        for name in [
            "",
            "bad\0name",
            "two names",
            "Tést",
            "bad\nname",
            &"A".repeat(64),
        ] {
            assert!(titanium_request(name).is_err());
        }
    }
}
