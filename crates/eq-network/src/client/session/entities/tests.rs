use super::super::feature::testing;
use super::*;
use eq_network_game::world::SpawnKind;
use eq_network_game::{command::PostureCommand, stamp::Stamp};
use std::time::Instant;
use testing::spawn;

fn event(event: WorldEvent) -> Message {
    Message::Event(event)
}

/// A death as the server reports it, which names no corpse.
fn death(spawn_id: u32) -> Death {
    Death {
        spawn_id,
        killer_id: 0,
        corpse_id: 0,
        bind_zone_id: 0,
        killing_blow: None,
        corpse_name: None,
    }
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
            Instant::now(),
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
    let mut entities = Entities::new(GameDialect::Titanium);
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    let mut player = testing::player(7);
    player.posture = record;
    world.player.admit(player);
    let spawns = vec![spawn(7, SpawnKind::Player), spawn(8, SpawnKind::Npc)];
    entities
        .admit(
            &event(WorldEvent::Spawns(spawns)),
            &mut world,
            Instant::now(),
        )
        .unwrap();
    for &(spawn_id, posture) in reported {
        entities
            .admit(
                &event(WorldEvent::Posture { spawn_id, posture }),
                &mut world,
                Instant::now(),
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
    entities
        .admit(&event(hidden), &mut world, Instant::now())
        .unwrap();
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
    let mut entities = Entities::new(GameDialect::Titanium);
    let mut world = World::new(5);
    let spawns = vec![spawn(7, SpawnKind::Player), spawn(8, SpawnKind::Npc)];
    entities
        .admit(
            &event(WorldEvent::Spawns(spawns)),
            &mut world,
            Instant::now(),
        )
        .unwrap();
    // Before the admission and after it alike.
    entities
        .admit(
            &event(WorldEvent::Appearance {
                spawn_id: 8,
                change: AppearanceChange::Size(9.0),
            }),
            &mut world,
            Instant::now(),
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
    let mut entities = Entities::new(GameDialect::Titanium);
    let mut world = World::new(5);
    let spawns = vec![spawn(7, SpawnKind::Player), spawn(8, SpawnKind::Player)];
    entities
        .admit(
            &event(WorldEvent::Spawns(spawns)),
            &mut world,
            Instant::now(),
        )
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
    let mut npc = spawn(8, SpawnKind::Npc);
    npc.name = "a_rat008".into();
    let mut guard = spawn(9, SpawnKind::Npc);
    guard.name = "Guard_Synth000".into();
    entities
        .admit(
            &event(WorldEvent::Spawns(vec![npc, guard])),
            &mut world,
            Instant::now(),
        )
        .unwrap();
    let named = |entities: &mut Entities, world: &World, old: &str, new: &str| {
        let mut rename = event(WorldEvent::Renamed {
            spawn_id: None,
            old_name: old.into(),
            new_name: new.into(),
        });
        entities.explain(&mut rename, world, Instant::now());
        rename
    };
    // An NPC's corpse, from the name the client gave it to the server's.
    let mut death = event(WorldEvent::Death(death(8)));
    entities.explain(&mut death, &world, Instant::now());
    testing::run(|out| entities.observe(&death, &mut world, out))
        .result
        .unwrap();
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
    let mut entities = Entities::new(GameDialect::Titanium);
    let mut world = World::new(5);
    let mut player = spawn(7, SpawnKind::Player);
    player.name = "Examplar".into();
    entities
        .admit(
            &event(WorldEvent::Spawns(vec![player, spawn(8, SpawnKind::Npc)])),
            &mut world,
            Instant::now(),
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
        .admit(
            &event(WorldEvent::Spawns(vec![corpse])),
            &mut world,
            Instant::now(),
        )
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
        .admit(
            &event(WorldEvent::Spawns(vec![player])),
            &mut world,
            Instant::now(),
        )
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
    world
        .spawns
        .0
        .insert(11, spawn(11, SpawnKind::PlayerCorpse));
    world.spawns.0.get_mut(&11).unwrap().name = "Synthetic's corpse11".into();
    let named = |dialect, spawn_id| {
        let mut death = event(WorldEvent::Death(death(spawn_id)));
        Entities::new(dialect).explain(&mut death, &world, Instant::now());
        match death {
            Message::Event(WorldEvent::Death(death)) => death.corpse_name,
            _ => unreachable!("a death stays a death"),
        }
    };
    for dialect in [GameDialect::Titanium, GameDialect::EqMac] {
        assert_eq!(named(dialect, 8).as_deref(), Some("a_rat`s_corpse8"));
        assert_eq!(named(dialect, 9).as_deref(), Some("Synthetic's corpse9"));
        // A corpse keeps its name.
        assert_eq!(named(dialect, 11).as_deref(), Some("Synthetic's corpse11"));
    }
    // An unseen spawn, and a generation whose rule is not checked, name
    // no corpse.
    assert_eq!(named(GameDialect::Titanium, 10), None);
    assert_eq!(named(GameDialect::Rof2, 8), None);
}

#[test]
fn eqmacs_unnamed_interruptions_and_fades_are_the_players_own() {
    use eq_network_game::buffs::{BuffUpdate, UNKNOWN_SLOT};
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    let explained = |dialect, world: &World, event: WorldEvent| {
        let mut message = Message::Event(event);
        Entities::new(dialect).explain(&mut message, world, Instant::now());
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
/// (0x453d7b, read R49-22a), which leaves a gap record; the Mac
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
                Instant::now(),
            )
            .unwrap();
        let charm = event(WorldEvent::Charm(Charm {
            owner_id: Some(7),
            pet_id: 8,
            charmed: true,
        }));
        let outcome = testing::run_reading(|out| entities.observe(&charm, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(
            world.spawns.get(8).unwrap().pet_owner,
            owned.then_some(7),
            "{dialect:?} {race}"
        );
        assert_eq!(
            testing::gaps(&outcome.events).is_empty(),
            owned,
            "{dialect:?} {race}"
        );
    }
}

#[test]
fn another_spawn_dying_leaves_a_corpse_under_the_same_id() {
    let mut entities = Entities::new(GameDialect::Titanium);
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    let spawns = vec![spawn(7, SpawnKind::Player), spawn(8, SpawnKind::Npc)];
    entities
        .admit(
            &event(WorldEvent::Spawns(spawns)),
            &mut world,
            Instant::now(),
        )
        .unwrap();
    for spawn_id in [7, 8] {
        let death = event(WorldEvent::Death(death(spawn_id)));
        testing::run(|out| entities.observe(&death, &mut world, out))
            .result
            .unwrap();
    }
    assert_eq!(world.spawns.visible(8).unwrap().kind, SpawnKind::NpcCorpse);
    assert_eq!(world.spawns.visible(7).unwrap().kind, SpawnKind::Player);
}
