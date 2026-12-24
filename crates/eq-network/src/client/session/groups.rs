//! Group consent and server-reported membership. Titanium's native senders
//! (0x49d3cc, 0x49d654, 0x49d7b6, 0x49d8bd) distinguish initial and existing
//! groups. P99 uses that path; emulator compatibility senders stay separate.
//! A submitted answer is not membership. Consent uses an admission plus a
//! local monotonic generation, never a fabricated wire identifier.
use super::{
    feature::{Feature, Handled, Out, Refused, World},
    ClientCommand, ClientEvent,
};
use anyhow::Result;
use eq_network_game::group::GroupCommand;
use eq_network_game::server_rules::GroupRequests;
use eq_network_game::{
    group::{GroupUpdate, InvitationId, InvitationKind, InvitationRefusal, TitaniumRequest},
    message::Message,
    request::Request,
    world::WorldEvent,
};
use std::time::Instant;

/// What lets this feature, and no other, write its part of the shared world.
pub(super) struct Owner(());

/// This feature's token for [`super::feature::Owned::write`].
const OWNER: Owner = Owner(());

const NO_ONE_NAMED: u32 = 12268;
const NOT_THE_LEADER: u32 = 12267;
const YOURSELF: u32 = 12270;
const FULL: u32 = 12275;
const OTHERS: usize = 5;

#[derive(Default)]
struct Group {
    leader: Option<String>,
    members: Vec<String>,
}

impl Group {
    fn listed(leader: &str, members: &[String], player: &str) -> Option<Self> {
        let mut group = Self {
            leader: (!leader.is_empty()).then(|| leader.to_owned()),
            members: Vec::new(),
        };
        for member in members {
            if !member.is_empty()
                && !member.eq_ignore_ascii_case(player)
                && !group
                    .members
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(member))
            {
                group.members.push(member.clone());
            }
        }
        (group.leader.is_some() || !group.members.is_empty()).then_some(group)
    }
}

struct Invitation {
    inviter: String,
    kind: InvitationKind,
    id: InvitationId,
}

/// One owner for this admission's invitations and membership guards.
pub(super) struct Groups {
    /// The packets requests go in, and what must be known first.
    requests: GroupRequests,
    invitation: Option<Invitation>,
    next_generation: u64,
    joining: bool,
    rejected: Option<(String, InvitationRefusal)>,
    group: Option<Group>,
    membership_known: bool,
    staged: Vec<GroupUpdate>,
}

impl Groups {
    // A rank never creates membership, even when the previous message in the
    // same packet removed this player.
    fn orphan_rank(&self, update: &GroupUpdate) -> bool {
        self.group.is_none() && matches!(update, GroupUpdate::TargetsTargetRank { .. })
    }

    /// Groups whose requests go as the server takes them.
    pub(super) const fn new(requests: GroupRequests) -> Self {
        Self {
            requests,
            invitation: None,
            next_generation: 0,
            joining: false,
            rejected: None,
            group: None,
            membership_known: false,
            staged: Vec::new(),
        }
    }

    /// Whether requests are the Titanium program's own.
    const fn native(&self) -> bool {
        match self.requests {
            GroupRequests::Native => true,
            GroupRequests::Stock => false,
        }
    }

    /// Why an invitation is refused before it is sent, in the program's
    /// order (0x49d3cc): a member who is not the leader, then no one named,
    /// then the player naming themself; a full group last, as the server
    /// would say.
    fn refusal(&self, name: &str, player: &str) -> Option<(&'static str, u32)> {
        if self
            .group
            .as_ref()
            .and_then(|group| group.leader.as_ref())
            .is_some_and(|leader| !leader.eq_ignore_ascii_case(player))
        {
            return Some(("Only the group's leader may invite.", NOT_THE_LEADER));
        }
        if name.is_empty() {
            return Some(("Name a player to invite, or target one.", NO_ONE_NAMED));
        }
        if name.eq_ignore_ascii_case(player) {
            return Some(("You cannot invite yourself.", YOURSELF));
        }
        let group = self.group.as_ref()?;
        (group.members.len() >= OTHERS).then_some(("The group is full.", FULL))
    }

    fn project_group(&self, world: &mut World) {
        *world.grouped.write(&OWNER) = self.group.is_some();
        world.trade_group.write(&OWNER).clear();
        if let Some(group) = &self.group {
            world
                .trade_group
                .write(&OWNER)
                .extend(group.leader.iter().chain(&group.members).cloned());
        }
    }

    fn follow_news(&mut self, update: &GroupUpdate, player: &str) {
        match update {
            GroupUpdate::Invited {
                inviter,
                player: invitee,
                kind,
                id: Some(id),
            } if invitee.eq_ignore_ascii_case(player)
                && !inviter.is_empty()
                && self.invitation.is_none()
                && self.group.is_none()
                && !self.joining =>
            {
                self.invitation = Some(Invitation {
                    inviter: inviter.clone(),
                    kind: *kind,
                    id: *id,
                });
            }
            GroupUpdate::Formed { leader } => {
                self.membership_known = true;
                self.group.get_or_insert_with(Group::default).leader =
                    (!leader.is_empty()).then(|| leader.clone());
            }
            GroupUpdate::Joined { member } if !member.is_empty() => {
                self.membership_known = true;
                let group = self.group.get_or_insert_with(Group::default);
                if !member.eq_ignore_ascii_case(player)
                    && !group
                        .members
                        .iter()
                        .any(|name| name.eq_ignore_ascii_case(member))
                {
                    group.members.push(member.clone());
                }
            }
            GroupUpdate::Left { member } if member.eq_ignore_ascii_case(player) => {
                self.membership_known = true;
                self.group = None;
                self.invitation = None;
                self.joining = false;
            }
            GroupUpdate::Left { member } => {
                if let Some(group) = self.group.as_mut() {
                    group
                        .members
                        .retain(|name| !name.eq_ignore_ascii_case(member));
                    if group
                        .leader
                        .as_ref()
                        .is_some_and(|name| name.eq_ignore_ascii_case(member))
                    {
                        group.leader = None;
                    }
                }
            }
            GroupUpdate::Members { leader, members } => {
                self.membership_known = true;
                self.group = Group::listed(leader, members, player);
                self.joining = false;
                self.invitation = None;
            }
            GroupUpdate::Leader { name } => {
                if let Some(group) = self.group.as_mut() {
                    group.leader = (!name.is_empty()).then(|| name.clone());
                }
            }
            GroupUpdate::Disbanded => {
                self.membership_known = true;
                self.group = None;
                self.joining = false;
                self.invitation = None;
            }
            _ => {}
        }
        if self.group.is_some() {
            self.invitation = None;
            self.joining = false;
        }
    }

    fn answer(&mut self, accept: bool, out: &mut Out<'_, '_>) -> Handled {
        let Some(invitation) = &self.invitation else {
            return Ok(());
        };
        let inviter = invitation.inviter.clone();
        let request = if self.native() {
            Request::TitaniumGroup(if accept {
                TitaniumRequest::Follow {
                    inviter: inviter.clone(),
                    kind: invitation.kind,
                }
            } else {
                TitaniumRequest::Decline {
                    inviter: inviter.clone(),
                }
            })
        } else if accept {
            Request::FollowGroup(inviter.clone())
        } else {
            Request::DeclineGroup(inviter.clone())
        };
        // A failed submission retains the offer. A successful submission
        // consumes consent once, while the outcome remains unknown.
        out.request(&request)?;
        self.invitation = None;
        self.joining = accept;
        let sent = if accept {
            GroupUpdate::Following { inviter }
        } else {
            GroupUpdate::Declining { inviter }
        };
        Ok(out.log.send(ClientEvent::World(WorldEvent::Group(sent)))?)
    }
}

impl Feature for Groups {
    #[cfg(test)]
    fn kept_rules(&self) -> Vec<(&'static str, String)> {
        vec![("group_requests", format!("{:?}", self.requests))]
    }

    fn capabilities(&self) -> Vec<crate::world::Capability> {
        vec![crate::world::Capability::Grouping]
    }

    fn explain(&mut self, message: &mut Message, world: &World, _now: Instant) {
        if world.ready()
            && matches!(message, Message::Event(WorldEvent::Group(update)) if self.orphan_rank(update))
        {
            *message = Message::Dropped("group leadership with no group known");
            return;
        }
        let Message::Event(WorldEvent::Group(GroupUpdate::Invited {
            inviter,
            player,
            id,
            ..
        })) = message
        else {
            return;
        };
        // Offers before admission, addressed elsewhere, or malformed cannot
        // acquire a consent identity or cause an automatic response.
        if !world.ready()
            || !world
                .player
                .as_ref()
                .is_some_and(|own| own.name.eq_ignore_ascii_case(player))
            || inviter.is_empty()
        {
            *message = Message::Dropped("a group invitation the player cannot answer");
            return;
        }
        let refusal = if self.invitation.is_some() {
            Some(InvitationRefusal::Waiting)
        } else if self.group.is_some() || self.joining {
            Some(InvitationRefusal::Unavailable)
        } else {
            None
        };
        if let Some(reason) = refusal {
            self.rejected = Some((inviter.clone(), reason));
            *message = Message::Withheld;
        } else if let Some(next) = self
            .next_generation
            .checked_add(1)
            .and_then(InvitationId::new)
        {
            self.next_generation = next.get();
            *id = Some(next);
        } else {
            *message = Message::Dropped("a group invitation past the most one zone visit numbers");
        }
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(command, ClientCommand::Group(_))
    }

    fn carry_out(
        &mut self,
        command: &ClientCommand,
        _world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        let ClientCommand::Group(stamped) = command else {
            return Ok(());
        };
        match &stamped.command {
            GroupCommand::Invite { name, .. } => {
                let name = name.trim();
                if self.native() && !self.membership_known {
                    return Err(
                        Refused::because("Group membership has not been reported yet.").into(),
                    );
                }
                if let Some((reason, string_id)) = self.refusal(name, out.sender.name) {
                    return Err(Refused::because(reason).officially(string_id).into());
                }
                if self.native()
                    && (self.joining || self.group.as_ref().is_some_and(|g| g.leader.is_none()))
                {
                    return Err(
                        Refused::because("Group leadership has not been reported yet.").into(),
                    );
                }
                let leading = self
                    .group
                    .as_ref()
                    .and_then(|group| group.leader.as_ref())
                    .is_some_and(|leader| leader.eq_ignore_ascii_case(out.sender.name));
                let request = if self.native() {
                    Request::TitaniumGroup(TitaniumRequest::Invite {
                        player: name.to_owned(),
                        leading,
                    })
                } else {
                    Request::InviteToGroup {
                        name: name.to_owned(),
                        leading,
                    }
                };
                out.request(&request)?;
                Ok(out.log.send(ClientEvent::World(WorldEvent::Group(
                    GroupUpdate::Inviting {
                        player: name.to_owned(),
                    },
                )))?)
            }
            GroupCommand::Follow {
                inviter,
                invitation_id,
                ..
            }
            | GroupCommand::Decline {
                inviter,
                invitation_id,
                ..
            } => {
                if !self.invitation.as_ref().is_some_and(|offer| {
                    *invitation_id == Some(offer.id) && offer.inviter.eq_ignore_ascii_case(inviter)
                }) {
                    return Err(
                        Refused::because("That group invitation is no longer waiting.").into(),
                    );
                }
                Ok(self.answer(matches!(stamped.command, GroupCommand::Follow { .. }), out)?)
            }
            GroupCommand::Disband if self.invitation.is_some() => Ok(self.answer(false, out)?),
            GroupCommand::Disband => Ok(out.request(&if self.native() {
                Request::TitaniumGroup(TitaniumRequest::Leave)
            } else {
                Request::Disband
            })?),
        }
    }

    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if let Some((inviter, reason)) = self.rejected.take() {
            if self.native() {
                out.request_or_end(&Request::TitaniumGroup(TitaniumRequest::Refuse {
                    inviter,
                    reason,
                }))?;
            }
        }
        if let Message::Event(WorldEvent::Group(update)) = message {
            self.follow_news(update, out.sender.name);
            self.project_group(world);
        }
        Ok(())
    }

    fn hears(&self, message: &Message, _world: &World) -> bool {
        matches!(
            message,
            Message::Event(WorldEvent::Group(
                GroupUpdate::Members { .. }
                    | GroupUpdate::Leader { .. }
                    | GroupUpdate::Joined { .. }
                    | GroupUpdate::Left { .. }
                    | GroupUpdate::Formed { .. }
                    | GroupUpdate::TargetsTargetRank { .. }
                    | GroupUpdate::Disbanded
            ))
        )
    }

    fn admit(&mut self, message: &Message, _world: &mut World, _now: Instant) -> Result<()> {
        if let Message::Event(WorldEvent::Group(
            update @ (GroupUpdate::Members { .. }
            | GroupUpdate::Leader { .. }
            | GroupUpdate::Joined { .. }
            | GroupUpdate::Left { .. }
            | GroupUpdate::Formed { .. }
            | GroupUpdate::TargetsTargetRank { .. }
            | GroupUpdate::Disbanded),
        )) = message
        {
            self.staged.push(update.clone());
        }
        Ok(())
    }

    fn admitted(&mut self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        for update in std::mem::take(&mut self.staged) {
            if self.orphan_rank(&update) {
                continue;
            }
            self.follow_news(&update, out.sender.name);
            self.project_group(world);
            out.log
                .send(ClientEvent::World(WorldEvent::Group(update)))?;
        }
        Ok(())
    }

    fn connection_ended(&mut self, world: &mut World) {
        *world.grouped.write(&OWNER) = false;
        world.trade_group.write(&OWNER).clear();
        self.invitation = None;
        self.rejected = None;
        self.group = None;
        self.membership_known = false;
        self.staged.clear();
        self.joining = false;
    }
}

#[cfg(test)]
mod tests;
