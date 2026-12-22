//! Selected receivers through the assembled P99 policy and ordinary command/receive owners.
use super::*;
use eq_network_game::{
    abilities::Ability,
    bind_wound::{self, BindWoundUpdate},
    world::{Position, PostureState, SpawnKind},
};
use std::time::Duration;

fn fixture() -> (Features, World) {
    let (mut features, mut world) = bandage_movement_fixture(ServerProtocol::Project1999);
    let mut receiver = testing::spawn(46, SpawnKind::Player);
    receiver.position.x = 10.0;
    world.spawns.insert(receiver);
    world.spawns.insert(testing::spawn(42, SpawnKind::Npc));
    world.posture.observed(PostureState::Standing);
    select(&mut features, &mut world, Some(46));
    (features, world)
}

fn select(features: &mut Features, world: &mut World, target: Option<u16>) {
    testing::run(|out| {
        hear(
            vec![Message::Event(WorldEvent::Target(target))],
            features,
            world,
            out,
            true,
        )
    })
    .result
    .unwrap();
}

fn bind(world: &World, now: Instant) -> ClientCommand {
    ClientCommand::Skill(
        Stamp {
            session_id: world.session_id(),
            created: now,
        }
        .on(SkillCommand::Use {
            ability: Ability::BindWound,
            target: Some(world.target.state()),
            in_liquid: false,
        }),
    )
}

fn press(
    features: &mut Features,
    world: &mut World,
    command: ClientCommand,
    now: Instant,
) -> testing::Outcome<Result<Option<ZoneExit>>> {
    testing::run(|out| {
        out.now = now;
        apply_commands(&[command], features, world, out, true)
    })
}

fn reply(
    features: &mut Features,
    world: &mut World,
    body: &[u8],
) -> testing::Outcome<Result<Option<ZoneExit>>> {
    let server = servers::server_type(ServerProtocol::Project1999);
    testing::run(|out| {
        let mut unheard = Unheard::new(Stage::Zone);
        let messages = read_received(server.wire(), bind_wound::OPCODE, body, server.item_rules())
            .sift(
                &mut unheard,
                server.wire(),
                (bind_wound::OPCODE, body),
                out.log,
            )?;
        hear_received(messages, features, world, out, true)
    })
}

#[test]
fn p99_selected_bandage_preserves_self_other_and_seated_request_ordering() {
    for target in [7, 46] {
        for posture in [PostureState::Standing, PostureState::Sitting] {
            let (mut features, mut world) = fixture();
            select(&mut features, &mut world, Some(target));
            world.posture.observed(posture);
            let selected = world.target.state();
            let now = Instant::now();
            let command = bind(&world, now);
            let sent = press(&mut features, &mut world, command, now);
            assert!(sent.result.unwrap().is_none());
            let mut expected = vec![bind_wound::encode(target)];
            if posture == PostureState::Standing {
                expected.push(testing::bandage_kneel());
            }
            assert_eq!(sent.sent, expected);
            assert_eq!(world.target.state(), selected);
            assert!(world.inventory.bandage_stock_pending());
            assert_eq!(
                world.inventory.items()[&InventorySlot(22)].stack_count,
                Some(2)
            );
            let events: Vec<_> = sent.events.iter().filter_map(|event| match event {
                ClientEvent::World(WorldEvent::AbilityAnswer(Admitted { event: AbilityAnswer::Used { ability: Ability::BindWound, .. }, .. })) => Some("used"),
                ClientEvent::World(WorldEvent::Posture { spawn_id: 7, posture: PostureState::Bandaging }) => Some("kneel"),
                ClientEvent::World(WorldEvent::BindWound(update)) => {
                    assert!(matches!((target, update), (7, BindWoundUpdate::RequestedSelf))
                        || matches!(update, BindWoundUpdate::Started { target: Some(name) } if target == 46 && name == "Spawn 46"));
                    Some("requested")
                }
                ClientEvent::World(WorldEvent::Inventory(InventoryUpdate::BandageStockPending(true))) => Some("stock"),
                _ => None,
            }).collect();
            assert_eq!(
                events,
                if posture == PostureState::Standing {
                    vec!["used", "kneel", "requested", "stock"]
                } else {
                    vec!["used", "requested", "stock"]
                }
            );
            assert_eq!(
                world.posture.current(),
                Some(if posture == PostureState::Standing {
                    PostureState::Bandaging
                } else {
                    PostureState::Sitting
                })
            );
        }
    }
}

#[test]
fn p99_other_bandage_requires_current_explicit_player_target_and_native_reach() {
    for (target, position, accepted) in [
        (None, Position::default(), false),
        (Some(42), Position::default(), false),
        (Some(99), Position::default(), false),
        (
            Some(46),
            Position {
                x: 15.0,
                ..Position::default()
            },
            false,
        ),
        (
            Some(46),
            Position {
                y: 14.9,
                z: 100.0,
                ..Position::default()
            },
            true,
        ),
        (
            Some(46),
            Position {
                x: 15.01,
                ..Position::default()
            },
            false,
        ),
        (
            Some(46),
            Position {
                z: 15.01,
                ..Position::default()
            },
            true,
        ),
        (
            Some(46),
            Position {
                x: f32::NAN,
                ..Position::default()
            },
            false,
        ),
    ] {
        let (mut features, mut world) = fixture();
        let mut receiver = testing::spawn(46, SpawnKind::Player);
        receiver.position = position;
        world.spawns.insert(receiver);
        select(&mut features, &mut world, target);
        let selected = world.target.state();
        let now = Instant::now();
        let command = bind(&world, now);
        let outcome = press(&mut features, &mut world, command, now);
        assert!(outcome.result.unwrap().is_none());
        assert_eq!(
            !outcome.sent.is_empty(),
            accepted,
            "{target:?} at {position:?}"
        );
        assert_eq!(world.target.state(), selected);
        assert_eq!(world.inventory.bandage_stock_pending(), accepted);
        if accepted {
            assert_eq!(
                outcome.sent,
                [bind_wound::encode(46), testing::bandage_kneel()]
            );
        } else {
            assert_eq!(world.posture.current(), Some(PostureState::Standing));
            if target == Some(46) {
                assert!(outcome.events.iter().any(|event| matches!(
                    event,
                    ClientEvent::World(WorldEvent::AbilityAnswer(Admitted {
                        event: AbilityAnswer::Refused { string_id: Some(420), arguments, .. },
                        ..
                    })) if arguments == &["Spawn 46"]
                )));
            }
        }
    }
}

#[test]
fn p99_other_bandage_rejects_stale_unavailable_and_wrong_admission_intents() {
    for case in 0..5 {
        let (mut features, mut world) = fixture();
        let now = Instant::now();
        let mut token = world.target.state();
        let mut session_id = world.session_id();
        match case {
            0 => token.revision += 1,
            1 => token.available = false,
            2 => session_id += 1,
            3 => select(&mut features, &mut world, Some(7)),
            _ => {
                testing::run(|out| {
                    hear(
                        vec![Message::Event(WorldEvent::Spawns(vec![testing::spawn(
                            46,
                            SpawnKind::Player,
                        )]))],
                        &mut features,
                        &mut world,
                        out,
                        true,
                    )
                })
                .result
                .unwrap();
            }
        }
        let command = ClientCommand::Skill(
            Stamp {
                session_id,
                created: now,
            }
            .on(SkillCommand::Use {
                ability: Ability::BindWound,
                target: Some(token),
                in_liquid: false,
            }),
        );
        let outcome = press(&mut features, &mut world, command, now);
        assert!(outcome.result.unwrap().is_none());
        assert_eq!(outcome.sent, []);
        assert!(!world.inventory.bandage_stock_pending());
        assert_eq!(world.posture.current(), Some(PostureState::Standing));
    }
}

#[test]
fn p99_other_bandage_keeps_actor_posture_and_stock_prerequisites() {
    for case in 0..8 {
        let (mut features, mut world) = fixture();
        match case {
            0 => {
                *world.admitted.write(&super::super::OWNER) = None;
            }
            1 => {
                *world.own_spawn = Some(8);
            }
            2 => {
                world.posture.observed(PostureState::Lying);
            }
            3 => {
                world.posture.observed(PostureState::from(255));
            }
            4 => {
                observe(
                    ServerProtocol::Project1999,
                    &mut features,
                    &mut world,
                    InventoryUpdate::BandageStockUncertain(vec![InventorySlot(22)]),
                );
            }
            5 => {
                let mut empty = stack(22, 0);
                empty.rules.item_type = bind_wound::BANDAGE;
                observe(
                    ServerProtocol::Project1999,
                    &mut features,
                    &mut world,
                    InventoryUpdate::Snapshot(vec![empty]),
                );
            }
            6 => {
                let moving = bandage_walk(
                    ServerProtocol::Project1999,
                    &mut features,
                    &mut world,
                    Instant::now() + Duration::from_millis(50),
                );
                assert!(moving.result.unwrap().is_none());
                assert_eq!(world.body.stop_pending(), Some(true));
            }
            _ => {
                let mut moved = world.inventory.items()[&InventorySlot(22)].clone();
                moved.slot = InventorySlot::CURSOR;
                observe(
                    ServerProtocol::Project1999,
                    &mut features,
                    &mut world,
                    InventoryUpdate::Prediction(vec![moved]),
                );
            }
        }
        let now = Instant::now();
        let command = bind(&world, now);
        let outcome = press(&mut features, &mut world, command, now);
        assert!(outcome.result.unwrap().is_none());
        assert_eq!(outcome.sent, []);
        assert!(!world.inventory.bandage_stock_pending());
    }
}

#[test]
fn p99_other_bandage_expiry_keeps_result_custody_across_stock_recovery_and_retarget() {
    let (mut features, mut world) = fixture();
    let now = Instant::now();
    let command = bind(&world, now);
    let sent = press(&mut features, &mut world, command, now);
    assert!(sent.result.unwrap().is_none());
    assert_eq!(
        sent.sent,
        [bind_wound::encode(46), testing::bandage_kneel()]
    );
    for body in [
        vec![0; 8],
        vec![0, 0, 0, 0, 3, 0, 0, 0],
        vec![0, 0, 0, 0, 2, 0, 0, 0],
        vec![0; 7],
    ] {
        let received = reply(&mut features, &mut world, &body);
        assert!(received.result.unwrap().is_none());
        assert_eq!(world.posture.current(), Some(PostureState::Bandaging));
        assert!(world.inventory.bandage_stock_pending());
    }
    let mut deletion = 22_i32.to_le_bytes().to_vec();
    deletion.extend([0xff; 8]);
    testing::run(|out| {
        hear(
            eq_network_game::message::titanium(0x4d81, &deletion),
            &mut features,
            &mut world,
            out,
            true,
        )
    })
    .result
    .unwrap();
    assert!(!world.inventory.bandage_stock_pending());
    assert_eq!(
        world.inventory.items()[&InventorySlot(22)].stack_count,
        Some(1)
    );
    select(&mut features, &mut world, Some(7));
    let later = now + Duration::from_secs(13);
    let expired = testing::run(|out| {
        out.now = later;
        features.tick(later, &mut world, out)?;
        settle(&mut features, &mut world, out, true)
    });
    assert!(expired.result.unwrap().is_none());
    assert!(expired.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::BindWound(BindWoundUpdate::Unconfirmed {
            stock_uncertain: false
        }))
    )));
    let command = bind(&world, later);
    let held = press(&mut features, &mut world, command, later);
    assert!(held.result.unwrap().is_none());
    assert_eq!(held.sent, []);
    assert!(held.events.iter().any(|event| matches!(event, ClientEvent::World(WorldEvent::AbilityAnswer(Admitted { event: AbilityAnswer::Refused { reason, .. }, .. })) if reason.starts_with("No answer from the server about that bandage"))));
    let late = reply(&mut features, &mut world, &[0, 0, 0, 0, 8, 0, 0, 0]);
    assert!(late.result.unwrap().is_none());
    let command = bind(&world, later);
    let retry = press(&mut features, &mut world, command, later);
    assert!(retry.result.unwrap().is_none());
    assert_eq!(
        retry.sent,
        [bind_wound::encode(7), testing::bandage_kneel()]
    );
}

#[test]
fn p99_a_bandage_without_its_reply_or_stock_record_can_go_again_without_zoning() {
    for (replied, limit, given_up) in [(false, 13, 24), (true, 5, 12)] {
        let (mut features, mut world) = fixture();
        let now = Instant::now();
        let command = bind(&world, now);
        press(&mut features, &mut world, command, now)
            .result
            .unwrap();
        if replied {
            reply(&mut features, &mut world, &[0, 0, 0, 0, 8, 0, 0, 0])
                .result
                .unwrap();
        }
        let tick = |features: &mut Features, world: &mut World, seconds| {
            let later = now + Duration::from_secs(seconds);
            testing::run(|out| {
                out.now = later;
                features.tick(later, world, out)?;
                settle(features, world, out, true)
            })
            .result
            .unwrap();
            later
        };
        // The player may act, but the bandage may yet be taken.
        let later = tick(&mut features, &mut world, limit);
        assert_eq!(world.posture.current(), Some(PostureState::Standing));
        assert!(!world.inventory.bandage_stock_pending());
        assert!(world.inventory.bandage_stock_uncertain(InventorySlot(22)));
        let command = bind(&world, later);
        assert_eq!(press(&mut features, &mut world, command, later).sent, []);
        // The server was heard from and never said so: it took none.
        tick(&mut features, &mut world, limit + 3);
        let later = tick(&mut features, &mut world, given_up);
        assert!(!world.inventory.bandage_placement_unconfirmed());
        assert_eq!(
            world.inventory.items()[&InventorySlot(22)].stack_count,
            Some(2)
        );
        let command = bind(&world, later);
        assert_eq!(
            press(&mut features, &mut world, command, later).sent,
            [bind_wound::encode(46), testing::bandage_kneel()]
        );
    }
}

#[test]
fn p99_other_bandage_kneel_echo_preserves_the_stand_on_reply() {
    use eq_network_game::command::{titanium_posture, Posture};

    let (mut features, mut world) = fixture();
    let now = Instant::now();
    let command = bind(&world, now);
    let sent = press(&mut features, &mut world, command, now);
    assert!(sent.result.unwrap().is_none());
    assert_eq!(
        sent.sent,
        [bind_wound::encode(46), testing::bandage_kneel()]
    );
    select(&mut features, &mut world, Some(7));

    // The same wire posture represents both looting and a bandage kneel.
    world.posture.observed(PostureState::from(105_u32));
    assert_eq!(world.posture.current(), Some(PostureState::Bandaging));
    let late = reply(&mut features, &mut world, &[0, 0, 0, 0, 8, 0, 0, 0]);
    assert!(late.result.unwrap().is_none());
    assert_eq!(late.sent, [titanium_posture(7, Posture::Standing).unwrap()]);
    assert_eq!(world.posture.current(), Some(PostureState::Standing));
    assert!(!world.inventory.bandage_stock_pending());
}

#[test]
fn p99_other_bandage_late_reply_preserves_changed_actor_or_posture() {
    for replaced_actor in [false, true] {
        let (mut features, mut world) = fixture();
        let now = Instant::now();
        let command = bind(&world, now);
        let sent = press(&mut features, &mut world, command, now);
        assert!(sent.result.unwrap().is_none());
        assert_eq!(
            sent.sent,
            [bind_wound::encode(46), testing::bandage_kneel()]
        );
        select(&mut features, &mut world, Some(7));
        if replaced_actor {
            *world.own_spawn = Some(8);
        } else {
            world.posture.observed(PostureState::Sitting);
            assert_eq!(world.posture.current(), Some(PostureState::Sitting));
        }
        let late = reply(&mut features, &mut world, &[0, 0, 0, 0, 8, 0, 0, 0]);
        assert!(late.result.unwrap().is_none());
        assert_eq!(late.sent, []);
        assert_eq!(
            world.posture.current(),
            Some(if replaced_actor {
                PostureState::Bandaging
            } else {
                PostureState::Sitting
            })
        );
        assert_eq!(world.inventory.bandage_stock_pending(), replaced_actor);
    }
}

#[derive(Default)]
struct FailedSend {
    attempted: Vec<eq_network_game::command::EncodedCommand>,
}

impl super::super::super::feature::Sink for FailedSend {
    fn send(&mut self, packet: &eq_network_game::command::EncodedCommand) -> Result<()> {
        self.attempted.push(packet.clone());
        anyhow::bail!("fixture send failed")
    }
    fn send_unreliable(
        &mut self,
        _packet: &eq_network_game::command::EncodedCommand,
    ) -> Result<()> {
        anyhow::bail!("fixture unreliable send failed")
    }
    fn last_received_seconds(&self) -> u64 {
        0
    }
}

#[test]
fn p99_other_bandage_failed_send_acquires_no_stock_or_posture() {
    let (mut features, mut world) = fixture();
    let now = Instant::now();
    let command = bind(&world, now);
    let mut sink = FailedSend::default();
    let failed = testing::run(|out| {
        let mut request = Out {
            now,
            sink: &mut sink,
            log: &mut *out.log,
            wire: out.wire,
            sender: out.sender,
        };
        apply_commands(&[command], &mut features, &mut world, &mut request, true)
    });
    assert!(failed.result.is_err());
    assert_eq!(sink.attempted, [bind_wound::encode(46)]);
    assert_eq!(world.posture.current(), Some(PostureState::Standing));
    assert!(!world.inventory.bandage_stock_pending());
    assert_eq!(
        world.inventory.items()[&InventorySlot(22)].stack_count,
        Some(2)
    );
    assert!(!failed.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(
            WorldEvent::BindWound(_)
                | WorldEvent::AbilityAnswer(Admitted {
                    event: AbilityAnswer::Used { .. },
                    ..
                })
        )
    )));
}
