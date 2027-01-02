use super::super::feature::testing;
use super::*;
use eq_network_game::{
    doors::{Door, OUT_OF_REACH},
    world::Position,
};
use std::time::Duration;

fn titanium_door(id: u8, open_type: u8, parameter: u32) -> Door {
    Door {
        id,
        model: "LIFT".into(),
        position: Position::default(),
        incline: 0,
        size: 100,
        open_type,
        state_at_spawn: 0,
        invert_state: 0,
        parameter,
        action: None,
    }
}

#[test]
fn titanium_follows_its_lifts_and_returns_forty_and_forty_five_by_a_click() {
    let mut doors = Doors::default();
    let mut world = World::new(5);
    let spawn = WorldEvent::Doors(DoorUpdate::Spawn(vec![
        titanium_door(1, 59, 45),
        titanium_door(2, 40, 300),
        titanium_door(3, 50, 300),
    ]));
    doors
        .admit(&Message::Event(spawn), &mut world, Instant::now())
        .unwrap();
    let start = Instant::now();
    assert_eq!(world.lifts.offset(1, start), Some(0.0));
    for id in 1..=3 {
        let moved = WorldEvent::Doors(DoorUpdate::Move { id, action: 2 });
        let outcome = testing::run(|out| doors.observe(&Message::Event(moved), &mut world, out));
        outcome.result.unwrap();
    }
    let later = Instant::now() + Duration::from_secs(1);
    assert!(world.lifts.offset(1, later).unwrap() > 8.9);
    // Type 40's own return 300 ms after it opens is a click naming no
    // player; type 50's is a local move and sends nothing.
    let early = testing::run(|out| doors.tick(start + Duration::from_millis(100), &mut world, out));
    early.result.unwrap();
    assert_eq!(early.sent, []);
    let due = testing::run(|out| doors.tick(later, &mut world, out));
    due.result.unwrap();
    assert_eq!(
        due.sent,
        [eq_network_game::doors::titanium::return_click(2)]
    );
    let again = testing::run(|out| doors.tick(later + Duration::from_secs(1), &mut world, out));
    again.result.unwrap();
    assert_eq!(again.sent, []);
    let removed = WorldEvent::Doors(DoorUpdate::RemoveAll);
    testing::run(|out| doors.observe(&Message::Event(removed), &mut world, out))
        .result
        .unwrap();
    assert_eq!(world.lifts.offset(1, later), None);
}

#[test]
fn a_door_in_state_1_marked_minus_2_ignores_clicks_silently() {
    let mut doors = Doors::default();
    let mut world = World::new(5);
    world.player.admit(testing::player(7));
    // -2 in the field's low half.
    let marked = 0x0000_fffe;
    let mut lift = titanium_door(1, 50, marked);
    lift.state_at_spawn = 1;
    let hinged = titanium_door(2, 0, marked);
    let mut opened = titanium_door(3, 0, marked);
    opened.state_at_spawn = 1;
    let spawn = WorldEvent::Doors(DoorUpdate::Spawn(vec![lift, hinged, opened]));
    doors
        .admit(&Message::Event(spawn), &mut world, Instant::now())
        .unwrap();
    let click = |door_id| {
        ClientCommand::Door(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(DoorCommand::Click {
                door_id,
                point: None,
            }),
        )
    };
    // The lift is in state 1: nothing is sent and nothing is said.
    let ignored = testing::run(|out| doors.handle(&click(1), &mut world, out));
    ignored.result.unwrap();
    assert_eq!(ignored.sent, []);
    assert!(ignored.events.is_empty(), "{:?}", ignored.events);
    // Shut (state 0), or a hinged type the program puts in state 2,
    // takes the click.
    for door_id in [2, 3] {
        let clicked = testing::run(|out| doors.handle(&click(door_id), &mut world, out));
        clicked.result.unwrap();
        assert_eq!(clicked.sent.len(), 1, "door {door_id}");
    }
    // Once the server moves it, its state is the mover's, unread, and
    // the click goes.
    let moved = WorldEvent::Doors(DoorUpdate::Move { id: 1, action: 3 });
    testing::run(|out| doors.observe(&Message::Event(moved), &mut world, out))
        .result
        .unwrap();
    let clicked = testing::run(|out| doors.handle(&click(1), &mut world, out));
    clicked.result.unwrap();
    assert_eq!(clicked.sent.len(), 1);
}

#[test]
fn the_hosts_door_radii_set_each_lifts_rider_reach_and_outlast_a_door_removal() {
    let mut doors = Doors::default();
    let mut world = World::new(5);
    let lift = titanium_door(1, 59, 45);
    let spawn = WorldEvent::Doors(DoorUpdate::Spawn(vec![lift.clone()]));
    doors
        .admit(&Message::Event(spawn), &mut world, Instant::now())
        .unwrap();
    let radii = ClientCommand::Door(Stamp::now(5).on(DoorCommand::Radii {
        radii: vec![eq_network_game::doors::DoorRadius {
            door_id: 1,
            model: "LIFT".into(),
            radius: 40.0,
        }],
    }));
    assert!(doors.owns(&radii));
    let outcome = testing::run(|out| doors.handle(&radii, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(outcome.sent, []);
    assert_eq!(
        world.lifts.reach(&lift),
        eq_network_game::doors::titanium::rider_reach(40.0)
    );
    let removed = WorldEvent::Doors(DoorUpdate::RemoveAll);
    testing::run(|out| doors.observe(&Message::Event(removed), &mut world, out))
        .result
        .unwrap();
    // The server may send the table again in the zone; the host's list
    // stands, as it isn't sent again.
    assert_eq!(
        world.lifts.reach(&lift),
        eq_network_game::doors::titanium::rider_reach(40.0)
    );
}

#[test]
fn a_lift_is_clicked_where_it_stands_now() {
    let mut doors = Doors::default();
    let mut world = World::new(5);
    // A lift spawned opening 6 s ago: risen its 45 at 9 a second, and
    // standing there until its 20 s since spawn have passed.
    let mut lift = titanium_door(1, 59, 45);
    lift.state_at_spawn = 1;
    let spawn = WorldEvent::Doors(DoorUpdate::Spawn(vec![lift.clone()]));
    doors
        .admit(&Message::Event(spawn), &mut world, Instant::now())
        .unwrap();
    let six_ago = Instant::now().checked_sub(Duration::from_secs(6)).unwrap();
    world.lifts.spawned(&lift, six_ago);
    let click = ClientCommand::Door(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(DoorCommand::Click {
            door_id: 1,
            point: None,
        }),
    );
    let at = |z: f32| {
        let mut player = testing::player(7);
        player.position.z = z;
        player
    };
    let at = |x: f32, z: f32| {
        let mut player = at(z);
        player.position.x = x;
        player
    };
    // Reach runs to where it stands now: used from its top, not from its
    // base, halfway, or 21 units across its top.
    for (x, z, sent) in [
        (0.0, 0.0, 0),
        (0.0, 45.0, 1),
        (0.0, 22.5, 0),
        (21.0, 45.0, 0),
    ] {
        world.player.admit(at(x, z));
        let clicked = testing::run(|out| doors.handle(&click, &mut world, out));
        clicked.result.unwrap();
        assert_eq!(clicked.sent.len(), sent, "from {x}, {z}");
    }
}

/// A Titanium door at the origin, admitted, with a player of `race` at
/// `at`; the click names `point`.
fn clicked_from(race: u32, at: Position, point: Option<Position>) -> (Doors, World, ClientCommand) {
    let mut doors = Doors::default();
    let mut world = World::new(5);
    let spawn = WorldEvent::Doors(DoorUpdate::Spawn(vec![titanium_door(1, 0, 0)]));
    doors
        .admit(&Message::Event(spawn), &mut world, Instant::now())
        .unwrap();
    let mut player = testing::player(7);
    player.race = race;
    player.position = at;
    world.player.admit(player);
    let click = ClientCommand::Door(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(DoorCommand::Click { door_id: 1, point }),
    );
    (doors, world, click)
}

fn place(x: f32, y: f32, z: f32) -> Position {
    Position {
        x,
        y,
        z,
        ..Position::default()
    }
}

/// What a click did: how many requests went out, and the string named.
fn outcome(
    doors: &mut Doors,
    world: &mut World,
    click: &ClientCommand,
) -> (usize, Option<u32>, Option<String>) {
    let outcome = testing::run(|out| doors.handle(click, world, out));
    outcome.result.unwrap();
    let [ClientEvent::World(WorldEvent::DoorAnswer(Admitted {
        event: DoorAnswer::Action {
            string_id, error, ..
        },
        ..
    }))] = &outcome.events[..]
    else {
        panic!("one door answer: {:?}", outcome.events);
    };
    (outcome.sent.len(), *string_id, error.clone())
}

#[test]
fn a_titanium_click_reaches_from_its_point_within_the_players_size_and_twenty() {
    let point = place(0.0, 0.0, 10.0);
    // A size 6 player (race 1) at exactly 26 is sent; the next float out
    // is refused with the program's line (more than size + 20).
    for (race, limit) in [(1, 26.0_f32), (12, 23.0)] {
        let (mut doors, mut world, click) =
            clicked_from(race, place(limit, 0.0, 10.0), Some(point));
        assert_eq!(outcome(&mut doors, &mut world, &click), (1, None, None));
        let (mut doors, mut world, click) =
            clicked_from(race, place(limit.next_up(), 0.0, 10.0), Some(point));
        assert_eq!(
            outcome(&mut doors, &mut world, &click),
            (0, Some(OUT_OF_REACH), Some("door is out of reach".into())),
            "race {race}"
        );
    }
    // The limit is 3-D: 18 across and 18 up is 25.5.
    let (mut doors, mut world, click) = clicked_from(1, place(18.0, 0.0, 28.0), Some(point));
    assert_eq!(outcome(&mut doors, &mut world, &click).0, 1);
    let (mut doors, mut world, click) = clicked_from(1, place(19.0, 0.0, 29.0), Some(point));
    assert_eq!(outcome(&mut doors, &mut world, &click).0, 0);
    // A race the server table does not list counts size 0: 20 and no more.
    let (mut doors, mut world, click) = clicked_from(0, place(20.0, 0.0, 10.0), Some(point));
    assert_eq!(outcome(&mut doors, &mut world, &click).0, 1);
    let (mut doors, mut world, click) =
        clicked_from(0, place(20.0_f32.next_up(), 0.0, 10.0), Some(point));
    assert_eq!(outcome(&mut doors, &mut world, &click).0, 0);
}

#[test]
fn the_players_own_spawn_size_sets_the_click_limit_as_it_changes() {
    let point = place(0.0, 0.0, 0.0);
    let (mut doors, mut world, click) = clicked_from(1, place(30.0, 0.0, 0.0), Some(point));
    // Race 1 counts 6 while the own spawn is unheard: 30 is past 26.
    assert_eq!(outcome(&mut doors, &mut world, &click).0, 0);
    // The server told size 10 for the own spawn: 30 is in reach.
    let mut own = testing::spawn(7, eq_network_game::world::SpawnKind::Player);
    own.size = 10.0;
    world.spawns.insert(own.clone());
    assert_eq!(outcome(&mut doors, &mut world, &click).0, 1);
    // Shrunk to 2: the server's size wins over the race's 6, so 22 and
    // no further.
    own.apply_appearance(&eq_network_game::appearance::AppearanceChange::Size(2.0));
    world.spawns.insert(own.clone());
    assert_eq!(outcome(&mut doors, &mut world, &click).0, 0);
    let at = |x: f32| {
        ClientCommand::Door(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(DoorCommand::Click {
                door_id: 1,
                point: Some(place(x, 0.0, 0.0)),
            }),
        )
    };
    assert_eq!(outcome(&mut doors, &mut world, &at(8.0)).0, 1);
    assert_eq!(outcome(&mut doors, &mut world, &at(7.99)).0, 0);
    // An illusion's size counts as the spawn's: an Ogre's 9 reaches 29.
    own.apply_appearance(&eq_network_game::appearance::AppearanceChange::Illusion(
        eq_network_game::appearance::Illusion {
            race: 10,
            gender: 0,
            texture: None,
            helm_texture: None,
            size: 9.0,
            features: eq_network_game::appearance::Features::default(),
        },
    ));
    world.spawns.insert(own);
    assert_eq!(outcome(&mut doors, &mut world, &at(1.0)).0, 1);
    assert_eq!(outcome(&mut doors, &mut world, &at(0.99)).0, 0);
}

#[test]
fn a_lift_resting_above_is_called_from_the_point_clicked_on_it() {
    // Run 5's case: a lift raised 45, its origin 30 across from a player on
    // its deck; the edge they click is 24 away.
    let mut doors = Doors::default();
    let mut world = World::new(5);
    let mut lift = titanium_door(1, 59, 45);
    lift.state_at_spawn = 1;
    let spawn = WorldEvent::Doors(DoorUpdate::Spawn(vec![lift]));
    doors
        .admit(&Message::Event(spawn), &mut world, Instant::now())
        .unwrap();
    let mut player = testing::player(7);
    player.race = 1;
    player.position = place(30.0, 0.0, 45.0);
    world.player.admit(player);
    let click = |point| {
        ClientCommand::Door(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(DoorCommand::Click { door_id: 1, point }),
        )
    };
    assert_eq!(
        outcome(&mut doors, &mut world, &click(Some(place(6.0, 0.0, 45.0)))),
        (1, None, None)
    );
    // With no point the origin rule stands: 30 is past 20.
    assert_eq!(
        outcome(&mut doors, &mut world, &click(None)).1,
        Some(OUT_OF_REACH)
    );
}

#[test]
fn a_click_with_no_point_keeps_the_origin_rule() {
    for (x, sent) in [(17.0, 1), (20.0, 1), (20.0_f32.next_up(), 0), (21.0, 0)] {
        let (mut doors, mut world, click) = clicked_from(1, place(x, 0.0, 0.0), None);
        assert_eq!(outcome(&mut doors, &mut world, &click).0, sent, "from {x}");
    }
}

#[test]
fn a_point_that_is_no_place_or_far_from_the_door_is_refused_in_our_words() {
    let at = place(200.0, 0.0, 0.0);
    for point in [
        place(f32::NAN, 0.0, 0.0),
        place(0.0, f32::INFINITY, 0.0),
        // Next to the player, but past 200 + 6 from the door.
        place(206.0_f32.next_up(), 0.0, 0.0),
    ] {
        let mut doors = Doors::default();
        let mut world = World::new(5);
        let spawn = WorldEvent::Doors(DoorUpdate::Spawn(vec![titanium_door(1, 0, 0)]));
        doors
            .admit(&Message::Event(spawn), &mut world, Instant::now())
            .unwrap();
        let mut player = testing::player(7);
        player.race = 1;
        player.position = at;
        world.player.admit(player);
        let click = ClientCommand::Door(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(DoorCommand::Click {
                door_id: 1,
                point: Some(point),
            }),
        );
        let (sent, string_id, error) = outcome(&mut doors, &mut world, &click);
        assert_eq!((sent, string_id), (0, None), "{point:?}");
        assert!(error.unwrap().starts_with("The point you clicked is not"));
    }
    // 206 from the door is still a point on it.
    let (mut doors, mut world, click) =
        clicked_from(1, place(200.0, 0.0, 0.0), Some(place(206.0, 0.0, 0.0)));
    assert_eq!(outcome(&mut doors, &mut world, &click).0, 1);
}

#[test]
fn each_generation_reaches_a_door_as_its_program_does() {
    let mut doors = Doors::default();
    let spawn = WorldEvent::Doors(DoorUpdate::Spawn(vec![Door {
        id: 1,
        model: "DOOR".into(),
        // 15 across and 15 up: 21.2 away, 15 on the ground.
        position: Position {
            x: 15.0,
            z: 15.0,
            ..Position::default()
        },
        incline: 0,
        size: 100,
        open_type: 0,
        state_at_spawn: 0,
        invert_state: 0,
        parameter: 0,
        action: None,
    }]));
    let mut world = World::new(5);
    doors
        .admit(&Message::Event(spawn), &mut world, Instant::now())
        .unwrap();
    world.player.admit(testing::player(7));
    let click = ClientCommand::Door(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(DoorCommand::Click {
            door_id: 1,
            point: None,
        }),
    );
    let outcome = testing::run(|out| doors.handle(&click, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(outcome.sent, []);
    assert!(matches!(
        outcome.events[..],
        [ClientEvent::World(WorldEvent::DoorAnswer(Admitted {
            event: DoorAnswer::Action {
                string_id: Some(OUT_OF_REACH),
                ..
            },
            ..
        }))]
    ));
    // EQMac's conservative base door reach is 2-D.
    assert_eq!(
        doors
            .click(
                &click,
                &world,
                eq_network_game::reach::EQMAC.doors,
                Instant::now()
            )
            .unwrap(),
        Some(Request::ClickDoor {
            door_id: 1,
            held: None
        })
    );
}

#[test]
fn a_fresh_click_on_a_door_in_reach_sends_the_click_and_reports_it() {
    let mut doors = Doors::default();
    let spawn = WorldEvent::Doors(DoorUpdate::Spawn(vec![Door {
        id: 1,
        model: "DOOR".into(),
        position: Position::default(),
        incline: 0,
        size: 100,
        open_type: 0,
        state_at_spawn: 0,
        invert_state: 0,
        parameter: 0,
        action: None,
    }]));
    doors
        .admit(&Message::Event(spawn), &mut World::new(5), Instant::now())
        .unwrap();
    let mut world = World::new(5);
    let click = ClientCommand::Door(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(DoorCommand::Click {
            door_id: 1,
            point: None,
        }),
    );
    let outcome = testing::run(|out| doors.handle(&click, &mut world, out));
    outcome.result.unwrap();
    assert!(
        outcome.sent.is_empty(),
        "expected nothing sent, got {:?}",
        outcome.sent
    );
    assert!(matches!(
        &outcome.events[..],
        [ClientEvent::World(WorldEvent::DoorAnswer(Admitted { event: DoorAnswer::Action { door_id: 1, error: Some(error), .. }, .. }))]
            if error == "player is unavailable"
    ));
    world.player.admit(testing::player(7));
    let outcome = testing::run(|out| doors.handle(&click, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(outcome.sent.len(), 1);
    assert_eq!(outcome.sent[0].opcode, eq_network_game::doors::CLICK_OPCODE);
    assert!(matches!(
        outcome.events[..],
        [ClientEvent::World(WorldEvent::DoorAnswer(Admitted {
            event: DoorAnswer::Action {
                door_id: 1,
                error: None,
                ..
            },
            ..
        }))]
    ));
}

/// A Titanium click names the item on the session's own cursor, a
/// stack or charged item by its ID alone, and -1 with nothing there or
/// the inventory not loaded; it never moves the item (6.537). `RoF2` names the
/// cursor item the same way, from its own item packets (inferred).
#[test]
fn a_titanium_click_names_the_cursor_item_from_the_sessions_inventory() {
    use eq_network_game::inventory::{Inventory, InventoryUpdate};
    let spawn = WorldEvent::Doors(DoorUpdate::Spawn(vec![titanium_door(1, 0, 0)]));
    // Made after the door table changes, so never stale.
    let click = || {
        ClientCommand::Door(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(DoorCommand::Click {
                door_id: 1,
                point: None,
            }),
        )
    };
    let mut key = testing::item(InventorySlot::CURSOR.0);
    key.details.id = 0x0B1E_55ED;
    let mut stack = key.clone();
    stack.stack_count = Some(20);
    stack.charges = 5;
    let elsewhere = testing::item(23);
    let loaded = |items: Vec<eq_network_game::inventory::InventoryItem>| {
        let mut inventory = Inventory::default();
        inventory.apply(InventoryUpdate::Snapshot(items));
        inventory
    };
    let mut stale = loaded(vec![key.clone()]);
    stale.apply(InventoryUpdate::Invalidated);
    for (inventory, held) in [
        (Inventory::default(), u32::MAX),
        (stale, u32::MAX),
        (loaded(Vec::new()), u32::MAX),
        (loaded(vec![elsewhere]), u32::MAX),
        (loaded(vec![key]), 0x0B1E_55ED),
        (loaded(vec![stack]), 0x0B1E_55ED),
    ] {
        let mut doors = Doors::default();
        let mut world = World::new(5);
        doors
            .admit(&Message::Event(spawn.clone()), &mut world, Instant::now())
            .unwrap();
        world.player.admit(testing::player(7));
        *world.inventory = inventory.into();
        let before = world.inventory.items().clone();
        let outcome = testing::run(|out| doors.handle(&click(), &mut world, out));
        outcome.result.unwrap();
        assert_eq!(
            outcome.sent,
            [eq_network_game::doors::titanium_click(
                1,
                7,
                Some(held)
                    .filter(|id| *id != u32::MAX)
                    .map(|id| HeldItem { id, skill: 0 })
            )]
        );
        assert_eq!(&outcome.sent[0].body[8..12], &held.to_le_bytes());
        assert_eq!(world.inventory.items(), &before, "the cursor is untouched");
        // The ID is in the packet only, never in what the host hears.
        let heard = format!("{:?}", outcome.events);
        for told in [held.to_string(), format!("{held:x}")] {
            assert!(held == u32::MAX || !heard.contains(&told), "{heard}");
        }
    }
    let mut doors = Doors {
        dialect: GameDialect::Rof2,
        ..Doors::default()
    };
    let mut world = World::new(5);
    doors
        .admit(&Message::Event(spawn), &mut world, Instant::now())
        .unwrap();
    world.player.admit(testing::player(7));
    let mut key = testing::item(InventorySlot::CURSOR.0);
    key.details.id = 0x0B1E_55ED;
    *world.inventory = loaded(vec![key]).into();
    assert_eq!(
        doors
            .click(
                &click(),
                &world,
                eq_network_game::reach::TITANIUM.doors,
                Instant::now()
            )
            .unwrap(),
        Some(Request::ClickDoor {
            door_id: 1,
            held: Some(HeldItem {
                id: 0x0B1E_55ED,
                skill: 0
            })
        })
    );
}

/// A lockpick on the cursor carries the player's Pick Lock value; a
/// key, or a container of lockpick type, carries 0 (read R49-22b).
#[test]
fn a_titanium_click_with_a_lockpick_carries_the_pick_lock_value() {
    use eq_network_game::inventory::{Inventory, InventoryUpdate};
    let spawn = WorldEvent::Doors(DoorUpdate::Spawn(vec![titanium_door(1, 0, 0)]));
    let click = || {
        ClientCommand::Door(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(DoorCommand::Click {
                door_id: 1,
                point: None,
            }),
        )
    };
    let mut pick = testing::item(InventorySlot::CURSOR.0);
    pick.details.id = 13010;
    pick.rules.item_type = LOCKPICK_ITEM_TYPE;
    let mut bag = pick.clone();
    bag.bag_slots = 4;
    let mut key = pick.clone();
    key.rules.item_type = 0;
    for (item, skill) in [(pick, 87_u32), (bag, 0), (key, 0)] {
        let mut doors = Doors::default();
        let mut world = World::new(5);
        doors
            .admit(&Message::Event(spawn.clone()), &mut world, Instant::now())
            .unwrap();
        let mut player = testing::player(7);
        let mut skills = vec![0; 100];
        skills[PICK_LOCK] = 87;
        player.skills = Some(skills);
        world.player.admit(player);
        let mut inventory = Inventory::default();
        inventory.apply(InventoryUpdate::Snapshot(vec![item]));
        *world.inventory = inventory.into();
        let outcome = testing::run(|out| doors.handle(&click(), &mut world, out));
        outcome.result.unwrap();
        assert_eq!(&outcome.sent[0].body[4..8], &skill.to_le_bytes());
        assert_eq!(&outcome.sent[0].body[8..12], &13010_u32.to_le_bytes());
    }
}

#[test]
fn clicks_made_before_the_doors_last_changed_are_stale() {
    let doors = Doors::default();
    let world = World::new(5);
    let click = |session_id, created| {
        ClientCommand::Door(
            Stamp {
                session_id,
                created,
            }
            .on(DoorCommand::Click {
                door_id: 1,
                point: None,
            }),
        )
    };
    let error = |command: &ClientCommand| {
        doors
            .click(
                command,
                &world,
                eq_network_game::reach::TITANIUM.doors,
                Instant::now(),
            )
            .unwrap_err()
            .reason()
            .to_owned()
    };
    let before = doors
        .changed_at
        .checked_sub(Duration::from_millis(1))
        .unwrap();
    assert_eq!(error(&click(5, before)), "stale door request");
    assert_eq!(error(&click(5, Instant::now())), "player is unavailable");
}

#[test]
fn the_snapshot_carries_every_static_object_and_none_is_clicked() {
    let door = |id, model: &str| Door {
        id,
        model: model.into(),
        position: Position::default(),
        incline: 0,
        size: 100,
        open_type: 0,
        state_at_spawn: 0,
        invert_state: 0,
        parameter: 0,
        action: None,
    };
    let table = vec![door(255, "ROCKA"), door(1, "DOOR"), door(255, "ROCKB")];
    let mut doors = Doors::default();
    let mut world = World::new(5);
    doors
        .admit(
            &Message::Event(WorldEvent::Doors(DoorUpdate::Spawn(table))),
            &mut world,
            Instant::now(),
        )
        .unwrap();
    let outcome = testing::run(|out| doors.admitted(&mut world, out));
    outcome.result.unwrap();
    assert!(matches!(
        &outcome.events[..],
        [ClientEvent::World(WorldEvent::Doors(DoorUpdate::Spawn(sent)))]
            if sent.iter().map(|door| door.model.as_str()).collect::<Vec<_>>()
                == ["DOOR", "ROCKA", "ROCKB"]
    ));
    world.player.admit(testing::player(7));
    let click = ClientCommand::Door(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(DoorCommand::Click {
            door_id: 255,
            point: None,
        }),
    );
    let outcome = testing::run(|out| doors.handle(&click, &mut world, out));
    outcome.result.unwrap();
    assert!(
        outcome.sent.is_empty(),
        "expected nothing sent, got {:?}",
        outcome.sent
    );
    assert!(matches!(
        &outcome.events[..],
        [ClientEvent::World(WorldEvent::DoorAnswer(Admitted { event: DoorAnswer::Action { door_id: 255, error: Some(error), .. }, .. }))]
            if error == "a static object cannot be used"
    ));
}
