//! A `RoF2` player's merchant window: opening and closing it, buying from
//! its list and selling to it, and reading what the merchant sends back.
//!
//! Every layout here is inferred from `EQEmu`'s `RoF2` patch
//! (`common/patches/rof2_structs.h` and `rof2.cpp`); none has been checked
//! against the original `RoF2` client. A merchant's stock arrives as item
//! packets, read by [`crate::rof2_inventory::merchant_item`].

use crate::inventory::InventorySlot;
use crate::merchant::MerchantUpdate;
use crate::read::{signed_half, word};
use anyhow::{ensure, Result};

/// `OP_ShopRequest`: open (1) or close (0) in both directions.
pub const REQUEST_OPCODE: u16 = 0x4fed;
/// `OP_ShopPlayerBuy`: a purchase, echoed on success.
pub const BUY_OPCODE: u16 = 0x0ddd;
/// `OP_ShopPlayerSell`: a sale, echoed on success.
pub const SELL_OPCODE: u16 = 0x791b;
/// `OP_ShopEnd`: the player closes the window.
pub const END_OPCODE: u16 = 0x30a8;
/// `OP_ShopEndConfirm`: the server closed the window.
pub const END_CONFIRM_OPCODE: u16 = 0x3196;
/// `OP_ShopDelItem`: an item left the merchant's stock.
pub const DELETE_OPCODE: u16 = 0x724f;

/// What a `RoF2` merchant packet reads as.
#[derive(Clone, Debug, PartialEq)]
pub enum Read {
    /// News with no merchant to check, or one the window itself names.
    Update(MerchantUpdate),
    /// News that names its merchant and is checked against the open window.
    Scoped(u32, MerchantUpdate),
}

/// Opens (true) or closes (false) a merchant's window: `MerchantClick_Struct`,
/// 24 bytes, with the tab word zero and the last word -1 as the client sends
/// it (inferred).
///
/// # Errors
/// Rejects reserved zero ids.
pub fn request(merchant_id: u16, player_id: u16, open: bool) -> Result<[u8; 24]> {
    ensure!(
        merchant_id != 0 && player_id != 0,
        "shopping requires two entities"
    );
    let mut body = [0; 24];
    body[..4].copy_from_slice(&u32::from(merchant_id).to_le_bytes());
    body[4..8].copy_from_slice(&u32::from(player_id).to_le_bytes());
    body[8..12].copy_from_slice(&u32::from(open).to_le_bytes());
    body[12..16].copy_from_slice(&1.0f32.to_le_bytes());
    body[20..].copy_from_slice(&(-1_i32).to_le_bytes());
    Ok(body)
}

/// Buys `quantity` units from a list slot: `Merchant_Sell_Struct`, 32 bytes.
///
/// # Errors
/// Rejects zero ids and quantities.
pub fn buy(merchant_id: u16, player_id: u16, slot: u32, quantity: u32) -> Result<[u8; 32]> {
    ensure!(
        merchant_id != 0 && player_id != 0,
        "shopping requires two entities"
    );
    ensure!(quantity != 0, "buy at least one unit");
    let mut body = [0; 32];
    body[..4].copy_from_slice(&u32::from(merchant_id).to_le_bytes());
    body[4..8].copy_from_slice(&u32::from(player_id).to_le_bytes());
    body[8..12].copy_from_slice(&slot.to_le_bytes());
    body[16..20].copy_from_slice(&quantity.to_le_bytes());
    Ok(body)
}

/// Sells `quantity` units from one of the player's own places:
/// `Merchant_Purchase_Struct`, 20 bytes, the place a typeless slot.
///
/// # Errors
/// Rejects a zero id or quantity, and a place `RoF2` has no number for or
/// that is not among the player's possessions.
pub fn sell(merchant_id: u16, slot: i32, quantity: u32) -> Result<[u8; 20]> {
    ensure!(merchant_id != 0, "shopping requires a merchant");
    ensure!(quantity != 0, "sell at least one unit");
    let (_, main, sub) = InventorySlot(slot)
        .to_rof2()
        .filter(|(kind, _, _)| *kind == 0)
        .ok_or_else(|| anyhow::anyhow!("slot {slot} cannot be sold from on RoF2"))?;
    let mut body = [0; 20];
    body[..4].copy_from_slice(&u32::from(merchant_id).to_le_bytes());
    body[4..6].copy_from_slice(&main.to_le_bytes());
    body[6..8].copy_from_slice(&sub.to_le_bytes());
    body[8..10].copy_from_slice(&(-1_i16).to_le_bytes());
    body[12..16].copy_from_slice(&quantity.to_le_bytes());
    Ok(body)
}

/// Closes the window: the merchant and the player, as Titanium sends it
/// (inferred; the server reads no field of it).
///
/// # Errors
/// Rejects reserved zero ids.
pub fn end(merchant_id: u16, player_id: u16) -> Result<[u8; 8]> {
    crate::merchant::end(merchant_id, player_id)
}

/// Reads a merchant packet; None for another opcode.
///
/// # Errors
/// Rejects a recognized packet of the wrong length, and an echo of a sale
/// from a place that is not the player's own.
pub fn read(opcode: u16, body: &[u8]) -> Result<Option<Read>> {
    Ok(Some(match opcode {
        REQUEST_OPCODE => {
            ensure!(body.len() >= 16, "invalid merchant response length");
            let rate = f32::from_bits(word(body, 12)?);
            Read::Update(MerchantUpdate::Opened {
                merchant_id: u16::try_from(word(body, 0)?)?,
                accepted: word(body, 8)? == 1,
                rate: if rate.is_finite() { rate } else { 1.0 },
            })
        }
        BUY_OPCODE => {
            ensure!(body.len() == 32, "invalid purchase echo length");
            Read::Scoped(
                word(body, 0)?,
                MerchantUpdate::Bought {
                    slot: word(body, 8)?,
                    quantity: word(body, 16)?,
                    price: word(body, 24)?,
                },
            )
        }
        SELL_OPCODE => {
            ensure!(body.len() == 20, "invalid sale echo length");
            let slot = InventorySlot::from_rof2(0, signed_half(body, 4)?, signed_half(body, 6)?)
                .ok_or_else(|| anyhow::anyhow!("a sale echo names no place of the player's"))?;
            Read::Scoped(
                word(body, 0)?,
                MerchantUpdate::Sold {
                    slot: slot.0,
                    quantity: word(body, 12)?,
                    price: word(body, 16)?,
                },
            )
        }
        DELETE_OPCODE => {
            ensure!(body.len() == 12, "invalid stock removal length");
            Read::Scoped(
                word(body, 0)?,
                MerchantUpdate::Removed {
                    slot: word(body, 8)?,
                },
            )
        }
        END_CONFIRM_OPCODE => Read::Update(MerchantUpdate::Closed),
        _ => return Ok(None),
    }))
}

#[cfg(test)]
mod tests;
