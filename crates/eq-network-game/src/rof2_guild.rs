//! What a `RoF2` player's guild packets say.
//!
//! The member list is the Titanium list with a guild number after the first
//! name and three more words in each record
//! (`ENCODE(OP_GuildMemberList)` in `common/patches/rof2.cpp`; its numbers
//! are big-endian). `OP_GuildMemberUpdate` is 80 bytes and shares its number
//! with the member details (`OP_GuildMemberDetails`, also 80 bytes), which
//! both give the member's zone in the 16 bits at 68. The rank packet puts the
//! rank before the name. The other updates are `EQEmu`'s own records, which
//! the patch passes through (`common/eq_packet_structs.h`).
//!
//! All inferred from `EQEmu`'s source; none was watched on a live guild.

use crate::command::EncodedCommand;
use crate::guild::{
    self, field, name, short_guild, sized, wide_zone, zone, GuildUpdate, MemberLayout, ALT, BANKER,
    COMMAND_LENGTH, NAME, NOTE,
};
use crate::listing::GuildRank;
use crate::read::{half, rest, word};
use anyhow::{bail, ensure, Context, Result};

/// `OP_GuildMemberList` (inferred).
pub const MEMBER_LIST_OPCODE: u16 = 0x12a6;
/// `OP_GuildMemberUpdate`, which `OP_GuildMemberDetails` shares (inferred).
pub const MEMBER_UPDATE_OPCODE: u16 = 0x69b9;
/// `OP_GuildMemberAdd` (inferred).
pub const MEMBER_ADD_OPCODE: u16 = 0x2925;
/// `OP_GuildMemberDelete` (inferred).
pub const MEMBER_DELETE_OPCODE: u16 = 0x3141;
/// `OP_GuildMemberLevel` (inferred).
pub const MEMBER_LEVEL_OPCODE: u16 = 0x1bd3;
/// `OP_GuildMemberPublicNote` (inferred).
pub const MEMBER_NOTE_OPCODE: u16 = 0x01f9;
/// `OP_GuildMemberRename` (inferred).
pub const MEMBER_RENAME_OPCODE: u16 = 0x3b26;
/// `OP_SetGuildRank` and `OP_GuildMemberRankAltBanker` (inferred).
pub const MEMBER_RANK_OPCODE: u16 = 0x0b9c;
/// `OP_GuildRenameGuild` (inferred).
pub const RENAME_OPCODE: u16 = 0x61db;
/// `OP_GuildDeleteGuild`, which the server sends as the guild ends
/// (inferred).
pub const DISBAND_OPCODE: u16 = 0x6dab;
/// `OP_GuildInvite` (inferred).
pub const INVITE_OPCODE: u16 = 0x7099;

/// `OP_GuildsList` (inferred).
pub const GUILDS_LIST_OPCODE: u16 = 0x507a;

/// Reads `OP_GuildsList`: 64 empty bytes, the count, then for each guild its
/// number and its name with a NUL, every number little-endian
/// (`ENCODE(OP_GuildsList)`).
///
/// # Errors
/// Rejects a list that ends inside a guild, a name without its end, a count
/// past what the bytes hold, and bytes past the last guild.
pub fn names(body: &[u8]) -> Result<Vec<(u32, String)>> {
    let count = usize::try_from(word(body, GUILD_LIST_HEADING)?)?;
    let mut at = GUILD_LIST_HEADING + 4;
    // A guild takes its number, one name byte and the NUL at the least.
    ensure!(
        count <= body.len().saturating_sub(at) / 6,
        "guild list shorter than its count"
    );
    let mut guilds = Vec::with_capacity(count);
    for _ in 0..count {
        let number = word(body, at)?;
        let text = rest(body, at + 4)?;
        let end = text
            .iter()
            .position(|byte| *byte == 0)
            .context("guild list ends inside a name")?;
        let name = String::from_utf8_lossy(text.get(..end).unwrap_or_default()).into_owned();
        if !name.is_empty() {
            guilds.push((number, name));
        }
        at += 4 + end + 1;
    }
    ensure!(at == body.len(), "guild list longer than its guilds");
    Ok(guilds)
}

/// The empty bytes before the count.
const GUILD_LIST_HEADING: usize = 64;

/// The numbers `RoF2` gives its three ranks that Titanium's `GuildRank`
/// names: the leader is 1, an officer 3 and a member 5 (`common/guilds.h`;
/// the others, 0, 2, 4 and 6 to 8, are kept as sent).
const LEADER: u32 = 1;
const OFFICER: u32 = 3;
const MEMBER: u32 = 5;
/// What the server counts as a declined invitation: any answer from 9
/// (`GUILD_INVITE_DECLINE`).
const DECLINE: u32 = 9;

/// The rank a `RoF2` number names.
#[must_use]
pub const fn rank(wire: u32) -> GuildRank {
    match wire {
        LEADER => GuildRank::Leader,
        OFFICER => GuildRank::Officer,
        MEMBER => GuildRank::Member,
        other => GuildRank::Other(other),
    }
}

/// The number `RoF2` gives a rank.
#[must_use]
pub const fn rank_wire(rank: GuildRank) -> u32 {
    match rank {
        GuildRank::Leader => LEADER,
        GuildRank::Officer => OFFICER,
        GuildRank::Member => MEMBER,
        GuildRank::Other(value) => value,
    }
}

/// The records `OP_GuildMemberAdd` and the rank packet have.
const ADD_LENGTH: usize = 104;
const UPDATE_LENGTH: usize = 80;
const RANK_LENGTH: usize = 80;
/// `RoF2`'s command record: Titanium's with a word at its end.
const COMMAND_WIDE: usize = COMMAND_LENGTH + 4;

/// Reads a guild packet; None for another opcode.
///
/// # Errors
/// Rejects a record of the wrong length and a name or note that fills its
/// field.
pub fn read(opcode: u16, body: &[u8]) -> Result<Option<GuildUpdate>> {
    Ok(Some(match opcode {
        MEMBER_LIST_OPCODE => GuildUpdate::Members(guild::members(body, MemberLayout::Rof2)?),
        MEMBER_UPDATE_OPCODE => location(body)?,
        MEMBER_ADD_OPCODE => added(body)?,
        MEMBER_RANK_OPCODE => rank_change(body)?,
        INVITE_OPCODE => invitation(body)?,
        MEMBER_DELETE_OPCODE => {
            sized(body, 4 + NAME, "member removal")?;
            GuildUpdate::MemberRemoved {
                guild_id: word(body, 0)?,
                name: name(body, 4)?,
            }
        }
        MEMBER_LEVEL_OPCODE => {
            sized(body, 8 + NAME, "member level")?;
            GuildUpdate::MemberLevel {
                guild_id: word(body, 0)?,
                name: name(body, 4)?,
                level: word(body, 4 + NAME)?,
            }
        }
        MEMBER_NOTE_OPCODE => {
            sized(body, 4 + NAME + NOTE, "member note")?;
            GuildUpdate::MemberNote {
                guild_id: word(body, 0)?,
                name: name(body, 4)?,
                note: field(rest(body, 4 + NAME)?, "public note")?,
            }
        }
        MEMBER_RENAME_OPCODE => {
            sized(body, 4 + 2 * NAME, "member rename")?;
            GuildUpdate::MemberRenamed {
                guild_id: word(body, 0)?,
                old_name: name(body, 4)?,
                new_name: name(body, 4 + NAME)?,
            }
        }
        RENAME_OPCODE => {
            sized(body, 4 + NAME, "rename")?;
            GuildUpdate::Renamed {
                guild_id: word(body, 0)?,
                name: name(body, 4)?,
            }
        }
        DISBAND_OPCODE => {
            sized(body, 4, "disbanding")?;
            GuildUpdate::Disbanded {
                guild_id: word(body, 0)?,
            }
        }
        _ => return Ok(None),
    }))
}

/// `OP_GuildMemberUpdate` and the member details: the guild, the name, the
/// zone in 16 bits (0 as the member leaves the game), when they were last on
/// and a word that is 1 for a member offline in the details.
fn location(body: &[u8]) -> Result<GuildUpdate> {
    if body.len() != UPDATE_LENGTH {
        bail!("invalid guild member update length");
    }
    let offline = word(body, 76)? != 0;
    Ok(GuildUpdate::MemberLocation {
        guild_id: word(body, 0)?,
        name: name(body, 4)?,
        zone_id: zone(half(body, 68)?).filter(|_| !offline),
        last_on: word(body, 72)?,
    })
}

/// `OP_GuildMemberAdd`: the guild, three words, the level, class, rank, a
/// word, the zone and when they were last on, then the name.
fn added(body: &[u8]) -> Result<GuildUpdate> {
    sized(body, ADD_LENGTH, "member add")?;
    Ok(GuildUpdate::MemberAdded {
        guild_id: word(body, 0)?,
        name: name(body, 40)?,
        level: word(body, 16)?,
        class: word(body, 20)?,
        rank: rank(word(body, 24)?),
        zone_id: wide_zone(body, 32)?,
        last_on: word(body, 36)?,
    })
}

/// The rank packet: the guild, the rank, the name, and a word with 1 for a
/// banker and 2 for an alt.
fn rank_change(body: &[u8]) -> Result<GuildUpdate> {
    sized(body, RANK_LENGTH, "rank")?;
    let flags = word(body, 72)?;
    Ok(GuildUpdate::MemberRank {
        guild_id: crate::listing::guild(word(body, 0)?),
        name: name(body, 8)?,
        rank: rank(word(body, 4)?),
        banker: flags & BANKER != 0,
        alt: flags & ALT != 0,
    })
}

/// An invitation: the inviter's `GuildCommand_Struct`, which `EQEmu`
/// forwards as it was sent (136 bytes) or in `RoF2`'s 140.
fn invitation(body: &[u8]) -> Result<GuildUpdate> {
    if body.len() != COMMAND_LENGTH && body.len() != COMMAND_WIDE {
        bail!("invalid guild invitation length");
    }
    Ok(GuildUpdate::Invite {
        inviter: name(body, NAME)?,
        guild_id: short_guild(body, 2 * NAME)?,
        rank: rank(word(body, 2 * NAME + 4)?),
    })
}

/// A command moved to the generation's opcode, with the words the longer
/// record adds.
fn retarget(command: EncodedCommand, opcode: u16, extra: &[u8]) -> EncodedCommand {
    let mut body = command.body;
    body.extend_from_slice(extra);
    EncodedCommand { opcode, body }
}

/// Asks for the message of the day; the body is the same 648 bytes
/// (`OP_GetGuildMOTD`, whose handler reads none of it).
///
/// # Errors
/// Rejects a name the record cannot carry.
pub fn get_motd(guild_id: u32, player: &str) -> Result<EncodedCommand> {
    Ok(retarget(
        guild::titanium_get_motd(guild_id, player)?,
        0x36e0,
        &[],
    ))
}

/// Invites a player, or offers a member a rank. The record is the 136 bytes
/// `Handle_OP_GuildInvite` demands (it has no `RoF2` decoder), with `RoF2`'s
/// rank number.
///
/// # Errors
/// Rejects a name the record cannot carry and a guild number past 16 bits.
pub fn invite(
    invitee: &str,
    player: &str,
    guild_id: u32,
    rank: GuildRank,
) -> Result<EncodedCommand> {
    let mut sent = guild::titanium_invite(invitee, player, guild_id, GuildRank::Member)?;
    let at = 2 * NAME + 4;
    sent.body
        .get_mut(at..at + 4)
        .context("a guild invitation shorter than its record")?
        .copy_from_slice(&rank_wire(rank).to_le_bytes());
    Ok(retarget(sent, INVITE_OPCODE, &[]))
}

/// Answers an invitation: the rank accepted at, or a number from 9 for any
/// refusal (`Handle_OP_GuildInviteAccept` takes every such number as a
/// decline).
///
/// # Errors
/// Rejects a name the record cannot carry.
pub fn answer_invite(
    inviter: &str,
    player: &str,
    guild_id: u32,
    rank: GuildRank,
    answer: guild::InviteAnswer,
) -> Result<EncodedCommand> {
    let wire = match answer {
        guild::InviteAnswer::Accept => rank_wire(rank),
        _ => DECLINE,
    };
    let mut body = guild::name_field(inviter, NAME)?;
    body.extend(guild::name_field(player, NAME)?);
    body.extend_from_slice(&wire.to_le_bytes());
    body.extend_from_slice(&guild_id.to_le_bytes());
    Ok(EncodedCommand {
        opcode: 0x7053,
        body,
    })
}

/// Removes a member, or the player leaving: `RoF2`'s 140-byte record.
///
/// # Errors
/// Rejects a name the record cannot carry and a guild number past 16 bits.
pub fn remove(member: &str, player: &str, guild_id: u32) -> Result<EncodedCommand> {
    Ok(retarget(
        guild::titanium_remove(member, player, guild_id)?,
        0x1444,
        &[0; 4],
    ))
}

/// Sets a member's public note: the 388 bytes the server takes as they are
/// (`OP_GuildPublicNote` has no `RoF2` decoder).
///
/// # Errors
/// Rejects a name or note the record cannot carry.
pub fn public_note(
    guild_id: u32,
    player: &str,
    member: &str,
    note: &str,
) -> Result<EncodedCommand> {
    Ok(retarget(
        guild::titanium_public_note(guild_id, player, member, note)?,
        0x5053,
        &[],
    ))
}

/// Sets the message of the day: the 648 bytes the server takes as they are.
///
/// # Errors
/// Rejects a name or message the record cannot carry.
pub fn set_motd(player: &str, motd: &str) -> Result<EncodedCommand> {
    Ok(retarget(
        guild::titanium_set_motd(player, motd)?,
        0x0b0b,
        &[],
    ))
}

/// Hands the guild's lead to a member.
///
/// # Errors
/// Rejects a name the record cannot carry.
pub fn make_leader(player: &str, member: &str) -> Result<EncodedCommand> {
    Ok(retarget(
        guild::titanium_make_leader(player, member)?,
        0x7e09,
        &[],
    ))
}

/// Lowers a member to the plain member's rank: `RoF2`'s record carries the
/// rank to set, where Titanium's lowers by itself (inferred from
/// `Handle_OP_GuildDemote`).
///
/// # Errors
/// Rejects a name the record cannot carry.
pub fn demote(player: &str, member: &str) -> Result<EncodedCommand> {
    Ok(retarget(
        guild::titanium_demote(player, member)?,
        0x2d4e,
        &MEMBER.to_le_bytes(),
    ))
}

/// Disbands the guild; the server reads none of the body.
///
/// # Errors
/// Rejects a name the record cannot carry.
pub fn delete(guild_id: u32, player: &str) -> Result<EncodedCommand> {
    Ok(retarget(
        guild::titanium_delete(guild_id, player)?,
        0x3708,
        &[],
    ))
}

#[cfg(test)]
mod tests;
