//! The current roster incarnation owns effective ranks and received roles.
use super::*;
use eq_network_game::raid::delegation::{Ranks, Role, Update, SLOTS};

#[derive(Default)]
pub(super) struct State {
    /// Only received effective-raid bank replacements write these ranks.
    pub(super) ranks: Option<Ranks>,
    /// Direct bounded native indices; raw fields still reach the host.
    pub(super) roles: [[Option<Update>; SLOTS]; 2],
}
impl State {
    pub(super) fn clear_roles(&mut self) {
        self.roles = Default::default();
    }
    pub(super) fn receive(&mut self, update: &Update) {
        let (Some(role), Some(slot)) = (update.role(), update.cache_slot()) else {
            return;
        };
        let cache = &mut self.roles[role.index()];
        // A name cannot retain an old slot after its received reassignment.
        for known in cache.iter_mut() {
            if known
                .as_ref()
                .is_some_and(|known| known.name.eq_ignore_ascii_case(&update.name))
            {
                *known = None;
            }
        }
        cache[slot] = (update.action == 0 && update.entity_id != 0 && !update.name.is_empty())
            .then(|| update.clone());
    }

    pub(super) fn remove(&mut self, member: &str) {
        for known in self.roles.iter_mut().flatten() {
            if known
                .as_ref()
                .is_some_and(|known| known.name.eq_ignore_ascii_case(member))
            {
                *known = None;
            }
        }
    }
}

impl Raids {
    /// Follow the same resolved order as host events, including held removals.
    pub(super) fn delegation_news(&mut self, update: &RaidUpdate, now: Instant, player: &str) {
        match update {
            RaidUpdate::Created { .. } | RaidUpdate::Disbanded | RaidUpdate::Leader { .. } => {
                self.delegation_pending = None;
            }
            RaidUpdate::Removed { member } => {
                if member.eq_ignore_ascii_case(player)
                    || self
                        .delegation_pending
                        .as_ref()
                        .is_some_and(|(_, name)| name.eq_ignore_ascii_case(member))
                {
                    self.delegation_pending = None;
                }
            }
            RaidUpdate::DelegationExpansion { .. } => {
                if let Some(raid) = self.raid.as_mut() {
                    raid.delegation = State::default();
                }
                self.delegation_pending = None;
            }
            RaidUpdate::Added(_)
            | RaidUpdate::Listed(_)
            | RaidUpdate::Moved(_)
            | RaidUpdate::Leadership { .. }
            | RaidUpdate::Delegation(_) => {}
            _ => return,
        }
        self.delegation_changed = Some(now);
    }

    /// The request carries no predicted delegate. Unknown authority is refused.
    pub(super) fn delegate(
        &mut self,
        stamped: &Stamped<RaidCommand>,
        role: Role,
        selected: &str,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        if self.held.is_some() || !self.released.is_empty() {
            return Err(Refused::because("Wait for the current raid roster update.").into());
        }
        if self
            .delegation_changed
            .is_none_or(|changed| stamped.stamp.created < changed)
        {
            return Err(Refused::because(
                "Raid delegation prerequisites changed; select the member again.",
            )
            .into());
        }
        let Some(raid) = self.raid.as_ref() else {
            return Err(Refused::because("You are not in a raid.").into());
        };
        if !raid.led_by(out.sender.name) {
            return Err(
                Refused::because("Only the raid leader can delegate this raid role.")
                    .officially(NOT_THE_LEADER)
                    .into(),
            );
        }
        let members: std::collections::BTreeSet<_> = raid
            .members
            .iter()
            .filter(|member| !member.name.is_empty())
            .map(|member| member.name.to_ascii_lowercase())
            .collect();
        if !(18..=72).contains(&members.len()) {
            return Err(Refused::because(
                "Raid delegation requires at least 18 received raid members.",
            )
            .into());
        }
        match self.delegation_expansion {
            Some(true) => {}
            Some(false) => {
                return Err(Refused::because(
                    "This admission does not enable raid leadership delegation.",
                )
                .into())
            }
            None => {
                return Err(Refused::because(
                    "Raid delegation expansion eligibility has not been reported.",
                )
                .into())
            }
        }
        match raid.delegation.ranks.and_then(|ranks| ranks.permits(role)) {
            Some(true) => {}
            Some(false) => {
                return Err(Refused::because(
                    "The effective raid leader lacks this delegation rank.",
                )
                .into())
            }
            None => {
                return Err(Refused::because(
                    "Effective raid delegation leadership has not been reported.",
                )
                .into())
            }
        }
        let Some(member) = raid.member(selected.trim()) else {
            return Err(Refused::because("Select a current member of your raid.")
                .officially(NOT_IN_RAID)
                .into());
        };
        if self.delegation_pending.is_some() {
            return Err(
                Refused::because("A raid delegation request is awaiting server news.").into(),
            );
        }
        let canonical = member.name.clone();
        out.request(&Request::RaidDelegate {
            role,
            member: canonical.clone(),
        })?;
        self.delegation_pending = Some((role, canonical));
        Ok(())
    }
}
