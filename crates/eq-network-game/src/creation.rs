//! Character creation: name approval, then the creation request, in the
//! Titanium and `EQMac` clients' layouts.
//!
//! Stat rules mirror `EQEmu`'s `CheckCharCreateInfoTitanium`: every stat starts at
//! its race plus class base, and the class's bonus points must all be spent.
//! TAKP's `CheckCharCreateInfo` takes the same bases and points.
use crate::command::EncodedCommand;
use crate::read::{byte, rest};
use anyhow::{ensure, Context, Result};
use serde::Serialize;

pub mod appearance;
mod choices;
pub mod names;
pub use appearance::Cosmetics;
pub use choices::{City, Rules, CLASSES, DEITIES, RACES};

/// `OP_ApproveName`: the requested name, race, class and deity; answered with one byte.
pub const APPROVE_NAME_OPCODE: u16 = 0x3ea6;
/// `OP_CharacterCreate`: the 80-byte creation request for the approved name.
pub const CREATE_OPCODE: u16 = 0x10b2;
/// `EQMac`'s `OP_ApproveName`: the requested name, race and class; answered
/// with one byte on the same opcode.
pub const EQMAC_APPROVE_NAME_OPCODE: u16 = 0x8b40;
/// `EQMac`'s `OP_CharacterCreate`: the whole 8452-byte character record the
/// client fills in for the approved name.
pub const EQMAC_CREATE_OPCODE: u16 = 0x4940;
/// The size of `EQMac`'s name approval request. `EQMacEmu`'s
/// `NameApproval_Struct` is 78 bytes, but its handler compares that with the
/// packet's size counting the two-byte opcode (`HandleNameApprovalPacket`,
/// `world/client.cpp`), and Project Quarm's fork checks it the same way, so
/// the body the official client sends, and the one both accept, is two bytes
/// shorter: a 78-byte body is refused and the world closes the connection,
/// as a live check on TAKP showed.
const EQMAC_APPROVAL_SIZE: usize = 76;
/// The size of `EQMac`'s creation request, TAKP's `CharCreate_Struct`.
const EQMAC_CREATE_SIZE: usize = 8452;

/// How the world took a character the player asked for. Both generations'
/// worlds answer on the name approval opcode with one byte: first for the
/// name (1 approved, 0 refused), then, should creating the approved
/// character fail, a 0 again; a created character is answered with the new
/// character list instead (TAKP's and `EQEmu`'s `world/client.cpp`,
/// `HandleNameApprovalPacket` and `HandleCharacterCreatePacket`). Neither
/// says why.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum CreationOutcome {
    /// The character exists; the new character list came with it.
    Created,
    /// The world refused the name: taken, filtered or malformed.
    NameRefused,
    /// The world approved the name, then could not create the character.
    CreationRefused,
    /// Nothing went to the world: the server type creates no characters
    /// here, or the client found the character one the world would refuse.
    NotSent,
}

/// A character to create; stats are in STR, STA, AGI, DEX, WIS, INT, CHA order.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct NewCharacter {
    /// Capitalized name of 4 to 15 letters.
    pub name: String,
    /// Player race ID (1 human ... 12 gnome, 128 iksar, 130 vah shir, 330 froglok).
    pub race: u32,
    /// Class ID, 1 (warrior) through 16 (berserker).
    pub class: u32,
    /// 0 male, 1 female.
    pub gender: u32,
    /// Deity ID (for example 207 Karana, 212 Rodcet Nife, 396 agnostic).
    pub deity: u32,
    /// Where the character starts, in the client generation's terms:
    /// Titanium's start-zone choice (1 Qeynos, 4 Freeport, ...), or the
    /// `EQMac` start zone's ID (1 South Qeynos, 2 North Qeynos, 9 West
    /// Freeport, ...), which the server checks against the race, class and
    /// deity.
    pub start_zone: u32,
    /// Final stats including the spent bonus points.
    pub stats: [u32; 7],
    /// Base face index, independently of Luclin head detail.
    pub face: u8,
    /// Hair, eyes, beard and tattoo choices.
    pub cosmetics: Cosmetics,
    /// Start the newly created character in the tutorial where this policy supports it.
    pub tutorial: bool,
}

const BASE_RACE: [[u32; 7]; 16] = [
    [75, 75, 75, 75, 75, 75, 75],
    [103, 95, 82, 70, 70, 60, 55],
    [60, 70, 70, 70, 83, 107, 70],
    [65, 65, 95, 80, 80, 75, 75],
    [55, 65, 85, 70, 95, 92, 80],
    [60, 65, 90, 75, 83, 99, 60],
    [70, 70, 90, 85, 60, 75, 75],
    [90, 90, 70, 90, 83, 60, 45],
    [108, 109, 83, 75, 60, 52, 40],
    [130, 122, 70, 70, 67, 60, 37],
    [70, 75, 95, 90, 80, 67, 50],
    [60, 70, 85, 85, 67, 98, 60],
    [70, 70, 90, 85, 80, 75, 55],
    [90, 75, 90, 70, 70, 65, 65],
    [70, 80, 100, 100, 75, 75, 50],
    [70, 80, 85, 75, 80, 85, 75],
];

/// Class stat bonuses followed by the class's free points.
const BASE_CLASS: [[u32; 8]; 16] = [
    [10, 10, 5, 0, 0, 0, 0, 25],
    [5, 5, 0, 0, 10, 0, 0, 30],
    [10, 5, 0, 0, 5, 0, 10, 20],
    [5, 10, 10, 0, 5, 0, 0, 20],
    [10, 5, 0, 0, 0, 10, 5, 20],
    [0, 10, 0, 0, 10, 0, 0, 30],
    [5, 5, 10, 10, 0, 0, 0, 20],
    [5, 0, 0, 10, 0, 0, 10, 25],
    [0, 0, 10, 10, 0, 0, 0, 30],
    [0, 5, 0, 0, 10, 0, 5, 30],
    [0, 0, 0, 10, 0, 10, 0, 30],
    [0, 10, 0, 0, 0, 10, 0, 30],
    [0, 10, 0, 0, 0, 10, 0, 30],
    [0, 0, 0, 0, 0, 10, 10, 30],
    [0, 10, 5, 0, 10, 0, 5, 20],
    [10, 5, 0, 10, 0, 0, 0, 25],
];

fn race_index(race: u32) -> Option<usize> {
    match race {
        1..=12 => usize::try_from(race - 1).ok(),
        128 => Some(12),
        130 => Some(13),
        330 => Some(14),
        522 => Some(15),
        _ => None,
    }
}

/// Base stats for a race and class, and the free points still to spend.
#[must_use]
pub fn base_stats(race: u32, class: u32) -> Option<([u32; 7], u32)> {
    let race = BASE_RACE.get(race_index(race)?)?;
    let class = BASE_CLASS.get(usize::try_from(class.checked_sub(1)?).ok()?)?;
    let mut stats = [0; 7];
    for ((stat, race), class) in stats.iter_mut().zip(race).zip(class) {
        *stat = race + class;
    }
    Some((stats, class[7]))
}

impl NewCharacter {
    /// Builds a character that spends every free point on `primary` (0 = STR ... 6 = CHA).
    ///
    /// # Errors
    /// Rejects unknown races, classes or stat indexes.
    pub fn with_points_in(
        name: impl Into<String>,
        (race, class, gender): (u32, u32, u32),
        (deity, start_zone): (u32, u32),
        primary: usize,
    ) -> Result<Self> {
        let (mut stats, points) =
            base_stats(race, class).context("unknown race or class for creation")?;
        *stats.get_mut(primary).context("unknown stat")? += points;
        let character = Self {
            name: name.into(),
            race,
            class,
            gender,
            deity,
            start_zone,
            stats,
            face: 0,
            cosmetics: Cosmetics::default(),
            tutorial: false,
        };
        Ok(character)
    }

    /// Checks the name and stat rules the server enforces.
    ///
    /// # Errors
    /// Rejects names or stats the server would refuse.
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.gender <= 1 && self.face <= if self.race == 330 { 9 } else { 7 },
            "invalid gender or face"
        );
        let bytes = self.name.as_bytes();
        ensure!(
            (4..=15).contains(&bytes.len())
                && byte(bytes, 0)?.is_ascii_uppercase()
                && rest(bytes, 1)?.iter().all(u8::is_ascii_lowercase),
            "names are 4 to 15 letters, capitalized, with no other capitals"
        );
        let (base, points) = base_stats(self.race, self.class).context("unknown race or class")?;
        ensure!(
            self.stats
                .iter()
                .zip(base)
                .all(|(stat, base)| (base..=base + points).contains(stat))
                && self.stats.iter().sum::<u32>() == base.iter().sum::<u32>() + points,
            "stats must spend exactly the class's free points"
        );
        Ok(())
    }

    /// Encodes the 76-byte name approval request.
    ///
    /// # Errors
    /// Rejects invalid characters.
    #[expect(
        clippy::indexing_slicing,
        reason = "validate keeps the name to 15 letters of the buffer this function sized"
    )]
    pub fn name_approval(&self) -> Result<[u8; 76]> {
        self.validate()?;
        let mut body = [0; 76];
        body[..self.name.len()].copy_from_slice(self.name.as_bytes());
        body[64..68].copy_from_slice(&self.race.to_le_bytes());
        body[68..72].copy_from_slice(&self.class.to_le_bytes());
        body[72..76].copy_from_slice(&self.deity.to_le_bytes());
        Ok(body)
    }

    /// Encodes the 80-byte creation request including all cosmetic fields.
    ///
    /// # Errors
    /// Rejects invalid characters.
    #[expect(
        clippy::indexing_slicing,
        reason = "every offset is a constant inside the buffer this function sized"
    )]
    pub fn create_request(&self) -> Result<[u8; 80]> {
        self.validate()?;
        ensure!(
            Rules::Titanium
                .appearance(self.race, self.gender)
                .accepts(self),
            "invalid Titanium appearance"
        );
        let mut body = [0; 80];
        let mut put = |offset: usize, value: u32| {
            body[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        };
        put(0, self.class);
        // The four places where `EQEmu` reads them and keeps them for the
        // character: Titanium's `CharCreate_Struct`, whose comments doubt the
        // order, and `Client::OPCharCreate`.
        put(4, u32::from(self.cosmetics.hair_color));
        put(8, u32::from(self.cosmetics.beard_color));
        put(12, u32::from(self.cosmetics.beard));
        put(28, u32::from(self.cosmetics.hair_style));
        put(68, u32::from(self.cosmetics.eye_color_1));
        put(72, u32::from(self.cosmetics.eye_color_2));
        put(16, self.gender);
        put(20, self.race);
        put(24, self.start_zone);
        put(32, self.deity);
        put(64, u32::from(appearance::wire_face(self)));
        put(76, u32::from(self.tutorial));
        for (index, stat) in self.stats.iter().enumerate() {
            put(36 + index * 4, *stat);
        }
        Ok(body)
    }

    /// Checks the name and stats as [`validate`](Self::validate) does, and
    /// that the classic `EQMac` client offers the race and class.
    fn validate_eqmac(&self) -> Result<()> {
        self.validate()?;
        ensure!(
            matches!(self.race, 1..=12 | 128 | 130) && (1..=15).contains(&self.class),
            "the EQMac client offers no such race or class"
        );
        Ok(())
    }

    /// Encodes `EQMac`'s 76-byte name approval request: the name, then the
    /// race and class as 16-bit values.
    ///
    /// # Errors
    /// Rejects invalid characters.
    #[expect(
        clippy::indexing_slicing,
        reason = "validate keeps the name to 15 letters of the buffer this function sized"
    )]
    pub fn eqmac_name_approval(&self) -> Result<[u8; EQMAC_APPROVAL_SIZE]> {
        self.validate_eqmac()?;
        let mut body = [0; EQMAC_APPROVAL_SIZE];
        body[..self.name.len()].copy_from_slice(self.name.as_bytes());
        body[64..66].copy_from_slice(&u16::try_from(self.race)?.to_le_bytes());
        body[68..70].copy_from_slice(&u16::try_from(self.class)?.to_le_bytes());
        Ok(body)
    }

    /// Encodes `EQMac`'s 8452-byte creation request. The client places the
    /// character itself; this one asks for the start zone's safe point,
    /// which TAKP's zones use for a position of -1 on every axis, and leaves
    /// the bind points at their defaults.
    ///
    /// # Errors
    /// Rejects invalid characters.
    #[expect(
        clippy::indexing_slicing,
        reason = "every offset is a constant, and validate keeps the name to 15 letters, inside the buffer this function sized"
    )]
    pub fn eqmac_create_request(&self) -> Result<Vec<u8>> {
        self.validate_eqmac()?;
        ensure!(
            !self.tutorial,
            "this client generation has no tutorial start"
        );
        ensure!(
            Rules::EqMac
                .appearance(self.race, self.gender)
                .accepts(self),
            "invalid EQMac appearance"
        );
        let mut body = vec![0; EQMAC_CREATE_SIZE];
        let mut put = |offset: usize, bytes: &[u8]| {
            body[offset..offset + bytes.len()].copy_from_slice(bytes);
        };
        // Offsets are TAKP's CharCreate_Struct (common/eq_packet_structs.h).
        put(2, self.name.as_bytes());
        put(136, &[u8::try_from(self.gender)?]);
        put(138, &u16::try_from(self.race)?.to_le_bytes());
        put(140, &u16::try_from(self.class)?.to_le_bytes());
        put(144, &[1]);
        put(174, &[self.face]);
        put(5422, &[self.cosmetics.hair_color]);
        put(5423, &[self.cosmetics.beard_color]);
        put(5424, &[self.cosmetics.eye_color_1]);
        put(5425, &[self.cosmetics.eye_color_2]);
        put(5426, &[self.cosmetics.hair_style]);
        put(5427, &[self.cosmetics.beard]);
        put(5428, &[appearance::wire_face(self)]);
        // The record keeps STR, STA, CHA, DEX, INT, AGI and WIS in that
        // order; this one's stats run STR, STA, AGI, DEX, WIS, INT, CHA.
        let [strength, stamina, agility, dexterity, wisdom, intelligence, charisma] = self.stats;
        for (offset, stat) in [
            (160, strength),
            (162, stamina),
            (164, charisma),
            (166, dexterity),
            (168, intelligence),
            (170, agility),
            (172, wisdom),
        ] {
            put(offset, &u16::try_from(stat)?.to_le_bytes());
        }
        // y, x and z; the heading after them stays 0.
        for offset in [2900, 2904, 2908] {
            put(offset, &(-1.0f32).to_le_bytes());
        }
        put(3440, &self.start_zone.to_le_bytes());
        put(4940, &u16::try_from(self.deity)?.to_le_bytes());
        Ok(body)
    }
}

/// Titanium's name approval request for a new character.
///
/// # Errors
/// Rejects invalid characters.
pub fn titanium_approval(character: &NewCharacter) -> Result<EncodedCommand> {
    Ok(EncodedCommand {
        opcode: APPROVE_NAME_OPCODE,
        body: character.name_approval()?.to_vec(),
    })
}

/// Titanium's creation request for a character whose name was approved.
///
/// # Errors
/// Rejects invalid characters.
pub fn titanium_request(character: &NewCharacter) -> Result<EncodedCommand> {
    Ok(EncodedCommand {
        opcode: CREATE_OPCODE,
        body: character.create_request()?.to_vec(),
    })
}

/// `EQMac`'s name approval request for a new character.
///
/// # Errors
/// Rejects invalid characters.
pub fn eqmac_approval(character: &NewCharacter) -> Result<EncodedCommand> {
    Ok(EncodedCommand {
        opcode: EQMAC_APPROVE_NAME_OPCODE,
        body: character.eqmac_name_approval()?.to_vec(),
    })
}

/// `EQMac`'s creation request for a character whose name was approved.
///
/// # Errors
/// Rejects invalid characters.
pub fn eqmac_request(character: &NewCharacter) -> Result<EncodedCommand> {
    Ok(EncodedCommand {
        opcode: EQMAC_CREATE_OPCODE,
        body: character.eqmac_create_request()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn face_and_gender_survive_both_creation_layouts() {
        let mut character =
            NewCharacter::with_points_in("Testhero", (1, 1, 1), (396, 1), 1).unwrap();
        character.face = 7;
        let titanium = character.create_request().unwrap();
        let eqmac = character.eqmac_create_request().unwrap();
        assert_eq!(&titanium[16..20], &1u32.to_le_bytes());
        assert_eq!(&titanium[64..68], &7u32.to_le_bytes());
        assert_eq!((eqmac[136], eqmac[174], eqmac[5428]), (1, 7, 7));
        character.gender = 2;
        assert!(character.name_approval().is_err());
        character.gender = 0;
        character.face = 8;
        assert!(character.eqmac_name_approval().is_err());
    }

    #[test]
    fn human_cleric_spends_every_point_and_encodes_titanium_layouts() {
        let cleric = NewCharacter::with_points_in("Testcleric", (1, 2, 0), (212, 1), 4).unwrap();
        assert_eq!(cleric.stats, [80, 80, 75, 75, 115, 75, 75]);
        let approval = cleric.name_approval().unwrap();
        assert_eq!(&approval[..10], b"Testcleric");
        assert_eq!(&approval[64..76], &[1, 0, 0, 0, 2, 0, 0, 0, 212, 0, 0, 0]);
        let create = cleric.create_request().unwrap();
        assert_eq!(&create[..4], &[2, 0, 0, 0]);
        assert_eq!(&create[20..28], &[1, 0, 0, 0, 1, 0, 0, 0]);
        assert_eq!(&create[52..56], &115u32.to_le_bytes());
        for bad in ["test", "TestCleric", "Tst", "Testclericwithlongname"] {
            let mut invalid = cleric.clone();
            invalid.name = bad.into();
            assert!(invalid.name_approval().is_err(), "{bad}");
        }
        let mut cheat = cleric;
        cheat.stats[0] += 1;
        assert!(cheat.create_request().is_err());
        assert!(base_stats(99, 2).is_none() && base_stats(1, 17).is_none());
        assert_eq!(base_stats(128, 1).unwrap().1, 25);
    }

    #[test]
    fn eqmac_layouts_put_each_field_where_takp_reads_it() {
        // A human cleric of Rodcet Nife starting in North Qeynos, every free
        // point in wisdom.
        let cleric = NewCharacter::with_points_in("Testcleric", (1, 2, 1), (212, 2), 4).unwrap();
        let approval = cleric.eqmac_name_approval().unwrap();
        assert_eq!(approval.len(), 76);
        assert_eq!(&approval[..11], b"Testcleric\0");
        assert_eq!(&approval[64..70], &[1, 0, 0, 0, 2, 0]);
        let create = cleric.eqmac_create_request().unwrap();
        assert_eq!(create.len(), 8452);
        assert_eq!(&create[2..12], b"Testcleric");
        assert_eq!(create[136], 1);
        assert_eq!(&create[138..142], &[1, 0, 2, 0]);
        assert_eq!(create[144], 1);
        let stat = |offset: usize| u16::from_le_bytes([create[offset], create[offset + 1]]);
        // STR, STA, CHA, DEX, INT, AGI, WIS.
        assert_eq!(
            [160, 162, 164, 166, 168, 170, 172].map(stat),
            [80, 80, 75, 75, 75, 75, 115]
        );
        for offset in [2900, 2904, 2908] {
            assert_eq!(&create[offset..offset + 4], &(-1.0f32).to_le_bytes());
        }
        assert_eq!(&create[2912..2916], &[0; 4]);
        assert_eq!(&create[3440..3444], &2u32.to_le_bytes());
        assert_eq!(&create[4940..4942], &212u16.to_le_bytes());
    }

    #[test]
    fn eqmac_refuses_races_and_classes_its_client_never_offered() {
        let froglok = NewCharacter::with_points_in("Testfrog", (330, 1, 0), (215, 49), 0).unwrap();
        assert!(froglok.validate().is_ok());
        assert!(froglok.eqmac_name_approval().is_err());
        assert!(froglok.eqmac_create_request().is_err());
        let berserker = NewCharacter::with_points_in("Testzerk", (2, 16, 0), (396, 29), 0).unwrap();
        assert!(berserker.eqmac_create_request().is_err());
        let vah_shir = NewCharacter::with_points_in("Testcat", (130, 1, 0), (396, 155), 0).unwrap();
        assert!(vah_shir.eqmac_create_request().is_ok());
    }
}
