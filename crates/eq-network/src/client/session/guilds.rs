//! The player's guild: asking for its message of the day, answering an
//! invitation into it, and, as an officer or its leader, inviting and
//! removing members, setting the message, handing on the lead and demoting.
//!
//! The server decides who may do what (`EQEmu`'s `Client::Handle_OP_GuildInvite`,
//! `Handle_OP_GuildRemove`, `Handle_OP_SetGuildMOTD`, `Handle_OP_GuildLeader`
//! and `Handle_OP_GuildDemote`) and says so in its own lines, so the session
//! checks only what a request cannot be built without: a guild to name, an
//! invitation to answer, and, for a member the request names, that the
//! member list the server sent holds them, spelled as the list spells them
//! (inferred, recording checklist 6.411). Each answer goes once, to the
//! invitation of the inviter it names; a new invitation from the same
//! inviter replaces their older one. The host decides the answer, as the
//! official client does from its dialog and its own state (program read
//! R11). `/guildmotd` with nothing, or with 512 bytes or more, sends an
//! empty message, as the program does.
use super::{
    feature::{Feature, Handled, Out, Refused, World},
    ClientCommand,
};
use anyhow::Result;
use eq_network_game::guild::GuildCommand;
use eq_network_game::{
    guild::{GuildMember, GuildUpdate},
    listing::GuildRank,
    message::Message,
    request::Request,
    world::WorldEvent,
};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// The official client's line when `/getguildmotd` finds no guild
/// (0x4667dc).
const NO_GUILD: u32 = 0x32a6;
/// The highest guild number the official client asks about.
const LAST_GUILD: u32 = 1499;
/// The official client's line when anyone but the guild's leader offers
/// peace; it sends nothing then (0x49dc19).
const PEACE_NOT_LEADER: u32 = 0x2ff6;
/// The official client's line when anyone but the guild's leader asks to
/// disband it; it asks nothing and sends nothing (0x49c472).
const DISBAND_NOT_LEADER: u32 = 0x2363;

/// Received canonical names awaiting this character's offered destination.
/// This belongs to one login attempt, is never persisted, and holds no rank
/// authority or invitations.
#[derive(Clone, Default)]
pub(in crate::client) struct RosterTransfer(Arc<Mutex<Option<Transfer>>>);

struct Transfer {
    character: String,
    guild_id: u32,
    session_id: u64,
    destination: (u16, u16),
    members: Vec<String>,
}

impl RosterTransfer {
    /// A character-list visit ends the previous character's evidence.
    pub(super) fn clear(&self) {
        *self.0.lock().expect("guild transfer poisoned") = None;
    }
}

/// The invitation waiting for an answer.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Invitation {
    inviter: String,
    guild_id: u32,
    rank: GuildRank,
}

/// The player's guild as the session follows it.
#[derive(Default)]
pub(super) struct Guilds {
    /// The members the server last listed, by name.
    members: Option<Vec<String>>,
    /// The admitted character and their current received guild ID.
    identity: Option<(String, u32)>,
    /// Canonical names may follow only a bound transfer of this character.
    transfer: RosterTransfer,
    /// Guild news received before the admitted identity can bind it.
    staged: Vec<GuildUpdate>,
    /// The invitations waiting for an answer, oldest first.
    invitations: Vec<Invitation>,
    /// Whether the server type takes Titanium's `/guildwar` and
    /// `/guildpeace`.
    wars: bool,
}

/// The most invitations kept waiting: the oldest goes when another comes.
const INVITATIONS: usize = 8;

/// The longest message of the day the official client sends; a longer one
/// goes empty (0x4666e3).
const MOTD_LIMIT: usize = 512;

impl Guilds {
    /// A zone's guild worker, sharing only explicitly bound transfer evidence.
    pub(super) fn new(transfer: RosterTransfer) -> Self {
        Self {
            transfer,
            ..Self::default()
        }
    }

    /// The same, also sending Titanium's `/guildwar` and `/guildpeace`.
    pub(super) fn with_wars(transfer: RosterTransfer) -> Self {
        Self {
            wars: true,
            ..Self::new(transfer)
        }
    }

    fn identity(world: &World) -> Option<(String, u32)> {
        let player = world.player.as_ref()?;
        Some((player.name.clone(), player.listing.guild?))
    }

    /// Only a received list supplies names; a different membership withdraws
    /// them even when a later update restores the old guild number.
    fn membership(&mut self, world: &World) {
        let identity = Self::identity(world);
        if self.identity != identity {
            self.members = None;
            self.invitations.clear();
            self.transfer.clear();
        }
        self.identity = identity;
    }

    /// Bind the last received names to the actual lifecycle's destination.
    /// Approval consumes the pending offer, so keep that binding while the
    /// old zone departs; a denial or ordinary active state withdraws it.
    fn transferring(&self, world: &World) {
        let mut retained = self.transfer.0.lock().expect("guild transfer poisoned");
        if let Some(offer) = world.lifecycle.pending() {
            *retained = self.identity.as_ref().zip(self.members.as_ref()).map(
                |((character, guild_id), members)| Transfer {
                    character: character.clone(),
                    guild_id: *guild_id,
                    session_id: world.session_id(),
                    destination: (offer.zone_id, offer.instance_id),
                    members: members.clone(),
                },
            );
        } else if !world.lifecycle.departing() || self.members.is_none() {
            *retained = None;
        } else if let Some(retained) = retained.as_mut() {
            // The server may approve another instance than the offer's, which
            // names none.
            if let Some(to) = world.lifecycle.departing_to() {
                retained.destination = to;
            }
            // Membership deltas received after approval remain authoritative.
            if let Some(members) = &self.members {
                retained.members.clone_from(members);
            }
        }
    }

    /// Follows a guild update: a full member list, a member joining or
    /// leaving, or an invitation.
    fn follow(&mut self, message: &Message) {
        let Message::Event(WorldEvent::Guild(update)) = message else {
            return;
        };
        match update {
            GuildUpdate::Members(members) => {
                self.members = Some(
                    members
                        .iter()
                        .map(|GuildMember { name, .. }| name.clone())
                        .collect(),
                );
            }
            GuildUpdate::MemberAdded { name, .. } => {
                if let Some(members) = &mut self.members {
                    if !members.iter().any(|member| member == name) {
                        members.push(name.clone());
                    }
                }
            }
            GuildUpdate::MemberRemoved { name, .. } => {
                if let Some(members) = &mut self.members {
                    members.retain(|member| member != name);
                }
            }
            GuildUpdate::Invite {
                inviter,
                guild_id,
                rank,
            } => {
                self.invitations
                    .retain(|invitation| invitation.inviter != *inviter);
                if self.invitations.len() == INVITATIONS {
                    self.invitations.remove(0);
                }
                self.invitations.push(Invitation {
                    inviter: inviter.clone(),
                    guild_id: *guild_id,
                    rank: *rank,
                });
            }
            _ => (),
        }
    }

    /// The member a request names, spelled as the member list spells them.
    fn member(&self, name: &str) -> Result<String, &'static str> {
        let Some(members) = &self.members else {
            return Err("Wait for your guild's member list.");
        };
        members
            .iter()
            .find(|member| member.eq_ignore_ascii_case(name.trim()))
            .cloned()
            .ok_or("No member of your guild has that name.")
    }

    /// The request a command makes, or why it cannot be made, with the
    /// official client's line where it has one.
    fn request(
        &mut self,
        command: &GuildCommand,
        world: &World,
    ) -> Result<Request, (&'static str, Option<u32>)> {
        let unofficial = |reason| (reason, None);
        let guild = world
            .player
            .as_ref()
            .and_then(|player| player.listing.guild);
        let in_guild = || guild.ok_or(unofficial("You are not in a guild."));
        Ok(match command {
            GuildCommand::RequestMotd => Request::GuildMotd(
                guild
                    .filter(|guild| *guild <= LAST_GUILD)
                    .ok_or(("You are not in a guild.", Some(NO_GUILD)))?,
            ),
            GuildCommand::AnswerInvite {
                inviter, answer, ..
            } => {
                let index = self
                    .invitations
                    .iter()
                    .position(|invitation| invitation.inviter == *inviter)
                    .ok_or(unofficial(
                        "No guild invitation from them is waiting for an answer.",
                    ))?;
                let invitation = self.invitations.remove(index);
                Request::AnswerGuildInvite {
                    inviter: invitation.inviter,
                    guild_id: invitation.guild_id,
                    rank: invitation.rank,
                    answer: *answer,
                }
            }
            GuildCommand::Invite { name, officer, .. } => {
                let guild_id = in_guild()?;
                let name = name.trim();
                if name.is_empty() {
                    return Err(unofficial("Name the player to invite."));
                }
                Request::GuildInvite {
                    name: name.to_owned(),
                    guild_id,
                    officer: *officer,
                }
            }
            GuildCommand::Remove { name, .. } => {
                let guild_id = in_guild()?;
                Request::GuildRemove {
                    name: self.member(name).map_err(unofficial)?,
                    guild_id,
                }
            }
            GuildCommand::SetMotd { motd, .. } => {
                in_guild()?;
                let motd = motd.trim();
                Request::SetGuildMotd(if motd.len() >= MOTD_LIMIT {
                    String::new()
                } else {
                    motd.to_owned()
                })
            }
            GuildCommand::MakeLeader { name, .. } => {
                in_guild()?;
                Request::GuildMakeLeader(self.member(name).map_err(unofficial)?)
            }
            GuildCommand::SetPublicNote {
                guild_id,
                name,
                note,
            } => {
                if in_guild()? != *guild_id {
                    return Err(unofficial(
                        "That member belongs to an earlier guild roster.",
                    ));
                }
                let rank = world
                    .player
                    .as_ref()
                    .and_then(|player| player.listing.guild_rank);
                if !matches!(rank, Some(GuildRank::Officer | GuildRank::Leader)) {
                    return Err(unofficial(
                        "Only a guild officer or leader can change a public note.",
                    ));
                }
                Request::GuildPublicNote {
                    guild_id: *guild_id,
                    name: self.member(name).map_err(unofficial)?,
                    note: note.clone(),
                }
            }
            GuildCommand::Demote { name, .. } => {
                in_guild()?;
                Request::GuildDemote(self.member(name).map_err(unofficial)?)
            }
            // The program sends a war whatever the player's rank, naming the
            // other guild's leader, and the server decides (0x49db44).
            GuildCommand::DeclareWar { name, days } => Request::GuildWar {
                name: other_leader(name)?,
                guild_id: in_guild()?,
                days: *days,
            },
            GuildCommand::MakePeace { name } => peace(name, in_guild()?, world)?,
            GuildCommand::Disband => disband(in_guild()?, world)?,
        })
    }
}

/// Peace with the guild a leader is named of, which only the player's own
/// guild's leader offers; the program prints its line for anyone else and
/// sends nothing (0x49dc19).
fn peace(name: &str, guild_id: u32, world: &World) -> Result<Request, (&'static str, Option<u32>)> {
    if !leader(world) {
        return Err((
            "Only your guild's leader can offer peace.",
            Some(PEACE_NOT_LEADER),
        ));
    }
    Ok(Request::GuildPeace {
        name: other_leader(name)?,
        guild_id,
    })
}

/// Disbanding the player's guild, which only its leader is asked about;
/// the program says so to anyone else and sends nothing (0x49c472).
fn disband(guild_id: u32, world: &World) -> Result<Request, (&'static str, Option<u32>)> {
    if leader(world) {
        Ok(Request::GuildDelete { guild_id })
    } else {
        Err((
            "Only your guild's leader can disband it.",
            Some(DISBAND_NOT_LEADER),
        ))
    }
}

/// Whether the player leads their guild.
fn leader(world: &World) -> bool {
    world
        .player
        .as_ref()
        .and_then(|player| player.listing.guild_rank)
        == Some(GuildRank::Leader)
}

/// The other guild's leader a war or peace names, trimmed.
fn other_leader(name: &str) -> Result<String, (&'static str, Option<u32>)> {
    let name = name.trim();
    if name.is_empty() {
        return Err(("Name the other guild's leader.", None));
    }
    Ok(name.to_owned())
}

impl Feature for Guilds {
    fn capabilities(&self) -> Vec<crate::world::Capability> {
        use crate::world::Capability;
        let mut offered = vec![Capability::GuildRoster, Capability::GuildManagement];
        if self.wars {
            offered.push(Capability::GuildWars);
        }
        offered
    }

    fn hears(&self, message: &Message, _world: &World) -> bool {
        matches!(message, Message::Event(WorldEvent::Guild(_)))
    }

    fn admit(&mut self, message: &Message, _world: &mut World, _now: Instant) -> Result<()> {
        self.follow(message);
        if let Message::Event(WorldEvent::Guild(update)) = message {
            self.staged.push(update.clone());
        }
        Ok(())
    }

    fn admitted(&mut self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        self.identity = Self::identity(world);
        let retained = self
            .transfer
            .0
            .lock()
            .expect("guild transfer poisoned")
            .take();
        if self.identity.is_none() {
            self.members = None;
        } else if self.members.is_none() {
            self.members = retained
                .filter(|retained| {
                    retained.session_id != world.session_id()
                        && retained.destination == *world.zone
                        && self.identity.as_ref().is_some_and(|(name, guild)| {
                            *name == retained.character && *guild == retained.guild_id
                        })
                })
                .map(|retained| retained.members);
        }
        // Apply admission-time changes after inheritance, in received order.
        // The host must hear them too, once its Entered event bound the roster.
        for update in std::mem::take(&mut self.staged) {
            let message = Message::Event(WorldEvent::Guild(update.clone()));
            self.observe(&message, world, out)?;
            out.log
                .send(super::ClientEvent::World(WorldEvent::Guild(update)))?;
        }
        Ok(())
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        match command {
            ClientCommand::Guild(stamped) => {
                self.wars
                    || !matches!(
                        stamped.command,
                        GuildCommand::DeclareWar { .. } | GuildCommand::MakePeace { .. }
                    )
            }
            _ => false,
        }
    }

    fn after_command(&mut self, world: &World) {
        // A host crossing can be approved by the very next receive. Capture
        // its destination before that reply consumes the pending offer.
        self.membership(world);
        self.transferring(world);
    }

    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        let ClientCommand::Guild(stamped) = command else {
            return Ok(());
        };
        self.membership(world);
        match self.request(&stamped.command, world) {
            Ok(request) => match out.encode(&request) {
                Ok(packet) => Ok(out.send(&packet)?),
                Err(_) => Err(Refused::because("That guild request cannot be sent.").into()),
            },
            Err((reason, official)) => Err(Refused::because(reason).officially(official).into()),
        }
    }

    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        _out: &mut Out<'_, '_>,
    ) -> Result<()> {
        self.membership(world);
        let guild = self.identity.as_ref().map(|(_, guild)| *guild);
        match message {
            Message::Event(WorldEvent::Guild(
                GuildUpdate::MemberAdded { guild_id, .. }
                | GuildUpdate::MemberRemoved { guild_id, .. }
                | GuildUpdate::MemberRenamed { guild_id, .. }
                | GuildUpdate::Disbanded { guild_id },
            )) if Some(*guild_id) != guild => return Ok(()),
            _ => (),
        }
        self.follow(message);
        match message {
            Message::Event(WorldEvent::Guild(GuildUpdate::MemberRenamed {
                old_name,
                new_name,
                ..
            })) => {
                if let Some(members) = &mut self.members {
                    for member in members.iter_mut().filter(|member| *member == old_name) {
                        member.clone_from(new_name);
                    }
                }
            }
            Message::Event(WorldEvent::Guild(GuildUpdate::Disbanded { .. })) => {
                self.members = None;
                self.transfer.clear();
            }
            Message::Event(WorldEvent::Guild(GuildUpdate::MemberRemoved { name, .. }))
                if self.identity.as_ref().is_some_and(|(own, _)| own == name) =>
            {
                self.members = None;
                self.transfer.clear();
            }
            _ => (),
        }
        self.transferring(world);
        Ok(())
    }

    fn tick(
        &mut self,
        _now: std::time::Instant,
        world: &mut World,
        _out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if !world.ready() {
            return Ok(());
        }
        self.membership(world);
        self.transferring(world);
        Ok(())
    }

    /// Invitations never outlive their zone. Only the lifecycle's bound
    /// departure can leave canonical names for the next admission.
    fn connection_ended(&mut self, world: &mut World) {
        if world.lifecycle.departing() {
            // The zone may close before a tick has seen where it approved.
            self.transferring(world);
        } else {
            self.transfer.clear();
        }
        self.members = None;
        self.invitations.clear();
    }
}

#[cfg(test)]
mod tests;
