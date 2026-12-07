//! Effects the servers play on a spawn or on the player's screen: a spell's
//! nimbus, particles on a spawn, a shaking camera, sounds and projectiles.
//! Each comes in one message, which the session's spawn table does not
//! keep; how each looks or sounds is the client's business.
//!
//! `EQEmu` sends a nimbus (`OP_SpellEffect`) to the whole zone as a spell
//! with one lands, to a player zoning in for each one on a spawn there, and
//! for quests. Titanium uses the operation byte in the same message to stop one. Particles
//! (`OP_LevelAppearance`) play as an NPC rises in level and for the effects
//! `EQEmu` keeps on a spawn, which a game master's `#appearanceeffects` and
//! quests set and which it plays again after an illusion and to a player
//! zoning in. A camera shake (`OP_CameraEffect`) comes from a game master's
//! `#camerashake` and from quests, to one player, a zone or every zone. A
//! sound comes to one player: on Titanium a sound file, which only quests
//! send (`OP_PlayMP3`), and on `EQMac` a sound by number, from a game
//! master's `#playsound` and quests (`OP_PlaySound`). A projectile
//! (Titanium's `OP_SomeItemPacketMaybe`, `EQMac`'s `OP_Projectile`) comes to
//! the players near its source as an arrow or thrown item flies, for an
//! NPC's ranged attack, for a spell's bolt and for quests; TAKP and Quarm
//! send a spell's bolt to the whole zone.
//!
//! Layout reference: `EQEmu`'s `SpellEffect_Struct`, `LevelAppearance_Struct`,
//! `Camera_Struct` and `PlayMP3_Struct` (`common/eq_packet_structs.h`), which
//! Titanium's wire carries as built, as it does `Arrow_Struct`, and TAKP's
//! and Quarm's `Sound_Struct` and `Arrow_Struct`
//! (`common/eq_packet_structs.h`). The senders are `EQEmu`'s
//! `Mob::SendSpellEffect`, `Mob::SendLevelAppearance`,
//! `Mob::SendAppearanceEffect` and `Mob::CameraEffect` (`zone/mob.cpp`),
//! `EntityList::SendNimbusEffects` and `EntityList::CameraEffect`
//! (`zone/entity.cpp`), `Client::PlayMP3` (`zone/client.cpp`) and
//! `Mob::SendItemAnimation` and `Mob::ProjectileAnimation`
//! (`zone/special_attacks.cpp`), and TAKP's and Quarm's `Client::SendSound`
//! (`zone/client.cpp`) and their own `Mob::ProjectileAnimation`
//! (`zone/special_attacks.cpp`).
use crate::read::{between, byte, half, word};
use anyhow::{ensure, Context, Result};
use serde::Serialize;
use std::time::Duration;

/// `OP_SpellEffect`: a spell's nimbus drawn on a spawn (Titanium).
pub const SPELL_EFFECT_OPCODE: u16 = 0x22c5;
/// `OP_LevelAppearance`: particles played on a spawn (Titanium).
pub const LEVEL_APPEARANCE_OPCODE: u16 = 0x358e;
/// `OP_CameraEffect`: the camera shakes (Titanium).
pub const CAMERA_EFFECT_OPCODE: u16 = 0x0937;
/// `OP_PlayMP3`: a sound file to play (Titanium).
pub const PLAY_MP3_OPCODE: u16 = 0x26ab;
/// `EQMac`'s `OP_PlaySound`: a sound to play, by number.
pub const EQMAC_PLAY_SOUND_OPCODE: u16 = 0x4840;
/// `OP_SomeItemPacketMaybe`: a projectile flies (Titanium).
pub const PROJECTILE_OPCODE: u16 = 0x4033;
/// `EQMac`'s `OP_Projectile`: a projectile flies.
pub const EQMAC_PROJECTILE_OPCODE: u16 = 0x4540;

/// An effect the server plays, in one message.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum Effect {
    /// A spell's effect drawn on a spawn: as a spell with one lands, for
    /// each one a spawn carries as the player zones in, and for quests.
    Nimbus {
        /// The effect's number.
        effect: u32,
        /// The spawn it plays from, which is the one it is drawn on unless
        /// a quest names another.
        caster_id: u16,
        /// The spawn it is drawn on.
        target_id: u16,
        /// How long it plays.
        duration: Duration,
        /// How long its last part waits.
        finish_delay: Duration,
        /// Length supplied to the final stage, after duration and finish delay.
        final_duration: Duration,
        /// Raw operation byte. Titanium starts on nonzero and stops on zero.
        operation: u8,
    },
    /// Particles played on a spawn: as an NPC rises in level, and the
    /// effects `EQEmu` keeps on a spawn, which it plays again after an
    /// illusion and to a player zoning in.
    Particles {
        /// The spawn they play on.
        spawn_id: u16,
        /// Up to five, in the order sent; none when the record names no
        /// effect.
        effects: Vec<Particle>,
    },
    /// The camera shakes.
    CameraShake {
        /// How long it shakes.
        duration: Duration,
        /// How hard, in the wire's own units.
        intensity: f32,
    },
    /// A sound for the player alone.
    Sound(Cue),
    /// A projectile flies from one spawn toward another.
    Projectile(Projectile),
}

/// One of a spawn's particles, with the two values sent with it, kept as
/// sent: `EQEmu`'s comments disagree on what they do. One says the first
/// places the effect on the spawn (0 to 9, such as 2 for the head) and a
/// second of 1 leaves it on the ground for good; the other says the first
/// does nothing and a second of 0 turns the effect off
/// (`Mob::SendAppearanceEffect`, `zone/mob.cpp`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Particle {
    /// The effect's number; never 0, which names none.
    pub effect: u32,
    /// The first value: where on the spawn, by the first comment.
    pub slot: u32,
    /// The second value: on the ground for good when 1, by the first
    /// comment.
    pub ground: u32,
}

/// A sound the server asks the player's client to play.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Cue {
    /// A sound file, by name (Titanium's `OP_PlayMP3`).
    File(String),
    /// A sound by its number (`EQMac`'s `OP_PlaySound`).
    Number(u16),
}

/// A projectile flying from one spawn toward another: an arrow, a thrown
/// item, an NPC's ranged attack or a spell's bolt.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Projectile {
    /// The spawn it flies from.
    pub source_id: u16,
    /// The spawn it flies at; None when a spawn shoots itself, which
    /// `EQMac`'s servers send as no target.
    pub target_id: Option<u16>,
    /// Where it starts: x, y and z.
    pub start: [f32; 3],
    /// How fast it flies, in the wire's own units.
    pub velocity: f32,
    /// The heading it leaves on, toward its target unless a quest gives
    /// another, in 512ths of a turn on both wires: `EQEmu` writes its 0 to
    /// 512 heading, TAKP and Quarm their 0 to 256 heading doubled.
    pub launch_angle: f32,
    /// How it tilts, in the wire's own units.
    pub tilt: f32,
    /// How high it arcs, in the wire's own units.
    pub arc: f32,
    /// The item it is; None when the record names none, as `EQMac`'s
    /// spell bolts do.
    pub item_id: Option<u32>,
    /// The item's type, such as 27 for an arrow, or 28 for `EQMac`'s spell
    /// bolts.
    pub item_type: u8,
    /// The skill it was used with, such as archery or throwing.
    pub skill: u8,
    /// The model it is drawn as, such as `IT68`.
    pub model: String,
    /// `EQMac`'s light on it: 8 for a spell's bolt, else 0. None on
    /// Titanium, whose record has none.
    pub light: Option<u8>,
    /// `EQMac`'s behavior: 1 for an item, 0 for a spell's bolt. None on
    /// Titanium, whose record has none.
    pub behavior: Option<u8>,
}

/// What Titanium's effect messages say; None for other messages.
///
/// # Errors
/// Rejects malformed records of those messages.
pub(crate) fn titanium(opcode: u16, body: &[u8]) -> Result<Option<Effect>> {
    Ok(Some(match opcode {
        SPELL_EFFECT_OPCODE => titanium_nimbus(body)?,
        LEVEL_APPEARANCE_OPCODE => titanium_particles(body)?,
        CAMERA_EFFECT_OPCODE => titanium_camera_shake(body)?,
        PLAY_MP3_OPCODE => titanium_sound_file(body)?,
        PROJECTILE_OPCODE => titanium_projectile(body)?,
        _ => return Ok(None),
    }))
}

/// A spawn named by a 32-bit word: never zero, and within 16 bits.
fn spawn(body: &[u8], at: usize, what: &str) -> Result<u16> {
    let spawn_id =
        u16::try_from(word(body, at)?).with_context(|| format!("{what} spawn out of range"))?;
    ensure!(spawn_id != 0, "{what} without a spawn");
    Ok(spawn_id)
}

/// A projectile's little-endian float, which must be a number.
fn float(body: &[u8], at: usize) -> Result<f32> {
    let value = crate::read::float(body, at)?;
    ensure!(value.is_finite(), "invalid projectile number");
    Ok(value)
}

/// A model's name: up to 16 bytes, ended by a NUL when shorter.
fn model(bytes: &[u8]) -> String {
    String::from_utf8_lossy(crate::world::until_nul(bytes)).into_owned()
}

/// Decodes `OP_SpellEffect` (28 bytes), which stock `EQEmu` sends Titanium
/// and `RoF2` alike with no encoder: the effect, the spawn
/// it plays from and the one it is drawn on, each 32 bits, how long it
/// plays and how long its last part waits, in milliseconds, then a field
/// `EQEmu` sets to 3000 unless a quest gives another, and four bytes it
/// always sets to 1, 1 and 0.
///
/// # Errors
/// Rejects a wrong length and a spawn that is zero or past 16 bits.
pub(crate) fn titanium_nimbus(body: &[u8]) -> Result<Effect> {
    ensure!(body.len() == 28, "invalid spell effect length");
    Ok(Effect::Nimbus {
        effect: word(body, 0)?,
        caster_id: spawn(body, 4, "spell effect")?,
        target_id: spawn(body, 8, "spell effect")?,
        duration: Duration::from_millis(word(body, 12)?.into()),
        finish_delay: Duration::from_millis(word(body, 16)?.into()),
        final_duration: Duration::from_millis(word(body, 20)?.into()),
        operation: byte(body, 24)?,
    })
}

/// Decodes `OP_LevelAppearance` (64 bytes), the same on Titanium and
/// `RoF2`: the spawn, then five
/// particles, each an effect and its two values, all 32 bits. An effect of
/// 0 names none.
///
/// # Errors
/// Rejects a wrong length and a spawn that is zero or past 16 bits.
pub(crate) fn titanium_particles(body: &[u8]) -> Result<Effect> {
    ensure!(body.len() == 64, "invalid level appearance length");
    let mut effects = Vec::new();
    for at in (0..5).map(|index| 4 + index * 12) {
        let particle = Particle {
            effect: word(body, at)?,
            slot: word(body, at + 4)?,
            ground: word(body, at + 8)?,
        };
        if particle.effect != 0 {
            effects.push(particle);
        }
    }
    Ok(Effect::Particles {
        spawn_id: spawn(body, 0, "level appearance")?,
        effects,
    })
}

/// Decodes `OP_CameraEffect` (8 bytes), the same on Titanium and `RoF2`:
/// how long the camera
/// shakes, in milliseconds, then how hard, a float.
///
/// # Errors
/// Rejects a wrong length and an intensity that is not a number.
pub(crate) fn titanium_camera_shake(body: &[u8]) -> Result<Effect> {
    ensure!(body.len() == 8, "invalid camera effect length");
    let intensity = f32::from_bits(word(body, 4)?);
    ensure!(intensity.is_finite(), "invalid camera shake intensity");
    Ok(Effect::CameraShake {
        duration: Duration::from_millis(word(body, 0)?.into()),
        intensity,
    })
}

/// Decodes `OP_PlayMP3`, the same on Titanium and `RoF2`: the sound file's
/// name and its NUL,
/// which `EQEmu` sizes the record to fit.
///
/// # Errors
/// Rejects a record that does not end the name.
pub(crate) fn titanium_sound_file(body: &[u8]) -> Result<Effect> {
    ensure!(body.last() == Some(&0), "sound file name without its end");
    Ok(Effect::Sound(Cue::File(
        String::from_utf8_lossy(crate::world::until_nul(body)).into_owned(),
    )))
}

/// Decodes `EQMac`'s `OP_PlaySound` (4 bytes): the spawn of the player it is
/// sent to, which the session knows, then the sound's number in 16 bits.
/// `Sound_Struct` declares the number signed, but `Client::SendSound` fills
/// it from an unsigned number, so it is read unsigned, as the server means
/// it.
///
/// # Errors
/// Rejects a wrong length.
pub(crate) fn eqmac_sound(body: &[u8]) -> Result<Effect> {
    let bytes: [u8; 4] = body.try_into().context("invalid play sound length")?;
    Ok(Effect::Sound(Cue::Number(half(&bytes, 2)?)))
}

/// Decodes Titanium's `OP_SomeItemPacketMaybe` (136 bytes): a word `EQEmu`
/// always sets to 1 and 12 unknown bytes, the start (y, x, z) and 12
/// unknown bytes, the velocity, launch angle and tilt, 8 unknown bytes, the
/// arc and 12 unknown bytes, the source, target and item, each 32 bits, two
/// words it always sets to 125 and 16, two unknown bytes, the skill and the
/// item type (where `EQEmu`'s own struct puts them; its Titanium header
/// leaves those bytes unnamed), an unknown byte, the model's name in 16
/// bytes and 19 unknown bytes.
///
/// # Errors
/// Rejects a wrong length, a spawn that is zero or past 16 bits, and a
/// float that is not a number.
fn titanium_projectile(body: &[u8]) -> Result<Effect> {
    ensure!(body.len() == 136, "invalid projectile length");
    Ok(Effect::Projectile(Projectile {
        source_id: spawn(body, 76, "projectile")?,
        target_id: Some(spawn(body, 80, "projectile")?),
        start: [float(body, 20)?, float(body, 16)?, float(body, 24)?],
        velocity: float(body, 40)?,
        launch_angle: float(body, 44)?,
        tilt: float(body, 48)?,
        arc: float(body, 60)?,
        item_id: Some(word(body, 84)?).filter(|&item_id| item_id != 0),
        item_type: byte(body, 99)?,
        skill: byte(body, 98)?,
        model: model(between(body, 101, 117)?),
        light: None,
        behavior: None,
    }))
}

/// Decodes `EQMac`'s `OP_Projectile` (112 bytes): a word TAKP and Quarm
/// always set to 1 and two unset words, the start (y, x, z), the launch
/// angle, tilt and velocity, three burst values they never set, a yaw and
/// pitch they always set to 0, the arc and 4 unknown bytes, the source and
/// target in 16 bits each and two unknown 16-bit fields, the item in 32
/// bits, the light, an unknown byte, the behavior, the item type and the
/// skill, the model's name in 16 bytes and 15 unknown bytes.
///
/// # Errors
/// Rejects a wrong length, a source of zero, and a float that is not a
/// number.
pub(crate) fn eqmac_projectile(body: &[u8]) -> Result<Effect> {
    ensure!(body.len() == 112, "invalid projectile length");
    let source_id = half(body, 64)?;
    ensure!(source_id != 0, "projectile without a spawn");
    Ok(Effect::Projectile(Projectile {
        source_id,
        target_id: Some(half(body, 66)?).filter(|&target_id| target_id != 0),
        start: [float(body, 16)?, float(body, 12)?, float(body, 20)?],
        velocity: float(body, 32)?,
        launch_angle: float(body, 24)?,
        tilt: float(body, 28)?,
        arc: float(body, 56)?,
        item_id: Some(word(body, 72)?).filter(|&item_id| item_id != 0),
        item_type: byte(body, 79)?,
        skill: byte(body, 80)?,
        model: model(between(body, 81, 97)?),
        light: Some(byte(body, 76)?),
        behavior: Some(byte(body, 78)?),
    }))
}

#[cfg(test)]
mod tests;
