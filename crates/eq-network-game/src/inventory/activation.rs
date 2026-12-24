//! Click-cast metadata from Titanium's serialized item definition.
use crate::{
    command::EncodedCommand,
    refusal::Refused,
    spells::{BELT_CAST_SLOT, ITEM_CAST_SLOT},
};
use anyhow::{Context, Result};
use serde::Serialize;

/// Titanium `OP_CastSpell`, which also casts an item's click effect.
pub const CAST_OPCODE: u16 = 0x304b;

/// Refuses an item use in the Titanium program's own line unless the
/// condition holds, where its cast start says one (0x411f3d's item path,
/// read R49-34 e 8): this library's words, for an installation that lacks
/// the line, and the line (`eqstr_us.txt`).
fn program_line(condition: bool, words: &str, string_id: u32) -> Result<(), Refused> {
    if condition {
        Ok(())
    } else {
        Err(Refused::because(words).officially(string_id))
    }
}

/// The program's line for a level below the item's (colour 0xd).
pub const ITEM_LEVEL_LINE: u32 = 0x88;
/// Its line for a worn-only effect (type 4) on an item not worn.
pub const ITEM_NOT_WORN_LINE: u32 = 0xb3;
/// Its line for an item with no charges left (colour 0x111).
pub const ITEM_NO_CHARGES_LINE: u32 = 0xb6;

/// One explicit item-use intent, bound to the selected inventory. Its stamp
/// names the zone admission and when it was made; stalls and reconnects do
/// not replay requests.
#[derive(Clone, Debug, PartialEq)]
pub struct ItemUse {
    /// Caller-generated correlation ID, unique within an admission.
    pub request_id: u64,
    /// Inventory revision at selection time.
    pub revision: u64,
    /// Occupied equipment or main inventory slot.
    pub slot: super::InventorySlot,
    /// The cast's target: the player, a known zone spawn, or 0 with none,
    /// as the Titanium program sends it (0x413605, read R48b a). The host
    /// refuses an effect that needs a target from its spell data; on TAKP
    /// and Quarm the session refuses 0.
    pub target_id: u16,
    /// The host's word, from its installed spell data, on whether the
    /// item's spell is the player's class's: the class's level for it
    /// (spells fields 104-119) is neither 0 nor 255, read R49-21b's song
    /// test; `None` without an installed record. It only decides, for a
    /// song the session is already keeping from this click, between
    /// sending the stop and ending it here, and whether a Bard is singing
    /// it; it never starts a song, names a spell, or sends a stop with no
    /// song (6.542).
    pub installed_class_spell: Option<bool>,
}

/// Effect activation category; unknown values retain their original byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum ClickKind {
    /// Ordinary click effect (1).
    Click,
    /// Consumes a charge or item when activated (3).
    Expendable,
    /// Requires the item to be equipped (4).
    Equipped,
    /// Alternate click category (5); eligibility still needs server validation.
    Click2,
    /// A category without implemented click semantics.
    Unknown(u8),
}

impl ClickKind {
    /// The category an item effect's type number names.
    pub(super) const fn of(value: u8) -> Self {
        match value {
            1 => Self::Click,
            3 => Self::Expendable,
            4 => Self::Equipped,
            5 => Self::Click2,
            value => Self::Unknown(value),
        }
    }
}

/// Static effect metadata, separate from the item's remaining instance charges.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ClickEffect {
    /// Spell ID supplied by the item definition.
    pub spell_id: u32,
    /// Activation category, including unknown categories.
    pub kind: ClickKind,
    /// `Click.Level2`, checked by `EQEmu`'s cast request handler.
    pub required_level: u8,
    /// Original `Click.Level` field, retained independently.
    pub effect_level: u8,
    /// Serialized base cast time in milliseconds.
    pub cast_time_ms: u32,
    /// Serialized reuse duration in seconds.
    pub recast_delay_seconds: u32,
    /// Reuse group word. Signed decimal values retain their original bits.
    pub recast_type: u32,
}

/// Activation data from an inventory instance, without predicting use or cooldown expiry.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ItemActivation {
    /// Static maximum charges, preserving negative unlimited-charge sentinels.
    pub maximum_charges: i32,
    /// None when the effect ID is a known absent-spell sentinel.
    pub effect: Option<ClickEffect>,
    /// Raw instance recast timestamp. No local clock conversion is assumed.
    pub recast_timestamp: u32,
}

impl ItemActivation {
    /// Field positions follow Titanium `SerializeItem`, not another client's item layout.
    pub(super) fn decode(fields: &[&str], recast_timestamp: &str) -> Result<Self> {
        let number = |index: usize| -> Result<u32> {
            fields
                .get(index)
                .context("truncated click metadata")?
                .parse()
                .context("invalid click metadata")
        };
        let id = fields
            .get(134)
            .context("missing click spell")?
            .parse::<i64>()
            .context("invalid click spell")?;
        let effect = if matches!(id, -1 | 0 | 0xffff | 0xffff_ffff) {
            None
        } else {
            let group = fields.get(120).context("truncated click metadata")?;
            Some(ClickEffect {
                spell_id: u32::try_from(id).context("click spell ID out of range")?,
                kind: ClickKind::of(u8::try_from(number(135)?)?),
                required_level: u8::try_from(number(136)?)?,
                effect_level: u8::try_from(number(137)?)?,
                cast_time_ms: number(60)?,
                recast_delay_seconds: number(119)?,
                // Titanium stores the whole word, including negative groups.
                // Preserve both decimal spellings without turning -1 into group zero.
                recast_type: group
                    .parse::<u32>()
                    .or_else(|_| group.parse::<i32>().map(i32::cast_unsigned))
                    .context("invalid click metadata")?,
            })
        };
        Ok(Self {
            maximum_charges: fields
                .get(55)
                .context("missing maximum charges")?
                .parse()
                .context("invalid maximum charges")?,
            effect,
            recast_timestamp: recast_timestamp
                .parse()
                .context("invalid item recast timestamp")?,
        })
    }
}

impl super::Inventory {
    /// The cast time of the click effect of the item in this slot, if it has
    /// one.
    #[must_use]
    pub fn click_cast_time_ms(&self, slot: super::InventorySlot) -> Option<u32> {
        Some(
            self.items
                .get(&slot)?
                .activation
                .effect
                .as_ref()?
                .cast_time_ms,
        )
    }

    /// Validates an admitted item-use intent before encoding its current effect,
    /// returning the effect's spell and the cast packet. The zone session has
    /// already refused a request for an earlier admission or made too long ago.
    /// `target_available` must come from the controller's current zone spawn
    /// state; it is true for a request with no target (0).
    ///
    /// # Errors
    /// Rejects unavailable targets and invalid inventory, in the words
    /// [`Self::check_item_use`] refuses them with.
    pub fn prepare_item_cast(
        &self,
        request: &ItemUse,
        level: u8,
        target_available: bool,
    ) -> Result<(u32, EncodedCommand)> {
        let spell_id = self
            .check_item_use(request, level, target_available)
            .map_err(|refused| refused.to_error())?;
        Ok((
            spell_id,
            titanium_item_cast(spell_id, request.slot, request.target_id)?,
        ))
    }

    /// Checks an admitted item-use intent against the current inventory, as
    /// [`Self::prepare_item_cast`] does, and returns the effect's spell.
    ///
    /// # Errors
    /// Refuses unavailable targets and invalid inventory; where the
    /// Titanium program says a line of its own, the refusal names it.
    pub fn check_item_use(
        &self,
        request: &ItemUse,
        level: u8,
        target_available: bool,
    ) -> Result<u32, Refused> {
        Refused::unless(target_available, "Item-use target is unavailable")?;
        self.check_item_cast(request.revision, request.slot, level)
    }

    /// Builds a Titanium item cast from the current instance, without consuming charges.
    /// The session controller must additionally validate admission, age, target and cast state.
    ///
    /// # Errors
    /// Rejects stale state, unsupported slots/categories, insufficient level or depleted charges.
    pub fn item_cast_packet(
        &self,
        revision: u64,
        slot: super::InventorySlot,
        level: u8,
        target_id: u16,
    ) -> Result<[u8; 20]> {
        let spell_id = self
            .check_item_cast(revision, slot, level)
            .map_err(|refused| refused.to_error())?;
        titanium_item_cast_body(ITEM_CAST_SLOT, spell_id, slot, target_id)
    }

    /// Checks casting an item's click effect from the current instance, and
    /// returns the effect's spell.
    ///
    /// # Errors
    /// Refuses stale state, unsupported slots/categories, insufficient level or depleted charges.
    pub fn check_item_cast(
        &self,
        revision: u64,
        slot: super::InventorySlot,
        level: u8,
    ) -> Result<u32, Refused> {
        Refused::unless(
            self.received && !self.stale(),
            "Wait for current inventory contents",
        )?;
        Refused::unless(
            revision == self.revision,
            "Inventory changed; select the item again",
        )?;
        // Titanium's AllowClickCastFromBag is false; bank and cursor are not ordinary click slots.
        Refused::unless(
            (0..=29).contains(&slot.0),
            "Place the item in equipment or a main inventory slot",
        )?;
        Refused::unless(
            !self.bandage_stock_uncertain(slot),
            "Wait for current stock in the affected bandage slot",
        )?;
        let item = self.usable(slot)?.ok_or("The item slot is empty")?;
        let effect = item
            .activation
            .effect
            .as_ref()
            .ok_or("The item has no click effect")?;
        Refused::unless(
            !matches!(effect.spell_id, 0 | 0xffff | u32::MAX),
            "Invalid item spell ID",
        )?;
        Refused::unless(
            !matches!(effect.kind, ClickKind::Unknown(_)),
            "Unsupported item click category",
        )?;
        // The program's item path in its order: the level, then a worn-only
        // effect not worn (read R49-34 e 8).
        program_line(
            level >= effect.required_level,
            "Level is too low for this item effect",
            ITEM_LEVEL_LINE,
        )?;
        program_line(
            effect.kind != ClickKind::Equipped || slot.0 <= 21,
            "Equip this item before using it",
            ITEM_NOT_WORN_LINE,
        )?;
        Refused::unless(item.charges >= -1, "Unknown item charge state")?;
        Refused::unless(item.stack_count != Some(0), "The item stack is empty")?;
        program_line(
            item.activation.maximum_charges <= 0 || item.charges != 0,
            "The item has no charges remaining",
            ITEM_NO_CHARGES_LINE,
        )?;
        program_line(
            effect.kind != ClickKind::Expendable || item.stack_count.is_some() || item.charges != 0,
            "The expendable item has no charges remaining",
            ITEM_NO_CHARGES_LINE,
        )?;
        Ok(effect.spell_id)
    }
}

/// The body of Titanium's `OP_CastSpell` for an item's click effect: the
/// casting slot (10 for a click, 11 from the potion belt), the spell, the
/// item's slot and the target, 0 with none.
fn titanium_item_cast_body(
    cast_slot: u16,
    spell_id: u32,
    slot: super::InventorySlot,
    target_id: u16,
) -> Result<[u8; 20]> {
    let mut body = [0; 20];
    for (bytes, value) in body.as_chunks_mut::<4>().0.iter_mut().zip([
        u32::from(cast_slot),
        spell_id,
        u32::try_from(slot.0)?,
        u32::from(target_id),
        0,
    ]) {
        bytes.copy_from_slice(&value.to_le_bytes());
    }
    Ok(body)
}

/// Titanium's `OP_CastSpell` casting an item's click effect, already checked.
///
/// # Errors
/// Rejects a slot the packet cannot carry.
pub fn titanium_item_cast(
    spell_id: u32,
    slot: super::InventorySlot,
    target_id: u16,
) -> Result<EncodedCommand> {
    Ok(EncodedCommand {
        opcode: CAST_OPCODE,
        body: titanium_item_cast_body(ITEM_CAST_SLOT, spell_id, slot, target_id)?.to_vec(),
    })
}

/// Titanium's `OP_CastSpell` casting the click effect of an item used from
/// the potion belt (casting slot 11), already checked as an item click is.
///
/// # Errors
/// Rejects a slot the packet cannot carry.
pub fn titanium_belt_cast(
    spell_id: u32,
    slot: super::InventorySlot,
    target_id: u16,
) -> Result<EncodedCommand> {
    Ok(EncodedCommand {
        opcode: CAST_OPCODE,
        body: titanium_item_cast_body(BELT_CAST_SLOT, spell_id, slot, target_id)?.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentinels_unknown_categories_and_instance_recast_are_preserved() {
        let mut fields = vec!["0"; 159];
        for sentinel in ["-1", "0", "65535", "4294967295"] {
            fields[134] = sentinel;
            let value = ItemActivation::decode(&fields, "123456").unwrap();
            assert!(value.effect.is_none());
            assert_eq!(value.recast_timestamp, 123_456);
        }
        fields[134] = "73";
        for (wire, expected) in [
            ("1", ClickKind::Click),
            ("3", ClickKind::Expendable),
            ("4", ClickKind::Equipped),
            ("5", ClickKind::Click2),
            ("253", ClickKind::Unknown(253)),
        ] {
            fields[135] = wire;
            assert_eq!(
                ItemActivation::decode(&fields, "0")
                    .unwrap()
                    .effect
                    .unwrap()
                    .kind,
                expected
            );
        }
        fields[135] = "256";
        assert!(ItemActivation::decode(&fields, "0").is_err());
        fields[135] = "1";
        for invalid in ["-2", "4294967296", "bad"] {
            fields[134] = invalid;
            assert!(ItemActivation::decode(&fields, "0").is_err());
        }
        fields[134] = "73";
        assert!(ItemActivation::decode(&fields[..134], "0").is_err());
        assert!(ItemActivation::decode(&fields, "-1").is_err());
    }

    #[test]
    fn a_belt_cast_names_slot_11_and_the_chosen_inventory_slot() {
        // `OP_CastSpell`: slot, spell, inventory slot, target, then 0
        // (6.568; slot 11 inferred until read R49-45 c).
        let packet = titanium_belt_cast(1234, super::super::InventorySlot(23), 7).unwrap();
        assert_eq!(packet.opcode, CAST_OPCODE);
        let words: Vec<u32> = packet
            .body
            .as_chunks::<4>()
            .0
            .iter()
            .map(|bytes| u32::from_le_bytes(*bytes))
            .collect();
        assert_eq!(words, [11, 1234, 23, 7, 0]);
        let click = titanium_item_cast(1234, super::super::InventorySlot(23), 7).unwrap();
        assert_eq!(click.body[4..], packet.body[4..]);
        assert_eq!(click.body[..4], 10u32.to_le_bytes());
        assert!(titanium_belt_cast(1, super::super::InventorySlot(-1), 0).is_err());
    }
}
