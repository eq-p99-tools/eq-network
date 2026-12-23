//! What a worn item shows on whoever wears it, from its Titanium record.
use super::{Inventory, InventorySlot};
use crate::appearance::{tint, SpawnStates, TextureSlot, WearChange};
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

/// The items in the hands that are no weapon whatever damage they do: arrows
/// and these three (program read of 0x48083a).
const NO_WEAPONS: [u8; 4] = [27, 28, 43, 44];

/// The items that put an instrument in a hand (program read of 0x48083a).
const INSTRUMENTS: std::ops::RangeInclusive<u8> = 23..=26;

/// The field of a Titanium item with a weapon's number for its holder's clips
/// (program read: it fills the +0x2a4 that 0x480bfb tells of). `EQEmu` writes
/// a fixed 0 there, and all the weapons recorded on P99 have 0.
const CLIPS_FIELD: usize = 123;

/// What an item is as a weapon in the hand.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct HeldWeapon {
    /// Whether it, or an augment in it, does damage.
    pub strikes: bool,
    /// Its own number for the clips its holder moves with.
    pub clips: i32,
}

impl HeldWeapon {
    /// Reads the damage and clips from a Titanium item's fields.
    ///
    /// # Errors
    /// Rejects fields that are missing or no numbers.
    pub(super) fn titanium(fields: &[&str]) -> Result<Self> {
        let number = |index| -> Result<i32> {
            match crate::items::field(fields, index)? {
                // As the program reads it.
                "" => Ok(0),
                text => text.parse().context("invalid item weapon number"),
            }
        };
        Ok(Self {
            strikes: number(50)? != 0,
            clips: number(CLIPS_FIELD)?,
        })
    }
}

/// How the items in both hands have the player stand and move.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HandStance {
    /// Which of [`Self::STATES`] they are in.
    pub states: SpawnStates,
    /// The clips the main hand's weapon asks for; -1 without a weapon there.
    pub clips: i32,
}

impl HandStance {
    /// What the hands decide of a player's states, in the order the Titanium
    /// program tells of them.
    pub const STATES: [SpawnStates; 3] = [
        SpawnStates::INSTRUMENT,
        SpawnStates::PRIMARY_WEAPON,
        SpawnStates::SECONDARY_WEAPON,
    ];

    /// The clips of a hand without a weapon.
    pub const NO_CLIPS: i32 = -1;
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
    /// How the items in the hands have the player stand, as the Titanium
    /// program works it out (program read of 0x48083a). None while what is
    /// held is not known: before the inventory arrives, while it needs
    /// refreshing, and for an item whose record does not say.
    #[must_use]
    pub fn titanium_stance(&self) -> Option<HandStance> {
        if !self.received() || self.stale() {
            return None;
        }
        let mut stance = HandStance {
            states: SpawnStates::default(),
            clips: HandStance::NO_CLIPS,
        };
        for (slot, armed) in [
            (InventorySlot(13), SpawnStates::PRIMARY_WEAPON),
            (InventorySlot(14), SpawnStates::SECONDARY_WEAPON),
        ] {
            let Some(item) = self.items().get(&slot) else {
                continue;
            };
            let weapon = item.rules.titanium_weapon?;
            if INSTRUMENTS.contains(&item.rules.item_type) {
                stance.states = stance.states.with(SpawnStates::INSTRUMENT);
            }
            if weapon.strikes && !NO_WEAPONS.contains(&item.rules.item_type) {
                stance.states = stance.states.with(armed);
                if armed == SpawnStates::PRIMARY_WEAPON {
                    stance.clips = weapon.clips;
                }
            }
        }
        Some(stance)
    }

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

    /// A held item of this type and damage, with these clips, and an augment
    /// of this damage where one is given.
    fn weapon(slot: i32, [kind, damage, clips]: [&str; 3], augment: Option<&str>) -> InventoryItem {
        let with = |slot, kind, damage, depth, children: &[(usize, String)]| {
            let plain = super::super::tests::wire(slot, 42, 0, false, depth, children);
            let quote = format!("{}\"", "\\".repeat(depth));
            let (head, rest) = plain.split_once(&quote).unwrap();
            let (fields, tail) = rest.split_once(&quote).unwrap();
            let mut fields: Vec<_> = fields.split('|').collect();
            fields[50] = damage;
            fields[56] = kind;
            fields[CLIPS_FIELD] = clips;
            let fields = fields.join("|");
            format!("{head}{quote}{fields}{quote}{tail}")
        };
        let children: Vec<_> = augment
            .map(|damage| (0, with(0, "54", damage, 1, &[])))
            .into_iter()
            .collect();
        titanium::parse(with(slot, kind, damage, 0, &children).as_bytes())
            .unwrap()
            .remove(0)
    }

    #[test]
    fn the_hands_say_how_the_player_stands() {
        const NONE: i32 = HandStance::NO_CLIPS;
        let main = |item, augment| weapon(13, item, augment);
        let off = |item| weapon(14, item, None);
        let sword = ["0", "9", "3"];
        for (worn, states, clips) in [
            (vec![], 0, NONE),
            (vec![main(sword, None)], 64, 3),
            (vec![off(sword)], 128, NONE),
            (vec![main(sword, None), off(["0", "4", "2"])], 192, 3),
            // Without damage it is no weapon, unless an augment does some.
            (vec![main(["0", "0", "3"], None)], 0, NONE),
            (vec![main(["0", "0", "3"], Some("0"))], 0, NONE),
            (vec![main(["0", "0", "3"], Some("2"))], 64, 3),
            // Nor are arrows and the like, whatever they do.
            (vec![main(["27", "9", "3"], None)], 0, NONE),
            (vec![main(["28", "9", "3"], None)], 0, NONE),
            (vec![main(["43", "9", "3"], None)], 0, NONE),
            (vec![main(["44", "9", "3"], None)], 0, NONE),
            (vec![main(["45", "9", "3"], None)], 64, 3),
            (vec![main(["0", "9", ""], None)], 64, 0),
            // An instrument in either hand is one, and may strike too.
            (vec![off(["23", "0", "3"])], 16, NONE),
            (vec![main(["26", "9", "3"], None)], 80, 3),
        ] {
            let what = format!("{worn:?}");
            assert_eq!(
                wearing(worn).titanium_stance(),
                Some(HandStance {
                    states: SpawnStates::from_bits(states),
                    clips
                }),
                "{what}"
            );
        }
    }

    #[test]
    fn a_stance_is_unknown_without_an_inventory_and_with_an_unread_weapon() {
        assert_eq!(Inventory::default().titanium_stance(), None);
        let mut inventory = wearing(vec![weapon(13, ["0", "9", "three"], None)]);
        assert_eq!(inventory.titanium_stance(), None);
        inventory.apply(InventoryUpdate::Remove(InventorySlot(13)));
        assert!(inventory.titanium_stance().is_some());
        inventory.apply(InventoryUpdate::Invalidated);
        assert_eq!(inventory.titanium_stance(), None);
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
