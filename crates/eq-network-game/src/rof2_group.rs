//! A `RoF2` player's group: the invitation, joining and leaving it sends,
//! and the invitations, roster and departures it reads.
//!
//! Every layout here is inferred from `EQEmu`'s `RoF2` patch
//! (`common/patches/rof2_structs.h` and `rof2.cpp`); none has been checked
//! against the original `RoF2` client. The patch gives the client no number
//! for `OP_GroupCancelInvite` (it is 0 in `patch_RoF2.conf`), so declining
//! an invitation is not sent.

use crate::command::EncodedCommand;
use crate::group::{GroupUpdate, InvitationKind};
use crate::read::{span, text, word};
use anyhow::{ensure, Result};

/// `OP_GroupInvite`: the invitation, sent and received (inferred).
pub const INVITE_OPCODE: u16 = 0x6110;
/// `OP_GroupFollow`: the invitee joins (inferred).
pub const FOLLOW_OPCODE: u16 = 0x1649;
/// `OP_GroupDisband`: the player leaves, or the leader removes a member
/// (inferred).
pub const DISBAND_OPCODE: u16 = 0x4c10;
/// `OP_GroupUpdate`: someone joined the player's group (inferred).
pub const JOINED_OPCODE: u16 = 0x3abb;
/// `OP_GroupUpdateB`: the roster, as a list of members (inferred).
pub const ROSTER_OPCODE: u16 = 0x6194;
/// `OP_GroupDisbandYou`: the player is no longer in the group (inferred).
pub const DISBAND_YOU_OPCODE: u16 = 0x1ae5;
/// `OP_GroupDisbandOther`: another member left (inferred).
pub const DISBAND_OTHER_OPCODE: u16 = 0x74da;

/// A name's field.
const NAME: usize = 64;
/// The invitation, follow and disband records' length
/// (`GroupInvite_Struct`, `GroupGeneric_Struct`).
const RECORD: usize = 148;
/// What a roster member holds besides its name: the index word before it,
/// then a merc word, an empty owner name, the level word, three role bytes
/// and the offline and timestamp words (22 bytes in all, besides the name).
const MEMBER_FIXED: usize = 4 + 2 + 1 + 4 + 3 + 4 + 4;

/// Two names in their fields, and the rest of the record zero.
fn pair(first: &str, second: &str) -> Result<Vec<u8>> {
    let mut body = vec![0; RECORD];
    for (at, name) in [(0, first), (NAME, second)] {
        ensure!(
            !name.is_empty() && name.len() < NAME && !name.as_bytes().contains(&0),
            "a group packet's name must be 1 to 63 bytes"
        );
        for (slot, byte) in body.iter_mut().skip(at).zip(name.as_bytes()) {
            *slot = *byte;
        }
    }
    Ok(body)
}

/// The invitation to a player: the invitee, then the inviter.
///
/// # Errors
/// Rejects a name its field cannot hold.
pub fn invite(player: &str, inviter: &str) -> Result<EncodedCommand> {
    Ok(EncodedCommand {
        opcode: INVITE_OPCODE,
        body: pair(player, inviter)?,
    })
}

/// Joining the inviter's group: the inviter, then the player.
///
/// # Errors
/// Rejects a name its field cannot hold.
pub fn follow(inviter: &str, player: &str) -> Result<EncodedCommand> {
    Ok(EncodedCommand {
        opcode: FOLLOW_OPCODE,
        body: pair(inviter, player)?,
    })
}

/// Leaving the group, or, as its leader, removing the member the server has
/// as the player's target: the player is named in both fields.
///
/// # Errors
/// Rejects a name its field cannot hold.
pub fn disband(player: &str) -> Result<EncodedCommand> {
    Ok(EncodedCommand {
        opcode: DISBAND_OPCODE,
        body: pair(player, player)?,
    })
}

/// A name that ends in its field and holds something.
fn named(body: &[u8], at: usize) -> Result<String> {
    let name = text(body, at, NAME)?;
    ensure!(!name.is_empty(), "empty group name");
    Ok(name)
}

/// What one group packet says; None for another opcode.
///
/// # Errors
/// Refuses a record too short for its fields.
pub fn read(opcode: u16, body: &[u8]) -> Result<Option<GroupUpdate>> {
    Ok(match opcode {
        INVITE_OPCODE => {
            ensure!(body.len() >= RECORD, "truncated group invitation");
            Some(GroupUpdate::Invited {
                inviter: named(body, NAME)?,
                player: named(body, 0)?,
                kind: InvitationKind::Initial,
                id: None,
            })
        }
        JOINED_OPCODE => {
            ensure!(body.len() >= RECORD, "truncated group join");
            Some(GroupUpdate::Joined {
                member: named(body, NAME)?,
            })
        }
        DISBAND_YOU_OPCODE => {
            ensure!(body.len() >= RECORD, "truncated group disband");
            Some(GroupUpdate::Disbanded)
        }
        DISBAND_OTHER_OPCODE => {
            ensure!(body.len() >= RECORD, "truncated group departure");
            Some(GroupUpdate::Left {
                member: named(body, NAME)?,
            })
        }
        ROSTER_OPCODE => Some(roster(body)?),
        _ => None,
    })
}

/// A string ending in a zero byte, and the place after it.
fn string(body: &[u8], at: usize) -> Result<(String, usize)> {
    let rest = crate::read::rest(body, at)?;
    let Some(end) = rest.iter().position(|byte| *byte == 0) else {
        anyhow::bail!("unterminated group name");
    };
    let name = String::from_utf8_lossy(rest.get(..end).unwrap_or_default()).into_owned();
    Ok((name, at + end + 1))
}

/// The roster: a header (a word, the member count and the leader's name),
/// then each member's record. `EQEmu` writes the player's own record first,
/// so the update lists the records after it, as Titanium's lists the others.
fn roster(body: &[u8]) -> Result<GroupUpdate> {
    let count = word(body, 4)? as usize;
    ensure!(
        (1..=6).contains(&count),
        "a group roster of {count} members"
    );
    let (leader, mut at) = string(body, 8)?;
    let mut members = Vec::new();
    for place in 0..count {
        // The member's index, its name, and the fixed words after it.
        let (name, after) = string(body, at + 4)?;
        span(body, after, MEMBER_FIXED - 4)?;
        if place > 0 && !name.is_empty() {
            members.push(name);
        }
        at = after + (MEMBER_FIXED - 4);
    }
    Ok(GroupUpdate::Members { leader, members })
}

#[cfg(test)]
mod tests;
