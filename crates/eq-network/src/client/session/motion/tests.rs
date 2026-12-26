use super::super::feature::testing;
use super::*;
use eq_network_game::movement::MovementMode;
use std::time::Duration;

mod ground_camp;
mod moved_seat;
mod ship_camp;

fn at(x: f32) -> Position {
    Position {
        x,
        y: 456.0,
        z: 7.0,
        heading: 256.0,
    }
}

#[test]
fn the_gate_hears_a_freeze_by_posture_and_a_stun_unless_a_departure_moves() {
    use eq_network_game::movement::{Hold, MovementOptions};
    let start = Instant::now();
    let mut motion = MotionSession::new(5, 7, at(0.0), start).unwrap();
    assert_eq!(
        hold(Some(PostureState::Frozen), false, &motion),
        Hold::Frozen
    );
    assert_eq!(
        hold(Some(PostureState::Frozen), true, &motion),
        Hold::Frozen
    );
    assert_eq!(
        hold(Some(PostureState::Standing), true, &motion),
        Hold::Stunned
    );
    assert_eq!(hold(None, false, &motion), Hold::None);
    motion
        .set_options(
            MovementOptions {
                walk_while_stunned: true,
                ..MovementOptions::default()
            },
            start,
        )
        .unwrap();
    assert_eq!(
        hold(Some(PostureState::Standing), true, &motion),
        Hold::None
    );
}

#[test]
fn p99_strokes_use_the_paced_titanium_position_stream() {
    use super::super::servers::{server_type, Setup};
    use crate::client::ServerProtocol;
    use eq_network_game::food::AutoEat;
    use eq_network_game::movement::{POSITION_OPCODE, TITANIUM_POSITION_SPACING};

    let server = server_type(ServerProtocol::Project1999);
    let setup = Setup::new("Tester", AutoEat::default());
    let mut feature = server.motion(&setup).unwrap().feature;
    let start = Instant::now();
    let mut world = World::new(5);
    *world.admitted = Some(start);
    *world.own_spawn = Some(7);
    world.player.admit(testing::player(7));
    testing::run_on(server.wire(), |out| feature.admitted(&mut world, out))
        .result
        .unwrap();
    world
        .body
        .motion_mut()
        .unwrap()
        .calibrate(
            MotionCalibration {
                swim_backward_units_per_second: None,
                swim: None,
                units_per_second: 6.0,
                velocity_scale: 0.05,
                animation: 12,
                backward: None,
                walk: None,
                strafe: None,
                diagonal: DiagonalRates::default(),
            },
            start,
        )
        .unwrap();

    let sampled = start + Duration::from_millis(50);
    let stroke = Stamp {
        session_id: 5,
        created: sampled,
    }
    .on(MovementRequest::new(
        MovementMode::Swim,
        Position {
            z: -0.03,
            ..Position::default()
        },
    ));
    let held = testing::run_on(server.wire(), |out| {
        Motion::step_at(stroke.as_ref(), sampled, &mut world, out)
    });
    held.result.unwrap();
    assert_eq!(held.unreliable, []);
    assert_eq!(held.sent, []);
    assert!(held.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::MotionAnswer(Admitted { event: MotionAnswer::Sent { position, refused: None, .. }, .. }))
            if *position == stroke.command.position
    )));
    assert_eq!(world.body.position(), Some(stroke.command.position));

    // The program sends more than 280 ms after the last update.
    let before_due = start + TITANIUM_POSITION_SPACING;
    let due = before_due + Duration::from_millis(1);
    let waiting = testing::run_on(server.wire(), |out| world.body.heartbeat(before_due, out));
    waiting.result.unwrap();
    assert_eq!(waiting.unreliable, []);
    let sent = testing::run_on(server.wire(), |out| world.body.heartbeat(due, out));
    sent.result.unwrap();
    assert_eq!(sent.sent, []);
    assert_eq!(sent.unreliable.len(), 1);
    let packet = &sent.unreliable[0];
    assert_eq!(packet.opcode, POSITION_OPCODE);
    assert_eq!(packet.body.len(), 36);
    assert_eq!(packet.body[28..32], stroke.command.position.z.to_le_bytes());
    assert!(f32::from_le_bytes(packet.body[8..12].try_into().unwrap()) < 0.0);
    assert!(sent.events.is_empty());
}

#[test]
#[allow(
    clippy::float_cmp,
    reason = "Exact equality verifies unchanged or explicitly assigned state"
)]
fn a_correction_moves_every_owner_of_the_position_or_none() {
    let mut player = testing::player(7);
    let now = Instant::now();
    let mut body = Body::default();
    body.admit(MotionSession::new(12, 7, player.position, now).unwrap());
    body.correct(&mut player, at(-123.0), now).unwrap();
    assert_eq!(player.position, at(-123.0));
    assert_eq!(body.position(), Some(at(-123.0)));
    assert_eq!(body.stationary.position, at(-123.0));
    assert_eq!(body.stationary.spawn_id, 7);
    let invalid = Position {
        x: f32::NAN,
        ..at(0.0)
    };
    assert!(body.correct(&mut player, invalid, now).is_err());
    assert_eq!(player.position, at(-123.0));
    assert_eq!(body.position(), Some(at(-123.0)));
    assert_eq!(body.stationary.position, at(-123.0));
    // Without a movement session, the stationary heartbeat follows.
    let mut body = Body::default();
    body.correct(&mut player, at(10.0), now).unwrap();
    assert_eq!(player.position, at(10.0));
    assert_eq!(body.stationary.position.x, 10.0);
}

#[test]
fn without_movement_the_profile_position_repeats_each_second() {
    let mut world = World::new(5);
    *world.admitted = Some(Instant::now());
    let mut motion = Motion::new(false, false, None);
    let now = Instant::now();
    for supply_position in [false, true] {
        if supply_position {
            world.body.place(at(1.0));
        }
        let outcome = testing::run(|out| motion.tick(now, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(
            outcome.unreliable,
            Vec::<eq_network_game::command::EncodedCommand>::new()
        );
    }
    world.body.own(7);
    let outcome = testing::run(|out| motion.tick(now, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(outcome.unreliable.len(), 1);
    assert_eq!(
        outcome.unreliable[0],
        PositionPacket {
            spawn_id: 7,
            sequence: 0,
            position: at(1.0),
            delta: [0.0; 3],
            animation: 0,
            delta_heading: 0,
        }
        .packet()
        .unwrap()
    );
    let outcome = testing::run(|out| motion.tick(now, &mut world, out));
    assert!(
        outcome.unreliable.is_empty(),
        "expected no unreliable packet, got {:?}",
        outcome.unreliable
    );
    let outcome = testing::run(|out| motion.tick(now + STATIONARY_HEARTBEAT, &mut world, out));
    assert_eq!(&outcome.unreliable[0].body[2..4], &[1, 0]);
}

#[test]
fn a_manual_calibration_cannot_bypass_authoritative_inputs() {
    let now = Instant::now();
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    world.player.admit(testing::player(7));
    *world.admitted = now.checked_sub(Duration::from_millis(10));
    // The host calibrates before the feature has started movement.
    let configure = ClientCommand::Motion(
        Stamp {
            session_id: 5,
            created: now.checked_sub(Duration::from_millis(5)).unwrap(),
        }
        .on(MotionCommand::Configure {
            calibration: eq_network_game::movement::MotionCalibration {
                swim_backward_units_per_second: None,
                swim: None,
                diagonal: DiagonalRates::default(),
                units_per_second: 6.0,
                velocity_scale: 0.05,
                animation: 12,
                backward: None,
                walk: None,
                strafe: None,
            },
        }),
    );
    let mut motion = Motion::new(false, false, None);
    testing::run(|out| motion.admitted(&mut world, out))
        .result
        .unwrap();
    let outcome = testing::run(|out| motion.handle(&configure, &mut world, out));
    outcome.result.unwrap();
    assert!(matches!(outcome.events[..], [ClientEvent::Diagnostic(_)]));
}

#[test]
fn the_server_correcting_the_player_withdraws_movement_until_recalibrated() {
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    world.player.admit(testing::player(7));
    *world.admitted = Some(Instant::now());
    let mut motion = Motion::new(false, false, None);
    testing::run(|out| motion.admitted(&mut world, out))
        .result
        .unwrap();
    let correction = Message::Event(WorldEvent::Position {
        spawn_id: 7,
        position: at(3.0),
        velocity: [0.0; 3],
        forward: 0.0,
        turn: 0.0,
    });
    let outcome = testing::run(|out| motion.observe(&correction, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(world.body.position(), Some(at(3.0)));
    assert_eq!(world.player.as_ref().unwrap().position, at(3.0));
    assert!(matches!(
        outcome.events[..],
        [ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
            event: MotionAnswer::State {
                units_per_second: None,
                ..
            },
            ..
        }))]
    ));
    // Another spawn's position is not the player's.
    let other = Message::Event(WorldEvent::Position {
        spawn_id: 8,
        position: at(9.0),
        velocity: [0.0; 3],
        forward: 0.0,
        turn: 0.0,
    });
    testing::run(|out| motion.observe(&other, &mut world, out))
        .result
        .unwrap();
    assert_eq!(world.body.position(), Some(at(3.0)));
}

/// The speed each step granted, or None where it withdrew movement.
fn speeds(events: &[ClientEvent]) -> Vec<Option<f32>> {
    events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
                event:
                    MotionAnswer::State {
                        units_per_second, ..
                    },
                ..
            })) => Some(*units_per_second),
            _ => None,
        })
        .collect()
}

const EQMAC: &dyn super::super::wire::Wire = &super::super::wire::EqMac;

/// An `EQMac` player, level 50, admitted and not yet granted speeds.
fn eqmac_admitted() -> (World, Motion) {
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    let mut player = testing::player(7);
    (player.run_speed, player.walk_speed, player.level) = (0.7, 0.46, 50);
    world.player.admit(player);
    *world.admitted = Some(Instant::now());
    let mut motion = Motion::new(true, true, None);
    motion
        .admit(
            &Message::Event(WorldEvent::Nourishment(
                eq_network_game::food::Nourishment {
                    fatigue: Some(0),
                    ..Default::default()
                },
            )),
            &mut world,
            Instant::now(),
        )
        .unwrap();
    let outcome = testing::run_on(EQMAC, |out| motion.admitted(&mut world, out));
    outcome.result.unwrap();
    assert!(
        speeds(&outcome.events).iter().all(Option::is_none),
        "granted before the report"
    );
    (world, motion)
}

/// The host's report of the player's speed inputs, carrying `weight` of
/// 100.
fn report(rate: i16, weight: u16) -> ClientCommand {
    ClientCommand::Motion(Stamp::now(5).on(MotionCommand::SpeedInputs {
        revision: 1,
        report_id: 1,
        state: SpeedInputState::Ready(SpeedInputs {
            eqmac_fatigue: Some(eq_network_game::movement::EqMacFatigueInputs {
                strength: 100,
                stamina: Some(100),
            }),
            rate,
            weight,
            capacity: 100,
        }),
    }))
}

#[test]
fn fatigue_ticks_reuse_current_prerequisites_without_withdrawal_or_new_revision() {
    let (mut world, mut motion) = eqmac_admitted();
    let command = report(0, 95);
    testing::run_on(EQMAC, |out| motion.inputs(&command, &mut world, out))
        .result
        .unwrap();
    world.take_news();
    let receipt = motion.accepted_inputs;
    let context = world.body.stop_context();
    for fatigue in [1, 2, 100] {
        let outcome = testing::run_on(EQMAC, |out| {
            motion.observe(
                &Message::Event(WorldEvent::Nourishment(
                    eq_network_game::food::Nourishment {
                        fatigue: Some(fatigue),
                        ..Default::default()
                    },
                )),
                &mut world,
                out,
            )
        });
        outcome.result.unwrap();
        assert!(outcome.events.is_empty(), "{:#?}", outcome.events);
        assert!(world.take_news().is_empty());
        assert_eq!(motion.revision, 1);
        assert_eq!(world.body.stop_context(), context);
    }
    let event = Message::Event(WorldEvent::Nourishment(
        eq_network_game::food::Nourishment {
            fatigue: Some(110),
            ..Default::default()
        },
    ));
    let outcome = testing::run_on(EQMAC, |out| motion.observe(&event, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(motion.revision, 1);
    assert!(world.take_news().is_empty());
    assert!(speeds(&outcome.events).iter().all(Option::is_some));
    assert_eq!(
        motion.accepted_inputs, receipt,
        "derived capacity is not a host report"
    );
    assert!(world.body.motion.as_ref().unwrap().calibration().is_some());
    assert!(
        !speeds(&outcome.events).is_empty(),
        "changed capacity changes speed"
    );
    let outcome = testing::run_on(EQMAC, |out| motion.observe(&event, &mut world, out));
    outcome.result.unwrap();
    assert!(outcome.events.is_empty());
}

#[test]
fn fatigue_cannot_restore_root_missing_prerequisites_or_a_dead_session() {
    for boundary in 0..3 {
        let (mut world, mut motion) = eqmac_admitted();
        let command = report(if boundary == 0 { -1000 } else { 0 }, 0);
        testing::run_on(EQMAC, |out| motion.inputs(&command, &mut world, out))
            .result
            .unwrap();
        if boundary == 1 {
            testing::run_on(EQMAC, |out| motion.require_inputs(&mut world, out))
                .result
                .unwrap();
        } else if boundary == 2 {
            world.died();
        }
        let outcome = testing::run_on(EQMAC, |out| {
            motion.observe(
                &Message::Event(WorldEvent::Nourishment(
                    eq_network_game::food::Nourishment {
                        fatigue: Some(1),
                        ..Default::default()
                    },
                )),
                &mut world,
                out,
            )
        });
        outcome.result.unwrap();
        assert!(speeds(&outcome.events).iter().all(Option::is_none));
        if boundary == 2 {
            assert!(world.lifecycle.blocks_motion());
        } else {
            assert!(world.body.motion.as_ref().unwrap().calibration().is_none());
        }
    }
}

#[test]
fn eqmac_without_fatigue_prerequisites_keeps_legacy_withdrawal_and_capacity() {
    let (mut world, mut motion) = eqmac_admitted();
    let mut command = report(0, 0);
    if let ClientCommand::Motion(Stamped {
        command:
            MotionCommand::SpeedInputs {
                state: SpeedInputState::Ready(inputs),
                ..
            },
        ..
    }) = &mut command
    {
        inputs.eqmac_fatigue = None;
    }
    testing::run_on(EQMAC, |out| motion.inputs(&command, &mut world, out))
        .result
        .unwrap();
    let outcome = testing::run_on(EQMAC, |out| {
        motion.observe(
            &Message::Event(WorldEvent::Nourishment(
                eq_network_game::food::Nourishment {
                    fatigue: Some(1),
                    ..Default::default()
                },
            )),
            &mut world,
            out,
        )
    });
    outcome.result.unwrap();
    // Asked again, the grant in force goes on while the host answers.
    assert_eq!(motion.revision, 2);
    assert_eq!(speeds(&outcome.events), Vec::<Option<f32>>::new());
    assert!(motion.inputs.is_some());
    assert!(world.body.motion.as_ref().unwrap().calibration().is_some());
}

fn acceptances(events: &[ClientEvent]) -> Vec<SpeedInputAcceptance> {
    events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::World(WorldEvent::SpeedInputsAccepted(accepted)) => Some(*accepted),
            _ => None,
        })
        .collect()
}

#[test]
fn accepted_reports_are_identified_even_when_the_calibration_is_unchanged() {
    use super::super::servers;
    use crate::client::ServerProtocol;

    for protocol in [
        ServerProtocol::EqEmu,
        ServerProtocol::Project1999,
        ServerProtocol::Takp,
        ServerProtocol::Quarm,
    ] {
        let wire = servers::server_type(protocol).wire();
        let (mut world, mut motion) = eqmac_admitted();
        for (report_id, weight) in [(11, 0), (12, 1), (13, 0)] {
            let inputs = SpeedInputs {
                eqmac_fatigue: None,
                rate: 0,
                weight,
                capacity: 100,
            };
            let report = ClientCommand::Motion(Stamp::now(5).on(MotionCommand::SpeedInputs {
                revision: 1,
                report_id,
                state: SpeedInputState::Ready(inputs),
            }));
            let outcome = testing::run_on(wire, |out| motion.handle(&report, &mut world, out));
            outcome.result.unwrap();
            assert_eq!(
                acceptances(&outcome.events),
                [SpeedInputAcceptance {
                    session_id: 5,
                    revision: 1,
                    report_id,
                    inputs,
                    granted: true,
                }]
            );
            if report_id != 11 {
                assert_eq!(speeds(&outcome.events), Vec::<Option<f32>>::new());
            }
            assert!(outcome.sent.is_empty() && outcome.unreliable.is_empty());
            let tick = testing::run_on(wire, |out| motion.tick(Instant::now(), &mut world, out));
            tick.result.unwrap();
            assert_eq!(
                acceptances(&tick.events),
                Vec::<SpeedInputAcceptance>::new()
            );
        }
    }
}

#[test]
fn unavailable_root_and_obsolete_reports_cannot_acknowledge_a_positive_grant() {
    use eq_network_game::movement::SpeedInputUnavailable;

    let (mut world, mut motion) = eqmac_admitted();
    let unavailable = ClientCommand::Motion(Stamp::now(5).on(MotionCommand::SpeedInputs {
        revision: 1,
        report_id: 21,
        state: SpeedInputState::Unavailable(SpeedInputUnavailable::Effects),
    }));
    let output = testing::run_on(EQMAC, |out| motion.handle(&unavailable, &mut world, out));
    output.result.unwrap();
    assert_eq!(
        acceptances(&output.events),
        Vec::<SpeedInputAcceptance>::new()
    );
    let mut rooted = report(-1000, 0);
    if let ClientCommand::Motion(Stamped {
        command: MotionCommand::SpeedInputs { report_id, .. },
        ..
    }) = &mut rooted
    {
        *report_id = 22;
    }
    let output = testing::run_on(EQMAC, |out| motion.handle(&rooted, &mut world, out));
    output.result.unwrap();
    assert!(matches!(
        acceptances(&output.events)[..],
        [SpeedInputAcceptance {
            report_id: 22,
            granted: false,
            ..
        }]
    ));
    for (session_id, revision) in [(4, 1), (5, 0)] {
        let stale = ClientCommand::Motion(Stamp::now(session_id).on(MotionCommand::SpeedInputs {
            revision,
            report_id: 23,
            state: SpeedInputState::Ready(SpeedInputs {
                eqmac_fatigue: None,
                rate: 0,
                weight: 0,
                capacity: 100,
            }),
        }));
        let output = testing::run_on(EQMAC, |out| motion.handle(&stale, &mut world, out));
        output.result.unwrap();
        assert_eq!(
            acceptances(&output.events),
            Vec::<SpeedInputAcceptance>::new()
        );
        assert!(world.body.motion.as_ref().unwrap().calibration().is_none());
    }
    let output = testing::run_on(EQMAC, |out| motion.handle(&report(0, 0), &mut world, out));
    output.result.unwrap();
    assert!(matches!(
        acceptances(&output.events)[..],
        [SpeedInputAcceptance { granted: true, .. }]
    ));
}

#[test]
fn an_accepted_report_receives_its_later_positive_grant_without_reposting() {
    let (mut world, mut motion) = eqmac_admitted();
    let mut player = world.player.as_ref().unwrap().clone();
    player.run_speed = f32::NAN;
    world.player.admit(player);
    let output = testing::run_on(EQMAC, |out| motion.handle(&report(0, 0), &mut world, out));
    output.result.unwrap();
    assert!(matches!(
        acceptances(&output.events)[..],
        [SpeedInputAcceptance { granted: false, .. }]
    ));
    let mut player = world.player.as_ref().unwrap().clone();
    player.run_speed = 0.7;
    world.player.admit(player);
    let output = testing::run_on(EQMAC, |out| motion.tick(Instant::now(), &mut world, out));
    output.result.unwrap();
    assert!(matches!(
        acceptances(&output.events)[..],
        [SpeedInputAcceptance {
            report_id: 1,
            granted: true,
            ..
        }]
    ));
    let output = testing::run_on(EQMAC, |out| motion.tick(Instant::now(), &mut world, out));
    output.result.unwrap();
    assert_eq!(
        acceptances(&output.events),
        Vec::<SpeedInputAcceptance>::new()
    );
}

/// Whether a step granted the one speed, near `expected`.
fn granted(events: &[ClientEvent], expected: f32) -> bool {
    matches!(speeds(events)[..], [Some(speed)] if (speed - expected).abs() < 0.05)
}

#[test]
fn eqmac_grants_the_programs_speeds_once_the_host_reports_their_inputs() {
    let eqmac = EQMAC;
    let (mut world, mut motion) = eqmac_admitted();
    let outcome = testing::run_on(eqmac, |out| motion.handle(&report(0, 50), &mut world, out));
    outcome.result.unwrap();
    let close = |granted: &[Option<f32>], expected: f32| matches!(granted, [Some(speed)] if (speed - expected).abs() < 0.05);
    assert!(
        close(&speeds(&outcome.events), 29.9),
        "{:?}",
        outcome.events
    );
    // The same speeds again tell the host nothing.
    let now = Instant::now();
    let outcome = testing::run_on(eqmac, |out| motion.tick(now, &mut world, out));
    assert!(
        speeds(&outcome.events).is_empty(),
        "granted {:?}",
        outcome.events
    );
    // Badly hurt, then sneaking, the player slows at the next tick.
    let hurt = Message::Event(WorldEvent::HitPoints {
        spawn_id: 7,
        current: 40,
        maximum: 500,
        items: eq_network_game::world::ItemHitPoints::LeftOutOfCurrent,
    });
    testing::run_on(eqmac, |out| motion.observe(&hurt, &mut world, out))
        .result
        .unwrap();
    let outcome = testing::run_on(eqmac, |out| motion.tick(now, &mut world, out));
    assert!(
        close(&speeds(&outcome.events), 14.9),
        "{:?}",
        outcome.events
    );
    let sneaking = Message::Event(WorldEvent::Appearance {
        spawn_id: 7,
        change: AppearanceChange::Sneaking(true),
    });
    testing::run_on(eqmac, |out| motion.observe(&sneaking, &mut world, out))
        .result
        .unwrap();
    let outcome = testing::run_on(eqmac, |out| motion.tick(now, &mut world, out));
    assert!(close(&speeds(&outcome.events), 4.9), "{:?}", outcome.events);
    let ended = Message::Event(WorldEvent::HideAndSneakEnded);
    testing::run_on(eqmac, |out| motion.observe(&ended, &mut world, out))
        .result
        .unwrap();
    let outcome = testing::run_on(eqmac, |out| motion.tick(now, &mut world, out));
    assert!(
        close(&speeds(&outcome.events), 14.9),
        "{:?}",
        outcome.events
    );
    // A correction moves the player and grants the speeds in force again
    // at once, while the host reports a fresh revision.
    let correction = Message::Event(WorldEvent::Position {
        spawn_id: 7,
        position: at(3.0),
        velocity: [0.0; 3],
        forward: 0.0,
        turn: 0.0,
    });
    let outcome = testing::run_on(eqmac, |out| motion.observe(&correction, &mut world, out));
    assert!(
        close(&speeds(&outcome.events), 14.9),
        "{:?}",
        outcome.events
    );
    assert!(!withdrew(&outcome.events));
    let outcome = testing::run_on(eqmac, |out| motion.tick(now, &mut world, out));
    assert_eq!(speeds(&outcome.events), Vec::<Option<f32>>::new());
    let fresh_report = |rate| {
        ClientCommand::Motion(Stamp::now(5).on(MotionCommand::SpeedInputs {
            revision: 2,
            report_id: 1,
            state: SpeedInputState::Ready(SpeedInputs {
                eqmac_fatigue: None,
                rate,
                weight: 50,
                capacity: 100,
            }),
        }))
    };
    // The answer matches the grant in force: nothing changes.
    let outcome = testing::run_on(eqmac, |out| {
        motion.handle(&fresh_report(0), &mut world, out)
    });
    assert_eq!(speeds(&outcome.events), Vec::<Option<f32>>::new());
    // A root grants no speed until it wears off, withdrawing nothing.
    let outcome = testing::run_on(eqmac, |out| {
        motion.handle(&fresh_report(-1000), &mut world, out)
    });
    assert_eq!(speeds(&outcome.events), [Some(0.0)]);
    let outcome = testing::run_on(eqmac, |out| {
        motion.handle(&fresh_report(0), &mut world, out)
    });
    assert!(
        close(&speeds(&outcome.events), 14.9),
        "{:?}",
        outcome.events
    );
}

#[test]
fn eqmac_slows_a_player_carrying_too_much_and_says_so_once_each_way() {
    let (mut world, mut motion) = eqmac_admitted();
    let encumbrance = |events: &[ClientEvent]| -> Vec<(bool, u32)> {
        events
            .iter()
            .filter_map(|event| match event {
                ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
                    session_id: 5,
                    event:
                        MotionAnswer::Encumbrance {
                            encumbered,
                            string_id,
                        },
                })) => Some((*encumbered, *string_id)),
                _ => None,
            })
            .collect()
    };
    let mut step = |command| {
        let outcome = testing::run_on(EQMAC, |out| motion.handle(&command, &mut world, out));
        outcome.result.unwrap();
        outcome.events
    };
    // The first report only learns the state.
    let events = step(report(0, 50));
    assert!(encumbrance(&events).is_empty() && granted(&events, 29.9));
    let events = step(report(0, 150));
    assert_eq!(encumbrance(&events), [(true, 0x3068)]);
    assert!(granted(&events, 29.9 * 0.75), "{events:?}");
    let events = step(report(0, 160));
    assert!(encumbrance(&events).is_empty(), "{events:?}");
    let events = step(report(0, 100));
    assert_eq!(encumbrance(&events), [(false, 0x3067)]);
    assert!(granted(&events, 29.9), "{events:?}");
}

#[test]
fn the_hosts_climb_goes_to_the_guard_of_an_admitted_player_only() {
    let climb =
        |per_step| ClientCommand::Motion(Stamp::now(5).on(MotionCommand::ClimbReach { per_step }));
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    world.player.admit(testing::player(7));
    let mut motion = Motion::new(true, false, None);
    // Before the admission there is no guard to tell.
    let outcome = testing::run(|out| motion.handle(&climb(3.15), &mut world, out));
    outcome.result.unwrap();
    assert!(matches!(outcome.events[..], [ClientEvent::Diagnostic(_)]));
    *world.admitted = Some(Instant::now());
    testing::run(|out| motion.admitted(&mut world, out))
        .result
        .unwrap();
    let outcome = testing::run(|out| motion.handle(&climb(3.15), &mut world, out));
    outcome.result.unwrap();
    assert!(outcome.events.is_empty(), "{:?}", outcome.events);
    let outcome = testing::run(|out| motion.handle(&climb(f32::NAN), &mut world, out));
    assert!(matches!(outcome.events[..], [ClientEvent::Diagnostic(_)]));
}

#[test]
fn titanium_grants_the_programs_speeds_with_its_own_wire_values() {
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    let mut player = testing::player(7);
    (player.run_speed, player.walk_speed, player.level) = (0.7, 0.46, 50);
    world.player.admit(player);
    *world.admitted = Some(Instant::now());
    let mut motion = Motion::new(false, false, None);
    let outcome = testing::run(|out| motion.admitted(&mut world, out));
    outcome.result.unwrap();
    assert!(
        speeds(&outcome.events).iter().all(Option::is_none),
        "granted before the report"
    );
    let outcome = testing::run(|out| motion.handle(&report(0, 50), &mut world, out));
    outcome.result.unwrap();
    assert!(granted(&outcome.events, 29.9), "{:?}", outcome.events);
    let calibration = world.body.motion.as_ref().unwrap().calibration().unwrap();
    // Forty times the input on the wire, cut toward zero, and the
    // velocity in units a tick.
    assert_eq!(calibration.animation, 28);
    assert_eq!(calibration.walk.unwrap().animation, 18);
    assert_eq!(calibration.backward.unwrap().animation, -18);
    assert_eq!(calibration.strafe.unwrap().animation, 0);
    assert!((calibration.velocity_scale - 0.05).abs() < f32::EPSILON);
    // A slow takes no more than 65% of the run speed off.
    let outcome = testing::run(|out| motion.handle(&report(-90, 50), &mut world, out));
    assert!(
        granted(&outcome.events, 0.245 * 42.667),
        "{:?}",
        outcome.events
    );
    let mut sentinel = report(0, u16::MAX);
    if let ClientCommand::Motion(Stamped {
        command:
            MotionCommand::SpeedInputs {
                state: SpeedInputState::Ready(inputs),
                ..
            },
        ..
    }) = &mut sentinel
    {
        inputs.capacity = 0;
        inputs.eqmac_fatigue = Some(eq_network_game::movement::EqMacFatigueInputs {
            strength: i64::MIN,
            stamina: None,
        });
    }
    let outcome = testing::run(|out| motion.handle(&sentinel, &mut world, out));
    outcome.result.unwrap();
    assert!(
        granted(&outcome.events, 29.9),
        "Titanium keeps its zero sentinel and ignores EQMac inputs"
    );
}

#[test]
fn the_player_dying_withdraws_movement_and_stops_the_body() {
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    world.player.admit(testing::player(7));
    *world.admitted = Some(Instant::now());
    let mut motion = Motion::new(false, false, None);
    testing::run(|out| motion.admitted(&mut world, out))
        .result
        .unwrap();
    let death = Message::Event(WorldEvent::Death(eq_network_game::zoning::Death {
        spawn_id: 7,
        killer_id: 0,
        corpse_id: 9,
        bind_zone_id: 2,
        killing_blow: None,
        corpse_name: None,
    }));
    let outcome = testing::run(|out| motion.observe(&death, &mut world, out));
    outcome.result.unwrap();
    assert!(matches!(
        outcome.events[..],
        [ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
            event: MotionAnswer::State {
                units_per_second: None,
                ..
            },
            ..
        }))]
    ));
    // The transfers feature hears the death too and stops the body; a
    // suspended session sends no heartbeat.
    world.died();
    let later = Instant::now() + STATIONARY_HEARTBEAT * 2;
    let outcome = testing::run(|out| motion.tick(later, &mut world, out));
    assert!(
        outcome.unreliable.is_empty(),
        "expected no unreliable packet, got {:?}",
        outcome.unreliable
    );
}
/// With a grant in force, inputs the host cannot prove keep the last ones
/// in force with no time limit (Adam's decision of 11-10, 6.451); a slower
/// bound it proves replaces them in place; the first exact report ends
/// both. Without a grant, a bound starts one and nothing provable waits.
#[test]
fn unproven_inputs_keep_a_grant_and_proven_bounds_slow_it_in_place() {
    use eq_network_game::{money::Wallet, movement::SpeedInputUnavailable, world::Coins};
    let unavailable = |revision| {
        ClientCommand::Motion(Stamp::now(5).on(MotionCommand::SpeedInputs {
            revision,
            report_id: 9,
            state: SpeedInputState::Unavailable(SpeedInputUnavailable::Inventory),
        }))
    };
    let inputs = |rate, weight| SpeedInputs {
        eqmac_fatigue: None,
        rate,
        weight,
        capacity: 100,
    };
    // Without a grant, unavailable inputs withdraw as before.
    let (mut world, mut motion) = eqmac_admitted();
    let output = testing::run_on(EQMAC, |out| motion.handle(&unavailable(1), &mut world, out));
    output.result.unwrap();
    assert!(withdrew(&output.events));
    assert_eq!(world_speed(&world), None);
    // A bound starts a grant from what the host could prove, as at a
    // zone-in with a term unproven from the start.
    let bounded = ClientCommand::Motion(Stamp::now(5).on(MotionCommand::SpeedInputs {
        revision: 1,
        report_id: 10,
        state: SpeedInputState::Bounded {
            inputs: inputs(0, 0),
            missing: SpeedInputUnavailable::Effects,
        },
    }));
    let output = testing::run_on(EQMAC, |out| motion.handle(&bounded, &mut world, out));
    output.result.unwrap();
    assert!(world_speed(&world).is_some());

    let (mut world, mut motion) = eqmac_admitted();
    testing::run_on(EQMAC, |out| motion.handle(&report(0, 0), &mut world, out))
        .result
        .unwrap();
    let full = world_speed(&world).unwrap();
    // With one, the grant and its inputs stay, noted once.
    let output = testing::run_on(EQMAC, |out| motion.handle(&unavailable(1), &mut world, out));
    output.result.unwrap();
    assert!(!withdrew(&output.events));
    assert_eq!(world_speed(&world), Some(full));
    assert_eq!(motion.unproven, Some(SpeedInputUnavailable::Inventory));
    // A coin change asks again; long after, the grant is still in force.
    *world.coins = Wallet {
        purse: Some(Coins {
            copper: 400,
            ..Coins::default()
        }),
        ..Wallet::default()
    }
    .into();
    let later = Instant::now() + Duration::from_secs(30);
    let output = testing::run_on(EQMAC, |out| motion.tick(later, &mut world, out));
    output.result.unwrap();
    let output = testing::run_on(EQMAC, |out| motion.tick(later, &mut world, out));
    output.result.unwrap();
    assert!(!withdrew(&output.events));
    assert_eq!(motion.revision, 2);
    assert_eq!(world_speed(&world), Some(full));
    // An old report cannot answer the new revision.
    testing::run_on(EQMAC, |out| motion.handle(&report(0, 0), &mut world, out))
        .result
        .unwrap();
    assert_eq!(world_speed(&world), Some(full));
    // A proven heavier load replaces the grant in place: slower.
    let heavier = ClientCommand::Motion(Stamp::now(5).on(MotionCommand::SpeedInputs {
        revision: 2,
        report_id: 11,
        state: SpeedInputState::Bounded {
            inputs: inputs(0, 150),
            missing: SpeedInputUnavailable::Effects,
        },
    }));
    let output = testing::run_on(EQMAC, |out| motion.handle(&heavier, &mut world, out));
    output.result.unwrap();
    assert!(!withdrew(&output.events));
    assert_eq!(motion.unproven, Some(SpeedInputUnavailable::Effects));
    let slowed = world_speed(&world).unwrap();
    assert!(slowed < full);
    // The first exact report ends it, in place.
    let exact = ClientCommand::Motion(Stamp::now(5).on(MotionCommand::SpeedInputs {
        revision: 2,
        report_id: 12,
        state: SpeedInputState::Ready(inputs(0, 10)),
    }));
    let output = testing::run_on(EQMAC, |out| motion.handle(&exact, &mut world, out));
    output.result.unwrap();
    assert!(!withdrew(&output.events));
    assert_eq!(motion.unproven, None);
    assert_eq!(world_speed(&world), Some(full));
    // A root the host proves, whatever else it cannot, withdraws.
    let rooted = ClientCommand::Motion(Stamp::now(5).on(MotionCommand::SpeedInputs {
        revision: 2,
        report_id: 13,
        state: SpeedInputState::Bounded {
            inputs: inputs(-1000, 10),
            missing: SpeedInputUnavailable::Effects,
        },
    }));
    let output = testing::run_on(EQMAC, |out| motion.handle(&rooted, &mut world, out));
    output.result.unwrap();
    assert!(!withdrew(&output.events));
    assert!(was_rooted(&output.events));
    assert_eq!(world_speed(&world), None);
}

/// After a root, a bound with a term still unproven starts the grant
/// again: a root that fades while a song runs does not leave the player
/// frozen until the song ends. The host proves the terms, so a bound is
/// taken as reported, slower or faster than the inputs in force.
#[test]
fn a_bound_restarts_after_a_root_and_is_taken_as_reported() {
    use eq_network_game::movement::SpeedInputUnavailable;
    let bounded = |report_id, rate, weight, capacity| {
        ClientCommand::Motion(Stamp::now(5).on(MotionCommand::SpeedInputs {
            revision: 1,
            report_id,
            state: SpeedInputState::Bounded {
                inputs: SpeedInputs {
                    eqmac_fatigue: None,
                    rate,
                    weight,
                    capacity,
                },
                missing: SpeedInputUnavailable::Effects,
            },
        }))
    };
    let (mut world, mut motion) = eqmac_admitted();
    testing::run_on(EQMAC, |out| motion.handle(&report(0, 50), &mut world, out))
        .result
        .unwrap();
    let full = world_speed(&world).unwrap();
    // Rooted while a song runs.
    let output = testing::run_on(EQMAC, |out| {
        motion.handle(&bounded(2, -1000, 50, 100), &mut world, out)
    });
    output.result.unwrap();
    assert!(!withdrew(&output.events));
    assert!(was_rooted(&output.events));
    assert!(world.body.motion.as_ref().unwrap().rooted());
    // The root fades; the song is still unproven.
    let output = testing::run_on(EQMAC, |out| {
        motion.handle(&bounded(3, 0, 50, 100), &mut world, out)
    });
    output.result.unwrap();
    assert!(!withdrew(&output.events));
    assert_eq!(world_speed(&world), Some(full));
    // A faster bound (a proven snare ended) is taken as reported.
    let output = testing::run_on(EQMAC, |out| {
        motion.handle(&bounded(4, 50, 0, 500), &mut world, out)
    });
    output.result.unwrap();
    assert!(world_speed(&world).unwrap() > full);
    assert_eq!(
        motion
            .inputs
            .map(|inputs| (inputs.rate, inputs.weight, inputs.capacity)),
        Some((50, 0, 500))
    );
    // A slower one applies too, and an exact report replaces it.
    testing::run_on(EQMAC, |out| {
        motion.handle(&bounded(5, -50, 50, 100), &mut world, out)
    })
    .result
    .unwrap();
    assert!(world_speed(&world).unwrap() < full);
    let exact = ClientCommand::Motion(Stamp::now(5).on(MotionCommand::SpeedInputs {
        revision: 1,
        report_id: 6,
        state: SpeedInputState::Ready(SpeedInputs {
            eqmac_fatigue: None,
            rate: 0,
            weight: 50,
            capacity: 100,
        }),
    }));
    testing::run_on(EQMAC, |out| motion.handle(&exact, &mut world, out))
        .result
        .unwrap();
    assert_eq!(world_speed(&world), Some(full));
    assert_eq!(motion.unproven, None);
}

/// The guard takes its bound from the grant in force in the same step: a
/// sample at the old rate after a proven snare slows the grant is refused.
#[test]
fn a_sample_at_the_old_rate_after_a_slower_grant_is_refused() {
    use eq_network_game::movement::SpeedInputUnavailable;
    let (mut world, mut motion) = eqmac_admitted();
    testing::run_on(EQMAC, |out| motion.handle(&report(0, 0), &mut world, out))
        .result
        .unwrap();
    let full = world_speed(&world).unwrap();
    let origin = world.body.position().unwrap();
    let start = Instant::now() + Duration::from_millis(100);
    let along = |dx: f32| Position {
        x: origin.x + dx,
        ..origin
    };
    let first = Stamp {
        session_id: 5,
        created: start,
    }
    .on(MovementRequest::new(MovementMode::Forward, along(0.5)));
    let output = testing::run_on(EQMAC, |out| {
        Motion::step_at(first.as_ref(), start, &mut world, out)
    });
    output.result.unwrap();
    assert!(!output.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
            event: MotionAnswer::Sent {
                refused: Some(_),
                ..
            },
            ..
        }))
    )));
    let snared = ClientCommand::Motion(Stamp::now(5).on(MotionCommand::SpeedInputs {
        revision: 1,
        report_id: 9,
        state: SpeedInputState::Bounded {
            inputs: SpeedInputs {
                eqmac_fatigue: None,
                rate: -50,
                weight: 0,
                capacity: 100,
            },
            missing: SpeedInputUnavailable::Effects,
        },
    }));
    testing::run_on(EQMAC, |out| motion.handle(&snared, &mut world, out))
        .result
        .unwrap();
    let slowed = world_speed(&world).unwrap();
    assert!(slowed < full);
    // Half a second at the full rate is beyond the snared grant.
    let later = start + Duration::from_millis(500);
    let fast = Stamp {
        session_id: 5,
        created: later,
    }
    .on(MovementRequest::new(
        MovementMode::Forward,
        along(0.5 + full * 0.5),
    ));
    let output = testing::run_on(EQMAC, |out| {
        Motion::step_at(fast.as_ref(), later, &mut world, out)
    });
    output.result.unwrap();
    assert!(
        output.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
                event: MotionAnswer::Sent {
                    refused: Some(_),
                    ..
                },
                ..
            }))
        )),
        "{:?}",
        output.events
    );
}

/// A Bard's song pulses refresh a buff on the player every few seconds.
/// The program reads its speed modifier live and stops input only for a
/// stun, a freeze or not standing (read R7, 0x4a1d74), so each pulse asks
/// the host again while the grant goes on: no withdrawal, no stop.
#[test]
fn a_song_pulse_keeps_the_grant_and_sends_no_stop() {
    use eq_network_game::buffs::BuffUpdate;
    let (mut world, mut motion) = eqmac_admitted();
    testing::run_on(EQMAC, |out| motion.handle(&report(0, 0), &mut world, out))
        .result
        .unwrap();
    let full = world_speed(&world);
    let origin = world.body.position().unwrap();
    let moved = Position {
        x: origin.x + 1.0,
        ..origin
    };
    let now = Instant::now() + Duration::from_millis(100);
    let step = Stamp {
        session_id: 5,
        created: now,
    }
    .on(MovementRequest::new(MovementMode::Forward, moved));
    testing::run_on(EQMAC, |out| {
        Motion::step_at(step.as_ref(), now, &mut world, out)
    })
    .result
    .unwrap();
    for pulse in 0_u64..5 {
        let revision = motion.revision;
        let refreshed = Message::Event(WorldEvent::Buff(BuffUpdate {
            spell_id: 700,
            entity_id: 7,
            slot: 0,
            applies: eq_network_game::buffs::Applies::BySlot,
            record_type: 2,
            buff: None,
        }));
        let output = testing::run_on(EQMAC, |out| motion.observe(&refreshed, &mut world, out));
        output.result.unwrap();
        assert_eq!(speeds(&output.events), Vec::<Option<f32>>::new(), "{pulse}");
        assert_eq!(output.unreliable, [], "{pulse}");
        assert_eq!(motion.revision, revision + 1);
        assert_eq!(world_speed(&world), full);
        // The host answers before the next pulse.
        let answer = ClientCommand::Motion(Stamp::now(5).on(MotionCommand::SpeedInputs {
            revision: motion.revision,
            report_id: pulse + 2,
            state: SpeedInputState::Ready(SpeedInputs {
                eqmac_fatigue: Some(eq_network_game::movement::EqMacFatigueInputs {
                    strength: 100,
                    stamina: Some(100),
                }),
                rate: 0,
                weight: 0,
                capacity: 100,
            }),
        }));
        let output = testing::run_on(EQMAC, |out| motion.handle(&answer, &mut world, out));
        output.result.unwrap();
        assert!(!withdrew(&output.events));
        assert_eq!(world_speed(&world), full);
    }
}

/// A root is a grant at no speed (read R18, 0x410fdb zeroes the speed
/// once and blocks nothing else): no withdrawal at the landing, none
/// at each song pulse while rooted, a turn in place goes out, and the
/// fade grants the speed again in place. Run 2026-11-11 row 3 withdrew
/// ten times.
#[test]
fn a_root_grants_no_speed_and_withdraws_nothing_through_pulses_and_the_fade() {
    use eq_network_game::buffs::BuffUpdate;
    let (mut world, mut motion) = eqmac_admitted();
    testing::run_on(EQMAC, |out| motion.handle(&report(0, 0), &mut world, out))
        .result
        .unwrap();
    let full = world_speed(&world);
    let answer = |motion: &Motion, report_id: u64, rate: i16| {
        ClientCommand::Motion(Stamp::now(5).on(MotionCommand::SpeedInputs {
            revision: motion.revision,
            report_id,
            state: SpeedInputState::Ready(SpeedInputs {
                eqmac_fatigue: Some(eq_network_game::movement::EqMacFatigueInputs {
                    strength: 100,
                    stamina: Some(100),
                }),
                rate,
                weight: 0,
                capacity: 100,
            }),
        }))
    };
    let pulse = Message::Event(WorldEvent::Buff(BuffUpdate {
        spell_id: 230,
        entity_id: 7,
        slot: 0,
        applies: eq_network_game::buffs::Applies::BySlot,
        record_type: 0,
        buff: None,
    }));
    // The root lands.
    let output = testing::run_on(EQMAC, |out| motion.observe(&pulse, &mut world, out));
    output.result.unwrap();
    assert!(!withdrew(&output.events));
    let output = testing::run_on(EQMAC, |out| {
        motion.handle(&answer(&motion, 2, -10_000), &mut world, out)
    });
    output.result.unwrap();
    assert_eq!(speeds(&output.events), [Some(0.0)]);
    assert!(world.body.motion.as_ref().unwrap().rooted());
    // Song pulses while rooted withdraw nothing and grant nothing new.
    for report_id in 3..6 {
        let output = testing::run_on(EQMAC, |out| motion.observe(&pulse, &mut world, out));
        output.result.unwrap();
        assert_eq!(speeds(&output.events), Vec::<Option<f32>>::new());
        let output = testing::run_on(EQMAC, |out| {
            motion.handle(&answer(&motion, report_id, -10_000), &mut world, out)
        });
        output.result.unwrap();
        assert_eq!(speeds(&output.events), Vec::<Option<f32>>::new());
    }
    // A turn in place goes out while rooted; a step does not.
    let origin = world.body.position().unwrap();
    let now = Instant::now() + Duration::from_millis(300);
    let turned = Position {
        heading: origin.heading + 32.0,
        ..origin
    };
    let turn = Stamp {
        session_id: 5,
        created: now,
    }
    .on(MovementRequest::new(MovementMode::Forward, turned));
    let output = testing::run_on(EQMAC, |out| {
        Motion::step_at(turn.as_ref(), now, &mut world, out)
    });
    output.result.unwrap();
    assert_eq!(output.unreliable.len(), 1, "{:?}", output.events);
    assert_eq!(world.body.position().unwrap().heading, turned.heading);
    // The fade grants the speed again, in place.
    let output = testing::run_on(EQMAC, |out| motion.observe(&pulse, &mut world, out));
    output.result.unwrap();
    let output = testing::run_on(EQMAC, |out| {
        motion.handle(&answer(&motion, 9, 0), &mut world, out)
    });
    output.result.unwrap();
    assert!(!withdrew(&output.events));
    assert_eq!(speeds(&output.events), [full]);
    assert!(!world.body.motion.as_ref().unwrap().rooted());
}

/// The speed the session grants the player now, if any.
/// A same-zone relocation (summon, GM move) or a local pad crossing,
/// which the transfers feature has already made, keeps a grant in force
/// as a correction does: no withdrawal, the calibration again at once,
/// the inputs asked for again (read R18, the same-zone warp 0x48aaa6).
/// Without a grant both wait for the host as before.
#[test]
fn a_relocation_or_pad_crossing_keeps_a_grant_in_force() {
    let landing = |world: &World| Position {
        x: world.body.position().unwrap().x + 40.0,
        ..world.body.position().unwrap()
    };
    let moves = |position: Position| {
        [
            WorldEvent::SameZoneRelocated(eq_network_game::zoning::SameZoneRelocation {
                session_id: 5,
                spawn_id: 7,
                position,
            }),
            WorldEvent::LocalPadCrossed(eq_network_game::zoning::LocalPadCrossing {
                revision: 1,
                session_id: 5,
                spawn_id: 7,
                entry: position,
                landing: position,
            }),
        ]
    };
    for index in 0..2 {
        // With a grant in force.
        let (mut world, mut motion) = eqmac_admitted();
        testing::run_on(EQMAC, |out| motion.handle(&report(0, 0), &mut world, out))
            .result
            .unwrap();
        let full = world_speed(&world);
        assert!(full.is_some());
        let position = landing(&world);
        world.correct_own(position, Instant::now()).unwrap();
        let revision = motion.revision;
        let event = Message::Event(moves(position)[index].clone());
        let output = testing::run_on(EQMAC, |out| motion.observe(&event, &mut world, out));
        output.result.unwrap();
        assert!(!withdrew(&output.events), "{index}: {:?}", output.events);
        assert_eq!(world_speed(&world), full, "{index}");
        assert_eq!(motion.revision, revision + 1, "{index}");
        assert_eq!(world.body.position(), Some(position));
        // Without one: the host is asked and movement waits.
        let (mut world, mut motion) = eqmac_admitted();
        let position = landing(&world);
        world.correct_own(position, Instant::now()).unwrap();
        let revision = motion.revision;
        let event = Message::Event(moves(position)[index].clone());
        let output = testing::run_on(EQMAC, |out| motion.observe(&event, &mut world, out));
        output.result.unwrap();
        assert!(withdrew(&output.events), "{index}: {:?}", output.events);
        assert_eq!(world_speed(&world), None, "{index}");
        assert_eq!(motion.revision, revision + 1, "{index}");
    }
}

fn world_speed(world: &World) -> Option<f32> {
    world
        .body
        .motion
        .as_ref()
        .and_then(MotionSession::calibration)
        .map(|speeds| speeds.units_per_second)
}

/// Whether the events grant the player rooted: at no speed.
fn was_rooted(events: &[ClientEvent]) -> bool {
    events.iter().any(|event| {
        matches!(
            event,
            ClientEvent::World(WorldEvent::MotionAnswer(Admitted { event: MotionAnswer::State { units_per_second: Some(speed), .. }, .. })) if *speed == 0.0
        )
    })
}

/// Whether the events withdraw movement, keeping falls.
fn withdrew(events: &[ClientEvent]) -> bool {
    events.iter().any(|event| {
        matches!(
            event,
            ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
                event: MotionAnswer::State {
                    units_per_second: None,
                    falls: true,
                    ..
                },
                ..
            }))
        )
    })
}

/// Eating, drinking or picking something up keeps the grant until the
/// host's new inputs land, so a jump or autorun under way goes on; the
/// answer replaces the grant, and a request never answered lapses.
#[test]
fn a_change_in_belongings_keeps_the_grant_until_the_new_inputs_land() {
    use eq_network_game::{money::Wallet, world::Coins};
    let (mut world, mut motion) = eqmac_admitted();
    testing::run_on(EQMAC, |out| motion.handle(&report(0, 0), &mut world, out))
        .result
        .unwrap();
    let coins = |copper| Wallet {
        purse: Some(Coins {
            copper,
            ..Coins::default()
        }),
        ..Wallet::default()
    };
    let before = world_speed(&world);
    assert!(before.is_some());
    let revision = motion.revision;
    *world.coins = coins(400).into();
    let outcome = testing::run_on(EQMAC, |out| motion.tick(Instant::now(), &mut world, out));
    outcome.result.unwrap();
    // Asked again, nothing withdrawn, the grant exactly as it was.
    assert_eq!(motion.revision, revision + 1);
    assert_eq!(speeds(&outcome.events), Vec::<Option<f32>>::new());
    assert_eq!(world_speed(&world), before);
    assert!(motion.kept_since.is_some());
    // Health still applies at once while the weight is stale.
    let hurt = Message::Event(WorldEvent::HitPoints {
        spawn_id: 7,
        current: 40,
        maximum: 500,
        items: eq_network_game::world::ItemHitPoints::LeftOutOfCurrent,
    });
    testing::run_on(EQMAC, |out| motion.observe(&hurt, &mut world, out))
        .result
        .unwrap();
    testing::run_on(EQMAC, |out| motion.tick(Instant::now(), &mut world, out))
        .result
        .unwrap();
    let slowed = world_speed(&world).unwrap();
    assert!(slowed < before.unwrap());
    assert!(motion.kept_since.is_some());
    let healed = Message::Event(WorldEvent::HitPoints {
        spawn_id: 7,
        current: 500,
        maximum: 500,
        items: eq_network_game::world::ItemHitPoints::LeftOutOfCurrent,
    });
    testing::run_on(EQMAC, |out| motion.observe(&healed, &mut world, out))
        .result
        .unwrap();
    testing::run_on(EQMAC, |out| motion.tick(Instant::now(), &mut world, out))
        .result
        .unwrap();
    assert_eq!(world_speed(&world), before);
    // The answer replaces it: heavier, so slower.
    let answer = |revision| {
        ClientCommand::Motion(Stamp::now(5).on(MotionCommand::SpeedInputs {
            revision,
            report_id: 1,
            state: SpeedInputState::Ready(SpeedInputs {
                eqmac_fatigue: None,
                rate: 0,
                weight: 150,
                capacity: 100,
            }),
        }))
    };
    let current = answer(motion.revision);
    testing::run_on(EQMAC, |out| motion.handle(&current, &mut world, out))
        .result
        .unwrap();
    assert!(motion.kept_since.is_none());
    let after = world_speed(&world).unwrap();
    assert!(after < before.unwrap());
    // A request never answered keeps the grant past the notice, and the
    // late answer to it still lands in place.
    *world.coins = coins(500).into();
    testing::run_on(EQMAC, |out| motion.tick(Instant::now(), &mut world, out))
        .result
        .unwrap();
    assert_eq!(world_speed(&world), Some(after));
    let late = Instant::now() + KEPT_GRANT_NOTICE + Duration::from_millis(10);
    let outcome = testing::run_on(EQMAC, |out| motion.tick(late, &mut world, out));
    outcome.result.unwrap();
    assert!(!withdrew(&outcome.events));
    assert_eq!(world_speed(&world), Some(after));
    let late_answer = answer(motion.revision);
    testing::run_on(EQMAC, |out| motion.handle(&late_answer, &mut world, out))
        .result
        .unwrap();
    assert_eq!(world_speed(&world), Some(after));
}

fn motion_with_known_inventory(
    inventory: eq_network_game::inventory::Inventory,
) -> (World, Motion) {
    use eq_network_game::{money::Wallet, world::Coins};
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    let mut player = testing::player(7);
    (player.run_speed, player.walk_speed, player.level) = (0.7, 0.46, 50);
    world.player.admit(player);
    *world.admitted = Some(Instant::now());
    *world.inventory = inventory.into();
    *world.coins = Wallet {
        purse: Some(Coins::default()),
        bank: Some(Coins::default()),
        ..Wallet::default()
    }
    .into();
    let mut motion = Motion::new(true, true, None);
    testing::run(|out| motion.admitted(&mut world, out))
        .result
        .unwrap();
    (world, motion)
}

fn project_cursor_drop(inventory: &mut eq_network_game::inventory::Inventory) {
    use eq_network_game::inventory::{InventoryDropProjection, InventorySlot, InventoryUpdate};
    let projection = InventoryDropProjection {
        revision: inventory.revision(),
        item: Box::new(inventory.items()[&InventorySlot::CURSOR].clone()),
    };
    inventory.apply(InventoryUpdate::GroundDropProjected(projection));
}

#[test]
fn pending_drop_grants_only_with_a_current_carried_weight_bound() {
    use eq_network_game::{
        inventory::{Inventory, InventorySlot, InventoryUpdate, WeightUnavailable},
        GameDialect,
    };
    use std::num::NonZeroU32;

    let mut original = testing::item(InventorySlot::CURSOR.0);
    original.details.weight_tenths = 50;
    original.rules.ground_drop_serial = NonZeroU32::new(17);
    let mut heavier = original.clone();
    heavier.details.weight_tenths = 1_500;
    heavier.rules.ground_drop_serial = NonZeroU32::new(18);
    let mut inventory = Inventory::default();
    inventory.apply(InventoryUpdate::Snapshot(vec![original.clone()]));

    let (mut world, mut motion) = motion_with_known_inventory(inventory.clone());
    let report_at = |revision, weight| {
        ClientCommand::Motion(Stamp::now(5).on(MotionCommand::SpeedInputs {
            revision,
            report_id: revision,
            state: SpeedInputState::Ready(SpeedInputs {
                eqmac_fatigue: None,
                rate: 0,
                weight,
                capacity: 200,
            }),
        }))
    };
    let weight = |inventory: &Inventory| inventory.carried_weight_tenths(GameDialect::Titanium, 0);
    assert_eq!(weight(&inventory), Ok(50));
    let ready = report_at(motion.revision, 5);
    let outcome = testing::run(|out| motion.handle(&ready, &mut world, out));
    outcome.result.unwrap();
    assert!(matches!(
        acceptances(&outcome.events)[..],
        [SpeedInputAcceptance { granted: true, .. }]
    ));

    project_cursor_drop(&mut inventory);
    assert_eq!(weight(&inventory), Ok(50));
    inventory.apply(InventoryUpdate::Cursor(vec![heavier.clone()]));
    assert!(!inventory.stale());
    assert_eq!(
        inventory.items().get(&InventorySlot::CURSOR),
        Some(&heavier)
    );
    assert_eq!(inventory.queued().count(), 0);
    assert_eq!(weight(&inventory), Ok(1_550));
    *world.inventory = inventory.clone().into();
    // The grant is kept while the host works the new weight out ...
    let outcome = testing::run(|out| motion.tick(Instant::now(), &mut world, out));
    outcome.result.unwrap();
    assert!(!withdrew(&outcome.events));
    assert!(world.body.motion.as_ref().unwrap().calibration().is_some());
    // ... and an answer under the drop's bound is taken at the bound,
    // the heaviest the player can carry: slower, never stopped.
    let underweight = report_at(motion.revision, 5);
    let outcome = testing::run(|out| motion.handle(&underweight, &mut world, out));
    outcome.result.unwrap();
    assert!(!withdrew(&outcome.events));
    assert!(world.body.motion.as_ref().unwrap().calibration().is_some());
    assert_eq!(motion.inputs.map(|inputs| inputs.weight), Some(155));
    assert!(motion.unproven.is_some());
    assert!(matches!(
        acceptances(&outcome.events)[..],
        [SpeedInputAcceptance { granted: true, .. }]
    ));
    assert!(world.inventory.ground_drop_projected());
    let none: [SpeedInputAcceptance; 0] = [];

    let bounded = report_at(motion.revision, 155);
    let outcome = testing::run(|out| motion.handle(&bounded, &mut world, out));
    outcome.result.unwrap();
    assert!(motion.unproven.is_none());
    assert!(world.body.motion.as_ref().unwrap().calibration().is_some());
    assert!(world.inventory.ground_drop_projected());

    inventory.apply(InventoryUpdate::Remove(InventorySlot::CURSOR));
    assert_eq!(weight(&inventory), Err(WeightUnavailable::Inventory));
    *world.inventory = inventory.clone().into();
    let outcome = testing::run(|out| motion.tick(Instant::now(), &mut world, out));
    outcome.result.unwrap();
    // No bound to check: the report is taken as a bound, the weight no
    // lower than in force.
    let stale = report_at(motion.revision, 155);
    let outcome = testing::run(|out| motion.handle(&stale, &mut world, out));
    outcome.result.unwrap();
    assert!(!withdrew(&outcome.events));
    assert_eq!(motion.inputs.map(|inputs| inputs.weight), Some(155));
    assert!(motion.unproven.is_some());

    inventory.apply(InventoryUpdate::Snapshot(vec![heavier]));
    assert_eq!(weight(&inventory), Ok(1_500));
    *world.inventory = inventory.into();
    let outcome = testing::run(|out| motion.handle(&underweight, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(acceptances(&outcome.events), none);
    let recovered = report_at(motion.revision, 150);
    let outcome = testing::run(|out| motion.handle(&recovered, &mut world, out));
    outcome.result.unwrap();
    assert!(matches!(
        acceptances(&outcome.events)[..],
        [SpeedInputAcceptance {
            granted: true,
            inputs: SpeedInputs { weight: 150, .. },
            ..
        }]
    ));
    assert!(!world.inventory.ground_drop_projected());
}

/// The session holds the belongings, so a report lighter than they are is
/// raised to their weight with no drop pending too; a heavier one stands, and
/// a report's own reason for being a bound is kept.
#[test]
fn a_report_lighter_than_the_belongings_is_raised_to_their_weight() {
    use eq_network_game::{
        inventory::{Inventory, InventorySlot, InventoryUpdate},
        movement::SpeedInputUnavailable,
    };

    let mut pack = testing::item(InventorySlot(22).0);
    pack.details.weight_tenths = 1_500;
    let mut inventory = Inventory::default();
    inventory.apply(InventoryUpdate::Snapshot(vec![pack]));
    let (mut world, mut motion) = motion_with_known_inventory(inventory);
    let of = |weight| SpeedInputs {
        eqmac_fatigue: None,
        rate: 0,
        weight,
        capacity: 100,
    };
    let mut reported = |report_id, state| {
        let report = ClientCommand::Motion(Stamp::now(5).on(MotionCommand::SpeedInputs {
            revision: motion.revision,
            report_id,
            state,
        }));
        testing::run(|out| motion.handle(&report, &mut world, out))
            .result
            .unwrap();
        let granted = world.body.motion.as_ref().unwrap().calibration();
        (
            motion.inputs.unwrap().weight,
            motion.unproven,
            granted.unwrap().units_per_second,
        )
    };
    let (weight, unproven, loaded) = reported(1, SpeedInputState::Ready(of(150)));
    assert_eq!((weight, unproven), (150, None));
    let (weight, unproven, claimed_light) = reported(2, SpeedInputState::Ready(of(0)));
    assert_eq!(
        (weight, unproven),
        (150, Some(SpeedInputUnavailable::Inventory))
    );
    assert!((claimed_light - loaded).abs() < 0.001);
    let (weight, unproven, _) = reported(
        3,
        SpeedInputState::Bounded {
            inputs: of(0),
            missing: SpeedInputUnavailable::Effects,
        },
    );
    assert_eq!(
        (weight, unproven),
        (150, Some(SpeedInputUnavailable::Effects))
    );
    let (weight, unproven, heavier) = reported(4, SpeedInputState::Ready(of(180)));
    assert_eq!((weight, unproven), (180, None));
    assert!(heavier < loaded);
}

/// While a ground drop is pending and no weight bound can be worked out,
/// a report over a grant in force is still taken as a bound: a lighter
/// weight changes nothing, and a root in it withdraws.
#[test]
fn a_pending_drop_without_a_bound_never_masks_a_root() {
    use eq_network_game::inventory::{
        Inventory, InventorySlot, InventoryUpdate, WeightUnavailable,
    };
    use std::num::NonZeroU32;

    let mut held = testing::item(InventorySlot::CURSOR.0);
    held.details.weight_tenths = 50;
    held.rules.ground_drop_serial = NonZeroU32::new(17);
    let mut inventory = Inventory::default();
    inventory.apply(InventoryUpdate::Snapshot(vec![held.clone()]));
    let (mut world, mut motion) = motion_with_known_inventory(inventory.clone());
    let report_at = |revision, report_id, rate, weight| {
        ClientCommand::Motion(Stamp::now(5).on(MotionCommand::SpeedInputs {
            revision,
            report_id,
            state: SpeedInputState::Ready(SpeedInputs {
                eqmac_fatigue: None,
                rate,
                weight,
                capacity: 200,
            }),
        }))
    };
    let first = report_at(motion.revision, 1, 0, 5);
    testing::run(|out| motion.handle(&first, &mut world, out))
        .result
        .unwrap();
    let full = world.body.motion.as_ref().unwrap().calibration().is_some();
    assert!(full);

    project_cursor_drop(&mut inventory);
    inventory.apply(InventoryUpdate::Remove(InventorySlot::CURSOR));
    assert_eq!(
        inventory.carried_weight_tenths(eq_network_game::GameDialect::Titanium, 0),
        Err(WeightUnavailable::Inventory)
    );
    *world.inventory = inventory.into();
    assert!(world.inventory.ground_drop_projected());
    let outcome = testing::run(|out| motion.tick(Instant::now(), &mut world, out));
    outcome.result.unwrap();
    assert!(!withdrew(&outcome.events));

    let lighter = report_at(motion.revision, 2, 0, 3);
    let outcome = testing::run(|out| motion.handle(&lighter, &mut world, out));
    outcome.result.unwrap();
    assert!(!withdrew(&outcome.events));
    assert!(world.body.motion.as_ref().unwrap().calibration().is_some());
    assert_eq!(motion.inputs.map(|inputs| inputs.weight), Some(5));

    let rooted = report_at(motion.revision, 3, -1000, 3);
    let outcome = testing::run(|out| motion.handle(&rooted, &mut world, out));
    outcome.result.unwrap();
    assert!(!withdrew(&outcome.events));
    assert!(was_rooted(&outcome.events));
}

/// A same-zone relocation or a refused transfer's rewind corrects the
/// player without asking for the inputs again, after telling the host its
/// movement was withdrawn. The grant that follows the fresh calibration
/// carries its receipt again, so the host's wait for one ends; a tick
/// that changes nothing stays quiet.
#[test]
fn a_fresh_calibration_after_a_correction_reissues_the_receipt() {
    let (mut world, mut motion) = eqmac_admitted();
    let receipts = |events: &[ClientEvent]| -> Vec<(bool, bool)> {
        events
            .iter()
            .filter_map(|event| match event {
                ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
                    event:
                        MotionAnswer::State {
                            units_per_second, ..
                        },
                    ..
                })) => Some((false, units_per_second.is_some())),
                ClientEvent::World(WorldEvent::SpeedInputsAccepted(accepted)) => {
                    Some((true, accepted.granted))
                }
                _ => None,
            })
            .collect()
    };
    let outcome = testing::run_on(EQMAC, |out| motion.handle(&report(0, 50), &mut world, out));
    outcome.result.unwrap();
    assert_eq!(receipts(&outcome.events), [(false, true), (true, true)]);
    let outcome = testing::run_on(EQMAC, |out| motion.tick(Instant::now(), &mut world, out));
    outcome.result.unwrap();
    assert_eq!(receipts(&outcome.events), []);
    world.correct_own(at(1.0), Instant::now()).unwrap();
    assert!(world.body.motion.as_ref().unwrap().calibration().is_none());
    let outcome = testing::run_on(EQMAC, |out| motion.tick(Instant::now(), &mut world, out));
    outcome.result.unwrap();
    assert_eq!(receipts(&outcome.events), [(false, true), (true, true)]);
    assert_eq!(motion.revision, 1);
}

/// A spell landing on the player asks for the speed inputs again by the
/// server type's landing flag, not a fixed one: 4 where the server type
/// says 4, nothing where it is unchecked.
#[test]
fn a_spell_landing_asks_for_inputs_again_by_the_server_types_flag() {
    use eq_network_game::buffs::SpellEffect;
    let landing = |effect_flag| {
        Message::Event(WorldEvent::SpellEffect(SpellEffect {
            target_id: 7,
            caster_id: 7,
            caster_level: 50,
            instrument_modifier: 10,
            spell_id: 278,
            spell_level: 50,
            effect_flag,
            push: None,
        }))
    };
    let granted_again = |motion: &mut Motion, world: &mut World| {
        testing::run_on(EQMAC, |out| motion.handle(&report(0, 50), world, out))
            .result
            .unwrap();
        assert!(world.body.motion.as_ref().unwrap().calibration().is_some());
    };
    let (mut world, mut motion) = eqmac_admitted();
    motion.spell_landing = Some(4);
    granted_again(&mut motion, &mut world);
    let revision = motion.revision;
    // Another flag is not a landing.
    testing::run_on(EQMAC, |out| motion.observe(&landing(0), &mut world, out))
        .result
        .unwrap();
    assert_eq!(motion.revision, revision);
    assert!(world.body.motion.as_ref().unwrap().calibration().is_some());
    // A landing asks again, and the grant goes on meanwhile.
    let output = testing::run_on(EQMAC, |out| motion.observe(&landing(4), &mut world, out));
    output.result.unwrap();
    assert_eq!(speeds(&output.events), Vec::<Option<f32>>::new());
    assert_eq!(motion.revision, revision + 1);
    assert!(world.body.motion.as_ref().unwrap().calibration().is_some());
    assert!(world.take_news().iter().any(|message| matches!(
        message,
        Message::Event(WorldEvent::MotionAnswer(Admitted { event: MotionAnswer::SpeedInputsRequired { revision: asked, .. }, .. }))
            if *asked == revision + 1
    )));
    // Unchecked for the server type: no action is a landing.
    let (mut world, mut motion) = eqmac_admitted();
    granted_again(&mut motion, &mut world);
    let revision = motion.revision;
    testing::run_on(EQMAC, |out| motion.observe(&landing(4), &mut world, out))
        .result
        .unwrap();
    assert_eq!(motion.revision, revision);
    assert!(world.body.motion.as_ref().unwrap().calibration().is_some());
}
