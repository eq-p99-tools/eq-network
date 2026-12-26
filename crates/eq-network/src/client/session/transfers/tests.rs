use super::super::feature::testing;
use super::*;
use eq_network_game::movement::MotionAnswer;
use eq_network_game::movement::{DiagonalRates, MotionSession};
use eq_network_game::server_rules::Server;

#[test]
fn a_server_move_within_the_zone_keeps_its_wire_values() {
    use crate::client::{ClientConfig, ServerProtocol};
    let mut config = ClientConfig::new("Example", "Example", "Example", "Tester");
    config.local_only = true;
    config.protocol = ServerProtocol::EqEmu;
    let here = Position {
        x: 12.0,
        y: -4.0,
        z: 3.0,
        heading: 64.0,
    };
    let mut world = World::for_zone(5, &config);
    world
        .body
        .admit(MotionSession::new(5, 7, here, Instant::now()).unwrap());
    world.player.admit(testing::player(7));
    *world.zone = (2, 0);
    *world.admitted = Some(Instant::now());
    let mut transfers = Transfers::new("Tester", Home::Offered);

    // These finite values happen to equal the separate zone-point
    // sentinels. The explicit move must preserve their wire meaning.
    let mut packet = [0; 24];
    packet[..2].copy_from_slice(&2u16.to_le_bytes());
    for (offset, value) in [(4, 72.0f32), (8, 999_999.0), (12, 8.0), (16, 999.0)] {
        packet[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    packet[20..24].copy_from_slice(&1u32.to_le_bytes());
    let offer = zoning::offer(zoning::MOVE_OPCODE, &packet).unwrap();
    let arrival =
        testing::run(|out| transfers.observe(&Message::ZoneOffer(offer), &mut world, out));
    arrival.result.unwrap();
    assert_eq!(arrival.sent, []);
    let landing = Position {
        x: 999_999.0,
        y: 72.0,
        z: 8.0,
        heading: 999.0,
    };
    assert_eq!(world.body.position(), Some(landing));
    // No withdrawal here: the motion feature hears the relocation next
    // and keeps a grant in force.
    assert!(arrival.events.is_empty());
    assert!(
        matches!(world.take_news().as_slice(), [Message::Event(WorldEvent::SameZoneRelocated(arrival))]
        if arrival.session_id == 5 && arrival.spawn_id == 7 && arrival.position == landing)
    );
    assert!(world.lifecycle.pending().is_none());
}

/// The Mac programs' and `RoF2`'s same-zone lines are unread: they stay
/// refused, as before 6.640.
#[test]
fn mac_and_rof2_same_zone_lines_stay_refused() {
    use crate::client::{ClientConfig, ServerProtocol};
    for protocol in [
        ServerProtocol::Quarm,
        ServerProtocol::Takp,
        ServerProtocol::EqEmuRof2,
    ] {
        let mut config = ClientConfig::new("Example", "Example", "Example", "Tester");
        config.protocol = protocol;
        let here = Position {
            x: 12.0,
            y: -4.0,
            z: 3.0,
            heading: 64.0,
        };
        let mut world = World::for_zone(5, &config);
        world
            .body
            .admit(MotionSession::new(5, 7, here, Instant::now()).unwrap());
        world.player.admit(testing::player(7));
        *world.zone = (2, 0);
        *world.admitted = Some(Instant::now());
        let mut transfers = Transfers::new("Tester", Home::Offered);
        let cross = ClientCommand::Zoning(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(ZoningCommand::CrossLine {
                destination: zoning::ZoneLineDestination::Absolute {
                    zone_id: 2,
                    position: Position::default(),
                },
                position: here,
            }),
        );
        let trigger = testing::run(|out| transfers.handle(&cross, &mut world, out));
        trigger.result.unwrap();
        assert_eq!(trigger.sent, [], "{protocol:?}");
        assert!(
            matches!(
                trigger.events.as_slice(),
                [ClientEvent::World(WorldEvent::ZoningAnswer(Admitted {
                    session_id: 5,
                    event: ZoningAnswer::LineRejected { .. }
                }))]
            ),
            "{protocol:?}"
        );
        assert_eq!(world.body.position(), Some(here));
    }
}

#[test]
fn p99_pad_checks_installed_entry_and_submits_only_ordinary_positions() {
    same_zone_line_checks_installed_entry_and_lands_locally(
        crate::client::ServerProtocol::Project1999,
        false,
    );
}

/// Titanium's 0x48aaa6 places the player itself on any server (read
/// same-zone zone line, 6.640), local `EQEmu` included.
#[test]
fn a_local_eqemu_same_zone_line_lands_locally_as_the_program_does() {
    same_zone_line_checks_installed_entry_and_lands_locally(
        crate::client::ServerProtocol::EqEmu,
        true,
    );
}

#[allow(
    clippy::too_many_lines,
    reason = "Keeps the pad route, gate and packet assertions together"
)]
fn same_zone_line_checks_installed_entry_and_lands_locally(
    protocol: crate::client::ServerProtocol,
    local_only: bool,
) {
    use crate::client::{ClientConfig, InstalledZoneBoundaries};
    use eq_network_game::movement::{
        MotionCalibration, MovementMode, MovementRequest, UpdateGate, POSITION_OPCODE,
        TITANIUM_FLAGS,
    };

    #[derive(Debug)]
    struct Boundaries {
        from: Position,
        to: Position,
    }

    impl InstalledZoneBoundaries for Boundaries {
        fn entered(
            &self,
            zone: &str,
            from: Position,
            to: Position,
        ) -> Option<zoning::ZoneLineDestination> {
            (zone == "example" && from == self.from && to == self.to)
                .then_some(zoning::ZoneLineDestination::Reference(7))
        }
    }

    let start = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
    let from = Position {
        y: 3.0,
        heading: 64.0,
        ..Position::default()
    };
    let entry = Position { x: 0.5, ..from };
    let landing = Position {
        x: -20.0,
        z: 6.0,
        ..entry
    };
    let mut config = ClientConfig::new("Example", "Example", "Example", "Tester");
    config.protocol = protocol;
    config.local_only = local_only;
    config.installed_zone_boundaries = Some(std::sync::Arc::new(Boundaries { from, to: entry }));
    let mut world = World::for_zone(5, &config);
    *world.zone = (42, 3);
    *world.zone_name = "example".to_owned();
    *world.admitted = Some(start);
    world.player.admit(testing::player(7));
    let mut motion = MotionSession::new(5, 7, from, start)
        .unwrap()
        .with_gate(Some(UpdateGate::Flagged {
            pack: |sample| sample.packet(),
            rule: TITANIUM_FLAGS,
        }));
    motion
        .calibrate(
            MotionCalibration {
                swim_backward_units_per_second: None,
                swim: None,
                units_per_second: 6.0,
                velocity_scale: 0.05,
                animation: 12,
                walk: None,
                strafe: None,
                backward: None,
                diagonal: DiagonalRates::default(),
            },
            start,
        )
        .unwrap();
    let moved = start + Duration::from_millis(300);
    motion
        .send_move_sample(
            (Stamp {
                session_id: 5,
                created: moved,
            }
            .on(MovementRequest::new(MovementMode::Forward, entry)))
            .as_ref(),
            moved,
            |_| Ok(()),
        )
        .unwrap();
    world.body.admit(motion);

    let mut transfers = Transfers::new("Tester", Home::Offered);
    let mut points = [0; 28];
    points[..4].copy_from_slice(&1u32.to_le_bytes());
    points[4..8].copy_from_slice(&7u32.to_le_bytes());
    for (offset, value) in [(8, 1_000_000.0_f32), (12, -20.0), (16, 6.0), (20, 513.0)] {
        points[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    points[24..26].copy_from_slice(&42u16.to_le_bytes());
    points[26..28].copy_from_slice(&3u16.to_le_bytes());
    transfers.points = zoning::ZonePoints::decode(&points).unwrap();
    let crossing = ClientCommand::Zoning(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(ZoningCommand::CrossLine {
            destination: zoning::ZoneLineDestination::Reference(7),
            position: entry,
        }),
    );
    *world.zone_name = "different".to_owned();
    let refused = testing::run(|out| transfers.handle(&crossing, &mut world, out));
    refused.result.unwrap();
    assert_eq!(refused.sent, []);
    assert!(matches!(
        refused.events.as_slice(),
        [ClientEvent::World(WorldEvent::ZoningAnswer(Admitted {
            event: ZoningAnswer::LineRejected { .. },
            ..
        }))]
    ));
    *world.zone_name = "example".to_owned();
    let crossed = testing::run(|out| transfers.handle(&crossing, &mut world, out));
    crossed.result.unwrap();
    let [packet] = crossed.sent.as_slice() else {
        panic!("expected one entry report");
    };
    assert_eq!(packet.opcode, POSITION_OPCODE);
    assert_eq!(packet.body.len(), 36);
    assert_eq!(&packet.body[..4], &[7, 0, 1, 0]);
    assert_eq!(&packet.body[24..28], &entry.x.to_le_bytes());
    assert!(crossed.events.is_empty());
    assert!(matches!(
        world.take_news().as_slice(),
        [Message::Event(WorldEvent::LocalPadCrossed(pad))]
            if pad.entry == entry && pad.landing == landing && pad.session_id == 5
    ));
    assert_eq!(world.body.position(), Some(landing));
    assert_eq!(world.player.as_ref().unwrap().position, landing);
    let repeated = testing::run(|out| transfers.handle(&crossing, &mut world, out));
    repeated.result.unwrap();
    assert_eq!(repeated.sent, []);
    let held = testing::run(|out| world.body.heartbeat(Instant::now(), out));
    held.result.unwrap();
    assert!(held.sent.is_empty() && held.unreliable.is_empty());
    let finish = ClientCommand::Zoning(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(ZoningCommand::FinishLocalPad {
            revision: 1,
            step: zoning::PadArrivalStep {
                floor: Some(6.0),
                stand_height: 3.75,
                vertical_speed: -12.0,
            },
        }),
    );
    let invalid = ClientCommand::Zoning(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(ZoningCommand::FinishLocalPad {
            revision: 1,
            step: zoning::PadArrivalStep {
                floor: Some(100.0),
                stand_height: 3.75,
                vertical_speed: -12.0,
            },
        }),
    );
    let refused = testing::run(|out| transfers.handle(&invalid, &mut world, out));
    refused.result.unwrap();
    assert!(refused.sent.is_empty() && refused.unreliable.is_empty());
    assert!(refused.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::ZoningAnswer(Admitted {
            session_id: 5,
            event: ZoningAnswer::LocalPadRefused { revision: 1, .. }
        }))
    )));
    assert_eq!(world.body.position(), Some(landing));
    let finished = testing::run(|out| transfers.handle(&finish, &mut world, out));
    finished.result.unwrap();
    assert!(finished.sent.is_empty() && finished.unreliable.is_empty());
    let following = Position { z: 9.75, ..landing };
    assert_eq!(world.body.position(), Some(following));
    assert_eq!(world.player.as_ref().unwrap().position, following);
    assert!(
        matches!(world.take_news().as_slice(), [Message::Event(WorldEvent::LocalPadCompleted(pad))] if pad.position == following)
    );
    let duplicate = testing::run(|out| transfers.handle(&finish, &mut world, out));
    duplicate.result.unwrap();
    assert!(duplicate.sent.is_empty() && duplicate.unreliable.is_empty());
    assert!(matches!(
        duplicate
            .events
            .iter()
            .find(|event| matches!(event, ClientEvent::World(_))),
        Some(ClientEvent::World(WorldEvent::ZoningAnswer(Admitted {
            session_id: 5,
            event: ZoningAnswer::LocalPadRefused { revision: 1, .. }
        })))
    ));
    assert_eq!(world.body.position(), Some(following));
    let due = testing::run(|out| {
        world
            .body
            .heartbeat(start + Duration::from_millis(1400), out)
    });
    due.result.unwrap();
    assert_eq!(due.sent, []);
    let [packet] = due.unreliable.as_slice() else {
        panic!("expected one landing report");
    };
    assert_eq!(packet.opcode, POSITION_OPCODE);
    assert_eq!(&packet.body[..4], &[7, 0, 2, 0]);
    assert_eq!(&packet.body[24..28], &following.x.to_le_bytes());
    assert_eq!(&packet.body[28..32], &following.z.to_le_bytes());
}

#[test]
fn explicit_offers_to_another_zone_or_instance_still_start_a_transfer() {
    for (zone_id, instance_id) in [(3, 0), (2, 1)] {
        let mut world = World::new(5);
        *world.zone = (2, 0);
        world.player.admit(testing::player(7));
        *world.admitted = Some(Instant::now());
        let mut transfers = Transfers::new("Tester", Home::Offered);
        let offer = zoning::ZoneOffer {
            zone_id,
            instance_id,
            position: Position {
                x: 30.0,
                y: 42.0,
                z: 3.0,
                heading: 6.0,
            },
            reason: 1,
            to_bind: false,
            solicited: true,
        };
        let answer = offer.response("Tester").unwrap();
        let result = testing::run(|out| {
            transfers.observe(&Message::ZoneOffer(offer.clone()), &mut world, out)
        });
        result.result.unwrap();
        assert_eq!(result.sent, [answer]);
        assert_eq!(world.lifecycle.pending(), Some(&offer));
        assert!(!result
            .events
            .iter()
            .any(|event| matches!(event, ClientEvent::World(WorldEvent::SameZoneRelocated(_)))));
    }
}

#[test]
fn quarm_same_zone_bind_alias_names_the_real_zone_and_duplicate_approval_is_quiet() {
    use super::super::wire::EqMac;
    for invalid in 0..10 {
        let mut world = World::new(5);
        *world.zone = (2, 0);
        world.player.admit(testing::player(7));
        *world.admitted = Some(Instant::now());
        let mut transfers = Transfers::new("Tester", Home::Asked);
        if invalid != 1 {
            transfers = transfers.under(Server::Quarm.rules());
        }
        let mut offer = zoning::BindPoint {
            zone_id: 2,
            position: Position::default(),
        }
        .offer();
        if invalid == 2 {
            offer.to_bind = false;
        }
        if invalid == 3 {
            offer.zone_id = 4;
        }
        if invalid == 6 {
            offer.solicited = false;
        }
        world.died();
        if invalid != 8 {
            world.transfer_offered(offer, Instant::now()).unwrap();
        }
        let answer = zoning::ZoneAnswer {
            character: if invalid == 4 {
                "SomeoneElse"
            } else {
                "Tester"
            }
            .into(),
            zone_id: if invalid == 7 { 186 } else { 185 },
            instance_id: u16::from(invalid == 5),
            position: None,
            success: if invalid == 9 { -1 } else { 1 },
        };
        let output = testing::run_on(&EqMac, |out| transfers.answered(&answer, &mut world, out));
        if invalid == 9 {
            output.result.unwrap();
            assert_eq!(output.sent, Vec::new());
            assert!(!world.lifecycle.departing());
            assert!(world.lifecycle.is_dead());
            continue;
        }
        if invalid != 0 && !matches!(invalid, 4 | 8) {
            // Not that stand-in: the approval stands for what it names.
            output.result.unwrap();
            assert_eq!(
                world.lifecycle.departing_to(),
                Some((answer.zone_id, answer.instance_id))
            );
            continue;
        }
        if invalid != 0 {
            assert!(output.result.is_err());
            assert_eq!(output.sent, Vec::new());
            assert!(!world.lifecycle.departing());
            continue;
        }
        output.result.unwrap();
        assert_eq!(world.lifecycle.departing_to(), Some((2, 0)));
        assert!(world.lifecycle.is_dead());
        assert_eq!(
            output.sent.len(),
            2,
            "save and departure follow validated approval"
        );
        let duplicate = testing::run_on(&EqMac, |out| {
            transfers.observe(&Message::ZoneAnswer(answer), &mut world, out)
        });
        duplicate.result.unwrap();
        assert_eq!(duplicate.sent, Vec::new());
    }
}

#[test]
fn movement_resumes_before_a_refused_transfer_is_reported() {
    let mut transfers = Transfers::new("Tester", Home::Offered);
    let mut world = World::new(5);
    let here = Position {
        x: 10.0,
        y: 20.0,
        z: 3.0,
        heading: 0.0,
    };
    world
        .body
        .admit(MotionSession::new(5, 7, here, Instant::now()).unwrap());
    world.player.admit(testing::player(7));
    *world.zone = (2, 0);
    *world.admitted = Some(Instant::now());
    let cross = ClientCommand::Zoning(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(ZoningCommand::CrossLine {
            destination: zoning::ZoneLineDestination::Absolute {
                zone_id: 4,
                position: here,
            },
            position: here,
        }),
    );
    testing::run(|out| transfers.handle(&cross, &mut world, out))
        .result
        .unwrap();
    let mut answer = world
        .lifecycle
        .pending()
        .unwrap()
        .response("Tester")
        .unwrap()
        .body;
    answer[84..88].copy_from_slice(&(-1i32).to_le_bytes());
    let answer = zoning::ZoneAnswer::titanium(&answer).unwrap();
    let outcome =
        testing::run(|out| transfers.observe(&Message::ZoneAnswer(answer), &mut world, out));
    outcome.result.unwrap();
    // The host calibrates movement again when it hears of the refusal.
    let heard = outcome
        .events
        .iter()
        .zip(&outcome.heard)
        .find(|(event, _)| {
            matches!(
                event,
                ClientEvent::World(WorldEvent::ZoningAnswer(Admitted {
                    event: ZoningAnswer::TransferRejected { .. },
                    ..
                }))
            )
        })
        .map(|(_, at)| *at)
        .unwrap();
    let calibration = eq_network_game::movement::MotionCalibration {
        swim_backward_units_per_second: None,
        swim: None,
        diagonal: DiagonalRates::default(),
        units_per_second: 6.0,
        velocity_scale: 0.05,
        animation: 12,
        backward: None,
        walk: None,
        strafe: None,
    };
    world
        .body
        .motion_mut()
        .unwrap()
        .calibrate_fresh(calibration, heard, Instant::now())
        .unwrap();
}

#[test]
fn a_zone_change_flushes_the_movement_history_first_unless_validated() {
    use eq_network_game::movement::{history, TITANIUM_UPDATE_COUNTER};
    for validated in [false, true] {
        let mut transfers = Transfers::new("Tester", Home::Offered);
        let mut world = World::new(5);
        *world.validated = validated;
        let here = Position {
            x: 10.0,
            y: 20.0,
            z: 3.0,
            heading: 0.0,
        };
        // Admitted a moment ago: the spawn's first frame is queued, far
        // younger than a report waits for.
        let admitted = Instant::now()
            .checked_sub(Duration::from_millis(200))
            .unwrap();
        world.body.admit(
            MotionSession::new(5, 7, here, admitted)
                .unwrap()
                .with_counter(TITANIUM_UPDATE_COUNTER)
                .with_history(true),
        );
        *world.zone = (2, 0);
        *world.admitted = Some(admitted);
        let cross = ClientCommand::Zoning(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(ZoningCommand::CrossLine {
                destination: zoning::ZoneLineDestination::Absolute {
                    zone_id: 4,
                    position: here,
                },
                position: here,
            }),
        );
        let outcome = testing::run(|out| transfers.handle(&cross, &mut world, out));
        outcome.result.unwrap();
        let opcodes: Vec<u16> = outcome.sent.iter().map(|packet| packet.opcode).collect();
        if validated {
            assert_eq!(opcodes, [zoning::CHANGE_OPCODE]);
        } else {
            assert_eq!(opcodes, [history::OPCODE, zoning::CHANGE_OPCODE]);
            let report = &outcome.sent[0].body;
            assert_eq!(report.len(), 17 + 1);
            let record = history::Record::decode(&report[..17]).unwrap();
            assert_eq!(
                (record.cause, record.sequence),
                (history::Cause::Collision, 0)
            );
        }
    }
}

#[test]
fn a_zone_line_asks_for_the_transfer_and_the_handoff_ends_the_session() {
    let mut transfers = Transfers::new("Tester", Home::Offered);
    let mut world = World::new(5);
    let here = Position {
        x: 10.0,
        y: 20.0,
        z: 3.0,
        heading: 0.0,
    };
    world
        .body
        .admit(MotionSession::new(5, 7, here, Instant::now()).unwrap());
    *world.zone = (2, 0);
    *world.admitted = Some(Instant::now());
    let cross = ClientCommand::Zoning(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(ZoningCommand::CrossLine {
            destination: zoning::ZoneLineDestination::Absolute {
                zone_id: 4,
                position: here,
            },
            position: here,
        }),
    );
    let outcome = testing::run(|out| transfers.handle(&cross, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(outcome.sent.len(), 1);
    assert_eq!(outcome.sent[0].opcode, zoning::CHANGE_OPCODE);
    assert!(world
        .lifecycle
        .pending()
        .is_some_and(|offer| offer.zone_id == 4));
    assert!(matches!(
        outcome.events[..],
        [
            ClientEvent::Diagnostic(_),
            ClientEvent::World(WorldEvent::ZoneTransfer(_)),
            ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
                event: MotionAnswer::State {
                    units_per_second: None,
                    ..
                },
                ..
            })),
            ClientEvent::Status(_),
        ]
    ));
    let handoff = Message::Handoff(vec![1, 2, 3]);
    let outcome = testing::run(|out| transfers.observe(&handoff, &mut world, out));
    outcome.result.unwrap();
    assert!(matches!(world.exit(), Some(ZoneExit::Direct(address)) if address == &[1, 2, 3]));
}

/// A world whose zone approved a crossing to zone 4: the player's spawn
/// 7 is departing.
fn approved(transfers: &mut Transfers) -> (World, testing::Outcome<Result<()>>) {
    approved_as(transfers, (4, 0))
}

/// The same, the approval naming this zone and instance.
fn approved_as(transfers: &mut Transfers, to: (u16, u16)) -> (World, testing::Outcome<Result<()>>) {
    let mut world = World::new(5);
    let here = Position {
        x: 10.0,
        y: 20.0,
        z: 3.0,
        heading: 0.0,
    };
    world
        .body
        .admit(MotionSession::new(5, 7, here, Instant::now()).unwrap());
    world.player.admit(testing::player(7));
    *world.zone = (2, 0);
    *world.admitted = Some(Instant::now());
    let cross = ClientCommand::Zoning(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(ZoningCommand::CrossLine {
            destination: zoning::ZoneLineDestination::Absolute {
                zone_id: 4,
                position: here,
            },
            position: here,
        }),
    );
    testing::run(|out| transfers.handle(&cross, &mut world, out))
        .result
        .unwrap();
    let mut answer = world
        .lifecycle
        .pending()
        .unwrap()
        .response("Tester")
        .unwrap()
        .body;
    answer[64..66].copy_from_slice(&to.0.to_le_bytes());
    answer[66..68].copy_from_slice(&to.1.to_le_bytes());
    answer[84..88].copy_from_slice(&1i32.to_le_bytes());
    let answer = zoning::ZoneAnswer::titanium(&answer).unwrap();
    let outcome =
        testing::run(|out| transfers.observe(&Message::ZoneAnswer(answer), &mut world, out));
    (world, outcome)
}

#[test]
fn an_approved_transfer_saves_and_departs_before_the_world() {
    let mut transfers = Transfers::new("Tester", Home::Offered);
    let (mut world, outcome) = approved(&mut transfers);
    outcome.result.unwrap();
    // The save and the departure go out, in the official client's order,
    // and the player waits for the zone.
    assert_eq!(
        outcome.sent,
        [
            zoning::titanium_save_on_zone(&zoning::Save {
                position: Some(Position {
                    x: 10.0,
                    y: 20.0,
                    z: 3.0,
                    heading: 0.0,
                }),
                vehicle: None,
            }),
            zoning::titanium_depart(7)
        ]
    );
    assert!(world.exit().is_none() && world.lifecycle.departing());
    // EQEmu's second answer changes nothing.
    let mut again = zoning::titanium_answer("Tester", (4, 0), Position::default(), 0)
        .unwrap()
        .body;
    again[84..88].copy_from_slice(&1i32.to_le_bytes());
    let again = zoning::ZoneAnswer::titanium(&again).unwrap();
    let outcome =
        testing::run_reading(|out| transfers.observe(&Message::ZoneAnswer(again), &mut world, out));
    outcome.result.unwrap();
    assert_eq!(outcome.sent.len(), 0);
    assert_eq!(testing::gaps(&outcome.events), ["skipped"]);
    assert!(world.exit().is_none() && world.lifecycle.departing());
    // The zone's logout lets the player go.
    let outcome = testing::run(|out| transfers.observe(&Message::LoggedOut, &mut world, out));
    outcome.result.unwrap();
    assert!(matches!(world.exit(), Some(ZoneExit::World)));
}

#[test]
fn the_player_leaves_for_the_instance_the_server_picks() {
    let mut transfers = Transfers::new("Tester", Home::Offered);
    let (world, outcome) = approved_as(&mut transfers, (4, 5));
    outcome.result.unwrap();
    assert_eq!(outcome.sent.len(), 2, "the save and the departure");
    assert_eq!(world.lifecycle.departing_to(), Some((4, 5)));
}

#[test]
fn a_departure_goes_on_once_the_wait_runs_out() {
    let mut transfers = Transfers::new("Tester", Home::Offered);
    let (mut world, _) = approved(&mut transfers);
    let now = Instant::now();
    testing::run(|out| transfers.tick(now, &mut world, out))
        .result
        .unwrap();
    assert!(world.exit().is_none());
    testing::run(|out| transfers.tick(now + DEPARTURE, &mut world, out))
        .result
        .unwrap();
    assert!(matches!(world.exit(), Some(ZoneExit::World)));
}

#[test]
fn a_departure_goes_on_when_the_zone_closes_the_connection() {
    let mut transfers = Transfers::new("Tester", Home::Offered);
    let (mut world, _) = approved(&mut transfers);
    transfers.connection_ended(&mut world);
    assert!(matches!(world.exit(), Some(ZoneExit::World)));
    // A connection ending at any other time is not the player's to take.
    let mut transfers = Transfers::new("Tester", Home::Offered);
    let mut quiet = World::new(5);
    transfers.connection_ended(&mut quiet);
    assert!(quiet.exit().is_none());
    // Nor is a logout without a departure.
    let outcome = testing::run(|out| transfers.observe(&Message::LoggedOut, &mut quiet, out));
    outcome.result.unwrap();
    assert!(quiet.exit().is_none());
}

#[test]
fn zone_lines_are_crossed_from_where_the_player_stands() {
    let transfers = Transfers::new("Tester", Home::Offered);
    let mut world = World::new(5);
    let now = Instant::now();
    let here = Position {
        x: 10.0,
        y: 20.0,
        z: 3.0,
        heading: 0.0,
    };
    let cross = |session_id, position, created| {
        ClientCommand::Zoning(
            Stamp {
                session_id,
                created,
            }
            .on(ZoningCommand::CrossLine {
                destination: zoning::ZoneLineDestination::Absolute {
                    zone_id: 4,
                    position: Position {
                        x: 1.0,
                        y: 2.0,
                        z: 3.0,
                        heading: 0.0,
                    },
                },
                position,
            }),
        )
    };
    let error = |world: &World, command| {
        transfers
            .zone_line(&command, world, now)
            .unwrap_err()
            .reason()
            .to_owned()
    };
    let moved = "zone-line position is no longer current";
    assert_eq!(error(&world, cross(5, here, now)), moved);
    world
        .body
        .admit(MotionSession::new(5, 7, here, now).unwrap());
    let elsewhere = Position { x: 11.0, ..here };
    assert_eq!(error(&world, cross(5, elsewhere, now)), moved);
    let unknown = "zone identity is unavailable";
    assert_eq!(error(&world, cross(5, here, now)), unknown);
    *world.zone = (2, 0);
    let zoning::BoundaryRoute::Transfer(offer) = transfers
        .zone_line(&cross(5, here, now), &world, now)
        .unwrap()
    else {
        panic!("a boundary to another zone must start a transfer");
    };
    assert_eq!((offer.zone_id, offer.solicited), (4, false));
}

/// An admitted player, spawn 7, in zone 2 with their bind point there.
fn bound(transfers: &mut Transfers) -> (World, zoning::BindPoint) {
    let mut world = World::new(5);
    world.player.admit(testing::player(7));
    *world.own_spawn = Some(7);
    *world.zone = (2, 0);
    *world.admitted = Some(Instant::now());
    let bind = zoning::BindPoint {
        zone_id: 2,
        position: Position {
            x: -74.0,
            y: 428.0,
            z: 3.75,
            heading: 0.0,
        },
    };
    testing::run(|out| transfers.observe(&Message::Bind(bind), &mut world, out))
        .result
        .unwrap();
    (world, bind)
}

/// The player's death, as the server or the client's own report names it.
fn died() -> Message {
    Message::Event(WorldEvent::Death(zoning::Death {
        spawn_id: 7,
        killer_id: 0,
        corpse_id: 7,
        bind_zone_id: 0,
        killing_blow: None,
        corpse_name: None,
    }))
}

#[test]
fn a_client_that_asks_its_way_home_asks_for_its_bind_point_after_the_death_pause() {
    let mut transfers = Transfers::new("Tester", Home::Asked);
    let (mut world, bind) = bound(&mut transfers);
    let before = Instant::now()
        .checked_sub(Duration::from_millis(1))
        .unwrap();
    let outcome = testing::run(|out| transfers.observe(&died(), &mut world, out));
    outcome.result.unwrap();
    // The player is dead at once, and asks for nothing yet.
    assert_eq!(outcome.sent, []);
    assert!(world.lifecycle.is_dead() && world.lifecycle.pending().is_none());
    testing::run(|out| transfers.tick(before, &mut world, out))
        .result
        .unwrap();
    assert!(world.lifecycle.pending().is_none());
    // A second word of the same death changes nothing.
    let outcome = testing::run(|out| transfers.observe(&died(), &mut world, out));
    outcome.result.unwrap();
    assert!(outcome.events.is_empty());
    // Once the pause is over, the request goes out once, for the bind
    // point's zone.
    let after = Instant::now() + DEATH_PAUSE;
    let outcome = testing::run(|out| transfers.tick(after, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(outcome.sent.len(), 1);
    assert_eq!(outcome.sent[0].opcode, zoning::CHANGE_OPCODE);
    assert_eq!(world.lifecycle.pending(), Some(&bind.offer()));
    assert!(world.lifecycle.is_dead());
    let outcome = testing::run(|out| transfers.tick(after, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(outcome.sent, []);
    // Without a bind point there is nothing to ask for.
    let mut lost = Transfers::new("Tester", Home::Asked);
    let mut world = World::new(5);
    world.player.admit(testing::player(7));
    *world.own_spawn = Some(7);
    testing::run(|out| lost.observe(&died(), &mut world, out))
        .result
        .unwrap();
    let outcome = testing::run(|out| lost.tick(after, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(outcome.sent.len(), 0);
    assert!(world.lifecycle.pending().is_none() && world.lifecycle.is_dead());
}

#[test]
fn a_death_while_zoning_asks_its_way_home_once_the_transfer_is_refused() {
    let mut transfers = Transfers::new("Tester", Home::Asked);
    let (mut world, bind) = bound(&mut transfers);
    let here = Position {
        x: 10.0,
        y: 20.0,
        z: 3.0,
        heading: 0.0,
    };
    world
        .body
        .admit(MotionSession::new(5, 7, here, Instant::now()).unwrap());
    let cross = ClientCommand::Zoning(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(ZoningCommand::CrossLine {
            destination: zoning::ZoneLineDestination::Absolute {
                zone_id: 4,
                position: here,
            },
            position: here,
        }),
    );
    testing::run(|out| transfers.handle(&cross, &mut world, out))
        .result
        .unwrap();
    let crossing = world.lifecycle.pending().cloned().unwrap();
    testing::run(|out| transfers.observe(&died(), &mut world, out))
        .result
        .unwrap();
    // The crossing is still under way, so the player waits for its answer.
    let after = Instant::now() + DEATH_PAUSE;
    let outcome = testing::run(|out| transfers.tick(after, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(outcome.sent, []);
    assert_eq!(world.lifecycle.pending(), Some(&crossing));
    let mut answer = crossing.response("Tester").unwrap().body;
    answer[84..88].copy_from_slice(&(-1i32).to_le_bytes());
    let answer = zoning::ZoneAnswer::titanium(&answer).unwrap();
    testing::run(|out| transfers.observe(&Message::ZoneAnswer(answer), &mut world, out))
        .result
        .unwrap();
    assert!(world.lifecycle.is_dead() && world.lifecycle.pending().is_none());
    // Refused, the player asks their way home.
    let outcome = testing::run(|out| transfers.tick(after, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(outcome.sent.len(), 1);
    assert_eq!(world.lifecycle.pending(), Some(&bind.offer()));
}

#[test]
fn the_player_dying_waits_for_the_offer_home() {
    let mut transfers = Transfers::new("Tester", Home::Offered);
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    let death = |spawn_id| {
        Message::Event(WorldEvent::Death(zoning::Death {
            spawn_id,
            killer_id: 0,
            corpse_id: 9,
            bind_zone_id: 2,
            killing_blow: None,
            corpse_name: None,
        }))
    };
    testing::run(|out| transfers.observe(&death(8), &mut world, out))
        .result
        .unwrap();
    assert!(!world.lifecycle.is_dead());
    let outcome = testing::run(|out| transfers.observe(&death(7), &mut world, out));
    outcome.result.unwrap();
    assert!(world.lifecycle.is_dead());
    assert!(matches!(outcome.events[..], [ClientEvent::Diagnostic(_)]));
}

/// A transfer the zone accepted, going to `position` for `reason`.
fn going(reason: u32, position: Position) -> zoning::ZoneOffer {
    zoning::ZoneOffer {
        zone_id: 4,
        instance_id: 0,
        position,
        reason,
        to_bind: false,
        solicited: false,
    }
}

#[test]
fn an_ordinary_save_holds_where_the_request_goes() {
    let there = Position {
        x: 10.0,
        y: 20.0,
        z: 3.0,
        heading: 64.0,
    };
    let mut world = World::new(5);
    world
        .body
        .admit(MotionSession::new(5, 7, Position { x: 99.0, ..there }, Instant::now()).unwrap());
    assert_eq!(
        save_on_leaving(&going(0, there), &mut world, Instant::now()),
        Some(zoning::Save {
            position: Some(there),
            vehicle: None,
        })
    );
    // Carried on from the arrival wait, still no save.
    *world.carried_from = super::super::riders::CarriedFrom::Wait;
    assert_eq!(
        save_on_leaving(&going(0, there), &mut world, Instant::now()),
        None
    );
}

#[test]
fn a_zone_point_that_keeps_the_heading_saves_the_players_cut_to_a_whole_number() {
    let point = zoning::ZonePoint {
        number: 1,
        zone_id: 4,
        instance_id: 0,
        destination: Position {
            x: 10.0,
            y: 20.0,
            z: 3.0,
            heading: 999.0,
        },
    };
    let standing = Position {
        x: -5.0,
        y: 6.0,
        z: 1.0,
        heading: 479.5,
    };
    let offer = point.request(standing).unwrap();
    let mut world = World::new(5);
    let save = save_on_leaving(&offer, &mut world, Instant::now()).unwrap();
    assert_eq!(save.position.map(|position| position.heading), Some(479.5));
    // As recorded: the save holds 479, not 480.
    let body = zoning::titanium_save_on_zone(&save).body;
    assert_eq!(&body[17..21], &479u32.to_le_bytes());
    assert_eq!(&body[5..9], &20.0f32.to_le_bytes());
}

#[test]
fn only_a_boat_transfer_saves_the_place_aboard_and_the_boat() {
    use eq_network_game::{movement::carrier_world, world::SpawnKind, GameDialect};
    let boat_at = Position {
        x: 100.0,
        y: 50.0,
        z: 0.0,
        heading: 128.0,
    };
    let deck = Position {
        x: 4.0,
        y: -2.0,
        z: 3.0,
        heading: 10.0,
    };
    let aboard = || {
        let mut world = World::new(5);
        let mut player = testing::player(7);
        player.position = carrier_world(boat_at, deck);
        world
            .body
            .admit(MotionSession::new(5, 7, player.position, Instant::now()).unwrap());
        world.player.admit(player);
        let mut boat = testing::spawn(8, SpawnKind::Npc);
        boat.race = 72;
        boat.name = "SirensBane02".into();
        boat.position = boat_at;
        world.spawns.insert(boat.clone());
        world.carriers.observe(
            &WorldEvent::Spawns(vec![boat]),
            GameDialect::Titanium,
            Instant::now(),
        );
        *world.vehicle = Some("SirensBane00".into());
        world
    };
    let there = Position {
        x: -40.0,
        ..Position::default()
    };
    let mut world = aboard();
    let save = save_on_leaving(
        &going(riders::ZONE_REASON, there),
        &mut world,
        Instant::now(),
    )
    .unwrap();
    assert_eq!(save.vehicle.as_deref(), Some("SirensBane00"));
    let local = save.position.unwrap();
    // The restore in the next zone keeps this z (read R36c).
    assert_eq!(world.riding.saved_z(), Some(local.z));
    for (got, want) in [
        (local.x, deck.x),
        (local.y, deck.y),
        (local.z, deck.z),
        (local.heading, deck.heading),
    ] {
        assert!((got - want).abs() < 0.01, "{local:?}");
    }
    // Any other transfer forgets the boat and saves where it goes.
    let ordinary = Some(zoning::Save {
        position: Some(there),
        vehicle: None,
    });
    let mut world = aboard();
    assert_eq!(
        save_on_leaving(&going(0, there), &mut world, Instant::now()),
        ordinary
    );
    assert_eq!(world.vehicle, None);
    // The save's z, the destination's, is the record's third field now.
    assert_eq!(world.riding.saved_z(), Some(there.z));
    // So does a boat transfer once the boat is no longer found.
    let mut world = aboard();
    *world.vehicle = Some("Stormbreaker".into());
    assert_eq!(
        save_on_leaving(
            &going(riders::ZONE_REASON, there),
            &mut world,
            Instant::now()
        ),
        ordinary
    );
    assert_eq!(world.vehicle, None);
    // Carried on from the arrival wait: no save, the name kept, and
    // the last save's z unchanged.
    let mut world = aboard();
    *world.vehicle = Some("Stormbreaker".into());
    world.riding.saved(6.0);
    *world.carried_from = super::super::riders::CarriedFrom::Wait;
    assert_eq!(
        save_on_leaving(
            &going(riders::ZONE_REASON, there),
            &mut world,
            Instant::now()
        ),
        None
    );
    assert_eq!(world.vehicle.as_deref(), Some("Stormbreaker"));
    assert_eq!(world.riding.saved_z(), Some(6.0));
    assert_eq!(
        world.carried_from,
        super::super::riders::CarriedFrom::Elsewhere
    );
}

#[test]
fn a_server_zone_command_ends_a_held_arrival_and_forgets_the_boat() {
    let mut world = World::new(5);
    *world.zone = (2, 0);
    world.player.admit(testing::player(7));
    *world.admitted = Some(Instant::now());
    world
        .body
        .admit(MotionSession::new(5, 7, Position::default(), Instant::now()).unwrap());
    *world.vehicle = Some("SirensBane00".into());
    *world.arrival = Some(super::super::riders::Pending::Waiting {
        until: Instant::now() + Duration::from_secs(60),
    });
    *world.carried_from = super::super::riders::CarriedFrom::Wait;
    let mut transfers = Transfers::new("Tester", Home::Offered);
    // The server's move within the zone, as a ferry script's would be.
    let offer = zoning::ZoneOffer {
        zone_id: 2,
        instance_id: 0,
        position: Position {
            x: 30.0,
            y: 42.0,
            z: 3.0,
            heading: 6.0,
        },
        reason: 0,
        to_bind: false,
        solicited: false,
    };
    let outcome =
        testing::run(|out| transfers.observe(&Message::ZoneOffer(offer.clone()), &mut world, out));
    outcome.result.unwrap();
    assert!(world.arrival.is_none() && world.vehicle.is_none());
    assert!(!world.motion_held());
    assert_eq!(
        world.carried_from,
        super::super::riders::CarriedFrom::Elsewhere
    );
}
