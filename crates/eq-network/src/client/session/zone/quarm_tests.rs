//! The Quarm feature assembly, using synthetic state and an in-memory wire.
mod spells;

/// Whether the session told of a movement sample it sent without refusing it.
fn sent_unrefused(events: &[ClientEvent]) -> bool {
    events.iter().any(|event| {
        matches!(
            event,
            ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
                event: MotionAnswer::Sent { refused: None, .. },
                ..
            }))
        )
    })
}

#[test]
fn only_quarms_death_bind_path_classifies_death_and_stale_notices_do_not() {
    for protocol in [ServerProtocol::Quarm, ServerProtocol::Takp] {
        let server = servers::server_type(protocol);
        let (_, mut world) = admitted();
        let mut features = Features::new(server, "Tester", AutoEat::default());
        *world.zone = (2, 0);
        testing::run_on(server.wire(), |out| features.admitted(&mut world, out))
            .result
            .unwrap();
        world.take_news();
        let offer = eq_network_game::zoning::ZoneOffer {
            zone_id: 2,
            instance_id: 0,
            position: Position::default(),
            reason: 0,
            to_bind: protocol == ServerProtocol::Takp,
            solicited: true,
        };
        let output = testing::run_on(server.wire(), |out| {
            hear(
                vec![
                    Message::Event(WorldEvent::ZoningAnswer(Admitted {
                        session_id: 999,
                        event: ZoningAnswer::DeathBind,
                    })),
                    Message::ZoneOffer(offer),
                ],
                &mut features,
                &mut world,
                out,
                true,
            )
        });
        output.result.unwrap();
        assert!(!world.lifecycle.is_dead());
        assert!(output.events.iter().all(|event| !matches!(
            event,
            ClientEvent::World(WorldEvent::ZoningAnswer(Admitted {
                session_id: 5,
                event: ZoningAnswer::DeathBind
            }))
        )));
    }
}

#[test]
fn quarm_death_bind_without_a_death_packet_notifies_before_transfer_and_follows_approval() {
    use eq_network_game::zoning::ZoneAnswer;
    for packet_first in [false, true] {
        let server = servers::server_type(ServerProtocol::Quarm);
        let (mut features, mut world) = admitted();
        *world.zone = (2, 0);
        let mut body = [0; 152];
        body[132..136].copy_from_slice(&2u32.to_le_bytes());
        let offer = eq_network_game::quarm::to_bind(&body).unwrap();
        let mut messages = Vec::new();
        if packet_first {
            messages.push(Message::Event(WorldEvent::Death(Death {
                spawn_id: 7,
                killer_id: 8,
                corpse_id: 7,
                bind_zone_id: 0,
                killing_blow: None,
                corpse_name: None,
            })));
        }
        messages.push(Message::ZoneOffer(offer.clone()));
        messages.push(Message::ZoneOffer(offer.clone()));
        let output = testing::run_on(server.wire(), |out| {
            hear(messages, &mut features, &mut world, out, true)
        });
        output.result.unwrap();
        assert!(world.lifecycle.is_dead());
        assert!(world.lifecycle.blocks_motion());
        assert_eq!(world.lifecycle.pending(), Some(&offer));
        assert_eq!(
            output.sent.len(),
            1,
            "duplicate offer sends no second request"
        );
        let deaths: Vec<_> = output
            .events
            .iter()
            .enumerate()
            .filter_map(|(index, event)| {
                matches!(
                    event,
                    ClientEvent::World(
                        WorldEvent::Death(_)
                            | WorldEvent::ZoningAnswer(Admitted {
                                event: ZoningAnswer::DeathBind,
                                ..
                            })
                    )
                )
                .then_some(index)
            })
            .collect();
        assert_eq!(deaths.len(), 1);
        assert_eq!(
            output
                .events
                .iter()
                .filter(|event| matches!(
                    event,
                    ClientEvent::World(WorldEvent::ZoningAnswer(Admitted {
                        event: ZoningAnswer::DeathBind,
                        ..
                    }))
                ))
                .count(),
            usize::from(!packet_first)
        );
        let transfer = output
            .events
            .iter()
            .position(|event| matches!(event, ClientEvent::World(WorldEvent::ZoneTransfer(_))))
            .unwrap();
        assert!(deaths[0] < transfer);
        let answer = Message::ZoneAnswer(ZoneAnswer {
            character: "Tester".into(),
            zone_id: 185,
            instance_id: 0,
            position: None,
            success: 1,
        });
        let output = testing::run_on(server.wire(), |out| {
            hear(vec![answer], &mut features, &mut world, out, true)
        });
        output.result.unwrap();
        assert!(world.lifecycle.departing());
        assert_eq!(output.sent.len(), 2);
        let output = testing::run_on(server.wire(), |out| {
            hear(
                vec![Message::ZoneOffer(offer)],
                &mut features,
                &mut world,
                out,
                true,
            )
        });
        output.result.unwrap();
        assert_eq!(output.sent, Vec::new());
    }
}

use super::super::feature::testing;
use super::*;
use crate::client::ServerProtocol;
use eq_network_game::command::PostureCommand;
use eq_network_game::movement::MotionAnswer;
use eq_network_game::movement::MotionCommand;
use eq_network_game::zoning::ZoningAnswer;
use eq_network_game::{
    food::AutoEat,
    inventory::InventoryUpdate,
    movement::{MovementMode, MovementRequest, StepCommand},
    world::{Capability, Position, WorldEvent},
    zoning::{BindPoint, Death},
};
use eq_network_game::{stamp::Admitted, targets::TargetAnswer};
use eq_network_game::{stamp::Stamp, targets::TargetCommand};

fn admitted() -> (Features, World) {
    let server = servers::server_type(ServerProtocol::Quarm);
    let mut features = Features::new(server, "Tester", AutoEat::default());
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    let mut player = testing::player(7);
    (player.run_speed, player.walk_speed, player.level) = (0.7, 0.46, 50);
    world.player.admit(player);
    *world.admitted.write(&super::OWNER) = Some(Instant::now());
    features
        .admit(
            &Message::Event(WorldEvent::Inventory(InventoryUpdate::Snapshot(vec![]))),
            &mut world,
            Instant::now(),
        )
        .unwrap();
    testing::run_on(server.wire(), |out| features.admitted(&mut world, out))
        .result
        .unwrap();
    (features, world)
}

#[test]
fn quarm_targets_visible_spawns_and_follows_server_changes_without_attacking() {
    use eq_network_game::world::SpawnKind;
    let server = servers::server_type(ServerProtocol::Quarm);
    let (mut features, mut world) = admitted();
    assert!(features.capabilities().contains(&Capability::Targeting));
    assert!(features.capabilities().contains(&Capability::Combat));
    world.spawns.insert(testing::spawn(8, SpawnKind::Npc));
    let mut hidden = testing::spawn(9, SpawnKind::Npc);
    hidden.invisible = true;
    world.spawns.insert(hidden);
    for (request_id, spawn_id) in (1..).zip([Some(7), Some(8), None]) {
        let output = testing::run_on(server.wire(), |out| {
            features.handle(
                &ClientCommand::Target(Stamp::now(5).on(TargetCommand::Select {
                    request_id,
                    spawn_id,
                    expected_pet: None,
                })),
                &mut world,
                out,
            )
        });
        assert!(output.result.unwrap());
        assert_eq!(output.sent.len(), 1);
        assert_eq!(output.sent[0].opcode, 0x6241);
        assert_eq!(output.sent[0].body, spawn_id.unwrap_or(0).to_le_bytes());
        assert_eq!(**world.target, spawn_id);
    }
    for (request_id, spawn_id) in (4..).zip([9, 10]) {
        let output = testing::run_on(server.wire(), |out| {
            features.handle(
                &ClientCommand::Target(Stamp::now(5).on(TargetCommand::Select {
                    request_id,
                    spawn_id: Some(spawn_id),
                    expected_pet: None,
                })),
                &mut world,
                out,
            )
        });
        assert!(output.result.unwrap());
        assert_eq!(output.sent.len(), 0);
        assert_eq!(**world.target, None);
        assert!(output.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::TargetAnswer(Admitted {
                event: TargetAnswer::Rejected { .. },
                ..
            }))
        )));
    }
    let output = testing::run_on(server.wire(), |out| {
        features.observe(
            &Message::Event(WorldEvent::Target(Some(7))),
            &mut world,
            out,
        )
    });
    output.result.unwrap();
    assert_eq!(**world.target, Some(7));
    assert_eq!(output.sent.len(), 0);
}

#[test]
fn quarm_moves_and_jumps_with_eqmac_packets_and_obeys_corrections() {
    let server = servers::server_type(ServerProtocol::Quarm);
    let (mut features, mut world) = admitted();
    assert!(features.capabilities().contains(&Capability::Moving));
    assert!(features.capabilities().contains(&Capability::Inventory));
    let mut position = world.body.position().unwrap();
    let report = ClientCommand::Motion(Stamp::now(5).on(MotionCommand::SpeedInputs {
        revision: 1,
        report_id: 1,
        state: eq_network_game::movement::SpeedInputState::Ready(
            eq_network_game::movement::SpeedInputs {
                eqmac_fatigue: None,
                rate: 0,
                weight: 0,
                capacity: 100,
            },
        ),
    }));
    let output = testing::run_on(server.wire(), |out| {
        features.handle(&report, &mut world, out)
    });
    assert!(output.result.unwrap());
    // Leave a physics step between calibration and input without sleeping.
    let motion = world.body.motion_mut().unwrap();
    let calibration = motion.calibration().unwrap();
    // A change in place keeps the stamps, so start afresh to backdate them.
    motion.withdraw();
    motion
        .calibrate(
            calibration,
            Instant::now()
                .checked_sub(Duration::from_millis(200))
                .unwrap(),
        )
        .unwrap();
    // A small same-position heading update does not depend on wall-clock
    // displacement allowances and must use the Mac wire, not Titanium's.
    position.heading = 2.0;
    let output = testing::run_on(server.wire(), |out| {
        features.handle(
            &ClientCommand::Step(
                Stamp {
                    session_id: 5,
                    created: out.now,
                }
                .on(StepCommand::Move(MovementRequest {
                    mode: MovementMode::Forward,
                    heading: eq_network_game::movement::HeadingUpdate::Rate,
                    position,
                    support: None,
                    vertical_speed: None,
                    history: None,
                    asked: true,
                    deflected: false,
                })),
            ),
            &mut world,
            out,
        )
    });
    assert!(output.result.unwrap());
    assert!(sent_unrefused(&output.events), "{:?}", output.events);
    assert_eq!(output.unreliable.len(), 1);
    assert_eq!(output.unreliable[0].opcode, 0xf340);
    assert_eq!(output.unreliable[0].body.len(), 15);
    assert_eq!(&output.unreliable[0].body[..2], &7u16.to_le_bytes());
    let output = testing::run_on(server.wire(), |out| {
        features.handle(
            &ClientCommand::Posture(Stamp::now(5).on(PostureCommand::Jump {
                posture: eq_network_game::command::JumpPosture::Keep,
            })),
            &mut world,
            out,
        )
    });
    assert!(output.result.unwrap());
    assert_eq!(output.sent.len(), 1);
    assert_eq!(output.sent[0].opcode, 0x2040);
    assert_eq!(output.sent[0].body, Vec::<u8>::new());
    let corrected = Position {
        x: 15.0,
        y: -6.0,
        z: 2.5,
        heading: 32.0,
    };
    let output = testing::run_on(server.wire(), |out| {
        features.observe(
            &Message::Event(WorldEvent::Position {
                spawn_id: 7,
                position: corrected,
                velocity: [0.0; 3],
                forward: 0.0,
                turn: 0.0,
            }),
            &mut world,
            out,
        )
    });
    output.result.unwrap();
    assert_eq!(world.body.position(), Some(corrected));
    assert_eq!(world.player.as_ref().unwrap().position, corrected);
}

#[test]
fn quarm_still_reports_death_when_a_bind_arrives_during_an_ordinary_transfer() {
    use eq_network_game::{message::eqmac, quarm, zoning::ZoneAnswer};
    let server = servers::server_type(ServerProtocol::Quarm);
    let (mut features, mut world) = admitted();
    *world.zone = (4, 0);
    let mut receive = |messages| {
        testing::run_on(server.wire(), |out| {
            hear(messages, &mut features, &mut world, out, true)
        })
    };
    let mut movement = [0; 24];
    movement[0] = 8;
    let first = receive(eqmac(quarm::ZONE_CHANGE_REQUEST, &movement));
    assert!(first.result.unwrap().is_none());
    assert_eq!(first.sent.len(), 1);
    let mut bind = [0; 152];
    bind[132] = 2;
    let later = receive(eqmac(quarm::ZONE_TO_BIND, &bind));
    assert!(later.result.unwrap().is_none());
    assert_eq!(later.sent, []);
    assert_eq!(
        later
            .events
            .iter()
            .filter(|event| matches!(
                event,
                ClientEvent::World(WorldEvent::ZoningAnswer(Admitted {
                    session_id: 5,
                    event: ZoningAnswer::DeathBind
                }))
            ))
            .count(),
        1
    );
    assert!(!later
        .events
        .iter()
        .any(|event| matches!(event, ClientEvent::World(WorldEvent::ZoneTransfer(_)))));
    let refused = receive(vec![Message::ZoneAnswer(ZoneAnswer {
        character: "Tester".into(),
        zone_id: 8,
        instance_id: 0,
        position: None,
        success: -2,
    })]);
    assert!(refused.result.unwrap().is_none());
    assert_eq!(refused.sent, []);
    assert!(world.lifecycle.pending().is_none());
    assert!(world.lifecycle.is_dead());
    assert!(world.lifecycle.blocks_motion());
}

#[test]
fn quarm_keeps_the_bind_request_when_the_server_sends_the_player_home_too() {
    use eq_network_game::{message::eqmac, quarm::ZONE_TO_BIND, zoning::ZoneAnswer};
    let server = servers::server_type(ServerProtocol::Quarm);
    let (mut features, mut world) = admitted();
    *world.zone = (4, 0);
    let bind = BindPoint {
        zone_id: 2,
        position: Position::default(),
    };
    let first = testing::run_on(server.wire(), |out| {
        let messages = vec![
            Message::Bind(bind),
            Message::Event(WorldEvent::Death(Death {
                spawn_id: 7,
                killer_id: 8,
                corpse_id: 7,
                bind_zone_id: 2,
                killing_blow: None,
                corpse_name: None,
            })),
        ];
        assert!(hear(messages, &mut features, &mut world, out, true)?.is_none());
        features.tick(out.now, &mut world, out)
    });
    first.result.unwrap();
    assert_eq!(first.sent.len(), 1);
    assert_eq!(first.sent[0].opcode, 0xa340);
    assert_eq!(bind.offer().reason, 10);
    assert_eq!(world.lifecycle.pending(), Some(&bind.offer()));

    let mut body = [0; 152];
    body[132] = 2;
    let second = testing::run_on(server.wire(), |out| {
        hear(
            eqmac(ZONE_TO_BIND, &body),
            &mut features,
            &mut world,
            out,
            true,
        )
    });
    assert!(second.result.unwrap().is_none());
    assert_eq!(second.sent, []);
    assert!(!second.events.iter().any(|e| matches!(
        e,
        ClientEvent::World(
            WorldEvent::ZoneTransfer(_)
                | WorldEvent::ZoningAnswer(Admitted {
                    event: ZoningAnswer::DeathBind,
                    ..
                })
        )
    )));
    assert_eq!(world.lifecycle.pending(), Some(&bind.offer()));
    assert!(world.lifecycle.is_dead());

    let answer = Message::ZoneAnswer(ZoneAnswer {
        character: "Tester".into(),
        zone_id: 2,
        instance_id: 0,
        position: None,
        success: 1,
    });
    let approved = testing::run_on(server.wire(), |out| {
        hear(vec![answer], &mut features, &mut world, out, true)
    });
    assert!(approved.result.unwrap().is_none());
    assert_eq!(world.lifecycle.departing_to(), Some((2, 0)));
}

#[test]
fn quarm_server_reported_death_stops_motion_and_requests_the_saved_bind() {
    let server = servers::server_type(ServerProtocol::Quarm);
    let (mut features, mut world) = admitted();
    let bind = BindPoint {
        zone_id: 2,
        position: Position {
            x: 4.0,
            y: 5.0,
            z: 6.0,
            heading: 0.0,
        },
    };
    let output = testing::run_on(server.wire(), |out| -> Result<()> {
        features.observe(&Message::Bind(bind), &mut world, out)?;
        features.observe(
            &Message::Event(WorldEvent::Death(Death {
                spawn_id: 7,
                killer_id: 8,
                corpse_id: 7,
                bind_zone_id: 0,
                killing_blow: None,
                corpse_name: None,
            })),
            &mut world,
            out,
        )
    });
    output.result.unwrap();
    assert!(world.lifecycle.is_dead());
    assert!(world.lifecycle.blocks_motion());
    assert!(world.lifecycle.pending().is_none());
    let output = testing::run_on(server.wire(), |out| {
        features.tick(Instant::now() + Duration::from_secs(10), &mut world, out)
    });
    output.result.unwrap();
    assert_eq!(world.lifecycle.pending(), Some(&bind.offer()));
    assert_eq!(output.sent.len(), 1);
    assert_eq!(output.sent[0].opcode, 0xa340);
    assert_eq!(output.sent[0].body.len(), 76);
    let output = testing::run_on(server.wire(), |out| {
        features.tick(Instant::now() + Duration::from_secs(11), &mut world, out)
    });
    output.result.unwrap();
    assert_eq!(output.sent.len(), 0);
}
