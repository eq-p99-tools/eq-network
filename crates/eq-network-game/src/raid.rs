//! Raids: inviting a player, accepting or declining an invitation, leaving,
//! the raid leader's commands (locking the raid, moving members between raid
//! groups, handing on the lead, removing a member), and the server's word on
//! who is in the player's raid.
//!
//! Layout reference: the Titanium opcodes (`utils/patches/patch_Titanium.conf`),
//! `EQEmu`'s `RaidGeneral_Struct`, `RaidAddMember_Struct`, `RaidCreate_Struct`
//! and `RaidLeadershipUpdate_Struct` (`common/patches/titanium_structs.h`) as
//! the Titanium patch writes them (`ENCODE(OP_RaidUpdate)`,
//! `common/patches/titanium.cpp`), and the action numbers in `common/raid.h`;
//! the rules are `Client::Handle_OP_RaidCommand` (`zone/client_packet.cpp`)
//! and `Raid::AddMember`, `RemoveMember`, `MoveMember`, `LockRaid`,
//! `SendRaidCreate`, `SendMakeLeaderPacketTo` and `SendRaidDisband`
//! (`zone/raids.cpp`). Every
//! command goes on one opcode and every answer on another, told apart by the
//! action at the start.
use crate::command::EncodedCommand;
use crate::read::{byte, word};
use anyhow::{ensure, Result};
use serde::Serialize;

/// Received Raid delegation and its effective leadership authority.
pub mod delegation;

/// Unattributed Titanium Find PC transport geometry.
pub mod find_pc;

/// `OP_RaidInvite`: every raid command the player sends.
pub const COMMAND_OPCODE: u16 = 0x5891;
/// `OP_RaidUpdate` (and `OP_RaidJoin`, the same number): every raid update
/// the server sends.
pub const UPDATE_OPCODE: u16 = 0x1f21;
/// The update `EQEmu` sends at every zone-in (`ZoneInSendName_Struct`,
/// `common/eq_packet_structs.h`): it names the player and tells of no raid.
pub(crate) const ZONE_IN: u32 = 10;

/// A command's length: action, two names and a parameter.
const GENERAL: usize = 136;
/// Fixed text fields in native raid messages, including their terminator.
const MOTD_TEXT: usize = 1024;
const NOTE_TEXT: usize = 64;
/// Each name's field, and where the two lie.
const NAME: usize = 64;
const PLAYER: usize = 4;
const LEADER: usize = 68;
/// Where a command's parameter lies, which an added member's raid group
/// takes.
const PARAMETER: usize = 132;

/// The actions (`EQEmu`'s `RaidCommand*` and `raid*` numbers).
const ADD_MEMBER: u32 = 0;
const ACCEPT: u32 = 1;
const REMOVE: u32 = 1;
const INVITE: u32 = 3;
const DISBAND: u32 = 5;
const MOVE: u32 = 6;
const CREATE: u32 = 8;
const LOCK: u32 = 8;
const UNLOCK: u32 = 9;
const LOCKED: u32 = 17;
const UNLOCKED: u32 = 18;
const INVITED: u32 = 20;
const MAKE_LEADER: u32 = 30;

/// A move's parameter for no raid group: out of every group.
const NO_GROUP: u32 = u32::MAX;

/// Entries in Titanium's selected-looter cache (eqgame.exe 0x42fdba).
/// This bounds client tracking; it does not assert a server-side limit.
pub const MAX_LOOTERS: usize = 19;

/// The three loot choices offered by the Titanium Raid Options window.
/// These values describe a request, not the server's confirmed configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum LootType {
    /// Only the raid leader.
    Leader,
    /// The raid leader and group leaders.
    GroupLeaders,
    /// The raid leader and selected raid members.
    Selected,
}

impl LootType {
    /// The Titanium parameter for this choice.
    #[must_use]
    pub const fn value(self) -> u32 {
        match self {
            Self::Leader => 1,
            Self::GroupLeaders => 2,
            Self::Selected => 3,
        }
    }
}

impl TryFrom<u32> for LootType {
    type Error = anyhow::Error;

    fn try_from(value: u32) -> Result<Self> {
        match value {
            1 => Ok(Self::Leader),
            2 => Ok(Self::GroupLeaders),
            3 => Ok(Self::Selected),
            _ => anyhow::bail!("Titanium offers raid loot types 1 to 3"),
        }
    }
}

/// What the player asks of raids. Each arrives under one
/// [`Stamp`](crate::stamp::Stamp) in a [`Stamped`](crate::stamp::Stamped)
/// envelope. The session's command freshness gate applies; an invitation
/// answer must also have been made after its invitation was received.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RaidCommand {
    /// Request received Find PC geometry for the explicit current Raid member.
    FindPc {
        /// Canonical selected roster name; never a combat-target fallback.
        name: String,
        /// Selected same-zone entity whose receive turn must still be current.
        spawn_id: u16,
    },
    /// Delegate the selected canonical current raid member; server news
    /// alone establishes or removes the role.
    Delegate {
        /// Which verified Raid delegation button.
        role: delegation::Role,
        /// Explicit selected raid member, never the current target fallback.
        name: String,
    },
    /// Invite a player into the player's raid, by name: `/raidinvite`.
    Invite {
        /// Who is invited.
        name: String,
    },
    /// Join the raid of the first inviter still waiting: `/raidaccept`.
    Accept,
    /// Decline the raid invitation waiting for an answer: `/raiddecline`.
    Decline,
    /// Leave the player's raid: `/raiddisband`.
    Leave,
    /// Lock the player's raid, so that its leader may move members between
    /// raid groups, or unlock it: the Raid window's Lock and Unlock.
    Lock {
        /// Lock (true) or unlock.
        locked: bool,
    },
    /// Move a member of the player's raid into a raid group, 0 to 11, or
    /// out of every group: the Raid window's group buttons.
    Move {
        /// Who moves.
        name: String,
        /// Where to: a raid group, or none.
        group: Option<u8>,
    },
    /// Hand the lead of the player's raid to a member: `/makeraidleader`.
    MakeLeader {
        /// The new leader.
        name: String,
    },
    /// Select the requested raid loot rule: `/setloottype` and Raid Options.
    SetLootType {
        /// The player's explicit choice, not a received server result.
        choice: LootType,
    },
    /// Add or remove the selected raid member as an early looter.
    SetLooter {
        /// The member selected in the Raid window.
        name: String,
        /// Add (true) or remove (false).
        allowed: bool,
    },
    /// Update the raid's message of the day from the Raid window.
    SetMotd {
        /// At most 1023 encoded bytes, without an embedded NUL.
        text: String,
    },
    /// Update the selected current member's note from the Raid window.
    SetNote {
        /// The selected member.
        name: String,
        /// At most 63 encoded bytes, without an embedded NUL.
        text: String,
    },
    /// Remove a member from the player's raid: the Raid window's Disband
    /// with a member chosen.
    Remove {
        /// Who is removed; the player themself leaves.
        name: String,
    },
}

impl RaidCommand {
    /// The command's name, without any payload, for diagnostics.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Invite { .. } => "RaidInvite",
            Self::Accept => "RaidAccept",
            Self::Decline => "RaidDecline",
            Self::Leave => "RaidLeave",
            Self::Lock { .. } => "RaidLock",
            Self::Move { .. } => "RaidMove",
            Self::MakeLeader { .. } => "RaidMakeLeader",
            Self::Remove { .. } => "RaidRemove",
            Self::SetLootType { .. } => "RaidSetLootType",
            Self::SetLooter { .. } => "RaidSetLooter",
            Self::SetMotd { .. } => "RaidSetMotd",
            Self::SetNote { .. } => "RaidSetNote",
            Self::Delegate { .. } => "RaidDelegate",
            Self::FindPc { .. } => "RaidFindPc",
        }
    }
}

/// Why a raid request was not sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RaidRefusal {
    /// Why not.
    pub reason: String,
    /// The official client's own words for this refusal, as an
    /// `eqstr_us.txt` string ID, for a host with the installed strings;
    /// `reason` says the same in this library's words.
    pub string_id: Option<u32>,
    /// What the official string names, in its order: a member's name.
    pub arguments: Vec<String>,
}

/// A member of the player's raid, as the server added them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RaidMember {
    /// Their name.
    pub name: String,
    /// Their raid group, 0 to 11; None outside every group.
    pub group: Option<u8>,
    /// Their class number.
    pub class: u8,
    /// Their level.
    pub level: u8,
    /// Whether they lead their raid group.
    pub group_leader: bool,
}

/// News of raids: the server's word, and what the session sent for the
/// player, which the server does not answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum RaidUpdate {
    /// Effective Health of Target's Target rank (Titanium table ID 29) for this
    /// raid. Apply only to the current roster, never as a purchased rank.
    TargetsTargetRank {
        /// The raw rank, including zero. None withdraws unavailable authority.
        rank: Option<u32>,
    },
    /// Effective native Raid Find PC rank (table ID 28), not purchased ranks.
    FindPcRank {
        /// None withdraws malformed or unavailable received authority.
        rank: Option<u32>,
    },
    /// Effective current-raid bank replacement. None withdraws malformed
    /// authority; purchased leadership ranks cannot substitute for it.
    Leadership {
        /// Native effective table IDs 19 and 20.
        ranks: Option<delegation::Ranks>,
    },
    /// Received raw delegation fields, including unknown values.
    Delegation(delegation::Update),
    /// The admission profile expansion gate; None means unknown.
    DelegationExpansion {
        /// Whether the received mask includes the native required expansion.
        enabled: Option<bool>,
    },
    /// The session invited a player to the player's raid.
    Inviting {
        /// Who was invited.
        player: String,
    },
    /// The session accepted the inviter's invitation for the player.
    Accepting {
        /// Who invited the player.
        inviter: String,
    },
    /// The player declined the inviter's invitation; the server keeps no
    /// invitations, so nothing is sent.
    Declining {
        /// Who invited the player.
        inviter: String,
    },
    /// The session asked the server to take the player out of their raid.
    Leaving,
    /// The session asked the server to lock the player's raid (true) or
    /// unlock it, which the server answers with [`RaidUpdate::Locked`]
    /// under the leader's name, as it tells a member joining or entering a
    /// zone while the raid is locked.
    Locking {
        /// Lock (true) or unlock.
        locked: bool,
    },
    /// Someone invited the player to their raid.
    Invited {
        /// Who invited them.
        inviter: String,
    },
    /// The player is in a raid this player leads; its members follow.
    Created {
        /// The raid's leader.
        leader: String,
    },
    /// Someone is in the player's raid: one who joined, or one already in
    /// it as the player joins or enters a zone.
    Added(RaidMember),
    /// Someone is in the player's raid as the server lists it, on the
    /// player's joining, entering a zone or moving: the session tells these
    /// from members who join, as only the moment sets them apart.
    Listed(RaidMember),
    /// Someone left the player's raid or was removed, the player among them.
    Removed {
        /// Who.
        member: String,
    },
    /// The player is out of their raid.
    Disbanded,
    /// The raid has this leader.
    Leader {
        /// The leader.
        name: String,
    },
    /// The raid is locked, so that its leader may move members between
    /// raid groups, or unlocked. The server says so to every member as the
    /// leader locks or unlocks it, naming the leader, and again to one
    /// member, naming them, as they join or enter a zone while it is locked.
    Locked {
        /// Whether it is locked.
        locked: bool,
        /// The name the update gives.
        by: String,
    },
    /// The server reported this loot mode. Unknown numeric modes remain
    /// distinguishable from the three choices Titanium can request.
    LootType {
        /// The server's parameter, without substituting a client default.
        value: u32,
    },
    /// The server added or removed an early looter.
    Looter {
        /// The name carried by the server.
        name: String,
        /// Added (true) or removed (false).
        allowed: bool,
    },
    /// The session queued a loot-rule request. This is not server confirmation.
    LootTypeRequested {
        /// What the player requested.
        choice: LootType,
    },
    /// The session queued a looter request. This does not change the received list.
    LooterRequested {
        /// The current member's canonical name.
        name: String,
        /// Added (true) or removed (false).
        allowed: bool,
    },
    /// The raid's message of the day, received from the server.
    Motd {
        /// The received text, empty when the server explicitly clears it.
        text: String,
    },
    /// A current member's note, received from the server.
    Note {
        /// The member named by the packet.
        name: String,
        /// The received text, empty when the server explicitly clears it.
        text: String,
    },
    /// A member moved to another raid group, or out of every group. The
    /// server takes them out of the raid and adds them back in their new
    /// place, which the session reads as this one move.
    Moved(RaidMember),
}

/// The text of a name field: its bytes up to the first NUL.
fn name(body: &[u8], at: usize) -> Result<String, crate::read::Short> {
    let field = crate::read::span(body, at, NAME)?;
    Ok(String::from_utf8_lossy(crate::read::until_nul(field)).into_owned())
}

/// A command: its action, then the two names.
fn command(action: u32, player: &str, leader: &str) -> Result<EncodedCommand> {
    with_parameter(action, player, leader, 0)
}

/// A command with its parameter.
#[expect(
    clippy::indexing_slicing,
    reason = "the length checks above keep each text inside the buffer this function sized"
)]
fn with_parameter(
    action: u32,
    player: &str,
    leader: &str,
    parameter: u32,
) -> Result<EncodedCommand> {
    let mut body = vec![0; GENERAL];
    body[..4].copy_from_slice(&action.to_le_bytes());
    body[PARAMETER..].copy_from_slice(&parameter.to_le_bytes());
    for (at, text) in [(PLAYER, player), (LEADER, leader)] {
        ensure!(
            !text.is_empty() && text.len() < NAME && !text.contains('\0'),
            "a raid command's name must be 1 to 63 bytes without NUL"
        );
        body[at..at + text.len()].copy_from_slice(text.as_bytes());
    }
    Ok(EncodedCommand {
        opcode: COMMAND_OPCODE,
        body,
    })
}

/// Invites a player, by name, to the inviter's raid.
///
/// # Errors
/// Rejects a name its field cannot hold.
pub fn invite(player: &str, inviter: &str) -> Result<EncodedCommand> {
    command(INVITE, player, inviter)
}

/// Accepts the inviter's invitation: the inviter's name first, as the
/// invitation gave it, then the player's own.
///
/// # Errors
/// Rejects a name its field cannot hold.
pub fn accept(inviter: &str, player: &str) -> Result<EncodedCommand> {
    command(ACCEPT, inviter, player)
}

/// Why Titanium refuses a newly received raid invitation automatically.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InvitationRefusal {
    /// An earlier invitation is still waiting for an answer.
    Pending,
    /// The player is already in a raid.
    AlreadyRaided,
}

/// Refuses an incoming invitation without replacing the pending inviter.
/// Titanium sends action 31 with string 5066 or 5060 (eqgame.exe 0x43136a).
/// This is a client response, not confirmation that the server acted on it.
///
/// # Errors
/// Rejects a name its field cannot hold.
pub fn refuse_invitation(
    inviter: &str,
    player: &str,
    refusal: InvitationRefusal,
) -> Result<EncodedCommand> {
    let reason = match refusal {
        InvitationRefusal::Pending => 5066,
        InvitationRefusal::AlreadyRaided => 5060,
    };
    with_parameter(31, inviter, player, reason)
}

/// Takes a member out of the player's raid: the player themself, to leave.
/// The server finds the member by the exact name it gave them.
///
/// # Errors
/// Rejects a name its field cannot hold.
pub fn remove(player: &str, member: &str) -> Result<EncodedCommand> {
    command(DISBAND, player, member)
}

/// Locks the player's raid, or unlocks it.
///
/// # Errors
/// Rejects a name its field cannot hold.
pub fn lock(player: &str, locked: bool) -> Result<EncodedCommand> {
    command(if locked { LOCK } else { UNLOCK }, player, player)
}

/// Moves a member into a raid group, 0 to 11, or out of every group. The
/// server finds the member by the exact name it gave them.
///
/// # Errors
/// Rejects a name its field cannot hold, and a group past the twelfth.
pub fn move_member(player: &str, member: &str, group: Option<u8>) -> Result<EncodedCommand> {
    let parameter = match group {
        Some(group) => {
            ensure!(group < 12, "a raid has twelve groups");
            u32::from(group)
        }
        None => NO_GROUP,
    };
    with_parameter(MOVE, player, member, parameter)
}

/// Hands the lead of the player's raid to a member.
///
/// # Errors
/// Rejects a name its field cannot hold.
pub fn make_leader(player: &str, member: &str) -> Result<EncodedCommand> {
    command(MAKE_LEADER, player, member)
}

/// Requests one of the Titanium raid loot choices.
/// The native command and Raid Options combo share this operation
/// (`eqgame.exe` 0x431136 and 0x54dca9).
///
/// # Errors
/// Rejects a name its field cannot hold.
pub fn loot_type(player: &str, choice: LootType) -> Result<EncodedCommand> {
    with_parameter(32, player, player, choice.value())
}

/// Adds or removes a selected raid member as an early looter.
/// The leader and selected member occupy the same fields as other leader
/// commands (`eqgame.exe` 0x4311cc, 0x431258 and 0x43060e).
///
/// # Errors
/// Rejects a name its field cannot hold.
pub fn looter(player: &str, member: &str, allowed: bool) -> Result<EncodedCommand> {
    command(if allowed { 33 } else { 34 }, player, member)
}

/// Requests a raid message of the day. Native writer: eqgame.exe 0x42fe70.
///
/// # Errors
/// Rejects an invalid name, embedded NUL, or text exceeding the native field.
pub fn motd(player: &str, text: &str) -> Result<EncodedCommand> {
    text_command(35, player, player, text, MOTD_TEXT)
}

/// Requests a note for the selected member. Native writer: eqgame.exe 0x42ff0b.
///
/// # Errors
/// Rejects an invalid name, embedded NUL, or text exceeding the native field.
pub fn note(player: &str, member: &str, text: &str) -> Result<EncodedCommand> {
    text_command(36, player, member, text, NOTE_TEXT)
}

#[expect(
    clippy::indexing_slicing,
    reason = "text length is checked before the fixed-size packet is extended and filled"
)]
fn text_command(
    action: u32,
    player: &str,
    member: &str,
    text: &str,
    capacity: usize,
) -> Result<EncodedCommand> {
    ensure!(
        text.len() < capacity && !text.contains('\0'),
        "raid text exceeds its terminated field"
    );
    let mut packet = command(action, player, member)?;
    packet.body.resize(GENERAL + capacity, 0);
    packet.body[GENERAL..GENERAL + text.len()].copy_from_slice(text.as_bytes());
    Ok(packet)
}

fn received_text(body: &[u8], capacity: usize) -> Result<String> {
    let length = body.len().saturating_sub(GENERAL).min(capacity);
    let field = crate::read::span(body, GENERAL, length)?;
    let Some(end) = field.iter().position(|byte| *byte == 0) else {
        anyhow::bail!("unterminated raid text");
    };
    Ok(String::from_utf8_lossy(crate::read::span(field, 0, end)?).into_owned())
}

/// Decodes a Titanium raid update; None for any other opcode, and for an
/// update this crate does not read (the one of every zone-in). Effective
/// leadership is separate from purchased ranks and received role updates.
///
/// # Errors
/// Rejects an update too short for its fields.
pub fn decode(opcode: u16, body: &[u8]) -> Result<Option<RaidUpdate>> {
    // Native standalone and full-data replacements are recognized only to
    // withdraw authority until their full received role mapping is supported.
    if opcode == 0x0844 {
        return Ok(Some(RaidUpdate::Leadership { ranks: None }));
    }
    if opcode == delegation::OPCODE {
        return delegation::decode(body).map(|update| Some(RaidUpdate::Delegation(update)));
    }
    if opcode != UPDATE_OPCODE {
        return Ok(None);
    }
    ensure!(body.len() >= 4, "truncated raid update");
    // The Titanium client's own actions: the leadership banks and the loot
    // rules. `EQEmu`'s `RoF2` patch has no layout for them.
    let titanium_only = match word(body, 0)? {
        15 => Some(RaidUpdate::Leadership { ranks: None }),
        14 => Some(RaidUpdate::Leadership {
            ranks: delegation::ranks(body),
        }),
        32 => Some(RaidUpdate::LootType {
            value: word(body, PARAMETER)?,
        }),
        33 | 34 => Some(RaidUpdate::Looter {
            name: name(body, LEADER)?,
            allowed: word(body, 0)? == 33,
        }),
        _ => None,
    };
    if titanium_only.is_some() {
        if matches!(word(body, 0)?, 32..=34) {
            ensure!(body.len() >= GENERAL, "truncated raid update");
        }
        return Ok(titanium_only);
    }
    general_update(body)
}

/// The updates every generation sends in the general layout (action, two
/// names, parameter, then the action's own fields), read in Titanium's
/// offsets.
pub(crate) fn general_update(body: &[u8]) -> Result<Option<RaidUpdate>> {
    ensure!(body.len() >= 4, "truncated raid update");
    let general = || {
        ensure!(body.len() >= GENERAL, "truncated raid update");
        Ok(())
    };
    Ok(match word(body, 0)? {
        INVITED => {
            general()?;
            Some(RaidUpdate::Invited {
                inviter: name(body, LEADER)?,
            })
        }
        CREATE => {
            ensure!(body.len() >= PLAYER + NAME, "truncated raid creation");
            Some(RaidUpdate::Created {
                leader: name(body, PLAYER)?,
            })
        }
        ADD_MEMBER => {
            ensure!(body.len() >= GENERAL + 3, "truncated raid member");
            let group = word(body, PARAMETER)?;
            Some(RaidUpdate::Added(RaidMember {
                name: name(body, PLAYER)?,
                group: u8::try_from(group).ok().filter(|group| *group < 12),
                class: byte(body, GENERAL)?,
                level: byte(body, GENERAL + 1)?,
                group_leader: byte(body, GENERAL + 2)? != 0,
            }))
        }
        35 => {
            general()?;
            Some(RaidUpdate::Motd {
                text: received_text(body, MOTD_TEXT)?,
            })
        }
        36 => {
            general()?;
            Some(RaidUpdate::Note {
                name: name(body, LEADER)?,
                text: received_text(body, NOTE_TEXT)?,
            })
        }
        REMOVE => {
            general()?;
            Some(RaidUpdate::Removed {
                member: name(body, PLAYER)?,
            })
        }
        DISBAND => {
            general()?;
            Some(RaidUpdate::Disbanded)
        }
        MAKE_LEADER => {
            general()?;
            Some(RaidUpdate::Leader {
                name: name(body, PLAYER)?,
            })
        }
        LOCKED | UNLOCKED => {
            general()?;
            Some(RaidUpdate::Locked {
                locked: word(body, 0)? == LOCKED,
                by: name(body, PLAYER)?,
            })
        }
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name in its field, at a place in a body.
    fn put(body: &mut [u8], at: usize, text: &str) {
        body[at..at + text.len()].copy_from_slice(text.as_bytes());
    }

    /// An update of this action and length, naming the player and a leader.
    fn update(action: u32, length: usize, player: &str, leader: &str) -> Vec<u8> {
        let mut body = vec![0; length];
        body[..4].copy_from_slice(&action.to_le_bytes());
        put(&mut body, PLAYER, player);
        put(&mut body, LEADER, leader);
        body
    }

    #[test]
    fn commands_name_the_player_and_the_one_they_concern() {
        let invited = invite("Friend", "Tester").unwrap();
        assert_eq!((invited.opcode, invited.body.len()), (COMMAND_OPCODE, 136));
        assert_eq!(invited.body[..4], 3u32.to_le_bytes());
        assert_eq!(&invited.body[4..10], b"Friend");
        assert_eq!(&invited.body[68..74], b"Tester");
        let accepted = accept("Leader", "Tester").unwrap();
        assert_eq!(accepted.body[..4], 1u32.to_le_bytes());
        assert_eq!(&accepted.body[4..10], b"Leader");
        assert_eq!(&accepted.body[68..74], b"Tester");
        let left = remove("Tester", "Tester").unwrap();
        assert_eq!(left.body[..4], 5u32.to_le_bytes());
        assert!(invite("", "Tester").is_err());
    }

    #[test]
    fn native_invitation_refusals_keep_names_and_reason_separate() {
        for (reason, value) in [
            (InvitationRefusal::Pending, 5066_u32),
            (InvitationRefusal::AlreadyRaided, 5060_u32),
        ] {
            let refused = refuse_invitation("Inviter", "Tester", reason).unwrap();
            assert_eq!(refused.opcode, COMMAND_OPCODE);
            assert_eq!(refused.body.len(), GENERAL);
            assert_eq!(refused.body[..4], 31_u32.to_le_bytes());
            assert_eq!(&refused.body[PLAYER..PLAYER + 8], b"Inviter\0");
            assert_eq!(&refused.body[LEADER..LEADER + 7], b"Tester\0");
            assert_eq!(refused.body[PARAMETER..], value.to_le_bytes());
        }
        assert!(refuse_invitation("", "Tester", InvitationRefusal::Pending).is_err());
        assert!(refuse_invitation(&"x".repeat(64), "Tester", InvitationRefusal::Pending).is_err());
    }

    #[test]
    fn the_leaders_commands_name_the_member_and_the_group() {
        let locked = lock("Tester", true).unwrap();
        assert_eq!(locked.body[..4], 8u32.to_le_bytes());
        assert_eq!(&locked.body[68..74], b"Tester");
        assert_eq!(lock("Tester", false).unwrap().body[..4], 9u32.to_le_bytes());
        let moved = move_member("Tester", "Friend", Some(3)).unwrap();
        assert_eq!(moved.body[..4], 6u32.to_le_bytes());
        assert_eq!(&moved.body[4..10], b"Tester");
        assert_eq!(&moved.body[68..74], b"Friend");
        assert_eq!(moved.body[132..136], 3u32.to_le_bytes());
        let ungrouped = move_member("Tester", "Friend", None).unwrap();
        assert_eq!(ungrouped.body[132..136], u32::MAX.to_le_bytes());
        assert!(move_member("Tester", "Friend", Some(12)).is_err());
        let led = make_leader("Tester", "Friend").unwrap();
        assert_eq!(led.body[..4], 30u32.to_le_bytes());
        assert_eq!(&led.body[68..74], b"Friend");
        let removed = remove("Tester", "Friend").unwrap();
        assert_eq!(&removed.body[68..74], b"Friend");
    }

    #[test]
    fn titanium_loot_commands_keep_the_native_actions_names_and_parameter() {
        for (value, choice) in [
            (1, LootType::Leader),
            (2, LootType::GroupLeaders),
            (3, LootType::Selected),
        ] {
            assert_eq!(LootType::try_from(value).unwrap(), choice);
            let packet = loot_type("Tester", choice).unwrap();
            assert_eq!(packet.opcode, COMMAND_OPCODE);
            assert_eq!(packet.body.len(), GENERAL);
            assert_eq!(word(&packet.body, 0).unwrap(), 32);
            assert_eq!(name(&packet.body, PLAYER).unwrap(), "Tester");
            assert_eq!(name(&packet.body, LEADER).unwrap(), "Tester");
            assert_eq!(word(&packet.body, PARAMETER).unwrap(), value);
        }
        for (allowed, action) in [(true, 33), (false, 34)] {
            let packet = looter("Tester", "Friend", allowed).unwrap();
            assert_eq!(packet.opcode, COMMAND_OPCODE);
            assert_eq!(packet.body.len(), GENERAL);
            assert_eq!(word(&packet.body, 0).unwrap(), action);
            assert_eq!(name(&packet.body, PLAYER).unwrap(), "Tester");
            assert_eq!(name(&packet.body, LEADER).unwrap(), "Friend");
            assert_eq!(word(&packet.body, PARAMETER).unwrap(), 0);
        }
        for value in [0, 4, u32::MAX] {
            assert!(LootType::try_from(value).is_err());
        }
    }

    #[test]
    fn raid_names_cannot_change_the_player_or_member_by_embedded_terminators() {
        for bad in ["", "Friend\0Other"] {
            assert!(looter("Tester", bad, true).is_err());
            assert!(looter(bad, "Friend", false).is_err());
            assert!(loot_type(bad, LootType::Selected).is_err());
            assert!(invite(bad, "Tester").is_err());
        }
        assert!(looter("Tester", &"x".repeat(NAME), true).is_err());
        assert!(looter("Tester", &"x".repeat(NAME - 1), true).is_ok());
    }

    #[test]
    fn native_loot_updates_are_received_separately_from_requests_and_legacy_action_eleven() {
        let mut mode = update(32, GENERAL, "Leader", "Leader");
        mode[PARAMETER..].copy_from_slice(&4u32.to_le_bytes());
        assert_eq!(
            decode(UPDATE_OPCODE, &mode).unwrap(),
            Some(RaidUpdate::LootType { value: 4 })
        );
        for (action, allowed) in [(33, true), (34, false)] {
            let packet = update(action, GENERAL, "Leader", "Friend");
            assert_eq!(
                decode(UPDATE_OPCODE, &packet).unwrap(),
                Some(RaidUpdate::Looter {
                    name: "Friend".into(),
                    allowed
                })
            );
            assert!(decode(UPDATE_OPCODE, &packet[..GENERAL - 1]).is_err());
        }
        assert!(decode(UPDATE_OPCODE, &mode[..GENERAL - 1]).is_err());
        assert_eq!(
            decode(UPDATE_OPCODE, &update(11, GENERAL, "Leader", "Leader")).unwrap(),
            None
        );
    }

    #[test]
    fn native_raid_text_packets_keep_fixed_fields_and_accept_bounded_replies() {
        let motd_packet = motd("Tester", "Meet at the bank").unwrap();
        assert_eq!(motd_packet.body.len(), 1160);
        assert_eq!(word(&motd_packet.body, 0).unwrap(), 35);
        assert_eq!(name(&motd_packet.body, PLAYER).unwrap(), "Tester");
        assert_eq!(name(&motd_packet.body, LEADER).unwrap(), "Tester");
        assert_eq!(
            decode(UPDATE_OPCODE, &motd_packet.body).unwrap(),
            Some(RaidUpdate::Motd {
                text: "Meet at the bank".into()
            })
        );
        let mut short_reply = motd_packet.body;
        short_reply.truncate(GENERAL + "Meet at the bank".len() + 1);
        assert_eq!(
            decode(UPDATE_OPCODE, &short_reply).unwrap(),
            Some(RaidUpdate::Motd {
                text: "Meet at the bank".into()
            })
        );
        let note_packet = note("Tester", "Friend", "Group healer").unwrap();
        assert_eq!(note_packet.body.len(), 200);
        assert_eq!(word(&note_packet.body, 0).unwrap(), 36);
        assert_eq!(name(&note_packet.body, PLAYER).unwrap(), "Tester");
        assert_eq!(name(&note_packet.body, LEADER).unwrap(), "Friend");
        assert_eq!(
            decode(UPDATE_OPCODE, &note_packet.body).unwrap(),
            Some(RaidUpdate::Note {
                name: "Friend".into(),
                text: "Group healer".into()
            })
        );
        assert_eq!(
            decode(UPDATE_OPCODE, &motd("Tester", "").unwrap().body).unwrap(),
            Some(RaidUpdate::Motd {
                text: String::new()
            })
        );
        assert_eq!(
            decode(UPDATE_OPCODE, &note("Tester", "Friend", "").unwrap().body).unwrap(),
            Some(RaidUpdate::Note {
                name: "Friend".into(),
                text: String::new()
            })
        );
    }

    #[test]
    fn raid_text_rejects_oversize_nul_and_unterminated_fields() {
        assert!(motd("Tester", &"x".repeat(MOTD_TEXT - 1)).is_ok());
        assert!(motd("Tester", &"x".repeat(MOTD_TEXT)).is_err());
        assert!(note("Tester", "Friend", &"x".repeat(NOTE_TEXT - 1)).is_ok());
        assert!(note("Tester", "Friend", &"x".repeat(NOTE_TEXT)).is_err());
        for text in ["x\0y", "\0"] {
            assert!(motd("Tester", text).is_err());
            assert!(note("Tester", "Friend", text).is_err());
        }
        for (action, capacity) in [(35, MOTD_TEXT), (36, NOTE_TEXT)] {
            assert!(decode(UPDATE_OPCODE, &update(action, GENERAL, "Tester", "Friend")).is_err());
            let mut missing_nul = update(action, GENERAL + capacity, "Tester", "Friend");
            missing_nul[GENERAL..].fill(b'x');
            assert!(decode(UPDATE_OPCODE, &missing_nul).is_err());
        }
    }

    #[test]
    fn updates_read_by_their_action() {
        assert_eq!(
            decode(UPDATE_OPCODE, &update(20, 136, "Tester", "Leader")).unwrap(),
            Some(RaidUpdate::Invited {
                inviter: "Leader".into()
            })
        );
        let mut created = vec![0; 72];
        created[..4].copy_from_slice(&8u32.to_le_bytes());
        put(&mut created, PLAYER, "Leader");
        assert_eq!(
            decode(UPDATE_OPCODE, &created).unwrap(),
            Some(RaidUpdate::Created {
                leader: "Leader".into()
            })
        );
        let mut added = update(0, 140, "Friend", "Friend");
        added[132..136].copy_from_slice(&u32::MAX.to_le_bytes());
        added[136] = 2;
        added[137] = 30;
        assert_eq!(
            decode(UPDATE_OPCODE, &added).unwrap(),
            Some(RaidUpdate::Added(RaidMember {
                name: "Friend".into(),
                group: None,
                class: 2,
                level: 30,
                group_leader: false,
            }))
        );
        added[132..136].copy_from_slice(&3u32.to_le_bytes());
        added[138] = 1;
        assert!(matches!(
            decode(UPDATE_OPCODE, &added).unwrap(),
            Some(RaidUpdate::Added(RaidMember {
                group: Some(3),
                group_leader: true,
                ..
            }))
        ));
        assert_eq!(
            decode(UPDATE_OPCODE, &update(1, 136, "Friend", "Friend")).unwrap(),
            Some(RaidUpdate::Removed {
                member: "Friend".into()
            })
        );
        assert_eq!(
            decode(UPDATE_OPCODE, &update(5, 136, "Tester", "Tester")).unwrap(),
            Some(RaidUpdate::Disbanded)
        );
        assert_eq!(
            decode(UPDATE_OPCODE, &update(30, 388, "Leader", "Leader")).unwrap(),
            Some(RaidUpdate::Leader {
                name: "Leader".into()
            })
        );
        assert_eq!(
            decode(UPDATE_OPCODE, &update(17, 136, "Leader", "Leader")).unwrap(),
            Some(RaidUpdate::Locked {
                locked: true,
                by: "Leader".into()
            })
        );
        assert_eq!(
            decode(UPDATE_OPCODE, &update(18, 136, "Tester", "Tester")).unwrap(),
            Some(RaidUpdate::Locked {
                locked: false,
                by: "Tester".into()
            })
        );
        // The zone-in marker is unread; effective leadership replaces its own fact.
        assert_eq!(
            decode(UPDATE_OPCODE, &update(10, 136, "Tester", "Tester")).unwrap(),
            None
        );
        assert_eq!(
            decode(UPDATE_OPCODE, &update(14, 388, "Tester", "Tester")).unwrap(),
            Some(RaidUpdate::Leadership {
                ranks: Some(delegation::Ranks {
                    main_assist: 0,
                    mark_npc: 0
                })
            })
        );
        assert!(decode(UPDATE_OPCODE, &added[..138]).is_err());
        assert!(decode(UPDATE_OPCODE, &update(20, 100, "Tester", "Leader")).is_err());
        assert_eq!(decode(0x1234, &added).unwrap(), None);
    }
}
