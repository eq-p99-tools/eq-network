use super::super::feature::testing;
use super::*;
use eq_network_game::{
    inventory::{Inventory, InventoryUpdate},
    server_rules::Server,
    tradeskills::titanium_combine,
};

mod stationary;

fn combine(container: i32) -> ClientCommand {
    ClientCommand::Container(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(ContainerCommand::Combine {
            container: InventorySlot(container),
        }),
    )
}

/// A sewing kit in pack slot 23 and a backpack in 24.
fn world() -> World {
    let mut world = World::new(5);
    let mut kit = testing::item(23);
    kit.bag_slots = 10;
    kit.rules.bag_type = 16;
    let mut backpack = testing::item(24);
    backpack.bag_slots = 8;
    backpack.rules.bag_type = 5;
    let mut inventory = Inventory::default();
    inventory.apply(InventoryUpdate::Snapshot(vec![kit, backpack]));
    *world.inventory = inventory.into();
    world
}

fn refused<R>(outcome: &testing::Outcome<R>) -> bool {
    outcome
        .events
        .iter()
        .any(|event| matches!(event, ClientEvent::World(WorldEvent::CombineAnswer(_))))
}

/// The two features a world container involves, in the session's order.
#[derive(Default)]
struct Features {
    objects: super::super::objects::GroundObjects,
    tradeskills: Tradeskills,
}

/// A forge (5) beside the admitted player (7).
fn at_forge() -> (Features, World) {
    let mut world = World::new(5);
    let mut table = eq_network_game::objects::Objects::default();
    table.apply(&ObjectUpdate::Spawn(
        eq_network_game::objects::GroundObject {
            drop_id: 5,
            model: "FORGE".into(),
            position: eq_network_game::world::Position::default(),
            object_type: 17,
        },
    ));
    *world.objects = table.into();
    world.player.admit(testing::player(7));
    *world.own_spawn = Some(7);
    (Features::default(), world)
}

fn view(open: bool) -> ContainerView {
    ContainerView {
        player_id: 7,
        drop_id: 5,
        open,
        object_type: 17,
        icon: 1,
        name: "Forge".into(),
    }
}

/// How many packets a command sent.
fn command(command: &ClientCommand, features: &mut Features, world: &mut World) -> usize {
    let outcome = testing::run(|out| features.tradeskills.handle(command, world, out));
    outcome.result.unwrap();
    outcome.sent.len()
}

/// How many packets hearing an update sent, as the session offers it to
/// the ground objects feature and then to this one.
fn hear(update: ObjectUpdate, features: &mut Features, world: &mut World) -> usize {
    let message = Message::Event(WorldEvent::Objects(update));
    let outcome = testing::run(|out| {
        features.objects.observe(&message, world, out)?;
        features.tradeskills.observe(&message, world, out)
    });
    outcome.result.unwrap();
    outcome.sent.len()
}

fn open_forge() -> ClientCommand {
    ClientCommand::Container(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(ContainerCommand::Open { drop_id: 5 }),
    )
}

#[test]
fn a_mac_era_container_closes_once_the_player_is_out_of_reach() {
    let (mut features, mut world) = at_forge();
    command(&open_forge(), &mut features, &mut world);
    hear(
        ObjectUpdate::Container(view(true)),
        &mut features,
        &mut world,
    );
    let mut player = testing::player(7);
    player.position.x = 20.0;
    world.player.admit(player);
    let start = Instant::now();
    // TAKP's reach (its containers aren't encoded yet, so Titanium's
    // packets carry the close here).
    let reach = eq_network_game::reach::EQMAC.containers;
    let mut tick = |world: &mut World, reach, now| {
        let outcome =
            testing::run(|out| features.tradeskills.keep_in_reach(reach, now, world, out));
        assert!(outcome.result.is_ok());
        outcome
    };
    // At 20 the container stays open.
    let outcome = tick(&mut world, reach, start);
    assert!(outcome.sent.is_empty() && world.container.is_open());
    let mut player = testing::player(7);
    player.position.x = 20.5;
    world.player.admit(player);
    // Titanium's reach is unread: it never closes one.
    let soon = start + std::time::Duration::from_millis(500);
    let outcome = tick(&mut world, None, soon);
    assert!(outcome.sent.is_empty() && world.container.is_open());
    // Checked again only more than 500 ms on, and then closed.
    let outcome = tick(&mut world, reach, soon);
    assert!(outcome.sent.is_empty() && world.container.is_open());
    let later = start + std::time::Duration::from_millis(501);
    let outcome = tick(&mut world, reach, later);
    assert_eq!(outcome.sent.len(), 1);
    assert!(!world.container.is_open());
    assert!(matches!(
        outcome.events.last(),
        Some(ClientEvent::World(WorldEvent::Objects(
            ObjectUpdate::Closed { drop_id: 5 }
        )))
    ));
}

fn close_forge() -> ClientCommand {
    ClientCommand::Container(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(ContainerCommand::Close { drop_id: 5 }),
    )
}

/// The time passes that `seconds` from now would tell.
fn wait(features: &mut Features, world: &mut World, seconds: u64) -> Vec<ClientEvent> {
    let outcome = testing::run(|out| {
        out.now += Duration::from_secs(seconds);
        features.tradeskills.tick(out.now, world, out)
    });
    outcome.result.unwrap();
    assert_eq!(outcome.sent, []);
    outcome.events
}

#[test]
fn a_station_that_never_answers_can_be_asked_again_and_a_late_answer_opens_it() {
    let (mut features, mut world) = at_forge();
    assert_eq!(command(&open_forge(), &mut features, &mut world), 1);
    wait(&mut features, &mut world, 7);
    assert_eq!(command(&open_forge(), &mut features, &mut world), 0);
    let told = wait(&mut features, &mut world, 9);
    assert!(told.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::ObjectAnswer(Admitted {
            event: ObjectAnswer::Action { drop_id: 5, error: Some(reason) },
            ..
        })) if reason == "The station has not answered. You can try again"
    )));
    assert_eq!(command(&open_forge(), &mut features, &mut world), 1);
    let opened = || ObjectUpdate::Container(view(true));
    // The first answer opens it; the second one, to the second click, says
    // nothing new.
    for _ in 0..2 {
        assert_eq!(hear(opened(), &mut features, &mut world), 0);
        assert!(world.container.is_open());
    }

    // With no second click, a late answer still opens it.
    let (mut features, mut world) = at_forge();
    command(&open_forge(), &mut features, &mut world);
    wait(&mut features, &mut world, 9);
    assert_eq!(hear(opened(), &mut features, &mut world), 0);
    assert!(world.container.is_open());

    // But not once the player closed it.
    let (mut features, mut world) = at_forge();
    command(&open_forge(), &mut features, &mut world);
    command(&close_forge(), &mut features, &mut world);
    wait(&mut features, &mut world, 9);
    assert_eq!(hear(opened(), &mut features, &mut world), 1);
    assert!(!world.container.is_open());
}

#[test]
fn a_station_whose_last_news_never_comes_leaves_the_next_one_free() {
    // The player closed it, it opened unasked, or another took its place.
    for case in 0..3 {
        let (mut features, mut world) = at_forge();
        let opened = || ObjectUpdate::Container(view(true));
        if case != 1 {
            command(&open_forge(), &mut features, &mut world);
        }
        hear(opened(), &mut features, &mut world);
        if case != 1 {
            let mut inventory = Inventory::default();
            inventory.apply(InventoryUpdate::Snapshot(vec![testing::item(4000)]));
            *world.inventory = inventory.into();
        }
        match case {
            0 => assert_eq!(command(&close_forge(), &mut features, &mut world), 1),
            1 => (),
            _ => {
                let object = world.objects.entries()[&5].clone();
                hear(ObjectUpdate::Spawn(object), &mut features, &mut world);
            }
        }
        assert!(!world.container.is_open());
        wait(&mut features, &mut world, 7);
        assert_eq!(command(&open_forge(), &mut features, &mut world), 0);
        wait(&mut features, &mut world, 9);
        // The harness has the inventory feature's news to itself.
        testing::run(|out| {
            for news in world.take_news() {
                if let Message::Event(WorldEvent::Inventory(update)) = &news {
                    inventory::change(update.clone(), &mut world, out)?;
                }
            }
            Ok::<(), anyhow::Error>(())
        })
        .result
        .unwrap();
        assert!(world.inventory.items().keys().all(|slot| !slot.is_world()));
        assert_eq!(command(&open_forge(), &mut features, &mut world), 1);
        hear(opened(), &mut features, &mut world);
        assert!(world.container.is_open(), "case {case}");
    }
}

#[test]
fn a_combine_the_server_never_answers_ends_on_every_server_and_is_not_sent_twice() {
    for eqmac in [false, true] {
        let mut tradeskills = if eqmac {
            Tradeskills::new(GameDialect::EqMac, Server::Takp.rules())
        } else {
            Tradeskills::default()
        };
        let mut world = world();
        let now = Instant::now();
        let press = |tradeskills: &mut Tradeskills, world: &mut World, seconds| {
            testing::run(|out| {
                out.now = now + Duration::from_secs(seconds);
                tradeskills.tick(out.now, world, out)?;
                tradeskills.handle(&combine(23), world, out)
            })
        };
        assert_eq!(press(&mut tradeskills, &mut world, 0).sent.len(), 1);
        assert_eq!(press(&mut tradeskills, &mut world, 9).sent, []);
        assert_ne!(tradeskills.holds(&world, now), []);
        // The inventory is free, but the components may yet be used up.
        let refused_yet = press(&mut tradeskills, &mut world, 10);
        assert_eq!(refused_yet.sent, []);
        assert!(refused(&refused_yet));
        assert_eq!(tradeskills.holds(&world, now), []);
        assert_eq!(press(&mut tradeskills, &mut world, 13).sent, []);
        assert_eq!(press(&mut tradeskills, &mut world, 20).sent.len(), 1);
    }
}

#[test]
fn a_station_clear_that_never_follows_the_reset_frees_the_cursor() {
    let (mut features, mut world) = at_forge();
    command(&open_forge(), &mut features, &mut world);
    hear(
        ObjectUpdate::Container(view(true)),
        &mut features,
        &mut world,
    );
    let mut inventory = Inventory::default();
    inventory.apply(InventoryUpdate::Snapshot(vec![testing::item(4000)]));
    *world.inventory = inventory.into();
    let station = combine(WORLD_CONTAINER.0);
    assert_eq!(command(&station, &mut features, &mut world), 1);
    let reset = Message::Event(WorldEvent::Combine(CombineUpdate::Answered));
    testing::run(|out| features.tradeskills.observe(&reset, &mut world, out))
        .result
        .unwrap();
    assert_eq!(
        features.tradeskills.holds(&world, Instant::now()),
        [(
            Resource::CursorAndStation,
            "Wait for the station and cursor updates"
        )]
    );
    let events = wait(&mut features, &mut world, 11);
    assert_eq!(features.tradeskills.holds(&world, Instant::now()), []);
    // The server did answer, so no record says otherwise.
    assert!(!events
        .iter()
        .any(|event| matches!(event, ClientEvent::Diagnostic(_) | ClientEvent::Gap(_))));
    assert_eq!(command(&station, &mut features, &mut world), 1);
}

#[test]
fn a_forge_opens_when_asked_and_closes_when_the_player_closes_it() {
    let (mut features, mut world) = at_forge();
    assert_eq!(command(&open_forge(), &mut features, &mut world), 1);
    // A second container waits until this one closes.
    assert_eq!(command(&open_forge(), &mut features, &mut world), 0);
    assert!(!world.container.is_open());
    let opened = ObjectUpdate::Container(view(true));
    assert_eq!(hear(opened, &mut features, &mut world), 0);
    assert!(world.container.is_open());
    let close = ClientCommand::Container(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(ContainerCommand::Close { drop_id: 5 }),
    );
    assert_eq!(command(&close, &mut features, &mut world), 1);
    assert!(!world.container.is_open());
    // Closing nothing sends nothing.
    assert_eq!(command(&close, &mut features, &mut world), 0);
}

#[test]
fn a_container_in_use_stays_shut_and_one_opened_unasked_is_closed() {
    let (mut features, mut world) = at_forge();
    command(&open_forge(), &mut features, &mut world);
    // Someone else is using it.
    let in_use = ObjectUpdate::Container(view(false));
    assert_eq!(hear(in_use, &mut features, &mut world), 0);
    assert!(!world.container.is_open());
    assert_eq!(command(&open_forge(), &mut features, &mut world), 1);
    let close = ClientCommand::Container(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(ContainerCommand::Close { drop_id: 5 }),
    );
    command(&close, &mut features, &mut world);
    // An answer nobody waits for is closed again.
    let opened = ObjectUpdate::Container(view(true));
    assert_eq!(hear(opened, &mut features, &mut world), 1);
    assert!(!world.container.is_open());
}

#[test]
fn an_open_request_and_reply_cannot_follow_a_reused_drop_id() {
    let (mut features, mut world) = at_forge();
    let stale = open_forge();
    let object = world.objects.entries()[&5].clone();
    hear(
        ObjectUpdate::Spawn(object.clone()),
        &mut features,
        &mut world,
    );
    assert_eq!(command(&stale, &mut features, &mut world), 0);
    assert_eq!(command(&open_forge(), &mut features, &mut world), 1);
    hear(ObjectUpdate::Spawn(object), &mut features, &mut world);
    assert_eq!(
        hear(
            ObjectUpdate::Container(view(true)),
            &mut features,
            &mut world
        ),
        0
    );
    assert!(!world.container.is_open());
}

#[test]
fn closing_a_forge_does_not_manufacture_inventory_returns() {
    let (mut features, mut world) = at_forge();
    assert_eq!(command(&open_forge(), &mut features, &mut world), 1);
    hear(
        ObjectUpdate::Container(view(true)),
        &mut features,
        &mut world,
    );
    let mut inventory = Inventory::default();
    inventory.apply(InventoryUpdate::Snapshot(vec![testing::item(4000)]));
    *world.inventory = inventory.into();
    let before = world.inventory.revision();
    let close = ClientCommand::Container(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(ContainerCommand::Close { drop_id: 5 }),
    );
    assert_eq!(command(&close, &mut features, &mut world), 1);
    assert_eq!(world.inventory.revision(), before);
    assert!(world.inventory.items().contains_key(&InventorySlot(4000)));
    assert!(!world.inventory.items().contains_key(&InventorySlot::CURSOR));
    assert_eq!(command(&open_forge(), &mut features, &mut world), 0);
}

#[test]
fn world_only_inventory_needs_an_open_or_retiring_lease() {
    let (mut features, mut world) = at_forge();
    let message = || {
        Message::Event(WorldEvent::Inventory(InventoryUpdate::Set(vec![
            testing::item(4000),
        ])))
    };
    let check = |tradeskills: &mut Tradeskills, world: &World| {
        let mut news = message();
        tradeskills.explain(&mut news, world, Instant::now());
        !matches!(news, Message::Dropped(_))
    };
    assert!(!check(&mut features.tradeskills, &world));
    assert_eq!(command(&open_forge(), &mut features, &mut world), 1);
    assert!(!check(&mut features.tradeskills, &world));
    hear(
        ObjectUpdate::Container(view(true)),
        &mut features,
        &mut world,
    );
    assert!(check(&mut features.tradeskills, &world));
    let object = world.objects.entries()[&5].clone();
    hear(ObjectUpdate::Spawn(object), &mut features, &mut world);
    assert!(!check(&mut features.tradeskills, &world));
    assert_eq!(command(&open_forge(), &mut features, &mut world), 0);
}

#[test]
fn combine_reset_does_not_release_an_outstanding_station_clear() {
    let (mut features, mut world) = at_forge();
    assert_eq!(command(&open_forge(), &mut features, &mut world), 1);
    hear(
        ObjectUpdate::Container(view(true)),
        &mut features,
        &mut world,
    );
    let mut inventory = Inventory::default();
    inventory.apply(InventoryUpdate::Snapshot(vec![testing::item(4000)]));
    *world.inventory = inventory.into();
    let now = Instant::now();
    assert_eq!(
        command(&combine(WORLD_CONTAINER.0), &mut features, &mut world),
        1
    );
    let reset = Message::Event(WorldEvent::Combine(CombineUpdate::Answered));
    let clear = Message::Event(WorldEvent::Inventory(InventoryUpdate::WorldEmptied));
    testing::run(|out| {
        features.tradeskills.observe(&reset, &mut world, out)?;
        assert_ne!(features.tradeskills.holds(&world, now), []);
        features.tradeskills.observe(&clear, &mut world, out)
    })
    .result
    .unwrap();
    assert_eq!(features.tradeskills.holds(&world, now), []);
    assert_eq!(
        command(&combine(WORLD_CONTAINER.0), &mut features, &mut world),
        1
    );
    testing::run(|out| {
        features
            .tradeskills
            .observe(&Message::TradeskillNoRecipe, &mut world, out)?;
        assert_ne!(features.tradeskills.holds(&world, now), []);
        features.tradeskills.observe(&reset, &mut world, out)
    })
    .result
    .unwrap();
    assert_eq!(features.tradeskills.holds(&world, now), []);
}

#[test]
fn a_tradeskill_container_combines_and_holds_the_inventory_until_answered() {
    let mut tradeskills = Tradeskills::default();
    let mut world = world();
    let outcome = testing::run(|out| tradeskills.handle(&combine(23), &mut world, out));
    assert_eq!(outcome.sent, [titanium_combine(InventorySlot(23)).unwrap()]);
    assert!(outcome.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::Combine(CombineUpdate::Started(InventorySlot(
            23
        ))))
    )));
    let now = Instant::now();
    assert_eq!(
        tradeskills.holds(&world, now),
        [(Resource::Inventory, "Wait for the combine to finish")]
    );
    testing::run(|out| {
        tradeskills.observe(
            &Message::Event(WorldEvent::Combine(CombineUpdate::Answered)),
            &mut world,
            out,
        )
    })
    .result
    .unwrap();
    assert_eq!(tradeskills.holds(&world, now), []);
}

#[test]
fn a_full_cursor_refuses_the_combine() {
    let mut tradeskills = Tradeskills::default();
    let mut on_cursor = world();
    let mut inventory = Inventory::default();
    let mut kit = testing::item(23);
    kit.bag_slots = 10;
    kit.rules.bag_type = 16;
    inventory.apply(InventoryUpdate::Snapshot(vec![
        kit,
        testing::item(InventorySlot::CURSOR.0),
    ]));
    *on_cursor.inventory = inventory.into();
    let mut coins = world();
    *coins.coins = eq_network_game::money::Wallet {
        cursor: eq_network_game::world::Coins {
            copper: 3,
            ..Default::default()
        },
        ..Default::default()
    }
    .into();
    for mut world in [on_cursor, coins] {
        let outcome = testing::run(|out| tradeskills.handle(&combine(23), &mut world, out));
        assert!(outcome.sent.is_empty(), "sent {:?}", outcome.sent);
        assert!(outcome.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::CombineAnswer(Admitted {
                event: CombineAnswer::Refused {
                    string_id: Some(HANDS_FULL),
                    ..
                },
                ..
            }))
        )));
    }
}

#[test]
fn the_world_container_combines_only_while_open() {
    let (mut features, mut world) = at_forge();
    let outcome = testing::run(|out| {
        features
            .tradeskills
            .handle(&combine(WORLD_CONTAINER.0), &mut world, out)
    });
    assert!(outcome.sent.is_empty(), "sent {:?}", outcome.sent);
    assert!(refused(&outcome));
    assert_eq!(command(&open_forge(), &mut features, &mut world), 1);
    assert_eq!(
        hear(
            ObjectUpdate::Container(view(true)),
            &mut features,
            &mut world
        ),
        0
    );
    let mut inventory = Inventory::default();
    inventory.apply(InventoryUpdate::Snapshot(vec![testing::item(4000)]));
    *world.inventory = inventory.into();
    let outcome = testing::run(|out| {
        features
            .tradeskills
            .handle(&combine(WORLD_CONTAINER.0), &mut world, out)
    });
    assert_eq!(outcome.sent, [titanium_combine(WORLD_CONTAINER).unwrap()]);
}

#[test]
fn bags_and_empty_slots_are_refused() {
    let mut tradeskills = Tradeskills::default();
    let mut world = world();
    for container in [24, 25] {
        let outcome = testing::run(|out| tradeskills.handle(&combine(container), &mut world, out));
        assert!(outcome.sent.is_empty(), "sent {:?}", outcome.sent);
        assert!(refused(&outcome));
    }
    assert_eq!(tradeskills.holds(&world, Instant::now()), []);
}
