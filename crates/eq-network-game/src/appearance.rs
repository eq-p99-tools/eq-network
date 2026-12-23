//! How spawns look: their worn gear in EQ's nine texture slots, tints and
//! facial features, as both generations' spawn records and wear changes
//! carry them;
//! their light, fly mode and the like, as both generations' records carry
//! some of them; and what changes how a spawn shows: appearance updates
//! (`OP_SpawnAppearance`) on both generations, Titanium's player states, and
//! both generations' illusions and face changes. Which textures and models
//! draw that is the client's business.
//!
//! Layout reference: `EQEmu`'s `SpawnAppearance_Struct`
//! (`common/eq_packet_structs.h`), the same on both generations, and the
//! servers' `AppearanceType` numbers (`EQEmu`'s and TAKP's
//! `common/eq_constants.h`); `EQEmu`'s `PlayerState_Struct`
//! (`common/eq_packet_structs.h`) and Titanium `Illusion_Struct`
//! (`common/patches/titanium_structs.h`); and TAKP's `Illusion_Struct` and
//! `FaceChange_Struct` (`common/eq_packet_structs.h`).
use crate::inventory::WornLook;
use crate::read::{array, byte, each, half, signed_half, signed_word, word, Short};
use crate::{command::EncodedCommand, world::WorldEvent};
use anyhow::{ensure, Context, Result};
use serde::Serialize;

/// Titanium's `OP_WearChange`: one texture slot of a spawn changed.
pub const WEAR_CHANGE_OPCODE: u16 = 0x7441;
/// `OP_WearChange` on the `EQMac` wire.
pub const EQMAC_WEAR_CHANGE_OPCODE: u16 = 0x9240;
/// `OP_PlayerStateAdd`: a spawn took on states (Titanium).
pub const STATES_ADDED_OPCODE: u16 = 0x63da;
/// `OP_PlayerStateRemove`: a spawn left states (Titanium).
pub const STATES_REMOVED_OPCODE: u16 = 0x381d;
/// Titanium: which clips a weapon has its holder move with.
pub const WEAPON_CLIPS_OPCODE: u16 = 0x6c5e;
/// `OP_Illusion`: a spawn took on another look, or its own again
/// (Titanium).
pub const ILLUSION_OPCODE: u16 = 0x448d;
/// `OP_Illusion` on the `EQMac` wire.
pub const EQMAC_ILLUSION_OPCODE: u16 = 0x9140;
/// `OP_FaceChange`: someone's face changed (`EQMac`).
pub const EQMAC_FACE_CHANGE_OPCODE: u16 = 0x2542;

/// How an `OP_SpawnAppearance` naming no spawn begins, as a word, where its
/// kind is 16: it gives the client its own spawn ID at every zone-in. On
/// Titanium the own spawn's record gave it before.
pub(crate) const OWN_SPAWN_ID: u32 = 16 << 16;

/// EQ's texture slots, in the order servers send them.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub enum TextureSlot {
    /// Helmet.
    Head,
    /// Chest armor or robe.
    Chest,
    /// Sleeves.
    Arms,
    /// Bracer (the first wrist slot).
    Wrist,
    /// Gloves.
    Hands,
    /// Leggings.
    Legs,
    /// Boots.
    Feet,
    /// Main-hand item.
    Primary,
    /// Off-hand item.
    Secondary,
}

impl TextureSlot {
    /// Every slot in wire order.
    pub const ALL: [Self; 9] = [
        Self::Head,
        Self::Chest,
        Self::Arms,
        Self::Wrist,
        Self::Hands,
        Self::Legs,
        Self::Feet,
        Self::Primary,
        Self::Secondary,
    ];

    /// The slot's wire index, 0 through 8.
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// The slot with this wire index, if any.
    #[must_use]
    pub fn from_index(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }

    /// Whether this slot holds an item model instead of an armor material.
    #[must_use]
    pub const fn held(self) -> bool {
        matches!(self, Self::Primary | Self::Secondary)
    }
}

/// Whether a race draws the armor it wears, slot by slot: the playable ones
/// (program read of 0x479e02). Any other shows one body texture, whatever
/// it wears, and holds items all the same.
#[must_use]
pub const fn draws_armor(race: u32) -> bool {
    matches!(race, 0..=12 | 128 | 130 | 330)
}

/// How a spawn's gear and features look.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "each flag is one the servers set on its own"
)]
pub struct Appearance {
    /// Per [`TextureSlot`]: the material an armor slot shows (0 cloth,
    /// 1 leather, 2 chain, 3 plate, robes from 10), or for the two held slots
    /// the number of the item's model (`IT10` is 10); zero is bare or empty.
    pub materials: [u32; 9],
    /// Per [`TextureSlot`], a dye or item tint as red, green and blue.
    pub tints: [Option<[u8; 3]>; 9],
    /// Face texture, 0 through 7 on classic models.
    pub face: u8,
    /// Hair style.
    pub hair_style: u8,
    /// Hair color.
    pub hair_color: u8,
    /// Beard style.
    pub beard: u8,
    /// Beard color.
    pub beard_color: u8,
    /// Whether a player shows their helm.
    pub show_helm: bool,
    /// The type of light the spawn carries, 0 for none.
    pub light: u8,
    /// Titanium's raw invisibility parameter, retaining special and unknown codes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub titanium_invisibility: Option<u32>,
    /// Titanium's spawn GM byte or subsequent appearance kind 20 value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub titanium_gm: Option<u32>,
    /// How the spawn keeps to the ground.
    pub fly_mode: FlyMode,
    /// Open to player combat, from `EQMac`'s record and updates. Titanium's
    /// record does not say; `EQEmu` sends each such player's update to a
    /// player as they zone in.
    pub pvp: bool,
    /// Link-dead, from updates alone: `EQMac`'s record marks every NPC so.
    pub linkdead: bool,
    /// Sneaking, from updates alone: TAKP and Quarm never set the `EQMac`
    /// record's mark.
    pub sneaking: bool,
    /// A player's name drawn in an NPC's color, from updates alone.
    pub npc_name_color: bool,
    /// An NPC's tint, by its number in the server's tint list, from updates
    /// alone; 0 until one comes.
    pub npc_tint: u32,
    /// How damaged a destructible NPC shows, from updates alone; 0 until one
    /// comes, as for an unharmed one.
    pub damage_state: u8,
    /// What the spawn holds or suffers that shapes how it stands and moves,
    /// from Titanium's record and updates.
    pub states: SpawnStates,
}

/// The bit of the player's state word that Titanium's `/sheathe` and
/// `/aggressive` flip (read R49-6n: 2 and 8).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum Stance {
    /// `/sheathe`: [`SpawnStates::WEAPON_SHEATHED`], 2.
    Sheathed,
    /// `/aggressive`: [`SpawnStates::FORCED_AGGRESSIVE`], 8.
    Aggressive,
}

impl Stance {
    /// The state it flips.
    #[must_use]
    pub const fn states(self) -> SpawnStates {
        match self {
            Self::Sheathed => SpawnStates::WEAPON_SHEATHED,
            Self::Aggressive => SpawnStates::FORCED_AGGRESSIVE,
        }
    }
}

/// Titanium's word on which clips the player moves with for the weapon in
/// their main hand (`OP_WeaponEquip1` by `EQEmu`'s name, 12 bytes): the
/// player's spawn, the hand, always 0, and the weapon's own number for them,
/// each 32 bits (program read of 0x47c0c2). No server is known to answer.
#[must_use]
pub fn titanium_weapon_clips(own: u16, clips: i32) -> EncodedCommand {
    let mut body = u32::from(own).to_le_bytes().to_vec();
    body.extend(0_u32.to_le_bytes());
    body.extend(clips.to_le_bytes());
    EncodedCommand {
        opcode: WEAPON_CLIPS_OPCODE,
        body,
    }
}

/// Titanium's word that the player took on (`on`) or left `states`:
/// `OP_PlayerStateAdd` or `OP_PlayerStateRemove`, 8 bytes, the player's
/// spawn then the states, each 32 bits (read R49-6n).
#[must_use]
pub fn titanium_player_state(own: u16, states: SpawnStates, on: bool) -> EncodedCommand {
    let mut body = u32::from(own).to_le_bytes().to_vec();
    body.extend(states.bits().to_le_bytes());
    EncodedCommand {
        opcode: if on {
            STATES_ADDED_OPCODE
        } else {
            STATES_REMOVED_OPCODE
        },
        body,
    }
}

/// What a spawn holds or suffers that shapes how it stands and moves: a set
/// of the servers' bits (`EQEmu`'s `PlayerState`, `zone/common.h`), which
/// name players but come for NPCs too.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct SpawnStates(u32);

impl SpawnStates {
    /// 1, which `EQEmu` names open.
    pub const OPEN: Self = Self(1);
    /// 2, a weapon sheathed.
    pub const WEAPON_SHEATHED: Self = Self(2);
    /// 4, aggressive, as an NPC turns on someone.
    pub const AGGRESSIVE: Self = Self(4);
    /// 8, aggressive by force.
    pub const FORCED_AGGRESSIVE: Self = Self(8);
    /// 16, an instrument in hand.
    pub const INSTRUMENT: Self = Self(16);
    /// 32, stunned.
    pub const STUNNED: Self = Self(32);
    /// 64, a weapon in the primary hand.
    pub const PRIMARY_WEAPON: Self = Self(64);
    /// 128, a weapon in the secondary hand.
    pub const SECONDARY_WEAPON: Self = Self(128);

    /// The set with these bits.
    #[must_use]
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    /// The set's bits.
    #[must_use]
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Whether every state of `other` is in the set.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// The set with `other`'s states too.
    #[must_use]
    pub const fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// The set less `other`'s states.
    #[must_use]
    pub const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }
}

impl Appearance {
    /// The face and hair.
    #[must_use]
    pub const fn features(&self) -> Features {
        Features {
            face: self.face,
            hair_style: self.hair_style,
            hair_color: self.hair_color,
            beard: self.beard,
            beard_color: self.beard_color,
        }
    }

    /// Takes on a face and hair.
    pub const fn set_features(&mut self, features: Features) {
        self.face = features.face;
        self.hair_style = features.hair_style;
        self.hair_color = features.hair_color;
        self.beard = features.beard;
        self.beard_color = features.beard_color;
    }

    /// The material or held model number in one slot.
    #[must_use]
    pub fn material(&self, slot: TextureSlot) -> u32 {
        self.materials
            .get(slot.index())
            .copied()
            .unwrap_or_default()
    }

    /// The tint on one slot, if any.
    #[must_use]
    pub fn tint(&self, slot: TextureSlot) -> Option<[u8; 3]> {
        self.tints.get(slot.index()).copied().flatten()
    }

    /// Applies one slot's change.
    pub fn apply(&mut self, change: &WearChange) {
        let index = change.slot.index();
        if let Some(material) = self.materials.get_mut(index) {
            *material = change.material;
        }
        if let Some(tint) = self.tints.get_mut(index) {
            *tint = change.tint;
        }
    }

    /// Keeps what an appearance update changes here: an illusion's face
    /// and hair among it, while the size, race and gender are the spawn's.
    /// Kind 0, an area's regeneration and the kinds no server sends on its
    /// own change nothing.
    pub fn apply_update(&mut self, change: &AppearanceChange) {
        match *change {
            AppearanceChange::Pvp(on) => self.pvp = on,
            AppearanceChange::Light(light) => self.light = light,
            AppearanceChange::TitaniumGm(value) => self.titanium_gm = Some(value),
            AppearanceChange::Sneaking(on) => self.sneaking = on,
            AppearanceChange::Linkdead(on) => self.linkdead = on,
            AppearanceChange::FlyMode(mode) => self.fly_mode = mode,
            AppearanceChange::NpcNameColor(on) => self.npc_name_color = on,
            AppearanceChange::NpcTint(tint) => self.npc_tint = tint,
            AppearanceChange::ShowHelm(on) => self.show_helm = on,
            AppearanceChange::DamageState(state) => self.damage_state = state,
            AppearanceChange::StatesAdded(states) => self.states = self.states.with(states),
            AppearanceChange::StatesRemoved(states) => self.states = self.states.without(states),
            AppearanceChange::Illusion(illusion) => self.set_features(illusion.features),
            AppearanceChange::Face(face) => self.face = face,
            AppearanceChange::Died(_)
            | AppearanceChange::Size(_)
            | AppearanceChange::AreaRegeneration { .. }
            | AppearanceChange::Other { .. } => (),
        }
    }
}

/// One texture slot of a spawn changed, as when it equips or removes gear.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct WearChange {
    /// Spawn whose look changed.
    pub spawn_id: u16,
    /// Slot that changed.
    pub slot: TextureSlot,
    /// New material or held model number, as in [`Appearance::materials`].
    pub material: u32,
    /// New tint, if any.
    pub tint: Option<[u8; 3]>,
}

/// Every generation's tint record: blue, green, red, and a flag set when
/// used.
pub(crate) fn tint([blue, green, red, used]: [u8; 4]) -> Option<[u8; 3]> {
    (used != 0).then_some([red, green, blue])
}

/// Reads the look from a decrypted 385-byte Titanium spawn record
/// (`EQEmu`'s `Spawn_Struct`).
///
/// # Errors
/// Returns [`Short`] for a record that ends before a field read here.
pub(crate) fn titanium_spawn(record: &[u8]) -> Result<Appearance, Short> {
    Ok(Appearance {
        materials: each(|slot| word(record, 197 + slot * 4))?,
        tints: each(|slot| array(record, 348 + slot * 4).map(tint))?,
        face: byte(record, 6)?,
        hair_style: byte(record, 145)?,
        hair_color: byte(record, 85)?,
        beard: byte(record, 156)?,
        beard_color: byte(record, 146)?,
        show_helm: byte(record, 139)? != 0,
        light: byte(record, 330)?,
        titanium_invisibility: Some(u32::from(byte(record, 84)?)),
        titanium_gm: Some(u32::from(byte(record, 1)?)),
        fly_mode: FlyMode::from_wire(u32::from(byte(record, 333)?)),
        states: SpawnStates(word(record, 152)?),
        ..Appearance::default()
    })
}

/// Reads what an `EQMac` spawn record (TAKP's `mac_structs.h` `Spawn_Struct`,
/// 224 bytes) says of the look here: the hair and beard from 21, the tints
/// from 40, whether the spawn is open to player combat at 92, its light at
/// 94, its fly mode at 100, the face at 103 and the materials from 104.
///
/// # Errors
/// Returns [`Short`] for a record that ends before a field read here.
pub(crate) fn eqmac_spawn(record: &[u8]) -> Result<Appearance, Short> {
    Ok(Appearance {
        pvp: byte(record, 92)? != 0,
        light: byte(record, 94)?,
        fly_mode: FlyMode::from_wire(u32::from(byte(record, 100)?)),
        ..eqmac_outfit(
            record,
            &EqMacOutfit {
                materials: 104,
                tints: 40,
                face: 103,
                hair: 21,
            },
        )?
    })
}

/// Reads the look from an `EQMac` player's own zone entry (TAKP's
/// `ServerZoneEntry_Struct`, 356 bytes): the face at 183, the materials from
/// 184, the tints from 204 and the hair and beard from 341.
///
/// # Errors
/// Returns [`Short`] for a record that ends before a field read here.
pub(crate) fn eqmac_own_spawn(record: &[u8]) -> Result<Appearance, Short> {
    eqmac_outfit(
        record,
        &EqMacOutfit {
            materials: 184,
            tints: 204,
            face: 183,
            hair: 341,
        },
    )
}

/// Where an `EQMac` record keeps the look.
struct EqMacOutfit {
    /// Nine 16-bit materials, in [`TextureSlot`] order.
    materials: usize,
    /// Nine tints, as Titanium's.
    tints: usize,
    /// The face.
    face: usize,
    /// The hair color, then the beard color, two eye colors (not read), the
    /// hair style and the beard.
    hair: usize,
}

/// The look an `EQMac` record gives. Its helm is always shown: TAKP sends a
/// player's head material as 0 when they hide their helm (`zone/client.cpp`,
/// `Client::FillSpawnStruct`, under `Quarm:UseFixedShowHelmBehavior`).
fn eqmac_outfit(record: &[u8], at: &EqMacOutfit) -> Result<Appearance, Short> {
    Ok(Appearance {
        materials: each(|slot| half(record, at.materials + slot * 2).map(u32::from))?,
        tints: each(|slot| array(record, at.tints + slot * 4).map(tint))?,
        face: byte(record, at.face)?,
        hair_color: byte(record, at.hair)?,
        beard_color: byte(record, at.hair + 1)?,
        hair_style: byte(record, at.hair + 4)?,
        beard: byte(record, at.hair + 5)?,
        show_helm: true,
        ..Appearance::default()
    })
}

/// Decodes Titanium's `OP_WearChange`.
///
/// # Errors
/// Rejects wrong lengths, a zero spawn ID and slots past the ninth.
pub fn titanium_wear_change(body: &[u8]) -> Result<WearChange> {
    ensure!(body.len() == 9, "invalid wear change length");
    let spawn_id = half(body, 0)?;
    ensure!(spawn_id != 0, "wear change without a spawn");
    let slot = TextureSlot::from_index(usize::from(byte(body, 8)?))
        .ok_or_else(|| anyhow::anyhow!("wear change for an unknown slot"))?;
    Ok(WearChange {
        spawn_id,
        slot,
        material: u32::from(half(body, 2)?),
        tint: tint(array(body, 4)?),
    })
}

/// The slot of Titanium's `OP_WearChange`, past every [`TextureSlot`], whose
/// material is the spawn's face (program read of 0x497f42; in 20 recorded
/// zone-ins it was the face of the player's profile).
const FACE_SLOT: u8 = 9;

/// The face a Titanium `OP_WearChange` tells of; None for one of a texture
/// slot.
///
/// # Errors
/// Rejects wrong lengths, a zero spawn ID and a face past 255.
fn titanium_face(body: &[u8]) -> Result<Option<WorldEvent>> {
    ensure!(body.len() == 9, "invalid wear change length");
    if byte(body, 8)? != FACE_SLOT {
        return Ok(None);
    }
    let spawn_id = half(body, 0)?;
    ensure!(spawn_id != 0, "wear change without a spawn");
    let face = u8::try_from(half(body, 2)?).context("face out of range")?;
    Ok(Some(WorldEvent::Appearance {
        spawn_id,
        change: AppearanceChange::Face(face),
    }))
}

/// Tells the zone what one of the player's texture slots shows now, in the
/// 9 bytes [`titanium_wear_change`] reads. `EQEmu` passes it on to every
/// other client (`Client::Handle_OP_WearChange`), and tells them nothing of
/// its own when an item comes off or a held one changes
/// (`Client::SwapItem`, `SlotConvert2`).
///
/// # Errors
/// Rejects a zero spawn ID.
pub fn titanium_wear(spawn_id: u16, slot: TextureSlot, look: WornLook) -> Result<EncodedCommand> {
    ensure!(spawn_id != 0, "a wear change needs the player's spawn ID");
    let mut body = spawn_id.to_le_bytes().to_vec();
    body.extend(look.material.to_le_bytes());
    body.extend(look.color.to_le_bytes());
    body.push(u8::try_from(slot.index())?);
    Ok(EncodedCommand {
        opcode: WEAR_CHANGE_OPCODE,
        body,
    })
}

/// Decodes `EQMac`'s 12-byte `OP_WearChange` (TAKP's
/// `common/eq_packet_structs.h`, `WearChange_Struct`): spawn at 0, slot at 2,
/// material at 4 and tint at 8. Bytes 3 and 6..8 are alignment, not values.
/// Held slots carry the item's model number, as in the spawn's appearance.
///
/// # Errors
/// Rejects wrong lengths, a zero spawn ID and slots past the ninth.
pub fn eqmac_wear_change(body: &[u8]) -> Result<WearChange> {
    ensure!(body.len() == 12, "invalid EQMac wear change length");
    let spawn_id = half(body, 0)?;
    ensure!(spawn_id != 0, "wear change without a spawn");
    let slot = TextureSlot::from_index(usize::from(byte(body, 2)?))
        .ok_or_else(|| anyhow::anyhow!("wear change for an unknown slot"))?;
    Ok(WearChange {
        spawn_id,
        slot,
        material: u32::from(half(body, 4)?),
        tint: tint(array(body, 8)?),
    })
}

/// The appearance kinds read here, by the servers' numbers. Those that say
/// how `/who` lists a player are [`crate::listing`]'s, and a pet's owner is
/// [`crate::pets`]'s.
const DIE: u16 = 0;
const INVISIBILITY: u16 = 3;
const PVP: u16 = 4;
const LIGHT: u16 = 5;
const POSTURE: u16 = 14;
const SNEAK: u16 = 15;
const LINKDEAD: u16 = 18;
const FLY_MODE: u16 = 19;
const SIZE: u16 = 29;
const NPC_NAME_COLOR: u16 = 31;
const AREA_HEALTH_REGENERATION: u16 = 35;
const AREA_MANA_REGENERATION: u16 = 36;
const AREA_ENDURANCE_REGENERATION: u16 = 37;
const NPC_TINT: u16 = 39;
const SHOW_HELM: u16 = 43;
const DAMAGE_STATE: u16 = 44;

/// How a spawn keeps to the ground, by the servers' numbers and names
/// (`AppearanceType::FlyMode`); how each looks is the client's business.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub enum FlyMode {
    /// 0, on the ground.
    #[default]
    Off,
    /// 1, flying.
    Flying,
    /// 2, levitating, as a levitation spell sets it.
    Levitating,
    /// 3, which the servers name water.
    Water,
    /// 4, floating.
    Floating,
    /// 5, levitating while running.
    LevitatingWhileRunning,
    /// A number past those, kept as sent.
    Other(u32),
}

impl FlyMode {
    /// The mode with this number.
    const fn from_wire(value: u32) -> Self {
        match value {
            0 => Self::Off,
            1 => Self::Flying,
            2 => Self::Levitating,
            3 => Self::Water,
            4 => Self::Floating,
            5 => Self::LevitatingWhileRunning,
            other => Self::Other(other),
        }
    }
}

/// What an area's regeneration multiplies.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum Pool {
    /// Health.
    Health,
    /// Mana.
    Mana,
    /// Endurance.
    Endurance,
}

/// A face and hair, as [`Appearance`] holds them.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct Features {
    /// Face texture.
    pub face: u8,
    /// Hair style.
    pub hair_style: u8,
    /// Hair color.
    pub hair_color: u8,
    /// Beard style.
    pub beard: u8,
    /// Beard color.
    pub beard_color: u8,
}

/// A spawn taking on another look, or its own again, as an illusion spell
/// lands or fades or a game master or quest changes its race, gender or
/// texture.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Illusion {
    /// The race whose model the spawn takes.
    pub race: u32,
    /// The model's gender.
    pub gender: u8,
    /// The body texture; None for a player race, whose gear shows.
    pub texture: Option<u8>,
    /// The helm texture; None for a player race, whose gear shows.
    pub helm_texture: Option<u8>,
    /// The size; 0 for the race's own, as `EQMac`'s record sends it.
    pub size: f32,
    /// The face and hair.
    pub features: Features,
}

/// A change in how a spawn shows, from an appearance update of a kind the
/// listing, visibility, posture and pet events leave out.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub enum AppearanceChange {
    /// Kind 0, with its value as sent. `EQEmu`'s own note says it "causes the
    /// client to keel over and zone to bind point" (unverified); `EQEmu`
    /// sends it only for a legacy spell effect, with the lying posture's
    /// number (115), and TAKP and Quarm only on a game master's word.
    Died(u32),
    /// Kind 4: the spawn is open to player combat, or no longer.
    Pvp(bool),
    /// Kind 5: the type of light the spawn carries, 0 for none.
    Light(u8),
    /// Titanium appearance kind 20: raw GM flag.
    TitaniumGm(u32),
    /// Kind 15: sneaking, or no longer.
    Sneaking(bool),
    /// Kind 18: link-dead, or back; the servers also mark a charmed or
    /// feared player link-dead so the tag shows by their name.
    Linkdead(bool),
    /// Kind 19: how the spawn keeps to the ground.
    FlyMode(FlyMode),
    /// Kind 29: the spawn's new size, in whole units.
    Size(f32),
    /// Kind 31: a player's name drawn in an NPC's color, or no longer.
    NpcNameColor(bool),
    /// Kinds 35 to 37, to the player alone: what the area multiplies the
    /// pool's regeneration by, sent in thousandths; 1 is no change.
    AreaRegeneration {
        /// Health, mana or endurance.
        pool: Pool,
        /// The multiplier.
        multiplier: f64,
    },
    /// Kind 39: an NPC's tint, by its number in the server's tint list.
    NpcTint(u32),
    /// Kind 43: whether a player shows their helm.
    ShowHelm(bool),
    /// Kind 44: how damaged a destructible NPC shows; `EQEmu` sends 0 to 4 as
    /// its health falls by quarters.
    DamageState(u8),
    /// States the spawn took on, from Titanium's `OP_PlayerStateAdd`, which
    /// `EQEmu` sends the zone, the spawn's own player included, as a stun
    /// lands, an NPC turns aggressive or takes up a looted weapon, and as
    /// another player says theirs changed.
    StatesAdded(SpawnStates),
    /// States the spawn left, from Titanium's `OP_PlayerStateRemove`, sent
    /// the same way.
    StatesRemoved(SpawnStates),
    /// Another look, or the spawn's own again, from `OP_Illusion`, which
    /// every server sends the zone, the spawn's own player included.
    Illusion(Illusion),
    /// Another face, the hair and beard as they were, from the tenth slot
    /// of Titanium's `OP_WearChange`: its client tells the zone of the
    /// player's own at every zone-in.
    Face(u8),
    /// A kind no server sends on its own, kept as a game master's
    /// `#appearance` sends it; most are the client's own reports and
    /// settings.
    Other {
        /// The kind's number.
        kind: u16,
        /// Its value as sent.
        value: u32,
    },
}

impl AppearanceChange {
    /// The change an update of this kind makes, to this value.
    fn read(kind: u16, value: u32) -> Result<Self> {
        let on = value != 0;
        Ok(match kind {
            DIE => Self::Died(value),
            PVP => Self::Pvp(on),
            LIGHT => Self::Light(u8::try_from(value).context("light type out of range")?),
            SNEAK => Self::Sneaking(on),
            LINKDEAD => Self::Linkdead(on),
            FLY_MODE => Self::FlyMode(FlyMode::from_wire(value)),
            SIZE => Self::Size(f32::from(
                u16::try_from(value).context("appearance size out of range")?,
            )),
            NPC_NAME_COLOR => Self::NpcNameColor(on),
            AREA_HEALTH_REGENERATION | AREA_MANA_REGENERATION | AREA_ENDURANCE_REGENERATION => {
                Self::AreaRegeneration {
                    pool: match kind {
                        AREA_HEALTH_REGENERATION => Pool::Health,
                        AREA_MANA_REGENERATION => Pool::Mana,
                        _ => Pool::Endurance,
                    },
                    multiplier: f64::from(value) / 1000.0,
                }
            }
            NPC_TINT => Self::NpcTint(value),
            SHOW_HELM => Self::ShowHelm(on),
            DAMAGE_STATE => {
                Self::DamageState(u8::try_from(value).context("damage state out of range")?)
            }
            kind => Self::Other { kind, value },
        })
    }
}

/// Decodes `OP_SpawnAppearance` (Titanium's 0x7c32, `EQMac`'s 0xf540): a
/// spawn, a kind and a value. A record naming no spawn is the server
/// addressing the client itself, never a spawn's look: the player's own spawn
/// ID as they zone in, which the admission reads, and Quarm's client library's
/// handshakes, which [`crate::quarm`] answers.
///
/// # Errors
/// Rejects a wrong length, a value out of its kind's range, and a listing,
/// visibility, posture or pet update naming no spawn.
pub(crate) fn update(body: &[u8]) -> Result<Option<WorldEvent>> {
    spawn_update(body, crate::GameDialect::EqMac)
}

/// Decodes `OP_SpawnAppearance` as `dialect`'s program reads it; see
/// [`update`].
pub(crate) fn spawn_update(body: &[u8], dialect: crate::GameDialect) -> Result<Option<WorldEvent>> {
    ensure!(body.len() == 8, "invalid appearance length");
    let spawn_id = half(body, 0)?;
    let kind = half(body, 2)?;
    let value = word(body, 4)?;
    let listing = crate::listing::appearance(kind, value)?;
    if spawn_id == 0 {
        ensure!(
            listing.is_none()
                && !matches!(kind, INVISIBILITY | POSTURE | crate::pets::PET_APPEARANCE),
            "invalid appearance spawn ID"
        );
        return Ok(None);
    }
    // Only Titanium's program reads type 20 as the GM flag. The listing
    // claims kind 20 first for every generation, so `RoF2` taking false
    // changes nothing; what its program does with the kind is not read
    // (6.518).
    let gm_flag = match dialect {
        crate::GameDialect::Titanium => true,
        crate::GameDialect::EqMac | crate::GameDialect::Rof2 => false,
    };
    Ok(Some(match (kind, listing) {
        (_, Some(change)) => WorldEvent::Listing { spawn_id, change },
        (INVISIBILITY, None) => WorldEvent::Visibility {
            spawn_id,
            state: crate::vision::Invisibility::from_wire(dialect, value),
        },
        (POSTURE, None) => WorldEvent::Posture {
            spawn_id,
            posture: value.into(),
        },
        (crate::pets::PET_APPEARANCE, None) => {
            let owner = u16::try_from(value).context("pet owner beyond any spawn")?;
            WorldEvent::PetOwner {
                spawn_id,
                owner: (owner != 0).then_some(owner),
            }
        }
        (20, None) if gm_flag => WorldEvent::Appearance {
            spawn_id,
            change: AppearanceChange::TitaniumGm(value),
        },
        (kind, None) => WorldEvent::Appearance {
            spawn_id,
            change: AppearanceChange::read(kind, value)?,
        },
    }))
}

/// What Titanium's messages on how spawns look say: appearance updates,
/// wear changes and player states; None for other messages.
///
/// # Errors
/// Rejects malformed records of those messages.
pub(crate) fn titanium(opcode: u16, body: &[u8]) -> Result<Option<WorldEvent>> {
    Ok(match opcode {
        crate::listing::APPEARANCE_OPCODE => spawn_update(body, crate::GameDialect::Titanium)?,
        WEAR_CHANGE_OPCODE => Some(match titanium_face(body)? {
            Some(face) => face,
            None => WorldEvent::WearChange(titanium_wear_change(body)?),
        }),
        STATES_ADDED_OPCODE | STATES_REMOVED_OPCODE => Some(titanium_states(opcode, body)?),
        ILLUSION_OPCODE => Some(titanium_illusion(body)?),
        _ => None,
    })
}

/// A texture, unless 0xff, with which the servers leave a player race's
/// gear to show.
fn texture(byte: u8) -> Option<u8> {
    (byte != u8::MAX).then_some(byte)
}

/// Decodes Titanium's `OP_Illusion` (168 bytes): the spawn in 32 bits, its
/// name at 4, the race at 68, gender, texture and helm texture at 72 to 74,
/// the face in 32 bits at 76, hair and beard at 80 to 83 and the size at 84.
/// `EQEmu`'s Titanium encoder sends a face change (`OP_SetFace`) as one of
/// race -1, which reads as [`WorldEvent::FaceChanged`].
///
/// # Errors
/// Rejects a wrong length, a spawn ID that is zero or past 16 bits, another
/// negative race, a face past 255 and a size that is negative or not a
/// number.
pub(crate) fn titanium_illusion(body: &[u8]) -> Result<WorldEvent> {
    ensure!(body.len() == 168, "invalid illusion length");
    let spawn_id = u16::try_from(word(body, 0)?).context("illusion spawn ID out of range")?;
    ensure!(spawn_id != 0, "illusion without a spawn");
    let features = Features {
        face: u8::try_from(word(body, 76)?).context("illusion face out of range")?,
        hair_style: byte(body, 80)?,
        hair_color: byte(body, 81)?,
        beard: byte(body, 82)?,
        beard_color: byte(body, 83)?,
    };
    let race = word(body, 68)?.cast_signed();
    if race == -1 {
        return Ok(WorldEvent::FaceChanged {
            spawn_id: Some(spawn_id),
            features,
            eye_colors: None,
        });
    }
    let size = f32::from_bits(word(body, 84)?);
    ensure!(size.is_finite() && size >= 0.0, "invalid illusion size");
    Ok(WorldEvent::Appearance {
        spawn_id,
        change: AppearanceChange::Illusion(Illusion {
            race: u32::try_from(race).context("invalid illusion race")?,
            gender: byte(body, 72)?,
            texture: texture(byte(body, 73)?),
            helm_texture: texture(byte(body, 74)?),
            size,
            features,
        }),
    })
}

/// Decodes `EQMac`'s `OP_Illusion` (20 bytes): the spawn, the race,
/// gender, texture and helm texture, the face, hair and beard, and the size
/// in whole units at 16, -1 for the race's own (TAKP and Quarm
/// `Mob::SendIllusionPacket`).
///
/// # Errors
/// Rejects a wrong length, a zero spawn ID, a negative race, a face past
/// 255 and a size below -1 or past 16 bits.
pub(crate) fn eqmac_illusion(body: &[u8]) -> Result<WorldEvent> {
    ensure!(body.len() == 20, "invalid EQMac illusion length");
    let spawn_id = half(body, 0)?;
    ensure!(spawn_id != 0, "illusion without a spawn");
    let size = match signed_word(body, 16)? {
        -1 => 0.0,
        size => f32::from(u16::try_from(size).context("invalid illusion size")?),
    };
    Ok(WorldEvent::Appearance {
        spawn_id,
        change: AppearanceChange::Illusion(Illusion {
            race: u32::try_from(signed_half(body, 2)?).context("invalid illusion race")?,
            gender: byte(body, 4)?,
            texture: texture(byte(body, 5)?),
            helm_texture: texture(byte(body, 6)?),
            size,
            features: Features {
                face: u8::try_from(signed_half(body, 8)?).context("illusion face out of range")?,
                hair_style: byte(body, 10)?,
                hair_color: byte(body, 11)?,
                beard: byte(body, 12)?,
                beard_color: byte(body, 13)?,
            },
        }),
    })
}

/// Decodes `EQMac`'s `OP_FaceChange` (7 bytes): hair and beard colors, two
/// eye colors, hair style, beard and face. TAKP and Quarm relay a player's
/// own face change to the whole zone, that player included, and the record
/// names no one.
///
/// # Errors
/// Rejects a wrong length.
pub(crate) fn eqmac_face_change(body: &[u8]) -> Result<WorldEvent> {
    ensure!(body.len() == 7, "invalid EQMac face change length");
    Ok(WorldEvent::FaceChanged {
        spawn_id: None,
        features: Features {
            face: byte(body, 6)?,
            hair_style: byte(body, 4)?,
            hair_color: byte(body, 0)?,
            beard: byte(body, 5)?,
            beard_color: byte(body, 1)?,
        },
        eye_colors: Some([byte(body, 2)?, byte(body, 3)?]),
    })
}

/// Decodes Titanium's `OP_PlayerStateAdd` or `OP_PlayerStateRemove`: the
/// spawn in 32 bits, then the states (`PlayerState_Struct`).
///
/// # Errors
/// Rejects a wrong length and a spawn ID that is zero or past 16 bits.
pub(crate) fn titanium_states(opcode: u16, body: &[u8]) -> Result<WorldEvent> {
    states(opcode, [STATES_ADDED_OPCODE, STATES_REMOVED_OPCODE], body)
}

/// Decodes a `PlayerState_Struct`, the same 8 bytes on every generation
/// that has it: the spawn in 32 bits, then the states. `opcodes` is the
/// generation's pair, added then removed, and `opcode` says which one came.
///
/// # Errors
/// Rejects an opcode outside the pair, a wrong length and a spawn ID that
/// is zero or past 16 bits.
pub(crate) fn states(opcode: u16, opcodes: [u16; 2], body: &[u8]) -> Result<WorldEvent> {
    let [added, removed] = opcodes;
    ensure!(
        opcode == added || opcode == removed,
        "invalid player state opcode"
    );
    ensure!(body.len() == 8, "invalid player state length");
    let spawn_id = u16::try_from(word(body, 0)?).context("player state spawn ID out of range")?;
    ensure!(spawn_id != 0, "player state without a spawn");
    let states = SpawnStates(word(body, 4)?);
    Ok(WorldEvent::Appearance {
        spawn_id,
        change: if opcode == added {
            AppearanceChange::StatesAdded(states)
        } else {
            AppearanceChange::StatesRemoved(states)
        },
    })
}

#[cfg(test)]
mod tests;
