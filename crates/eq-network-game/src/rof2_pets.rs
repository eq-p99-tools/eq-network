//! A `RoF2` player's orders to a pet.
//!
//! The `RoF2` patch passes `OP_PetCommands` through as the server's own
//! 8-byte `PetCommand_Struct` (`DECODE(OP_PetCommands)` in
//! `common/patches/rof2.cpp` copies both words), so the client's numbers are
//! the server's `PetCommand` numbers (`common/emu_constants.h`), not the
//! Titanium client's. All of it is inferred from `EQEmu`'s source; none was
//! tried against the original `RoF2` client or a live pet.

use crate::command::EncodedCommand;
use crate::pets::PetCommand;

/// `OP_PetCommands` (inferred).
pub const COMMAND_OPCODE: u16 = 0x0159;

/// The server's number for an order (inferred from `PetCommand` in
/// `common/emu_constants.h`).
///
/// Sitting and standing are the explicit `SitDown` and `StandUp` numbers,
/// not the toggle (`Sit`, 6), so the order does what it says whatever the
/// pet is doing.
#[must_use]
pub const fn wire(order: PetCommand) -> u32 {
    match order {
        PetCommand::Health => 0,
        PetCommand::Leader => 1,
        PetCommand::Attack => 2,
        PetCommand::Follow => 4,
        PetCommand::GuardHere => 5,
        PetCommand::Sit => 7,
        PetCommand::Stand => 8,
        PetCommand::Taunt => 12,
        PetCommand::TauntOn => 13,
        PetCommand::TauntOff => 14,
        PetCommand::Hold => 15,
        PetCommand::NoCast => 21,
        PetCommand::Focus => 24,
        PetCommand::Feign => 27,
        PetCommand::BackOff => 28,
        PetCommand::GetLost => 29,
        PetCommand::GuardMe => 30,
    }
}

/// An order to the player's pet, naming a target where it takes one.
#[must_use]
pub fn command(order: PetCommand, target: Option<u16>) -> EncodedCommand {
    let mut body = wire(order).to_le_bytes().to_vec();
    body.extend_from_slice(&u32::from(target.unwrap_or(0)).to_le_bytes());
    EncodedCommand {
        opcode: COMMAND_OPCODE,
        body,
    }
}

#[cfg(test)]
mod tests;
