//! Raids. The server keeps no invitation (`EQEmu`'s
//! `Client::Handle_OP_RaidCommand`), so the session keeps the one waiting
//! for an answer: accepting sends the inviter's name back as the server gave
//! it, and declining sends nothing, as there is nothing to tell. The session
//! keeps the player's raid as the server describes it, to refuse an
//! invitation as the official client does (inferred from its having strings
//! for them, since `EQEmu` checks none of the inviter's side; it does refuse
//! an invitee already in a raid, and a grouped one who does not lead their
//! group): one that names no one, one to
//! the player themself, which `EQEmu` would turn into a broken raid, one to
//! a member, one from a member who is not the leader, and one while the
//! raid is locked (in this library's words: the official string about a
//! locked raid, 8870, announces the leader locking it rather than refusing
//! anything). The server does not pass the player's own raid chat back
//! to them, so the session records it as the others hear it, as the official
//! client shows it (inferred).
//!
//! The raid's leader locks and unlocks it, moves members between raid
//! groups, hands on the lead and removes members. `EQEmu` checks only that
//! the one handing on the lead leads the raid; the session allows all of
//! them to the leader alone, moves only while the raid is locked and into a
//! group with room, as the official client's notes on raids and its Raid
//! window's tips describe the window (inferred).
//!
//! The server moves a member by taking them out of the raid and adding them
//! back in their new place, at once, and lists the raid again to the member
//! moved (`Raid::MoveMember`, `SendRaidMoveAll`); a member moved in another
//! zone hears the raid end first (`ServerOP_RaidChangeGroup`). So the
//! session holds each removal, and each end of the raid, until the next
//! message: the same member added back makes a removal a move, the raid
//! listed again to the player taken out makes them nothing, and anything
//! else, or a moment without a message, makes them what they said, told in
//! order before that message.
//!
//! The server lists the raid, after its creation, as the player joins,
//! enters a zone or moves, in one burst whose end no packet marks: the
//! leader comes last in some orders and early in others, and the join's
//! list holds health updates. So the session counts every member added
//! after a raid's creation as listed ([`RaidUpdate::Listed`]) until a moment
//! passes without a raid update; a member added later joined. The raid the
//! player forms by inviting lists nothing: the one added with them joined
//! (inferred: what the official client tells the inviter is not checked).
//!
//! Incoming invitations follow Titanium's first-pending rule (eqgame.exe
//! 0x43136a). Busy and already-raided invitations are refused before host
//! delivery; raid reset clears pending consent (0x4315f6). An answer's stamp
//! must follow that invitation, so a queued old answer cannot consume a new
//! prompt, even from the same inviter. This adds no invitation expiry timer.
use super::{
    actions,
    feature::{Feature, Handled, Out, Refused, World},
    ClientCommand, ClientEvent,
};
use crate::client::RecordEvent;
use anyhow::Result;
use eq_network_game::{chat::ChatCommand, stamp::Stamped};
use eq_network_game::{
    chat::OutboundChat,
    message::Message,
    raid::{InvitationRefusal, LootType, RaidCommand, RaidMember, RaidUpdate},
    request::Request,
    world::WorldEvent,
};
use std::time::{Duration, Instant};

mod delegation;
mod find_pc;

/// The official client's strings for the invitations it refuses: one that
/// names no one, one from a member who is not the leader, one to the player
/// themself and one to a member (`eqstr_us.txt`).
const NO_ONE_NAMED: u32 = 5074;
const NOT_THE_LEADER: u32 = 5073;
const ONESELF: u32 = 5076;
const ALREADY_IN: u32 = 5077;
/// Its string for one who is not in the player's raid, naming them.
const NOT_IN_RAID: u32 = 5082;

/// How many members a raid group holds (`EQEmu`'s move checks for fewer).
const GROUP_SIZE: usize = 6;

// The two waits stand in for the burst of packets one server call sends,
// which no packet ends: a move's removal and add, a re-listing's end and
// creation, and a list of the raid each come in one call, and joins in
// later ones. Neither changes what the session knows of the raid, only
// how it tells the host: a member listed or added is in the raid alike.

/// How long a held removal, or end of the raid, waits for the message that
/// would show what it was.
const HOLD: Duration = Duration::from_millis(300);

/// How long a list of the raid lasts without a raid update.
const LIST_GAP: Duration = Duration::from_secs(1);

/// The player's raid, as the server described it.
#[derive(Default)]
struct Raid {
    /// Effective Find PC rank for this current roster incarnation.
    find_pc_rank: Option<u32>,
    /// Effective ranks and received role caches for this roster incarnation.
    delegation: delegation::State,
    /// Its leader, once named.
    leader: Option<String>,
    /// Its members, the player among them, as the server gave them.
    members: Vec<RaidMember>,
    /// Whether it is locked.
    locked: bool,
    /// The last mode explicitly received from the server, if any.
    loot_type: Option<u32>,
    /// The player's last queued choice, separate from the received mode.
    requested_loot_type: Option<LootType>,
    /// Early looters explicitly reported by the server.
    looters: Vec<String>,
}

impl Raid {
    /// The member by this name, as the server gave it.
    fn member(&self, name: &str) -> Option<&RaidMember> {
        self.members
            .iter()
            .find(|member| member.name.eq_ignore_ascii_case(name))
    }

    /// Whether this player leads the raid.
    fn led_by(&self, player: &str) -> bool {
        self.leader
            .as_deref()
            .is_some_and(|leader| leader.eq_ignore_ascii_case(player))
    }

    /// How many are in a raid group.
    fn in_group(&self, group: u8) -> usize {
        self.members
            .iter()
            .filter(|member| member.group == Some(group))
            .count()
    }
}

/// Updates the session holds until the next message shows what they were:
/// a removal, or the raid's end and then the player's removal.
struct Held {
    /// The updates, in the order they came.
    updates: Vec<RaidUpdate>,
    /// When the session first saw them held.
    since: Option<Instant>,
}

/// A moment the session waits through: since when, once a timer has seen it.
#[derive(Default)]
struct Quiet(Option<Instant>);

impl Quiet {
    /// Whether this long has passed since the timer first saw it.
    fn over(&mut self, now: Instant, wait: Duration) -> bool {
        now.saturating_duration_since(*self.0.get_or_insert(now)) >= wait
    }
}

/// Invites, accepts, declines and leaves; locks, moves, hands on the lead
/// and removes.
#[derive(Default)]
pub(super) struct Raids {
    /// Per-admission received entity turns and explicit Find input deduplication.
    find_pc: find_pc::State,
    /// Bounded received setup facts awaiting this zone's admission. Invites
    /// received while unready are not staged as a later consent prompt.
    delegation_staged: Vec<RaidUpdate>,
    /// Admission expansion fact, independent of a raid incarnation.
    delegation_expansion: Option<bool>,
    /// Latest successfully submitted explicit action stamp, for queue deduplication.
    /// No server response or guessed timer is required for a fresh action.
    delegation_submitted: Option<delegation::Submitted>,
    /// Last changed delegation prerequisites, fencing already queued input.
    delegation_changed: Option<Instant>,
    /// The first invitation, until answered or the raid state is reset.
    invitation: Option<Invitation>,
    /// An incoming invitation suppressed before the host can display it.
    rejected_invitation: Option<(String, InvitationRefusal)>,
    /// The player's raid, while they are in one.
    raid: Option<Raid>,
    /// Updates held until the next message.
    held: Option<Held>,
    /// Held updates the message being heard showed to be what they said,
    /// told before it.
    released: Vec<RaidUpdate>,
    /// The player's name, as the session speaks for them.
    player: Option<String>,
    /// The list the server is sending, until it pauses.
    listing: Option<Quiet>,
    /// The player invited someone out of a raid, so the next raid created
    /// for them is the one they formed, which lists nothing.
    forming: bool,
}

struct Invitation {
    inviter: String,
    /// Reject a queued answer made before this invitation was received.
    opened: Instant,
}

/// A refusal: this library's words and the official client's string for
/// it, if it has one.
type Refusal = (&'static str, Option<u32>);

impl Raids {
    /// Why the player may not invite someone; None when they may.
    fn refusal(&self, name: &str, player: &str) -> Option<Refusal> {
        if name.is_empty() {
            return Some((
                "Name a player to invite, or target one.",
                Some(NO_ONE_NAMED),
            ));
        }
        if name.eq_ignore_ascii_case(player) {
            return Some(("You cannot invite yourself.", Some(ONESELF)));
        }
        let raid = self.raid.as_ref()?;
        if raid.member(name).is_some() {
            return Some(("They are in your raid already.", Some(ALREADY_IN)));
        }
        if raid.leader.is_some() && !raid.led_by(player) {
            return Some(("Only the raid's leader may invite.", Some(NOT_THE_LEADER)));
        }
        raid.locked
            .then_some(("The raid is locked; unlock it to invite.", None))
    }

    /// The player's raid, if they lead it; else why a leader's command is
    /// refused.
    fn led(&self, player: &str, only: &'static str) -> Result<&Raid, Refusal> {
        let raid = self.raid.as_ref().ok_or(("You are in no raid.", None))?;
        if raid.led_by(player) {
            Ok(raid)
        } else {
            Err((only, None))
        }
    }

    /// Follows the server's word on the player's raid.
    fn follow_news(&mut self, update: &RaidUpdate, player: &str, now: Instant) {
        self.find_authority(update, now);
        match update {
            RaidUpdate::DelegationExpansion { enabled } => self.delegation_expansion = *enabled,
            RaidUpdate::Leadership { ranks } => {
                if let Some(raid) = self.raid.as_mut() {
                    raid.delegation.ranks = *ranks;
                    if ranks.is_none() {
                        raid.delegation.roles.clear();
                    }
                }
            }
            RaidUpdate::Delegation(update) => {
                if let Some(raid) = self.raid.as_mut() {
                    raid.delegation.roles.receive(update);
                }
            }
            RaidUpdate::Invited { inviter } => {
                self.invitation.get_or_insert_with(|| Invitation {
                    inviter: inviter.clone(),
                    opened: now,
                });
            }
            RaidUpdate::Created { leader } => {
                self.raid = Some(Raid {
                    leader: Some(leader.clone()),
                    ..Raid::default()
                });
            }
            RaidUpdate::Added(member) | RaidUpdate::Listed(member) | RaidUpdate::Moved(member) => {
                let members = &mut self.raid.get_or_insert_with(Raid::default).members;
                match members.iter_mut().find(|known| known.name == member.name) {
                    Some(known) => known.clone_from(member),
                    None => members.push(member.clone()),
                }
            }
            RaidUpdate::Removed { member } if member.eq_ignore_ascii_case(player) => {
                self.raid = None;
                self.invitation = None;
            }
            RaidUpdate::Removed { member } => {
                if let Some(raid) = self.raid.as_mut() {
                    raid.members.retain(|known| known.name != *member);
                    raid.delegation.roles.remove_member(member);
                }
            }
            RaidUpdate::Disbanded => {
                self.raid = None;
                self.invitation = None;
            }
            RaidUpdate::Leader { name } => {
                if let Some(raid) = self.raid.as_mut() {
                    raid.leader = Some(name.clone());
                    raid.delegation.ranks = None;
                }
            }
            RaidUpdate::Locked { locked, .. } => {
                if let Some(raid) = self.raid.as_mut() {
                    raid.locked = *locked;
                }
            }
            RaidUpdate::LootType { value } => {
                if let Some(raid) = self.raid.as_mut() {
                    raid.loot_type = Some(*value);
                    raid.requested_loot_type = None;
                    if matches!(*value, 1 | 2) {
                        raid.looters.clear();
                    }
                }
            }
            RaidUpdate::Looter { name, allowed } => {
                if let Some(raid) = self.raid.as_mut() {
                    raid.looters
                        .retain(|known| !known.eq_ignore_ascii_case(name));
                    if *allowed && raid.looters.len() < eq_network_game::raid::MAX_LOOTERS {
                        raid.looters.push(name.clone());
                    }
                }
            }
            RaidUpdate::TargetsTargetRank { .. }
            | RaidUpdate::FindPcRank { .. }
            | RaidUpdate::Motd { .. }
            | RaidUpdate::Note { .. }
            | RaidUpdate::LootTypeRequested { .. }
            | RaidUpdate::LooterRequested { .. }
            | RaidUpdate::Inviting { .. }
            | RaidUpdate::Accepting { .. }
            | RaidUpdate::Declining { .. }
            | RaidUpdate::Leaving
            | RaidUpdate::Locking { .. } => {}
        }
        // Being in a raid answers any invitation.
        if self.raid.is_some() {
            self.invitation = None;
        }
    }

    /// Tells the host of held updates, as the server sent them.
    fn release(&mut self, updates: Vec<RaidUpdate>, out: &mut Out<'_, '_>) -> Result<()> {
        for update in updates {
            self.delegation_news(&update, out.now);
            self.follow_news(&update, out.sender.name, out.now);
            said(update, out)?;
        }
        Ok(())
    }

    /// Whether this name is the player's.
    fn is_player(&self, name: &str) -> bool {
        self.player
            .as_deref()
            .is_some_and(|player| player.eq_ignore_ascii_case(name))
    }

    /// Judge against any removal/end that will be delivered before this
    /// invitation, not the pre-release raid. A move/re-list stays in the raid.
    fn invitation_refusal(&self) -> Option<InvitationRefusal> {
        let mut raided = self.raid.is_some();
        let mut pending = self.invitation.is_some();
        for update in &self.released {
            match update {
                RaidUpdate::Disbanded => {
                    raided = false;
                    pending = false;
                }
                RaidUpdate::Removed { member } if self.is_player(member) => {
                    raided = false;
                    pending = false;
                }
                _ => {}
            }
        }
        if pending {
            Some(InvitationRefusal::Pending)
        } else {
            raided.then_some(InvitationRefusal::AlreadyRaided)
        }
    }

    /// What a held removal or end of the raid turns out to be, as the next
    /// message shows; true when that message is to be held too.
    fn resolve(&mut self, held: Held, message: &mut Message) -> bool {
        let Message::Event(WorldEvent::Raid(update)) = message else {
            self.released = held.updates;
            return false;
        };
        match (held.updates.as_slice(), &*update) {
            // The same member added back: a move.
            ([RaidUpdate::Removed { member }], RaidUpdate::Added(added))
                if *member == added.name =>
            {
                *update = RaidUpdate::Moved(added.clone());
                false
            }
            // The player taken out, with the raid ended first or not, and
            // the raid listed again: nothing happened.
            (
                [RaidUpdate::Removed { member }]
                | [RaidUpdate::Disbanded, RaidUpdate::Removed { member }],
                RaidUpdate::Created { .. },
            ) if self.is_player(member) => false,
            // The raid ended for the player, then their removal: both wait.
            ([RaidUpdate::Disbanded], RaidUpdate::Removed { member }) if self.is_player(member) => {
                let mut updates = held.updates;
                updates.push(update.clone());
                self.held = Some(Held {
                    updates,
                    since: held.since,
                });
                *message = Message::Withheld;
                true
            }
            _ => {
                self.released = held.updates;
                false
            }
        }
    }

    /// Counts a member added while the server lists the raid as listed, and
    /// starts a list as a raid is created for the player, but for the raid
    /// they form by inviting.
    fn list(&mut self, update: &mut RaidUpdate) {
        match update {
            RaidUpdate::Created { leader } => {
                let formed = std::mem::take(&mut self.forming) && self.is_player(leader);
                self.listing = (!formed).then(Quiet::default);
            }
            RaidUpdate::Added(member) if self.listing.is_some() => {
                *update = RaidUpdate::Listed(member.clone());
            }
            _ => {}
        }
        // Any raid update keeps a list going.
        if let Some(listing) = self.listing.as_mut() {
            *listing = Quiet::default();
        }
    }

    /// Leaves the player's raid.
    fn leave(&self, out: &mut Out<'_, '_>) -> Handled {
        if self.raid.is_none() {
            return Err(Refused::because("You are in no raid.").into());
        }
        out.request(&Request::RaidLeave)?;
        Ok(said(RaidUpdate::Leaving, out)?)
    }

    /// Sends an explicit loot request, retaining a queued choice separately
    /// from server state. Native setters use the local choice to permit a
    /// subsequent selected-looter command (eqgame.exe 0x431136..0x4312bd).
    fn loot(&mut self, command: &RaidCommand, out: &mut Out<'_, '_>) -> Handled {
        let (request, update) = match command {
            RaidCommand::SetLootType { choice } => {
                let raid = match self.led(
                    out.sender.name,
                    "Only the raid leader may select loot rules.",
                ) {
                    Ok(raid) => raid,
                    Err((reason, _)) => {
                        return Err(Refused::because(reason).officially(Some(5094)).into())
                    }
                };
                if raid
                    .requested_loot_type
                    .map(LootType::value)
                    .or(raid.loot_type)
                    == Some(choice.value())
                {
                    return Ok(());
                }
                (
                    Request::RaidLootType(*choice),
                    RaidUpdate::LootTypeRequested { choice: *choice },
                )
            }
            RaidCommand::SetLooter { name, allowed } => {
                let official = if *allowed { 5095 } else { 5096 };
                let raid = match self.led(
                    out.sender.name,
                    "Only the raid leader may change early looters.",
                ) {
                    Ok(raid) => raid,
                    Err((reason, _)) => {
                        return Err(Refused::because(reason).officially(Some(official)).into());
                    }
                };
                let mode = raid
                    .requested_loot_type
                    .map(LootType::value)
                    .or(raid.loot_type);
                if mode != Some(LootType::Selected.value()) {
                    return Err(Refused::because(
                        "Select raid loot type 3 before changing early looters.",
                    )
                    .officially(Some(official))
                    .into());
                }
                let Some(member) = raid.member(name) else {
                    return Err(Refused::because("Choose a current raid member.")
                        .officially(Some(official))
                        .into());
                };
                let name = member.name.clone();
                if *allowed
                    && raid
                        .looters
                        .iter()
                        .any(|known| known.eq_ignore_ascii_case(&name))
                {
                    return Ok(());
                }
                (
                    Request::RaidLooter {
                        member: name.clone(),
                        allowed: *allowed,
                    },
                    RaidUpdate::LooterRequested {
                        name,
                        allowed: *allowed,
                    },
                )
            }
            _ => return Ok(()),
        };
        out.request(&request)?;
        if let Request::RaidLootType(choice) = request {
            if let Some(raid) = self.raid.as_mut() {
                raid.requested_loot_type = Some(choice);
            }
        }
        Ok(said(update, out)?)
    }

    /// Native Raid window text controls are enabled for the raid leader
    /// (eqgame.exe 0x54e7ef..0x54e9bc). Received text is the server's to update.
    fn text(&self, command: &ClientCommand, out: &mut Out<'_, '_>) -> Handled {
        let ClientCommand::Raid(stamped) = command else {
            return Ok(());
        };
        let raid = match self.led(
            out.sender.name,
            "Only the raid leader may edit raid messages and notes.",
        ) {
            Ok(raid) => raid,
            Err(refusal) => return Ok(actions::refuse_officially(command, refusal, out.log)?),
        };
        let request = match &stamped.command {
            RaidCommand::SetMotd { text } => Request::RaidMotd(text.clone()),
            RaidCommand::SetNote { name, text } => {
                let Some(member) = raid.member(name) else {
                    return Ok(not_in_raid(command, name, out)?);
                };
                Request::RaidNote {
                    member: member.name.clone(),
                    text: text.clone(),
                }
            }
            _ => return Ok(()),
        };
        out.request(&request)?;
        Ok(())
    }

    /// Carries out a raid leader's command: locking, moving, handing on the
    /// lead or removing.
    fn lead(&self, command: &ClientCommand, out: &mut Out<'_, '_>) -> Handled {
        let player = out.sender.name;
        let ClientCommand::Raid(stamped) = command else {
            return Ok(());
        };
        if let RaidCommand::Move { name, .. }
        | RaidCommand::MakeLeader { name }
        | RaidCommand::Remove { name } = &stamped.command
        {
            if name.trim().is_empty() {
                return Err(Refused::because("Choose a member of your raid first.").into());
            }
        }
        let request = match &stamped.command {
            RaidCommand::Lock { locked } => self
                .led(player, "Only the raid's leader may lock or unlock it.")
                .map(|_| Request::RaidLock(*locked)),
            RaidCommand::Move { name, group } => {
                match self.led(player, "Only the raid's leader may move members.") {
                    Ok(raid) => match raid.member(name) {
                        None => return Ok(not_in_raid(command, name, out)?),
                        Some(member) => moving(raid, member, *group),
                    },
                    Err(refusal) => Err(refusal),
                }
            }
            RaidCommand::MakeLeader { name } => {
                match self.led(player, "Only the raid's leader may hand on the lead.") {
                    Ok(raid) => match raid.member(name) {
                        None => return Ok(not_in_raid(command, name, out)?),
                        Some(member) if member.name.eq_ignore_ascii_case(player) => {
                            Err(("You lead the raid already.", None))
                        }
                        Some(member) => Ok(Request::RaidMakeLeader(member.name.clone())),
                    },
                    Err(refusal) => Err(refusal),
                }
            }
            RaidCommand::Remove { name } => {
                match self.led(player, "Only the raid's leader may remove members.") {
                    Ok(raid) => match raid.member(name) {
                        None => return Ok(not_in_raid(command, name, out)?),
                        Some(member) => Ok(Request::RaidRemove(member.name.clone())),
                    },
                    Err(refusal) => Err(refusal),
                }
            }
            // The player's own commands, which need no lead.
            RaidCommand::Invite { .. }
            | RaidCommand::Accept
            | RaidCommand::Decline
            | RaidCommand::Leave
            | RaidCommand::SetLootType { .. }
            | RaidCommand::SetLooter { .. }
            | RaidCommand::SetMotd { .. }
            | RaidCommand::SetNote { .. }
            | RaidCommand::Delegate { .. }
            | RaidCommand::FindPc { .. } => return Ok(()),
        };
        match request {
            Ok(request) => {
                out.request(&request)?;
                match request {
                    Request::RaidLock(locked) => Ok(said(RaidUpdate::Locking { locked }, out)?),
                    _ => Ok(()),
                }
            }
            Err(refusal) => Ok(actions::refuse_officially(command, refusal, out.log)?),
        }
    }
}

/// A move of this member into a raid group, or out of every group; refused
/// while the raid is unlocked, into the group they are in, and into a full
/// one.
fn moving(raid: &Raid, member: &RaidMember, group: Option<u8>) -> Result<Request, Refusal> {
    if !raid.locked {
        return Err(("Lock the raid to move its members.", None));
    }
    if member.group == group {
        return Err(("They are in that group already.", None));
    }
    if group.is_some_and(|group| raid.in_group(group) >= GROUP_SIZE) {
        return Err(("That raid group is full.", None));
    }
    Ok(Request::RaidMove {
        member: member.name.clone(),
        group,
    })
}

/// Refuses a command naming one who is not in the player's raid.
fn not_in_raid(command: &ClientCommand, name: &str, out: &mut Out<'_, '_>) -> Result<()> {
    actions::refuse_naming(
        command,
        ("They are not in your raid.", Some(NOT_IN_RAID)),
        &[name.to_owned()],
        out.log,
    )
}

/// Says what the session did, which the server does not answer.
fn said(update: RaidUpdate, out: &mut Out<'_, '_>) -> Result<()> {
    out.log.send(ClientEvent::World(WorldEvent::Raid(update)))
}

impl Feature for Raids {
    fn capabilities(&self) -> Vec<crate::world::Capability> {
        vec![crate::world::Capability::Raiding]
    }

    /// Holds a removal, or the raid's end, until the next message says what
    /// it was: a move as the same member is added back, nothing as the raid
    /// is listed again to the player taken out, or else what it said, told
    /// before that message. Counts the members a list adds as listed.
    fn explain(&mut self, message: &mut Message, world: &World, _now: Instant) {
        // Unobserved/pre-admission messages cannot leave a response queued
        // for an unrelated later message.
        self.rejected_invitation = None;
        if !world.ready() {
            return;
        }
        if let Some(held) = self.held.take() {
            if self.resolve(held, message) {
                return;
            }
        }
        let Message::Event(WorldEvent::Raid(update)) = message else {
            return;
        };
        if let RaidUpdate::Invited { inviter } = update {
            if let Some(reason) = self.invitation_refusal() {
                self.rejected_invitation = Some((inviter.clone(), reason));
                *message = Message::Withheld;
                return;
            }
        }
        if matches!(update, RaidUpdate::Removed { .. } | RaidUpdate::Disbanded) {
            if matches!(update, RaidUpdate::Disbanded)
                || matches!(update, RaidUpdate::Removed { member } if self.is_player(member))
            {
                // Reset pending consent immediately; held host wording must
                // not keep an old invitation answerable during the wait.
                self.invitation = None;
            }
            self.held = Some(Held {
                updates: vec![update.clone()],
                since: None,
            });
            *message = Message::Withheld;
            return;
        }
        if matches!(
            update,
            RaidUpdate::Leadership { .. }
                | RaidUpdate::Delegation(_)
                | RaidUpdate::FindPcRank { .. }
                | RaidUpdate::TargetsTargetRank { .. }
        ) && self.raid.is_none()
            && world.ready()
        {
            *message = Message::Dropped("raid roles with no raid known");
            return;
        }
        self.list(update);
    }

    fn hears(&self, message: &Message, world: &World) -> bool {
        match message {
            Message::FindGeometry(_) => world.ready(),
            Message::Event(WorldEvent::Raid(
                RaidUpdate::DelegationExpansion { .. }
                | RaidUpdate::FindPcRank { .. }
                | RaidUpdate::TargetsTargetRank { .. }
                | RaidUpdate::Leadership { .. }
                | RaidUpdate::Delegation(_)
                | RaidUpdate::Created { .. }
                | RaidUpdate::Added(_)
                | RaidUpdate::Leader { .. }
                | RaidUpdate::Removed { .. }
                | RaidUpdate::Disbanded,
            )) => true,
            _ => false,
        }
    }

    fn admit(&mut self, message: &Message, _world: &mut World, now: Instant) -> Result<()> {
        self.find_pc.entities(message, now);
        if let Message::Event(WorldEvent::Raid(
            update @ (RaidUpdate::DelegationExpansion { .. }
            | RaidUpdate::FindPcRank { .. }
            | RaidUpdate::TargetsTargetRank { .. }
            | RaidUpdate::Leadership { .. }
            | RaidUpdate::Delegation(_)
            | RaidUpdate::Created { .. }
            | RaidUpdate::Added(_)
            | RaidUpdate::Leader { .. }
            | RaidUpdate::Removed { .. }
            | RaidUpdate::Disbanded),
        )) = message
        {
            // A local staging bound, not a native roster or server limit.
            anyhow::ensure!(
                self.delegation_staged.len() < 256,
                "raid admission staging overflow"
            );
            self.delegation_staged.push(update.clone());
        }
        Ok(())
    }

    fn admitted(&mut self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        self.player = Some(out.sender.name.to_owned());
        for update in std::mem::take(&mut self.delegation_staged) {
            let mut message = Message::Event(WorldEvent::Raid(update));
            self.explain(&mut message, world, out.now);
            self.observe(&message, world, out)?;
            if let Message::Event(WorldEvent::Raid(update)) = message {
                said(update, out)?;
            }
        }
        Ok(())
    }

    fn connection_ended(&mut self, _world: &mut World) {
        *self = Self::default();
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(command, ClientCommand::Raid(_))
    }

    /// The player's own raid chat, which the server passes to every other
    /// member but not back to them: recorded as the others hear it.
    fn notice(
        &mut self,
        command: &ClientCommand,
        _world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if !matches!(
            command,
            ClientCommand::SendChat(OutboundChat::Raid(_))
                | ClientCommand::Chat(Stamped {
                    command: ChatCommand::InAdmission {
                        message: OutboundChat::Raid(_),
                        ..
                    },
                    ..
                })
        ) || self.raid.is_none()
        {
            return Ok(());
        }
        // The line the player sends reads as the line the server would pass
        // on: the same struct, under the player's name.
        // A line this generation cannot carry is its owner's to refuse, and
        // has no echo to record.
        let Ok(packet) = out.encode_command(command) else {
            return Ok(());
        };
        if let Some(event) = out.wire.chat(packet.opcode, &packet.body, false)? {
            let zone = out.log.zone.clone();
            out.log.record(&zone, RecordEvent::Chat(event))?;
        }
        Ok(())
    }

    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        let player = out.sender.name;
        self.player = Some(player.to_owned());
        let ClientCommand::Raid(stamped) = command else {
            return Ok(());
        };
        match &stamped.command {
            RaidCommand::Invite { name } => {
                let name = name.trim();
                if let Some((reason, official)) = self.refusal(name, player) {
                    return Err(Refused::because(reason).officially(official).into());
                }
                out.request(&Request::RaidInvite(name.to_owned()))?;
                // Out of a raid, the player forms one as someone accepts.
                self.forming = self.raid.is_none();
                Ok(said(
                    RaidUpdate::Inviting {
                        player: name.to_owned(),
                    },
                    out,
                )?)
            }
            RaidCommand::Accept | RaidCommand::Decline => {
                let Some(invitation) = self.invitation.as_ref() else {
                    return Err(Refused::because("No raid invitation is waiting.").into());
                };
                if stamped.stamp.created < invitation.opened {
                    return Err(Refused::because(
                        "That answer was made before the current raid invitation.",
                    )
                    .into());
                }
                let inviter = invitation.inviter.clone();
                self.invitation = None;
                if matches!(stamped.command, RaidCommand::Accept) {
                    // Spent on submission; server acceptance is still unknown.
                    out.request_or_end(&Request::RaidAccept(inviter.clone()))?;
                    Ok(said(RaidUpdate::Accepting { inviter }, out)?)
                } else {
                    Ok(said(RaidUpdate::Declining { inviter }, out)?)
                }
            }
            RaidCommand::Delegate { role, name } => self.delegate(stamped, *role, name, out),
            RaidCommand::FindPc { name, spawn_id } => {
                self.find_member(stamped, name, *spawn_id, world, out)
            }
            RaidCommand::SetLootType { .. } | RaidCommand::SetLooter { .. } => {
                self.loot(&stamped.command, out)
            }
            RaidCommand::SetMotd { .. } | RaidCommand::SetNote { .. } => self.text(command, out),
            // Removing oneself is leaving.
            RaidCommand::Leave => Ok(self.leave(out)?),
            RaidCommand::Remove { name } if name.eq_ignore_ascii_case(player) => {
                Ok(self.leave(out)?)
            }
            _ => Ok(self.lead(command, out)?),
        }
    }

    /// Tells held updates once a moment has passed without a message, and
    /// ends a list once it has paused.
    fn tick(&mut self, now: Instant, _world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        if self
            .listing
            .as_mut()
            .is_some_and(|listing| listing.over(now, LIST_GAP))
        {
            self.listing = None;
        }
        let Some(held) = self.held.as_mut() else {
            return Ok(());
        };
        let since = *held.since.get_or_insert(now);
        if now.saturating_duration_since(since) < HOLD {
            return Ok(());
        }
        let Some(held) = self.held.take() else {
            return Ok(());
        };
        self.release(held.updates, out)
    }

    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        self.player = Some(out.sender.name.to_owned());
        let released = std::mem::take(&mut self.released);
        self.release(released, out)?;
        if let Some((inviter, reason)) = self.rejected_invitation.take() {
            let refusal = Request::RaidRefuse { inviter, reason };
            match out.encode(&refusal) {
                Ok(packet) => out.send(&packet)?,
                Err(error) => out.log.diagnostic(format!(
                    "Raid invitation refusal not submitted: {}",
                    error.reason()
                ))?,
            }
        }
        if let Message::Event(WorldEvent::Raid(update)) = message {
            self.delegation_news(update, out.now);
            self.follow_news(update, out.sender.name, out.now);
        }
        self.find_geometry(message, world, out)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
