//! Rapid moves through the zone's real admission, policy, gate and wire.
use super::super::feature::testing;
use super::*;
use crate::client::ServerProtocol;
use eq_network_game::abilities::SkillCommand;
use eq_network_game::hazards::HazardAnswer;
use eq_network_game::hazards::HazardCommand;
use eq_network_game::inventory::InventoryAnswer;
use eq_network_game::inventory::InventoryCommand;
use eq_network_game::items::ItemCommand;
use eq_network_game::tradeskills::ContainerCommand;
use eq_network_game::{abilities::AbilityAnswer, stamp::Admitted};
use eq_network_game::{exchange::TradeCommand, stamp::Stamp};
use eq_network_game::{
    food::AutoEat,
    inventory::{InventoryItem, InventoryMove, InventorySlot, InventoryUpdate, MoveQuantity},
    world::{Coins, WorldEvent},
};
use std::num::NonZeroU32;

fn setup(protocol: ServerProtocol, items: Vec<InventoryItem>) -> (Features, World) {
    setup_on(protocol, items, false)
}

fn setup_on(
    protocol: ServerProtocol,
    items: Vec<InventoryItem>,
    local_only: bool,
) -> (Features, World) {
    let server = servers::server_type(protocol);
    let mut config = crate::client::ClientConfig::new("Example", "Fixture", "Local", "Synthetic");
    config.local_only = local_only;
    config.protocol = protocol;
    let setup = servers::Setup::new("Synthetic", AutoEat::Anything);
    let mut features = Features::from_setup(server, &setup);
    let mut world = World::for_zone(5, &config);
    if local_only {
        use eq_network_game::money::Wallet;
        *world.coins = Wallet {
            purse: Some(Coins::default()),
            bank: Some(Coins::default()),
            ..Wallet::default()
        }
        .into();
    }
    // A P99 zone admission makes the validation exchange before the player
    // is admitted, which keeps the movement history closed (6.369).
    *world.validated = matches!(protocol, ServerProtocol::Project1999);
    world.player.admit(testing::player(7));
    *world.own_spawn = Some(7);
    *world.admitted.write(&super::OWNER) = Some(Instant::now());
    features
        .admit(
            &Message::Event(WorldEvent::Inventory(InventoryUpdate::Snapshot(items))),
            &mut world,
            Instant::now(),
        )
        .unwrap();
    testing::run_on(server.wire(), |out| features.admitted(&mut world, out))
        .result
        .unwrap();
    (features, world)
}

fn command(world: &World, from: i32, to: i32, quantity: MoveQuantity) -> ClientCommand {
    ClientCommand::Inventory(Stamp::now(world.session_id()).on(InventoryCommand::Move(
        InventoryMove {
            sequence: None,
            revision: world.inventory.revision(),
            from: InventorySlot(from),
            to: InventorySlot(to),
            quantity,
        },
    )))
}

/// The update and the error of an inventory action's answer.
fn acted(event: &ClientEvent) -> Option<(Option<&InventoryUpdate>, Option<&String>)> {
    match event {
        ClientEvent::World(WorldEvent::InventoryAnswer(Admitted {
            event: InventoryAnswer::Action { update, error, .. },
            ..
        })) => Some((update.as_ref(), error.as_ref())),
        _ => None,
    }
}

#[test]
fn titanium_cancel_reconciles_both_provider_give_pipelines_without_item_deduplication() {
    for protocol in [ServerProtocol::Project1999, ServerProtocol::EqEmu] {
        for accepted in [false, true] {
            for by in [0, 50, u32::MAX] {
                titanium_cancel_pipeline(protocol, accepted, by);
            }
        }
    }
}

#[test]
fn cancel_sender_policy_follows_the_client_generation_in_the_real_feature_list() {
    use super::super::exchange::{Exchange, Stage};
    use eq_network_game::exchange::{ExchangeUpdate, Partner};
    for protocol in [
        ServerProtocol::Project1999,
        ServerProtocol::EqEmu,
        ServerProtocol::Quarm,
        ServerProtocol::Takp,
    ] {
        for by in [0, 50, 99, u32::MAX] {
            let (mut features, mut world) = setup(protocol, vec![]);
            *world.exchange = Exchange {
                with: 42,
                partner: Partner::Npc,
                stage: Stage::Open,
            }
            .into();
            let outcome = testing::run_on(servers::server_type(protocol).wire(), |out| {
                hear(
                    vec![Message::Event(WorldEvent::Exchange(
                        ExchangeUpdate::Cancelled { by },
                    ))],
                    &mut features,
                    &mut world,
                    out,
                    true,
                )
            });
            outcome.result.unwrap();
            let titanium = matches!(
                protocol,
                ServerProtocol::Project1999 | ServerProtocol::EqEmu
            );
            assert_eq!(world.exchange.is_none(), titanium, "{protocol:?} {by}");
            assert_eq!(
                outcome.events.iter().any(|event| matches!(event,
                    crate::client::ClientEvent::World(WorldEvent::Exchange(
                        ExchangeUpdate::Cancelled { by: heard }
                    )) if *heard == by
                )),
                titanium,
                "{protocol:?} {by}"
            );
            assert_eq!(outcome.sent, []);
        }
    }
}

fn titanium_cancel_pipeline(protocol: ServerProtocol, accepted: bool, by: u32) {
    use eq_network_game::{exchange, world::SpawnKind};
    let server = servers::server_type(protocol);
    let wire = server.wire();
    let mut offered = testing::item(30);
    offered.rules.ground_drop_serial = NonZeroU32::new(1);
    let mut separate = offered.clone();
    separate.slot = InventorySlot(27);
    separate.rules.ground_drop_serial = NonZeroU32::new(99);
    let (mut features, mut world) = setup(protocol, vec![offered.clone(), separate.clone()]);
    world.spawns.insert(testing::spawn(42, SpawnKind::Npc));
    let outcome = testing::run_on(wire, |out| -> anyhow::Result<()> {
        apply_commands_now(
            &[ClientCommand::Trade(
                Stamp {
                    session_id: 5,
                    created: Instant::now(),
                }
                .on(TradeCommand::Offer { with_id: 42 }),
            )],
            &mut features,
            &mut world,
            out,
            true,
        )?;
        hear(
            wire.messages(
                exchange::ACKNOWLEDGE_OPCODE,
                &[7, 0, 0, 0, 42, 0, 0, 0],
                server.item_rules(),
            ),
            &mut features,
            &mut world,
            out,
            true,
        )?;
        let place = command(&world, 30, 3000, MoveQuantity::Whole);
        apply_commands_now(&[place], &mut features, &mut world, out, true)?;
        if accepted {
            apply_commands_now(
                &[ClientCommand::Trade(
                    Stamp {
                        session_id: 5,
                        created: Instant::now(),
                    }
                    .on(TradeCommand::Accept),
                )],
                &mut features,
                &mut world,
                out,
                true,
            )?;
        }
        let mut returned = offered.clone();
        returned.slot = InventorySlot(23);
        hear(
            vec![Message::Event(WorldEvent::Inventory(InventoryUpdate::Set(
                vec![returned.clone()],
            )))],
            &mut features,
            &mut world,
            out,
            true,
        )?;
        assert!(world.inventory.items().contains_key(&InventorySlot(3000)));
        let mut body = by.to_le_bytes().to_vec();
        body.extend_from_slice(&1_u32.to_le_bytes());
        hear(
            wire.messages(exchange::CANCEL_OPCODE, &body, server.item_rules()),
            &mut features,
            &mut world,
            out,
            true,
        )?;
        assert!(world.exchange.is_none());
        assert!(!world
            .inventory
            .items()
            .keys()
            .any(|slot| slot.is_in_trade()));
        assert_eq!(world.inventory.items()[&returned.slot], returned);
        assert_eq!(world.inventory.items()[&separate.slot], separate);
        Ok(())
    });
    outcome.result.unwrap();
    assert!(outcome.events.iter().any(|event| matches!(
        event,
        crate::client::ClientEvent::World(WorldEvent::Inventory(InventoryUpdate::TradeEmptied))
    )));
    assert!(outcome.events.iter().any(|event| matches!(
        event,
        crate::client::ClientEvent::World(WorldEvent::Exchange(
            exchange::ExchangeUpdate::Cancelled { by: heard }
        )) if *heard == by
    )));
    assert!(!outcome
        .sent
        .iter()
        .any(|packet| packet.opcode == exchange::CANCEL_OPCODE));
}

fn submit(
    protocol: ServerProtocol,
    features: &mut Features,
    world: &mut World,
    command: &ClientCommand,
) -> testing::Outcome<Result<bool>> {
    testing::run_on(servers::server_type(protocol).wire(), |out| {
        if let Some(reason) = features.refusal(command, world, Instant::now()) {
            actions::refuse(command, reason, out.log)?;
            Ok(true)
        } else {
            features.handle(command, world, out)
        }
    })
}

fn observe(
    protocol: ServerProtocol,
    features: &mut Features,
    world: &mut World,
    update: InventoryUpdate,
) {
    testing::run_on(servers::server_type(protocol).wire(), |out| {
        features.observe(&Message::Event(WorldEvent::Inventory(update)), world, out)
    })
    .result
    .unwrap();
}

fn stack(slot: i32, count: u32) -> InventoryItem {
    let mut item = testing::item(slot);
    item.stack_count = Some(count);
    item.rules.stack_size = 20;
    item
}

#[test]
#[allow(clippy::too_many_lines)] // Keep result, late stock and retry in one fixture.
fn p99_bandage_result_or_expiry_releases_unrelated_moves_but_keeps_stock_uncertain() {
    use eq_network_game::{abilities::Ability, bind_wound, world::PostureState};
    use std::time::Duration;

    let protocol = ServerProtocol::Project1999;
    let server = servers::server_type(protocol);
    let wire = server.wire();
    // Ended (including the refusal/interruption), released, or no answer.
    for (target, ending, stock_first) in [
        (Some(1), false),
        (Some(4), false),
        (Some(5), false),
        (Some(6), false),
        (Some(7), false),
        (Some(8), false),
        (None, false),
        (Some(1), true),
        (None, true),
    ]
    .into_iter()
    .flat_map(|(ending, stock_first)| [(7, ending, stock_first), (46, ending, stock_first)])
    {
        let mut bandage = stack(251, 2);
        bandage.rules.item_type = bind_wound::BANDAGE;
        let mut bag = testing::item(22);
        bag.bag_slots = 8;
        let (mut features, mut world) = setup(protocol, vec![bag, bandage, testing::item(24)]);
        world.spawns.insert(testing::spawn(
            46,
            eq_network_game::world::SpawnKind::Player,
        ));
        world.posture.observed(PostureState::Standing);
        testing::run_on(wire, |out| {
            hear(
                vec![Message::Event(WorldEvent::Target(Some(target)))],
                &mut features,
                &mut world,
                out,
                true,
            )
        })
        .result
        .unwrap();
        let bind = |world: &World| {
            ClientCommand::Skill(
                Stamp {
                    session_id: world.session_id(),
                    created: Instant::now(),
                }
                .on(SkillCommand::Use {
                    target: Some(world.target.state()),
                    ability: Ability::BindWound,
                    in_liquid: false,
                }),
            )
        };
        let attempt = bind(&world);
        let sent = testing::run_on(wire, |out| {
            apply_commands_now(&[attempt], &mut features, &mut world, out, true)
        });
        sent.result.unwrap();
        assert_eq!(
            sent.sent,
            [bind_wound::encode(target), testing::bandage_kneel()]
        );
        assert_eq!(world.posture.current(), Some(PostureState::Bandaging));
        assert!(world.inventory.bandage_stock_pending());
        let unrelated_move = command(&world, 24, 30, MoveQuantity::Whole);
        assert_eq!(
            submit(protocol, &mut features, &mut world, &unrelated_move).sent,
            []
        );

        let slot = InventorySlot(251);
        // Titanium DeleteItem names the actual stock slot and removes one unit.
        let mut deletion = slot.0.to_le_bytes().to_vec();
        deletion.extend([0xff; 8]);
        let retired = testing::run_on(wire, |out| {
            if stock_first {
                hear(
                    wire.messages(0x4d81, &deletion, server.item_rules()),
                    &mut features,
                    &mut world,
                    out,
                    true,
                )?;
                assert!(!world.inventory.bandage_stock_pending());
            }
            if let Some(kind) = ending {
                hear(
                    wire.messages(
                        bind_wound::OPCODE,
                        &[0, 0, 0, 0, kind, 0, 0, 0],
                        server.item_rules(),
                    ),
                    &mut features,
                    &mut world,
                    out,
                    true,
                )
            } else {
                features.tick(Instant::now() + Duration::from_secs(13), &mut world, out)?;
                settle(&mut features, &mut world, out, true)
            }
        });
        retired.result.unwrap();
        assert_eq!(world.posture.current(), Some(PostureState::Standing));
        let expired = retired.events.iter().find_map(|event| match event {
            ClientEvent::World(WorldEvent::BindWound(
                bind_wound::BindWoundUpdate::Unconfirmed { stock_uncertain },
            )) => Some(*stock_uncertain),
            _ => None,
        });
        assert_eq!(expired, ending.is_none().then_some(!stock_first));
        assert!(!world.inventory.bandage_stock_pending());
        assert!(!world.inventory.predicted());
        // A result leaves the button's own wait. An expiry keeps the old
        // result owner even after its stock is known.
        let waiting = if ending.is_none() {
            "No answer from the server about that bandage yet. Try again in a moment"
        } else {
            "You are bandaging already"
        };
        let waits = |attempt: &testing::Outcome<Result<bool>>| {
            attempt.sent.is_empty()
                && attempt.events.iter().any(|event| {
                    matches!(
                        event,
                        ClientEvent::World(WorldEvent::AbilityAnswer(Admitted { event: AbilityAnswer::Refused { reason, .. }, .. }))
                            if reason == waiting
                    )
                })
        };
        if stock_first {
            assert!(world.inventory.custody_known(slot));
            assert_eq!(world.inventory.items()[&slot].stack_count, Some(1));
            let retry = bind(&world);
            assert!(waits(&submit(protocol, &mut features, &mut world, &retry)));
            continue;
        }
        assert!(!world.inventory.custody_known(slot));
        assert!(world.inventory.custody_known(InventorySlot(24)));
        assert_eq!(world.inventory.items()[&slot].stack_count, Some(2));

        let retry = bind(&world);
        let attempt = submit(protocol, &mut features, &mut world, &retry);
        assert_eq!(attempt.sent, []);
        assert!(attempt.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::AbilityAnswer(Admitted { event: AbilityAnswer::Refused { reason, .. }, .. }))
                if reason == if ending.is_none() { waiting } else { "Bandage stock is not current" }
        )));
        for from in [22, 251] {
            let affected = command(&world, from, 30, MoveQuantity::Whole);
            assert_eq!(
                submit(protocol, &mut features, &mut world, &affected).sent,
                []
            );
        }
        let unrelated_move = command(&world, 24, 30, MoveQuantity::Whole);
        assert_eq!(
            submit(protocol, &mut features, &mut world, &unrelated_move)
                .sent
                .len(),
            1
        );
        let unrelated = InventoryUpdate::Set(vec![testing::item(23)]);
        observe(protocol, &mut features, &mut world, unrelated);
        assert!(!world.inventory.custody_known(slot));

        let receipt = testing::run_on(wire, |out| {
            let messages = match ending {
                // Replacing the covered bag contents can establish unchanged
                // stock just as a later decrease can establish consumption.
                Some(7) => vec![Message::Event(WorldEvent::Inventory(InventoryUpdate::Set(
                    [InventorySlot(22), slot]
                        .into_iter()
                        .map(|key| world.inventory.items()[&key].clone())
                        .collect(),
                )))],
                Some(8) => vec![Message::Event(WorldEvent::Inventory(
                    InventoryUpdate::Snapshot(world.inventory.items().values().cloned().collect()),
                ))],
                _ => wire.messages(0x4d81, &deletion, server.item_rules()),
            };
            hear(messages, &mut features, &mut world, out, true)?;
            features.tick(Instant::now() + Duration::from_secs(15), &mut world, out)?;
            settle(&mut features, &mut world, out, true)
        });
        receipt.result.unwrap();
        assert!(world.inventory.custody_known(slot));
        let count = if matches!(ending, Some(7 | 8)) { 2 } else { 1 };
        assert_eq!(world.inventory.items()[&slot].stack_count, Some(count));
        let retry = bind(&world);
        assert!(waits(&submit(protocol, &mut features, &mut world, &retry)));
    }
}

#[test]
fn p99_one_bandage_decrease_settles_every_carried_stack() {
    use eq_network_game::{abilities::Ability, bind_wound, world::PostureState};

    let protocol = ServerProtocol::Project1999;
    let server = servers::server_type(protocol);
    let wire = server.wire();
    let mut bagged = stack(251, 2);
    bagged.rules.item_type = bind_wound::BANDAGE;
    let mut loose = stack(14, 3);
    loose.rules.item_type = bind_wound::BANDAGE;
    let mut bag = testing::item(22);
    bag.bag_slots = 8;
    let (mut features, mut world) = setup(protocol, vec![bag, bagged, loose, testing::item(24)]);
    world.posture.observed(PostureState::Standing);
    testing::run_on(wire, |out| {
        hear(
            vec![Message::Event(WorldEvent::Target(Some(7)))],
            &mut features,
            &mut world,
            out,
            true,
        )
    })
    .result
    .unwrap();
    let attempt = ClientCommand::Skill(
        Stamp {
            session_id: world.session_id(),
            created: Instant::now(),
        }
        .on(SkillCommand::Use {
            target: Some(world.target.state()),
            ability: Ability::BindWound,
            in_liquid: false,
        }),
    );
    let sent = testing::run_on(wire, |out| {
        apply_commands_now(&[attempt], &mut features, &mut world, out, true)
    });
    sent.result.unwrap();
    assert_eq!(sent.sent, [bind_wound::encode(7), testing::bandage_kneel()]);
    assert_eq!(world.posture.current(), Some(PostureState::Bandaging));
    assert!(world.inventory.bandage_stock_pending());

    let mut deletion = 14_i32.to_le_bytes().to_vec();
    deletion.extend([0xff; 8]);
    testing::run_on(wire, |out| {
        hear(
            wire.messages(0x4d81, &deletion, server.item_rules()),
            &mut features,
            &mut world,
            out,
            true,
        )?;
        hear(
            wire.messages(
                bind_wound::OPCODE,
                &[0, 0, 0, 0, 1, 0, 0, 0],
                server.item_rules(),
            ),
            &mut features,
            &mut world,
            out,
            true,
        )
    })
    .result
    .unwrap();
    assert!(!world.inventory.bandage_stock_pending());
    assert!(!world.inventory.bandage_placement_unconfirmed());
    for slot in [InventorySlot(251), InventorySlot(14)] {
        assert!(world.inventory.custody_known(slot), "{slot:?}");
    }
    assert_eq!(
        world.inventory.items()[&InventorySlot(251)].stack_count,
        Some(2)
    );
    assert_eq!(
        world.inventory.items()[&InventorySlot(14)].stack_count,
        Some(2)
    );
    let unrelated_move = command(&world, 24, 30, MoveQuantity::Whole);
    assert_eq!(
        submit(protocol, &mut features, &mut world, &unrelated_move)
            .sent
            .len(),
        1
    );
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "compare alternate inventory replies in one admission"
)]
fn p99_can_open_a_forge_after_received_custody_resolves_an_npc_give() {
    use eq_network_game::{exchange, objects::GroundObject, world::SpawnKind};
    use std::time::Duration;

    let protocol = ServerProtocol::Project1999;
    let server = servers::server_type(protocol);
    let wire = server.wire();
    let mut item = testing::item(30);
    item.rules.ground_drop_serial = Some(NonZeroU32::MIN);
    let (mut features, mut world) = setup(protocol, vec![item.clone()]);
    world.spawns.insert(testing::spawn(42, SpawnKind::Npc));
    let outcome = testing::run_on(wire, |out| -> Result<()> {
        hear(
            vec![Message::Event(WorldEvent::Objects(ObjectUpdate::Spawn(
                GroundObject {
                    drop_id: 71,
                    model: "FORGE_ACTORDEF".into(),
                    position: eq_network_game::world::Position::default(),
                    object_type: 0,
                },
            )))],
            &mut features,
            &mut world,
            out,
            true,
        )?;
        apply_commands_now(
            &[ClientCommand::Trade(
                Stamp {
                    session_id: 5,
                    created: Instant::now(),
                }
                .on(TradeCommand::Offer { with_id: 42 }),
            )],
            &mut features,
            &mut world,
            out,
            true,
        )?;
        hear(
            wire.messages(
                exchange::ACKNOWLEDGE_OPCODE,
                &[7, 0, 0, 0, 42, 0, 0, 0],
                server.item_rules(),
            ),
            &mut features,
            &mut world,
            out,
            true,
        )?;
        let place = command(&world, 30, 3000, MoveQuantity::Whole);
        apply_commands_now(&[place], &mut features, &mut world, out, true)?;
        apply_commands_now(
            &[ClientCommand::Trade(
                Stamp {
                    session_id: 5,
                    created: Instant::now(),
                }
                .on(TradeCommand::Accept),
            )],
            &mut features,
            &mut world,
            out,
            true,
        )?;
        hear(
            wire.messages(exchange::FINISH_OPCODE, &[], server.item_rules()),
            &mut features,
            &mut world,
            out,
            true,
        )?;
        features.tick(Instant::now() + Duration::from_secs(3), &mut world, out)?;
        settle(&mut features, &mut world, out, true)?;
        let open = || {
            ClientCommand::Container(
                Stamp {
                    session_id: 5,
                    created: Instant::now(),
                }
                .on(ContainerCommand::Open { drop_id: 71 }),
            )
        };
        apply_commands_now(&[open()], &mut features, &mut world, out, true)?;
        assert!(!world.inventory.custody_known(InventorySlot::CURSOR));
        assert!(!world.container.expects(71));

        item.slot = InventorySlot(24);
        hear(
            vec![Message::Event(WorldEvent::Inventory(InventoryUpdate::Set(
                vec![item],
            )))],
            &mut features,
            &mut world,
            out,
            true,
        )?;
        apply_commands_now(&[open()], &mut features, &mut world, out, true)?;
        assert!(world.inventory.custody_known(InventorySlot::CURSOR));
        assert!(world.container.expects(71));
        Ok(())
    });
    outcome.result.unwrap();
    assert_eq!(
        outcome
            .sent
            .iter()
            .map(|packet| packet.opcode)
            .collect::<Vec<_>>(),
        [
            exchange::REQUEST_OPCODE,
            0x420f,
            exchange::ACCEPT_OPCODE,
            0x3bc2
        ]
    );
}

fn open_p99_forge_with_current_cursor(features: &mut Features, world: &mut World) {
    use eq_network_game::objects::{ContainerView, GroundObject};

    let protocol = ServerProtocol::Project1999;
    let server = servers::server_type(protocol);
    let object = ObjectUpdate::Spawn(GroundObject {
        drop_id: 71,
        model: "FORGE_ACTORDEF".into(),
        position: eq_network_game::world::Position::default(),
        object_type: 0,
    });
    let reply = ObjectUpdate::Container(ContainerView {
        player_id: 7,
        drop_id: 71,
        open: true,
        object_type: 17,
        icon: 1,
        name: "Forge".into(),
    });
    testing::run_on(server.wire(), |out| {
        hear(
            vec![Message::Event(WorldEvent::Objects(object))],
            features,
            world,
            out,
            true,
        )
    })
    .result
    .unwrap();
    let open = || {
        ClientCommand::Container(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(ContainerCommand::Open { drop_id: 71 }),
        )
    };
    let stash = command(world, 30, 23, MoveQuantity::Whole);
    let moved = submit(protocol, features, world, &stash);
    assert!(moved.result.unwrap());
    assert_eq!(moved.sent.len(), 1);
    let denied = submit(protocol, features, world, &open());
    assert!(denied.result.unwrap());
    assert_eq!(denied.sent, []);
    testing::run_on(server.wire(), |out| {
        features.tick(
            Instant::now() + std::time::Duration::from_secs(3),
            world,
            out,
        )?;
        settle(features, world, out, true)
    })
    .result
    .unwrap();
    assert!(!world.inventory.predicted());
    assert!(!world.inventory.custody_known(InventorySlot::CURSOR));
    assert!(world.inventory.projected_cursor_empty());
    let opened = submit(protocol, features, world, &open());
    assert!(opened.result.unwrap());
    assert_eq!(opened.sent.len(), 1);
    testing::run_on(server.wire(), |out| {
        hear(
            vec![Message::Event(WorldEvent::Objects(reply))],
            features,
            world,
            out,
            true,
        )
    })
    .result
    .unwrap();
    assert!(world.container.is_open());
}

#[test]
fn p99_station_moves_whole_stacks_fills_matching_stacks_and_swaps_items() {
    let protocol = ServerProtocol::Project1999;
    let (mut features, mut world) = setup(protocol, vec![stack(30, 1)]);
    open_p99_forge_with_current_cursor(&mut features, &mut world);
    let cursor = InventorySlot::CURSOR;
    let station = InventorySlot(4009);
    let place = |world: &mut World, features: &mut Features, quantity| {
        let movement = command(world, cursor.0, station.0, quantity);
        submit(protocol, features, world, &movement).sent
    };
    for (slot, count) in [(30, 18), (4009, 4)] {
        observe(
            protocol,
            &mut features,
            &mut world,
            InventoryUpdate::Set(vec![stack(slot, count)]),
        );
    }
    let quantity = |n| MoveQuantity::Count(NonZeroU32::new(n).unwrap());
    assert_eq!(place(&mut world, &mut features, quantity(1)), []);
    assert_eq!(place(&mut world, &mut features, quantity(16)).len(), 1);
    assert_eq!(world.inventory.items()[&station].stack_count, Some(20));
    assert_eq!(world.inventory.items()[&cursor].stack_count, Some(2));
    assert!(world.inventory.station_moves_unconfirmed());
    assert_eq!(place(&mut world, &mut features, quantity(1)), []);
    let mut other = testing::item(30);
    other.details.id = 101;
    observe(
        protocol,
        &mut features,
        &mut world,
        InventoryUpdate::Set(vec![other]),
    );
    assert_eq!(
        place(&mut world, &mut features, MoveQuantity::Whole).len(),
        1
    );
    assert_eq!(world.inventory.items()[&station].details.id, 101);
    assert_eq!(world.inventory.items()[&cursor].stack_count, Some(20));
    let empty = command(&world, cursor.0, 4001, MoveQuantity::Whole);
    assert_eq!(
        submit(protocol, &mut features, &mut world, &empty)
            .sent
            .len(),
        1
    );
    assert_eq!(
        world.inventory.items()[&InventorySlot(4001)].stack_count,
        Some(20)
    );
    let withdraw = command(&world, 4001, cursor.0, MoveQuantity::Whole);
    assert_eq!(
        submit(protocol, &mut features, &mut world, &withdraw)
            .sent
            .len(),
        1
    );
    assert_eq!(world.inventory.items()[&cursor].stack_count, Some(20));
}

#[test]
#[allow(clippy::too_many_lines)] // Exercise one ordered forge close and reopen.
fn p99_forge_moves_use_the_ordered_visible_cursor_without_confirming_custody() {
    use eq_network_game::money::Wallet;

    let protocol = ServerProtocol::Project1999;
    let (mut features, mut world) = setup(protocol, vec![stack(30, 1)]);
    open_p99_forge_with_current_cursor(&mut features, &mut world);
    let place = |world: &World, quantity| command(world, 30, 4000, quantity);
    let count_one = MoveQuantity::Count(NonZeroU32::new(1).unwrap());
    for (count, quantity) in [(2, count_one), (1, count_one)] {
        observe(
            protocol,
            &mut features,
            &mut world,
            InventoryUpdate::Set(vec![stack(30, count)]),
        );
        let placement = place(&world, quantity);
        let denied = submit(protocol, &mut features, &mut world, &placement);
        assert!(denied.result.unwrap());
        assert_eq!(denied.sent, []);
        assert!(!world.inventory.items().contains_key(&InventorySlot(4000)));
    }
    let placement = place(&world, MoveQuantity::Whole);
    let placed = submit(protocol, &mut features, &mut world, &placement);
    assert!(placed.result.unwrap());
    assert_eq!(placed.sent.len(), 1);
    assert!(world.inventory.station_moves_unconfirmed());

    let withdraw = |world: &World| command(world, 4000, 30, MoveQuantity::Whole);
    let mut arrival = testing::item(30);
    arrival.details.id = 43;
    observe(
        protocol,
        &mut features,
        &mut world,
        InventoryUpdate::Cursor(vec![arrival]),
    );
    let withdrawal = withdraw(&world);
    let denied = submit(protocol, &mut features, &mut world, &withdrawal);
    assert!(denied.result.unwrap());
    assert_eq!(denied.sent, []);
    assert!(!world.inventory.custody_known(InventorySlot::CURSOR));
    let stash = command(&world, 30, 24, MoveQuantity::Whole);
    assert_eq!(
        submit(protocol, &mut features, &mut world, &stash)
            .sent
            .len(),
        1
    );
    assert!(world.inventory.projected_cursor_empty());
    *world.coins = Wallet {
        cursor: Coins {
            copper: 1,
            ..Coins::default()
        },
        ..Wallet::default()
    }
    .into();
    let withdrawal = withdraw(&world);
    let denied = submit(protocol, &mut features, &mut world, &withdrawal);
    assert!(denied.result.unwrap());
    assert_eq!(denied.sent, []);
    *world.coins = Wallet::default().into();
    // A forge withdrawal goes whole to the empty cursor, never into a pack slot.
    let elsewhere = command(&world, 4000, 22, MoveQuantity::Whole);
    let denied = submit(protocol, &mut features, &mut world, &elsewhere);
    assert!(denied.result.unwrap());
    assert_eq!(denied.sent, []);
    let withdrawal = withdraw(&world);
    let withdrawn = submit(protocol, &mut features, &mut world, &withdrawal);
    assert!(withdrawn.result.unwrap());
    assert_eq!(withdrawn.sent.len(), 1);
    let stash = command(&world, 30, 25, MoveQuantity::Whole);
    assert_eq!(
        submit(protocol, &mut features, &mut world, &stash)
            .sent
            .len(),
        1
    );
    let close = ClientCommand::Container(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(ContainerCommand::Close { drop_id: 71 }),
    );
    assert_eq!(
        submit(protocol, &mut features, &mut world, &close)
            .sent
            .len(),
        1
    );
    let server = servers::server_type(protocol);
    let wire = server.wire();
    testing::run_on(wire, |out| {
        hear(
            wire.messages(0x21ed, &[1, 0, 0, 0, 0, 0, 0, 0], server.item_rules()),
            &mut features,
            &mut world,
            out,
            true,
        )?;
        // The clear starts its own refusal window for what the close returns.
        for seconds in [3, 6] {
            features.tick(
                Instant::now() + std::time::Duration::from_secs(seconds),
                &mut world,
                out,
            )?;
        }
        settle(&mut features, &mut world, out, true)
    })
    .result
    .unwrap();
    let open = ClientCommand::Container(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(ContainerCommand::Open { drop_id: 71 }),
    );
    assert_eq!(
        submit(protocol, &mut features, &mut world, &open)
            .sent
            .len(),
        1
    );
    assert!(!world.inventory.custody_known(InventorySlot::CURSOR));
}

#[test]
fn an_equip_invalidates_a_liquid_sample_at_the_same_position() {
    use crate::client::ClientConfig;
    use eq_network_game::{
        hazards::{LiquidHazard, LiquidObservation},
        inventory::titanium_move,
        items::{EquipmentRules, ItemBonuses},
    };

    let mut config = ClientConfig::new("Example", "Fixture", "Local", "Tester");
    config.local_only = true;
    config.protocol = ServerProtocol::EqEmu;
    let mut world = World::for_zone(5, &config);
    let setup = servers::Setup::new("Tester", config.auto_eat);
    let mut features = Features::from_setup(servers::server_type(config.protocol), &setup);
    let mut player = testing::player(7);
    player.class = Some(1);
    player.race = 1;
    player.level = 60;
    let position = player.position;
    *world.own_spawn = Some(7);
    world.body.own(7);
    world.body.place(position);
    world.player.admit(player.clone());
    *world.admitted.write(&super::OWNER) = Some(Instant::now());

    let cursor = InventorySlot::CURSOR;
    let worn = InventorySlot(17);
    let mut item = testing::item(cursor.0);
    item.details.equipment = Some(EquipmentRules::default());
    item.details.bonuses = Some(ItemBonuses {
        fire_resistance: Some(15),
        ..ItemBonuses::default()
    });
    item.details.slots = 1 << 17;
    item.details.classes = 1;
    item.details.races = 1;

    let output = testing::run(|out| -> Result<()> {
        out.log.send(ClientEvent::World(WorldEvent::Entered {
            capabilities: features.capabilities(),
            choices: Vec::new(),
            session_id: 5,
            zone: "example".to_owned(),
            player: Box::new(player),
            far_clip: None,
            server: eq_network_game::server_rules::Server::EqEmu,
            zone_id: 0,
        }))?;
        hear(
            vec![Message::Event(WorldEvent::Inventory(
                InventoryUpdate::Snapshot(vec![item]),
            ))],
            &mut features,
            &mut world,
            out,
            true,
        )?;
        let old_heat = ClientCommand::Hazard(Stamp::now(5).on(HazardCommand::Liquid {
            hazard: LiquidHazard::Lava,
            amount: 19,
            observation: LiquidObservation {
                revision: 1,
                position,
                sampled_at: Instant::now(),
            },
        }));
        let equip = command(&world, cursor.0, worn.0, MoveQuantity::Whole);
        assert!(
            apply_commands_now(&[equip, old_heat], &mut features, &mut world, out, true)?.is_none()
        );
        Ok(())
    });
    output.result.unwrap();
    assert_eq!(
        output.sent,
        [titanium_move(cursor, worn, MoveQuantity::Whole).unwrap()]
    );
    assert_eq!(output.unreliable, []);
    assert!(world.inventory.items().contains_key(&worn));
    assert!(world.inventory.equipment_stats_uncertain());
    assert_eq!(world.player_at(), Some((7, position)));
    assert!(output.events.windows(4).any(|events| matches!(
        events,
        [
            ClientEvent::World(WorldEvent::InventoryAnswer(Admitted { session_id: 5, event: InventoryAnswer::Action { update: Some(InventoryUpdate::Prediction(_)), error: None, .. } })),
            ClientEvent::World(WorldEvent::HazardAnswer(Admitted { session_id: 5, event: HazardAnswer::LiquidRevision { revision: 2 } })),
            ClientEvent::Diagnostic(sent),
            ClientEvent::Diagnostic(line),
        ] if sent.starts_with("Item move sent from=30 to=17 ") && line.contains("The liquid observation is no longer current")
    )));
}

#[test]
fn explicit_destroy_is_single_submission_through_p99_and_eqemu_inventory_owner() {
    for protocol in [ServerProtocol::Project1999, ServerProtocol::EqEmu] {
        let cursor = stack(30, 7);
        let (mut features, mut world) = setup(protocol, vec![cursor.clone()]);
        let request = ClientCommand::Inventory(Stamp::now(world.session_id()).on(
            InventoryCommand::Destroy(Box::new(eq_network_game::inventory::InventoryDestroy {
                revision: world.inventory.revision(),
                item: cursor,
            })),
        ));
        let output = submit(protocol, &mut features, &mut world, &request);
        assert!(output.result.unwrap());
        assert_eq!(
            output.sent,
            [eq_network_game::inventory::titanium_destroy()]
        );
        assert!(output.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::InventoryAnswer(Admitted {
                event: InventoryAnswer::Action {
                    update: Some(InventoryUpdate::DestroyCursor),
                    error: None,
                    ..
                },
                ..
            }))
        )));
        assert!(world.inventory.predicted());
        assert!(!world.inventory.items().contains_key(&InventorySlot::CURSOR));
        let duplicate = submit(protocol, &mut features, &mut world, &request);
        duplicate.result.unwrap();
        assert_eq!(duplicate.sent, []);
        assert!(duplicate.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::InventoryAnswer(Admitted {
                event: InventoryAnswer::Action {
                    update: None,
                    error: Some(_),
                    ..
                },
                ..
            }))
        )));
        // Inside the refusal window the destroy is still a prediction.
        let wire = servers::server_type(protocol).wire();
        testing::run_on(wire, |out| {
            features.tick(Instant::now() + Duration::from_secs(1), &mut world, out)
        })
        .result
        .unwrap();
        assert!(world.inventory.predicted());
        // `EQEmu` deletes the item without a record: the window's silence
        // settles the destroy, and the next item on the cursor can go too.
        let after = Instant::now() + Duration::from_secs(30);
        testing::run_on(wire, |out| features.tick(after, &mut world, out))
            .result
            .unwrap();
        assert!(!world.inventory.predicted());
        let next = stack(30, 3);
        observe(
            protocol,
            &mut features,
            &mut world,
            InventoryUpdate::Cursor(vec![next.clone()]),
        );
        let second = ClientCommand::Inventory(Stamp::now(world.session_id()).on(
            InventoryCommand::Destroy(Box::new(eq_network_game::inventory::InventoryDestroy {
                revision: world.inventory.revision(),
                item: next,
            })),
        ));
        let output = submit(protocol, &mut features, &mut world, &second);
        assert!(output.result.unwrap());
        assert_eq!(
            output.sent,
            [eq_network_game::inventory::titanium_destroy()],
            "{protocol:?}"
        );
        // A received removal also ends it.
        observe(
            protocol,
            &mut features,
            &mut world,
            InventoryUpdate::Remove(InventorySlot::CURSOR),
        );
        assert!(!world.inventory.predicted());
    }
}

#[test]
#[allow(clippy::too_many_lines)] // Keep the ordered drop settlement in one fixture.
fn ordinary_drop_projects_once_and_allows_another_item_without_readmission() {
    use eq_network_game::{
        command::EncodedCommand,
        inventory::{titanium_ground_drop, InventoryDrop},
        objects::{GroundObject, ObjectUpdate},
        world::Position,
    };

    let protocol = ServerProtocol::EqEmu;
    let mut cursor = stack(30, 7);
    cursor.rules.ground_drop_serial = NonZeroU32::new(17);
    let (mut features, mut world) = setup_on(protocol, vec![cursor.clone()], true);
    let request = |world: &World, own_id| {
        ClientCommand::Inventory(Stamp::now(world.session_id()).on(InventoryCommand::Drop(
            Box::new(InventoryDrop {
                own_id,
                revision: world.inventory.revision(),
                item: cursor.clone(),
            }),
        )))
    };
    let wrong_actor = request(&world, 8);
    let refused = submit(protocol, &mut features, &mut world, &wrong_actor);
    assert!(refused.result.unwrap() && refused.sent.is_empty());
    assert!(!world.inventory.ground_drop_projected());

    let drop = request(&world, 7);
    let known = std::mem::take(&mut *world.coins);
    for (purse, bank) in [(None, known.bank), (known.purse, None)] {
        *world.coins = eq_network_game::money::Wallet {
            purse,
            bank,
            ..Default::default()
        }
        .into();
        let unweighed = submit(protocol, &mut features, &mut world, &drop);
        assert!(unweighed.result.unwrap() && unweighed.sent.is_empty());
        assert!(unweighed.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::InventoryAnswer(Admitted { event: InventoryAnswer::Action { error: Some(reason), .. }, .. }))
                if reason == "A cursor drop needs current carried coin information"
        )));
        assert!(!world.inventory.ground_drop_projected());
    }
    *world.coins = known;

    let output = submit(protocol, &mut features, &mut world, &drop);
    assert!(output.result.unwrap());
    assert_eq!(output.sent, [titanium_ground_drop()]);
    assert_eq!(output.unreliable, Vec::<EncodedCommand>::new());
    assert!(world.inventory.ground_drop_projected());
    assert!(!world.inventory.items().contains_key(&InventorySlot::CURSOR));
    let repeat = submit(protocol, &mut features, &mut world, &drop);
    assert!(repeat.result.unwrap() && repeat.sent.is_empty());
    let object = Message::Event(WorldEvent::Objects(ObjectUpdate::Spawn(GroundObject {
        drop_id: 41,
        model: "IT63_ACTORDEF".into(),
        position: Position::default(),
        object_type: 0,
    })));
    testing::run_on(servers::server_type(protocol).wire(), |out| {
        features.observe(&object, &mut world, out)
    })
    .result
    .unwrap();
    assert!(world.inventory.ground_drop_projected());
    assert!(!world.inventory.items().contains_key(&InventorySlot::CURSOR));

    let mut arrival = cursor.clone();
    arrival.rules.ground_drop_serial = NonZeroU32::new(18);
    arrival.slot = InventorySlot(22);
    observe(
        protocol,
        &mut features,
        &mut world,
        InventoryUpdate::Set(vec![arrival.clone()]),
    );
    let move_to_cursor = command(&world, 22, 30, MoveQuantity::Whole);
    let moved = submit(protocol, &mut features, &mut world, &move_to_cursor);
    assert!(moved.result.unwrap());
    assert_eq!(moved.sent.len(), 1);
    let after = Instant::now() + Duration::from_secs(30);
    testing::run_on(servers::server_type(protocol).wire(), |out| {
        features.tick(after, &mut world, out)
    })
    .result
    .unwrap();
    assert!(!world.inventory.predicted());
    arrival.slot = InventorySlot::CURSOR;
    let second = ClientCommand::Inventory(Stamp::now(world.session_id()).on(
        InventoryCommand::Drop(Box::new(InventoryDrop {
            own_id: 7,
            revision: world.inventory.revision(),
            item: arrival,
        })),
    ));
    let output = submit(protocol, &mut features, &mut world, &second);
    assert!(output.result.unwrap());
    assert_eq!(output.sent, [titanium_ground_drop()]);
    assert!(world.inventory.ground_drop_projected() && !world.inventory.stale());
    assert!(!world.inventory.items().contains_key(&InventorySlot::CURSOR));

    let pickup = ClientCommand::Item(
        Stamp {
            session_id: world.session_id(),
            created: Instant::now(),
        }
        .on(ItemCommand::PickUp { drop_id: 41 }),
    );
    let normal = submit(protocol, &mut features, &mut world, &pickup);
    assert!(normal.result.unwrap());
    assert_eq!(normal.sent.len(), 1);
    assert_eq!(normal.sent[0].opcode, 0x3bc2);
    assert!(!world.inventory.items().contains_key(&InventorySlot::CURSOR));
}

/// Drops the cursor item, which goes out.
fn drop_cursor(features: &mut Features, world: &mut World) {
    let item = world.inventory.items()[&InventorySlot::CURSOR].clone();
    let drop = ClientCommand::Inventory(Stamp::now(world.session_id()).on(InventoryCommand::Drop(
        Box::new(eq_network_game::inventory::InventoryDrop {
            own_id: 7,
            revision: world.inventory.revision(),
            item,
        }),
    )));
    let output = submit(ServerProtocol::EqEmu, features, world, &drop);
    assert!(output.result.unwrap() && output.sent.len() == 1);
}

/// No landing told.
const NONE: [u32; 0] = [];

/// The serials the host is told have landed when an object of this model and
/// type appears `away` from `stood`, and far below it.
fn landed(
    features: &mut Features,
    world: &mut World,
    (model, object_type): (&str, u32),
    stood: eq_network_game::world::Position,
    away: f32,
) -> Vec<u32> {
    use eq_network_game::objects::{GroundObject, ObjectUpdate};

    let object = Message::Event(WorldEvent::Objects(ObjectUpdate::Spawn(GroundObject {
        drop_id: 41,
        model: model.into(),
        position: eq_network_game::world::Position {
            x: stood.x + away,
            z: stood.z - 30.0,
            ..stood
        },
        object_type,
    })));
    let wire = servers::server_type(ServerProtocol::EqEmu).wire();
    let output = testing::run_on(wire, |out| features.observe(&object, world, out));
    output.result.unwrap();
    output
        .events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::World(WorldEvent::Inventory(InventoryUpdate::GroundDropLanded(
                instances,
            ))) => Some(instances.iter().map(|(_, serial)| serial.get())),
            _ => None,
        })
        .flatten()
        .collect()
}

/// A cursor item of model 63 with this serial and weight.
fn droppable(serial: u32, weight_tenths: u32) -> InventoryItem {
    let mut item = stack(30, 1);
    item.rules.ground_drop_serial = NonZeroU32::new(serial);
    item.details.weight_tenths = weight_tenths;
    item.details.base_held_model = std::num::NonZeroU16::new(63);
    item
}

fn drop_weight(world: &World) -> u64 {
    world
        .inventory
        .carried_weight_tenths(eq_network_game::GameDialect::Titanium, 0)
        .unwrap()
}

/// The server answers a drop only by placing the item in the zone, so its
/// weight and that of what it holds leave the player then: not in silence, and
/// not for another item or the same one lying elsewhere.
#[test]
fn a_dropped_item_weighs_on_the_player_until_it_lands_beside_them() {
    let protocol = ServerProtocol::EqEmu;
    let mut bag = droppable(17, 350);
    bag.stack_count = None;
    bag.bag_slots = 4;
    let mut held = droppable(18, 50);
    held.slot = InventorySlot(331);
    let (mut features, mut world) = setup_on(protocol, vec![bag, held], true);
    let (_, stood) = world.player_at().unwrap();
    drop_cursor(&mut features, &mut world);
    let after = Instant::now() + Duration::from_secs(30);
    testing::run_on(servers::server_type(protocol).wire(), |out| {
        features.tick(after, &mut world, out)
    })
    .result
    .unwrap();
    assert_eq!(drop_weight(&world), 400);
    for (object, away) in [
        (("IT64_ACTORDEF", 0), 0.0),
        (("IT63_ACTORDEF", 0), 60.0),
        (("IT63_ACTORDEF", 17), 0.0),
    ] {
        assert_eq!(landed(&mut features, &mut world, object, stood, away), NONE);
        assert_eq!(drop_weight(&world), 400);
    }
    let own = landed(&mut features, &mut world, ("it63", 0), stood, 12.0);
    assert_eq!(own, [17, 18]);
    assert_eq!(drop_weight(&world), 0);
    assert!(!world.inventory.ground_drop_projected());
    // Another of its kind there is somebody else's.
    let other = landed(&mut features, &mut world, ("IT63", 0), stood, 0.0);
    assert_eq!(other, NONE);
}

/// A drop whose landing was never matched takes no later object that belongs
/// to another drop, and is forgotten with the weight it could release.
#[test]
fn a_drop_never_seen_to_land_claims_no_later_object() {
    const OBJECT: (&str, u32) = ("IT63_ACTORDEF", 0);
    let protocol = ServerProtocol::EqEmu;
    let hold = |features: &mut Features, world: &mut World, update| {
        observe(protocol, features, world, update);
    };
    let (mut features, mut world) = setup_on(protocol, vec![droppable(17, 100)], true);
    let (_, stood) = world.player_at().unwrap();
    drop_cursor(&mut features, &mut world);
    assert_eq!(landed(&mut features, &mut world, OBJECT, stood, 60.0), NONE);

    let next = InventoryUpdate::Set(vec![droppable(18, 200)]);
    hold(&mut features, &mut world, next);
    let on = eq_network_game::world::Position {
        x: stood.x + 10.0,
        ..stood
    };
    world.correct_own(on, Instant::now()).unwrap();
    drop_cursor(&mut features, &mut world);
    assert_eq!(drop_weight(&world), 300);
    let second = landed(&mut features, &mut world, OBJECT, stood, 11.0);
    assert_eq!(second, [18]);
    assert_eq!(drop_weight(&world), 100);

    // A fresh inventory, and then the next admission.
    let fresh = InventoryUpdate::Snapshot(vec![droppable(19, 100)]);
    hold(&mut features, &mut world, fresh);
    assert_eq!(landed(&mut features, &mut world, OBJECT, stood, 0.0), NONE);
    drop_cursor(&mut features, &mut world);
    let inventory = InventoryUpdate::Snapshot(Vec::new());
    features
        .admit(
            &Message::Event(WorldEvent::Inventory(inventory)),
            &mut world,
            Instant::now(),
        )
        .unwrap();
    testing::run_on(servers::server_type(protocol).wire(), |out| {
        features.admitted(&mut world, out)
    })
    .result
    .unwrap();
    assert_eq!(landed(&mut features, &mut world, OBJECT, stood, 10.0), NONE);
}

#[test]
fn p99_ground_drop_requires_a_verified_instance_and_known_coins() {
    use eq_network_game::{
        inventory::{titanium_ground_drop, InventoryDrop},
        money::Wallet,
    };

    let protocol = ServerProtocol::Project1999;
    for serial in [None, NonZeroU32::new(17)] {
        let mut cursor = stack(30, 1);
        cursor.rules.ground_drop_serial = serial;
        let (mut features, mut world) = setup(protocol, vec![cursor.clone()]);
        assert!(features
            .capabilities()
            .contains(&Capability::GroundDropping));
        let drop = ClientCommand::Inventory(Stamp::now(world.session_id()).on(
            InventoryCommand::Drop(Box::new(InventoryDrop {
                own_id: 7,
                revision: world.inventory.revision(),
                item: cursor,
            })),
        ));
        let before = world.inventory.clone();
        let unknown = submit(protocol, &mut features, &mut world, &drop);
        assert!(unknown.result.unwrap() && unknown.sent.is_empty());
        assert_eq!(&**world.inventory, &before);
        *world.coins = Wallet {
            purse: Some(Coins::default()),
            bank: Some(Coins::default()),
            ..Wallet::default()
        }
        .into();
        let output = submit(protocol, &mut features, &mut world, &drop);
        assert!(output.result.unwrap());
        assert_eq!(output.unreliable, []);
        if serial.is_some() {
            assert_eq!(output.sent, [titanium_ground_drop()]);
            assert!(world.inventory.ground_drop_projected());
            assert!(!world.inventory.items().contains_key(&InventorySlot::CURSOR));
            let repeated = submit(protocol, &mut features, &mut world, &drop);
            assert!(repeated.result.unwrap() && repeated.sent.is_empty());
        } else {
            assert_eq!(output.sent, []);
            assert_eq!(&**world.inventory, &before);
        }
    }
}

#[test]
fn dropping_with_a_queue_sends_one_drop_and_only_promotes_the_next_item() {
    use eq_network_game::inventory::{titanium_ground_drop, InventoryDrop};

    for protocol in [ServerProtocol::EqEmu, ServerProtocol::Project1999] {
        let first = droppable(17, 15);
        let next = droppable(18, 25);
        let last = droppable(19, 35);
        let (mut features, mut world) = setup_on(protocol, vec![first.clone()], true);
        for item in [&next, &last] {
            observe(
                protocol,
                &mut features,
                &mut world,
                InventoryUpdate::Cursor(vec![item.clone()]),
            );
        }
        let drop = ClientCommand::Inventory(Stamp::now(world.session_id()).on(
            InventoryCommand::Drop(Box::new(InventoryDrop {
                own_id: 7,
                revision: world.inventory.revision(),
                item: first,
            })),
        ));
        let output = submit(protocol, &mut features, &mut world, &drop);
        assert!(output.result.unwrap());
        assert_eq!(output.sent, [titanium_ground_drop()]);
        assert_eq!(output.unreliable, []);
        assert_eq!(
            world.inventory.items().get(&InventorySlot::CURSOR),
            Some(&next)
        );
        assert!(world.inventory.queued().eq([std::slice::from_ref(&last)]));
        let repeated = submit(protocol, &mut features, &mut world, &drop);
        assert!(repeated.result.unwrap() && repeated.sent.is_empty());
        assert_eq!(
            world.inventory.items().get(&InventorySlot::CURSOR),
            Some(&next)
        );
    }
}

#[test]
fn a_full_bag_drops_once_and_one_that_holds_a_no_drop_item_never_goes_out() {
    use eq_network_game::inventory::{titanium_ground_drop, InventoryDrop};

    for protocol in [ServerProtocol::EqEmu, ServerProtocol::Project1999] {
        for no_drop in [false, true] {
            let mut bag = stack(30, 1);
            bag.stack_count = None;
            bag.bag_slots = 8;
            bag.rules.ground_drop_serial = NonZeroU32::new(17);
            let mut held = stack(331, 3);
            held.rules.no_drop = no_drop;
            held.rules.ground_drop_serial = NonZeroU32::new(18).filter(|_| !no_drop);
            let (mut features, mut world) = setup_on(protocol, vec![bag.clone(), held], true);
            let before = world.inventory.clone();
            let drop = ClientCommand::Inventory(Stamp::now(world.session_id()).on(
                InventoryCommand::Drop(Box::new(InventoryDrop {
                    own_id: 7,
                    revision: world.inventory.revision(),
                    item: bag,
                })),
            ));
            let output = submit(protocol, &mut features, &mut world, &drop);
            assert!(output.result.unwrap());
            if no_drop {
                assert_eq!(output.sent, []);
                assert_eq!(&**world.inventory, &before);
            } else {
                assert_eq!(output.sent, [titanium_ground_drop()]);
                assert!(world.inventory.items().is_empty());
                let repeated = submit(protocol, &mut features, &mut world, &drop);
                assert!(repeated.result.unwrap() && repeated.sent.is_empty());
            }
        }
    }
}

#[test]
fn direct_drop_command_is_refused_on_unoffered_providers() {
    use eq_network_game::inventory::InventoryDrop;

    for protocol in [ServerProtocol::Quarm, ServerProtocol::Takp] {
        let mut cursor = stack(30, 7);
        cursor.rules.ground_drop_serial = NonZeroU32::new(17);
        let (mut features, mut world) = setup(protocol, vec![cursor.clone()]);
        assert!(!features
            .capabilities()
            .contains(&Capability::GroundDropping));
        let command = ClientCommand::Inventory(Stamp::now(world.session_id()).on(
            InventoryCommand::Drop(Box::new(InventoryDrop {
                own_id: 7,
                revision: world.inventory.revision(),
                item: cursor,
            })),
        ));
        let before = world.inventory.clone();
        let output = testing::run_on(servers::server_type(protocol).wire(), |out| {
            apply_commands_now(&[command], &mut features, &mut world, out, false)
        });
        assert!(output.result.unwrap().is_none());
        assert!(output.sent.is_empty() && output.unreliable.is_empty());
        assert_eq!(&**world.inventory, &before);
        assert!(output.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::InventoryAnswer(Admitted { event: InventoryAnswer::Action { update: None, error: Some(reason), .. }, .. })) if reason == UNOFFERED
        )));
    }
}

#[test]
fn destroy_stale_admission_expiry_and_replacement_send_nothing() {
    for case in 0..4 {
        let protocol = ServerProtocol::Project1999;
        let cursor = stack(30, 7);
        let (mut features, mut world) = setup(protocol, vec![cursor.clone()]);
        let destroy = eq_network_game::inventory::InventoryDestroy {
            revision: world.inventory.revision(),
            item: cursor.clone(),
        };
        let mut stamp = Stamp::now(world.session_id());
        match case {
            0 => stamp.session_id += 1,
            1 => stamp.created -= Duration::from_secs(2),
            2 => observe(
                protocol,
                &mut features,
                &mut world,
                InventoryUpdate::Set(vec![cursor]),
            ),
            _ => world.lifecycle.mark_dead(),
        }
        let before = world.inventory.clone();
        let output = submit(
            protocol,
            &mut features,
            &mut world,
            &ClientCommand::Inventory(stamp.on(InventoryCommand::Destroy(Box::new(destroy)))),
        );
        output.result.unwrap();
        assert!(output.sent.is_empty(), "case {case}");
        assert_eq!(&**world.inventory, &before, "case {case}");
        assert!(output.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::InventoryAnswer(Admitted {
                event: InventoryAnswer::Action {
                    update: None,
                    error: Some(_),
                    ..
                },
                ..
            }))
        )));
    }
}

#[test]
fn cursor_actions_attempt_transport_once_and_uncertain_drop_never_restores_or_retries() {
    use super::super::feature::{Out, Sink};
    use eq_network_game::{
        command::EncodedCommand,
        inventory::{InventoryDestroy, InventoryDrop},
    };
    #[derive(Default)]
    struct FailingSink(usize);
    impl Sink for FailingSink {
        fn send(&mut self, _packet: &EncodedCommand) -> Result<()> {
            self.0 += 1;
            anyhow::bail!("Synthetic cursor action transport failure")
        }
        fn send_unreliable(&mut self, _packet: &EncodedCommand) -> Result<()> {
            panic!("Cursor actions require reliable transport")
        }
        fn last_received_seconds(&self) -> u64 {
            0
        }
    }
    for drop in [false, true] {
        let protocol = ServerProtocol::EqEmu;
        let mut cursor = stack(30, 7);
        cursor.rules.ground_drop_serial = NonZeroU32::new(17);
        let (mut features, mut world) = setup_on(protocol, vec![cursor.clone()], drop);
        let session_id = world.session_id();
        let revision = world.inventory.revision();
        let created = Instant::now();
        let command = if drop {
            ClientCommand::Inventory(
                Stamp {
                    session_id,
                    created,
                }
                .on(InventoryCommand::Drop(Box::new(InventoryDrop {
                    own_id: 7,
                    revision,
                    item: cursor,
                }))),
            )
        } else {
            ClientCommand::Inventory(
                Stamp {
                    session_id,
                    created,
                }
                .on(InventoryCommand::Destroy(Box::new(InventoryDestroy {
                    revision,
                    item: cursor,
                }))),
            )
        };
        let original = world.inventory.clone();
        let mut sink = FailingSink::default();
        let output = testing::run_on(servers::server_type(protocol).wire(), |out| {
            features.handle(
                &command,
                &mut world,
                &mut Out {
                    now: out.now,
                    sink: &mut sink,
                    log: out.log,
                    wire: out.wire,
                    sender: out.sender,
                },
            )
        });
        assert!(output.result.is_err());
        assert_eq!(sink.0, 1);
        if drop {
            assert!(world.inventory.stale() && world.inventory.ground_drop_projected());
            assert!(!world.inventory.items().contains_key(&InventorySlot::CURSOR));
            assert!(output.events.iter().any(|event| matches!(
                acted(event),
                Some((Some(InventoryUpdate::GroundDropUncertain(_)), None))
            )));
            let repeated = testing::run_on(servers::server_type(protocol).wire(), |out| {
                features.handle(
                    &command,
                    &mut world,
                    &mut Out {
                        now: out.now,
                        sink: &mut sink,
                        log: out.log,
                        wire: out.wire,
                        sender: out.sender,
                    },
                )
            });
            assert!(repeated.result.is_ok());
            assert_eq!(sink.0, 1);
        } else {
            assert_eq!(&**world.inventory, &original);
            assert!(!output
                .events
                .iter()
                .any(|event| matches!(acted(event), Some((_, None)))));
        }
    }
}

#[test]
fn root_stack_splits_keep_worker_mass_bounded_without_acknowledging_moves() {
    use eq_network_game::{
        items::{EquipmentRules, ItemBonuses},
        GameDialect,
    };
    for protocol in [
        ServerProtocol::Takp,
        ServerProtocol::Quarm,
        ServerProtocol::EqEmu,
    ] {
        let mut milk = stack(22, 19);
        milk.details.weight_tenths = 1;
        milk.details.equipment = Some(EquipmentRules::default());
        milk.details.bonuses = Some(ItemBonuses::default());
        let mut other = milk.clone();
        other.slot = InventorySlot(24);
        other.stack_count = None;
        other.details.id += 1;
        other.details.weight_tenths = 43;
        let (mut features, mut world) = setup(protocol, vec![milk, other]);
        let count = MoveQuantity::Count(NonZeroU32::new(1).unwrap());
        for cycle in 0..3 {
            for (from, to, quantity) in [
                (22, 30, count),
                (30, 29, MoveQuantity::Whole),
                (29, 30, MoveQuantity::Whole),
                (30, 22, count),
            ] {
                let request = command(&world, from, to, quantity);
                let output = submit(protocol, &mut features, &mut world, &request);
                assert!(output.result.unwrap());
                assert_eq!(output.sent.len(), 1);
                assert!(output.events.iter().any(|event| matches!(
                    event,
                    ClientEvent::World(WorldEvent::InventoryAnswer(Admitted {
                        event: InventoryAnswer::Action {
                            update: Some(InventoryUpdate::Prediction(_)),
                            error: None,
                            ..
                        },
                        ..
                    }))
                )));
                let bound = if cycle == 0 && from == 22 { 45 } else { 46 };
                assert_eq!(
                    world.inventory.carried_weight_tenths(GameDialect::EqMac, 0),
                    Ok(bound)
                );
                assert!(world.inventory.predicted());
                assert!(!world.inventory.stale());
                assert!(!world.inventory.equipment_stats_uncertain());
            }
        }
        assert_eq!(
            world.inventory.items()[&InventorySlot(22)].stack_count,
            Some(19)
        );
        observe(
            protocol,
            &mut features,
            &mut world,
            InventoryUpdate::Consume {
                slot: InventorySlot(22),
                charge: false,
            },
        );
        assert!(world
            .inventory
            .carried_weight_tenths(GameDialect::EqMac, 0)
            .is_err());
    }
}

#[test]
fn rapid_moves_send_in_order_on_takp_quarm_and_titanium() {
    for (protocol, opcode, cursor) in [
        (ServerProtocol::Takp, 0x2c41, 0),
        (ServerProtocol::Quarm, 0x2c41, 0),
        (ServerProtocol::EqEmu, 0x420f, 30),
    ] {
        let (mut features, mut world) = setup(protocol, vec![stack(22, 12)]);
        let mut sent = Vec::new();
        let start = Instant::now();
        for (index, (from, to)) in [(22, 30), (30, 22), (22, 30), (30, 23)]
            .into_iter()
            .enumerate()
        {
            if index == 1 {
                // Regression: returning a TAKP stack after 1.3 seconds must
                // not wait for our former two-second hold. No wall-clock sleep.
                testing::run_on(servers::server_type(protocol).wire(), |out| {
                    features.tick(start + Duration::from_millis(1300), &mut world, out)
                })
                .result
                .unwrap();
            }
            let request = command(&world, from, to, MoveQuantity::Whole);
            let outcome = submit(protocol, &mut features, &mut world, &request);
            outcome.result.unwrap();
            assert_eq!(outcome.sent.len(), 1, "{protocol:?}: {:?}", outcome.events);
            sent.extend(outcome.sent);
            // Replaying the same UI intent cannot duplicate the packet.
            assert_eq!(
                submit(protocol, &mut features, &mut world, &request).sent,
                []
            );
        }
        let words = |from: u32, to: u32| {
            [from, to, 0]
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            sent.iter()
                .map(|packet| (packet.opcode, packet.body.clone()))
                .collect::<Vec<_>>(),
            [
                (opcode, words(22, cursor)),
                (opcode, words(cursor, 22)),
                (opcode, words(22, cursor)),
                (opcode, words(cursor, 23))
            ]
        );
        assert_eq!(world.inventory.unresolved_predictions(), 4);
        assert_eq!(
            world.inventory.items()[&InventorySlot(23)].stack_count,
            Some(12)
        );
        // Slot evidence, not invented per-move ACKs: the empty cursor alone
        // leaves every move's other changed slot uncertain.
        observe(
            protocol,
            &mut features,
            &mut world,
            InventoryUpdate::Remove(InventorySlot::CURSOR),
        );
        assert_eq!(world.inventory.unresolved_predictions(), 4);
        observe(
            protocol,
            &mut features,
            &mut world,
            InventoryUpdate::Remove(InventorySlot(22)),
        );
        assert_eq!(world.inventory.unresolved_predictions(), 1);
        let final_item = world.inventory.items()[&InventorySlot(23)].clone();
        observe(
            protocol,
            &mut features,
            &mut world,
            InventoryUpdate::Set(vec![final_item]),
        );
        assert_eq!(world.inventory.unresolved_predictions(), 0);
        assert!(!world.inventory.predicted());
        assert!(!world.inventory.stale());
    }
}

#[test]
fn eqmac_silence_and_out_of_order_corrections_never_confirm_moves() {
    for protocol in [ServerProtocol::Takp, ServerProtocol::Quarm] {
        let original = vec![stack(22, 12)];
        let (mut features, mut world) = setup(protocol, original.clone());
        for (from, to) in [(22, 30), (30, 23)] {
            let request = command(&world, from, to, MoveQuantity::Whole);
            assert_eq!(
                submit(protocol, &mut features, &mut world, &request)
                    .sent
                    .len(),
                1
            );
        }
        testing::run_on(servers::server_type(protocol).wire(), |out| {
            features.tick(Instant::now() + Duration::from_secs(60), &mut world, out)
        })
        .result
        .unwrap();
        assert_eq!(world.inventory.unresolved_predictions(), 2);
        // A late replacement describes an intermediate cursor, not the
        // current projection. Never assign it to the oldest pending move.
        observe(
            protocol,
            &mut features,
            &mut world,
            InventoryUpdate::Set(vec![stack(30, 12)]),
        );
        assert!(world.inventory.stale());
        for update in [
            InventoryUpdate::Remove(InventorySlot(23)),
            InventoryUpdate::Set(original.clone()),
            InventoryUpdate::Remove(InventorySlot::CURSOR),
        ] {
            observe(protocol, &mut features, &mut world, update.clone());
            observe(protocol, &mut features, &mut world, update);
        }
        assert!(world.inventory.stale());
        let request = command(&world, 22, 30, MoveQuantity::Whole);
        assert_eq!(
            submit(protocol, &mut features, &mut world, &request).sent,
            []
        );
        observe(
            protocol,
            &mut features,
            &mut world,
            InventoryUpdate::Snapshot(original),
        );
        assert!(!world.inventory.stale());
        assert_eq!(world.inventory.unresolved_predictions(), 0);
    }
}

#[test]
fn matching_stack_swap_sends_nothing_but_an_explicit_merge_still_works() {
    for protocol in [
        ServerProtocol::Takp,
        ServerProtocol::Quarm,
        ServerProtocol::EqEmu,
    ] {
        let (mut features, mut world) = setup(protocol, vec![stack(30, 3), stack(22, 4)]);
        let swap = command(&world, 30, 22, MoveQuantity::Whole);
        assert_eq!(submit(protocol, &mut features, &mut world, &swap).sent, []);
        let merge = command(
            &world,
            30,
            22,
            MoveQuantity::Count(NonZeroU32::new(3).unwrap()),
        );
        assert_eq!(
            submit(protocol, &mut features, &mut world, &merge)
                .sent
                .len(),
            1
        );
        assert_eq!(
            world.inventory.items()[&InventorySlot(22)].stack_count,
            Some(7)
        );
    }
}

/// Select all moves from a host projection before the worker sees any of them.
#[test]
fn projected_commands_enqueue_before_feedback_and_send_in_order() {
    use eq_network_game::inventory::{Inventory, InventoryActor, MoveSequence};
    for protocol in [
        ServerProtocol::Takp,
        ServerProtocol::Quarm,
        ServerProtocol::EqEmu,
    ] {
        let (mut features, mut world) = setup(protocol, vec![stack(22, 12)]);
        let mut projected: Inventory = (*world.inventory).clone();
        let actor = InventoryActor {
            bank_access: false,
            deity: None,
            dual_wield: None,
            class: Some(1),
            race: 1,
            level: 60,
            trade_slots: 0,
            trade_no_drop: false,
            world_container: false,
        };
        let mut commands = Vec::new();
        for (index, (from, to)) in [(22, 30), (30, 23), (23, 30), (30, 24)]
            .into_iter()
            .enumerate()
        {
            let id = u64::try_from(index).unwrap() + 1;
            let request = InventoryMove {
                revision: projected.revision(),
                sequence: Some(MoveSequence {
                    id,
                    after: (id > 1).then_some(id - 1),
                }),
                from: InventorySlot(from),
                to: InventorySlot(to),
                quantity: MoveQuantity::Whole,
            };
            projected.apply(projected.plan_move(&request, actor).unwrap());
            commands.push(ClientCommand::Inventory(
                Stamp::now(world.session_id()).on(InventoryCommand::Move(request)),
            ));
        }
        for request in &commands {
            let outcome = submit(protocol, &mut features, &mut world, request);
            outcome.result.unwrap();
            assert_eq!(outcome.sent.len(), 1, "{protocol:?}: {:?}", outcome.events);
            let events = if protocol == ServerProtocol::EqEmu {
                let Some((ClientEvent::Diagnostic(line), events)) = outcome.events.split_last()
                else {
                    panic!("missing move diagnostic");
                };
                assert!(line.starts_with("Item move sent "));
                events
            } else {
                outcome.events.as_slice()
            };
            assert!(matches!(
                events,
                [ClientEvent::World(WorldEvent::InventoryAnswer(Admitted {
                    event: InventoryAnswer::Action {
                        sequence: Some(_),
                        update: Some(InventoryUpdate::Prediction(_)),
                        error: None,
                        ..
                    },
                    ..
                }))]
            ));
        }
        assert_eq!(**world.inventory, projected);
        assert_eq!(
            submit(protocol, &mut features, &mut world, &commands[3]).sent,
            []
        );
    }
}

#[test]
fn rejected_predecessor_cannot_alias_a_later_revision_and_a_fresh_sequence_recovers() {
    use eq_network_game::inventory::MoveSequence;
    let protocol = ServerProtocol::Takp;
    let (mut features, mut world) = setup(protocol, vec![stack(22, 12)]);
    let ClientCommand::Inventory(Stamped {
        stamp,
        command: InventoryCommand::Move(mut rejected),
    }) = command(&world, 22, 30, MoveQuantity::Whole)
    else {
        unreachable!()
    };
    rejected.sequence = Some(MoveSequence { id: 1, after: None });
    // An intervening authoritative change invalidates the first request.
    observe(
        protocol,
        &mut features,
        &mut world,
        InventoryUpdate::Set(vec![stack(23, 4)]),
    );
    assert_eq!(
        submit(
            protocol,
            &mut features,
            &mut world,
            &ClientCommand::Inventory(stamp.on(InventoryCommand::Move(rejected)))
        )
        .sent,
        []
    );
    let ClientCommand::Inventory(Stamped {
        stamp,
        command: InventoryCommand::Move(mut descendant),
    }) = command(&world, 23, 30, MoveQuantity::Whole)
    else {
        unreachable!()
    };
    // Its revision is now exactly current, but its predecessor never submitted.
    descendant.sequence = Some(MoveSequence {
        id: 2,
        after: Some(1),
    });
    assert_eq!(
        submit(
            protocol,
            &mut features,
            &mut world,
            &ClientCommand::Inventory(stamp.on(InventoryCommand::Move(descendant)))
        )
        .sent,
        []
    );
    let ClientCommand::Inventory(Stamped {
        stamp,
        command: InventoryCommand::Move(mut fresh),
    }) = command(&world, 23, 30, MoveQuantity::Whole)
    else {
        unreachable!()
    };
    fresh.sequence = Some(MoveSequence { id: 3, after: None });
    assert_eq!(
        submit(
            protocol,
            &mut features,
            &mut world,
            &ClientCommand::Inventory(stamp.on(InventoryCommand::Move(fresh)))
        )
        .sent
        .len(),
        1
    );
}

#[test]
fn transport_failure_reports_no_submitted_prediction_and_leaves_inventory_unchanged() {
    use super::super::feature::{Out, Sink};
    use eq_network_game::{command::EncodedCommand, inventory::MoveSequence};
    #[derive(Default)]
    struct FailingSink(usize);
    impl Sink for FailingSink {
        fn send(&mut self, _packet: &EncodedCommand) -> Result<()> {
            self.0 += 1;
            anyhow::bail!("Synthetic transport failure")
        }
        fn send_unreliable(&mut self, _packet: &EncodedCommand) -> Result<()> {
            panic!("Item moves must use reliable transport")
        }
        fn last_received_seconds(&self) -> u64 {
            0
        }
    }
    for protocol in [
        ServerProtocol::Takp,
        ServerProtocol::Quarm,
        ServerProtocol::EqEmu,
    ] {
        let (mut features, mut world) = setup(protocol, vec![stack(22, 12)]);
        let original = (*world.inventory).clone();
        let ClientCommand::Inventory(Stamped {
            command: InventoryCommand::Move(mut request),
            ..
        }) = command(&world, 22, 30, MoveQuantity::Whole)
        else {
            unreachable!()
        };
        request.sequence = Some(MoveSequence { id: 1, after: None });
        let mut sink = FailingSink::default();
        let outcome = testing::run_on(servers::server_type(protocol).wire(), |out| {
            features.handle(
                &ClientCommand::Inventory(
                    Stamp::now(world.session_id()).on(InventoryCommand::Move(request)),
                ),
                &mut world,
                &mut Out {
                    now: out.now,
                    sink: &mut sink,
                    log: out.log,
                    wire: out.wire,
                    sender: out.sender,
                },
            )
        });
        assert!(outcome.result.is_err());
        assert_eq!(sink.0, 1);
        assert_eq!(**world.inventory, original);
        assert!(!outcome.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::InventoryAnswer(Admitted {
                event: InventoryAnswer::Action { error: None, .. },
                ..
            }))
        )));
    }
}

#[test]
fn eqmac_partial_slot_observations_do_not_retire_affecting_equipment_history() {
    use eq_network_game::items::{EquipmentRules, ItemBonuses};
    for protocol in [ServerProtocol::Takp, ServerProtocol::Quarm] {
        let mut original = testing::item(24);
        original.details.equipment = Some(EquipmentRules::default());
        original.details.bonuses = Some(ItemBonuses {
            strength: 7,
            ..ItemBonuses::default()
        });
        original.details.slots = u32::MAX;
        original.details.classes = u32::MAX;
        original.details.races = u32::MAX;
        assert_unknown_equipment_actor_refused(protocol, &original);
        let (mut features, mut world) = setup(protocol, vec![original.clone()]);
        // The generic zero-profile fixture cannot equip items. This case needs
        // an explicitly eligible actor, without changing the production guards.
        let mut player = testing::player(7);
        player.class = Some(1);
        player.race = 1;
        player.level = 60;
        world.player.admit(player);
        for (from, to) in [(24, 30), (30, 13), (13, 30), (30, 24)] {
            let revision = world.inventory.revision();
            let request = command(&world, from, to, MoveQuantity::Whole);
            let outcome = submit(protocol, &mut features, &mut world, &request);
            assert!(outcome.result.unwrap());
            let mut moved = original.clone();
            moved.slot = InventorySlot(to);
            assert!(
                matches!(
                    &outcome.events[..],
                    [ClientEvent::World(WorldEvent::InventoryAnswer(Admitted { session_id: 5, event: InventoryAnswer::Action { revision: actual_revision, sequence: None, update: Some(InventoryUpdate::Prediction(items)), error: None } }))] if *actual_revision == revision && items.as_slice() == [moved]
                ),
                "{protocol:?} {from}->{to}: {:?}",
                outcome.events
            );
            assert_eq!(outcome.sent.len(), 1, "{protocol:?} {from}->{to}");
            assert_eq!(outcome.sent[0].opcode, 0x2c41);
            let body = [from, to, 0]
                .map(|slot| if slot == 30 { 0 } else { slot })
                .into_iter()
                .flat_map(i32::to_le_bytes)
                .collect::<Vec<_>>();
            assert_eq!(outcome.sent[0].body, body, "{protocol:?} {from}->{to}");
        }
        assert_eq!(world.inventory.unresolved_predictions(), 4);
        assert!(world.inventory.equipment_stats_uncertain());
        for update in [
            InventoryUpdate::Remove(InventorySlot(13)),
            InventoryUpdate::Set(vec![original.clone()]),
            InventoryUpdate::Remove(InventorySlot::CURSOR),
        ] {
            observe(protocol, &mut features, &mut world, update);
        }
        assert!(!world.inventory.stale());
        assert!(!world.inventory.predicted());
        assert!(world.inventory.equipment_stats_uncertain());
        testing::run_on(servers::server_type(protocol).wire(), |out| {
            features.tick(Instant::now() + Duration::from_secs(60), &mut world, out)
        })
        .result
        .unwrap();
        assert!(world.inventory.equipment_stats_uncertain());
        observe(
            protocol,
            &mut features,
            &mut world,
            InventoryUpdate::Snapshot(vec![original]),
        );
        assert!(!world.inventory.equipment_stats_uncertain());
    }
}

#[test]
fn eqmac_cursor_arrivals_recover_a_mass_bound_without_settling_local_moves() {
    use eq_network_game::items::{EquipmentRules, ItemBonuses};
    for protocol in [ServerProtocol::Takp, ServerProtocol::Quarm] {
        for cursor in [false, true] {
            let mut original = testing::item(30);
            original.details.weight_tenths = 37;
            original.details.equipment = Some(EquipmentRules::default());
            original.details.bonuses = Some(ItemBonuses::default());
            original.details.slots = u32::MAX;
            original.details.classes = u32::MAX;
            original.details.races = u32::MAX;
            let mut arrival = original.clone();
            arrival.details.id += 1;
            arrival.details.weight_tenths = 50;
            let (mut features, mut world) = setup(protocol, vec![original]);
            let mut player = testing::player(7);
            player.class = Some(1);
            player.race = 1;
            player.level = 60;
            world.player.admit(player);
            for (from, to) in [(30, 8), (8, 30), (30, 24)] {
                let request = command(&world, from, to, MoveQuantity::Whole);
                let outcome = submit(protocol, &mut features, &mut world, &request);
                assert!(outcome.result.unwrap());
                assert_eq!(outcome.sent.len(), 1, "{protocol:?}: {:?}", outcome.events);
                assert_eq!(outcome.sent[0].opcode, 0x2c41);
                assert!(matches!(
                    outcome.events.as_slice(),
                    [ClientEvent::World(WorldEvent::InventoryAnswer(Admitted {
                        event: InventoryAnswer::Action {
                            update: Some(InventoryUpdate::Prediction(_)),
                            error: None,
                            ..
                        },
                        ..
                    }))]
                ));
            }
            observe(
                protocol,
                &mut features,
                &mut world,
                if cursor {
                    InventoryUpdate::Cursor(vec![arrival])
                } else {
                    InventoryUpdate::Set(vec![arrival])
                },
            );
            assert_eq!(
                world
                    .inventory
                    .carried_weight_tenths(eq_network_game::GameDialect::EqMac, 0),
                Ok(87)
            );
            assert!(world.inventory.carried_weight_is_conservative());
            assert!(!world.inventory.stale());
            assert_eq!(world.inventory.unresolved_predictions(), 3);
            testing::run_on(servers::server_type(protocol).wire(), |out| {
                features.tick(Instant::now() + Duration::from_secs(60), &mut world, out)
            })
            .result
            .unwrap();
            assert_eq!(world.inventory.unresolved_predictions(), 3);
            assert!(world.inventory.predicted());
        }
    }
}

/// The original fixture must report its eligibility refusal, without a packet
/// or a prediction for the failed cursor-to-primary move.
fn assert_unknown_equipment_actor_refused(protocol: ServerProtocol, original: &InventoryItem) {
    let (mut features, mut world) = setup(protocol, vec![original.clone()]);
    assert_eq!(world.player.as_ref().unwrap().class, None);
    assert_eq!(world.player.as_ref().unwrap().race, 0);
    let carried = command(&world, 24, 30, MoveQuantity::Whole);
    let outcome = submit(protocol, &mut features, &mut world, &carried);
    assert!(outcome.result.unwrap());
    assert_eq!(outcome.sent.len(), 1, "{protocol:?}: {:?}", outcome.events);
    let before = world.inventory.clone();
    let revision = before.revision();
    let equip = command(&world, 30, 13, MoveQuantity::Whole);
    let outcome = submit(protocol, &mut features, &mut world, &equip);
    assert!(outcome.result.unwrap());
    assert_eq!(outcome.sent, [], "{protocol:?}: {:?}", outcome.events);
    assert!(
        matches!(
            &outcome.events[..],
            [ClientEvent::World(WorldEvent::InventoryAnswer(Admitted { session_id: 5, event: InventoryAnswer::Action { revision: actual_revision, sequence: None, update: None, error: Some(error) } }))] if *actual_revision == revision && error == "Character class is not known"
        ),
        "{protocol:?}: {:?}",
        outcome.events
    );
    assert_eq!(**world.inventory, before);
}

#[test]
fn consecutive_explicit_destroys_follow_real_pickup_sends_without_settlement() {
    for protocol in [ServerProtocol::Project1999, ServerProtocol::EqEmu] {
        let mut first = stack(23, 7);
        first.details.weight_tenths = 17;
        let mut second = stack(24, 3);
        second.details.weight_tenths = 29;
        let (mut features, mut world) = setup(protocol, vec![first, second]);
        let start = Instant::now();
        for (index, slot) in [23, 24].into_iter().enumerate() {
            let pickup = command(&world, slot, 30, MoveQuantity::Whole);
            let picked = submit(protocol, &mut features, &mut world, &pickup);
            assert!(picked.result.unwrap());
            assert_eq!(picked.sent.len(), 1);
            let destroy = ClientCommand::Inventory(Stamp::now(world.session_id()).on(
                InventoryCommand::Destroy(Box::new(eq_network_game::inventory::InventoryDestroy {
                    revision: world.inventory.revision(),
                    item: world.inventory.items()[&InventorySlot::CURSOR].clone(),
                })),
            ));
            let output = testing::run_on(servers::server_type(protocol).wire(), |out| {
                out.now = start + Duration::from_millis(500 * u64::try_from(index).unwrap());
                features.handle(&destroy, &mut world, out)
            });
            assert!(output.result.unwrap());
            assert_eq!(
                output.sent,
                [eq_network_game::inventory::titanium_destroy()]
            );
            assert!(!world.inventory.items().contains_key(&InventorySlot::CURSOR));
            assert_eq!(
                world
                    .inventory
                    .carried_weight_tenths(eq_network_game::GameDialect::Titanium, 0),
                Ok(46)
            );
        }
        assert!(world.inventory.destroyed_items_pending());
        assert!(world.inventory.predicted());
    }
}

mod queued;

/// Grant real provider movement inputs before exercising a bind and its steps.
fn bandage_movement_fixture(protocol: ServerProtocol) -> (Features, World) {
    use eq_network_game::movement::{MotionAnswer, MotionCommand, SpeedInputState, SpeedInputs};
    let mut bandage = stack(22, 2);
    bandage.rules.item_type = eq_network_game::bind_wound::BANDAGE;
    let (mut features, mut world) = setup(protocol, vec![bandage]);
    world.player.corrected().unwrap().run_speed = 0.7;
    world.player.corrected().unwrap().walk_speed = 0.3;
    let pending = testing::run_on(servers::server_type(protocol).wire(), |out| {
        settle(&mut features, &mut world, out, true)
    });
    pending.result.unwrap();
    let revision = pending
        .events
        .iter()
        .rev()
        .find_map(|event| match event {
            ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
                event: MotionAnswer::SpeedInputsRequired { revision },
                ..
            })) => Some(*revision),
            _ => None,
        })
        .expect("normal admission requests movement inputs");
    let inputs = ClientCommand::Motion(Stamp::now(5).on(MotionCommand::SpeedInputs {
        revision,
        report_id: 1,
        state: SpeedInputState::Ready(SpeedInputs {
            eqmac_fatigue: None,
            rate: 0,
            weight: 0,
            capacity: 100,
        }),
    }));
    testing::run_on(servers::server_type(protocol).wire(), |out| {
        apply_commands_now(&[inputs], &mut features, &mut world, out, true)
    })
    .result
    .unwrap();
    assert!(world.body.motion_mut().unwrap().calibration().is_some());
    (features, world)
}

fn bandage_walk(
    protocol: ServerProtocol,
    features: &mut Features,
    world: &mut World,
    created: Instant,
) -> testing::Outcome<Result<Option<ZoneExit>>> {
    use eq_network_game::{
        movement::{MovementMode, MovementRequest, StepCommand},
        world::Position,
    };
    let step = ClientCommand::Step(
        Stamp {
            session_id: 5,
            created,
        }
        .on(StepCommand::Move(MovementRequest::new(
            MovementMode::Forward,
            Position {
                x: 0.1,
                ..Position::default()
            },
        ))),
    );
    testing::run_on(servers::server_type(protocol).wire(), |out| {
        out.now = created;
        apply_commands(&[step], features, world, out, true)
    })
}

#[test]
fn standing_titanium_bandage_refuses_real_motion_until_terminal_reply() {
    use eq_network_game::{
        abilities::Ability,
        bind_wound,
        movement::MotionAnswer,
        world::{PostureState, SpawnKind},
    };
    use std::time::Duration;
    // Both Titanium providers keep the bandager still for self and selected other players.
    for (protocol, target) in [
        (ServerProtocol::Project1999, 7),
        (ServerProtocol::Project1999, 46),
        (ServerProtocol::EqEmu, 7),
        (ServerProtocol::EqEmu, 46),
    ] {
        let wire = servers::server_type(protocol).wire();
        let (mut features, mut world) = bandage_movement_fixture(protocol);
        world.spawns.insert(testing::spawn(46, SpawnKind::Player));
        world.posture.observed(PostureState::Standing);
        let start = testing::run_on(wire, |out| {
            hear(
                vec![Message::Event(WorldEvent::Target(Some(target)))],
                &mut features,
                &mut world,
                out,
                true,
            )?;
            let bind = ClientCommand::Skill(Stamp::now(5).on(SkillCommand::Use {
                target: Some(world.target.state()),
                ability: Ability::BindWound,
                in_liquid: false,
            }));
            apply_commands_now(&[bind], &mut features, &mut world, out, true)
        });
        start.result.unwrap();
        assert_eq!(
            start.sent,
            [bind_wound::encode(target), testing::bandage_kneel()]
        );
        let base = Instant::now();
        let held = bandage_walk(
            protocol,
            &mut features,
            &mut world,
            base + Duration::from_millis(50),
        );
        held.result.unwrap();
        assert!(held.sent.is_empty() && held.unreliable.is_empty());
        assert!(held.events.iter().any(|event| matches!(event,
            ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
                event: MotionAnswer::Sent { refused: Some(reason), .. }, ..
            })) if reason == "The player kneels to bind wounds"
        )));
        let released = testing::run_on(wire, |out| {
            out.now = base + Duration::from_millis(75);
            hear(
                wire.messages(
                    bind_wound::OPCODE,
                    &[0, 0, 0, 0, 7, 0, 0, 0],
                    servers::server_type(protocol).item_rules(),
                ),
                &mut features,
                &mut world,
                out,
                true,
            )
        });
        released.result.unwrap();
        assert_eq!(world.posture.current(), Some(PostureState::Standing));
        let moving = bandage_walk(
            protocol,
            &mut features,
            &mut world,
            base + Duration::from_millis(100),
        );
        moving.result.unwrap();
        assert!(moving.events.iter().any(|event| matches!(event,
            ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
                event: MotionAnswer::Sent { position, refused: None, .. }, ..
            })) if position.x > 0.0
        )));
        assert!(world
            .body
            .position()
            .is_some_and(|position| position.x > 0.0));
    }
}

mod changed_since;
mod pack_meals;
mod selected_bandage;

fn drink_move_fixture(protocol: ServerProtocol) -> (Features, World) {
    let mut bag = testing::item(22);
    bag.bag_slots = 8;
    let mut water = stack(251, 2);
    water.rules.item_type = 15;
    water.details.name = "Synthetic Water".into();
    let mut food = stack(24, 2);
    food.rules.item_type = 14;
    setup(protocol, vec![bag, water, food])
}

fn manual_consume(world: &World, slot: i32) -> ClientCommand {
    ClientCommand::Food(Stamp::now(world.session_id()).on(
        eq_network_game::food::FoodCommand::Consume {
            slot: InventorySlot(slot),
        },
    ))
}

fn send_drink_move(
    protocol: ServerProtocol,
    features: &mut Features,
    world: &mut World,
    from: i32,
    to: i32,
) -> ClientCommand {
    let request = command(world, from, to, MoveQuantity::Whole);
    let moved = submit(protocol, features, world, &request);
    assert!(moved.result.unwrap());
    assert_eq!(
        moved.sent,
        [eq_network_game::inventory::titanium_move(
            InventorySlot(from),
            InventorySlot(to),
            MoveQuantity::Whole,
        )
        .unwrap()]
    );
    assert!(moved.events.iter().any(|event| matches!(
        acted(event),
        Some((Some(InventoryUpdate::Prediction(_)), None))
    )));
    request
}

#[test]
fn titanium_manual_drink_after_bag_move_sends_without_another_receive() {
    use eq_network_game::food::{consume, FoodAnswer, Meal};
    for protocol in [ServerProtocol::Project1999, ServerProtocol::EqEmu] {
        for through_cursor in [false, true] {
            let (mut features, mut world) = drink_move_fixture(protocol);
            let mut from = 251;
            if through_cursor {
                send_drink_move(protocol, &mut features, &mut world, from, 30);
                from = 30;
            }
            let request = send_drink_move(protocol, &mut features, &mut world, from, 23);
            assert!(!world.inventory.items().contains_key(&InventorySlot(251)));
            assert_eq!(
                world.inventory.items()[&InventorySlot(23)].stack_count,
                Some(2)
            );
            assert!(world.inventory.received() && !world.inventory.stale());
            assert!(world.inventory.predicted());
            assert!(!world.inventory.custody_known(InventorySlot(23)));
            assert!(world
                .inventory
                .prediction_origins()
                .any(|(slot, _)| slot == InventorySlot(23)));
            // The same stale move intent cannot duplicate a packet or overwrite the projection.
            let before_replay = world.inventory.clone();
            let replay = submit(protocol, &mut features, &mut world, &request);
            assert!(replay.result.unwrap());
            assert_eq!(replay.sent, []);
            assert_eq!(&**world.inventory, &before_replay);
            // No receive, settlement tick, nourishment report or unrelated use between these commands.
            let drink = manual_consume(&world, 23);
            let outcome = submit(protocol, &mut features, &mut world, &drink);
            assert!(outcome.result.unwrap());
            assert_eq!(
                outcome.sent,
                [consume(InventorySlot(23), Meal::Drink, true)],
                "{protocol:?}, cursor={through_cursor}"
            );
            assert!(outcome.events.iter().any(|event| matches!(event,
                ClientEvent::World(WorldEvent::FoodAnswer(Admitted {
                    session_id: 5,
                    event: FoodAnswer::ManualSubmitted { meal: Meal::Drink, name },
                })) if name == "Synthetic Water"
            )));
            assert_eq!(
                world.inventory.items()[&InventorySlot(23)].stack_count,
                Some(1)
            );
            assert_eq!(
                world.inventory.items()[&InventorySlot(24)].stack_count,
                Some(2)
            );
            // A submitted sip is not server confirmation of the carried placement.
            assert!(!world.inventory.custody_known(InventorySlot(23)));
        }
    }
}

#[test]
fn rejected_or_stale_bag_moves_do_not_authorize_a_drink_at_the_destination() {
    use eq_network_game::stamp::Stamped;
    for protocol in [ServerProtocol::Project1999, ServerProtocol::EqEmu] {
        for stale in [false, true] {
            let (mut features, mut world) = drink_move_fixture(protocol);
            let mut request = command(&world, 251, 23, MoveQuantity::Whole);
            let ClientCommand::Inventory(Stamped {
                command: InventoryCommand::Move(movement),
                ..
            }) = &mut request
            else {
                unreachable!()
            };
            if stale {
                movement.revision = movement.revision.wrapping_add(1);
            } else {
                movement.from = InventorySlot(9999);
            }
            let before = world.inventory.clone();
            let refused = submit(protocol, &mut features, &mut world, &request);
            assert!(refused.result.unwrap());
            assert_eq!(refused.sent, []);
            assert!(refused
                .events
                .iter()
                .any(|event| matches!(acted(event), Some((None, Some(_))))));
            assert_eq!(&**world.inventory, &before);
            let drink = manual_consume(&world, 23);
            let outcome = submit(protocol, &mut features, &mut world, &drink);
            assert!(outcome.result.unwrap());
            assert_eq!(outcome.sent, []);
            assert_eq!(&**world.inventory, &before);
        }
    }
}

#[test]
fn unrelated_manual_food_does_not_confirm_a_moved_drinks_placement() {
    use eq_network_game::food::{consume, Meal};
    for protocol in [ServerProtocol::Project1999, ServerProtocol::EqEmu] {
        let (mut features, mut world) = drink_move_fixture(protocol);
        send_drink_move(protocol, &mut features, &mut world, 251, 23);
        let origins: Vec<_> = world
            .inventory
            .prediction_origins()
            .map(|(slot, item)| (slot, item.cloned()))
            .collect();
        let food = manual_consume(&world, 24);
        let outcome = submit(protocol, &mut features, &mut world, &food);
        assert!(outcome.result.unwrap());
        assert_eq!(outcome.sent, [consume(InventorySlot(24), Meal::Food, true)]);
        assert_eq!(
            world.inventory.items()[&InventorySlot(23)].stack_count,
            Some(2)
        );
        assert_eq!(
            world.inventory.items()[&InventorySlot(24)].stack_count,
            Some(1)
        );
        assert_eq!(
            world
                .inventory
                .prediction_origins()
                .map(|(slot, item)| (slot, item.cloned()))
                .collect::<Vec<_>>(),
            origins
        );
        assert!(!world.inventory.custody_known(InventorySlot(23)));
    }
}

#[test]
fn drink_after_a_move_still_requires_current_admission_and_inventory() {
    use eq_network_game::stamp::Stamped;
    for protocol in [ServerProtocol::Project1999, ServerProtocol::EqEmu] {
        for stale_snapshot in [false, true] {
            let (mut features, mut world) = drink_move_fixture(protocol);
            send_drink_move(protocol, &mut features, &mut world, 251, 23);
            let mut drink = manual_consume(&world, 23);
            if stale_snapshot {
                observe(
                    protocol,
                    &mut features,
                    &mut world,
                    InventoryUpdate::Invalidated,
                );
            } else {
                let ClientCommand::Food(Stamped { stamp, .. }) = &mut drink else {
                    unreachable!()
                };
                stamp.session_id += 1;
            }
            let before = world.inventory.clone();
            let outcome = submit(protocol, &mut features, &mut world, &drink);
            assert!(outcome.result.unwrap());
            assert_eq!(outcome.sent, []);
            assert_eq!(&**world.inventory, &before);
            assert!(outcome.events.iter().any(|event| matches!(
                event,
                ClientEvent::World(WorldEvent::FoodAnswer(Admitted {
                    event: eq_network_game::food::FoodAnswer::Refused { .. },
                    ..
                }))
            )));
        }
    }
}

#[test]
fn a_sent_carried_move_releases_manual_use_without_an_inventory_acknowledgement() {
    use eq_network_game::food::{consume, Meal};
    let protocol = ServerProtocol::Project1999;
    let (mut features, mut world) = drink_move_fixture(protocol);
    let revision = world.inventory.revision();
    let movement = command(&world, 251, 23, MoveQuantity::Whole);
    let outcome = submit(protocol, &mut features, &mut world, &movement);
    assert!(outcome.result.unwrap());
    assert!(matches!(outcome.events.as_slice(), [
        ClientEvent::World(WorldEvent::InventoryAnswer(_)),
        ClientEvent::Diagnostic(line)
    ] if *line == format!("Item move sent from=251 to=23 revision={revision} quantity=Whole")));
    let replay = submit(protocol, &mut features, &mut world, &movement);
    assert!(replay.result.unwrap());
    assert_eq!(replay.sent, []);
    assert!(!replay.events.iter().any(
        |event| matches!(event, ClientEvent::Diagnostic(line) if line.starts_with("Item move sent"))
    ));
    observe(
        protocol,
        &mut features,
        &mut world,
        InventoryUpdate::Set(vec![testing::item(26)]),
    );
    assert!(!world.inventory.custody_known(InventorySlot(23)));
    let drink = manual_consume(&world, 23);
    let outcome = submit(protocol, &mut features, &mut world, &drink);
    assert!(outcome.result.unwrap());
    assert_eq!(
        outcome.sent,
        [consume(InventorySlot(23), Meal::Drink, true)]
    );
}

#[test]
fn manual_drinking_refuses_a_drink_inside_a_moved_bag_or_removed_from_a_pack() {
    let protocol = ServerProtocol::Project1999;
    for bag in [false, true] {
        let (mut features, mut world) = drink_move_fixture(protocol);
        let slot = if bag {
            send_drink_move(protocol, &mut features, &mut world, 22, 23);
            let child = InventorySlot(23).child(0).unwrap();
            assert_eq!(world.inventory.items()[&child].rules.item_type, 15);
            child.0
        } else {
            send_drink_move(protocol, &mut features, &mut world, 251, 23);
            observe(
                protocol,
                &mut features,
                &mut world,
                InventoryUpdate::Remove(InventorySlot(23)),
            );
            assert!(!world.inventory.items().contains_key(&InventorySlot(23)));
            23
        };
        let drink = manual_consume(&world, slot);
        let before = world.inventory.items().clone();
        let outcome = submit(protocol, &mut features, &mut world, &drink);
        assert!(outcome.result.unwrap());
        assert_eq!(outcome.sent, []);
        assert!(outcome.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::FoodAnswer(Admitted {
                session_id: 5,
                event: eq_network_game::food::FoodAnswer::Refused { .. },
            }))
        )));
        assert_eq!(world.inventory.items(), &before);
    }
}

#[test]
fn both_manual_drinks_can_follow_the_cursor_move_before_any_other_food_or_update() {
    use eq_network_game::food::{consume, FoodAnswer, Meal};

    let protocol = ServerProtocol::Project1999;
    let (mut features, mut world) = drink_move_fixture(protocol);
    send_drink_move(protocol, &mut features, &mut world, 251, 30);
    send_drink_move(protocol, &mut features, &mut world, 30, 23);
    let mut attempts = Vec::new();
    for _ in 0..2 {
        let drink = manual_consume(&world, 23);
        let outcome = submit(protocol, &mut features, &mut world, &drink);
        assert!(outcome.result.unwrap());
        let refusal = outcome.events.iter().find_map(|event| match event {
            ClientEvent::World(WorldEvent::FoodAnswer(Admitted {
                session_id: 5,
                event: FoodAnswer::Refused { reason, .. },
            })) => Some(reason.clone()),
            _ => None,
        });
        attempts.push((outcome.sent, refusal));
    }
    let sip = || (vec![consume(InventorySlot(23), Meal::Drink, true)], None);
    assert_eq!(attempts, [sip(), sip()]);
    assert_eq!(
        world.inventory.items()[&InventorySlot(24)].stack_count,
        Some(2)
    );
}
