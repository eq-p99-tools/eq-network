//! Clock-driven session enforcement with fabricated values, no live traffic.
use super::*;
use crate::client::session::{control::Stuns, feature::testing};
use eq_network_game::movement::{DiagonalRates, MovementMode};
use eq_network_game::{movement::MotionAnswer, stamp::Admitted};
use eq_network_game::{movement::MotionCommand, stamp::Stamp};
use std::time::Duration;

fn setup(start: Instant) -> World {
    let mut world = World::new(12);
    world.player.admit(testing::player(7));
    *world.own_spawn = Some(7);
    *world.admitted = Some(start);
    let mut motion = MotionSession::new(12, 7, Position::default(), start)
        .unwrap()
        .with_falls(true)
        .with_jump(Some((44.55, 400.0)));
    motion
        .calibrate(
            MotionCalibration {
                swim_backward_units_per_second: None,
                swim: None,
                diagonal: DiagonalRates::default(),
                units_per_second: 6.0,
                velocity_scale: 0.05,
                animation: 12,
                strafe: None,
                walk: None,
                backward: None,
            },
            start,
        )
        .unwrap();
    world.body.admit(motion);
    world
}

fn stun(world: &mut World, now: Instant) {
    testing::run(|out| {
        Stuns::observe_at(
            &Message::Event(WorldEvent::Stun(Some(Duration::from_secs(2)))),
            now,
            world,
            out,
        )
    })
    .result
    .unwrap();
}

fn request(created: Instant, position: Position) -> Stamped<MovementRequest> {
    Stamp {
        session_id: 12,
        created,
    }
    .on(MovementRequest {
        mode: MovementMode::Fall,
        heading: eq_network_game::movement::HeadingUpdate::Rate,
        position,
        support: None,
        vertical_speed: None,
        history: None,
        asked: true,
        deflected: false,
    })
}

#[test]
fn stun_refuses_horizontal_turn_new_jump_and_grounded_rise_before_any_send() {
    let start = Instant::now();
    let mut world = setup(start);
    stun(&mut world, start + Duration::from_millis(100));
    let now = start + Duration::from_millis(200);
    for position in [
        Position {
            x: 0.1,
            ..Position::default()
        },
        Position {
            heading: 10.0,
            ..Position::default()
        },
        Position {
            z: 0.1,
            ..Position::default()
        },
    ] {
        let output = testing::run(|out| {
            Motion::step_at(request(now, position).as_ref(), now, &mut world, out)
        });
        output.result.unwrap();
        assert!(output.sent.is_empty() && output.unreliable.is_empty());
        assert!(matches!(
            output.events[..],
            [ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
                event: MotionAnswer::Sent {
                    refused: Some(_),
                    ..
                },
                ..
            }))]
        ));
        assert_eq!(world.body.position(), Some(Position::default()));
    }
    let mut motion = Motion::new(true, true, None);
    let output = testing::run(|out| motion.jump(now, JumpPosture::StandIfDucked, &mut world, out));
    output.result.unwrap();
    assert_eq!(
        output.sent,
        Vec::<eq_network_game::command::EncodedCommand>::new()
    );
    // A vertical descent still goes through the original calibrated owner.
    let falling = request(
        now,
        Position {
            z: -1.0,
            ..Position::default()
        },
    );
    let output = testing::run(|out| Motion::step_at(falling.as_ref(), now, &mut world, out));
    output.result.unwrap();
    assert_eq!(output.unreliable.len(), 1);
    assert_eq!(world.body.position(), Some(falling.command.position));
}

#[test]
fn prior_jump_and_corrections_survive_stun_but_transfer_and_death_still_suspend_motion() {
    let start = Instant::now();
    let mut world = setup(start);
    world.body.motion_mut().unwrap().jumped();
    let calibration = world.body.motion_mut().unwrap().calibration();
    stun(&mut world, start + Duration::from_millis(50));
    assert_eq!(world.body.motion_mut().unwrap().calibration(), calibration);
    let now = start + Duration::from_millis(100);
    let rising = request(
        now,
        Position {
            z: 1.0,
            ..Position::default()
        },
    );
    let output = testing::run(|out| Motion::step_at(rising.as_ref(), now, &mut world, out));
    output.result.unwrap();
    assert_eq!(world.body.position(), Some(rising.command.position));
    assert_eq!(output.unreliable.len(), 1);

    let corrected = Position {
        x: 80.0,
        z: 10.0,
        ..Position::default()
    };
    world.correct_own(corrected, now).unwrap();
    assert!(world.control.stunned());
    assert_eq!(world.body.position(), Some(corrected));
    assert_eq!(world.player.as_ref().unwrap().position, corrected);
    world
        .transfer_offered(
            eq_network_game::zoning::ZoneOffer {
                zone_id: 2,
                instance_id: 0,
                position: corrected,
                reason: 1,
                to_bind: false,
                solicited: true,
            },
            now,
        )
        .unwrap();
    let suspended = request(
        start + Duration::from_millis(200),
        Position {
            z: 9.0,
            ..corrected
        },
    );
    let output = testing::run(|out| {
        Motion::step_at(suspended.as_ref(), suspended.stamp.created, &mut world, out)
    });
    output.result.unwrap();
    assert_eq!(
        output.unreliable,
        Vec::<eq_network_game::command::EncodedCommand>::new()
    );
    world
        .transfer_refused(start + Duration::from_millis(250))
        .unwrap();
    assert!(world.control.stunned());
    world.died();
    let output = testing::run(|out| world.body.heartbeat(start + Duration::from_secs(5), out));
    output.result.unwrap();
    assert_eq!(
        output.unreliable,
        Vec::<eq_network_game::command::EncodedCommand>::new()
    );
    testing::run(|out| Stuns.tick(start + Duration::from_secs(6), &mut world, out))
        .result
        .unwrap();
    assert!(!world.control.stunned());
    assert!(world.lifecycle.is_dead());
    assert!(world.body.motion_mut().unwrap().calibration().is_none());
}

#[test]
fn expiry_does_not_replay_queued_move_or_jump_and_fresh_motion_uses_existing_calibration() {
    let start = Instant::now();
    let mut world = setup(start);
    stun(&mut world, start + Duration::from_millis(100));
    let end = start + Duration::from_millis(2101);
    testing::run(|out| Stuns.tick(end, &mut world, out))
        .result
        .unwrap();
    let queued = request(
        start + Duration::from_millis(200),
        Position {
            x: 0.1,
            ..Position::default()
        },
    );
    let output = testing::run(|out| Motion::step_at(queued.as_ref(), end, &mut world, out));
    output.result.unwrap();
    assert_eq!(
        output.unreliable,
        Vec::<eq_network_game::command::EncodedCommand>::new()
    );
    let mut motion = Motion::new(true, true, None);
    let output = testing::run(|out| {
        motion.jump(
            queued.stamp.created,
            JumpPosture::StandIfDucked,
            &mut world,
            out,
        )
    });
    output.result.unwrap();
    assert_eq!(
        output.sent,
        Vec::<eq_network_game::command::EncodedCommand>::new()
    );
    let fresh = request(end + Duration::from_millis(100), queued.command.position);
    let output =
        testing::run(|out| Motion::step_at(fresh.as_ref(), fresh.stamp.created, &mut world, out));
    output.result.unwrap();
    assert_eq!(output.unreliable.len(), 1);
    assert_eq!(world.body.position(), Some(fresh.command.position));
}

#[test]
fn opted_in_stun_movement_keeps_transition_freshness_and_jump_restriction() {
    let start = Instant::now();
    let mut world = setup(start);
    stun(&mut world, start + Duration::from_millis(100));
    world
        .body
        .motion
        .as_mut()
        .unwrap()
        .set_options(
            eq_network_game::movement::MovementOptions {
                walk_while_stunned: true,
                ..Default::default()
            },
            start + Duration::from_millis(110),
        )
        .unwrap();
    let now = start + Duration::from_millis(210);
    let output = testing::run(|out| {
        Motion::step_at(
            request(
                now,
                Position {
                    x: 0.2,
                    ..Position::default()
                },
            )
            .as_ref(),
            now,
            &mut world,
            out,
        )
    });
    output.result.unwrap();
    assert_eq!(world.body.position().unwrap().x, 0.2);
    let output = testing::run(|out| {
        Motion::step_at(
            request(
                start + Duration::from_millis(90),
                Position {
                    x: 0.3,
                    ..Position::default()
                },
            )
            .as_ref(),
            now,
            &mut world,
            out,
        )
    });
    output.result.unwrap();
    assert_eq!(world.body.position().unwrap().x, 0.2);
    assert_eq!(output.unreliable, []);
    let mut motion = Motion::new(true, true, None);
    let output = testing::run(|out| motion.jump(now, JumpPosture::StandIfDucked, &mut world, out));
    output.result.unwrap();
    assert_eq!(output.sent, []);
    assert!(
        world.control.stunned(),
        "the option never clears control authority"
    );
}

#[test]
fn movement_policy_feedback_is_local_and_refusals_keep_prior_policy() {
    let start = Instant::now();
    let mut world = setup(start);
    let mut owner = Motion::new(true, true, None);
    owner.belongings = Some((
        world.inventory.revision(),
        world.coins.purse,
        world.coins.cursor,
    ));
    let options = eq_network_game::movement::MovementOptions {
        fly: true,
        run_speed_multiplier: eq_network_game::movement::RunSpeedMultiplier::MAX,
        ..Default::default()
    };
    let command = ClientCommand::Motion(
        Stamp {
            session_id: 12,
            created: Instant::now(),
        }
        .on(MotionCommand::Options {
            request_id: 42,
            options,
        }),
    );
    let output = testing::run(|out| owner.handle(&command, &mut world, out));
    output.result.unwrap();
    assert_eq!(output.sent, []);
    assert!(
        matches!(output.events[..], [ClientEvent::World(WorldEvent::MotionAnswer(Admitted { session_id: 12, event: MotionAnswer::OptionsApplied { request_id: 42, options: applied } }))] if applied == options)
    );
    assert_eq!(world.body.motion.as_ref().unwrap().options(), options);
    // A stale local option result is a refusal, not a reset or server packet.
    let old = ClientCommand::Motion(
        Stamp {
            session_id: 12,
            created: start.checked_sub(Duration::from_millis(1)).unwrap(),
        }
        .on(MotionCommand::Options {
            request_id: 43,
            options: eq_network_game::movement::MovementOptions::default(),
        }),
    );
    let output = testing::run(|out| owner.handle(&old, &mut world, out));
    output.result.unwrap();
    assert_eq!(output.sent, []);
    assert!(matches!(
        output.events[..],
        [
            ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
                session_id: 12,
                event: MotionAnswer::OptionsRefused { request_id: 43, .. }
            })),
            ClientEvent::Diagnostic(_)
        ]
    ));
    assert_eq!(world.body.motion.as_ref().unwrap().options(), options);
}

#[test]
fn a_named_rising_lift_carries_the_player_even_stunned_and_nothing_else_does() {
    use eq_network_game::doors::Door;
    let start = Instant::now();
    let mut world = setup(start);
    let mut lift = Door {
        id: 4,
        model: "LIFT".into(),
        position: Position::default(),
        incline: 0,
        size: 100,
        open_type: 59,
        state_at_spawn: 0,
        invert_state: 0,
        parameter: 90,
        action: None,
    };
    world.lifts.spawned(&lift, start);
    lift.action = Some(2);
    world.lifts.moved(&lift, start);
    let now = start + Duration::from_millis(200);
    // The lift rose 1.8 in 200 ms; past a riser, so only the lift's rise
    // lets the sample out.
    let mut rising = request(
        now,
        Position {
            z: 1.8 + 2.0,
            ..Position::default()
        },
    );
    rising.command.mode = MovementMode::Forward;
    let unnamed = testing::run(|out| Motion::step_at(rising.as_ref(), now, &mut world, out));
    unnamed.result.unwrap();
    assert_eq!(world.body.position(), Some(Position::default()));
    let mut wrong = rising.clone();
    wrong.command.support = Some(eq_network_game::movement::Support::Door(9));
    testing::run(|out| Motion::step_at(wrong.as_ref(), now, &mut world, out))
        .result
        .unwrap();
    assert_eq!(world.body.position(), Some(Position::default()));
    let named = rising
        .clone()
        .map(|request| request.supported_by(eq_network_game::movement::Support::Door(4)));
    let output = testing::run(|out| Motion::step_at(named.as_ref(), now, &mut world, out));
    output.result.unwrap();
    assert_eq!(world.body.position(), Some(named.command.position));
    // Stunned, a still rider is passive and the lift still carries them.
    stun(&mut world, now);
    let later = now + Duration::from_millis(200);
    let carried = Stamp {
        created: later,
        ..named.stamp
    }
    .on(MovementRequest {
        position: Position {
            z: named.command.position.z + 1.8,
            ..Position::default()
        },
        ..named.command
    });
    let output = testing::run(|out| Motion::step_at(carried.as_ref(), later, &mut world, out));
    output.result.unwrap();
    assert_eq!(world.body.position(), Some(carried.command.position));
}

#[test]
fn a_stunned_rider_behind_the_lift_rides_to_the_top_and_no_higher() {
    use eq_network_game::doors::Door;
    use eq_network_game::movement::Support;
    let start = Instant::now();
    let mut world = setup(start);
    let mut lift = Door {
        id: 4,
        model: "LIFT".into(),
        position: Position::default(),
        incline: 0,
        size: 100,
        open_type: 59,
        state_at_spawn: 0,
        invert_state: 0,
        parameter: 9,
        action: None,
    };
    world.lifts.spawned(&lift, start);
    lift.action = Some(2);
    world.lifts.moved(&lift, start);
    stun(&mut world, start);
    // The lift rises 9 a second to 9; the client's runs 300 ms behind.
    #[allow(clippy::cast_precision_loss)]
    let behind = |at: u64| (0.009 * at.saturating_sub(300) as f32).min(9.0);
    for step in 1..=16_u64 {
        let at = step * 100;
        let created = start + Duration::from_millis(at);
        let mut carried = request(
            created,
            Position {
                z: behind(at),
                ..Position::default()
            },
        );
        carried.command.mode = MovementMode::Forward;
        let carried = carried.map(|request| request.supported_by(Support::Door(4)));
        let output =
            testing::run(|out| Motion::step_at(carried.as_ref(), created, &mut world, out));
        output.result.unwrap();
        assert!(
            !output.events.iter().any(|event| matches!(
                event,
                ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
                    event: MotionAnswer::Sent {
                        refused: Some(_),
                        ..
                    },
                    ..
                }))
            )),
            "refused at {at} ms: {:?}",
            output.events
        );
        assert_eq!(world.body.position(), Some(carried.command.position));
    }
    assert!((world.body.position().unwrap().z - 9.0).abs() < 1e-3);
    let later = start + Duration::from_millis(1700);
    let mut higher = request(
        later,
        Position {
            z: 9.2,
            ..Position::default()
        },
    );
    higher.command.mode = MovementMode::Forward;
    let higher = higher.map(|request| request.supported_by(Support::Door(4)));
    testing::run(|out| Motion::step_at(higher.as_ref(), later, &mut world, out))
        .result
        .unwrap();
    assert!((world.body.position().unwrap().z - 9.0).abs() < 1e-3);
}

#[test]
fn a_stunned_rider_rides_a_lift_taller_than_the_rider_reach_to_its_top() {
    use eq_network_game::doors::Door;
    use eq_network_game::movement::Support;
    let start = Instant::now();
    let mut world = setup(start);
    let mut lift = Door {
        id: 4,
        model: "LIFT".into(),
        position: Position::default(),
        incline: 0,
        size: 100,
        open_type: 59,
        state_at_spawn: 0,
        invert_state: 0,
        parameter: 400,
        action: None,
    };
    world.lifts.spawned(&lift, start);
    lift.action = Some(2);
    world.lifts.moved(&lift, start);
    stun(&mut world, start);
    // The lift rises 9 a second to 400, past the 310 rider reach.
    #[allow(clippy::cast_precision_loss)]
    let behind = |at: u64| (0.009 * at as f32).min(400.0);
    for step in 1..=450_u64 {
        let at = step * 100;
        let created = start + Duration::from_millis(at);
        let mut carried = request(
            created,
            Position {
                z: behind(at),
                ..Position::default()
            },
        );
        carried.command.mode = MovementMode::Forward;
        let carried = carried.map(|request| request.supported_by(Support::Door(4)));
        let output =
            testing::run(|out| Motion::step_at(carried.as_ref(), created, &mut world, out));
        output.result.unwrap();
        assert!(
            !output.events.iter().any(|event| matches!(
                event,
                ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
                    event: MotionAnswer::Sent {
                        refused: Some(_),
                        ..
                    },
                    ..
                }))
            )),
            "refused at {at} ms: {:?}",
            output.events
        );
        assert_eq!(world.body.position(), Some(carried.command.position));
    }
    assert!((world.body.position().unwrap().z - 400.0).abs() < 1e-3);
    let later = start + Duration::from_millis(45_100);
    let mut higher = request(
        later,
        Position {
            z: 400.2,
            ..Position::default()
        },
    );
    higher.command.mode = MovementMode::Forward;
    let higher = higher.map(|request| request.supported_by(Support::Door(4)));
    testing::run(|out| Motion::step_at(higher.as_ref(), later, &mut world, out))
        .result
        .unwrap();
    assert!((world.body.position().unwrap().z - 400.0).abs() < 1e-3);
}
