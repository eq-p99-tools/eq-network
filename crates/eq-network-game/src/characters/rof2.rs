//! The `RoF2` client's character list.

use super::{CharacterChoice, CharacterLook};
use crate::appearance::{Appearance, TextureSlot};
use crate::read::{between, byte, each, half, rest, word};
use anyhow::{ensure, Context, Result};

/// The opcode of `RoF2`'s character list (`EQEmu`'s
/// `utils/patches/patch_RoF2.conf`, `OP_SendCharInfo`; inferred, 6.497).
pub const OPCODE: u16 = 0x00d2;

/// The fixed part of a `RoF2` list entry, after its name and the name's NUL.
const ENTRY: usize = 274;

/// Where each field of a `RoF2` entry's fixed part sits.
mod fields {
    pub(super) const CLASS: usize = 0;
    pub(super) const RACE: usize = 1;
    pub(super) const LEVEL: usize = 5;
    pub(super) const ZONE: usize = 11;
    pub(super) const GENDER: usize = 15;
    pub(super) const FACE: usize = 16;
    /// Nine 24-byte entries: the material at +0, the tint at +20.
    pub(super) const EQUIPMENT: usize = 17;
    pub(super) const DEITY: usize = 243;
    pub(super) const PRIMARY: usize = 247;
    pub(super) const SECONDARY: usize = 251;
    pub(super) const HAIR_COLOR: usize = 255;
    pub(super) const BEARD_COLOR: usize = 256;
    pub(super) const EYES: [usize; 2] = [257, 258];
    pub(super) const HAIR_STYLE: usize = 259;
    pub(super) const BEARD: usize = 260;
    pub(super) const GO_HOME: usize = 261;
    pub(super) const TUTORIAL: usize = 262;
}

/// `RoF2`'s character list, as `EQEmu` writes it (`common/patches/rof2.cpp`,
/// `ENCODE(OP_SendCharInfo)`; `common/patches/rof2_structs.h`,
/// `CharacterSelect_Struct` and `CharacterSelectEntry_Struct`), inferred for
/// `RoF2` (6.497): a 32-bit count, then that many entries, each a
/// NUL-terminated name and [`ENTRY`] fixed bytes. The list holds only
/// existing characters, so an entry's slot is its place in the list.
pub(super) fn decode(body: &[u8]) -> Result<Vec<CharacterChoice>> {
    let count = body.get(..4).context("truncated RoF2 character list")?;
    let count = usize::try_from(u32::from_le_bytes(count.try_into()?))?;
    // Each entry takes at least its name's NUL and its fixed part, so a
    // count the body can't hold is refused before anything is kept.
    ensure!(
        count <= (body.len() - 4) / (1 + ENTRY),
        "RoF2 character list counts more entries than it holds"
    );
    let mut choices: Vec<CharacterChoice> = Vec::with_capacity(count);
    let mut at = 4;
    for index in 0..count {
        let rest = rest(body, at)?;
        let end = rest
            .iter()
            .position(|byte| *byte == 0)
            .context("unterminated character name")?;
        let name = between(rest, 0, end)?;
        ensure!(
            !name.is_empty() && name.iter().all(u8::is_ascii_alphabetic),
            "invalid character name"
        );
        let name = std::str::from_utf8(name)?.to_owned();
        ensure!(
            !choices
                .iter()
                .any(|choice| choice.name.eq_ignore_ascii_case(&name)),
            "duplicate character name"
        );
        let fixed = rest
            .get(end + 1..end + 1 + ENTRY)
            .context("truncated RoF2 character entry")?;
        let equipment =
            |slot: usize, field: usize| word(fixed, fields::EQUIPMENT + slot * 24 + field);
        let materials = each(|slot| match TextureSlot::from_index(slot) {
            // The held items' model numbers, as spawn records carry them.
            Some(TextureSlot::Primary) => word(fixed, fields::PRIMARY),
            Some(TextureSlot::Secondary) => word(fixed, fields::SECONDARY),
            _ => equipment(slot, 0),
        })?;
        let tints = each(|slot| {
            let [blue, green, red, used] = equipment(slot, 20)?.to_le_bytes();
            Ok((used != 0).then_some([red, green, blue]))
        })?;
        choices.push(CharacterChoice {
            slot: u8::try_from(index)?,
            name,
            level: Some(byte(fixed, fields::LEVEL)?),
            zone_id: Some(u32::from(half(fixed, fields::ZONE)?)),
            look: Some(CharacterLook {
                race: word(fixed, fields::RACE)?,
                gender: byte(fixed, fields::GENDER)?,
                class: byte(fixed, fields::CLASS)?,
                deity: word(fixed, fields::DEITY)?,
                appearance: Appearance {
                    materials,
                    tints,
                    face: byte(fixed, fields::FACE)?,
                    hair_style: byte(fixed, fields::HAIR_STYLE)?,
                    hair_color: byte(fixed, fields::HAIR_COLOR)?,
                    beard: byte(fixed, fields::BEARD)?,
                    beard_color: byte(fixed, fields::BEARD_COLOR)?,
                    show_helm: true,
                    ..Appearance::default()
                },
                eye_colors: {
                    let [left, right] = fields::EYES;
                    [byte(fixed, left)?, byte(fixed, right)?]
                },
                go_home: byte(fixed, fields::GO_HOME)? != 0,
                tutorial: byte(fixed, fields::TUTORIAL)? != 0,
            }),
        });
        at += end + 1 + ENTRY;
    }
    ensure!(
        at == body.len(),
        "trailing bytes after the RoF2 character list"
    );
    Ok(choices)
}

#[cfg(test)]
mod tests {
    use super::{fields, ENTRY};
    use crate::{characters::decode, GameDialect};

    /// A `RoF2` entry as `EQEmu` writes it, with every field this reads set
    /// to its own value and every other byte 0xee.
    fn entry(name: &str, level: u8) -> Vec<u8> {
        let mut record = name.as_bytes().to_vec();
        record.push(0);
        let mut fixed = vec![0xee; ENTRY];
        let mut put = |offset: usize, bytes: &[u8]| {
            fixed[offset..offset + bytes.len()].copy_from_slice(bytes);
        };
        put(fields::CLASS, &[5]);
        put(fields::RACE, &330u32.to_le_bytes());
        put(fields::LEVEL, &[level]);
        put(fields::ZONE, &202u16.to_le_bytes());
        put(fields::GENDER, &[1]);
        put(fields::FACE, &[3]);
        for slot in 0..9u8 {
            let at = fields::EQUIPMENT + usize::from(slot) * 24;
            put(at, &u32::from(10 + slot).to_le_bytes());
            // Blue, green, red, then whether the tint is used: slot 4 has none.
            let used = if slot == 4 { 0 } else { 0xff };
            put(at + 20, &[slot, 2, 3, used]);
        }
        put(fields::DEITY, &211u32.to_le_bytes());
        put(fields::PRIMARY, &27u32.to_le_bytes());
        put(fields::SECONDARY, &28u32.to_le_bytes());
        put(fields::HAIR_COLOR, &[6]);
        put(fields::BEARD_COLOR, &[7]);
        put(fields::EYES[0], &[8]);
        put(fields::EYES[1], &[9]);
        put(fields::HAIR_STYLE, &[2]);
        put(fields::BEARD, &[4]);
        put(fields::GO_HOME, &[1]);
        put(fields::TUTORIAL, &[0]);
        record.extend(fixed);
        record
    }

    fn list(entries: &[Vec<u8>]) -> Vec<u8> {
        let mut body = u32::try_from(entries.len()).unwrap().to_le_bytes().to_vec();
        for entry in entries {
            body.extend(entry);
        }
        body
    }

    #[test]
    fn the_list_reads_every_entry_as_eqemu_writes_it() {
        assert_eq!(decode(GameDialect::Rof2, &list(&[])).unwrap(), []);
        let body = list(&[entry("Example", 30), entry("Ab", 1), entry("Another", 65)]);
        let entries = decode(GameDialect::Rof2, &body).unwrap();
        let read: Vec<_> = entries
            .iter()
            .map(|entry| (entry.slot, entry.name.as_str(), entry.level, entry.zone_id))
            .collect();
        assert_eq!(
            read,
            [
                (0, "Example", Some(30), Some(202)),
                (1, "Ab", Some(1), Some(202)),
                (2, "Another", Some(65), Some(202)),
            ]
        );
        let look = entries[1].look.unwrap();
        assert_eq!(
            (look.race, look.gender, look.class, look.deity),
            (330, 1, 5, 211)
        );
        assert_eq!(
            look.appearance.materials,
            [10, 11, 12, 13, 14, 15, 16, 27, 28]
        );
        assert_eq!(look.appearance.tints[0], Some([3, 2, 0]));
        assert_eq!(look.appearance.tints[4], None);
        assert_eq!(look.appearance.tints[8], Some([3, 2, 8]));
        assert_eq!(
            (
                look.appearance.face,
                look.appearance.hair_style,
                look.appearance.hair_color,
                look.appearance.beard,
                look.appearance.beard_color,
            ),
            (3, 2, 6, 4, 7)
        );
        assert_eq!(look.eye_colors, [8, 9]);
        assert!(look.go_home && !look.tutorial);
        // Unchecked against the client, the session keeps only the names.
        let kept = entries[0].clone().without_look(GameDialect::Rof2);
        assert_eq!((kept.level, kept.zone_id, kept.look), (None, None, None));
    }

    #[test]
    fn the_list_refuses_every_length_it_cannot_trust() {
        let one = list(&[entry("Example", 30)]);
        for cut in [0, 3, 4, 8, one.len() - 1] {
            assert!(decode(GameDialect::Rof2, &one[..cut]).is_err(), "{cut}");
        }
        let mut trailing = one.clone();
        trailing.push(0);
        assert!(decode(GameDialect::Rof2, &trailing).is_err());
        // A count past what the body holds, however large, is refused
        // before anything is kept.
        for count in [2, u32::MAX] {
            let mut body = one.clone();
            body[..4].copy_from_slice(&count.to_le_bytes());
            assert!(decode(GameDialect::Rof2, &body).is_err(), "{count}");
        }
        let duplicate = list(&[entry("Example", 30), entry("EXAMPLE", 1)]);
        assert!(decode(GameDialect::Rof2, &duplicate).is_err());
        for name in ["", "Ex4mple", "Ex ample"] {
            let body = list(&[entry(name, 1)]);
            assert!(decode(GameDialect::Rof2, &body).is_err(), "{name:?}");
        }
        // A name with no NUL anywhere after it.
        let mut unterminated = 1u32.to_le_bytes().to_vec();
        unterminated.extend(vec![b'A'; 1 + ENTRY]);
        assert!(decode(GameDialect::Rof2, &unterminated).is_err());
    }
}
