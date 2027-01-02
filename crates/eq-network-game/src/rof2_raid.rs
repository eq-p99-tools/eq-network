//! A `RoF2` player's raid: the commands it sends and the updates it reads.
//!
//! `RoF2`'s `RaidGeneral_Struct` is Titanium's with one more word between
//! the player's name and the leader's (`unknown68`, offset 68 in
//! `common/patches/rof2_structs.h`), so the leader's name, the parameter and
//! whatever follows (a member's class, the message of the day, a note) lie
//! four bytes later. The patch otherwise passes the actions through
//! (`DECODE(OP_RaidInvite)` and `ENCODE(OP_RaidUpdate)` in
//! `common/patches/rof2.cpp`), so a command is built as Titanium's and
//! widened, and an update is narrowed and read as Titanium's. Titanium's own
//! actions (the leadership banks and the loot rules) have no `RoF2` layout
//! and are not read; delegation, Find PC, loot rules and early looters are
//! not sent.
//!
//! All inferred from `EQEmu`'s source; none was tried against the original
//! `RoF2` client or on a live raid.

use crate::command::EncodedCommand;
use crate::raid::{self, RaidUpdate};
use anyhow::Result;

/// `OP_RaidInvite`: every raid command the player sends (inferred).
pub const COMMAND_OPCODE: u16 = 0x55ac;
/// `OP_RaidUpdate`: every raid update the server sends (inferred).
pub const UPDATE_OPCODE: u16 = 0x3973;

/// Where `RoF2` puts its extra word: after the player's name.
const GAP_AT: usize = 68;
/// The extra word's length.
const GAP: usize = 4;

/// A command built in Titanium's layout, in `RoF2`'s.
#[must_use]
pub fn widen(command: EncodedCommand) -> EncodedCommand {
    let mut body = command.body;
    if body.len() >= GAP_AT {
        body.splice(GAP_AT..GAP_AT, [0; GAP]);
    }
    EncodedCommand {
        opcode: COMMAND_OPCODE,
        body,
    }
}

/// An update in `RoF2`'s layout, in Titanium's: the word after the player's
/// name removed. A body too short to hold it is a bare notice and stays as
/// it is.
fn narrow(body: &[u8]) -> Vec<u8> {
    let mut narrowed = body.to_vec();
    if narrowed.len() >= GAP_AT + GAP {
        narrowed.drain(GAP_AT..GAP_AT + GAP);
    }
    narrowed
}

/// Reads a raid update; None for any other opcode and for an action with no
/// `RoF2` layout.
///
/// # Errors
/// Rejects an update too short for its fields.
pub fn read(opcode: u16, body: &[u8]) -> Result<Option<RaidUpdate>> {
    if opcode != UPDATE_OPCODE {
        return Ok(None);
    }
    raid::general_update(&narrow(body))
}

#[cfg(test)]
mod tests;
