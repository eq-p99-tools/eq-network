//! Everyone in the zone: the spawn table, which only this feature changes,
//! and the read view other features check their targets against.
use super::{
    feature::{Feature, Out, World},
    ClientEvent,
};
use anyhow::{ensure, Result};
use eq_network_game::{
    control::CHARM_IGNORED_RACES,
    message::Message,
    names::TitleChange,
    pets,
    spells::SpellUpdate,
    world::{PostureState, SpawnKind, SpawnState, WorldEvent},
    GameDialect,
};
use std::collections::BTreeMap;
use std::time::Instant;

/// What lets this feature, and no other, write its part of the shared world.
pub(super) struct Owner(());

/// This feature's token for [`super::feature::Owned::write`].
const OWNER: Owner = Owner(());

impl super::feature::Owned<super::sight::Sight, Owner> {
    /// Whether the player sees the invisible now, when that differs from
    /// what was last told; the targeting feature tells it.
    pub(super) fn changed(&mut self) -> Option<bool> {
        self.write(&OWNER).changed()
    }
}

/// The most spawns a Titanium zone can name.
const MOST_SPAWNS: usize = 65_535;

/// The zone's spawns, by spawn ID. Other features read it; only the entities
/// feature changes it.
#[derive(Debug, Default)]
pub(super) struct Spawns(BTreeMap<u16, SpawnState>, Option<u16>);

impl super::feature::Owned<Spawns, Owner> {
    // The validated Titanium entry record is separate from the public spawn list.
    pub(super) fn own_player(&mut self, id: u16) {
        self.write(&OWNER).1 = Some(id);
    }
}

impl Spawns {
    pub(super) fn is_own_player(&self, id: u16) -> bool {
        self.1 == Some(id)
    }

    pub(super) fn get(&self, id: u16) -> Option<&SpawnState> {
        self.0.get(&id)
    }

    /// A spawn without an invisibility appearance. Transaction checks
    /// using this view keep their own existing eligibility.
    pub(super) fn visible(&self, id: u16) -> Option<&SpawnState> {
        self.0.get(&id).filter(|spawn| !spawn.invisible)
    }

    /// Every spawn, seen or not.
    pub(super) fn all(&self) -> impl Iterator<Item = &SpawnState> {
        self.0.values()
    }

    /// The commandable pet, if the spawn records resolve it uniquely.
    pub(super) fn pet(&self, owner: u16) -> Option<u16> {
        pets::owned_pet(owner, self.all())
    }

    /// Puts a spawn in the zone for a test.
    #[cfg(test)]
    pub(super) fn insert(&mut self, spawn: SpawnState) {
        self.0.insert(spawn.spawn_id, spawn);
    }

    /// Converts a seen spawn other than our own to a corpse and clears its pet owner.
    fn forget_own_player(&mut self, id: u32) {
        if self.1.map(u32::from) == Some(id) {
            self.1 = None;
        }
    }

    fn mark_corpse(&mut self, spawn_id: u32, own_spawn: Option<u16>) {
        self.forget_own_player(spawn_id);
        if let Some(spawn) = u16::try_from(spawn_id)
            .ok()
            .filter(|id| Some(*id) != own_spawn)
            .and_then(|id| self.0.get_mut(&id))
        {
            spawn.kind = spawn.kind.corpse();
            spawn.pet_owner = None;
        }
    }

    /// Records what an event says about the zone's spawns.
    fn apply(&mut self, event: &WorldEvent, own_spawn: Option<u16>) {
        match event {
            WorldEvent::Spawns(spawns) => {
                for spawn in spawns {
                    self.forget_own_player(u32::from(spawn.spawn_id));
                    self.0.insert(spawn.spawn_id, spawn.clone());
                }
            }
            WorldEvent::Despawn(id) => {
                self.forget_own_player(u32::from(*id));
                self.0.remove(id);
            }
            WorldEvent::Death(death) => self.mark_corpse(death.spawn_id, own_spawn),
            WorldEvent::Visibility { spawn_id, state } => {
                if let Some(spawn) = self.0.get_mut(spawn_id) {
                    state.apply(spawn);
                }
            }
            WorldEvent::Position {
                spawn_id,
                position,
                velocity,
                ..
            } => {
                if let Some(spawn) = self.0.get_mut(spawn_id) {
                    spawn.position = *position;
                    spawn.velocity = *velocity;
                }
            }
            WorldEvent::WearChange(change) => {
                if let Some(spawn) = self.0.get_mut(&change.spawn_id) {
                    spawn.appearance.apply(change);
                }
            }
            WorldEvent::Appearance { spawn_id, change } => {
                if let Some(spawn) = self.0.get_mut(spawn_id) {
                    spawn.apply_appearance(change);
                }
            }
            WorldEvent::FaceChanged {
                spawn_id: Some(spawn_id),
                features,
                ..
            } => {
                if let Some(spawn) = self.0.get_mut(spawn_id) {
                    spawn.appearance.set_features(*features);
                }
            }
            WorldEvent::Listing { spawn_id, change } => {
                if let Some(spawn) = self.0.get_mut(spawn_id) {
                    spawn.apply_listing(*change);
                }
            }
            WorldEvent::PetOwner { spawn_id, owner } => {
                if let Some(spawn) = self.0.get_mut(spawn_id) {
                    spawn.pet_owner = *owner;
                }
            }
            WorldEvent::Charm(charm) => {
                if let Some(spawn) = self.0.get_mut(&charm.pet_id) {
                    spawn.pet_owner = charm.pet_owner(spawn.pet_owner);
                }
            }
            WorldEvent::Renamed {
                spawn_id: Some(spawn_id),
                new_name,
                ..
            } => {
                if let Some(spawn) = self.0.get_mut(spawn_id) {
                    spawn.name.clone_from(new_name);
                }
            }
            WorldEvent::CorpseMoved { spawn_id, position } => {
                if let Some(spawn) = self.0.get_mut(spawn_id) {
                    let [x, y, z] = *position;
                    (spawn.position.x, spawn.position.y, spawn.position.z) = (x, y, z);
                }
            }
            // The Titanium program places the spawn, stops it and snaps it to
            // the floor, with no line and no window change (read R49-6e:
            // 0x451db3). The floor is the host's; the position is the
            // server's.
            WorldEvent::BecameCorpse { spawn_id, position } => {
                if let Some(spawn) = self.0.get_mut(spawn_id) {
                    let [x, y, z] = *position;
                    (spawn.position.x, spawn.position.y, spawn.position.z) = (x, y, z);
                    spawn.velocity = [0.0; 3];
                }
            }
            WorldEvent::TitleChanged { spawn_id, change } => {
                if let Some(spawn) = self.0.get_mut(spawn_id) {
                    match change {
                        TitleChange::Title(title) => spawn.name_parts.title.clone_from(title),
                        TitleChange::Suffix(suffix) => spawn.name_parts.suffix.clone_from(suffix),
                        TitleChange::Unspecified => (),
                    }
                }
            }
            WorldEvent::LastName { name, last_name } => {
                if let Some(spawn) = self.0.values_mut().find(|spawn| spawn.name == *name) {
                    spawn.name_parts.last_name.clone_from(last_name);
                }
            }
            _ => (),
        }
    }
}

/// Keeps the spawn table, and the postures reported before admission until
/// the admission report.
#[derive(Debug, Default)]
pub(super) struct Entities {
    postures: BTreeMap<u16, PostureState>,
    /// The client generation, whose rules name a corpse and say whom a
    /// notice is about.
    dialect: GameDialect,
}

impl Entities {
    /// Mac 0x4e06ef/0x52afd1 copy character level to its own spawn, never back.
    fn copy_own_level(&self, world: &mut World, level: u8) {
        let copies = match self.dialect {
            GameDialect::EqMac => true,
            GameDialect::Titanium | GameDialect::Rof2 => false,
        };
        if copies {
            if let Some(spawn) = world
                .own_spawn
                .and_then(|id| world.spawns.write(&OWNER).0.get_mut(&id))
            {
                spawn.level = level;
            }
        }
    }
    pub(super) fn new(dialect: GameDialect) -> Self {
        Self {
            dialect,
            ..Self::default()
        }
    }

    /// Names the player in the notices `EQMac`'s server sends them alone
    /// without naming anyone: a cast interruption (TAKP
    /// `Mob::InterruptSpell`) and a buff's fade
    /// (`Client::MakeBuffFadePacket`).
    /// The race of a charm's pet when the program ignores that charm: the
    /// Titanium program's `OP_Charm` handler does nothing for the races in
    /// [`CHARM_IGNORED_RACES`] (read R49-22a). `EQMac`'s and `RoF2`'s are
    /// unread, so they keep applying every charm.
    fn ignored_charm(&self, event: &WorldEvent, world: &World) -> Option<u32> {
        let WorldEvent::Charm(charm) = event else {
            return None;
        };
        let applies = match self.dialect {
            GameDialect::Titanium => true,
            GameDialect::Rof2 | GameDialect::EqMac => false,
        };
        world
            .spawns
            .get(charm.pet_id)
            .map(|spawn| spawn.race)
            .filter(|race| applies && CHARM_IGNORED_RACES.contains(race))
    }

    fn name_the_player(&self, event: &mut WorldEvent, world: &World) {
        let (GameDialect::EqMac, Some(own)) = (self.dialect, *world.own_spawn) else {
            return;
        };
        match event {
            WorldEvent::Spell(SpellUpdate::Interrupted { caster_id, .. }) if *caster_id == 0 => {
                *caster_id = u32::from(own);
            }
            WorldEvent::Buff(update) if update.entity_id == 0 => {
                update.entity_id = u32::from(own);
            }
            _ => (),
        }
    }

    /// The spawn a rename is about, which the record does not name: the one
    /// with the old name, or the NPC corpse whose name by the generation's
    /// rule is the new one, as the server renames a corpse from the name the
    /// client gives it to its own.
    fn renamed(&self, world: &World, old_name: &str, new_name: &str) -> Option<u16> {
        let spawns = &world.spawns;
        spawns
            .all()
            .find(|spawn| spawn.name == old_name)
            .or_else(|| {
                spawns.all().find(|spawn| {
                    spawn.kind == SpawnKind::NpcCorpse
                        && eq_network_game::world::corpse_name(
                            self.dialect,
                            &spawn.name,
                            spawn.kind,
                            spawn.spawn_id,
                        )
                        .is_some_and(|name| name == new_name)
                })
            })
            .map(|spawn| spawn.spawn_id)
    }
}

impl Feature for Entities {
    /// Names the corpse a death leaves, from the spawn that died, the spawn
    /// a rename is about, and the player in the notices that leave them
    /// unnamed, by the client generation's rules, before any feature or the
    /// host hears it.
    fn explain(&mut self, message: &mut Message, world: &World, _now: Instant) {
        let Message::Event(event) = message else {
            return;
        };
        self.name_the_player(event, world);
        if let WorldEvent::Renamed {
            spawn_id: spawn_id @ None,
            old_name,
            new_name,
        } = event
        {
            *spawn_id = self.renamed(world, old_name, new_name);
            return;
        }
        let WorldEvent::Death(death) = event else {
            return;
        };
        let spawn = u16::try_from(death.spawn_id)
            .ok()
            .and_then(|id| world.spawns.0.get(&id));
        death.corpse_name = spawn.and_then(|spawn| {
            eq_network_game::world::corpse_name(
                self.dialect,
                &spawn.name,
                spawn.kind,
                spawn.spawn_id,
            )
        });
    }

    fn hears(&self, message: &Message, _world: &World) -> bool {
        // What [`Spawns::apply`] and this feature's staging take.
        matches!(
            message,
            Message::Event(
                WorldEvent::Spawns(_)
                    | WorldEvent::Despawn(_)
                    | WorldEvent::Death(_)
                    | WorldEvent::Visibility { .. }
                    | WorldEvent::Position { .. }
                    | WorldEvent::WearChange(_)
                    | WorldEvent::Appearance { .. }
                    | WorldEvent::FaceChanged { .. }
                    | WorldEvent::Listing { .. }
                    | WorldEvent::PetOwner { .. }
                    | WorldEvent::Charm(_)
                    | WorldEvent::Renamed { .. }
                    | WorldEvent::CorpseMoved { .. }
                    | WorldEvent::BecameCorpse { .. }
                    | WorldEvent::TitleChanged { .. }
                    | WorldEvent::LastName { .. }
                    | WorldEvent::Posture { .. }
            )
        )
    }

    fn admit(&mut self, message: &Message, world: &mut World, now: Instant) -> Result<()> {
        let Message::Event(event) = message else {
            return Ok(());
        };
        // Before admission there is no log; the charm is ignored all the same.
        if self.ignored_charm(event, world).is_none() {
            world.spawns.write(&OWNER).apply(event, *world.own_spawn);
        }
        let carriers = world
            .carriers
            .write(&OWNER)
            .observe(event, self.dialect, now);
        if !carriers.is_empty() {
            world.happened(Message::Event(WorldEvent::Carriers(carriers)));
        }
        if world.owns_death(event) {
            world.sight.write(&OWNER).clear();
        } else {
            world.sight.write(&OWNER).apply(event, *world.own_spawn);
        }
        match event {
            WorldEvent::Spawns(_) => {
                ensure!(
                    world.spawns.0.len() <= MOST_SPAWNS,
                    "zone entity limit exceeded"
                );
            }
            WorldEvent::Despawn(id) => {
                self.postures.remove(id);
            }
            WorldEvent::Posture { spawn_id, posture } => {
                self.postures.insert(*spawn_id, *posture);
            }
            _ => (),
        }
        Ok(())
    }

    /// Reports the spawns and their postures; the player's own posture is
    /// noted, since the server never repeats it.
    ///
    /// Where the generation's program stands the player as the zone is set
    /// up ([`eq_network_game::feign::EntryStand`], program reads R24 and
    /// R24b), the player's posture before that stand is the last one
    /// reported before admission, or else the own spawn record's. A
    /// standing one is reported alone, as the posture the player enters
    /// with. Any other is reported, and then the stand, which sends the
    /// standing report where the rule sends and reports Standing: a change,
    /// as the program's is. A posture reported after admission replaces it
    /// in turn.
    fn admitted(&mut self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        if let Some(level) = world.player.as_ref().map(|player| player.level) {
            self.copy_own_level(world, level);
        }
        out.log.send(ClientEvent::World(WorldEvent::Spawns(
            world.spawns.all().cloned().collect(),
        )))?;
        let carriers: Vec<_> = world
            .carriers
            .reports()
            .map(eq_network_game::movement::CarrierUpdate::Reported)
            .collect();
        if !carriers.is_empty() {
            out.log
                .send(ClientEvent::World(WorldEvent::Carriers(carriers)))?;
        }
        world.posture.start_over();
        let entry = out.wire.dialect().entry_stand();
        let mut postures = std::mem::take(&mut self.postures);
        let stood = world.own_spawn.filter(|_| entry.stands);
        let before = stood.and_then(|own| {
            postures
                .remove(&own)
                .or_else(|| world.player.as_ref().and_then(|player| player.posture))
        });
        for (spawn_id, posture) in postures {
            if world.is_player(spawn_id) {
                world.posture.observed(posture);
            }
            out.log.send(ClientEvent::World(WorldEvent::Posture {
                spawn_id,
                posture,
            }))?;
        }
        let Some(own) = stood else {
            return Ok(());
        };
        match before {
            // The program holds that posture from the spawn's creation to
            // the stand, and its stand is a change (it sends, and clears the
            // autorun latch, read R19): the host hears both, so the change
            // is an ordinary one to it.
            Some(posture) if posture != PostureState::Standing && entry.sends_when_changed => {
                world.posture.observed(posture);
                out.log.send(ClientEvent::World(WorldEvent::Posture {
                    spawn_id: own,
                    posture,
                }))?;
                world
                    .posture
                    .set(own, eq_network_game::command::Posture::Standing, out)
            }
            _ => {
                world.posture.observed(PostureState::Standing);
                out.log.send(ClientEvent::World(WorldEvent::Posture {
                    spawn_id: own,
                    posture: PostureState::Standing,
                }))
            }
        }
    }

    /// Keeps the table current; a corpse keeps its spawn ID.
    #[expect(
        clippy::match_same_arms,
        reason = "each RoF2 arm stays its own until a read of its program replaces it (6.489)"
    )]
    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let Message::Event(event) = message else {
            return Ok(());
        };
        if let Some(race) = self.ignored_charm(event, world) {
            out.log.diagnostic(format!(
                "Ignored a charm of a race-{race} spawn, as the program does (0x453d7b)"
            ))?;
        } else {
            world.spawns.write(&OWNER).apply(event, *world.own_spawn);
        }
        if let WorldEvent::Level { current, .. } = event {
            self.copy_own_level(world, *current);
        }
        let carriers = world
            .carriers
            .write(&OWNER)
            .observe(event, self.dialect, out.now);
        if !carriers.is_empty() {
            world.happened(Message::Event(WorldEvent::Carriers(carriers)));
        }
        if world.owns_death(event) {
            world.sight.write(&OWNER).clear();
        } else {
            world.sight.write(&OWNER).apply(event, *world.own_spawn);
        }
        if let WorldEvent::SpellEffect(effect) = event {
            super::saves::bind_landing(world, effect, out)?;
        }
        let sneak_ends_itself = match self.dialect {
            GameDialect::Titanium => false,
            // Titanium's, inferred for RoF2 (6.489).
            GameDialect::Rof2 => false,
            GameDialect::EqMac => true,
        };
        if sneak_ends_itself && matches!(event, WorldEvent::HideAndSneakEnded) {
            if let Some(spawn_id) = *world.own_spawn {
                let ended = WorldEvent::Appearance {
                    spawn_id,
                    change: eq_network_game::appearance::AppearanceChange::Sneaking(false),
                };
                world.spawns.write(&OWNER).apply(&ended, *world.own_spawn);
                out.log.send(ClientEvent::World(ended))?;
            }
            // Visibility has its own authoritative appearance update. A
            // sneak-only cancellation need not break spell invisibility.
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
