//! `RoF2`'s corpse looting: the requests a player sends and the answers the
//! server gives (inferred from `EQEmu`'s source; not read from the program).
//!
//! The request to open a corpse and the one that closes its window are the
//! corpse's entity number alone, as on Titanium: `common/patches/rof2.cpp`
//! has no `DECODE(OP_LootRequest)` or `DECODE(OP_EndLootRequest)`. The item
//! request is 20 bytes (`structs::LootingItem_Struct`), four more than
//! Titanium's, and `DECODE(OP_LootItem)` passes its slot through
//! `RoF2ToServerCorpseMainSlot`, which keeps the server's own number for the
//! corpse's slots 23 to 56. The first place on a corpse is therefore slot 23
//! on this wire, where Titanium's is 22.
//!
//! The corpse's coins and the close of its window arrive as they do for
//! Titanium (`rof2_loot_titles`); the items on it arrive as `OP_ItemPacket`
//! of kind `ItemPacketLoot`, one item to a packet.
use crate::loot::LootUpdate;
use crate::read::{half, signed_word, word};
use anyhow::{ensure, Result};

/// `OP_LootRequest` (`utils/patches/patch_RoF2.conf`; inferred).
pub const REQUEST_OPCODE: u16 = 0x0adf;
/// `OP_LootItem`, the item request and its echo (inferred).
pub const ITEM_OPCODE: u16 = 0x4dc9;
/// `OP_EndLootRequest` (inferred).
pub const END_OPCODE: u16 = 0x30f7;
/// The length of `structs::LootingItem_Struct`.
const ITEM_LENGTH: usize = 20;
/// The slot of a corpse's first place on this wire.
const FIRST_PLACE: u16 = *crate::rof2_inventory::CORPSE_SLOTS.start();

/// The request to open a corpse.
///
/// # Errors
/// Rejects the reserved zero entity.
pub fn request(corpse_id: u16) -> Result<[u8; 4]> {
    crate::loot::request(corpse_id)
}

/// The request to close a corpse's window.
///
/// # Errors
/// Rejects the reserved zero entity.
pub fn end(corpse_id: u16) -> Result<[u8; 4]> {
    crate::loot::end(corpse_id)
}

/// The request for the item at one place on the corpse, from 0; `auto`
/// puts it in the inventory directly.
///
/// # Errors
/// Rejects the reserved zero entities and a place past the corpse's slots.
pub fn item_request(
    corpse_id: u16,
    looter_id: u16,
    place: u16,
    auto: bool,
) -> Result<[u8; ITEM_LENGTH]> {
    ensure!(
        corpse_id != 0 && looter_id != 0,
        "loot requires two entities"
    );
    let slot = FIRST_PLACE
        .checked_add(place)
        .filter(|slot| crate::rof2_inventory::CORPSE_SLOTS.contains(slot))
        .ok_or_else(|| anyhow::anyhow!("no such place on a corpse"))?;
    let mut body = [0; ITEM_LENGTH];
    body[..4].copy_from_slice(&u32::from(corpse_id).to_le_bytes());
    body[4..8].copy_from_slice(&u32::from(looter_id).to_le_bytes());
    body[8..10].copy_from_slice(&slot.to_le_bytes());
    body[12..16].copy_from_slice(&i32::from(auto).to_le_bytes());
    Ok(body)
}

/// What a loot message says; None for another opcode, and for an item
/// packet of another kind.
///
/// # Errors
/// Rejects a malformed message of these opcodes.
pub fn read(opcode: u16, body: &[u8]) -> Result<Option<LootUpdate>> {
    Ok(Some(match opcode {
        REQUEST_OPCODE => {
            ensure!(body.len() == 4, "invalid loot request echo length");
            LootUpdate::Listed {
                corpse_id: u16::try_from(word(body, 0)?)?,
            }
        }
        ITEM_OPCODE => {
            ensure!(
                body.len() == ITEM_LENGTH,
                "invalid loot item acknowledgement length"
            );
            LootUpdate::Taken {
                place: place(half(body, 8)?)?,
                accepted: signed_word(body, 12)? >= 0,
            }
        }
        _ => {
            let Some((slot, item)) = crate::rof2_inventory::corpse_item(opcode, body)? else {
                return Ok(None);
            };
            LootUpdate::Item {
                place: place(slot)?,
                item: Box::new(item),
            }
        }
    }))
}

/// A corpse's place, from 0, for its slot on this wire.
fn place(slot: u16) -> Result<u16> {
    slot.checked_sub(FIRST_PLACE)
        .ok_or_else(|| anyhow::anyhow!("corpse slot {slot} lies before the first place"))
}

#[cfg(test)]
mod tests;
