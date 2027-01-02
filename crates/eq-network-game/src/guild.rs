//! The player's guild: its member list, its members' changes and
//! invitations.
//!
//! `EQEmu` sends a player their guild's whole member list
//! (`OP_GuildMemberList`) on entry when its login or list-dirty flag calls
//! for one, when their list is out of
//! date, as they join, and as they reload their interface; after the
//! reload, it also sends them a record for each guild member online then,
//! with the zone they are in (`OP_GuildMemberUpdate`). As the world
//! tells of a change, it sends the guild's members in the zone a member
//! entering a zone or leaving the game (`OP_GuildMemberUpdate`), joining
//! (`OP_GuildMemberAdd`, or the whole list where a member's is out of
//! date), and leaving (`OP_GuildMemberDelete`); a member's new level,
//! public note, and rank and flags (`OP_GuildMemberLevel`,
//! `OP_GuildMemberPublicNote` and `OP_GuildMemberRankAltBanker`); and the
//! guild's end (`OP_GuildDeleteGuild`). In the guild hall, it sends a
//! player their own banker flag as it changes (`OP_SetGuildRank`). Nothing
//! in `EQEmu` sends `OP_GuildMemberDetails`, `OP_GuildMemberRename` or
//! `OP_GuildRenameGuild` today, `#guild rename` included; they are read as
//! their layouts say.
//!
//! Every server passes an invitation (`OP_GuildInvite`) from the inviter's
//! client to the player invited: to join, to a player in no guild, or to
//! take a higher rank, to a member. Nothing here answers one yet. TAKP and
//! Quarm send the guild's members in the zone a member's removal
//! (`OP_GuildRemove`) only when the removal fails, with a line saying it
//! succeeded; it reads as what it says, so it is no proof of the roster.
//!
//! Guild numbers name guilds from the guild list ([`crate::listing`]). The
//! session passes each update to the host. Its command worker keeps only
//! canonical member names, including across a transfer bound to the same
//! character, guild and offered destination; rank and membership changes
//! still require server evidence.
//!
//! Ranks are Titanium's three ([`GuildRank`](crate::listing::GuildRank)),
//! onto which `EQEmu`'s encoders map its own eight; TAKP and Quarm number
//! theirs the same.
//!
//! Layout reference: `EQEmu`'s Titanium `GuildMembers_Struct`,
//! `GuildMemberEntry_Struct`, `GuildMemberAdd_Struct`,
//! `GuildMemberRank_Struct` and `GuildSetRank_Struct`
//! (`common/patches/titanium_structs.h`), which Titanium's encoders fill
//! (`common/patches/titanium.cpp`); and `GuildMemberUpdate_Struct`,
//! `GuildMemberDetails_Struct`, `GuildMemberDelete_Struct`,
//! `GuildMemberLevel_Struct`, `GuildMemberPublicNote_Struct`,
//! `GuildRenameMember_Struct`, `GuildRenameGuild_Struct` and
//! `GuildDelete_Struct` (`common/eq_packet_structs.h`), which Titanium's
//! wire carries as built, as it does `GuildCommand_Struct`; and TAKP's and
//! Quarm's `GuildCommand_Struct` and `GuildRemove_Struct`
//! (`common/eq_packet_structs.h`). The member list comes from
//! `ZoneGuildManager::MakeGuildMembers` (`zone/guild_mgr.cpp`) by
//! `Client::SendGuildMembersList` and `Client::SendGuildMembers`, the
//! changes by the senders in `zone/guild.cpp` from
//! `ZoneGuildManager::ProcessWorldPacket`, and `OP_SetGuildRank` by
//! `Client::RefreshGuildInfo`; the invitations and removals pass through
//! `Client::Handle_OP_GuildInvite` and TAKP's and Quarm's
//! `Client::Handle_OP_GuildRemove` (`zone/client_packet.cpp`).
use crate::read::{between, half, rest, word};
use crate::{listing::GuildRank, world::until_nul};
use anyhow::{bail, ensure, Context, Result};
use serde::Serialize;

/// `OP_GuildMemberList`: the guild's members (Titanium).
pub const MEMBER_LIST_OPCODE: u16 = 0x147d;
/// `OP_GuildMemberUpdate`: a member entered a zone or left the game; and
/// `OP_GuildMemberDetails`, which shares its number (Titanium).
pub const MEMBER_UPDATE_OPCODE: u16 = 0x0f4d;
/// `OP_GuildMemberAdd`: a player joined the guild (Titanium).
pub const MEMBER_ADD_OPCODE: u16 = 0x754e;
/// `OP_GuildMemberDelete`: a member left the guild (Titanium).
pub const MEMBER_DELETE_OPCODE: u16 = 0x712a;
/// `OP_GuildMemberLevel`: a member's new level (Titanium).
pub const MEMBER_LEVEL_OPCODE: u16 = 0x461a;
/// `OP_GuildMemberPublicNote`: a member's new public note (Titanium).
pub const MEMBER_NOTE_OPCODE: u16 = 0x32cf;
/// `OP_GuildMemberRankAltBanker`: a member's rank and flags; and
/// `OP_SetGuildRank`, the player's own, which shares its number (Titanium).
pub const MEMBER_RANK_OPCODE: u16 = 0x6966;
/// `OP_GuildMemberRename`: a member's new name (Titanium).
pub const MEMBER_RENAME_OPCODE: u16 = 0x7c59;
/// `OP_GuildRenameGuild`: the guild's new name (Titanium).
pub const RENAME_OPCODE: u16 = 0x4cc7;
/// `OP_GuildDeleteGuild`: the guild was disbanded (Titanium).
pub const DISBAND_OPCODE: u16 = 0x3230;
/// `OP_GuildInvite`: an invitation to join the guild or take a higher
/// rank in it (Titanium).
pub const INVITE_OPCODE: u16 = 0x18b7;
/// `EQMac`'s `OP_GuildInvite`.
pub const EQMAC_INVITE_OPCODE: u16 = 0x1741;
/// `EQMac`'s `OP_GuildRemove`: a member's removal, which TAKP and Quarm
/// send only when it fails.
pub const EQMAC_REMOVE_OPCODE: u16 = 0x1941;

/// The smallest member in the list: an empty name and note.
const MEMBER_LEAST: usize = 42;
/// A name's field.
pub(crate) const NAME: usize = 64;
/// A public note's field.
pub(crate) const NOTE: usize = 256;
/// `OP_GuildMemberUpdate`'s record, and `OP_GuildMemberDetails`'.
const UPDATE_LENGTH: usize = 76;
const DETAILS_LENGTH: usize = 80;
/// `OP_GuildMemberAdd`'s record after Titanium's encoder.
const ADD_LENGTH: usize = 92;
/// The record of both messages numbered 0x6966 after Titanium's encoders.
const RANK_LENGTH: usize = 80;
/// The invitation's record on both generations, and `EQMac`'s removal's.
pub(crate) const COMMAND_LENGTH: usize = 136;
/// The banker word's bits: the low one for a banker, the next for an alt.
pub(crate) const BANKER: u32 = 1;
pub(crate) const ALT: u32 = 2;

/// News of the player's guild.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum GuildUpdate {
    /// The guild's members, in full.
    Members(Vec<GuildMember>),
    /// Where a member is: one who entered a zone or left the game, or after
    /// an interface reload each member online, from `OP_GuildMemberUpdate`;
    /// or from `OP_GuildMemberDetails`, which nothing in `EQEmu` sends
    /// today.
    MemberLocation {
        /// The guild.
        guild_id: u32,
        /// The member.
        name: String,
        /// The zone they entered or are in; None as they leave the game.
        zone_id: Option<u16>,
        /// When they were last seen, in seconds since 1970.
        last_on: u32,
    },
    /// A player joined the guild.
    MemberAdded {
        /// The guild.
        guild_id: u32,
        /// The new member.
        name: String,
        /// Their level.
        level: u32,
        /// Their class number.
        class: u32,
        /// Their rank.
        rank: GuildRank,
        /// The zone they are in; None while offline.
        zone_id: Option<u16>,
        /// When they were last on, in seconds since 1970.
        last_on: u32,
    },
    /// A member left the guild, or was removed from it. On `EQMac`, TAKP
    /// and Quarm send it only when a removal fails, with a line saying it
    /// succeeded: it says what the official client is told, which is no
    /// proof of the roster.
    MemberRemoved {
        /// The guild.
        guild_id: u32,
        /// The member.
        name: String,
    },
    /// A member's new level.
    MemberLevel {
        /// The guild.
        guild_id: u32,
        /// The member.
        name: String,
        /// Their level.
        level: u32,
    },
    /// A member's new public note.
    MemberNote {
        /// The guild.
        guild_id: u32,
        /// The member.
        name: String,
        /// Their note.
        note: String,
    },
    /// A member's rank and flags, from `OP_GuildMemberRankAltBanker`; or
    /// the player's own, from `OP_SetGuildRank`, which names no guild and
    /// sets no alt flag.
    MemberRank {
        /// The guild; None from `OP_SetGuildRank`.
        guild_id: Option<u32>,
        /// The member.
        name: String,
        /// Their rank.
        rank: GuildRank,
        /// Whether they may use the guild bank.
        banker: bool,
        /// Whether they are another member's alternate character.
        alt: bool,
    },
    /// A member's new name, which nothing in `EQEmu` sends today.
    MemberRenamed {
        /// The guild.
        guild_id: u32,
        /// Their name before.
        old_name: String,
        /// Their name now.
        new_name: String,
    },
    /// The guild's new name, which nothing in `EQEmu` sends today.
    Renamed {
        /// The guild.
        guild_id: u32,
        /// Its name now.
        name: String,
    },
    /// The guild was disbanded.
    Disbanded {
        /// The guild.
        guild_id: u32,
    },
    /// An invitation to join the guild, to a player in no guild; or, to a
    /// member, to take a higher rank in it. Nothing answers it yet.
    Invite {
        /// Who invites.
        inviter: String,
        /// The guild.
        guild_id: u32,
        /// The rank offered.
        rank: GuildRank,
    },
}

/// A member of the player's guild, as the member list gives them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct GuildMember {
    /// Their name.
    pub name: String,
    /// Their level.
    pub level: u32,
    /// Their class number.
    pub class: u32,
    /// Their rank, as sent: `EQEmu` maps it twice when the member's
    /// character number is also the spawn number of a client older than
    /// `RoF` in the zone, so an officer can read as the leader and the leader
    /// as an officer (`ZoneGuildManager::MakeGuildMembers`).
    pub rank: GuildRank,
    /// Whether they may use the guild bank.
    pub banker: bool,
    /// Whether they are another member's alternate character.
    pub alt: bool,
    /// When they were last on, in seconds since 1970.
    pub last_on: u32,
    /// What they give the guild in tribute.
    pub tribute: GuildTribute,
    /// Their public note.
    pub note: String,
    /// The zone they are in; None while offline.
    pub zone_id: Option<u16>,
}

/// What a member gives their guild in tribute.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct GuildTribute {
    /// Whether their tribute goes to the guild.
    pub on: bool,
    /// How much they have given in all.
    pub total: u32,
    /// When they last gave, in seconds since 1970.
    pub last: u32,
}

/// What Titanium's guild messages say; None for other messages.
///
/// The six simplest are read here, every number in them 32 bits and every
/// name in 64 bytes, ended by a NUL within them: `OP_GuildMemberDelete`
/// (68 bytes), the guild and the member's name; `OP_GuildMemberLevel`
/// (72), those and the level; `OP_GuildMemberPublicNote` (324), those and
/// the note in 256 bytes; `OP_GuildMemberRename` (132), the guild, the
/// old name and the new; `OP_GuildRenameGuild` (68), the guild and its new
/// name; and `OP_GuildDeleteGuild` (4), the guild.
///
/// # Errors
/// Rejects malformed records of those messages.
pub(crate) fn titanium(opcode: u16, body: &[u8]) -> Result<Option<GuildUpdate>> {
    Ok(Some(match opcode {
        MEMBER_LIST_OPCODE => GuildUpdate::Members(titanium_members(body)?),
        MEMBER_UPDATE_OPCODE => member_location(body)?,
        MEMBER_ADD_OPCODE => member_added(body)?,
        MEMBER_RANK_OPCODE => member_rank(body)?,
        INVITE_OPCODE => invite(body)?,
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

/// Checks a record's length.
pub(crate) fn sized(body: &[u8], length: usize, what: &str) -> Result<()> {
    ensure!(body.len() == length, "invalid guild {what} length");
    Ok(())
}

/// A text field's text, which a NUL ends within the field.
pub(crate) fn field(bytes: &[u8], what: &str) -> Result<String> {
    ensure!(bytes.contains(&0), "guild {what} without its end");
    Ok(String::from_utf8_lossy(until_nul(bytes)).into_owned())
}

/// The name in the 64 bytes at `at`.
pub(crate) fn name(body: &[u8], at: usize) -> Result<String> {
    field(between(body, at, at + NAME)?, "name")
}

/// The guild in a 16-bit field.
pub(crate) fn short_guild(body: &[u8], at: usize) -> Result<u32, crate::read::Short> {
    half(body, at).map(u32::from)
}

/// A zone, None for 0: the member is offline.
pub(crate) fn zone(zone_id: u16) -> Option<u16> {
    (zone_id != 0).then_some(zone_id)
}

/// A zone sent in 32 bits.
pub(crate) fn wide_zone(body: &[u8], at: usize) -> Result<Option<u16>> {
    Ok(zone(
        u16::try_from(word(body, at)?).context("guild member's zone out of range")?,
    ))
}

/// Decodes `OP_GuildMemberUpdate` (76 bytes): the guild, 32 bits; the
/// member's name in 64 bytes, ended by a NUL within them; the zone they
/// entered or are in, 0 as they leave the game, and an instance `EQEmu`
/// sets to 0 for a change and to 1 for a member online after an interface
/// reload, each 16 bits; and when they were last seen, 32 bits.
/// `OP_GuildMemberDetails` shares its number at 80 bytes: the guild, the
/// name, the zone and when they were last on, each number 32 bits, then 1
/// while they are offline.
///
/// # Errors
/// Rejects another length, a name that fills its field, and a zone past
/// 16 bits.
fn member_location(body: &[u8]) -> Result<GuildUpdate> {
    let zone_id = match body.len() {
        UPDATE_LENGTH => zone(half(body, 68)?),
        DETAILS_LENGTH => {
            let online = word(body, 76)? == 0;
            wide_zone(body, 68)?.filter(|_| online)
        }
        _ => bail!("invalid guild member update length"),
    };
    Ok(GuildUpdate::MemberLocation {
        guild_id: word(body, 0)?,
        name: name(body, 4)?,
        zone_id,
        last_on: word(body, 72)?,
    })
}

/// Decodes `OP_GuildMemberAdd` (92 bytes after Titanium's encoder): the
/// guild, a word the encoder leaves zero, and the new member's level,
/// class, rank, zone and when they were last on, each 32 bits; then their
/// name in 64 bytes, ended by a NUL within them.
///
/// # Errors
/// Rejects a wrong length, a name that fills its field, and a zone past
/// 16 bits.
fn member_added(body: &[u8]) -> Result<GuildUpdate> {
    sized(body, ADD_LENGTH, "member add")?;
    Ok(GuildUpdate::MemberAdded {
        guild_id: word(body, 0)?,
        name: name(body, 28)?,
        level: word(body, 8)?,
        class: word(body, 12)?,
        rank: GuildRank::from_wire(word(body, 16)?),
        zone_id: wide_zone(body, 20)?,
        last_on: word(body, 24)?,
    })
}

/// Decodes the two messages numbered 0x6966 (80 bytes after Titanium's
/// encoders), which share one layout: the guild in
/// `OP_GuildMemberRankAltBanker` and 0 in `OP_SetGuildRank`, a word the
/// encoders leave zero, and the rank, each 32 bits; the member's name in
/// 64 bytes, ended by a NUL within them; and a word with 1 for a banker
/// and 2 for an alt, of which `OP_SetGuildRank` sets only the banker's.
///
/// # Errors
/// Rejects a wrong length and a name that fills its field.
fn member_rank(body: &[u8]) -> Result<GuildUpdate> {
    sized(body, RANK_LENGTH, "rank")?;
    let flags = word(body, 76)?;
    Ok(GuildUpdate::MemberRank {
        guild_id: crate::listing::guild(word(body, 0)?),
        name: name(body, 12)?,
        rank: GuildRank::from_wire(word(body, 8)?),
        banker: flags & BANKER != 0,
        alt: flags & ALT != 0,
    })
}

/// The member list's records: Titanium's, or `RoF2`'s with three words more
/// (one after the tribute switch, two after the zone).
#[derive(Clone, Copy)]
pub(crate) enum MemberLayout {
    /// `EQMac` and Titanium.
    Titanium,
    /// `RoF2`, which also puts the guild's number after the list's first name.
    #[cfg(feature = "rof2")]
    Rof2,
}

impl MemberLayout {
    /// The rank a record's number names: Titanium's 0, 1 and 2, or `RoF2`'s
    /// 5, 3 and 1.
    fn rank(self, wire: u32) -> GuildRank {
        match self {
            Self::Titanium => GuildRank::from_wire(wire),
            #[cfg(feature = "rof2")]
            Self::Rof2 => crate::rof2_guild::rank(wire),
        }
    }

    /// Whether the records are `RoF2`'s.
    const fn is_rof2(self) -> bool {
        match self {
            Self::Titanium => false,
            #[cfg(feature = "rof2")]
            Self::Rof2 => true,
        }
    }

    /// The fewest bytes a member takes, its two strings empty.
    const fn least(self) -> usize {
        if self.is_rof2() {
            MEMBER_LEAST + 12
        } else {
            MEMBER_LEAST
        }
    }
}

/// Reads the member list's fields in order; its numbers are big-endian.
struct Fields<'a>(&'a [u8], MemberLayout);

impl Fields<'_> {
    fn number(&mut self) -> Result<u32> {
        let (bytes, rest) = self
            .0
            .split_first_chunk::<4>()
            .context("guild member list ends inside a number")?;
        self.0 = rest;
        Ok(u32::from_be_bytes(*bytes))
    }

    fn short(&mut self) -> Result<u16> {
        let (bytes, rest) = self
            .0
            .split_first_chunk::<2>()
            .context("guild member list ends inside a number")?;
        self.0 = rest;
        Ok(u16::from_be_bytes(*bytes))
    }

    fn text(&mut self) -> Result<String> {
        let end = self
            .0
            .iter()
            .position(|byte| *byte == 0)
            .context("guild member list ends inside a name or note")?;
        let text = String::from_utf8_lossy(between(self.0, 0, end)?).into_owned();
        self.0 = rest(self.0, end + 1)?;
        Ok(text)
    }

    fn member(&mut self) -> Result<GuildMember> {
        let name = self.text()?;
        let level = self.number()?;
        let flags = self.number()?;
        let class = self.number()?;
        let rank = self.1.rank(self.number()?);
        let last_on = self.number()?;
        let on = self.number()? != 0;
        if self.1.is_rof2() {
            // A word `EQEmu`'s encoder leaves 0.
            self.number()?;
        }
        let total = self.number()?;
        let last = self.number()?;
        // A word EQEmu's encoder always sets to 1.
        self.number()?;
        let note = self.text()?;
        // The instance, which the encoder always sets to 0.
        self.short()?;
        let zone_id = self.short()?;
        if self.1.is_rof2() {
            // A word `EQEmu`'s encoder sets to 1, and one it leaves 0.
            self.number()?;
            self.number()?;
        }
        Ok(GuildMember {
            name,
            level,
            class,
            rank,
            banker: flags & BANKER != 0,
            alt: flags & ALT != 0,
            last_on,
            tribute: GuildTribute { on, total, last },
            note,
            zone_id: zone(zone_id),
        })
    }
}

/// Decodes Titanium's `OP_GuildMemberList`, every number big-endian: a
/// name and its NUL (the guild's, or the player's own on a reload), the
/// member count, then for each member their name and its NUL; their level,
/// a word with 1 for a banker and 2 for an alt, class, rank, when they
/// were last on, whether their tribute is on, its total and when they last
/// gave, and a word always 1, each 32 bits; their public note and its NUL;
/// and an instance always 0 and their zone, 0 while offline, each 16 bits.
///
/// # Errors
/// Rejects a list that ends inside a member, a name or note without its
/// end, and bytes past the last member.
fn titanium_members(body: &[u8]) -> Result<Vec<GuildMember>> {
    members(body, MemberLayout::Titanium)
}

/// Decodes a member list in either generation's records.
///
/// # Errors
/// Rejects a list that ends inside a member, a name or note without its
/// end, and bytes past the last member.
pub(crate) fn members(body: &[u8], layout: MemberLayout) -> Result<Vec<GuildMember>> {
    let mut fields = Fields(body, layout);
    fields.text()?;
    if layout.is_rof2() {
        // The guild's number, which the encoder leaves unset.
        fields.number()?;
    }
    let count = usize::try_from(fields.number()?)?;
    ensure!(
        count <= fields.0.len() / layout.least(),
        "guild member list shorter than its count"
    );
    let members = (0..count)
        .map(|_| fields.member())
        .collect::<Result<Vec<_>>>()?;
    ensure!(
        fields.0.is_empty(),
        "guild member list longer than its members"
    );
    Ok(members)
}

/// Decodes `OP_GuildInvite`, the same on both generations (136 bytes): the
/// invitee's name and the inviter's, each in 64 bytes and ended by a NUL
/// within them; the guild, 16 bits, which the servers fill in where the
/// inviter's client left it 0, and two bytes; and the rank offered, 32
/// bits.
///
/// # Errors
/// Rejects a wrong length and an inviter's name that fills its field.
pub(crate) fn invite(body: &[u8]) -> Result<GuildUpdate> {
    sized(body, COMMAND_LENGTH, "invitation")?;
    Ok(GuildUpdate::Invite {
        inviter: name(body, NAME)?,
        guild_id: short_guild(body, 2 * NAME)?,
        rank: GuildRank::from_wire(word(body, 2 * NAME + 4)?),
    })
}

/// Decodes `EQMac`'s `OP_GuildRemove` (136 bytes): the remover's name and
/// the removed member's, each in 64 bytes and ended by a NUL within them;
/// the guild, 16 bits, and two bytes; and a rank, 32 bits. TAKP and Quarm
/// leave the remover and the rank empty.
///
/// # Errors
/// Rejects a wrong length and a member's name that fills its field.
pub(crate) fn eqmac_removal(body: &[u8]) -> Result<GuildUpdate> {
    sized(body, COMMAND_LENGTH, "removal")?;
    Ok(GuildUpdate::MemberRemoved {
        guild_id: short_guild(body, 2 * NAME)?,
        name: name(body, NAME)?,
    })
}

/// `OP_GetGuildMOTD`: `/getguildmotd`, which the server answers with
/// [`MOTD_REPLY_OPCODE`] (Titanium; `EQEmu`'s `Client::Handle_OP_GetGuildMOTD`
/// reads nothing of its body).
pub const GET_MOTD_OPCODE: u16 = 0x7fec;
/// `OP_GetGuildMOTDReply`: the guild's message of the day as asked for,
/// which the official client shows whether or not it showed it before,
/// where an `OP_GuildMOTD` it showed already is not shown again (`EQEmu`'s
/// `Client::SendGuildMOTD`, `zone/guild.cpp`). The chat decoder reads it.
pub const MOTD_REPLY_OPCODE: u16 = 0x3246;
/// `OP_GuildInviteAccept`: the invited player's answer (Titanium).
pub const INVITE_ACCEPT_OPCODE: u16 = 0x61d0;
/// `OP_GuildRemove`: removing a member, or the player leaving (Titanium).
pub const REMOVE_OPCODE: u16 = 0x0179;
/// `OP_SetGuildMOTD`: a new message of the day (Titanium).
pub const SET_MOTD_OPCODE: u16 = 0x591c;
/// `OP_GuildLeader`: handing the guild's lead to a member (Titanium).
pub const LEADER_OPCODE: u16 = 0x12b1;
/// `OP_GuildDemote`: lowering a member's rank (Titanium).
pub const DEMOTE_OPCODE: u16 = 0x4eb9;
/// `OP_GuildWar`: Titanium's `/guildwar` (0x46687f, 0x49db44). Stock
/// `EQEmu` logs it and does nothing (`Client::Handle_OP_GuildWar`).
pub const WAR_OPCODE: u16 = 0x0c81;
/// `OP_GuildPeace`: Titanium's `/guildpeace` (0x4668f1, 0x49dc19). Stock
/// `EQEmu` logs it and does nothing (`Client::Handle_OP_GuildPeace`).
pub const PEACE_OPCODE: u16 = 0x215a;
/// The most days a war is declared for; the program sends this many for
/// none, or for fewer than one (0x49db44).
pub const WAR_DAYS: u32 = 14;
/// War and peace's record: two names, the guild, the days and a 1.
const WAR_LENGTH: usize = 0x8c;
/// `OP_GuildDelete`: Titanium's `/guilddelete` after its Yes (callback
/// 0x499a49). `EQEmu`'s `Client::Handle_OP_GuildDelete` disbands the
/// guild of its leader and reads no body.
pub const DELETE_OPCODE: u16 = 0x6cce;
/// The disband's record: the guild, then the player's name.
const DELETE_LENGTH: usize = 0x44;
/// `GuildMOTD_Struct`'s message field.
const MOTD: usize = 512;

/// A name in a field of its size, ended by a NUL within it.
#[expect(
    clippy::indexing_slicing,
    reason = "the length checks above keep each text inside the buffer this function sized"
)]
pub(crate) fn name_field(name: &str, size: usize) -> Result<Vec<u8>> {
    ensure!(
        !name.is_empty() && name.len() < size && !name.chars().any(char::is_control),
        "a name the guild request cannot carry"
    );
    let mut field = vec![0; size];
    field[..name.len()].copy_from_slice(name.as_bytes());
    Ok(field)
}

/// `GuildCommand_Struct` (136 bytes): the other player's name and the
/// player's, the guild in 16 bits, two bytes left 0, and a rank word.
fn guild_command(other: &str, player: &str, guild_id: u32, rank: u32) -> Result<Vec<u8>> {
    let mut body = name_field(other, NAME)?;
    body.extend(name_field(player, NAME)?);
    let guild = u16::try_from(guild_id).context("a guild number too large for Titanium")?;
    body.extend_from_slice(&guild.to_le_bytes());
    body.extend_from_slice(&[0, 0]);
    body.extend_from_slice(&rank.to_le_bytes());
    Ok(body)
}

/// The rank a Titanium guild request names: member 0, officer 1, leader 2.
pub(crate) const fn rank_wire(rank: GuildRank) -> u32 {
    match rank {
        GuildRank::Member => 0,
        GuildRank::Officer => 1,
        GuildRank::Leader => 2,
        GuildRank::Other(value) => value,
    }
}

/// Asks for the guild's message of the day as `/getguildmotd` does
/// (0x4667dc): the `GuildMOTD_Struct`'s 648 bytes, holding only the guild
/// and the player's name. The official client asks for nothing at zone
/// entry, where the message arrives unasked.
///
/// # Errors
/// Rejects a name the record cannot carry.
pub fn titanium_get_motd(guild_id: u32, player: &str) -> Result<crate::command::EncodedCommand> {
    let mut body = guild_id.to_le_bytes().to_vec();
    body.extend(name_field(player, NAME)?);
    body.resize(648, 0);
    Ok(crate::command::EncodedCommand {
        opcode: GET_MOTD_OPCODE,
        body,
    })
}

/// Invites a player into the player's guild at a rank, or offers a member a
/// higher one, which `EQEmu`'s `Client::Handle_OP_GuildInvite` takes the
/// same request for.
///
/// # Errors
/// Rejects a name the record cannot carry and a guild number past 16 bits.
pub fn titanium_invite(
    invitee: &str,
    player: &str,
    guild_id: u32,
    rank: GuildRank,
) -> Result<crate::command::EncodedCommand> {
    Ok(crate::command::EncodedCommand {
        opcode: INVITE_OPCODE,
        body: guild_command(invitee, player, guild_id, rank_wire(rank))?,
    })
}

/// How the player answers a guild invitation, as the Titanium program
/// answers on `OP_GuildInviteAccept` (program read R11, 0x455134 and
/// 0x499e28).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InviteAnswer {
    /// Yes on the dialog, or at once an offer of a lower rank: the rank
    /// offered.
    Accept,
    /// No on the dialog, or at once while the player takes no guild
    /// invitations: 5.
    Decline,
    /// At once, from a player in another guild: 3.
    InAnotherGuild,
    /// At once, while another guild invitation's dialog is open: 4.
    Busy,
    /// At once, offering the rank the player holds: that rank plus 10.
    AlreadyHeld,
}

impl InviteAnswer {
    /// The answer's number on the wire for an offer of this rank.
    #[must_use]
    pub const fn wire(self, rank: GuildRank) -> u32 {
        match self {
            Self::Accept => rank_wire(rank),
            Self::Decline => 5,
            Self::InAnotherGuild => 3,
            Self::Busy => 4,
            Self::AlreadyHeld => rank_wire(rank).saturating_add(10),
        }
    }
}

/// Answers an invitation (`GuildInviteAccept_Struct`, 136 bytes: the
/// inviter's name, the player's, the answer and the guild, 32 bits each).
///
/// # Errors
/// Rejects a name the record cannot carry.
pub fn titanium_answer_invite(
    inviter: &str,
    player: &str,
    guild_id: u32,
    rank: GuildRank,
    answer: InviteAnswer,
) -> Result<crate::command::EncodedCommand> {
    let mut body = name_field(inviter, NAME)?;
    body.extend(name_field(player, NAME)?);
    let answer = answer.wire(rank);
    body.extend_from_slice(&answer.to_le_bytes());
    body.extend_from_slice(&guild_id.to_le_bytes());
    Ok(crate::command::EncodedCommand {
        opcode: INVITE_ACCEPT_OPCODE,
        body,
    })
}

/// Removes a member from the guild, or, naming the player, leaves it.
///
/// # Errors
/// Rejects a name the record cannot carry and a guild number past 16 bits.
pub fn titanium_remove(
    member: &str,
    player: &str,
    guild_id: u32,
) -> Result<crate::command::EncodedCommand> {
    Ok(crate::command::EncodedCommand {
        opcode: REMOVE_OPCODE,
        body: guild_command(member, player, guild_id, 0)?,
    })
}

/// Sets a guild member's public note. The member update returned by the server
/// has a different opcode and layout. An empty note clears the previous text.
///
/// # Errors
/// Rejects names or a note that cannot fit their terminated fields.
pub fn titanium_public_note(
    guild: u32,
    player: &str,
    member: &str,
    note: &str,
) -> Result<crate::command::EncodedCommand> {
    ensure!(
        note.len() < NOTE && !note.chars().any(char::is_control),
        "that public note cannot be sent"
    );
    let mut body = guild.to_le_bytes().to_vec();
    body.extend(name_field(player, NAME)?);
    body.extend(name_field(member, NAME)?);
    body.extend_from_slice(note.as_bytes());
    body.resize(4 + 2 * NAME + NOTE, 0);
    Ok(crate::command::EncodedCommand {
        opcode: 0x17a2,
        body,
    })
}

/// Sets the guild's message of the day (`GuildMOTD_Struct`, 648 bytes: a
/// word 0, the player's name, the setter's, a word 0 and the message with
/// its NUL). `EQEmu` takes the setter from the session, not the record.
///
/// # Errors
/// Rejects a message of control characters or too long for its field.
#[expect(
    clippy::indexing_slicing,
    reason = "the length checks above keep each text inside the buffer this function sized"
)]
pub fn titanium_set_motd(player: &str, motd: &str) -> Result<crate::command::EncodedCommand> {
    ensure!(
        motd.len() < MOTD && !motd.chars().any(char::is_control),
        "that message of the day cannot be sent"
    );
    let mut body = vec![0; 4];
    body.extend(name_field(player, NAME)?);
    body.extend(name_field(player, NAME)?);
    body.extend_from_slice(&[0; 4]);
    let mut text = vec![0; MOTD];
    text[..motd.len()].copy_from_slice(motd.as_bytes());
    body.extend(text);
    Ok(crate::command::EncodedCommand {
        opcode: SET_MOTD_OPCODE,
        body,
    })
}

/// Two names, the player's then the member's (`GuildMakeLeader` and
/// `GuildDemoteStruct`, 128 bytes).
fn two_names(opcode: u16, player: &str, member: &str) -> Result<crate::command::EncodedCommand> {
    let mut body = name_field(player, NAME)?;
    body.extend(name_field(member, NAME)?);
    Ok(crate::command::EncodedCommand { opcode, body })
}

/// Hands the guild's lead to a member.
///
/// # Errors
/// Rejects a name the record cannot carry.
pub fn titanium_make_leader(player: &str, member: &str) -> Result<crate::command::EncodedCommand> {
    two_names(LEADER_OPCODE, player, member)
}

/// Lowers a member's rank.
///
/// # Errors
/// Rejects a name the record cannot carry.
pub fn titanium_demote(player: &str, member: &str) -> Result<crate::command::EncodedCommand> {
    two_names(DEMOTE_OPCODE, player, member)
}

/// `/guilddelete`'s Yes (0x499a49): the player's guild at 0 and their
/// name at 4, 0x44 bytes in all.
///
/// # Errors
/// Rejects a name the record cannot carry.
pub fn titanium_delete(guild_id: u32, player: &str) -> Result<crate::command::EncodedCommand> {
    let mut body = guild_id.to_le_bytes().to_vec();
    body.extend(name_field(player, NAME)?);
    debug_assert_eq!(body.len(), DELETE_LENGTH);
    Ok(crate::command::EncodedCommand {
        opcode: DELETE_OPCODE,
        body,
    })
}

/// War and peace's record (0x49db44, 0x49dc19): the other guild's leader
/// at 0, the player at 0x40, the player's guild at 0x80, the days at 0x84
/// and a 1 at 0x88. The program leaves stack bytes after each name's NUL;
/// this record is zeroed there.
fn war_record(
    opcode: u16,
    name: &str,
    player: &str,
    guild_id: u32,
    days: u32,
) -> Result<crate::command::EncodedCommand> {
    let mut body = name_field(name, NAME)?;
    body.extend(name_field(player, NAME)?);
    body.extend(guild_id.to_le_bytes());
    body.extend(days.to_le_bytes());
    body.extend(1_u32.to_le_bytes());
    debug_assert_eq!(body.len(), WAR_LENGTH);
    Ok(crate::command::EncodedCommand { opcode, body })
}

/// `/guildwar`: war on the named leader's guild for 1 to 14 days; any
/// other count goes as 14, as the program sends it.
///
/// # Errors
/// Rejects a name the record cannot carry.
pub fn titanium_war(
    name: &str,
    player: &str,
    guild_id: u32,
    days: u32,
) -> Result<crate::command::EncodedCommand> {
    let days = if (1..=WAR_DAYS).contains(&days) {
        days
    } else {
        WAR_DAYS
    };
    war_record(WAR_OPCODE, name, player, guild_id, days)
}

/// `/guildpeace`: peace with the named leader's guild, days 0.
///
/// # Errors
/// Rejects a name the record cannot carry.
pub fn titanium_peace(
    name: &str,
    player: &str,
    guild_id: u32,
) -> Result<crate::command::EncodedCommand> {
    war_record(PEACE_OPCODE, name, player, guild_id, 0)
}

/// What the player asks of their guild. Each arrives under one
/// [`Stamp`](crate::stamp::Stamp) in a [`Stamped`](crate::stamp::Stamped)
/// envelope; none grows stale with age.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GuildCommand {
    /// Ask for the guild's message of the day: `/getguildmotd`.
    RequestMotd,
    /// Answer a guild invitation that waits, by who sent it.
    AnswerInvite {
        /// Who invited the player.
        inviter: String,
        /// The answer, as the official client gives it.
        answer: InviteAnswer,
    },
    /// Invite a player into the player's guild, as a member or, by its
    /// leader, as an officer: `/guildinvite`.
    Invite {
        /// Who is invited.
        name: String,
        /// Whether the offer is an officer's rank.
        officer: bool,
    },
    /// Remove a member from the player's guild, or, naming the player,
    /// leave it: `/guildremove`.
    Remove {
        /// Who is removed.
        name: String,
    },
    /// Set the public note of a member of the observed guild.
    SetPublicNote {
        /// Guild from which the selected roster row came.
        guild_id: u32,
        /// Canonical member name, resolved again against the current roster.
        name: String,
        /// New public text. Empty clears the note.
        note: String,
    },
    /// Set the guild's message of the day: `/guildmotd`.
    SetMotd {
        /// The new message.
        motd: String,
    },
    /// Hand the lead of the player's guild to a member: `/guildleader`.
    MakeLeader {
        /// The new leader.
        name: String,
    },
    /// Lower a guild member's rank, as the guild window's Demote button
    /// does; the Titanium client has no slash command for it.
    Demote {
        /// Who is demoted.
        name: String,
    },
    /// Titanium's `/guildwar`: declare war on another guild, named by its
    /// leader, for some days. The program sends it whatever the player's
    /// rank, and prints its line (eqstr 0x2ff4) only for the leader.
    DeclareWar {
        /// The other guild's leader.
        name: String,
        /// For how many days; outside 1 to 14 the program sends 14.
        days: u32,
    },
    /// Titanium's `/guildpeace`: offer peace to another guild, named by its
    /// leader. Only the leader's is sent (eqstr 0x2ff5); anyone else's is
    /// refused with eqstr 0x2ff6.
    MakePeace {
        /// The other guild's leader.
        name: String,
    },
    /// Titanium's `/guilddelete`, once its question is answered Yes:
    /// disband the player's guild. Only the leader is asked; anyone else
    /// hears eqstr 9059 and nothing goes (0x49c472).
    Disband,
}

impl GuildCommand {
    /// The command's name, without any payload, for diagnostics.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::RequestMotd => "RequestGuildMotd",
            Self::AnswerInvite { .. } => "AnswerGuildInvite",
            Self::Invite { .. } => "GuildInvite",
            Self::Remove { .. } => "GuildRemove",
            Self::SetMotd { .. } => "SetGuildMotd",
            Self::MakeLeader { .. } => "GuildMakeLeader",
            Self::SetPublicNote { .. } => "GuildPublicNote",
            Self::Demote { .. } => "GuildDemote",
            Self::DeclareWar { .. } => "GuildWar",
            Self::MakePeace { .. } => "GuildPeace",
            Self::Disband => "GuildDelete",
        }
    }
}

/// A guild request the session refused, for one admission in an
/// [`Admitted`](crate::stamp::Admitted) envelope.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum GuildAnswer {
    /// A guild request that was not sent, and why.
    Refused {
        /// Why it was not sent.
        reason: String,
        /// The official client's line for it, an `eqstr_us.txt` string ID,
        /// where it says one.
        string_id: Option<u32>,
    },
}

#[cfg(test)]
mod tests;
