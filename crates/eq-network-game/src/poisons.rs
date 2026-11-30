//! A Rogue's poison put on the weapon (`OP_ApplyPoison`): the request
//! names the inventory slot the poison sits in, and the server answers with
//! the same opcode, the slot and whether the poison took.
//!
//! The program's own side (read R49-1, recording checklist 6.493) is the
//! session's: a right-click on a type-42 item in a top-level slot sits the
//! player, waits, and sends `{slot, 0}`; the answer's line is 0x3269 when
//! the poison took, else 0x326a. What the servers do, from their source:
//! - `EQEmu`'s `Client::Handle_OP_ApplyPoison` (`zone/client_packet.cpp`)
//!   takes the item in the slot sent, wants item type 42 and a Rogue, says
//!   its own line when the poison is above the player's level, and deletes
//!   one of the item whether it took or not, with its own inventory record.
//!   It answers every request, a refused one with success 0 and nothing
//!   deleted.
//! - TAKP's (`EQMacEmu`) also wants a charge left and a one-handed piercer in
//!   the primary hand; without the piercer it answers success 0 and deletes
//!   nothing.
//!
//! Layout reference: `ApplyPoison_Struct` (`common/eq_packet_structs.h`,
//! `common/patches/titanium_structs.h`), two 32-bit words, the slot and the
//! success. Titanium's translator maps the slot to and from the server's
//! numbering (`common/patches/titanium.cpp`); TAKP's carries its own.
use crate::{command::EncodedCommand, inventory::InventorySlot};
use anyhow::{ensure, Context, Result};
use serde::Serialize;

/// Titanium's `OP_ApplyPoison`.
pub const TITANIUM_OPCODE: u16 = 0x0c2c;
/// `EQMac`'s `OP_ApplyPoison`.
pub const EQMAC_OPCODE: u16 = 0xba41;
/// The item type both servers take as a poison (`EQEmu`'s
/// `ItemTypePoison`), and the one the program's item use tests before it
/// starts a poison (read R49-1 a).
pub const POISON_ITEM_TYPE: u8 = 42;
/// The body's length, both ways.
const LENGTH: usize = 8;

/// The server's answer to a poison put on.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct PoisonAnswer {
    /// Where the poison sat, as the request named it.
    pub slot: InventorySlot,
    /// Whether it took. The servers delete one of the item either way, when
    /// they took the request at all, with their own inventory record.
    pub applied: bool,
}

fn body(slot: u32) -> Vec<u8> {
    let mut body = Vec::with_capacity(LENGTH);
    body.extend_from_slice(&slot.to_le_bytes());
    body.extend_from_slice(&0_u32.to_le_bytes());
    body
}

/// The Titanium request for the poison in a slot: the slot and a success
/// word of 0.
///
/// # Errors
/// Refuses a slot that is not one of the player's own.
pub fn titanium_request(slot: InventorySlot) -> Result<EncodedCommand> {
    ensure!(
        slot.is_held(),
        "slot {} holds none of the player's items",
        slot.0
    );
    let slot = u32::try_from(slot.0).context("negative inventory slot")?;
    Ok(EncodedCommand {
        opcode: TITANIUM_OPCODE,
        body: body(slot),
    })
}

/// The `EQMac` request for the poison in a slot, in that generation's slot
/// numbering ([`InventorySlot::to_eqmac`]).
///
/// # Errors
/// Refuses a slot `EQMac` has no number for or that is not the player's own.
pub fn eqmac_request(slot: InventorySlot) -> Result<EncodedCommand> {
    ensure!(
        slot.is_held(),
        "slot {} holds none of the player's items",
        slot.0
    );
    let number = slot
        .to_eqmac()
        .with_context(|| format!("EQMac has no slot {}", slot.0))?;
    let number = u32::try_from(number).context("negative inventory slot")?;
    Ok(EncodedCommand {
        opcode: EQMAC_OPCODE,
        body: body(number),
    })
}

fn words(body: &[u8]) -> Result<(i32, u32)> {
    ensure!(
        body.len() == LENGTH,
        "an answer to a poison is {LENGTH} bytes, not {}",
        body.len()
    );
    let slot = i32::from_le_bytes([body[0], body[1], body[2], body[3]]);
    let success = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
    Ok((slot, success))
}

/// Reads Titanium's answer: the slot and a success word, any value but 0
/// taking (`EQEmu` sends 0 or 1).
///
/// # Errors
/// Rejects any length but 8 bytes.
pub fn titanium_answer(body: &[u8]) -> Result<PoisonAnswer> {
    let (slot, success) = words(body)?;
    Ok(PoisonAnswer {
        slot: InventorySlot(slot),
        applied: success != 0,
    })
}

/// Reads `EQMac`'s answer, its slot taken back to this library's numbering
/// ([`InventorySlot::from_eqmac`]).
///
/// # Errors
/// Rejects any length but 8 bytes, and a slot `EQMac` does not use.
pub fn eqmac_answer(body: &[u8]) -> Result<PoisonAnswer> {
    let (slot, success) = words(body)?;
    let slot =
        InventorySlot::from_eqmac(slot).with_context(|| format!("EQMac has no slot {slot}"))?;
    Ok(PoisonAnswer {
        slot,
        applied: success != 0,
    })
}

/// What the player does with poison. Each arrives under one
/// [`Stamp`](crate::stamp::Stamp) in a [`Stamped`](crate::stamp::Stamped)
/// envelope. Applying a poison grows stale with age; the host's report of
/// the wait never does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PoisonCommand {
    /// Put the poison in a slot on the weapon, as a right-click on it does
    /// ([`crate::poisons`]; read R49-1, recording checklist 6.493): the
    /// session sits a standing player, waits 10 s seated, then sends it.
    /// [`PoisoningAnswer::Started`] says it began;
    /// [`PoisoningAnswer::Interrupted`] that a posture change
    /// stopped it. A command while one is under way is ignored, as the
    /// program ignores it.
    Apply {
        /// The poison's slot.
        slot: crate::inventory::InventorySlot,
    },
    /// Effect 234's total for the player, in ms, as the host sums it: the
    /// effect's value from every active buff at its caster's level, type-4
    /// records negated, and from every AA the player's class may use at
    /// their level (read R49-1f; 0x41002f and 0x40feaa). Worn items do not
    /// count. `None` when the host cannot resolve something that could
    /// carry the effect, such as a buff whose spell it does not know.
    ///
    /// The host's own report, posted whenever the total changes; the
    /// Apply Poison wait reads the latest one on each tick (checklist
    /// 6.493b). Each zone session starts untold, which waits 10 s.
    Wait {
        /// The total in ms, or `None` when it cannot be summed.
        total_ms: Option<i64>,
    },
}

impl PoisonCommand {
    /// Whether the command grows stale with age. Every command is named, so
    /// a new one must choose.
    #[must_use]
    pub const fn expires(&self) -> bool {
        match self {
            Self::Apply { .. } => true,
            Self::Wait { .. } => false,
        }
    }

    /// The command's name, without any payload, for diagnostics.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Apply { .. } => "ApplyPoison",
            Self::Wait { .. } => "PoisonWait",
        }
    }
}

/// How applying a poison went, for one admission in an
/// [`Admitted`](crate::stamp::Admitted) envelope.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum PoisoningAnswer {
    /// A poison started going on (read R49-1): the player sits for it, and
    /// its request goes out when the program's wait ends. The host says
    /// `string_id` (0x305e).
    Started {
        /// Where the poison sits.
        slot: crate::inventory::InventorySlot,
        /// The program's line for it, as an `eqstr_us.txt` string ID.
        string_id: u32,
    },
    /// A poison waiting to go out was stopped by a posture change before
    /// its request went (read R49-1 d); nothing was sent. The host says
    /// `string_id` (0x30d1), in colour 0x111 (read R49-1f).
    Interrupted {
        /// The program's line for it, as an `eqstr_us.txt` string ID.
        string_id: u32,
    },
    /// A poison was not put on: nothing was sent.
    Refused {
        /// Why not.
        reason: String,
        /// The official client's own words for this refusal, as an
        /// `eqstr_us.txt` string ID (read R49-1 b): 0x305f without the
        /// Apply Poison skill, 0x305d when the player is still not sitting.
        /// None where the refusal is this library's own.
        string_id: Option<u32>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titanium_names_the_slot_the_poison_sits_in() {
        let sent = titanium_request(InventorySlot(251)).unwrap();
        assert_eq!(sent.opcode, 0x0c2c);
        assert_eq!(sent.body, [251, 0, 0, 0, 0, 0, 0, 0]);
        let cursor = titanium_request(InventorySlot::CURSOR).unwrap();
        assert_eq!(cursor.body, [30, 0, 0, 0, 0, 0, 0, 0]);
        assert!(titanium_request(InventorySlot(3000)).is_err());
        assert!(titanium_request(InventorySlot(-1)).is_err());
    }

    #[test]
    fn eqmac_numbers_the_slot_its_own_way() {
        let sent = eqmac_request(InventorySlot(251)).unwrap();
        assert_eq!(sent.opcode, 0xba41);
        assert_eq!(sent.body, [250, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(eqmac_request(InventorySlot::CURSOR).unwrap().body, [0; 8]);
        // The charm has no EQMac number.
        assert!(eqmac_request(InventorySlot(0)).is_err());
    }

    #[test]
    fn answers_name_the_slot_and_whether_it_took() {
        assert_eq!(
            titanium_answer(&[23, 0, 0, 0, 1, 0, 0, 0]).unwrap(),
            PoisonAnswer {
                slot: InventorySlot(23),
                applied: true
            }
        );
        assert!(!titanium_answer(&[23, 0, 0, 0, 0, 0, 0, 0]).unwrap().applied);
        assert!(titanium_answer(&[23, 0, 0, 0, 1, 0, 0]).is_err());
        assert!(titanium_answer(&[0; 9]).is_err());
        assert_eq!(
            eqmac_answer(&[250, 0, 0, 0, 1, 0, 0, 0]).unwrap(),
            PoisonAnswer {
                slot: InventorySlot(251),
                applied: true
            }
        );
        assert_eq!(eqmac_answer(&[0; 8]).unwrap().slot, InventorySlot::CURSOR);
        assert!(eqmac_answer(&[0xff, 0xff, 0xff, 0xff, 0, 0, 0, 0]).is_err());
    }

    #[test]
    fn each_generation_hears_the_answer_as_one_event() {
        use crate::world::WorldEvent;
        let answer = PoisonAnswer {
            slot: InventorySlot(251),
            applied: true,
        };
        assert_eq!(
            crate::world::titanium_update(TITANIUM_OPCODE, &[251, 0, 0, 0, 1, 0, 0, 0]).unwrap(),
            Some(WorldEvent::PoisonAnswered(answer))
        );
        assert_eq!(
            crate::quarm::updates(EQMAC_OPCODE, &[250, 0, 0, 0, 1, 0, 0, 0]).unwrap(),
            [WorldEvent::PoisonAnswered(answer)]
        );
        assert!(crate::world::titanium_update(TITANIUM_OPCODE, &[0; 4]).is_err());
    }
}
