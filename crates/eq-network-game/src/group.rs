//! Groups: inviting a player, joining or declining an invitation, leaving or
//! disbanding, and the server's word on who is in the player's group.
//!
//! Layout reference: the Titanium opcodes (`utils/patches/patch_Titanium.conf`)
//! and `EQEmu`'s group structs (`GroupInvite_Struct`, `GroupGeneric_Struct`,
//! `GroupCancel_Struct` in `common/patches/titanium_structs.h`, and
//! `GroupJoin_Struct`, `GroupUpdate_Struct` and `GroupUpdate2_Struct` in
//! `common/eq_packet_structs.h`, which the Titanium patch sends unchanged, so
//! they arrive longer than the Titanium client's own); the rules are
//! `Client::Handle_OP_GroupInvite2`, `Handle_OP_GroupFollow2`,
//! `Handle_OP_GroupCancelInvite` and `Handle_OP_GroupDisband`
//! (`zone/client_packet.cpp`), `Client::GroupFollow` (`zone/client.cpp`),
//! which tells the inviter they formed the group, `Group::AddMember`,
//! `DelMember`, `ChangeLeader` and `DisbandGroup` (`zone/groups.cpp`), and
//! `ZoneDatabase::RefreshGroupFromDB` (`zone/zonedb.cpp`), which sends the
//! full list.
//!
//! The `EQMac` client's packets have the same layouts but their own opcodes
//! (TAKP `utils/patches/patch_Mac.conf`, whose opcodes are listed with their
//! bytes swapped; its `common/patches/mac.cpp` translates none of these): the
//! same structs in TAKP's `common/eq_packet_structs.h` and the same update
//! actions, but for an invitation 65 bytes longer (`GroupInvite_Struct`,
//! 193 bytes, which TAKP's `Handle_OP_GroupInvite2` requires and passes on
//! to the invitee unchanged).
use crate::command::EncodedCommand;
use crate::read::{between, byte, word};
use anyhow::{ensure, Result};
use serde::Serialize;
use std::num::NonZeroU64;

/// `OP_GroupInvite`: an invitation, either way.
pub const INVITE_OPCODE: u16 = 0x1b48;
/// `OP_GroupInvite2`, which the server also takes as an invitation.
pub const INVITE2_OPCODE: u16 = 0x12d6;
/// `OP_GroupFollow`: joining the inviter's group; the server repeats it to
/// the inviter.
pub const FOLLOW_OPCODE: u16 = 0x7bc7;
/// Titanium's acceptance of an invitation to an existing group.
pub const FOLLOW2_OPCODE: u16 = 0x42c9;
/// `OP_GroupCancelInvite`: declining an invitation; the server passes it on
/// to the inviter.
pub const CANCEL_OPCODE: u16 = 0x1f27;
/// `OP_GroupDisband`: leaving, removing a member or disbanding.
pub const DISBAND_OPCODE: u16 = 0x0e76;
/// `OP_GroupUpdate`: the server's word on the group.
pub const UPDATE_OPCODE: u16 = 0x2dd6;

/// `EQMac`'s `OP_GroupInvite` (0x203e swapped).
pub const EQMAC_INVITE_OPCODE: u16 = 0x3e20;
/// `EQMac`'s `OP_GroupInvite2` (0x4040), which TAKP passes on as
/// `OP_GroupInvite`.
pub const EQMAC_INVITE2_OPCODE: u16 = 0x4040;
/// `EQMac`'s `OP_GroupFollow` (0x203d swapped).
pub const EQMAC_FOLLOW_OPCODE: u16 = 0x3d20;
/// `EQMac`'s `OP_GroupCancelInvite` (0x4041 swapped).
pub const EQMAC_CANCEL_OPCODE: u16 = 0x4140;
/// `EQMac`'s `OP_GroupDisband` (0x4044 swapped).
pub const EQMAC_DISBAND_OPCODE: u16 = 0x4440;
/// `EQMac`'s `OP_GroupUpdate` (0x2026 swapped).
pub const EQMAC_UPDATE_OPCODE: u16 = 0x2620;
/// How much longer `EQMac`'s invitation is than its two names.
const EQMAC_INVITE_TAIL: usize = 65;

/// The length of each name's field.
const NAME: usize = 64;
/// Where an update's parts lie: its action, the name of the one it is sent
/// to, the member it names (or the five members of a full update) and, in a
/// full update, the leader.
const ACTION: usize = 0;
const MEMBER: usize = 68;
const LEADER: usize = 388;
/// How many other members a full update lists.
const MEMBERS: usize = 5;

/// The update actions (`EQEmu`'s `groupAct*`).
const JOINED: u32 = 0;
const LEFT: u32 = 1;
const DISBANDED: u32 = 6;
const UPDATED: u32 = 7;
const NEW_LEADER: u32 = 8;
const FIRST_INVITE: u32 = 9;
const LEADERSHIP: u32 = 10;
/// Disband with a message (native Titanium action 5). `EQMac` also uses a
/// distinct short form, interpreted separately below.
const OUT_QUIETLY: u32 = 5;

/// Session-local consent identity, scoped by the command's admission.
/// It is never transmitted to or assigned by the game server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct InvitationId(NonZeroU64);

impl InvitationId {
    /// A nonzero local generation; raw codec offers have no identity.
    #[must_use]
    pub const fn new(generation: u64) -> Option<Self> {
        match NonZeroU64::new(generation) {
            Some(value) => Some(Self(value)),
            None => None,
        }
    }

    /// The monotonically assigned local generation.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

/// Which invitation the server sent. Titanium answers the two differently.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum InvitationKind {
    /// The inviter is forming a group.
    Initial,
    /// The inviter already leads a group.
    Existing,
}

/// A native refusal of an additional incoming invitation (0x49d654).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum InvitationRefusal {
    /// An invitation is already awaiting an answer.
    Waiting,
    /// Grouped, or an accepted invitation is still awaiting group news.
    Unavailable,
}

impl InvitationRefusal {
    /// Native reason byte, not a membership assertion.
    #[must_use]
    pub const fn code(self) -> u8 {
        match self {
            Self::Waiting => 1,
            Self::Unavailable => 2,
        }
    }
}

/// The ordinary Titanium client's group requests, used by P99 independently
/// of `EQEmu`'s compatibility path. Native senders: 0x49d3cc, 0x49d7b6 and
/// 0x49d8bd. Submission never establishes membership.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TitaniumRequest {
    /// Invite by name; a known leader uses the existing-group opcode.
    Invite {
        /// The invited player.
        player: String,
        /// Whether authoritative state names the sender as leader.
        leading: bool,
    },
    /// Answer the retained invitation, without changing its kind.
    Follow {
        /// Who sent the retained invitation.
        inviter: String,
        /// Which native acceptance the invitation requires.
        kind: InvitationKind,
    },
    /// Explicitly decline, with native reason 3.
    Decline {
        /// Who sent the retained invitation.
        inviter: String,
    },
    /// Refuse an additional incoming invitation without replacing consent.
    Refuse {
        /// Who sent the additional invitation.
        inviter: String,
        /// Established ordinary native refusal only.
        reason: InvitationRefusal,
    },
    /// Leave; both name fields name the player.
    Leave,
}

/// Encode only established ordinary Titanium group actions.
///
/// # Errors
/// Rejects names their fields cannot hold.
pub fn titanium(request: &TitaniumRequest, player: &str) -> Result<EncodedCommand> {
    match request {
        TitaniumRequest::Invite {
            player: invitee,
            leading,
        } => Ok(EncodedCommand {
            opcode: if *leading {
                INVITE2_OPCODE
            } else {
                INVITE_OPCODE
            },
            body: names(invitee, player)?,
        }),
        TitaniumRequest::Follow { inviter, kind } => Ok(EncodedCommand {
            opcode: match kind {
                InvitationKind::Initial => FOLLOW_OPCODE,
                InvitationKind::Existing => FOLLOW2_OPCODE,
            },
            body: names(inviter, player)?,
        }),
        TitaniumRequest::Decline { inviter } | TitaniumRequest::Refuse { inviter, .. } => {
            let mut body = names(inviter, player)?;
            body.push(match request {
                TitaniumRequest::Refuse { reason, .. } => reason.code(),
                _ => 3,
            });
            Ok(EncodedCommand {
                opcode: CANCEL_OPCODE,
                body,
            })
        }
        TitaniumRequest::Leave => disband(player),
    }
}

/// News of groups: the server's word, and what the session sent for the
/// player, which the server does not answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum GroupUpdate {
    /// Effective Health of Target's Target rank (Titanium table ID 14) for this
    /// group. Apply only to the current roster, never as a purchased rank.
    TargetsTargetRank {
        /// The raw rank, including zero. None withdraws unavailable authority.
        rank: Option<u32>,
    },
    /// The session invited a player to the player's group.
    Inviting {
        /// Who was invited.
        player: String,
    },
    /// The session submitted the player's acceptance. Membership is still
    /// unknown until the server reports it.
    Following {
        /// Who invited the player.
        inviter: String,
    },
    /// The session declined the inviter's invitation for the player.
    Declining {
        /// Who invited the player.
        inviter: String,
    },
    /// Someone invited the player to their group.
    Invited {
        /// Who invited them.
        inviter: String,
        /// Who the packet invites.
        player: String,
        /// The invitation's native acceptance form.
        kind: InvitationKind,
        /// Assigned by the admission's group owner; None at the raw codec
        /// boundary. This local consent identity never enters a game packet.
        id: Option<InvitationId>,
    },
    /// The server reported initial group formation, naming its leader.
    Formed {
        /// Explicit leader name; never inferred from a local submission.
        leader: String,
    },
    /// The one the player invited joined.
    Accepted {
        /// Who joined.
        member: String,
    },
    /// The one the player invited declined.
    Declined {
        /// Who declined.
        member: String,
        /// The server's reason byte, including values not interpreted here.
        reason: u8,
    },
    /// Someone joined the player's group.
    Joined {
        /// Who joined.
        member: String,
    },
    /// Someone left the player's group, or the player did.
    Left {
        /// Who left.
        member: String,
    },
    /// The player's group as the server lists it.
    Members {
        /// Its leader.
        leader: String,
        /// The other members, without the player.
        members: Vec<String>,
    },
    /// The group has a new leader.
    Leader {
        /// The new leader.
        name: String,
    },
    /// The player's group was disbanded.
    Disbanded,
}

/// The text of a name field: its bytes up to the first NUL.
fn name(body: &[u8], at: usize) -> Result<String, crate::read::Short> {
    let field = crate::read::span(body, at, NAME)?;
    Ok(String::from_utf8_lossy(crate::read::until_nul(field)).into_owned())
}

fn invitation_name(body: &[u8], at: usize) -> Result<String> {
    let field = between(body, at, at + NAME)?;
    let Some(end) = field.iter().position(|byte| *byte == 0) else {
        anyhow::bail!("unterminated group invitation name");
    };
    ensure!(end > 0, "empty group invitation name");
    let text = between(field, 0, end)?;
    ensure!(text.is_ascii(), "non-ASCII group invitation name");
    ensure!(
        !text.iter().any(u8::is_ascii_control),
        "control character in group invitation name"
    );
    Ok(String::from_utf8_lossy(text).into_owned())
}

/// Two names, each in its own 64-byte field.
#[expect(
    clippy::indexing_slicing,
    reason = "the length checks above keep each text inside the buffer this function sized"
)]
fn names(first: &str, second: &str) -> Result<Vec<u8>> {
    let mut body = vec![0; NAME * 2];
    for (at, text) in [(0, first), (NAME, second)] {
        ensure!(
            !text.is_empty() && text.len() < NAME && !text.as_bytes().contains(&0),
            "a group packet's name must be 1 to 63 bytes"
        );
        body[at..at + text.len()].copy_from_slice(text.as_bytes());
    }
    Ok(body)
}

/// Titanium's admission profile lists six names including the player, then
/// the leader. `EQEmu`'s Titanium `PlayerProfile_Struct` gives offsets 13280 and
/// 13664; native 0x4b925c/0x458738 consume saved members and explicit leaders
/// separately. An absent leader remains unknown, never inferred from order.
///
/// # Errors
/// Rejects profiles too short for those fields.
pub fn titanium_profile(body: &[u8]) -> Result<Option<GroupUpdate>> {
    ensure!(body.len() >= 19592, "truncated Titanium profile group");
    let player = invitation_name(body, 12940)?;
    let Some(GroupUpdate::Members { members, .. }) =
        profile_members(between(body, 13280, 13664)?, &player)
    else {
        return Ok(Some(GroupUpdate::Disbanded));
    };
    Ok(Some(GroupUpdate::Members {
        leader: name(body, 13664)?,
        members,
    }))
}

/// Invites a player, by name, to the inviter's group.
///
/// # Errors
/// Rejects a name its field cannot hold.
pub fn invite(player: &str, inviter: &str) -> Result<EncodedCommand> {
    Ok(EncodedCommand {
        opcode: INVITE_OPCODE,
        body: names(player, inviter)?,
    })
}

/// Joins the inviter's group.
///
/// # Errors
/// Rejects a name its field cannot hold.
pub fn follow(inviter: &str, player: &str) -> Result<EncodedCommand> {
    Ok(EncodedCommand {
        opcode: FOLLOW_OPCODE,
        body: names(inviter, player)?,
    })
}

/// Emulator-compatible decline. Its uninterpreted last byte stays zero;
/// the native explicit reason is encoded by [`titanium`] separately.
///
/// # Errors
/// Rejects a name its field cannot hold.
pub fn decline(inviter: &str, player: &str) -> Result<EncodedCommand> {
    let mut body = names(inviter, player)?;
    body.push(0);
    Ok(EncodedCommand {
        opcode: CANCEL_OPCODE,
        body,
    })
}

/// Leaves the group, or, as its leader, removes the member the server has
/// as the player's target or disbands the group when there is none: the
/// server decides by its own idea of the target, and the packet names the
/// player in both fields so that, without one, it is the player who leaves.
///
/// # Errors
/// Rejects a name its field cannot hold.
pub fn disband(player: &str) -> Result<EncodedCommand> {
    Ok(EncodedCommand {
        opcode: DISBAND_OPCODE,
        body: names(player, player)?,
    })
}

/// The packets the `EQMac` client sends for the same requests, with its own
/// opcodes. The program invites with `OP_GroupInvite` (0x203e), or with
/// `OP_GroupInvite2` (0x4040) when the player leads a group already (from
/// the program, TAKP Batch 1 R9b); the session calls a player whose group's
/// leader it was never told the leader of no leader. Its invitation carries
/// 65 more bytes: an empty string at 128, nothing at 129 to 191, and at 192
/// a byte of the player's spawn that is likely its player-versus-player flag (unsure). They
/// go as 0: `EQMacEmu` takes both opcodes alike and passes the body to the
/// invitee unread (`zone/client_packet.cpp` `Handle_OP_GroupInvite2`,
/// Settle results S5).
///
/// # Errors
/// Rejects a name its field cannot hold.
pub fn eqmac_invite(player: &str, inviter: &str, leading: bool) -> Result<EncodedCommand> {
    let mut body = names(player, inviter)?;
    body.resize(NAME * 2 + EQMAC_INVITE_TAIL, 0);
    Ok(EncodedCommand {
        opcode: if leading {
            EQMAC_INVITE2_OPCODE
        } else {
            EQMAC_INVITE_OPCODE
        },
        body,
    })
}

/// `EQMac`'s joining of the inviter's group.
///
/// # Errors
/// Rejects a name its field cannot hold.
pub fn eqmac_follow(inviter: &str, player: &str) -> Result<EncodedCommand> {
    Ok(EncodedCommand {
        opcode: EQMAC_FOLLOW_OPCODE,
        ..follow(inviter, player)?
    })
}

/// `EQMac`'s declining of an invitation.
///
/// # Errors
/// Rejects a name its field cannot hold.
pub fn eqmac_decline(inviter: &str, player: &str) -> Result<EncodedCommand> {
    Ok(EncodedCommand {
        opcode: EQMAC_CANCEL_OPCODE,
        ..decline(inviter, player)?
    })
}

/// `EQMac`'s leaving or disbanding, decided by the server as Titanium's is.
///
/// # Errors
/// Rejects a name its field cannot hold.
pub fn eqmac_disband(player: &str) -> Result<EncodedCommand> {
    Ok(EncodedCommand {
        opcode: EQMAC_DISBAND_OPCODE,
        ..disband(player)?
    })
}

/// Decodes an `EQMac` group packet from the server, read as Titanium's of
/// the same layout; None for any other opcode.
///
/// Two things TAKP sends say nothing new: the empty acceptance it sends as
/// each zone admits a player in no group (`zone/client_packet.cpp`
/// `CompleteConnect`), which the profile's empty group places have already
/// said, and the quiet way out naming no one (`eqmac_update`).
///
/// # Errors
/// Rejects a packet too short for its fields.
pub fn decode_eqmac(opcode: u16, body: &[u8]) -> Result<Option<GroupUpdate>> {
    let titanium = match opcode {
        EQMAC_INVITE_OPCODE | EQMAC_INVITE2_OPCODE => INVITE_OPCODE,
        EQMAC_FOLLOW_OPCODE if body.is_empty() => return Ok(None),
        EQMAC_FOLLOW_OPCODE => FOLLOW_OPCODE,
        EQMAC_CANCEL_OPCODE => CANCEL_OPCODE,
        EQMAC_UPDATE_OPCODE => return eqmac_update(body),
        _ => return Ok(None),
    };
    decode(titanium, body)
}

/// An `EQMac` `OP_GroupUpdate`: Titanium's, and a quiet way out
/// (`GroupGeneric_Struct2`: the member, then a string for the client to
/// show). Naming the player, it removes them from their group with the line
/// this crate's `Left` stands for (TAKP `Group::DelMember`, string 12001).
/// Naming no one, it withdraws an invitation as the player answers it
/// (`Client::ClearGroupInvite`), which the session has already done, or
/// ends a group as it becomes part of a raid (`Group::DisbandGroup(true)`),
/// which waits for raids on `EQMac`.
fn eqmac_update(body: &[u8]) -> Result<Option<GroupUpdate>> {
    ensure!(body.len() >= MEMBER + NAME, "truncated group update");
    if action(body)? != OUT_QUIETLY {
        return update(body);
    }
    let member = name(body, MEMBER)?;
    Ok((!member.is_empty()).then_some(GroupUpdate::Left { member }))
}

/// What an update does, from a body long enough to hold it.
fn action(body: &[u8]) -> Result<u32, crate::read::Short> {
    word(body, ACTION)
}

/// The player's group as the `EQMac` profile lists it, in its six places of
/// 64 bytes, the player among them: the other members, with the leader
/// unknown, or None outside a group. TAKP fills these places as each zone
/// admits a grouped player (`Group::UpdatePlayer`) and names the leader only
/// afterwards (`ZoneDatabase::RefreshGroupLeaderFromDB`).
#[must_use]
pub fn profile_members(places: &[u8], player: &str) -> Option<GroupUpdate> {
    let members: Vec<String> = places
        .as_chunks::<NAME>()
        .0
        .iter()
        .filter_map(|place| name(place, 0).ok())
        .filter(|member| !member.is_empty() && !member.eq_ignore_ascii_case(player))
        .collect();
    (!members.is_empty()).then(|| GroupUpdate::Members {
        leader: String::new(),
        members,
    })
}

/// Decodes a Titanium group packet from the server; None for any other
/// opcode or unrecognized action. A roster packet's supplemental leadership
/// news follows the roster in the full Titanium message stream.
///
/// # Errors
/// Rejects a packet too short for its fields.
pub fn decode(opcode: u16, body: &[u8]) -> Result<Option<GroupUpdate>> {
    Ok(match opcode {
        INVITE_OPCODE | INVITE2_OPCODE => {
            ensure!(body.len() >= NAME * 2, "truncated group invitation");
            Some(GroupUpdate::Invited {
                inviter: invitation_name(body, NAME)?,
                player: invitation_name(body, 0)?,
                kind: if opcode == INVITE_OPCODE {
                    InvitationKind::Initial
                } else {
                    InvitationKind::Existing
                },
                id: None,
            })
        }
        FOLLOW_OPCODE => {
            ensure!(body.len() >= NAME * 2, "truncated group acceptance");
            Some(GroupUpdate::Accepted {
                member: name(body, NAME)?,
            })
        }
        CANCEL_OPCODE => {
            ensure!(body.len() > NAME * 2, "truncated group decline");
            Some(GroupUpdate::Declined {
                member: name(body, NAME)?,
                reason: byte(body, NAME * 2)?,
            })
        }
        UPDATE_OPCODE if body.len() >= MEMBER + NAME && action(body)? == LEADERSHIP => {
            Some(targets_target_rank(body, MEMBER + NAME))
        }
        UPDATE_OPCODE => update(body)?,
        _ => None,
    })
}

/// The group bank starts after the two names or the full list. Only the
/// packed common structures establish complete replacements: 64 rank bytes,
/// 196 reserved bytes, a four-byte marker and a 56-byte tail. A 768-byte
/// native read span and the old 836-byte offset comment do not establish
/// alternate packet lengths. Leave those rosters readable without a grant.
fn targets_target_rank(body: &[u8], bank: usize) -> GroupUpdate {
    const TAIL: usize = 64 + 196 + 4 + 56;
    GroupUpdate::TargetsTargetRank {
        rank: if body.len() == bank + TAIL {
            word(body, bank + 14 * 4).ok()
        } else {
            None
        },
    }
}

/// The standalone action is already the rank event, unless even its header
/// failed. A failed replacement must withdraw the previous effective rank.
pub(crate) fn supplemental_rank(body: &[u8]) -> Option<GroupUpdate> {
    let bank = match action(body).ok()? {
        UPDATED => LEADER + NAME,
        LEFT | NEW_LEADER | FIRST_INVITE => MEMBER + NAME,
        LEADERSHIP if body.len() < MEMBER + NAME => MEMBER + NAME,
        _ => return None,
    };
    Some(targets_target_rank(body, bank))
}

/// An `OP_GroupUpdate`, by its action.
fn update(body: &[u8]) -> Result<Option<GroupUpdate>> {
    ensure!(body.len() >= MEMBER + NAME, "truncated group update");
    Ok(match action(body)? {
        JOINED => Some(GroupUpdate::Joined {
            member: name(body, MEMBER)?,
        }),
        LEFT => Some(GroupUpdate::Left {
            member: name(body, MEMBER)?,
        }),
        NEW_LEADER => Some(GroupUpdate::Leader {
            name: name(body, MEMBER)?,
        }),
        DISBANDED => Some(GroupUpdate::Disbanded),
        OUT_QUIETLY => {
            // Native 0x458738 also reads the message word at 448. EQMac's
            // different 136-byte form must not enter this Titanium path.
            ensure!(body.len() >= 452, "truncated Titanium group disband");
            Some(GroupUpdate::Disbanded)
        }
        // Sent to the inviter alone, naming them as the member: the first
        // to join formed the group with them.
        FIRST_INVITE => Some(GroupUpdate::Formed {
            leader: name(body, MEMBER)?,
        }),
        UPDATED => {
            ensure!(body.len() >= LEADER + NAME, "truncated group list");
            Some(GroupUpdate::Members {
                leader: name(body, LEADER)?,
                members: (0..MEMBERS)
                    .map(|place| name(body, MEMBER + place * NAME))
                    .filter(|member| !matches!(member, Ok(member) if member.is_empty()))
                    .collect::<Result<_, _>>()?,
            })
        }
        _ => None,
    })
}

/// What the player asks of their group. Each arrives under one
/// [`Stamp`](crate::stamp::Stamp) in a [`Stamped`](crate::stamp::Stamped)
/// envelope; none grows stale with age.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GroupCommand {
    /// Invite a player into the player's group, by name: `/invite`.
    Invite {
        /// Who is invited.
        name: String,
    },
    /// Ask to join the displayed invitation's group: `/follow`.
    Follow {
        /// The inviter shown when the player chose to accept.
        inviter: String,
        /// Identity of that displayed invitation; None authorizes no answer.
        invitation_id: Option<InvitationId>,
    },
    /// Decline the invitation waiting for an answer.
    Decline {
        /// The inviter shown when the player chose to decline.
        inviter: String,
        /// Identity of that displayed invitation; None authorizes no answer.
        invitation_id: Option<InvitationId>,
    },
    /// Leave the group, or, as its leader, remove the targeted member or
    /// disband it, as the server decides; with an invitation waiting,
    /// decline it: `/disband`.
    Disband,
}

impl GroupCommand {
    /// The command's name, without any payload, for diagnostics.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Invite { .. } => "InviteToGroup",
            Self::Follow { .. } => "FollowGroup",
            Self::Decline { .. } => "DeclineGroup",
            Self::Disband => "Disband",
        }
    }
}

/// A group request the session refused, for one admission in an
/// [`Admitted`](crate::stamp::Admitted) envelope.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum GroupAnswer {
    /// A group request was not sent, and why.
    Refused {
        /// Why not.
        reason: String,
        /// The official client's own words for this refusal, as an
        /// `eqstr_us.txt` string ID, for a host with the installed strings;
        /// `reason` says the same in this library's words.
        string_id: Option<u32>,
    },
}

#[cfg(test)]
mod tests;
