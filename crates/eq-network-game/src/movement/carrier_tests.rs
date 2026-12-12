//! Carrier-relative budgets, yaw and existing update pacing.
use super::*;
use crate::movement::{
    carrier_local, carrier_world, CarrierSample, Support, POSITION_OPCODE, TITANIUM_FLAGS,
};

fn sample(start: Instant, at: Instant) -> CarrierSample {
    CarrierSample {
        spawn_id: 8,
        reported: at,
        spawned: start,
        serial: 1,
        incarnation: 1,
    }
}

fn setup(start: Instant) -> MotionSession {
    setup_at(
        start,
        Position {
            x: 20.0,
            ..Position::default()
        },
    )
}

fn setup_at(start: Instant, position: Position) -> MotionSession {
    let mut session = MotionSession::new(11, 7, position, start).unwrap();
    session
        .calibrate(
            MotionCalibration {
                swim_backward_units_per_second: None,
                swim: None,
                diagonal: DiagonalRates::default(),
                walk: None,
                strafe: None,
                backward: None,
                units_per_second: 6.0,
                velocity_scale: 0.05,
                animation: 12,
            },
            start,
        )
        .unwrap();
    session
}

fn request(
    start: Instant,
    at: Instant,
    pose: Position,
    local: Position,
) -> Stamped<MovementRequest> {
    Stamp {
        session_id: 11,
        created: at,
    }
    .on(
        MovementRequest::new(MovementMode::Forward, carrier_world(pose, local))
            .supported_by(Support::Spawn(sample(start, at))),
    )
}

fn attach(session: &mut MotionSession, start: Instant) -> Position {
    let at = start + Duration::from_millis(100);
    let local = Position {
        x: 20.0,
        ..Position::default()
    };
    session.allow_carrier(Some((sample(start, at), Position::default())));
    session
        .send_move_sample(
            request(start, at, Position::default(), local).as_ref(),
            at,
            |_| Ok(()),
        )
        .unwrap();
    local
}

#[test]
fn a_verified_carrier_keeps_passive_motion_without_granting_player_input() {
    let start = Instant::now();
    let mut session = MotionSession::new(
        11,
        7,
        Position {
            x: 20.0,
            ..Position::default()
        },
        start,
    )
    .unwrap();
    let local = attach(&mut session, start);
    assert!(!session.granted());
    let at = start + Duration::from_millis(200);
    let pose = Position {
        x: 100.0,
        heading: 128.0,
        ..Position::default()
    };
    let still = request(start, at, pose, local);
    // An unverified support name cannot bypass withdrawn input checks.
    session.allow_carrier(None);
    assert!(session
        .send_move_sample(still.as_ref(), at, |_| panic!("unverified carrier"))
        .is_err());
    session.allow_carrier(Some((sample(start, at), pose)));
    session
        .send_move_sample(still.as_ref(), at, |wire| {
            assert_eq!(wire.position, still.command.position);
            assert_eq!(wire.delta, [0.0; 3]);
            assert_eq!(wire.delta_heading, 0);
            assert_eq!(wire.animation, 0);
            Ok(())
        })
        .unwrap();
    assert!(!session.granted());
    let later = at + Duration::from_millis(100);
    let mut walked = local;
    walked.x += 0.1;
    session.allow_carrier(Some((sample(start, later), pose)));
    assert!(session
        .send_move_sample(request(start, later, pose, walked).as_ref(), later, |_| {
            panic!("a carrier cannot grant the rider movement");
        })
        .is_err());
    assert_eq!(session.position(), still.command.position);
}

#[test]
fn translation_and_yaw_do_not_spend_the_riders_walk_or_own_turn_budget() {
    let start = Instant::now();
    let mut session = setup(start);
    let mut local = attach(&mut session, start);
    let at = start + Duration::from_millis(200);
    let boat = Position {
        x: 100.0,
        y: 20.0,
        z: 10.0,
        heading: 128.0,
    };
    session.allow_carrier(Some((sample(start, at), boat)));
    let still = request(start, at, boat, local);
    assert!(session.is_passive(still.as_ref()));
    session
        .send_move_sample(still.as_ref(), at, |wire| {
            assert_eq!(wire.position, still.command.position);
            assert_eq!(wire.delta, [0.0; 3]);
            assert_eq!(wire.delta_heading, 0);
            assert_eq!(wire.animation, 0);
            Ok(())
        })
        .unwrap();
    let later = at + Duration::from_millis(100);
    // 6 units/s still allows exactly 0.6 of walking on deck.
    local.x += 0.6;
    session.allow_carrier(Some((sample(start, later), boat)));
    session
        .send_move_sample(request(start, later, boat, local).as_ref(), later, |wire| {
            assert_eq!(wire.animation, 12);
            assert!(wire.delta[0].abs() < 0.001);
            assert!((wire.delta[1] + 0.3).abs() < 0.001);
            Ok(())
        })
        .unwrap();
    let before = session.position();
    let too_fast = later + Duration::from_millis(100);
    local.x += 0.7;
    session.allow_carrier(Some((sample(start, too_fast), boat)));
    assert!(session
        .send_move_sample(
            request(start, too_fast, boat, local).as_ref(),
            too_fast,
            |_| panic!("over budget")
        )
        .is_err());
    assert_eq!(session.position(), before);
}

#[test]
fn a_delayed_pose_catches_up_once_and_never_becomes_free_walking() {
    let start = Instant::now();
    let mut session = setup(start);
    let local = attach(&mut session, start);
    let at = start + Duration::from_millis(200);
    // The frontend still displays the previous report. The session offers
    // precisely that verified pose, not its newer boat pose plus tolerance.
    session.allow_carrier(Some((sample(start, at), Position::default())));
    session
        .send_move_sample(
            request(start, at, Position::default(), local).as_ref(),
            at,
            |_| Ok(()),
        )
        .unwrap();
    let later = at + Duration::from_millis(100);
    let boat = Position {
        x: 100.0,
        heading: 128.0,
        ..Position::default()
    };
    session.allow_carrier(Some((sample(start, later), boat)));
    session
        .send_move_sample(request(start, later, boat, local).as_ref(), later, |_| {
            Ok(())
        })
        .unwrap();
    let denied = later + Duration::from_millis(100);
    let mut invented = local;
    invented.x += 30.0;
    session.allow_carrier(Some((sample(start, denied), boat)));
    assert!(session
        .send_move_sample(
            request(start, denied, boat, invented).as_ref(),
            denied,
            |_| panic!("free walking")
        )
        .is_err());
}

#[test]
#[allow(clippy::cast_precision_loss)] // A bounded synthetic 30-step trace.
fn a_still_turning_rider_uses_the_tick_without_flagging_the_boats_yaw() {
    let start = Instant::now();
    let mut session = setup(start).with_gate(Some(UpdateGate::Flagged {
        pack: |sample| sample.packet(),
        rule: TITANIUM_FLAGS,
    }));
    let local = attach(&mut session, start);
    let mut sent = Vec::new();
    for step in 2..=30_u32 {
        let at = start + Duration::from_millis(u64::from(step) * 100);
        let pose = Position {
            x: step as f32 * 2.0,
            heading: (step as f32 * 10.0).rem_euclid(512.0),
            ..Position::default()
        };
        session.allow_carrier(Some((sample(start, at), pose)));
        session
            .send_move_sample(request(start, at, pose, local).as_ref(), at, |sample| {
                sent.push((step, *sample));
                Ok(())
            })
            .unwrap();
        session
            .tick_sample(at, |sample| {
                sent.push((step, *sample));
                Ok(())
            })
            .unwrap();
    }
    assert_eq!(sent.len(), 3, "{sent:?}");
    for (_, wire) in sent {
        assert_eq!(wire.delta_heading, 0);
        assert_eq!(wire.animation, 0);
        assert_eq!(wire.delta, [0.0; 3]);
        assert!(wire.position.heading > 0.0);
    }
}

#[test]
fn own_turns_accumulate_across_carrier_wrap_and_failed_sends_do_not_spend_them() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut session = setup(start).with_gate(Some(UpdateGate::Flagged {
        pack: |sample| sample.packet(),
        rule: TITANIUM_FLAGS,
    }));
    let mut local = attach(&mut session, start);
    assert!(session.tick_sample(at(300), |_| Ok(())).unwrap());
    for (ms, heading, own) in [(400, 500.0, 0.0), (500, 4.0, 1.0)] {
        let pose = Position {
            heading,
            ..Position::default()
        };
        local.heading = own;
        session.allow_carrier(Some((sample(start, at(ms)), pose)));
        session
            .send_move_sample(request(start, at(ms), pose, local).as_ref(), at(ms), |_| {
                panic!("carrier yaw and sub-threshold own turn must wait for the timer");
            })
            .unwrap();
        assert!(!session
            .tick_sample(at(ms), |_| panic!("held yaw raised the input flag"))
            .unwrap());
    }
    let before = session.position();
    let pose = Position {
        heading: 8.0,
        ..Position::default()
    };
    local.heading = 2.25;
    let turn = request(start, at(600), pose, local);
    session.allow_carrier(Some((sample(start, at(600)), pose)));
    let mut failed = None;
    assert!(session
        .send_move_sample(turn.as_ref(), at(600), |wire| {
            failed = Some(*wire);
            anyhow::bail!("synthetic transport failure");
        })
        .is_err());
    assert_eq!(session.position(), before);
    assert_eq!(session.counter.entries(), 1);
    session
        .send_move_sample(turn.as_ref(), at(600), |wire| {
            assert_eq!(Some(*wire), failed);
            assert_eq!(wire.position, turn.command.position);
            assert_eq!(wire.delta, [0.0; 3]);
            assert_eq!(wire.animation, 0);
            assert_eq!(wire.delta_heading, 12);
            Ok(())
        })
        .unwrap();
    assert_eq!(session.counter.entries(), 2);
}

#[test]
fn a_fast_boat_walk_off_keeps_own_budget_and_the_next_step_is_unsupported() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut session = setup(start);
    let mut local = attach(&mut session, start);
    let before = session.position();
    let pose = Position {
        x: 1000.0,
        y: 200.0,
        heading: 128.0,
        ..Position::default()
    };
    local.x += 0.5;
    let leaving = request(start, at(200), pose, local);
    session.allow_carrier(Some((sample(start, at(200)), pose)));
    // A generic host that drops support one sample early must still pay
    // world motion. No carrier allowance is inferred from its old link.
    let unsupported = leaving.stamp.on(MovementRequest {
        support: None,
        ..leaving.command.clone()
    });
    assert!(session
        .send_move_sample(unsupported.as_ref(), at(200), |_| panic!(
            "unnamed carrier motion"
        ))
        .is_err());
    assert_eq!(session.position(), before);
    assert!(session
        .send_move_sample(leaving.as_ref(), at(200), |_| anyhow::bail!(
            "synthetic send failure"
        ))
        .is_err());
    assert_eq!(session.position(), before);
    session
        .send_move_sample(leaving.as_ref(), at(200), |wire| {
            assert_eq!(wire.position, leaving.command.position);
            assert!(wire.delta[0].abs() < 0.001);
            assert!((wire.delta[1] + 0.25).abs() < 0.001);
            assert_eq!(wire.delta_heading, 0);
            assert_eq!(wire.animation, 12);
            Ok(())
        })
        .unwrap();
    // The accepted endpoint is now on ordinary ground. Its next request
    // names no carrier and spends only the ordinary walking budget.
    let next = Stamp {
        session_id: 11,
        created: at(300),
    }
    .on(MovementRequest::new(
        MovementMode::Forward,
        Position {
            x: leaving.command.position.x + 0.5,
            ..leaving.command.position
        },
    ));
    session.allow_carrier(None);
    session
        .send_move_sample(next.as_ref(), at(300), |_| Ok(()))
        .unwrap();
    let unsupported = session.position();
    let later_pose = Position { x: 2000.0, ..pose };
    session.allow_carrier(Some((sample(start, at(400)), later_pose)));
    assert!(session
        .send_move_sample(
            request(start, at(400), later_pose, local).as_ref(),
            at(400),
            |_| {
                panic!("detached carrier allowance was reused");
            }
        )
        .is_err());
    assert_eq!(session.position(), unsupported);
}

#[test]
fn a_fast_walk_off_rejects_stale_replaced_missing_and_unreachable_support() {
    let start = Instant::now();
    let at = start + Duration::from_millis(200);
    let pose = Position {
        x: 1000.0,
        heading: 128.0,
        ..Position::default()
    };
    for case in 0..4 {
        let mut session = setup(start);
        let mut local = attach(&mut session, start);
        local.x += 0.5;
        let mut leaving = request(start, at, pose, local);
        let mut named = sample(start, at);
        let mut checked = at;
        let mut supplied = true;
        match case {
            0 => checked += Duration::from_millis(251),
            1 => {
                named.incarnation += 1;
                leaving.command.support = Some(Support::Spawn(named));
            }
            2 => supplied = false,
            3 => leaving.command.position = carrier_world(pose, Position { x: 1000.0, ..local }),
            _ => unreachable!(),
        }
        session.allow_carrier(supplied.then_some((named, pose)));
        let before = session.position();
        assert!(session
            .send_move_sample(leaving.as_ref(), checked, |_| panic!(
                "invalid carrier support"
            ))
            .is_err());
        assert_eq!(session.position(), before);
        assert_eq!(session.counter.entries(), 1);
    }
}

#[test]
fn walking_off_or_a_missing_report_removes_carrier_allowance() {
    let start = Instant::now();
    let mut session = setup(start);
    let local = attach(&mut session, start);
    let at = start + Duration::from_millis(200);
    let pose = Position {
        x: 100.0,
        ..Position::default()
    };
    session.allow_carrier(Some((sample(start, at), pose)));
    session
        .send_move_sample(request(start, at, pose, local).as_ref(), at, |_| Ok(()))
        .unwrap();
    let later = at + Duration::from_millis(100);
    let walked = Stamp {
        session_id: 11,
        created: later,
    }
    .on(MovementRequest::new(
        MovementMode::Forward,
        Position {
            x: session.position().x + 0.5,
            ..session.position()
        },
    ));
    session.allow_carrier(None);
    session
        .send_move_sample(walked.as_ref(), later, |_| Ok(()))
        .unwrap();
    let missing = later + Duration::from_millis(100);
    assert!(session
        .send_move_sample(
            request(start, missing, pose, local).as_ref(),
            missing,
            |_| panic!("missing report")
        )
        .is_err());
    let mut far = walked.clone();
    far.stamp.created = missing;
    far.command.position.x += 100.0;
    assert!(session
        .send_move_sample(far.as_ref(), missing, |_| panic!("walked off"))
        .is_err());
}

#[test]
fn a_replaced_id_or_excessive_deck_travel_cannot_carry() {
    let start = Instant::now();
    let mut session = setup(start);
    let local = attach(&mut session, start);
    let at = start + Duration::from_millis(200);
    let pose = Position {
        x: 100.0,
        ..Position::default()
    };
    let mut replacement = sample(start, at);
    replacement.incarnation += 1;
    session.allow_carrier(Some((replacement, pose)));
    let mut proposed = request(start, at, pose, local);
    proposed.command.support = Some(Support::Spawn(replacement));
    assert!(session
        .send_move_sample(proposed.as_ref(), at, |_| panic!("new incarnation"))
        .is_err());
    let near = Position { x: 1000.0, ..local };
    session.allow_carrier(Some((sample(start, at), pose)));
    assert!(session
        .send_move_sample(request(start, at, pose, near).as_ref(), at, |_| panic!(
            "excessive deck travel"
        ))
        .is_err());
    assert_eq!(
        carrier_local(Position::default(), session.position()),
        local
    );
}

#[test]
fn a_jump_on_a_boat_sends_only_its_own_rise() {
    // The program's update carries the actor's own velocity, which leaves
    // out the boat's motion (R49-27 (a), (c); 6.617): a jump aboard a
    // boat that rises and sails sends the jump's rise alone.
    let start = Instant::now();
    let jump = Some((
        super::super::JUMP_SPEED,
        super::super::gravity_per_second(None),
    ));
    let mut session = setup(start)
        .with_falls(true)
        .with_jump(jump)
        .with_airborne_speed(true);
    let mut local = attach(&mut session, start);
    let at = start + Duration::from_millis(150);
    let boat = Position {
        x: 30.0,
        z: 1.0,
        heading: 64.0,
        ..Position::default()
    };
    local.z += 2.03;
    session.jumped();
    // The host's own speed: 2.03 a tick, 40.6 a second.
    let mut rise = request(start, at, boat, local).map(|request| request.airborne_at(40.6));
    rise.command.mode = MovementMode::Fall;
    session.allow_carrier(Some((sample(start, at), boat)));
    session
        .send_move_sample(rise.as_ref(), at, |wire| {
            assert_eq!(wire.position, rise.command.position);
            assert!(wire.delta[0].abs() < 0.001 && wire.delta[1].abs() < 0.001);
            // 2.03 in 50 ms, 2.03 a tick; none of the boat's 1.
            assert!((wire.delta[2] - 2.03).abs() < 0.001, "{:?}", wire.delta);
            Ok(())
        })
        .unwrap();
}

#[test]
fn k2_still_carrier_world_packets_keep_the_shared_tick_and_zero_own_velocity() {
    for radius in [20.0, 800.0] {
        k2_still_carrier_at(radius);
    }
}

fn k2_still_carrier_at(radius: f32) {
    let start = Instant::now();
    let local = Position {
        x: radius,
        ..Position::default()
    };
    let mut session = setup_at(start, local).with_gate(Some(UpdateGate::Flagged {
        pack: |sample| sample.packet(),
        rule: TITANIUM_FLAGS,
    }));
    let first = start + Duration::from_millis(100);
    session.allow_carrier(Some((sample(start, first), Position::default())));
    session
        .send_move_sample(
            request(start, first, Position::default(), local).as_ref(),
            first,
            |_| Ok(()),
        )
        .unwrap();
    let mut sent = Vec::new();
    for step in 2..=21_u16 {
        let ms = u64::from(step) * 100;
        let at = start + Duration::from_millis(ms);
        let pose = Position {
            x: 100.0 + f32::from(step),
            y: -30.0,
            heading: (f32::from(step) * 8.0).rem_euclid(512.0),
            ..Position::default()
        };
        let proposed = request(start, at, pose, local);
        let world_position = proposed.command.position;
        session.allow_carrier(Some((sample(start, at), pose)));
        session
            .send_move_sample(proposed.as_ref(), at, |_| {
                panic!("passive carry must not create an extra update flag")
            })
            .unwrap();
        assert!(!session
            .tick_sample(at, |_| panic!("timer is not past its next boundary"))
            .unwrap());
        let boundaries: &[u64] = match step {
            2 => &[280, 281],
            11 => &[1100, 1101],
            21 => &[2101, 2102],
            _ => &[],
        };
        for (index, &when) in boundaries.iter().enumerate() {
            let released = session
                .tick_sample(start + Duration::from_millis(when), |wire| {
                    assert_eq!(wire.position, world_position);
                    assert_eq!(wire.delta, [0.0; 3]);
                    assert_eq!(wire.animation, 0);
                    assert_eq!(wire.delta_heading, 0);
                    assert_eq!(wire.packet()?.opcode, POSITION_OPCODE);
                    sent.push(when);
                    Ok(())
                })
                .unwrap();
            assert_eq!(released, index == 1);
        }
    }
    assert_eq!(sent, [281, 1101, 2102]);
}

#[test]
fn floor_supported_riders_on_either_side_of_six_hundred_keep_the_same_own_budget() {
    let start = Instant::now();
    for radius in [599.0, 600.0, 601.0, 800.0] {
        let mut local = Position {
            x: radius,
            ..Position::default()
        };
        let mut session = setup_at(start, local);
        let first = start + Duration::from_millis(100);
        session.allow_carrier(Some((sample(start, first), Position::default())));
        session
            .send_move_sample(
                request(start, first, Position::default(), local).as_ref(),
                first,
                |_| Ok(()),
            )
            .unwrap();
        let at = start + Duration::from_millis(200);
        let pose = Position {
            x: 100.0,
            heading: 128.0,
            ..Position::default()
        };
        session.allow_carrier(Some((sample(start, at), pose)));
        session
            .send_move_sample(request(start, at, pose, local).as_ref(), at, |wire| {
                assert_eq!(wire.delta, [0.0; 3]);
                assert_eq!(wire.animation, 0);
                Ok(())
            })
            .unwrap();
        let walking = start + Duration::from_millis(300);
        local.x += 0.6;
        session.allow_carrier(Some((sample(start, walking), pose)));
        session
            .send_move_sample(
                request(start, walking, pose, local).as_ref(),
                walking,
                |_| Ok(()),
            )
            .unwrap();
        let excessive = start + Duration::from_millis(400);
        local.x += 0.7;
        let before = session.position();
        session.allow_carrier(Some((sample(start, excessive), pose)));
        assert!(session
            .send_move_sample(
                request(start, excessive, pose, local).as_ref(),
                excessive,
                |_| panic!("own walk exceeded budget")
            )
            .is_err());
        assert_eq!(session.position(), before);
    }
}

#[test]
fn a_new_distant_carrier_attachment_never_buys_a_free_world_displacement() {
    let start = Instant::now();
    let at = start + Duration::from_millis(100);
    let pose = Position {
        x: 1000.0,
        ..Position::default()
    };
    let local = Position {
        x: 800.0,
        ..Position::default()
    };
    for trusted in [false, true] {
        let mut session = setup(start);
        let before = session.position();
        session.allow_carrier(trusted.then_some((sample(start, at), pose)));
        let proposed = request(start, at, pose, local);
        assert!(!session.is_passive(proposed.as_ref()));
        assert!(session
            .send_move_sample(proposed.as_ref(), at, |_| panic!(
                "new support cannot teleport"
            ))
            .is_err());
        assert_eq!(session.position(), before);
        assert_eq!(session.counter.entries(), 0);
    }
}

#[test]
fn carrier_local_overflow_is_refused_for_both_endpoints() {
    let now = Instant::now();
    let at = now + Duration::from_millis(100);
    let named = sample(now, at);
    let pose = Position {
        x: -f32::MAX,
        ..Position::default()
    };
    let point = Position {
        x: f32::MAX,
        ..Position::default()
    };
    let mut guard = MovementGuard::new(11, Position::default(), now);
    guard.allow_carrier(Some((named, pose)));
    let proposed =
        MovementRequest::new(MovementMode::Forward, point).supported_by(Support::Spawn(named));
    assert!(guard.check_carrier(&proposed).is_err());
    guard.allow_carrier(Some((named, Position::default())));
    guard.position = point;
    guard.carrier = Some((named, pose));
    let proposed = MovementRequest::new(MovementMode::Forward, Position::default())
        .supported_by(Support::Spawn(named));
    assert!(guard.check_carrier(&proposed).is_err());
}
