//! The requests `RoF2` sends in the body Titanium does, under its own opcode.
//!
//! `RoF2`'s patch (`common/patches/rof2.cpp`) has no `DECODE` for any message
//! below, so `EQEmu` reads the struct the client wrote as it reads Titanium's
//! (inferred from the source; none was tried on a live `RoF2` character). Each
//! row is a Titanium opcode and `RoF2`'s number for the same message in
//! `utils/patches/patch_RoF2.conf`. A message that has a `DECODE` is not here,
//! and neither is one with no number in the file.
use crate::command::EncodedCommand;
use crate::request::{self, Request, Sender};
use anyhow::{anyhow, Result};

/// Titanium's opcode and `RoF2`'s, for each message that has one body.
const SAME_BODY: [(u16, u16, &str); 37] = [
    (0x0797, 0x31f4, "OP_Jump"),
    (0x3b21, 0x2219, "OP_SafeFallSuccess"),
    (0x7709, 0x4478, "OP_Assist"),
    (0x4668, 0x0423, "OP_Surname"),
    (0x5eba, 0x6344, "OP_RequestTitles"),
    (0x61ef, 0x4e56, "OP_YellForHelp"),
    (0x7c32, 0x0971, "OP_SpawnAppearance"),
    (0x68ac, 0x6060, "OP_LFGCommand"),
    (0x6177, 0x4577, "OP_TrackUnknown"),
    (0x7085, 0x695e, "OP_TrackTarget"),
    (0x5d11, 0x17e5, "OP_Track"),
    (0x5534, 0x7b10, "OP_RandomReq"),
    (0x7c7c, 0x7037, "OP_CorpseDrop"),
    (0x50c0, 0x0904, "OP_CorpseDrag"),
    (0x1edc, 0x486f, "OP_GMSummon"),
    (0x1081, 0x1fd1, "OP_Consent"),
    (0x4e8c, 0x7a45, "OP_ConsentDeny"),
    (0x55bc, 0x7280, "OP_DeleteSpawn"),
    (0x4cfa, 0x1745, "OP_Rewind"),
    (0x7489, 0x52fa, "OP_FeignDeath"),
    (0x5ee8, 0x3eba, "OP_CombatAbility"),
    (0x5e48, 0x2703, "OP_Taunt"),
    (0x601d, 0x0386, "OP_Bind_Wound"),
    (0x05ac, 0x260a, "OP_SenseHeading"),
    (0x4796, 0x5306, "OP_Forage"),
    (0x4312, 0x67fe, "OP_Hide"),
    (0x74e1, 0x5d55, "OP_Sneak"),
    (0x14ef, 0x0ecf, "OP_Mend"),
    (0x5666, 0x02af, "OP_SenseTraps"),
    (0x1241, 0x78bf, "OP_DisarmTraps"),
    (0x0b36, 0x1e2a, "OP_Fishing"),
    (0x372f, 0x77b5, "OP_TradeRequest"),
    (0x4048, 0x14bf, "OP_TradeRequestAck"),
    (0x0065, 0x69e2, "OP_TradeAcceptClick"),
    (0x2dc1, 0x354c, "OP_CancelTrade"),
    (0x6014, 0x3993, "OP_FinishTrade"),
    (0x6839, 0x5505, "OP_TradeBusy"),
];

/// `RoF2`'s opcode for the message Titanium sends under this one, if its body
/// is the same.
#[must_use]
pub fn opcode(titanium: u16) -> Option<u16> {
    SAME_BODY
        .iter()
        .find(|(from, _, _)| *from == titanium)
        .map(|(_, to, _)| *to)
}

/// The request as Titanium builds it, under `RoF2`'s opcode.
///
/// # Errors
/// Refuses a request Titanium cannot build, and one whose message has another
/// body on `RoF2`.
pub fn encode(request: &Request, sender: Sender<'_>) -> Result<EncodedCommand> {
    let refusal = || anyhow!("this client generation cannot send {request:?} yet");
    let command = request::titanium(request, sender).map_err(|error| refusal().context(error))?;
    let opcode = opcode(command.opcode).ok_or_else(refusal)?;
    Ok(EncodedCommand {
        opcode,
        body: command.body,
    })
}

#[cfg(test)]
mod tests;
