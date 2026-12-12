//! Explicit selected-member Find PC requests and stateless incoming geometry.
use super::{
    Handled, Instant, Message, Out, RaidCommand, RaidUpdate, Raids, Refused, Request, Stamped,
    World, WorldEvent,
};
use eq_network_game::{
    raid::find_pc::{self, Geometry, Point},
    stamp::Admitted,
    world::SpawnKind,
};
use std::collections::{BTreeMap, BTreeSet};

/// Per-admission receive turns and input deduplication; no route or reply owner.
#[derive(Default)]
pub(super) struct State {
    births: BTreeMap<u16, Instant>,
    changed: Option<Instant>,
    submitted: Option<(Instant, BTreeSet<(String, u16)>)>,
}
impl State {
    /// A new spawn record is a new received incarnation even if its ID/name
    /// repeat. Position/appearance updates do not manufacture a new incarnation.
    pub(super) fn entities(&mut self, message: &Message, now: Instant) {
        match message {
            Message::Event(WorldEvent::Spawns(spawns)) => {
                for spawn in spawns {
                    if spawn.spawn_id != 0 {
                        self.births.insert(spawn.spawn_id, now);
                    }
                }
            }
            Message::Event(WorldEvent::Despawn(id)) => {
                self.births.remove(id);
            }
            Message::Event(WorldEvent::Death(death)) => {
                if let Ok(id) = u16::try_from(death.spawn_id) {
                    self.births.remove(&id);
                }
            }
            _ => {}
        }
    }

    pub(super) fn raid_news(&mut self, update: &RaidUpdate, now: Instant) {
        if matches!(
            update,
            RaidUpdate::Created { .. }
                | RaidUpdate::Disbanded
                | RaidUpdate::Removed { .. }
                | RaidUpdate::Added(_)
                | RaidUpdate::Listed(_)
                | RaidUpdate::Moved(_)
                | RaidUpdate::Leader { .. }
                | RaidUpdate::DelegationExpansion { .. }
                | RaidUpdate::Leadership { .. }
                | RaidUpdate::FindPcRank { .. }
        ) {
            self.changed = Some(now);
        }
    }

    /// Validate exact selected current entity and its local receive turn.
    fn selected_player(&self, stamp: Instant, name: &str, spawn_id: u16, world: &World) -> Handled {
        let Some(spawn) = world.spawns.get(spawn_id).filter(|spawn| {
            spawn_id != 0
                && spawn.kind == SpawnKind::Player
                && spawn.name.eq_ignore_ascii_case(name)
                && spawn.hp_percent.is_some_and(|hp| (1..=100).contains(&hp))
        }) else {
            return Err(Refused::because(
                "Find PC requires the selected current living player in this zone.",
            )
            .into());
        };
        let same_name = world
            .spawns
            .all()
            .filter(|other| {
                other.kind == SpawnKind::Player && other.name.eq_ignore_ascii_case(name)
            })
            .take(2)
            .count();
        if same_name != 1
            || self
                .births
                .get(&spawn.spawn_id)
                .is_none_or(|received| stamp < *received)
        {
            return Err(Refused::because(
                "The selected player incarnation is unknown or changed; select it again.",
            )
            .into());
        }
        if self.duplicate(stamp, name, spawn_id) {
            return Err(
                Refused::because("This queued Find PC action was already submitted.").into(),
            );
        }
        Ok(())
    }

    fn duplicate(&self, stamp: Instant, name: &str, id: u16) -> bool {
        self.submitted.as_ref().is_some_and(|(latest, selected)| {
            stamp < *latest
                || (stamp == *latest && selected.contains(&(name.to_ascii_lowercase(), id)))
        })
    }

    fn sent(&mut self, stamp: Instant, name: &str, id: u16) {
        let (latest, selected) = self
            .submitted
            .get_or_insert_with(|| (stamp, BTreeSet::new()));
        if stamp > *latest {
            *latest = stamp;
            selected.clear();
        }
        selected.insert((name.to_ascii_lowercase(), id));
    }
}

impl Raids {
    /// Keep the Find projection separate while sharing received bank/reset order.
    pub(super) fn find_authority(&mut self, update: &RaidUpdate, now: Instant) {
        self.find_pc.raid_news(update, now);
        if let Some(raid) = self.raid.as_mut() {
            match update {
                RaidUpdate::FindPcRank { rank } => raid.find_pc_rank = *rank,
                RaidUpdate::DelegationExpansion { .. }
                | RaidUpdate::Leader { .. }
                | RaidUpdate::Leadership { .. } => raid.find_pc_rank = None,
                _ => {}
            }
        }
    }

    /// Geometry is an unattributed fact of this admission. No sender-side
    /// selection, pending request or timestamp is attached to its payload.
    pub(super) fn find_geometry(
        &mut self,
        message: &Message,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> anyhow::Result<()> {
        self.find_pc.entities(message, out.now);
        let Message::FindGeometry(geometry) = message else {
            return Ok(());
        };
        if !world.ready() {
            return Ok(());
        }
        let event = match geometry {
            Ok(geometry) => geometry.clone(),
            Err(error) => {
                out.log
                    .diagnostic(format!("Find Person geometry rejected: {error}"))?;
                Geometry::Unknown
            }
        };
        out.log
            .send(super::ClientEvent::World(WorldEvent::FindGeometry(
                Admitted {
                    session_id: world.session_id(),
                    event,
                },
            )))
    }

    pub(super) fn find_member(
        &mut self,
        stamped: &Stamped<RaidCommand>,
        selected: &str,
        spawn_id: u16,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        if !world.ready() || world.lifecycle.blocks_motion() {
            return Err(
                Refused::because("Find PC requires the current active zone admission.").into(),
            );
        }
        if self.held.is_some() || !self.released.is_empty() {
            return Err(Refused::because("Wait for the current raid roster update.").into());
        }
        let Some(raid) = self.raid.as_ref() else {
            return Err(Refused::because("You are not in a raid.").into());
        };
        if self
            .find_pc
            .changed
            .is_none_or(|received| stamped.stamp.created < received)
        {
            return Err(Refused::because(
                "Raid Find PC prerequisites changed; select the member again.",
            )
            .into());
        }
        if let Err(reason) = find_pc::eligibility(
            raid.members.iter().map(|member| member.name.as_str()),
            self.delegation_expansion,
            raid.find_pc_rank,
        ) {
            return Err(Refused::because(reason.reason()).into());
        }
        let Some(member) = raid.member(selected.trim()) else {
            return Err(
                Refused::because("Select a current member of your raid for Find PC.").into(),
            );
        };
        self.find_pc
            .selected_player(stamped.stamp.created, &member.name, spawn_id, world)?;
        let Some(position) = world
            .body
            .position()
            .or_else(|| world.player.as_ref().map(|player| player.position))
        else {
            return Err(Refused::because(
                "The current local player position is unavailable for Find PC.",
            )
            .into());
        };
        let from = Point::from_eq_position(position);
        if !from.is_finite() {
            return Err(Refused::because(
                "The current local player position is unsupported for Find PC.",
            )
            .into());
        }
        let canonical = member.name.clone();
        out.request(&Request::RaidFindPc { spawn_id, from })?;
        self.find_pc
            .sent(stamped.stamp.created, &canonical, spawn_id);
        Ok(())
    }
}
