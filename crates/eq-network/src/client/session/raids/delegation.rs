//! The current roster incarnation owns effective ranks and received roles.
use super::{
    Handled, Instant, Out, RaidCommand, RaidUpdate, Raids, Refused, Request, Stamped, NOT_IN_RAID,
    NOT_THE_LEADER,
};
use eq_network_game::raid::delegation::{Ranks, Role, Roles};

/// Distinct explicit actions at the latest submitted stamp. Current membership
/// and two roles bound this set to at most 144 canonical member/role pairs.
pub(super) struct Submitted {
    stamp: Instant,
    actions: Vec<(Role, String)>,
}
impl Submitted {
    fn duplicate(&self, stamp: Instant, role: Role, member: &str) -> bool {
        stamp < self.stamp
            || (stamp == self.stamp
                && self.actions.iter().any(|(sent_role, sent_name)| {
                    *sent_role == role && sent_name.eq_ignore_ascii_case(member)
                }))
    }
}

#[derive(Default)]
pub(super) struct State {
    /// Only received effective-raid bank replacements write these ranks.
    pub(super) ranks: Option<Ranks>,
    /// Direct bounded native indices; raw fields still reach the host.
    pub(super) roles: Roles,
}
impl Raids {
    /// Follow the same resolved order as host events, including held removals.
    pub(super) fn delegation_news(&mut self, update: &RaidUpdate, now: Instant) {
        match update {
            RaidUpdate::DelegationExpansion { .. } => {
                if let Some(raid) = self.raid.as_mut() {
                    raid.delegation = State::default();
                }
            }
            RaidUpdate::Created { .. }
            | RaidUpdate::Disbanded
            | RaidUpdate::Leader { .. }
            | RaidUpdate::Removed { .. }
            | RaidUpdate::Added(_)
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
        if let Err(unavailable) = eq_network_game::raid::delegation::eligibility(
            role,
            out.sender.name,
            raid.leader.as_deref(),
            raid.members.iter().map(|member| member.name.as_str()),
            self.delegation_expansion,
            raid.delegation.ranks,
        ) {
            let mut refusal = Refused::because(unavailable.reason());
            if unavailable == eq_network_game::raid::delegation::Unavailable::NotLeader {
                refusal = refusal.officially(NOT_THE_LEADER);
            }
            return Err(refusal.into());
        }
        let Some(member) = raid.member(selected.trim()) else {
            return Err(Refused::because("Select a current member of your raid.")
                .officially(NOT_IN_RAID)
                .into());
        };
        if self
            .delegation_submitted
            .as_ref()
            .is_some_and(|submitted| submitted.duplicate(stamped.stamp.created, role, &member.name))
        {
            return Err(Refused::because(
                "This queued raid delegation action was already submitted.",
            )
            .into());
        }
        let canonical = member.name.clone();
        out.request(&Request::RaidDelegate {
            role,
            member: canonical.clone(),
        })?;
        let submitted = self.delegation_submitted.get_or_insert_with(|| Submitted {
            stamp: stamped.stamp.created,
            actions: Vec::new(),
        });
        if stamped.stamp.created > submitted.stamp {
            submitted.stamp = stamped.stamp.created;
            submitted.actions.clear();
        }
        submitted.actions.push((role, canonical));
        Ok(())
    }
}
