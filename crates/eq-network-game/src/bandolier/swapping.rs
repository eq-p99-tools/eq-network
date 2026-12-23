//! What stock `EQEmu` does to the inventory when the player swaps to a
//! bandolier set (6.566): `Client::SetBandolier` and
//! `Client::MoveItemToInventory` (`zone/inventory.cpp`), which make up to
//! eight moves and tell the client none of them. [`swap`] works out every
//! move on a copy of the session's inventory, or refuses when any would
//! need what the session does not know; it is the session's whole
//! projection, never the server's word.
//!
//! The Titanium program makes the same moves in its own inventory before it
//! sends the swap (0x4bf5ba, 0x4b8165), and looks for items and room in the
//! same order: the cursor last, one unit of a range or ammo stack. It tests
//! nothing else but that the player can still wear the items. That test is
//! left out here: a set only ever names what was worn in its places, and
//! `EQEmu` makes no such test, so an answer that differed from the
//! program's would leave the two inventories apart.
use super::{BandolierSet, SET_ITEMS, WEAPON_SLOTS};
use crate::inventory::{Inventory, InventoryItem, InventorySlot};
use std::collections::BTreeMap;

/// Titanium's carried pack slots, then the cursor, in the order `EQEmu` looks
/// through them (`GENERAL_BEGIN` to `slotCursor`), each one's bag contents
/// straight after it.
const PLACES: std::ops::RangeInclusive<i32> = 22..=30;
/// The worn slots, in the order `HasItem` looks through them.
const WORN: std::ops::RangeInclusive<i32> = 0..=21;
/// The set's range and ammo places, whose stack gives up one unit.
const SPLIT_PLACES: [usize; 2] = [2, 3];
/// `ItemClassBag`.
const BAG_CLASS: u8 = 1;
/// `BagTypeQuiver`, which takes only arrows.
const QUIVER: u8 = 2;
/// `BagTypeBandolier`, which takes only small throwing items.
const THROWING_BAG: u8 = 8;
/// `ItemTypeArrow`.
const ARROW: u8 = 27;
/// `ItemTypeSmallThrowing`.
const SMALL_THROWING: u8 = 19;

/// The whole inventory after the swap to `set`, as stock `EQEmu` leaves
/// it, for an [`crate::inventory::InventoryUpdate::Prediction`].
///
/// It starts from the inventory as shown. A move still in flight that the
/// server then refuses would send the swap's own moves elsewhere, so the
/// caller first asks [`Inventory::moves_settled`], or knows that what is in
/// flight can't be refused, as an earlier swap's moves can't.
///
/// `HasItem` also matches an augment socketed in an item, and then the
/// weapon slot stays as it is. A set naming an id socketed in any worn or
/// carried item is refused (6.570 G3), and so is a pack item that is not a
/// bag but has room or contents, whose record is not what `EQEmu` holds.
///
/// # Errors
/// Refuses, in words for the player, an inventory that is not known
/// exactly, any item the rules would read whose record lacks what they read,
/// and a swap that finds no room for what it takes off, as the program does
/// ([`NO_ROOM`]). `EQEmu` would queue that item behind the cursor's.
pub fn swap(set: &BandolierSet, inventory: &Inventory) -> Result<Vec<InventoryItem>, &'static str> {
    if !inventory.projected_cursor_known() {
        return Err(WAIT);
    }
    let mut items: BTreeMap<i32, InventoryItem> = inventory
        .items()
        .iter()
        .filter(|(slot, _)| moves(**slot))
        .map(|(slot, item)| (slot.0, item.clone()))
        .collect();
    if items.values().any(|item| {
        item.augments.iter().flatten().any(|augment| {
            set.items
                .iter()
                .flatten()
                .any(|named| named.item_id == *augment)
        })
    }) {
        return Err("That set names an augment in one of your items.");
    }
    for slot in PLACES {
        let Some(item) = items.get(&slot) else {
            continue;
        };
        let first = InventorySlot(slot).child(0).ok_or(UNKNOWN)?.0;
        if !is_bag(item)? && (item.bag_slots > 0 || items.range(first..first + 10).next().is_some())
        {
            return Err(UNKNOWN);
        }
    }
    let mut found: [Option<InventoryItem>; SET_ITEMS] = Default::default();
    // Pass 1: take each named item out, so the worn ones have room to go back.
    for (((place, named), weapon), found) in set
        .items
        .iter()
        .enumerate()
        .zip(WEAPON_SLOTS)
        .zip(&mut found)
    {
        let Some(named) = named else { continue };
        if let Some(slot) = find(&items, named.item_id)? {
            inventory.usable(InventorySlot(slot))?;
            let mut item = items.remove(&slot).ok_or(UNKNOWN)?;
            if SPLIT_PLACES.contains(&place) {
                if let Some(count) = item.stack_count {
                    if count > 1 {
                        let mut rest = item.clone();
                        rest.stack_count = Some(count - 1);
                        items.insert(slot, rest);
                        item.stack_count = Some(1);
                    }
                }
            }
            *found = Some(item);
        } else if let Some(worn) = items.remove(&weapon.0) {
            give_back(&mut items, worn)?;
        }
    }
    // Pass 2: put each found item in place, and give back what it replaces
    // or what a set's empty place leaves.
    for ((named, weapon), found) in set.items.iter().zip(WEAPON_SLOTS).zip(&mut found) {
        if named.is_some() {
            if let Some(mut item) = found.take() {
                let replaced = items.remove(&weapon.0);
                item.slot = weapon;
                items.insert(weapon.0, item);
                if let Some(replaced) = replaced {
                    give_back(&mut items, replaced)?;
                }
            }
        } else if let Some(worn) = items.remove(&weapon.0) {
            give_back(&mut items, worn)?;
        }
    }
    // The bank and anything else the session holds stay as they were.
    let mut whole: Vec<_> = inventory
        .items()
        .iter()
        .filter(|(slot, _)| !moves(**slot))
        .map(|(_, item)| item.clone())
        .collect();
    whole.extend(items.into_values());
    whole.sort_by_key(|item| item.slot);
    Ok(whole)
}

/// Why the inventory as a whole cannot be followed yet.
pub const WAIT: &str = "Wait until your inventory is known to swap sets.";
/// Why a swap that finds no room is refused.
pub const NO_ROOM: &str = "There is no room to put back what the swap would return.";
/// Why an item's record cannot be followed.
const UNKNOWN: &str = "An item the swap would move is not known well enough.";

/// Whether a swap may take from this slot or put something in it.
const fn moves(slot: InventorySlot) -> bool {
    slot.is_equipment()
        || slot.is_carried()
        || slot.0 == InventorySlot::CURSOR.0
        || slot.is_in_cursor_bag()
}

fn is_bag(item: &InventoryItem) -> Result<bool, &'static str> {
    item.rules
        .titanium_item_class
        .map(|class| class == BAG_CLASS)
        .ok_or(UNKNOWN)
}

/// Where `SetBandolier` finds the item: the worn slots in order, then each
/// pack slot and its bag's contents in order, and last the cursor and its
/// bag's. In the cursor's bag, and only there, `HasItem` passes over an item
/// without a charge, as a plain weapon is.
fn find(items: &BTreeMap<i32, InventoryItem>, id: u32) -> Result<Option<i32>, &'static str> {
    for slot in WORN {
        if items.get(&slot).is_some_and(|item| item.details.id == id) {
            return Ok(Some(slot));
        }
    }
    for slot in PLACES {
        let Some(item) = items.get(&slot) else {
            continue;
        };
        if item.details.id == id {
            return Ok(Some(slot));
        }
        if is_bag(item)? {
            // The bag's contents in its own order, whatever its size.
            let first = InventorySlot(slot).child(0).ok_or(UNKNOWN)?.0;
            if let Some((child, _)) = items.range(first..first + 10).find(|(_, inside)| {
                inside.details.id == id && (slot != InventorySlot::CURSOR.0 || has_charge(inside))
            }) {
                return Ok(Some(*child));
            }
        }
    }
    Ok(None)
}

/// Whether `GetCharges` is 1 or more: a stack's count, or else the item's
/// charges.
fn has_charge(item: &InventoryItem) -> bool {
    item.stack_count
        .map_or(item.charges >= 1, |count| count >= 1)
}

/// `MoveItemToInventory`: top up stacks of the same item first, then the
/// first empty place or room in a bag that takes it, in slot order, the
/// cursor last.
fn give_back(
    items: &mut BTreeMap<i32, InventoryItem>,
    mut item: InventoryItem,
) -> Result<(), &'static str> {
    if item.bag_slots > 0 || is_bag(&item)? {
        return Err(UNKNOWN);
    }
    if let Some(mut left) = item.stack_count {
        for slot in PLACES {
            let Some(held) = items.get(&slot) else {
                continue;
            };
            let bag = is_bag(held)?;
            let size = held.bag_slots;
            if top_up(items, slot, &item, &mut left)? {
                return Ok(());
            }
            if bag {
                for index in 0..size {
                    let child = InventorySlot(slot).child(index).ok_or(UNKNOWN)?.0;
                    if top_up(items, child, &item, &mut left)? {
                        return Ok(());
                    }
                }
            }
        }
        item.stack_count = Some(left);
    }
    for slot in PLACES {
        let Some(held) = items.get(&slot) else {
            item.slot = InventorySlot(slot);
            items.insert(slot, item);
            return Ok(());
        };
        if is_bag(held)? && fits(&item, held) {
            for index in 0..held.bag_slots {
                let child = InventorySlot(slot).child(index).ok_or(UNKNOWN)?;
                if let std::collections::btree_map::Entry::Vacant(place) = items.entry(child.0) {
                    item.slot = child;
                    place.insert(item);
                    return Ok(());
                }
            }
        }
    }
    Err(NO_ROOM)
}

/// Adds what fits of the returned stack to the stack in `slot`, if it is
/// the same item below its stack size; true once nothing is left.
fn top_up(
    items: &mut BTreeMap<i32, InventoryItem>,
    slot: i32,
    item: &InventoryItem,
    left: &mut u32,
) -> Result<bool, &'static str> {
    let Some(held) = items.get_mut(&slot) else {
        return Ok(false);
    };
    if held.details.id != item.details.id {
        return Ok(false);
    }
    let count = held.stack_count.ok_or(UNKNOWN)?;
    let most = held.rules.stack_size;
    if most == 0 {
        return Err(UNKNOWN);
    }
    if count < most {
        let moved = (*left).min(most - count);
        held.stack_count = Some(count + moved);
        *left -= moved;
    }
    Ok(*left == 0)
}

/// `CanItemFitInContainer`: the item's size within the bag's, a quiver
/// for arrows only and a bandolier bag for small throwing items only.
fn fits(item: &InventoryItem, bag: &InventoryItem) -> bool {
    item.rules.size <= bag.rules.bag_size
        && (bag.rules.bag_type != QUIVER || item.rules.item_type == ARROW)
        && (bag.rules.bag_type != THROWING_BAG || item.rules.item_type == SMALL_THROWING)
}

#[cfg(test)]
mod tests;
