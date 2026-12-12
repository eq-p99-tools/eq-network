//! What a world tells the client of its rules as the player logs in
//! (`OP_LogServer`), and which expansions it lets the account play
//! (`OP_ExpansionInfo`). Quarm's zones send their part of the rules again at
//! every zone-in, saying whether that zone allows player-versus-player
//! combat.
//!
//! Layout reference: `EQEmu`'s `LogServer_Struct` (`common/eq_packet_structs.h`),
//! which reaches the Titanium client as it is; TAKP's and Quarm's
//! `LogServer_Struct` and Quarm's `RuleSets_Struct`; and `EQEmu`'s
//! `ExpansionBitmask` (`common/emu_versions.h`) for the expansions.

use crate::read::{byte, word};
use anyhow::{ensure, Result};
use serde::Serialize;

/// Titanium's `OP_LogServer`, from the world as the player logs in.
pub const TITANIUM_LOG_SERVER_OPCODE: u16 = 0x0fa6;
/// `EQMac`'s `OP_LogServer`: from the world as the player logs in, and on
/// Quarm from the zone at every zone-in.
pub const EQMAC_LOG_SERVER_OPCODE: u16 = 0xc341;
/// Titanium's `OP_ExpansionInfo`, from the world before the character list.
pub const TITANIUM_EXPANSIONS_OPCODE: u16 = 0x04ec;
/// `EQMac`'s `OP_ExpansionInfo`, from the world before the character list.
pub const EQMAC_EXPANSIONS_OPCODE: u16 = 0xd841;

/// The known prefix of Titanium's log-server settings.
const TITANIUM_LENGTH: usize = 264;
/// The length of `EQMac`'s log-server settings from the world.
const EQMAC_WORLD_LENGTH: usize = 244;
/// The length of the rules Quarm's zones send (`RuleSets_Struct`).
const EQMAC_ZONE_LENGTH: usize = 24;

/// The raw world setting selecting language zero's name. Titanium's
/// `OP_LogServer` copies word zero at 0x45c3d9/0x45c3e6; its language-name
/// routine tests that word at 0x4925b1. Only zero versus nonzero is read
/// here; other meanings of the value are not inferred.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct LanguageZeroSelector(pub u32);

impl LanguageZeroSelector {
    /// Whether the program chooses the alternate installed name string.
    #[must_use]
    pub const fn alternate_name(self) -> bool {
        self.0 != 0
    }
}

/// The received Titanium world setting gating `/spellscribe`.
/// Only zero versus nonzero has an established meaning here. This is not
/// an account privilege or a promise that the server handles the request.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct SpellScribeSelector(pub u32);

impl SpellScribeSelector {
    /// Whether this world setting allows the command's remaining checks.
    #[must_use]
    pub const fn enabled(self) -> bool {
        self.0 != 0
    }
}

/// A world's rules, as far as it tells the client of them. Each generation's
/// copy carries its own set beside the two every copy carries; what a copy
/// does not carry is `None`.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct WorldRules {
    /// Titanium's received language-zero selector, including a received
    /// zero. None means the message/field is absent or its generation's
    /// mapping is unverified; it never stands in for the `PvP` ruleset.
    pub language_zero_selector: Option<LanguageZeroSelector>,
    /// The world's player-versus-player ruleset, by the server's own number;
    /// zero for none. Quarm's zones send 1 where the zone itself allows it.
    pub pvp: u32,
    /// Whether the player may trade no-drop items.
    pub no_drop_trades: bool,
    /// Titanium: whether the program garbles a heard tongue a second time
    /// by the listener's own skill, from the log-server word at 16. Read
    /// R49-4c: 0x4b631b copies it, and the listener stage (0x478f73) runs
    /// only while it is nonzero. `EQEmu` (1d9cb5c, `world/client.cpp`
    /// `SendLogServer`) never sets the word (`unknown016`), so the stage is
    /// off there. The `EQMac` copy's word at 16 is [`Self::gibberish`],
    /// which TAKP's program uses the same way (read R49-4m).
    pub listener_garble: Option<bool>,
    /// Titanium's raw `/spellscribe` gate at word 20. Absent means the
    /// field has not been received or its generation is not mapped.
    pub spell_scribe_selector: Option<SpellScribeSelector>,
    /// Titanium: whether the petition window is open to players.
    pub petition_window: Option<bool>,
    /// Titanium: whether voice macros are enabled.
    pub voice_macros: Option<bool>,
    /// Titanium: whether the world runs mail.
    pub mail: Option<bool>,
    /// Titanium: whether the tutorial offers its way home (`EQEmu` sends the
    /// opposite, `disable_tutorial_go_home`).
    pub tutorial_way_home: Option<bool>,
    /// `EQMac`: the flag TAKP's struct names `auto_identify`, which TAKP and
    /// Quarm leave off.
    pub auto_identify: Option<bool>,
    /// `EQMac`: whether character creation offers its name generator.
    pub name_generator: Option<bool>,
    /// `EQMac`: the flag TAKP's struct names `Gibberish`, which TAKP and
    /// Quarm set. TAKP's program reads it as Titanium's
    /// [`Self::listener_garble`] (read R49-4m: 0x4eb336 copies it, and only
    /// the listener garble 0x5063a9 reads it).
    pub gibberish: Option<bool>,
    /// `EQMac`: whether the world is a test server.
    pub test_server: Option<bool>,
    /// `EQMac`'s world copy: the world's locale number.
    pub locale: Option<u32>,
    /// `EQMac`'s world copy: whether the world filters profanity.
    pub profanity_filter: Option<bool>,
}

/// Reads Titanium's log-server settings (`EQEmu`'s `LogServer_Struct`, 264
/// bytes): the raw language-zero name selector at 0, then the
/// player-versus-player ruleset at 4 and no-drop trading at 8, one byte each,
/// the listener garble's switch, a word at 16, then one byte each from 260
/// for the petition window, voice macros, mail and the tutorial's way home
/// turned off. The world's short name at 32 is
/// [`crate::world::titanium_world_name`]'s.
///
/// # Errors
/// Rejects a body shorter than the known 264-byte prefix. Additional bytes
/// remain uninterpreted. The native receiver (0x45c3d9) reads through offset
/// 263 without requiring an exact body length.
pub fn titanium_rules(body: &[u8]) -> Result<WorldRules> {
    ensure!(
        body.len() >= TITANIUM_LENGTH,
        "invalid log-server settings length"
    );
    Ok(WorldRules {
        language_zero_selector: Some(LanguageZeroSelector(word(body, 0)?)),
        pvp: u32::from(byte(body, 4)?),
        no_drop_trades: byte(body, 8)? != 0,
        listener_garble: Some(word(body, 16)? != 0),
        spell_scribe_selector: Some(SpellScribeSelector(word(body, 20)?)),
        petition_window: Some(byte(body, 260)? != 0),
        voice_macros: Some(byte(body, 261)? != 0),
        mail: Some(byte(body, 262)? != 0),
        tutorial_way_home: Some(byte(body, 263)? == 0),
        ..WorldRules::default()
    })
}

/// Reads `EQMac`'s rules: the world's log-server settings (244 bytes) or the
/// part of them Quarm's zones send (`RuleSets_Struct`, 24 bytes). Both open
/// with six 32-bit words: no-drop trading, the player-versus-player ruleset, auto-identify,
/// the name generator, gibberish and the test server; the world's copy goes
/// on with the locale and the profanity filter. The world's short name at 32
/// is [`eqmac_world_name`]'s; the address, port, password and e-mail of the
/// server the client would report errors to are left unread, since nothing
/// here reports to it.
///
/// # Errors
/// Rejects any other length.
pub fn eqmac_rules(body: &[u8]) -> Result<WorldRules> {
    let from_world = body.len() == EQMAC_WORLD_LENGTH;
    ensure!(
        from_world || body.len() == EQMAC_ZONE_LENGTH,
        "invalid EQMac log-server settings length"
    );
    let flag = |offset| -> Result<bool> { Ok(word(body, offset)? != 0) };
    Ok(WorldRules {
        pvp: word(body, 4)?,
        no_drop_trades: flag(0)?,
        auto_identify: Some(flag(8)?),
        name_generator: Some(flag(12)?),
        gibberish: Some(flag(16)?),
        test_server: Some(flag(20)?),
        locale: from_world.then(|| word(body, 24)).transpose()?,
        profanity_filter: from_world.then(|| flag(28)).transpose()?,
        ..WorldRules::default()
    })
}

/// Reads the world's short name from `EQMac`'s log-server settings, which
/// keep it where Titanium's do: NUL-terminated in 32 bytes at 32.
///
/// # Errors
/// Rejects any length but the world's copy, and names that are empty or not
/// plain ASCII.
pub fn eqmac_world_name(body: &[u8]) -> Result<String> {
    ensure!(
        body.len() == EQMAC_WORLD_LENGTH,
        "invalid EQMac log-server settings length"
    );
    crate::world::titanium_world_name(body)
}

/// The expansions a world lets the account play: one bit each, in the order
/// they came out, the first expansion in the lowest bit.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct Expansions(pub u32);

impl Expansions {
    /// Whether the account may play the `nth` expansion, counting the first
    /// as 1.
    #[must_use]
    pub const fn includes(self, nth: u32) -> bool {
        nth >= 1 && nth <= u32::BITS && self.0 & (1 << (nth - 1)) != 0
    }
}

/// The length of P99's `OP_ExpansionInfo`, capture-derived: the mask, then
/// 28 bytes that differ per session and 14 zero bytes, all left unread.
pub const P99_EXPANSIONS_LENGTH: usize = 46;

/// Reads `OP_ExpansionInfo`, the same in both generations
/// (`ExpansionInfo_Struct`): the expansions as one 32-bit mask, the body's
/// first word. `EQEmu` sends the 4-byte mask alone; P99 sends it in a
/// 46-byte body (capture-derived), whose other bytes are not read.
///
/// # Errors
/// Rejects any length but 4 and 46.
pub fn expansions(body: &[u8]) -> Result<Expansions> {
    ensure!(
        body.len() == 4 || body.len() == P99_EXPANSIONS_LENGTH,
        "invalid expansion mask length"
    );
    Ok(Expansions(word(body, 0)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titaniums_settings_carry_its_own_rules() {
        let mut body = [0_u8; 264];
        body[4] = 2;
        body[8] = 1;
        body[32..41].copy_from_slice(b"testworld");
        body[260] = 1;
        body[262] = 1;
        assert_eq!(
            titanium_rules(&body).unwrap(),
            WorldRules {
                language_zero_selector: Some(LanguageZeroSelector(0)),
                pvp: 2,
                no_drop_trades: true,
                listener_garble: Some(false),
                spell_scribe_selector: Some(SpellScribeSelector(0)),
                petition_window: Some(true),
                voice_macros: Some(false),
                mail: Some(true),
                tutorial_way_home: Some(true),
                ..WorldRules::default()
            }
        );
        // Any bit of the word at 16 turns the listener stage on.
        body[18] = 1;
        assert_eq!(titanium_rules(&body).unwrap().listener_garble, Some(true));
        body[263] = 1;
        assert_eq!(
            titanium_rules(&body).unwrap().tutorial_way_home,
            Some(false)
        );
        assert!(titanium_rules(&body[..263]).is_err());
    }

    #[test]
    fn titanium_language_zero_selector_preserves_the_complete_received_word() {
        assert_eq!(WorldRules::default().language_zero_selector, None);
        for raw in [0_u32, 1, 0x100, 0x8000_0000, u32::MAX] {
            let mut body = [0_u8; 264];
            body[..4].copy_from_slice(&raw.to_le_bytes());
            // Contradict the name choice with both nearby settings.
            body[4] = u8::from(raw == 0);
            body[8] = u8::from(raw == 0);
            let rules = titanium_rules(&body).unwrap();
            let selector = rules.language_zero_selector.unwrap();
            assert_eq!(selector.0, raw);
            assert_eq!(selector.alternate_name(), raw != 0);
            assert_eq!(rules.pvp, u32::from(raw == 0));
        }
        for length in [0, 3, 263] {
            assert!(titanium_rules(&vec![0; length]).is_err());
        }
    }

    #[test]
    fn spellscribe_selector_preserves_absent_zero_and_nonzero_without_cross_generation_guessing() {
        assert_eq!(WorldRules::default().spell_scribe_selector, None);
        for raw in [0_u32, 1, 0x100, 0x8000_0000, u32::MAX] {
            let mut body = [0_u8; 264];
            body[20..24].copy_from_slice(&raw.to_le_bytes());
            let selector = titanium_rules(&body)
                .unwrap()
                .spell_scribe_selector
                .unwrap();
            assert_eq!(selector.0, raw);
            assert_eq!(selector.enabled(), raw != 0);
        }
        for length in 0..264 {
            assert!(titanium_rules(&vec![0; length]).is_err());
        }
        for length in [24, 244] {
            let mut body = vec![0; length];
            body[20..24].copy_from_slice(&u32::MAX.to_le_bytes());
            let rules = eqmac_rules(&body).unwrap();
            assert_eq!(rules.test_server, Some(true));
            assert_eq!(rules.spell_scribe_selector, None);
        }
    }

    #[test]
    fn titanium_rules_keep_the_known_prefix_with_an_unread_tail() {
        let mut body = vec![0; 264];
        body[..4].copy_from_slice(&0x8000_0000_u32.to_le_bytes());
        body[4] = 2;
        body[8] = 1;
        body[16] = 1;
        body[260..264].copy_from_slice(&[1, 1, 1, 1]);
        let expected = titanium_rules(&body).unwrap();
        for tail in [vec![0xab, 0xcd], vec![0; 256], vec![0xff; 1024]] {
            let mut extended = body.clone();
            extended.extend(tail);
            assert_eq!(titanium_rules(&extended).unwrap(), expected);
        }
        for length in 0..264 {
            assert!(titanium_rules(&body[..length]).is_err());
        }
    }

    #[test]
    fn eqmac_copies_never_supply_an_unverified_language_zero_selector() {
        for length in [24, 244] {
            let mut body = vec![0; length];
            body[..4].copy_from_slice(&u32::MAX.to_le_bytes());
            assert_eq!(eqmac_rules(&body).unwrap().language_zero_selector, None);
        }
    }

    #[test]
    fn eqmacs_world_and_zone_copies_share_their_first_six_words() {
        let mut world = [0_u8; 244];
        for (offset, value) in [(0, 1), (4, 4), (12, 1), (16, 1), (24, 3), (28, 1)] {
            world[offset..offset + 4].copy_from_slice(&u32::to_le_bytes(value));
        }
        world[32..41].copy_from_slice(b"testworld");
        assert_eq!(
            eqmac_rules(&world).unwrap(),
            WorldRules {
                pvp: 4,
                no_drop_trades: true,
                auto_identify: Some(false),
                name_generator: Some(true),
                gibberish: Some(true),
                test_server: Some(false),
                locale: Some(3),
                profanity_filter: Some(true),
                ..WorldRules::default()
            }
        );
        assert_eq!(eqmac_world_name(&world).unwrap(), "testworld");
        // A zone's copy: the same six words, and nothing after them.
        let zone = eqmac_rules(&world[..24]).unwrap();
        assert_eq!(
            (zone.pvp, zone.locale, zone.profanity_filter),
            (4, None, None)
        );
        assert!(eqmac_world_name(&world[..24]).is_err());
        assert!(eqmac_rules(&world[..243]).is_err());
        assert!(eqmac_rules(&[0; 264]).is_err());
    }

    #[test]
    fn the_expansion_mask_counts_from_the_first_expansion() {
        let owned = expansions(&15_u32.to_le_bytes()).unwrap();
        assert!((1..=4).all(|nth| owned.includes(nth)));
        assert!(!owned.includes(5) && !owned.includes(0) && !owned.includes(33));
        assert!(Expansions(1 << 31).includes(32));
        assert!(expansions(&[0; 3]).is_err());
        assert!(expansions(&[0; 5]).is_err());
        assert!(expansions(&[0; 45]).is_err());
        assert!(expansions(&[0; 47]).is_err());
    }

    #[test]
    fn p99s_longer_body_gives_its_first_word() {
        // The shape a P99 recording shows: Kunark and Velious, then bytes
        // that vary per session (made up here), then zeros.
        let mut body = [0_u8; P99_EXPANSIONS_LENGTH];
        body[..4].copy_from_slice(&3_u32.to_le_bytes());
        body[4..32].fill(0xa5);
        let owned = expansions(&body).unwrap();
        assert_eq!(owned, Expansions(3));
        assert!(owned.includes(1) && owned.includes(2) && !owned.includes(3));
    }
}
