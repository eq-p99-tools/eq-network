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
pub(super) struct Spawns(BTreeMap<u16, SpawnState>);

impl Spawns {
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
    fn mark_corpse(&mut self, spawn_id: u32, own_spawn: Option<u16>) {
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
                    self.0.insert(spawn.spawn_id, spawn.clone());
                }
            }
            WorldEvent::Despawn(id) => {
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
    fn explain(&mut self, message: &mut Message, world: &World) {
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

    fn admit(&mut self, message: &Message, world: &mut World) -> Result<()> {
        let Message::Event(event) = message else {
            return Ok(());
        };
        // Before admission there is no log; the charm is ignored all the same.
        if self.ignored_charm(event, world).is_none() {
            world.spawns.write(&OWNER).apply(event, *world.own_spawn);
        }
        let carriers =
            world
                .carriers
                .write(&OWNER)
                .observe(event, self.dialect, std::time::Instant::now());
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
        let carriers =
            world
                .carriers
                .write(&OWNER)
                .observe(event, self.dialect, std::time::Instant::now());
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
mod tests {
    use super::super::feature::testing;
    use super::*;
    use eq_network_game::world::SpawnKind;
    use eq_network_game::{command::PostureCommand, stamp::Stamp};
    use testing::spawn;

    fn event(event: WorldEvent) -> Message {
        Message::Event(event)
    }

    #[test]
    fn eqmac_wear_changes_update_only_the_named_existing_spawn() {
        use eq_network_game::appearance::{Appearance, TextureSlot, EQMAC_WEAR_CHANGE_OPCODE};
        let mut entities = Entities::new(GameDialect::EqMac);
        let mut world = World::new(5);
        entities
            .admit(
                &event(WorldEvent::Spawns(vec![
                    spawn(7, SpawnKind::Player),
                    spawn(8, SpawnKind::Npc),
                ])),
                &mut world,
            )
            .unwrap();
        for (spawn_id, material) in [(8_u16, 205_u16), (99, 42), (8, 0)] {
            let mut body = [0; 12];
            body[..2].copy_from_slice(&spawn_id.to_le_bytes());
            body[2] = 8;
            body[4..6].copy_from_slice(&material.to_le_bytes());
            for message in eq_network_game::message::eqmac(EQMAC_WEAR_CHANGE_OPCODE, &body) {
                let outcome = testing::run_on(&super::super::wire::EqMac, |out| {
                    entities.observe(&message, &mut world, out)
                });
                outcome.result.unwrap();
                assert_eq!(
                    outcome.sent,
                    [] as [eq_network_game::command::EncodedCommand; 0]
                );
            }
            let expected = if spawn_id == 8 {
                u32::from(material)
            } else {
                205
            };
            assert_eq!(
                world
                    .spawns
                    .visible(8)
                    .unwrap()
                    .appearance
                    .material(TextureSlot::Secondary),
                expected
            );
            assert_eq!(
                world.spawns.visible(7).unwrap().appearance,
                Appearance::default()
            );
            assert!(world.spawns.visible(99).is_none());
        }
    }

    const EQMAC: &dyn super::super::wire::Wire = &super::super::wire::EqMac;

    /// A zone with the player (7) and an NPC (8) staged, the player's
    /// record giving `record` as its posture, and `reported` the postures
    /// the server reported before admission.
    fn staged(record: Option<PostureState>, reported: &[(u16, PostureState)]) -> (Entities, World) {
        let mut entities = Entities::default();
        let mut world = World::new(5);
        *world.own_spawn = Some(7);
        let mut player = testing::player(7);
        player.posture = record;
        world.player.admit(player);
        let spawns = vec![spawn(7, SpawnKind::Player), spawn(8, SpawnKind::Npc)];
        entities
            .admit(&event(WorldEvent::Spawns(spawns)), &mut world)
            .unwrap();
        for &(spawn_id, posture) in reported {
            entities
                .admit(
                    &event(WorldEvent::Posture { spawn_id, posture }),
                    &mut world,
                )
                .unwrap();
        }
        (entities, world)
    }

    fn standing(spawn_id: u16) -> eq_network_game::command::EncodedCommand {
        eq_network_game::command::titanium_posture(
            spawn_id,
            eq_network_game::command::Posture::Standing,
        )
        .unwrap()
    }

    /// The Mac-era client's program is unread: the postures staged before
    /// admission are reported as they came, the player's included, and
    /// nothing stands the player (recording checklist 6.461).
    #[test]
    fn spawns_staged_before_admission_are_reported_with_their_postures() {
        let (mut entities, mut world) = staged(
            None,
            &[(7, PostureState::Sitting), (8, PostureState::Lying)],
        );
        let hidden = WorldEvent::Visibility {
            spawn_id: 8,
            state: eq_network_game::vision::Invisibility::EqMac(1),
        };
        entities.admit(&event(hidden), &mut world).unwrap();
        assert!(world.spawns.visible(8).is_none());
        // A feign pressed standing (6.454) does not outlive the zone.
        world.posture.owe_stand();
        let outcome = testing::run_on(EQMAC, |out| entities.admitted(&mut world, out));
        outcome.result.unwrap();
        assert!(!world.posture.stand_owed());
        assert!(outcome.sent.is_empty(), "{:?}", outcome.sent);
        assert_eq!(world.posture.current(), Some(PostureState::Sitting));
        assert!(matches!(
            &outcome.events[..],
            [
                ClientEvent::World(WorldEvent::Spawns(spawns)),
                ClientEvent::World(WorldEvent::Posture { spawn_id: 7, .. }),
                ClientEvent::World(WorldEvent::Posture { spawn_id: 8, .. }),
            ] if spawns.len() == 2
        ));
    }

    /// The Mac-era client's player with no posture staged stays unknown, so
    /// its first stand still goes out.
    #[test]
    fn the_mac_client_leaves_the_players_posture_unknown_at_entry() {
        let (mut entities, mut world) = staged(None, &[]);
        let outcome = testing::run_on(EQMAC, |out| entities.admitted(&mut world, out));
        outcome.result.unwrap();
        assert!(outcome.sent.is_empty(), "{:?}", outcome.sent);
        assert_eq!(world.posture.current(), None);
        assert!(matches!(
            &outcome.events[..],
            [ClientEvent::World(WorldEvent::Spawns(_))]
        ));
    }

    /// Titanium builds the player in the record's posture and then stands
    /// them as the zone is set up; a standing record sends nothing (program
    /// reads R24 and R24b), and the player stands once, reported.
    #[test]
    fn titanium_stands_the_player_at_entry_and_sends_nothing_for_a_standing_record() {
        let (mut entities, mut world) = staged(Some(PostureState::Standing), &[]);
        world.posture.owe_stand();
        let outcome = testing::run(|out| entities.admitted(&mut world, out));
        outcome.result.unwrap();
        assert!(outcome.sent.is_empty(), "{:?}", outcome.sent);
        assert_eq!(world.posture.current(), Some(PostureState::Standing));
        assert!(!world.posture.stand_owed());
        assert!(matches!(
            &outcome.events[..],
            [
                ClientEvent::World(WorldEvent::Spawns(_)),
                ClientEvent::World(WorldEvent::Posture {
                    spawn_id: 7,
                    posture: PostureState::Standing
                }),
            ]
        ));
    }

    /// A record that doesn't stand the player gets exactly one standing
    /// report at entry (inferred, recording checklist 6.461).
    #[test]
    fn titanium_sends_one_stand_at_entry_for_a_record_that_does_not_stand() {
        for record in [
            PostureState::Sitting,
            PostureState::Lying,
            PostureState::Unknown(0),
        ] {
            let (mut entities, mut world) = staged(Some(record), &[]);
            let outcome = testing::run(|out| entities.admitted(&mut world, out));
            outcome.result.unwrap();
            assert_eq!(outcome.sent, [standing(7)], "{record:?}");
            assert_eq!(world.posture.current(), Some(PostureState::Standing));
            assert_eq!(
                player_postures(&outcome.events),
                [record, PostureState::Standing],
                "{record:?}"
            );
        }
    }

    /// The player's postures reported, in order.
    fn player_postures(events: &[ClientEvent]) -> Vec<PostureState> {
        events
            .iter()
            .filter_map(|event| match event {
                ClientEvent::World(WorldEvent::Posture {
                    spawn_id: 7,
                    posture,
                }) => Some(*posture),
                _ => None,
            })
            .collect()
    }

    /// A posture the server reported for the player before admission is
    /// applied first, and the stand at entry then replaces it: the stand
    /// runs after the setup (R24). Other spawns keep theirs.
    #[test]
    fn a_report_before_admission_gives_way_to_the_stand_at_entry() {
        let (mut entities, mut world) = staged(
            Some(PostureState::Standing),
            &[(7, PostureState::Sitting), (8, PostureState::Lying)],
        );
        let outcome = testing::run(|out| entities.admitted(&mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent, [standing(7)]);
        assert_eq!(world.posture.current(), Some(PostureState::Standing));
        assert!(matches!(
            &outcome.events[..],
            [
                ClientEvent::World(WorldEvent::Spawns(_)),
                ClientEvent::World(WorldEvent::Posture {
                    spawn_id: 8,
                    posture: PostureState::Lying
                }),
                ClientEvent::World(WorldEvent::Posture {
                    spawn_id: 7,
                    posture: PostureState::Sitting
                }),
                ClientEvent::World(WorldEvent::Posture {
                    spawn_id: 7,
                    posture: PostureState::Standing
                }),
            ]
        ));
        // A standing report staged over a seated record sends nothing.
        let (mut entities, mut world) =
            staged(Some(PostureState::Sitting), &[(7, PostureState::Standing)]);
        let outcome = testing::run(|out| entities.admitted(&mut world, out));
        outcome.result.unwrap();
        assert!(outcome.sent.is_empty(), "{:?}", outcome.sent);
        assert_eq!(player_postures(&outcome.events), [PostureState::Standing]);
    }

    /// After admission the server's report wins, and the player's next
    /// stand from the seeded posture sends nothing on Titanium.
    #[test]
    fn a_report_after_admission_replaces_the_stand_at_entry() {
        use super::super::posture::Stances;
        let (mut entities, mut world) = staged(Some(PostureState::Standing), &[]);
        testing::run(|out| entities.admitted(&mut world, out))
            .result
            .unwrap();
        let stand = super::super::ClientCommand::Posture(
            Stamp {
                session_id: 5,
                created: std::time::Instant::now(),
            }
            .on(PostureCommand::Set {
                spawn_id: 7,
                posture: eq_network_game::command::Posture::Standing,
            }),
        );
        let outcome = testing::run(|out| Stances.handle(&stand, &mut world, out));
        outcome.result.unwrap();
        assert!(outcome.sent.is_empty(), "{:?}", outcome.sent);
        let seated = event(WorldEvent::Posture {
            spawn_id: 7,
            posture: PostureState::Sitting,
        });
        testing::run(|out| Stances.observe(&seated, &mut world, out))
            .result
            .unwrap();
        assert_eq!(world.posture.current(), Some(PostureState::Sitting));
        let outcome = testing::run(|out| Stances.handle(&stand, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent, [standing(7)]);
    }

    #[test]
    fn the_table_keeps_what_appearance_listing_and_pet_updates_change() {
        use eq_network_game::{
            appearance::{AppearanceChange, FlyMode},
            listing::{GuildRank, ListingChange},
        };
        let mut entities = Entities::default();
        let mut world = World::new(5);
        let spawns = vec![spawn(7, SpawnKind::Player), spawn(8, SpawnKind::Npc)];
        entities
            .admit(&event(WorldEvent::Spawns(spawns)), &mut world)
            .unwrap();
        // Before the admission and after it alike.
        entities
            .admit(
                &event(WorldEvent::Appearance {
                    spawn_id: 8,
                    change: AppearanceChange::Size(9.0),
                }),
                &mut world,
            )
            .unwrap();
        let updates = [
            WorldEvent::Appearance {
                spawn_id: 8,
                change: AppearanceChange::FlyMode(FlyMode::Levitating),
            },
            WorldEvent::Appearance {
                spawn_id: 8,
                change: AppearanceChange::Light(4),
            },
            // Once-only kinds change nothing.
            WorldEvent::Appearance {
                spawn_id: 8,
                change: AppearanceChange::Other { kind: 2, value: 1 },
            },
            WorldEvent::Listing {
                spawn_id: 7,
                change: ListingChange::Guild(Some(3)),
            },
            WorldEvent::Listing {
                spawn_id: 7,
                change: ListingChange::GuildRank(GuildRank::Officer),
            },
            WorldEvent::Listing {
                spawn_id: 7,
                change: ListingChange::Level(12),
            },
            WorldEvent::PetOwner {
                spawn_id: 8,
                owner: Some(7),
            },
            // News of a spawn the table has not seen is left alone.
            WorldEvent::Appearance {
                spawn_id: 9,
                change: AppearanceChange::Pvp(true),
            },
        ];
        for update in updates {
            testing::run(|out| entities.observe(&event(update), &mut world, out))
                .result
                .unwrap();
        }
        let npc = world.spawns.visible(8).unwrap();
        assert_eq!(npc.size, 9.0);
        assert_eq!(
            (npc.appearance.fly_mode, npc.appearance.light, npc.pet_owner),
            (FlyMode::Levitating, 4, Some(7))
        );
        let player = world.spawns.visible(7).unwrap();
        assert_eq!(
            (
                player.level,
                player.listing.guild,
                player.listing.guild_rank
            ),
            (12, Some(3), Some(GuildRank::Officer))
        );
        assert!(world.spawns.visible(9).is_none());
    }

    #[test]
    fn illusions_and_named_face_changes_change_the_table() {
        use eq_network_game::appearance::{AppearanceChange, Features, Illusion};
        let mut entities = Entities::default();
        let mut world = World::new(5);
        let spawns = vec![spawn(7, SpawnKind::Player), spawn(8, SpawnKind::Player)];
        entities
            .admit(&event(WorldEvent::Spawns(spawns)), &mut world)
            .unwrap();
        let features = |face| Features {
            face,
            ..Features::default()
        };
        let updates = [
            WorldEvent::Appearance {
                spawn_id: 7,
                change: AppearanceChange::Illusion(Illusion {
                    race: 60,
                    gender: 2,
                    texture: None,
                    helm_texture: None,
                    size: 6.0,
                    features: features(1),
                }),
            },
            WorldEvent::FaceChanged {
                spawn_id: Some(8),
                features: features(3),
                eye_colors: None,
            },
            // A face change that names no one changes no one.
            WorldEvent::FaceChanged {
                spawn_id: None,
                features: features(5),
                eye_colors: Some([1, 1]),
            },
        ];
        for update in updates {
            testing::run(|out| entities.observe(&event(update), &mut world, out))
                .result
                .unwrap();
        }
        let illusioned = world.spawns.visible(7).unwrap();
        assert_eq!(
            (
                illusioned.race,
                illusioned.gender,
                illusioned.size,
                illusioned.appearance.face
            ),
            (60, 2, 6.0, 1)
        );
        assert_eq!(world.spawns.visible(8).unwrap().appearance.face, 3);
    }

    #[test]
    fn a_rename_names_its_spawn_and_renames_it_in_the_table() {
        let mut entities = Entities::new(GameDialect::Titanium);
        let mut world = World::new(5);
        let mut npc = spawn(8, SpawnKind::NpcCorpse);
        npc.name = "a_rat008".into();
        let mut guard = spawn(9, SpawnKind::Npc);
        guard.name = "Guard_Synth000".into();
        entities
            .admit(&event(WorldEvent::Spawns(vec![npc, guard])), &mut world)
            .unwrap();
        let named = |entities: &mut Entities, world: &World, old: &str, new: &str| {
            let mut rename = event(WorldEvent::Renamed {
                spawn_id: None,
                old_name: old.into(),
                new_name: new.into(),
            });
            entities.explain(&mut rename, world);
            rename
        };
        // An NPC's corpse, from the name the client gave it to the server's.
        let corpse = named(&mut entities, &world, "a_rat's_corpse8", "a_rat`s_corpse8");
        assert!(matches!(
            corpse,
            Message::Event(WorldEvent::Renamed {
                spawn_id: Some(8),
                ..
            })
        ));
        // A temporary name, by the name the spawn has.
        let guard = named(&mut entities, &world, "Guard_Synth000", "Gate_Keeper");
        assert!(matches!(
            guard,
            Message::Event(WorldEvent::Renamed {
                spawn_id: Some(9),
                ..
            })
        ));
        // No one in the zone.
        let nobody = named(&mut entities, &world, "Absent", "Elsewhere");
        assert!(matches!(
            nobody,
            Message::Event(WorldEvent::Renamed { spawn_id: None, .. })
        ));
        for message in [corpse, guard, nobody] {
            testing::run(|out| entities.observe(&message, &mut world, out))
                .result
                .unwrap();
        }
        assert_eq!(world.spawns.visible(8).unwrap().name, "a_rat`s_corpse8");
        assert_eq!(world.spawns.visible(9).unwrap().name, "Gate_Keeper");
    }

    #[test]
    fn the_table_keeps_titles_suffixes_and_last_names() {
        let mut entities = Entities::default();
        let mut world = World::new(5);
        let mut player = spawn(7, SpawnKind::Player);
        player.name = "Examplar".into();
        entities
            .admit(
                &event(WorldEvent::Spawns(vec![player, spawn(8, SpawnKind::Npc)])),
                &mut world,
            )
            .unwrap();
        let updates = [
            WorldEvent::TitleChanged {
                spawn_id: 7,
                change: TitleChange::Title("Exemplary".into()),
            },
            WorldEvent::TitleChanged {
                spawn_id: 7,
                change: TitleChange::Suffix("the Synthetic".into()),
            },
            WorldEvent::LastName {
                name: "Examplar".into(),
                last_name: "Exemplum".into(),
            },
            // EQMac's record says nothing of what changed.
            WorldEvent::TitleChanged {
                spawn_id: 7,
                change: TitleChange::Unspecified,
            },
            // A cleared title is an empty one.
            WorldEvent::TitleChanged {
                spawn_id: 8,
                change: TitleChange::Title(String::new()),
            },
            // No one in the zone has these.
            WorldEvent::TitleChanged {
                spawn_id: 9,
                change: TitleChange::Title("Absent".into()),
            },
            WorldEvent::LastName {
                name: "Absent".into(),
                last_name: "Elsewhere".into(),
            },
        ];
        for update in updates {
            testing::run(|out| entities.observe(&event(update), &mut world, out))
                .result
                .unwrap();
        }
        assert_eq!(
            world.spawns.visible(7).unwrap().name_parts,
            eq_network_game::names::NameParts {
                title: "Exemplary".into(),
                last_name: "Exemplum".into(),
                suffix: "the Synthetic".into(),
            }
        );
        assert_eq!(
            world.spawns.visible(8).unwrap().name_parts,
            eq_network_game::names::NameParts::default()
        );
        assert_eq!(world.spawns.all().count(), 2);
    }

    #[test]
    fn an_eqmac_corpse_moves_and_keeps_its_heading() {
        let mut entities = Entities::new(GameDialect::EqMac);
        let mut world = World::new(5);
        let mut corpse = spawn(8, SpawnKind::PlayerCorpse);
        corpse.position.heading = 128.0;
        entities
            .admit(&event(WorldEvent::Spawns(vec![corpse])), &mut world)
            .unwrap();
        let moved = event(WorldEvent::CorpseMoved {
            spawn_id: 8,
            position: [1.0, 2.0, 3.0],
        });
        testing::run(|out| entities.observe(&moved, &mut world, out))
            .result
            .unwrap();
        let position = world.spawns.visible(8).unwrap().position;
        assert_eq!(
            [position.x, position.y, position.z, position.heading],
            [1.0, 2.0, 3.0, 128.0]
        );
    }

    #[test]
    fn a_titanium_player_becoming_a_corpse_is_placed_and_stopped() {
        let mut entities = Entities::new(GameDialect::Titanium);
        let mut world = World::new(5);
        let mut player = spawn(9, SpawnKind::Player);
        player.position.heading = 64.0;
        entities
            .admit(&event(WorldEvent::Spawns(vec![player])), &mut world)
            .unwrap();
        let became = event(WorldEvent::BecameCorpse {
            spawn_id: 9,
            position: [4.0, 5.0, 6.0],
        });
        testing::run(|out| entities.observe(&became, &mut world, out))
            .result
            .unwrap();
        let spawn = world.spawns.visible(9).unwrap();
        assert_eq!(
            [
                spawn.position.x,
                spawn.position.y,
                spawn.position.z,
                spawn.position.heading
            ],
            [4.0, 5.0, 6.0, 64.0]
        );
        assert_eq!(spawn.velocity, [0.0; 3]);
    }

    #[test]
    fn a_death_names_its_corpse_by_the_generations_rule() {
        let mut world = World::new(5);
        world.spawns.0.insert(8, spawn(8, SpawnKind::Npc));
        world.spawns.0.get_mut(&8).unwrap().name = "a_rat001".into();
        world.spawns.0.insert(9, spawn(9, SpawnKind::Player));
        world.spawns.0.get_mut(&9).unwrap().name = "Synthetic".into();
        let named = |dialect, spawn_id| {
            let mut death = event(WorldEvent::Death(eq_network_game::zoning::Death {
                spawn_id,
                killer_id: 0,
                corpse_id: 0,
                bind_zone_id: 0,
                corpse_name: None,
            }));
            Entities::new(dialect).explain(&mut death, &world);
            match death {
                Message::Event(WorldEvent::Death(death)) => death.corpse_name,
                _ => unreachable!("a death stays a death"),
            }
        };
        assert_eq!(
            named(GameDialect::Titanium, 8).as_deref(),
            Some("a_rat`s_corpse8")
        );
        assert_eq!(
            named(GameDialect::Titanium, 9).as_deref(),
            Some("Synthetic's corpse9")
        );
        // An unseen spawn, and a generation whose rule is not checked, name
        // no corpse.
        assert_eq!(named(GameDialect::Titanium, 10), None);
        assert_eq!(named(GameDialect::EqMac, 8), None);
    }

    #[test]
    fn eqmacs_unnamed_interruptions_and_fades_are_the_players_own() {
        use eq_network_game::buffs::{BuffUpdate, UNKNOWN_SLOT};
        let mut world = World::new(5);
        *world.own_spawn = Some(7);
        let explained = |dialect, world: &World, event: WorldEvent| {
            let mut message = Message::Event(event);
            Entities::new(dialect).explain(&mut message, world);
            match message {
                Message::Event(event) => event,
                _ => unreachable!("an event stays an event"),
            }
        };
        let interrupted = |caster_id| {
            WorldEvent::Spell(SpellUpdate::Interrupted {
                caster_id,
                message_id: 173,
                caster_name: None,
            })
        };
        let fade = |entity_id| {
            WorldEvent::Buff(BuffUpdate {
                applies: eq_network_game::buffs::Applies::Received,
                record_type: 0,
                spell_id: 42,
                entity_id,
                slot: UNKNOWN_SLOT,
                buff: None,
            })
        };
        assert_eq!(
            explained(GameDialect::EqMac, &world, interrupted(0)),
            interrupted(7)
        );
        assert_eq!(explained(GameDialect::EqMac, &world, fade(0)), fade(7));
        // A notice that names someone keeps them, Titanium's keep theirs, and
        // before the zone names the player there is no one to name.
        assert_eq!(
            explained(GameDialect::EqMac, &world, interrupted(9)),
            interrupted(9)
        );
        assert_eq!(explained(GameDialect::Titanium, &world, fade(0)), fade(0));
        *world.own_spawn = None;
        assert_eq!(
            explained(GameDialect::EqMac, &world, interrupted(0)),
            interrupted(0)
        );
    }

    /// The Titanium program ignores a charm of an eye, a horse or race 472
    /// (0x453d7b, read R49-22a), and says so only in diagnostics; the Mac
    /// program is unread, so its session keeps every charm.
    #[test]
    fn titanium_ignores_a_charm_of_the_races_its_program_ignores() {
        use eq_network_game::control::Charm;
        for (dialect, race, owned) in [
            (GameDialect::Titanium, 1, true),
            (GameDialect::Titanium, 0x6c, false),
            (GameDialect::Titanium, 0xd8, false),
            (GameDialect::Titanium, 0x1d8, false),
            (GameDialect::EqMac, 0x6c, true),
        ] {
            let mut entities = Entities::new(dialect);
            let mut world = World::new(5);
            *world.own_spawn = Some(7);
            let mut pet = spawn(8, SpawnKind::Npc);
            pet.race = race;
            entities
                .admit(
                    &event(WorldEvent::Spawns(vec![spawn(7, SpawnKind::Player), pet])),
                    &mut world,
                )
                .unwrap();
            let charm = event(WorldEvent::Charm(Charm {
                owner_id: Some(7),
                pet_id: 8,
                charmed: true,
            }));
            let outcome = testing::run(|out| entities.observe(&charm, &mut world, out));
            outcome.result.unwrap();
            assert_eq!(
                world.spawns.get(8).unwrap().pet_owner,
                owned.then_some(7),
                "{dialect:?} {race}"
            );
            assert_eq!(
                outcome
                    .events
                    .iter()
                    .any(|event| matches!(event, ClientEvent::Diagnostic(_))),
                !owned,
                "{dialect:?} {race}"
            );
        }
    }

    #[test]
    fn another_spawn_dying_leaves_a_corpse_under_the_same_id() {
        let mut entities = Entities::default();
        let mut world = World::new(5);
        *world.own_spawn = Some(7);
        let spawns = vec![spawn(7, SpawnKind::Player), spawn(8, SpawnKind::Npc)];
        entities
            .admit(&event(WorldEvent::Spawns(spawns)), &mut world)
            .unwrap();
        let death = |spawn_id| {
            event(WorldEvent::Death(eq_network_game::zoning::Death {
                spawn_id,
                killer_id: 0,
                corpse_id: 0,
                bind_zone_id: 0,
                corpse_name: None,
            }))
        };
        for spawn_id in [7, 8] {
            testing::run(|out| entities.observe(&death(spawn_id), &mut world, out))
                .result
                .unwrap();
        }
        assert_eq!(world.spawns.visible(8).unwrap().kind, SpawnKind::NpcCorpse);
        assert_eq!(world.spawns.visible(7).unwrap().kind, SpawnKind::Player);
    }
}
