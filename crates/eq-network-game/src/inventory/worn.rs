//! What a worn item shows on whoever wears it, from its Titanium record.
use super::{Inventory, InventorySlot};
use crate::appearance::{tint, TextureSlot, WearChange};
use crate::read::{each, word};
use anyhow::{ensure, Context, Result};
use serde::Serialize;
use std::num::NonZeroU16;

/// The lowest model number that dresses a head: a helm with one shows that
/// model instead of a material.
const HEAD_MODELS: u16 = 240;

/// What one texture slot of the player shows for the item worn there; the
/// default is a slot with nothing in it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct WornLook {
    /// The armor's material, or the number of the item's model, as in
    /// [`Appearance::materials`](crate::appearance::Appearance::materials).
    pub material: u16,
    /// The color: use flag, red, green and blue, from the highest byte
    /// down.
    pub color: u32,
}

impl WornLook {
    /// The change of a spawn's look this makes in one slot.
    #[must_use]
    pub fn on(self, spawn_id: u16, slot: TextureSlot) -> WearChange {
        WearChange {
            spawn_id,
            slot,
            material: self.material.into(),
            tint: tint(self.color.to_le_bytes()),
        }
    }

    /// Reads the material and color from a Titanium item's fields.
    /// `SerializeItem` writes `Color` right before the classes and
    /// `Material` right after the item type.
    ///
    /// # Errors
    /// Rejects fields that are missing or no numbers.
    pub(super) fn titanium(fields: &[&str]) -> Result<Self> {
        // `EQEmu` prints the color through a signed 32-bit conversion.
        let color: i64 = crate::items::field(fields, 51)?
            .parse()
            .context("invalid item color")?;
        let material: i64 = crate::items::field(fields, 57)?
            .parse()
            .context("invalid item material")?;
        Ok(Self {
            material: u16::try_from(material).context("invalid item material")?,
            color: u32::try_from(color)
                .ok()
                .or_else(|| i32::try_from(color).ok().map(i32::cast_unsigned))
                .context("invalid item color")?,
        })
    }
}

/// The color the player dyed each [`TextureSlot`]'s armor, in
/// [`WornLook::color`]'s form; zero where it keeps the item's own.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Dyes([u32; TextureSlot::ALL.len()]);

impl Dyes {
    /// The dyes as the player's profile keeps them.
    #[must_use]
    pub const fn new(colors: [u32; TextureSlot::ALL.len()]) -> Self {
        Self(colors)
    }

    /// Reads the dyes from a Titanium profile (`PlayerProfile_Struct`'s
    /// `item_tint`).
    ///
    /// # Errors
    /// Rejects a profile of another length.
    pub fn titanium_profile(profile: &[u8]) -> Result<Self> {
        ensure!(profile.len() == 19_592, "invalid player profile length");
        Ok(Self(each(|slot| word(profile, 268 + slot * 4))?))
    }

    fn on(self, slot: TextureSlot) -> Option<u32> {
        self.0
            .get(slot.index())
            .copied()
            .filter(|color| *color != 0)
    }
}

impl InventorySlot {
    /// The worn slots whose item shows ([`TextureSlot::of_worn`]).
    pub const SHOWN: [Self; 10] = [
        Self(2),
        Self(7),
        Self(9),
        Self(10),
        Self(12),
        Self(13),
        Self(14),
        Self(17),
        Self(18),
        Self(19),
    ];
}

impl TextureSlot {
    /// The texture slot an item worn in this inventory slot shows on, as the
    /// Titanium program maps them (program read of 0x464afb); None for a
    /// slot that does not show. Both wrists show on one.
    #[must_use]
    pub const fn of_worn(slot: InventorySlot) -> Option<Self> {
        Some(match slot.0 {
            2 => Self::Head,
            7 => Self::Arms,
            9 | 10 => Self::Wrist,
            12 => Self::Hands,
            13 => Self::Primary,
            14 => Self::Secondary,
            17 => Self::Chest,
            18 => Self::Legs,
            19 => Self::Feet,
            _ => return None,
        })
    }
}

impl Inventory {
    /// What the item in a worn slot shows, as the Titanium program works it
    /// out (program read of 0x43dd14): an armor's material, a helm's or held
    /// item's model, and the item's color or, on what shows a material or a
    /// model, the player's dye. A held item shows no color. None for a slot that does not show, and
    /// while what is worn is not known: before the inventory arrives, while
    /// it needs refreshing, and for an item whose record names no look.
    #[must_use]
    pub fn titanium_worn(
        &self,
        slot: InventorySlot,
        dyes: &Dyes,
    ) -> Option<(TextureSlot, WornLook)> {
        let shows = TextureSlot::of_worn(slot)?;
        if !self.received() || self.stale() {
            return None;
        }
        let Some(item) = self.items().get(&slot) else {
            return Some((shows, WornLook::default()));
        };
        let own = item.rules.titanium_worn?;
        let model = item.details.base_held_model.map_or(0, NonZeroU16::get);
        if shows.held() {
            // Without a model it shows nothing. The client tells of no color
            // either (103 wear changes of its own, recorded on P99 and
            // `EQEmu`).
            return Some((
                shows,
                WornLook {
                    material: model,
                    color: 0,
                },
            ));
        }
        let modeled = model >= HEAD_MODELS;
        Some((
            shows,
            WornLook {
                material: if modeled && matches!(shows, TextureSlot::Head) {
                    model
                } else {
                    own.material
                },
                color: dyes
                    .on(shows)
                    .filter(|_| modeled || own.material != 0)
                    .unwrap_or(own.color),
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{titanium, InventoryItem, InventoryUpdate};
    use super::*;

    const RED: u32 = 0xffc8_1020;

    /// An item as the server writes it: its model, color and material.
    fn item(slot: i32, [model, color, material]: [&str; 3]) -> InventoryItem {
        let plain = super::super::tests::wire(slot, 42, 0, false, 0, &[]);
        let (head, rest) = plain.split_once('"').unwrap();
        let (fields, tail) = rest.split_once('"').unwrap();
        let mut fields: Vec<_> = fields.split('|').collect();
        fields[3] = model;
        fields[51] = color;
        fields[57] = material;
        let text = format!("{head}\"{}\"{tail}", fields.join("|"));
        titanium::parse(text.as_bytes()).unwrap().remove(0)
    }

    fn wearing(items: Vec<InventoryItem>) -> Inventory {
        let mut inventory = Inventory::default();
        inventory.apply(InventoryUpdate::Snapshot(items));
        inventory
    }

    fn shows(item: InventoryItem, dyes: &Dyes) -> Option<(TextureSlot, u16, u32)> {
        let slot = item.slot;
        wearing(vec![item])
            .titanium_worn(slot, dyes)
            .map(|(slot, look)| (slot, look.material, look.color))
    }

    #[test]
    fn a_worn_item_shows_its_material_or_model_and_its_color() {
        let plain = Dyes::default();
        // The server prints a color with its top bit set as a negative one.
        let signed = RED.cast_signed().to_string();
        for color in [RED.to_string(), signed] {
            assert_eq!(
                shows(item(17, ["IT63", &color, "2"]), &plain),
                Some((TextureSlot::Chest, 2, RED))
            );
        }
        // Held items show their model; so does a helm that has one of its
        // own, which others' armor does not.
        for (slot, model, expected) in [
            (13, "IT10", (TextureSlot::Primary, 10, 0)),
            (14, "IT200", (TextureSlot::Secondary, 200, 0)),
            (13, "BAG", (TextureSlot::Primary, 0, 0)),
            (2, "IT239", (TextureSlot::Head, 3, 0)),
            (2, "IT240", (TextureSlot::Head, 240, 0)),
            (12, "IT240", (TextureSlot::Hands, 3, 0)),
        ] {
            assert_eq!(
                shows(item(slot, [model, "0", "3"]), &plain),
                Some(expected),
                "{slot} {model}"
            );
        }
        // Color and material that are no numbers say nothing.
        assert_eq!(shows(item(17, ["IT63", "red", "2"]), &plain), None);
        assert_eq!(shows(item(17, ["IT63", "0", "-1"]), &plain), None);
    }

    #[test]
    fn a_dye_colors_armor_that_shows_and_a_held_item_has_no_color() {
        let mut profile = vec![0; 19_592];
        for slot in TextureSlot::ALL {
            let at = 268 + slot.index() * 4;
            profile[at..at + 4].copy_from_slice(&[u8::try_from(slot.index()).unwrap(), 2, 3, 255]);
        }
        let dyes = Dyes::titanium_profile(&profile).unwrap();
        assert!(Dyes::titanium_profile(&profile[1..]).is_err());
        let color = |slot, model, material| {
            shows(item(slot, [model, "7", material]), &dyes).map(|(_, _, color)| color)
        };
        assert_eq!(color(17, "IT63", "2"), Some(0xff03_0201));
        assert_eq!(color(10, "IT63", "1"), Some(0xff03_0203));
        assert_eq!(color(17, "IT63", "0"), Some(7));
        assert_eq!(color(2, "IT240", "0"), Some(0xff03_0200));
        assert_eq!(color(13, "IT10", "2"), Some(0));
        // An undyed slot keeps the item's own.
        assert_eq!(
            shows(item(17, ["IT63", "7", "2"]), &Dyes::default()),
            Some((TextureSlot::Chest, 2, 7))
        );
    }

    #[test]
    fn a_worn_slot_shows_nothing_when_empty_and_is_unknown_without_an_inventory() {
        let dyes = Dyes::default();
        let chest = InventorySlot(17);
        assert_eq!(Inventory::default().titanium_worn(chest, &dyes), None);
        let mut inventory = wearing(Vec::new());
        assert_eq!(
            inventory.titanium_worn(chest, &dyes),
            Some((TextureSlot::Chest, WornLook::default()))
        );
        inventory.apply(InventoryUpdate::Invalidated);
        assert_eq!(inventory.titanium_worn(chest, &dyes), None);
    }

    #[test]
    fn the_shown_slots_are_those_of_a_texture_slot() {
        let shown: Vec<_> = (-1..=30)
            .map(InventorySlot)
            .filter(|slot| TextureSlot::of_worn(*slot).is_some())
            .collect();
        assert_eq!(shown, InventorySlot::SHOWN);
    }
}
