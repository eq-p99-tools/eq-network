//! Server-owned buff state. Durations are wire ticks, not client countdowns.
//!
//! Titanium's action handler (`eqgame.exe` 0x414913) copies the landing
//! modifier into the buff at 0x416213–0x416219 and 0x416289–0x41628f.
//! The effect cache evaluates the signed level/cap magnitude at 0x410200.
//! At 0x4102a6 it reads the modifier, bypasses scaling for 10 or values above
//! 45, and otherwise multiplies the magnitude by the modifier in tenths
//! (0.1 at 0x640e38, integer conversion at 0x60e98c). Movement effect 3
//! reaches the comparison at 0x410619 with the scaled value, including
//! negative snares. A stored zero reaches that multiply and contributes zero
//! in the unpatched executable. The host still treats a received zero as a
//! neutral compatibility value. Its use as a sentinel on deployed servers
//! is inferred and needs a recording of the applied buff and movement.
//!
//! [`scale_instrument_effect`](crate::buffs::scale_instrument_effect) exposes
//! the bounded host projection. It preserves the host's neutral encodings and
//! leaves unresolved modifiers unavailable. Use the modifier from a received
//! action or buff slot.
use anyhow::{ensure, Result};
use serde::Serialize;

pub mod cancel;
pub mod placement;

/// Scales an evaluated movement-related buff magnitude using its received
/// instrument modifier. Both dialects use 10 as neutral. This projection
/// also preserves the existing neutral convention for received zero pending
/// a deployed-server recording. Boosts of 11 through 45 are supported on
/// Titanium, with signed division truncating toward zero. Returns `None` for an unresolved
/// modifier or a result outside `i64`.
#[must_use]
pub fn scale_instrument_effect(
    dialect: crate::GameDialect,
    magnitude: i64,
    modifier: u32,
) -> Option<i64> {
    match (dialect, modifier) {
        (crate::GameDialect::Titanium | crate::GameDialect::EqMac, 0 | 10) => Some(magnitude),
        (crate::GameDialect::Titanium, 11..=45) => {
            i64::try_from(i128::from(magnitude) * i128::from(modifier) / 10).ok()
        }
        // RoF2's modifiers are not read yet.
        (
            crate::GameDialect::Titanium | crate::GameDialect::EqMac | crate::GameDialect::Rof2,
            _,
        ) => None,
    }
}

/// Titanium's `OP_Action`, which carries spell landings and one other
/// record ([`Action`]).
pub const TITANIUM_ACTION_OPCODE: u16 = 0x497c;
/// `EQMac`'s `OP_Action`, which carries spell landings among other actions
/// (TAKP `utils/patches/patch_Mac.conf` lists 0x4046, its bytes swapped).
pub const EQMAC_ACTION_OPCODE: u16 = 0x4640;
/// The target and the source of `Mob::Spin`'s fixed record, which no spawn
/// is.
const SPIN_SPAWN: u16 = 0x0a0b;
/// `EQMac`'s `OP_Buff`: a buff's fade, or its duration corrected (0x4132
/// swapped).
pub const EQMAC_BUFF_OPCODE: u16 = 0x3241;
/// The slot of a buff update whose server named none. TAKP fades a buff by
/// its spell, as its own client finds it (`Client::MakeBuffFadePacket`), so
/// a consumer finds the buff by [`BuffUpdate::spell_id`].
pub const UNKNOWN_SLOT: u32 = u32::MAX;
/// One step of the `EQMac` program's drop of the player's invisibility,
/// which it takes before a cast, a song or an item's click (from the
/// program, TAKP Batch 1 R1; checklist 6.163). The host works the steps out
/// from the player's buffs and their spells, in the program's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InvisibilityStep {
    /// Tell the server the player's invisibility now, 0 when none is left
    /// (`OP_SpawnAppearance`, type 3).
    State(u32),
    /// Fade the buff in this slot, naming its spell (`OP_Buff`).
    Fade {
        /// The buff slot.
        slot: u32,
        /// The buff's spell.
        spell_id: u16,
    },
    /// Clear the buff in this slot outright, as the program's second pass
    /// does (`OP_Buff` naming no spell).
    Clear {
        /// The buff slot.
        slot: u32,
    },
}

/// `EQMac`'s `OP_Buff` for one step of an invisibility drop, 20 bytes, as
/// the program lays it out (from the program, TAKP Batch 1 R1): the
/// player's spawn at 0, the cleared ten-byte buff record from 2 with only
/// the spell at 6 written back, the slot at 12, and at 16 nothing for a
/// fade or 1 for a clear, whose spell is 0xFFFF. `EQMacEmu` reads only the
/// spell at 6: it fades the player's buffs of that spell and echoes 0xFFFF
/// (`zone/client_packet.cpp` `Handle_OP_Buff`, Settle results S2).
///
/// # Errors
/// Refuses a step for no spawn, and a [`InvisibilityStep::State`], which is
/// no buff.
pub fn eqmac_fade(spawn_id: u16, step: InvisibilityStep) -> Result<[u8; 20]> {
    ensure!(spawn_id != 0, "a buff's fade needs the player's own spawn");
    let (slot, spell_id, cleared) = match step {
        InvisibilityStep::Fade { slot, spell_id } => (slot, spell_id, 0u32),
        InvisibilityStep::Clear { slot } => (slot, u16::MAX, 1),
        InvisibilityStep::State(_) => anyhow::bail!("a state is no buff"),
    };
    let mut body = [0; 20];
    body[..2].copy_from_slice(&spawn_id.to_le_bytes());
    body[6..8].copy_from_slice(&spell_id.to_le_bytes());
    body[12..16].copy_from_slice(&slot.to_le_bytes());
    body[16..].copy_from_slice(&cleared.to_le_bytes());
    Ok(body)
}

/// Where the buffs lie in `EQMac`'s unpacked profile: 15 ten-byte records at
/// 616 (TAKP `common/patches/mac_structs.h` `PlayerProfile_Struct`).
const EQMAC_PROFILE_BUFFS: std::ops::Range<usize> = 616..766;

/// Server spell action. Its icon flag does not supply a buff slot or duration.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SpellEffect {
    /// Target entity in this zone.
    pub target_id: u16,
    /// Caster entity in this zone.
    pub caster_id: u16,
    /// Caster level carried by the action.
    pub caster_level: u16,
    /// Raw instrument modifier; do not assume the profile's byte scale.
    pub instrument_modifier: u32,
    /// The spell producing this effect.
    pub spell_id: u16,
    /// Additional spell-level byte from the action.
    pub spell_level: u8,
    /// Raw flags; the documented icon value is 4.
    pub effect_flag: u8,
    /// The push the spell gives its target, as the server sends it; none
    /// when it sends no force or pitch, or a value that is not a finite
    /// number. See [`Push`](crate::combat::Push) for what each server sends.
    pub push: Option<crate::combat::Push>,
}

/// What a server's action (`OP_Action`) is, by its kind.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum Action {
    /// A spell's (kind 231): the spell taking hold, or a buff from it doing
    /// so.
    Spell(SpellEffect),
    /// `Mob::Spin`'s fixed record, which spins the player: kind 0, its
    /// target and source both spawn 0x0A0B, which no spawn is. `EQEmu` and
    /// TAKP send it only from quests (Lua's and Perl's `Spin`); a spell
    /// that spins its target spins only an NPC on the server, and "the
    /// spinning is handled by the client" (`zone/spell_effects.cpp`).
    Spin,
    /// An action of another kind, which no server is known to send: its
    /// kind. No open server sends a melee or skill action this way; P99's
    /// source is closed, so it may.
    Other(u8),
}

/// Decodes Titanium's action by its kind at 22: a spell's
/// ([`titanium_spell_effect`]), the spin, or another.
///
/// # Errors
/// Rejects any length other than 31 bytes.
pub fn titanium_action(body: &[u8]) -> Result<Action> {
    Ok(match titanium_spell_effect(body)? {
        Some(effect) => Action::Spell(effect),
        None => other_action(body, 22),
    })
}

/// Decodes `EQMac`'s action by its kind at 24: a spell's
/// ([`eqmac_spell_effect`]), the spin, or another.
///
/// # Errors
/// Rejects any length other than 36 bytes.
pub fn eqmac_action(body: &[u8]) -> Result<Action> {
    Ok(match eqmac_spell_effect(body)? {
        Some(effect) => Action::Spell(effect),
        None => other_action(body, 24),
    })
}

/// An action that is not a spell's: the spin, by its kind and spawns, or
/// another kind.
pub(crate) fn other_action(body: &[u8], kind_at: usize) -> Action {
    let short = |offset| u16::from_le_bytes([body[offset], body[offset + 1]]);
    match body[kind_at] {
        0 if short(0) == SPIN_SPAWN && short(2) == SPIN_SPAWN => Action::Spin,
        kind => Action::Other(kind),
    }
}

/// Decodes spell actions, excluding melee actions sharing the same opcode,
/// with the push at 10 (`Action_Struct`).
///
/// # Errors
/// Rejects malformed Titanium action lengths.
pub fn titanium_spell_effect(body: &[u8]) -> Result<Option<SpellEffect>> {
    ensure!(body.len() == 31, "invalid Titanium action length");
    if body[22] != 231 {
        return Ok(None);
    }
    let short = |offset| u16::from_le_bytes([body[offset], body[offset + 1]]);
    Ok(Some(SpellEffect {
        target_id: short(0),
        caster_id: short(2),
        caster_level: short(4),
        instrument_modifier: word(body, 6),
        spell_id: short(27),
        spell_level: body[29],
        effect_flag: body[30],
        push: crate::combat::push(body, 10)?,
    }))
}

/// Decodes `EQMac`'s spell actions (TAKP `Action_Struct`, 36 bytes),
/// excluding other actions sharing the opcode. TAKP sends one as the spell
/// lands, with flag 0, and again with flag 4 once a buff takes hold
/// (`Mob::SpellOnTarget`). The action carries no spell level, which reads 0,
/// and its push at 12.
///
/// # Errors
/// Rejects malformed `EQMac` action lengths.
pub fn eqmac_spell_effect(body: &[u8]) -> Result<Option<SpellEffect>> {
    ensure!(body.len() == 36, "invalid EQMac action length");
    if body[24] != 231 {
        return Ok(None);
    }
    let short = |offset| u16::from_le_bytes([body[offset], body[offset + 1]]);
    Ok(Some(SpellEffect {
        target_id: short(0),
        caster_id: short(2),
        caster_level: short(4),
        instrument_modifier: word(body, 8),
        spell_id: short(30),
        spell_level: 0,
        effect_flag: body[33],
        push: crate::combat::push(body, 12)?,
    }))
}

/// The bit of a spell action's flag that says its spell took hold on the
/// target: Titanium's program tests `flag & 4` on an action of kind 231
/// before it places a buff (handler 0x47f614, then 0x414913), and a flag
/// with other bits set besides counts. `EQMac`'s program is unread for this;
/// its servers send 0 as the spell lands and 4 once a buff takes hold, on
/// which this mask and the equality used before it agree.
pub const TOOK_HOLD: u8 = 0x04;

impl SpellEffect {
    /// Whether this action says its spell took hold on the target, the one
    /// test for it: a `SpellEffect` is decoded only from an action of kind
    /// 231 ([`titanium_spell_effect`], [`eqmac_spell_effect`]), and its
    /// flag carries [`TOOK_HOLD`].
    #[must_use]
    pub fn took_hold(&self) -> bool {
        self.effect_flag & TOOK_HOLD != 0
    }
}

/// A buff record supplied by the server, without evaluating its spell effects.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Buff {
    /// Spell identifier.
    pub spell_id: u32,
    /// Caster level used for effect calculations.
    pub caster_level: u8,
    /// Raw effect type; unknown values remain available to consumers.
    pub effect_type: u8,
    /// Raw bard modifier, whose scaling is dialect-specific.
    pub bard_modifier: u8,
    /// Remaining server ticks, including negative special durations.
    pub duration_ticks: i32,
    /// Counters or rune bookkeeping supplied by the server.
    pub counters: u32,
    /// Zone-scoped caster identifier, possibly zero.
    pub caster_id: u32,
}

/// How the receiving program applies a buff update to its buff list.
/// Titanium's is read in R20 (e): the dispatch 0x45f088 goes by the action
/// word at +0x1c.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum Applies {
    /// The Mac-era reading, unchanged: a record goes into its slot; a fade
    /// removes its slot when that holds the spell, or every slot holding
    /// the spell when it names no slot.
    Received,
    /// Titanium action 3: the record, empty or not, goes into the named
    /// slot as it stands.
    BySlot,
    /// Titanium action 1: every slot holding the spell, with the record's
    /// type byte, is removed. The slot is not read, so a fade naming spell
    /// -1 removes nothing.
    FadeBySpell,
    /// Any other Titanium action, such as a duration's correction (action
    /// 0): the record is copied over every slot holding the spell with the
    /// record's type byte. The slot is not read, and where no slot holds
    /// the spell nothing changes.
    BySpell,
}

/// One explicit buff-slot notification; casting success is not a buff update.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct BuffUpdate {
    /// Spell ID retained even on a fade, so consumers can remove an unslotted icon.
    pub spell_id: u32,
    /// The affected entity, not necessarily the local player.
    pub entity_id: u32,
    /// Server slot number, preserved without allocating by its value.
    pub slot: u32,
    /// How the receiving program applies it.
    pub applies: Applies,
    /// The record's type byte (byte 0), which a by-spell update must match.
    pub record_type: u8,
    /// Present for a replacement, absent for an explicit fade or empty record.
    pub buff: Option<Buff>,
}

impl BuffUpdate {
    /// Whether the update replaces the exact slot, including with an empty
    /// record (Titanium action 3).
    #[must_use]
    pub fn replaces_slot(&self) -> bool {
        self.applies == Applies::BySlot
    }
}

/// Reads all 25 Titanium admission slots, retaining holes and their indexes.
///
/// # Errors
/// Rejects profiles too short to contain the complete buff table.
pub fn titanium_profile(profile: &[u8]) -> Result<Vec<Option<Buff>>> {
    ensure!(profile.len() >= 5508, "truncated Titanium buff table");
    Ok(profile[5008..5508]
        .as_chunks::<20>()
        .0
        .iter()
        .map(|bytes| record(bytes))
        .collect())
}

/// Decodes a Titanium server buff notification: its action word says how
/// the program applies it ([`Applies`], R20 (e)).
///
/// # Errors
/// Rejects unexpected lengths.
pub fn titanium_update(body: &[u8]) -> Result<BuffUpdate> {
    ensure!(body.len() == 32, "invalid Titanium buff update length");
    let mode = word(body, 28);
    let slot = word(body, 24);
    Ok(BuffUpdate {
        spell_id: word(body, 8),
        entity_id: word(body, 0),
        slot,
        applies: match mode {
            3 => Applies::BySlot,
            1 => Applies::FadeBySpell,
            _ => Applies::BySpell,
        },
        record_type: body[4],
        buff: if mode == 1 {
            None
        } else {
            record(&body[4..24])
        },
    })
}

/// Projects a length-checked 20-byte record; empty spell sentinels are not effects.
fn record(bytes: &[u8]) -> Option<Buff> {
    let spell_id = word(bytes, 4);
    if bytes[0] == 0 || matches!(spell_id, 0 | 0xffff | u32::MAX) {
        return None;
    }
    Some(Buff {
        spell_id,
        caster_level: bytes[1],
        effect_type: bytes[0],
        bard_modifier: bytes[2],
        duration_ticks: i32::from_le_bytes(bytes[8..12].try_into().expect("checked record length")),
        counters: word(bytes, 12),
        caster_id: word(bytes, 16),
    })
}

/// Reads `EQMac`'s 15 admission buff slots from an unpacked profile,
/// retaining holes and their indexes, which are the server's own slots (TAKP
/// `Client::Handle_Connect_OP_ZoneEntry` copies its buffs there in order).
///
/// # Errors
/// Rejects a profile of another size.
pub fn eqmac_profile(profile: &[u8]) -> Result<Vec<Option<Buff>>> {
    ensure!(
        profile.len() == crate::quarm::PROFILE_SIZE,
        "invalid EQMac profile length"
    );
    Ok(profile[EQMAC_PROFILE_BUFFS]
        .as_chunks::<10>()
        .0
        .iter()
        .map(eqmac_record)
        .collect())
}

/// Decodes `EQMac`'s buff notice (TAKP `SpellBuffFade_Struct`, 20 bytes),
/// which its server sends the player alone, about their own buffs. A fade
/// (flag 1) names only the spell, which TAKP's client looks for itself
/// (`Client::MakeBuffFadePacket`), so its slot is [`UNKNOWN_SLOT`] and its
/// entity the 0 the server leaves there. Any other flag corrects a buff's
/// duration and names the player and the server's slot
/// (`Client::SendBuffDurationPacket`).
///
/// # Errors
/// Rejects malformed `EQMac` buff update lengths.
pub fn eqmac_update(body: &[u8]) -> Result<BuffUpdate> {
    ensure!(body.len() == 20, "invalid EQMac buff update length");
    let short = |offset| u16::from_le_bytes([body[offset], body[offset + 1]]);
    let fade = word(body, 16) == 1;
    Ok(BuffUpdate {
        applies: Applies::Received,
        record_type: body[2],
        spell_id: u32::from(short(6)),
        entity_id: u32::from(short(0)),
        slot: if fade {
            UNKNOWN_SLOT
        } else {
            u32::from(short(12))
        },
        buff: if fade {
            None
        } else {
            eqmac_record(body[2..12].try_into()?)
        },
    })
}

/// Projects a ten-byte `EQMac` buff; an empty type or spell is no buff. A
/// permanent buff's duration is 0xFFFF (TAKP `CalcBuffDuration_formula`,
/// formula 50), read signed as -1, a buff with no end. The record names no
/// caster.
fn eqmac_record(bytes: &[u8; 10]) -> Option<Buff> {
    let short = |offset: usize| u16::from_le_bytes([bytes[offset], bytes[offset + 1]]);
    let spell_id = short(4);
    if bytes[0] == 0 || matches!(spell_id, 0 | u16::MAX) {
        return None;
    }
    Some(Buff {
        spell_id: u32::from(spell_id),
        caster_level: bytes[1],
        effect_type: bytes[0],
        bard_modifier: bytes[2],
        duration_ticks: i32::from(i16::from_le_bytes([bytes[6], bytes[7]])),
        counters: u32::from(short(8)),
        caster_id: 0,
    })
}

/// Which window a buff icon message fills: the type byte stock `EQEmu`
/// writes last (`Mob::MakeBuffsPacket` in `zone/spells.cpp`), kept as sent.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum BuffWindow {
    /// 0: the player's own buffs.
    Own,
    /// 5: a targeted player's.
    TargetPlayer,
    /// 7: a targeted NPC's.
    TargetNpc,
    /// Any other type byte, which stock `EQEmu` does not send.
    Other(u8),
}

impl BuffWindow {
    /// The window a type byte names.
    #[must_use]
    pub const fn from_wire(value: u8) -> Self {
        match value {
            0 => Self::Own,
            5 => Self::TargetPlayer,
            7 => Self::TargetNpc,
            other => Self::Other(other),
        }
    }
}

/// One buff icon: what a slot shows.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct BuffIcon {
    /// The slot, in the server's own numbering.
    pub slot: u32,
    /// The spell; None for -1, which empties the slot.
    pub spell_id: Option<u32>,
    /// Ticks left; negative for a buff that does not wear off.
    pub ticks: i32,
    /// Hits left on a buff that counts them.
    pub hits: u32,
    /// The caster's name, when sent.
    pub caster_name: Option<String>,
}

/// A buff icon message (`RoF2`'s `OP_BuffCreate` and `OP_TargetBuffs`):
/// a spawn's buff icons, the whole list or one slot.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct BuffIcons {
    /// The spawn whose buffs these are.
    pub spawn_id: u16,
    /// Which window they fill.
    pub window: BuffWindow,
    /// Whether this is the whole list, replacing every slot, rather than
    /// the slots named.
    pub all: bool,
    /// The server's buff tick timer, in milliseconds, as sent.
    pub tick_timer_ms: i32,
    /// The slots named, in the order sent.
    pub icons: Vec<BuffIcon>,
}

fn word(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(
        bytes[offset..offset + 4]
            .try_into()
            .expect("checked buff length"),
    )
}

/// What the player does about their own effects. Each arrives under one
/// [`Stamp`](crate::stamp::Stamp) in a [`Stamped`](crate::stamp::Stamped)
/// envelope. A cancellation grows stale with age; dropping invisibility
/// never does.
#[derive(Clone, Debug, PartialEq)]
pub enum BuffCommand {
    /// Cancel an explicit beneficial buff, with current provider
    /// classification.
    Cancel(cancel::Request),
    /// Drop the player's invisibility as the client generation's program
    /// does before a cast, a song or an item's click: the steps in order.
    /// It never expires, since the cast that follows needs it done.
    DropInvisibility {
        /// The steps, in the program's order.
        steps: Vec<InvisibilityStep>,
    },
}

impl BuffCommand {
    /// Whether the command grows stale with age.
    #[must_use]
    pub const fn expires(&self) -> bool {
        match self {
            Self::Cancel(_) => true,
            Self::DropInvisibility { .. } => false,
        }
    }

    /// The command's name, without any payload, for diagnostics.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Cancel(_) => "CancelBuff",
            Self::DropInvisibility { .. } => "DropInvisibility",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instrument_projection_preserves_sign_and_dialect_bounds() {
        use crate::GameDialect::{EqMac, Titanium};

        for dialect in [Titanium, EqMac] {
            for modifier in [0, 10] {
                assert_eq!(scale_instrument_effect(dialect, -13, modifier), Some(-13));
            }
        }
        assert_eq!(scale_instrument_effect(Titanium, 13, 11), Some(14));
        assert_eq!(scale_instrument_effect(Titanium, -13, 11), Some(-14));
        assert_eq!(scale_instrument_effect(Titanium, -13, 45), Some(-58));
        assert_eq!(scale_instrument_effect(Titanium, i64::MAX, 45), None);
        for modifier in [1, 9, 46, u32::MAX] {
            assert_eq!(scale_instrument_effect(Titanium, -13, modifier), None);
        }
        assert_eq!(scale_instrument_effect(EqMac, -13, 11), None);
    }

    #[test]
    fn an_invisibility_drop_fades_or_clears_as_the_program_lays_it_out() {
        let fade = eqmac_fade(
            7,
            InvisibilityStep::Fade {
                slot: 3,
                spell_id: 42,
            },
        )
        .unwrap();
        assert_eq!(
            fade,
            [7, 0, 0, 0, 0, 0, 42, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0]
        );
        let clear = eqmac_fade(7, InvisibilityStep::Clear { slot: 3 }).unwrap();
        assert_eq!(
            clear,
            [7, 0, 0, 0, 0, 0, 0xff, 0xff, 0, 0, 0, 0, 3, 0, 0, 0, 1, 0, 0, 0]
        );
        assert!(eqmac_fade(7, InvisibilityStep::State(0)).is_err());
        assert!(eqmac_fade(0, InvisibilityStep::Clear { slot: 3 }).is_err());
    }
    #[test]
    fn action_is_not_a_slot_update_and_melee_does_not_become_a_spell() {
        let mut body = [0; 31];
        body[..2].copy_from_slice(&7u16.to_le_bytes());
        body[2..4].copy_from_slice(&8u16.to_le_bytes());
        body[4..6].copy_from_slice(&60u16.to_le_bytes());
        body[6..10].copy_from_slice(&125u32.to_le_bytes());
        body[27..29].copy_from_slice(&42u16.to_le_bytes());
        body[30] = 4;
        assert!(titanium_spell_effect(&body).unwrap().is_none());
        body[22] = 231;
        let effect = titanium_spell_effect(&body).unwrap().unwrap();
        assert_eq!(
            (effect.target_id, effect.caster_id, effect.caster_level),
            (7, 8, 60)
        );
        assert_eq!(
            (
                effect.spell_id,
                effect.instrument_modifier,
                effect.effect_flag
            ),
            (42, 125, 4)
        );
        assert_eq!(effect.push, None);
        // A spell's push back, the caster's heading and its push up, at 10.
        body[10..14].copy_from_slice(&1.5f32.to_le_bytes());
        body[14..18].copy_from_slice(&128.0f32.to_le_bytes());
        body[18..22].copy_from_slice(&0.25f32.to_le_bytes());
        let push = titanium_spell_effect(&body).unwrap().unwrap().push.unwrap();
        assert_eq!((push.force, push.heading, push.pitch), (1.5, 128.0, 0.25));
        // A value that is not a finite number is no push; the action reads.
        body[10..14].copy_from_slice(&f32::NAN.to_le_bytes());
        let effect = titanium_spell_effect(&body).unwrap().unwrap();
        assert_eq!((effect.spell_id, effect.push), (42, None));
        body[6..10].fill(0);
        let zero = titanium_spell_effect(&body).unwrap().unwrap();
        assert_eq!(zero.instrument_modifier, 0);
        assert_eq!(
            scale_instrument_effect(crate::GameDialect::Titanium, 30, zero.instrument_modifier),
            Some(30)
        );
        assert!(titanium_spell_effect(&body[..30]).is_err());
        assert!(titanium_update(&body).is_err());
    }
    #[test]
    fn profile_holes_signed_duration_and_explicit_fade_are_preserved() {
        let mut profile = vec![0; 5508];
        let start = 5008 + 3 * 20;
        profile[start] = 2;
        profile[start + 1] = 12;
        profile[start + 4..start + 8].copy_from_slice(&42u32.to_le_bytes());
        profile[start + 8..start + 12].copy_from_slice(&(-1i32).to_le_bytes());
        let buffs = titanium_profile(&profile).unwrap();
        assert_eq!(buffs.len(), 25);
        assert_eq!(buffs.iter().flatten().count(), 1);
        let received = buffs[3].as_ref().unwrap();
        assert_eq!(received.duration_ticks, -1);
        assert_eq!(received.bard_modifier, 0);
        assert!(titanium_profile(&profile[..5507]).is_err());
        let mut body = [0; 32];
        body[..4].copy_from_slice(&7u32.to_le_bytes());
        body[4..24].copy_from_slice(&profile[start..start + 20]);
        body[24..28].copy_from_slice(&3u32.to_le_bytes());
        let update = titanium_update(&body).unwrap();
        assert_eq!((update.entity_id, update.slot), (7, 3));
        assert_eq!(update.buff, buffs[3]);
        assert_eq!((update.applies, update.record_type), (Applies::BySpell, 2));
        // The action word says how the program applies it (R20 (e)).
        for (action, applies) in [
            (1, Applies::FadeBySpell),
            (2, Applies::BySpell),
            (3, Applies::BySlot),
            (7, Applies::BySpell),
        ] {
            body[28] = action;
            let update = titanium_update(&body).unwrap();
            assert_eq!(update.applies, applies);
            assert_eq!(update.replaces_slot(), applies == Applies::BySlot);
            assert_eq!(update.buff.is_none(), action == 1);
        }
        assert!(titanium_update(&body[..31]).is_err());
    }

    #[test]
    fn actions_are_a_spells_the_spin_or_another_kind() {
        // Mob::Spin's fixed record, in each generation's length.
        let mut titanium = [0u8; 31];
        titanium[..6].copy_from_slice(&[0x0b, 0x0a, 0x0b, 0x0a, 0xe7, 0x00]);
        titanium[6..8].copy_from_slice(&[0x4d, 0x04]);
        titanium[18..20].copy_from_slice(&[0xd4, 0x43]);
        let mut eqmac = [0u8; 36];
        eqmac[..8].copy_from_slice(&titanium[..8]);
        eqmac[18..20].copy_from_slice(&[0xd4, 0x43]);
        assert_eq!(titanium_action(&titanium).unwrap(), Action::Spin);
        assert_eq!(eqmac_action(&eqmac).unwrap(), Action::Spin);
        // Kind 0 naming a real spawn is not the spin.
        titanium[..2].copy_from_slice(&7u16.to_le_bytes());
        eqmac[2..4].copy_from_slice(&7u16.to_le_bytes());
        assert_eq!(titanium_action(&titanium).unwrap(), Action::Other(0));
        assert_eq!(eqmac_action(&eqmac).unwrap(), Action::Other(0));
        // Any other kind is told by its kind.
        titanium[22] = 8;
        eqmac[24] = 30;
        assert_eq!(titanium_action(&titanium).unwrap(), Action::Other(8));
        assert_eq!(eqmac_action(&eqmac).unwrap(), Action::Other(30));
        // A spell's action.
        titanium[22] = 231;
        eqmac[24] = 231;
        assert!(matches!(
            titanium_action(&titanium).unwrap(),
            Action::Spell(_)
        ));
        assert!(matches!(eqmac_action(&eqmac).unwrap(), Action::Spell(_)));
        assert!(titanium_action(&titanium[..30]).is_err());
        assert!(eqmac_action(&eqmac[..35]).is_err());
    }

    #[test]
    fn a_spell_takes_hold_on_a_kind_231_action_whose_flag_carries_4() {
        let took_hold = |kind: u8, flag: u8| {
            let mut titanium = [0u8; 31];
            titanium[22] = kind;
            titanium[30] = flag;
            let mut eqmac = [0u8; 36];
            eqmac[24] = kind;
            eqmac[33] = flag;
            let held =
                |action: Action| matches!(action, Action::Spell(effect) if effect.took_hold());
            let both = (
                held(titanium_action(&titanium).unwrap()),
                held(eqmac_action(&eqmac).unwrap()),
            );
            assert_eq!(both.0, both.1, "kind {kind} flag {flag:#x}");
            both.0
        };
        assert!(took_hold(231, 4));
        // Other bits besides 4 still say so; without 4 nothing does.
        assert!(took_hold(231, 0x14));
        assert!(took_hold(231, 0xff));
        assert!(!took_hold(231, 0));
        assert!(!took_hold(231, 0x10));
        assert!(!took_hold(231, 0xfb));
        // A flag of 4 on an action of another kind lands nothing.
        assert!(!took_hold(230, 4));
        assert!(!took_hold(0, 4));
    }

    #[test]
    fn eqmacs_action_reads_its_own_layout_and_skips_other_actions() {
        let mut body = [0; 36];
        body[..2].copy_from_slice(&7u16.to_le_bytes());
        body[2..4].copy_from_slice(&8u16.to_le_bytes());
        body[4..6].copy_from_slice(&60u16.to_le_bytes());
        body[8..12].copy_from_slice(&10i32.to_le_bytes());
        body[30..32].copy_from_slice(&42u16.to_le_bytes());
        body[33] = 4;
        assert!(eqmac_spell_effect(&body).unwrap().is_none());
        body[24] = 231;
        assert_eq!(
            eqmac_spell_effect(&body).unwrap(),
            Some(SpellEffect {
                target_id: 7,
                caster_id: 8,
                caster_level: 60,
                instrument_modifier: 10,
                spell_id: 42,
                spell_level: 0,
                effect_flag: 4,
                push: None,
            })
        );
        // TAKP's force, its doubled heading and a pitch, at 12.
        body[12..16].copy_from_slice(&2.0f32.to_le_bytes());
        body[16..20].copy_from_slice(&300.0f32.to_le_bytes());
        let push = eqmac_spell_effect(&body).unwrap().unwrap().push.unwrap();
        assert_eq!((push.force, push.heading, push.pitch), (2.0, 300.0, 0.0));
        assert!(eqmac_spell_effect(&body[..35]).is_err());
        assert!(eqmac_spell_effect(&[0; 37]).is_err());
    }

    /// A ten-byte `EQMac` buff of spell 42: visible with a timer, caster
    /// level 12, these ticks left and three counters.
    fn eqmac_buff(ticks: u16) -> [u8; 10] {
        let mut record = [2, 12, 10, 0, 42, 0, 0, 0, 3, 0];
        record[6..8].copy_from_slice(&ticks.to_le_bytes());
        record
    }

    #[test]
    fn eqmacs_profile_keeps_holes_and_reads_a_permanent_buff_as_endless() {
        let mut profile = vec![0; crate::quarm::PROFILE_SIZE];
        profile[616 + 30..616 + 40].copy_from_slice(&eqmac_buff(0xffff));
        let mut empty = eqmac_buff(5);
        empty[4..6].copy_from_slice(&u16::MAX.to_le_bytes());
        profile[616..626].copy_from_slice(&empty);
        // The bytes past the table are no buff of it.
        profile[766..776].copy_from_slice(&eqmac_buff(5));
        let buffs = eqmac_profile(&profile).unwrap();
        assert_eq!(buffs.len(), 15);
        assert_eq!(buffs.iter().flatten().count(), 1);
        assert_eq!(
            buffs[3],
            Some(Buff {
                spell_id: 42,
                caster_level: 12,
                effect_type: 2,
                bard_modifier: 10,
                duration_ticks: -1,
                counters: 3,
                caster_id: 0,
            })
        );
        assert!(eqmac_profile(&profile[1..]).is_err());
    }

    #[test]
    fn an_eqmac_fade_names_only_its_spell_and_a_correction_its_slot() {
        // A fade: the type, the spell and the flag; no entity or slot.
        let mut body = [0; 20];
        body[2] = 2;
        body[6..8].copy_from_slice(&42u16.to_le_bytes());
        body[16] = 1;
        assert_eq!(
            eqmac_update(&body).unwrap(),
            BuffUpdate {
                applies: Applies::Received,
                record_type: 2,
                spell_id: 42,
                entity_id: 0,
                slot: UNKNOWN_SLOT,
                buff: None,
            }
        );
        // A correction names the player, the server's slot and the buff.
        body[..2].copy_from_slice(&7u16.to_le_bytes());
        body[2..12].copy_from_slice(&eqmac_buff(30));
        body[12..14].copy_from_slice(&3u16.to_le_bytes());
        body[16] = 0;
        let update = eqmac_update(&body).unwrap();
        assert_eq!((update.entity_id, update.slot), (7, 3));
        assert_eq!(update.buff.map(|buff| buff.duration_ticks), Some(30));
        assert!(eqmac_update(&body[..19]).is_err());
        assert!(eqmac_update(&[0; 21]).is_err());
    }
}
