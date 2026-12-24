use super::*;
use crate::movement::RunSpeedMultiplier;

/// Transaction and spacing fixtures make each sample due; the generation's
/// thresholds and timer have their own tests with the unmodified rules.
fn spacing_gate(spacing: Duration) -> UpdateGate {
    UpdateGate::Flagged {
        pack: |sample| sample.packet(),
        rule: FlagRule {
            spacing,
            heading_step: 0.0,
            ..crate::movement::TITANIUM_FLAGS
        },
    }
}

#[test]
fn stopping_voluntary_motion_replaces_a_paced_update_and_keeps_calibration_and_jump() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut motion = setup(start)
        .with_gate(Some(spacing_gate(Duration::from_millis(280))))
        .with_jump(Some((44.55, 400.0)));
    motion
        .send_move_sample(request(at(300), 0.5).as_ref(), at(300), |_| Ok(()))
        .unwrap();
    motion
        .send_move_sample(request(at(400), 1.0).as_ref(), at(400), |_| {
            panic!("paced update escaped")
        })
        .unwrap();
    motion.jumped();
    let calibration = motion.calibration();
    motion.stop_voluntary();
    assert_eq!(motion.calibration(), calibration);
    let mut rising = request(at(500), 1.0);
    rising.command.position.z = 1.0;
    assert!(motion.is_passive(rising.as_ref()));
    let mut turning = rising.clone();
    turning.command.position.heading = 1.0;
    assert!(!motion.is_passive(turning.as_ref()));
    assert!(!motion
        .tick_sample(at(579), |_| panic!("stop bypassed pacing"))
        .unwrap());
    assert!(motion
        .tick_sample(at(581), |_| anyhow::bail!("synthetic transport failure"))
        .is_err());
    assert!(motion.stop_pending());
    assert!(motion
        .tick_sample(at(581), |sample| {
            assert_eq!(sample.position, motion_position(1.0));
            assert_eq!(sample.delta, [0.0; 3]);
            assert_eq!((sample.animation, sample.delta_heading), (0, 0));
            Ok(())
        })
        .unwrap());
    assert!(!motion.stop_pending());
    assert_eq!(motion.calibration(), calibration);
    let mut ordinary = setup(start);
    assert!(!ordinary.is_passive(request(at(100), 0.1).as_ref()));
    rising.command.position = Position {
        z: 0.1,
        ..Position::default()
    };
    assert!(!ordinary.is_passive(rising.as_ref()));
    ordinary.stop_voluntary();
    assert_eq!(ordinary.position(), Position::default());
}

fn motion_position(x: f32) -> Position {
    Position {
        x,
        ..Position::default()
    }
}

#[test]
fn passive_jump_ceiling_uses_representable_world_coordinates_without_extra_rise() {
    let start = Instant::now();
    let now = start + Duration::from_millis(100);
    for z in [0.0, 1000.0, 20000.0] {
        let position = Position {
            z,
            ..Position::default()
        };
        let mut motion = MotionSession::new(11, 7, position, start)
            .unwrap()
            .with_jump(Some((44.55, 400.0)));
        motion.jumped();
        let ceiling = z + motion.guard.jump_rise(0.0, 0.1);
        let mut candidate = request(now, 0.0);
        candidate.command.position.z = ceiling;
        assert!(motion.is_passive(candidate.as_ref()));
        candidate.command.position.z = ceiling.next_up();
        assert!(!motion.is_passive(candidate.as_ref()));
    }
}

#[test]
fn camp_stop_query_requires_submission_and_does_not_wait_on_heartbeats() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut motion = mac_era(start);
    motion
        .send_move_sample(request(at(100), 0.5).as_ref(), at(100), |_| Ok(()))
        .unwrap();
    assert!(motion.stop_pending());
    let context = motion.stop_context();
    let stop = request(at(200), 0.5);
    assert!(motion.is_trailing_stop(stop.as_ref()));
    assert!(!motion.is_trailing_stop(request(at(100), 0.5).as_ref()));
    assert!(!motion.is_trailing_stop(request(at(200), 0.6).as_ref()));
    let mut foreign = stop.clone();
    foreign.stamp.session_id += 1;
    assert!(!motion.is_trailing_stop(foreign.as_ref()));
    motion
        .send_move_sample(stop.as_ref(), at(200), |_| panic!("stop bypassed spacing"))
        .unwrap();
    assert!(motion.accepted_stop(at(200)));
    assert!(motion.stop_pending());
    assert_eq!(motion.stop_context(), context);
    assert!(!motion
        .tick_sample(at(250), |_| panic!("early stop"))
        .unwrap());
    assert!(motion
        .tick_sample(at(251), |_| anyhow::bail!("synthetic transport failure"))
        .is_err());
    assert!(motion.stop_pending());
    assert!(motion.tick_sample(at(251), |_| Ok(())).unwrap());
    assert!(!motion.stop_pending());
    assert!(!motion.is_trailing_stop(stop.as_ref()));
    motion.tick_sample(at(1300), |_| Ok(())).unwrap();
    assert!(!motion.stop_pending(), "stationary repeats are not a stop");
    motion.withdraw();
    assert_eq!(motion.stop_context(), None);
}

#[test]
#[allow(
    clippy::float_cmp,
    reason = "Exact equality verifies unchanged or explicitly assigned state"
)]
fn strafing_requires_its_own_calibration_and_preserves_heading() {
    for direction in [-1.0, 1.0] {
        let start = Instant::now();
        let now = start + Duration::from_millis(100);
        let mut session = setup(start);
        let mut motion = request(now, direction * 0.3);
        motion.command.mode = MovementMode::Strafe(crate::movement::Pace::Run);
        assert!(session
            .send_move(motion.as_ref(), now, |_| panic!("uncalibrated strafe"))
            .is_err());
        let calibration = MotionCalibration {
            swim_backward_units_per_second: None,
            swim: None,
            diagonal: DiagonalRates::default(),
            units_per_second: 6.0,
            velocity_scale: 0.05,
            animation: 12,
            backward: None,
            walk: None,
            strafe: Some(StrafeCalibration {
                units_per_second: 3.0,
                velocity_scale: 0.1,
                animation: 8,
                walk_units_per_second: None,
            }),
        };
        session.calibrate(calibration, start).unwrap();
        motion.command.position.x = direction * 0.6;
        assert!(session
            .send_move(motion.as_ref(), now, |_| panic!(
                "forward budget used for strafe"
            ))
            .is_err());
        motion.command.position.x = direction * 0.3;
        session
            .send_move(motion.as_ref(), now, |packet| {
                let body = &packet.body[..];
                assert_eq!(word(body, 20) & 0x3ff, 8);
                assert!((f32::from_bits(word(body, 12)) - direction * 0.3).abs() < 0.00001);
                Ok(())
            })
            .unwrap();
        assert_eq!(session.position().heading, 0.0);
        session.correct(Position::default(), now).unwrap();
        motion.stamp.created = now + Duration::from_millis(100);
        assert!(session
            .send_move(motion.as_ref(), motion.stamp.created, |_| panic!(
                "strafe survived correction"
            ))
            .is_err());
    }
}

/// A session granted a strafe of 4 a second running and 2 walking, or with
/// no walking rate (`EQMac`'s), and a strafe of `x` over 0.1 s at `pace`.
fn strafe_at(walk: Option<f32>, pace: crate::movement::Pace, x: f32) -> bool {
    let start = Instant::now();
    let now = start + Duration::from_millis(100);
    let mut session = setup(start);
    session
        .calibrate(
            MotionCalibration {
                swim_backward_units_per_second: None,
                swim: None,
                diagonal: DiagonalRates::default(),
                units_per_second: 6.0,
                velocity_scale: 0.05,
                animation: 12,
                backward: None,
                walk: None,
                strafe: Some(StrafeCalibration {
                    units_per_second: 4.0,
                    velocity_scale: 0.1,
                    animation: 8,
                    walk_units_per_second: walk,
                }),
            },
            start,
        )
        .unwrap();
    let mut motion = request(now, x);
    motion.command.mode = MovementMode::Strafe(pace);
    session.send_move(motion.as_ref(), now, |_| Ok(())).is_ok()
}

#[test]
fn a_walking_strafe_is_bounded_by_the_walking_strafe_rate() {
    use crate::movement::Pace;
    // The guard allows every mode the same 0.01 for rounding in the
    // distance and the stamps, and no more: just inside it is sent, just
    // past it refused.
    let edges = |walk, pace, rate: f32| {
        let budget = rate * 0.1;
        strafe_at(walk, pace, budget + 0.009) && !strafe_at(walk, pace, budget + 0.011)
    };
    // Walking: 2 a second, 0.2 in 0.1 s.
    assert!(edges(Some(2.0), Pace::Walk, 2.0));
    // Running: 4 a second, 0.4, as before.
    assert!(edges(Some(2.0), Pace::Run, 4.0));
    // No walking rate (EQMac's grant): a walking strafe takes the one rate.
    assert!(edges(None, Pace::Walk, 4.0));
}

#[test]
fn a_strafes_pace_changes_nothing_on_the_wire() {
    use crate::movement::Pace;
    let start = Instant::now();
    let now = start + Duration::from_millis(100);
    let packet = |pace| {
        let mut session = setup(start);
        session
            .calibrate(
                MotionCalibration {
                    swim_backward_units_per_second: None,
                    swim: None,
                    diagonal: DiagonalRates::default(),
                    units_per_second: 6.0,
                    velocity_scale: 0.05,
                    animation: 12,
                    backward: None,
                    walk: None,
                    strafe: Some(StrafeCalibration {
                        units_per_second: 4.0,
                        velocity_scale: 0.1,
                        animation: 8,
                        walk_units_per_second: Some(2.0),
                    }),
                },
                start,
            )
            .unwrap();
        let mut motion = request(now, 0.15);
        motion.command.mode = MovementMode::Strafe(pace);
        let mut sent = Vec::new();
        session
            .send_move(motion.as_ref(), now, |packet| {
                sent.clone_from(&packet.body);
                Ok(())
            })
            .unwrap();
        sent
    };
    // The same move walking or running encodes the same packet: the velocity
    // scale and animation are the strafe's either way.
    let walking = packet(Pace::Walk);
    assert_ne!(walking, Vec::<u8>::new());
    assert_eq!(walking, packet(Pace::Run));
}

#[test]
fn walking_uses_its_own_budget_and_commits_only_after_transport() {
    let start = Instant::now();
    let now = start + Duration::from_millis(100);
    let mut session = setup(start);
    let mut motion = request(now, 0.2);
    motion.command.mode = MovementMode::Walk;
    assert!(session
        .send_move(motion.as_ref(), now, |_| panic!("missing walk calibration"))
        .is_err());
    let calibration = MotionCalibration {
        swim_backward_units_per_second: None,
        swim: None,
        diagonal: DiagonalRates::default(),
        units_per_second: 6.0,
        velocity_scale: 0.05,
        animation: 12,
        strafe: None,
        backward: None,
        walk: Some(WalkCalibration {
            units_per_second: 2.0,
            velocity_scale: 0.1,
            animation: 4,
        }),
    };
    session.calibrate(calibration, start).unwrap();
    motion.command.position.x = 0.6;
    assert!(session
        .send_move(motion.as_ref(), now, |_| panic!(
            "run budget used for walking"
        ))
        .is_err());
    motion.command.position.x = 0.2;
    assert!(session
        .send_move(motion.as_ref(), now, |_| anyhow::bail!(
            "synthetic transport failure"
        ))
        .is_err());
    assert_eq!(session.position(), Position::default());
    session
        .send_move(motion.as_ref(), now, |packet| {
            let body = &packet.body[..];
            assert_eq!(word(body, 20) & 0x3ff, 4);
            assert!((f32::from_bits(word(body, 12)) - 0.2).abs() < 0.00001);
            Ok(())
        })
        .unwrap();
    // Changing mode does not reset the sample clock or grant extra distance.
    let mut run = request(now, 0.8);
    assert!(session
        .send_move(run.as_ref(), now, |_| panic!("extra time budget"))
        .is_err());
    run.stamp.created = now + Duration::from_millis(100);
    session
        .send_move(run.as_ref(), run.stamp.created, |_| Ok(()))
        .unwrap();
    session
        .correct(Position::default(), run.stamp.created)
        .unwrap();
    motion.stamp.created = run.stamp.created + Duration::from_millis(100);
    assert!(session
        .send_move(motion.as_ref(), motion.stamp.created, |_| panic!(
            "walk resumed after correction"
        ))
        .is_err());
    for speed in [0.0, -1.0, 7.0, f32::NAN] {
        let mut invalid = calibration;
        invalid.walk.as_mut().unwrap().units_per_second = speed;
        assert!(invalid.validate().is_err());
    }
}

#[test]
fn backward_motion_has_its_own_budget_animation_and_transport_commit() {
    let start = Instant::now();
    let mut session = setup(start);
    let now = start + Duration::from_millis(100);
    let mut motion = request(now, -0.2);
    motion.command.mode = MovementMode::Backward;
    assert!(session
        .send_move(motion.as_ref(), now, |_| panic!("uncalibrated send"))
        .is_err());
    let calibration = MotionCalibration {
        swim_backward_units_per_second: None,
        swim: None,
        diagonal: DiagonalRates::default(),
        units_per_second: 6.0,
        velocity_scale: 0.05,
        animation: 12,
        walk: None,
        strafe: None,
        backward: Some(BackwardCalibration {
            units_per_second: 2.0,
            velocity_scale: 0.1,
            animation: -8,
        }),
    };
    session.calibrate(calibration, start).unwrap();
    motion.command.position.x = -0.4;
    assert!(session
        .send_move(motion.as_ref(), now, |_| panic!(
            "forward budget used for backward motion"
        ))
        .is_err());
    motion.command.position.x = -0.2;
    assert!(session
        .send_move(motion.as_ref(), now, |_| anyhow::bail!(
            "synthetic send failure"
        ))
        .is_err());
    assert_eq!(session.position(), Position::default());
    session
        .send_move(motion.as_ref(), now, |packet| {
            let body = &packet.body[..];
            assert_eq!(word(body, 20) & 0x3ff, 1016); // signed -8
            assert!((f32::from_bits(word(body, 12)) + 0.2).abs() < 0.00001);
            assert_eq!(u16::from_le_bytes(body[2..4].try_into().unwrap()), 0);
            Ok(())
        })
        .unwrap();
    let now = now + Duration::from_millis(100);
    let forward = request(now, 0.4);
    session
        .send_move(forward.as_ref(), now, |packet| {
            let body = &packet.body[..];
            assert_eq!(word(body, 20) & 0x3ff, 12);
            Ok(())
        })
        .unwrap();
    for animation in [1, -513] {
        let mut invalid = calibration;
        invalid.backward.as_mut().unwrap().animation = animation;
        assert!(invalid.validate().is_err());
    }
}
pub(super) fn setup(now: Instant) -> MotionSession {
    let mut session = MotionSession::new(11, 7, Position::default(), now).unwrap();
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
            now,
        )
        .unwrap();
    session
}

#[test]
fn grounded_diagonals_budget_each_axis_and_keep_the_longitudinal_wire_value() {
    use crate::movement::{DiagonalAlong, GroundedDiagonal, MovementOptions, StrafeSide};
    let start = Instant::now();
    let now = start + Duration::from_millis(100);
    for (along, side, x, y, animation) in [
        (DiagonalAlong::Run, StrafeSide::Right, -0.3, 0.72, 12),
        (DiagonalAlong::Run, StrafeSide::Left, 0.3, 0.72, 12),
        (DiagonalAlong::Walk, StrafeSide::Right, -0.1, 0.2, 7),
        (
            DiagonalAlong::Backward { walking: false },
            StrafeSide::Left,
            0.3,
            -0.2,
            -7,
        ),
        (
            DiagonalAlong::Backward { walking: true },
            StrafeSide::Right,
            -0.1,
            -0.2,
            -7,
        ),
    ] {
        let mut session = setup(start);
        let mut motion = request(now, x);
        motion.command.mode = MovementMode::GroundedDiagonal(GroundedDiagonal { along, side });
        motion.command.position.y = y;
        assert!(session
            .send_move_sample(motion.as_ref(), now, |_| panic!("ungranted diagonal"))
            .is_err());
        grant_grounded_diagonal(&mut session, start);
        session
            .set_options(
                MovementOptions {
                    run_speed_multiplier: RunSpeedMultiplier::from_percent(120).unwrap(),
                    ..Default::default()
                },
                start,
            )
            .unwrap();
        for position in [
            Position {
                x: 0.0,
                y: y * 1.10,
                ..motion.command.position
            },
            Position {
                x: x * 1.25,
                y: 0.0,
                ..motion.command.position
            },
            Position {
                x: -x,
                ..motion.command.position
            },
            Position {
                heading: 1.0,
                ..motion.command.position
            },
        ] {
            let refused = motion.stamp.on(MovementRequest {
                position,
                ..motion.command.clone()
            });
            assert!(session
                .send_move_sample(refused.as_ref(), now, |_| panic!("invalid diagonal"))
                .is_err());
            assert_eq!(session.position(), Position::default());
        }
        session
            .send_move_sample(motion.as_ref(), now, |sample| {
                assert_eq!(sample.animation, animation);
                assert_eq!(sample.delta_heading, 0);
                assert!((sample.delta[0] - x * 0.5).abs() < 0.0001);
                assert!((sample.delta[1] - y * 0.5).abs() < 0.0001);
                let encoded = sample.encode()?;
                assert_eq!(word(&encoded, 12), sample.delta[0].to_bits());
                assert_eq!(word(&encoded, 16), sample.delta[1].to_bits());
                Ok(())
            })
            .unwrap();
        let later = now + Duration::from_millis(100);
        let stop = Stamp {
            created: later,
            ..motion.stamp
        }
        .on(MovementRequest {
            mode: MovementMode::Forward,
            ..motion.command
        });
        session
            .send_move_sample(stop.as_ref(), later, |sample| {
                assert_eq!(sample.animation, 0);
                assert!(sample
                    .delta
                    .into_iter()
                    .all(|axis| axis.abs() < f32::EPSILON));
                Ok(())
            })
            .unwrap();
    }
}
fn grant_grounded_diagonal(session: &mut MotionSession, start: Instant) {
    let original = session.calibration().unwrap();
    session
        .calibrate(
            MotionCalibration {
                swim_backward_units_per_second: None,
                swim: None,
                diagonal: DiagonalRates {
                    run: Some(3.0),
                    walk: Some(1.0),
                },
                walk: Some(WalkCalibration {
                    units_per_second: 2.0,
                    velocity_scale: original.velocity_scale,
                    animation: 7,
                }),
                backward: Some(BackwardCalibration {
                    units_per_second: 2.0,
                    velocity_scale: original.velocity_scale,
                    animation: -7,
                }),
                ..original
            },
            start,
        )
        .unwrap();
}

pub(super) fn request(created: Instant, x: f32) -> Stamped<MovementRequest> {
    Stamp {
        session_id: 11,
        created,
    }
    .on(MovementRequest::new(
        MovementMode::Forward,
        Position {
            x,
            ..Position::default()
        },
    ))
}

#[test]
fn titanium_heading_snapshots_keep_absolute_heading_and_ordinary_cadence() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut session = setup(start)
        .with_heading_snapshots(true)
        .with_gate(Some(spacing_gate(Duration::from_millis(280))));
    let mut half_turn = request(at(300), 0.0);
    half_turn.command.position.heading = 256.0;
    assert!(session
        .send_move(half_turn.as_ref(), at(300), |_| panic!(
            "unrepresentable paced turn"
        ))
        .is_err());
    half_turn.command.heading = HeadingUpdate::Snapshot;
    session
        .send_move(half_turn.as_ref(), at(300), |packet| {
            assert_eq!(word(&packet.body, 20) & 0x000f_ffff, 0);
            assert_eq!(word(&packet.body, 32) & 0xfff, 1024);
            assert_eq!(word(&packet.body, 12), 0);
            assert_eq!(word(&packet.body, 16), 0);
            Ok(())
        })
        .unwrap();
    assert!(!session.stop_pending());

    for (ms, x, heading) in [(400, 0.5, 0.0), (500, 0.75, 384.0)] {
        let now = at(ms);
        let mut step = request(now, x);
        step.command.heading = HeadingUpdate::Snapshot;
        step.command.position.heading = heading;
        session
            .send_move(step.as_ref(), now, |_| {
                panic!("heading bypassed position cadence")
            })
            .unwrap();
    }
    assert!(!session
        .tick(at(579), |_| panic!("early position update"))
        .unwrap());
    assert!(session
        .tick(at(581), |packet| {
            assert_eq!(word(&packet.body, 32) & 0xfff, 1536);
            assert_eq!(word(&packet.body, 20) >> 10 & 0x3ff, 0);
            assert_ne!(word(&packet.body, 20) & 0x3ff, 0);
            assert_eq!(word(&packet.body, 24), 0.75_f32.to_bits());
            Ok(())
        })
        .unwrap());
}

#[test]
fn heading_snapshot_requires_titanium_and_preserves_movement_guards() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut snapshot = request(at(100), 0.0);
    snapshot.command.position.heading = 256.0;
    snapshot.command.heading = HeadingUpdate::Snapshot;
    let mut session = setup(start);
    assert!(session
        .send_move(snapshot.as_ref(), at(100), |_| panic!(
            "snapshot not enabled"
        ))
        .is_err());
    let mut session = session.with_heading_snapshots(true);
    assert!(!session.is_passive(snapshot.as_ref()));
    for invalid in [
        Stamp {
            created: at(40),
            ..snapshot.stamp
        }
        .on(snapshot.command.clone()),
        Stamp {
            session_id: 12,
            ..snapshot.stamp
        }
        .on(snapshot.command.clone()),
        snapshot.stamp.on(MovementRequest {
            position: Position {
                x: 2.0,
                ..snapshot.command.position
            },
            ..snapshot.command.clone()
        }),
        snapshot.stamp.on(MovementRequest {
            mode: MovementMode::GroundedDiagonal(super::super::GroundedDiagonal {
                along: super::super::DiagonalAlong::Run,
                side: super::super::StrafeSide::Right,
            }),
            ..snapshot.command.clone()
        }),
    ] {
        assert!(session
            .send_move(invalid.as_ref(), at(100), |_| panic!("invalid snapshot"))
            .is_err());
        assert_eq!(session.position(), Position::default());
    }
    session.withdraw();
    assert!(session
        .send_move(snapshot.as_ref(), at(100), |_| panic!(
            "withdrawn heading input"
        ))
        .is_err());
}

#[test]
fn completed_heading_snapshot_budgets_and_paces_a_chord_in_its_new_heading() {
    use crate::movement::{DiagonalAlong, GroundedDiagonal, StrafeSide};
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    for (side, sign) in [(StrafeSide::Left, -1.0), (StrafeSide::Right, 1.0)] {
        let mut session = setup(start)
            .with_heading_snapshots(true)
            .with_gate(Some(spacing_gate(Duration::from_millis(280))));
        grant_grounded_diagonal(&mut session, start);
        let initial = request(at(300), 0.0);
        session
            .send_move_sample(initial.as_ref(), at(300), |_| Ok(()))
            .unwrap();
        let chord = request(at(400), 0.0).map(|request| MovementRequest {
            mode: MovementMode::GroundedDiagonal(GroundedDiagonal {
                along: DiagonalAlong::Run,
                side,
            }),
            position: Position {
                x: 0.6,
                y: sign * 0.3,
                heading: 128.0,
                ..initial.command.position
            },
            heading: HeadingUpdate::Snapshot,
            ..request
        });
        // At heading 128, +X is forward and signed Y is lateral. The
        // previous heading's basis and a changed Rate heading both fail.
        for (x, y, heading) in [
            (0.6, sign * 0.3, HeadingUpdate::Rate),
            (-sign * 0.3, 0.6, HeadingUpdate::Snapshot),
            (-0.2, sign * 0.3, HeadingUpdate::Snapshot),
            (0.6, -sign * 0.3, HeadingUpdate::Snapshot),
            (0.65, sign * 0.2, HeadingUpdate::Snapshot),
            (0.4, sign * 0.4, HeadingUpdate::Snapshot),
        ] {
            let invalid = chord.stamp.on(MovementRequest {
                position: Position {
                    x,
                    y,
                    ..chord.command.position
                },
                heading,
                ..chord.command.clone()
            });
            assert!(session
                .send_move_sample(invalid.as_ref(), at(400), |_| panic!("invalid chord"))
                .is_err());
            assert_eq!(session.position(), initial.command.position);
        }
        session
            .send_move_sample(chord.as_ref(), at(400), |_| {
                panic!("chord bypassed cadence")
            })
            .unwrap();
        let later = Stamp {
            created: at(500),
            ..chord.stamp
        }
        .on(MovementRequest {
            position: Position {
                x: 1.2,
                y: sign * 0.6,
                ..chord.command.position
            },
            heading: HeadingUpdate::Rate,
            ..chord.command
        });
        session
            .send_move_sample(later.as_ref(), at(500), |_| {
                panic!("chord bypassed cadence")
            })
            .unwrap();
        assert!(!session
            .tick_sample(at(579), |_| panic!("early chord"))
            .unwrap());
        assert!(session
            .tick_sample(at(581), |sample| {
                assert_eq!(sample.position, later.command.position);
                assert_eq!((sample.animation, sample.delta_heading), (12, 0));
                assert!((sample.delta[0] - 0.3).abs() < 0.001);
                assert!((sample.delta[1] - sign * 0.15).abs() < 0.001);
                Ok(())
            })
            .unwrap());
    }
}
fn word(body: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(body[offset..offset + 4].try_into().unwrap())
}
#[test]
fn stationary_turns_encode_rate_and_the_hosts_stop_sends_a_zero_rate() {
    let start = Instant::now();
    let mut session = setup(start);
    let now = start + Duration::from_millis(100);
    let mut motion = request(now, 0.0);
    motion.command.position.heading = 488.0;
    session
        .send_move(motion.as_ref(), now, |packet| {
            let body = &packet.body[..];
            assert_eq!(word(body, 20) & 0x3ff, 0);
            assert_eq!((word(body, 20) >> 10) & 0x3ff, 784);
            assert_eq!(word(body, 12), 0);
            assert_eq!(word(body, 16), 0);
            Ok(())
        })
        .unwrap();
    // A gap without input stops nothing; the host's own stop does.
    assert!(!session
        .tick(now + Duration::from_millis(250), |_| panic!(
            "inferred stop"
        ))
        .unwrap());
    let stopped = now + Duration::from_millis(250);
    let mut stop = request(stopped, 0.0);
    stop.command.position.heading = 488.0;
    session
        .send_move(stop.as_ref(), stopped, |packet| {
            assert_eq!((word(&packet.body, 20) >> 10) & 0x3ff, 0);
            Ok(())
        })
        .unwrap();
    // The rate is cut toward zero: 23.99 over 250 ms, 95.96 a second, sends
    // 95.
    let later = stopped + Duration::from_millis(250);
    let mut slower = request(later, 0.0);
    slower.command.position.heading = 488.0 + 23.99;
    session
        .send_move(slower.as_ref(), later, |packet| {
            assert_eq!((word(&packet.body, 20) >> 10) & 0x3ff, 95);
            Ok(())
        })
        .unwrap();
    let before = session.position();
    let mut snap = request(later + Duration::from_millis(100), 0.0);
    snap.command.position.heading = 200.0;
    assert!(session
        .send_move(snap.as_ref(), snap.stamp.created, |_| panic!(
            "invalid turn must not send"
        ))
        .is_err());
    assert_eq!(session.position(), before);
}

#[test]
fn falls_need_permission_and_carry_their_descent_speed() {
    let start = Instant::now();
    let now = start + Duration::from_millis(100);
    let mut fall = request(now, 0.5);
    fall.command.mode = MovementMode::Fall;
    fall.command.position.z = -4.0;
    let mut session = setup(start);
    assert!(session
        .send_move(fall.as_ref(), now, |_| panic!("falls are off by default"))
        .is_err());
    // Jumps share the falls' client-side physics and permission.
    assert!(session.jump().is_err());
    let mut session = setup(start).with_falls(true).with_airborne_speed(true);
    assert!(session.jump().is_ok());
    // The host falling at 40 a second sends 2 a tick, as the program's
    // update carries the actor's own vertical speed (R49-27 (c), 6.617).
    let fall = fall.map(|request| request.airborne_at(-40.0));
    session
        .send_move(fall.as_ref(), now, |packet| {
            let body = &packet.body[..];
            assert_eq!(word(body, 8), (-40.0f32 * 0.05).to_bits());
            assert_eq!(word(body, 28), (-4.0f32).to_bits());
            assert_eq!(word(body, 20) & 0x3ff, 12);
            Ok(())
        })
        .unwrap();
    assert_eq!(session.position().z.to_bits(), (-4.0f32).to_bits());
}

#[test]
fn grounded_height_changes_do_not_encode_airborne_velocity() {
    let start = Instant::now();
    let mut session = setup(start);
    let now = start + Duration::from_millis(100);
    let mut motion = request(now, 0.5);
    motion.command.position.z = 0.75;
    session
        .send_move(motion.as_ref(), now, |packet| {
            let body = &packet.body[..];
            assert_eq!(word(body, 8), 0.0f32.to_bits());
            assert_eq!(word(body, 28), 0.75f32.to_bits());
            assert_eq!(word(body, 20) & 0x3ff, 12);
            Ok(())
        })
        .unwrap();
    let later = now + Duration::from_millis(100);
    motion.stamp.created = later;
    motion.command.position.z = 1.0;
    session
        .send_move(motion.as_ref(), later, |packet| {
            let body = &packet.body[..];
            assert_eq!(word(body, 8), 0.0f32.to_bits());
            assert_eq!(word(body, 20) & 0x3ff, 0);
            Ok(())
        })
        .unwrap();
}
#[test]
fn failed_submission_preserves_position_sequence_and_budget() {
    let start = Instant::now();
    let mut session = setup(start);
    let now = start + Duration::from_millis(100);
    let motion = request(now, 0.5);
    assert!(session
        .send_move(motion.as_ref(), now, |_| anyhow::bail!(
            "synthetic send failure"
        ))
        .is_err());
    session
        .send_move(motion.as_ref(), now, |packet| {
            let body = &packet.body[..];
            assert_eq!(&body[..4], &[7, 0, 0, 0]);
            assert!((f32::from_bits(word(body, 12)) - 0.25).abs() < 0.0001);
            assert_eq!(word(body, 20) & 0x3ff, 12);
            Ok(())
        })
        .unwrap();
}
#[test]
fn a_gap_without_input_stops_nothing_and_the_hosts_stop_goes_out_then_heartbeats() {
    let start = Instant::now();
    let mut session = setup(start);
    let moving_at = start + Duration::from_millis(100);
    session
        .send_move(request(moving_at, 0.5).as_ref(), moving_at, |_| Ok(()))
        .unwrap();
    // A stalled host, however long, leaves the player moving: the program's
    // one loop only delays its next update.
    for ms in [349, 350, 600, 1_350, 5_000] {
        assert!(!session
            .tick(start + Duration::from_millis(ms), |_| panic!(
                "inferred stop"
            ))
            .unwrap());
    }
    assert!(session.stop_pending());
    let stopped = start + Duration::from_millis(5_100);
    session
        .send_move(request(stopped, 0.5).as_ref(), stopped, |packet| {
            let body = &packet.body[..];
            assert_eq!(&body[2..4], &[1, 0]);
            assert_eq!(word(body, 24), 0.5f32.to_bits());
            assert_eq!(word(body, 20) & 0x3ff, 0);
            assert_eq!(&body[8..20], &[0; 12]);
            Ok(())
        })
        .unwrap();
    assert!(!session.stop_pending());
    assert!(!session
        .tick(stopped + Duration::from_millis(250), |_| panic!(
            "duplicate stop"
        ))
        .unwrap());
    assert!(!session
        .tick(stopped + Duration::from_millis(999), |_| panic!(
            "early heartbeat"
        ))
        .unwrap());
    assert!(session
        .tick(stopped + Duration::from_millis(1000), |packet| {
            let body = &packet.body[..];
            assert_eq!(&body[2..4], &[2, 0]);
            Ok(())
        })
        .unwrap());
}
#[test]
fn a_withdrawal_or_correction_stops_a_moving_player_as_the_speed_falls() {
    let start = Instant::now();
    for correct in [false, true] {
        let mut session = setup(start);
        let moving_at = start + Duration::from_millis(100);
        session
            .send_move(request(moving_at, 0.5).as_ref(), moving_at, |_| Ok(()))
            .unwrap();
        let at = start + Duration::from_millis(150);
        let place = Position {
            x: 2.0,
            ..Position::default()
        };
        if correct {
            session.correct(place, at).unwrap();
        } else {
            session.withdraw();
        }
        assert!(session.stop_pending());
        let mut stops = Vec::new();
        session
            .tick(start + Duration::from_millis(400), |packet| {
                stops.push(packet.body.clone());
                Ok(())
            })
            .unwrap();
        let [stop] = &stops[..] else {
            panic!("{stops:?}")
        };
        assert_eq!(word(stop, 20) & 0x3ff, 0);
        assert_eq!(&stop[8..20], &[0; 12]);
        let x = if correct { 2.0_f32 } else { 0.5 };
        assert_eq!(word(stop, 24), x.to_bits());
        assert!(!session.stop_pending());
    }
}

#[test]
fn correction_revokes_motion_and_old_input_cannot_replay_after_recalibration() {
    let start = Instant::now();
    let mut session = setup(start);
    let old = request(start + Duration::from_millis(100), 0.5);
    let correction_at = start + Duration::from_millis(150);
    session.correct(Position::default(), correction_at).unwrap();
    assert!(session
        .send_move(old.as_ref(), correction_at, |_| panic!("uncalibrated send"))
        .is_err());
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
            correction_at,
        )
        .unwrap();
    assert!(session
        .send_move(
            old.as_ref(),
            start + Duration::from_millis(250),
            |_| panic!("replayed input")
        )
        .is_err());
}
#[test]
fn death_or_transfer_suppresses_heartbeats_and_cannot_resume_old_admission() {
    let start = Instant::now();
    let mut session = setup(start);
    session.suspend();
    assert!(!session
        .tick(start + Duration::from_secs(5), |_| panic!("dead heartbeat"))
        .unwrap());
    assert!(session
        .send_move(request(start, 0.0).as_ref(), start, |_| panic!(
            "dead movement"
        ))
        .is_err());
    assert!(session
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
                animation: 12
            },
            start
        )
        .is_err());
    let mut new_zone = MotionSession::new(12, 9, Position::default(), start).unwrap();
    new_zone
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
    let now = start + Duration::from_millis(100);
    assert!(new_zone
        .send_move(request(now, 0.5).as_ref(), now, |_| panic!(
            "old zone movement"
        ))
        .is_err());
}
#[test]
fn malformed_and_excessive_requests_never_reach_transport() {
    let start = Instant::now();
    let mut session = setup(start);
    let now = start + Duration::from_millis(100);
    for x in [f32::NAN, f32::INFINITY, 100.0] {
        assert!(session
            .send_move(request(now, x).as_ref(), now, |_| panic!("invalid send"))
            .is_err());
    }
    session.counter.set_entries(u16::MAX);
    session
        .send_move(request(now, 0.5).as_ref(), now, |_| Ok(()))
        .unwrap();
    assert_eq!(session.counter.entries(), 0);
}

#[test]
fn correction_preserves_prompt_stop_and_rejects_queued_calibration() {
    let start = Instant::now();
    let mut session = setup(start);
    let calibration = session.calibration.unwrap();
    let moving_at = start + Duration::from_millis(100);
    session
        .send_move(request(moving_at, 0.5).as_ref(), moving_at, |_| Ok(()))
        .unwrap();
    let corrected_at = start + Duration::from_millis(200);
    let corrected = Position {
        x: 0.25,
        ..Position::default()
    };
    session.correct(corrected, corrected_at).unwrap();
    assert!(session
        .calibrate_fresh(calibration, moving_at, corrected_at)
        .is_err());
    assert!(session
        .tick(start + Duration::from_millis(350), |packet| {
            let body = &packet.body[..];
            assert_eq!(word(body, 24), 0.25f32.to_bits());
            assert_eq!(word(body, 20) & 0x3ff, 0);
            assert_eq!(&body[8..20], &[0; 12]);
            Ok(())
        })
        .unwrap());
    assert!(session.calibration.is_none());
}

#[test]
fn queued_calibration_requires_valid_data_from_after_the_last_reset() {
    let start = Instant::now();
    let mut session = setup(start);
    let calibration = session.calibration.unwrap();
    let now = start + Duration::from_millis(300);
    let before_reset = session
        .guard
        .input_epoch
        .checked_sub(Duration::from_millis(1))
        .unwrap();
    assert!(session
        .calibrate_fresh(calibration, before_reset, now)
        .is_err());
    for invalid in [
        MotionCalibration {
            swim_backward_units_per_second: None,
            swim: None,
            diagonal: DiagonalRates::default(),
            walk: None,
            strafe: None,
            backward: None,
            units_per_second: f32::NAN,
            ..calibration
        },
        MotionCalibration {
            swim_backward_units_per_second: None,
            swim: None,
            velocity_scale: 0.0,
            ..calibration
        },
        MotionCalibration {
            swim_backward_units_per_second: None,
            swim: None,
            animation: 512,
            ..calibration
        },
    ] {
        assert!(session.calibrate_fresh(invalid, now, now).is_err());
    }
    assert_eq!(session.calibration, Some(calibration));
    assert_eq!(session.guard.sampled, start);
    // A grant changed in place keeps the last accepted sample's stamp, so
    // the sample under way is neither stale nor refused.
    session.calibrate_fresh(calibration, now, now).unwrap();
    assert_eq!(session.guard.sampled, start);
}
#[test]
fn a_spacing_holds_the_latest_sample_until_it_passes_and_stops_no_sooner() {
    let start = Instant::now();
    let mut session = setup(start).with_gate(Some(spacing_gate(Duration::from_millis(280))));
    let at = |ms| start + Duration::from_millis(ms);
    let mut sent = Vec::new();
    // The first sample goes out at once; the session began 300 ms earlier.
    let first = at(300);
    session
        .send_move(request(first, 0.5).as_ref(), first, |packet| {
            sent.push(packet.body.clone());
            Ok(())
        })
        .unwrap();
    // Two more inside the spacing are accepted but held; the later wins.
    for (ms, x) in [(400, 1.0), (500, 1.5)] {
        session
            .send_move(request(at(ms), x).as_ref(), at(ms), |_| {
                panic!("sent inside the spacing")
            })
            .unwrap();
        assert!((session.position().x - x).abs() < f32::EPSILON);
    }
    assert!(!session.tick(at(579), |_| panic!("early")).unwrap());
    assert!(session
        .tick(at(581), |packet| {
            sent.push(packet.body.clone());
            Ok(())
        })
        .unwrap());
    let [first, held] = &sent[..] else {
        panic!("{sent:?}")
    };
    assert_eq!(&first[2..4], &[0, 0]);
    // The held sample takes the next sequence and keeps its motion.
    assert_eq!(&held[2..4], &[1, 0]);
    assert_eq!(word(held, 24), 1.5f32.to_bits());
    assert_eq!(word(held, 12), 0.25f32.to_bits());
    assert_ne!(word(held, 20) & 0x3ff, 0);
    // The host's stop waits for the spacing too, then heartbeats resume.
    session
        .send_move(request(at(700), 1.5).as_ref(), at(700), |_| {
            panic!("stop sent inside the spacing")
        })
        .unwrap();
    assert!(!session.tick(at(859), |_| panic!("early stop")).unwrap());
    assert!(session
        .tick(at(862), |packet| {
            assert_eq!(&packet.body[2..4], &[2, 0]);
            assert_eq!(word(&packet.body, 20) & 0x3ff, 0);
            Ok(())
        })
        .unwrap());
}

#[test]
fn a_correction_drops_a_held_sample() {
    let start = Instant::now();
    let mut session = setup(start).with_gate(Some(spacing_gate(Duration::from_millis(280))));
    let at = |ms| start + Duration::from_millis(ms);
    session
        .send_move(request(at(300), 0.5).as_ref(), at(300), |_| Ok(()))
        .unwrap();
    session
        .send_move(request(at(400), 1.0).as_ref(), at(400), |_| {
            panic!("inside the spacing")
        })
        .unwrap();
    session.correct(Position::default(), at(450)).unwrap();
    // Only the stop for the sample that went out follows, never the held one.
    assert!(session
        .tick(at(600), |packet| {
            assert_eq!(word(&packet.body, 24), 0.0f32.to_bits());
            assert_eq!(word(&packet.body, 20) & 0x3ff, 0);
            Ok(())
        })
        .unwrap());
}

#[test]
fn a_generation_may_fall_faster_than_the_provisional_limit() {
    let start = Instant::now();
    let now = start + Duration::from_millis(100);
    let mut fall = request(now, 0.0);
    fall.command.mode = MovementMode::Fall;
    // 20 units in 0.1 s is past 40 units a second, within EQMac's falls.
    fall.command.position.z = -20.0;
    let mut provisional = setup(start).with_falls(true);
    assert!(provisional
        .send_move(fall.as_ref(), now, |_| panic!(
            "faster than the provisional limit"
        ))
        .is_err());
    let mut eqmac = setup(start)
        .with_falls(true)
        .with_fall_speed(Some(super::super::EQMAC_FALL_SPEED));
    eqmac.send_move(fall.as_ref(), now, |_| Ok(())).unwrap();
    assert_eq!(eqmac.position().z.to_bits(), (-20.0f32).to_bits());
}
#[test]
fn a_fast_fall_keeps_its_sign_on_each_generations_wire() {
    // Falling at 100 units a second: 5 a tick (6.617). Titanium's
    // field is a float and holds it; the Mac-era client packs sixteenths of
    // a tick in 11 signed bits, -64 to 63, and holds it too.
    let start = Instant::now();
    let now = start + Duration::from_millis(100);
    let mut fall = request(now, 0.0);
    fall.command.mode = MovementMode::Fall;
    fall.command.position.z = -10.0;
    let fall = fall.map(|request| request.airborne_at(-100.0));
    let mut session = setup(start)
        .with_falls(true)
        .with_airborne_speed(true)
        .with_fall_speed(Some(super::super::EQMAC_FALL_SPEED));
    let mut sent = None;
    session
        .send_move_sample(fall.as_ref(), now, |sample| {
            sent = Some(*sample);
            Ok(())
        })
        .unwrap();
    let sample = sent.unwrap();
    assert!((sample.delta[2] + 5.0).abs() < 0.0001, "{:?}", sample.delta);
    let packed_z = |sample: &PositionPacket| {
        let body = crate::quarm::client_update(sample).unwrap().body;
        let packed = u32::from_le_bytes(body[11..15].try_into().unwrap());
        // Bits 11 to 21, sign extended.
        #[allow(clippy::cast_possible_wrap)]
        {
            ((packed << 10) as i32) >> 21
        }
    };
    assert_eq!(word(&sample.encode().unwrap(), 8), (-5.0f32).to_bits());
    assert_eq!(packed_z(&sample), -80);
    // Past what the packed field holds, it stays at its downward end, as
    // the program clamps it, and never wraps to a rise.
    let beyond = PositionPacket {
        delta: [0.0, 0.0, -200.0],
        ..sample
    };
    assert_eq!(packed_z(&beyond), -64 * 16);
    assert_eq!(word(&beyond.encode().unwrap(), 8), (-200.0f32).to_bits());
}
/// A session that sends the host's speed in the air, with the read jump
/// and the fall limit at the default gravity, as a zone session sets them.
pub(super) fn airborne(start: Instant) -> MotionSession {
    setup(start)
        .with_falls(true)
        .with_airborne_speed(true)
        .with_fall_speed(Some(super::super::fall_speed(None)))
        .with_jump(Some((
            super::super::JUMP_SPEED,
            super::super::gravity_per_second(None),
        )))
}

/// The vertical speed field each request sends, as the wire carries it.
fn sent_vertical(session: &mut MotionSession, requests: &[Stamped<MovementRequest>]) -> Vec<u32> {
    let mut sent = Vec::new();
    for request in requests {
        session
            .send_move(request.as_ref(), request.stamp.created, |packet| {
                sent.push(word(&packet.body, 8));
                Ok(())
            })
            .unwrap();
    }
    sent
}

#[test]
fn a_recorded_jump_and_fall_send_the_speed_of_the_moment_and_0_on_landing() {
    // A kept official recording's jump sends +1.968 a tick, then -0.341,
    // then 0 on the landing update; its walk-off fall -0.238, -2.499, then
    // 0 (capture-derived, 6.617). The host's speeds are those, a second.
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let step = |ms, z: f32, speed: Option<f32>| {
        let mut request = request(at(ms), 0.0);
        request.command.mode = MovementMode::Fall;
        request.command.position.z = z;
        request.command.vertical_speed = speed.map(|tick: f32| tick * 20.0);
        request
    };
    let mut jump = airborne(start);
    jump.jumped();
    let sent = sent_vertical(
        &mut jump,
        &[
            step(50, 2.03, Some(1.968)),
            step(300, 6.17, Some(-0.341)),
            step(550, 0.0, None),
        ],
    );
    let wire = |tick: f32| (tick * 20.0 * 0.05).to_bits();
    assert_eq!(sent, [wire(1.968), wire(-0.341), 0.0f32.to_bits()]);
    assert!((f32::from_bits(sent[0]) - 1.968).abs() < 1e-6);
    assert!((f32::from_bits(sent[1]) + 0.341).abs() < 1e-6);
    let mut fall = airborne(start);
    let sent = sent_vertical(
        &mut fall,
        &[
            step(100, -0.5, Some(-0.238)),
            step(300, -4.5, Some(-2.499)),
            step(500, -9.0, None),
        ],
    );
    assert_eq!(sent, [wire(-0.238), wire(-2.499), 0.0f32.to_bits()]);
}

#[test]
fn the_hosts_vertical_speed_is_bounded_by_what_the_program_could_reach() {
    // Up to the read jump's take-off speed, down to the fall's limit (6.617);
    // nothing up without a read jump; a non-number is refused.
    let start = Instant::now();
    let now = start + Duration::from_millis(100);
    let mut fall = request(now, 0.0);
    fall.command.mode = MovementMode::Fall;
    fall.command.position.z = -1.0;
    let sent = |session: &mut MotionSession, speed: f32| {
        sent_vertical(
            session,
            &[fall.clone().map(|request| request.airborne_at(speed))],
        )[0]
    };
    assert_eq!(
        sent(&mut airborne(start), 1000.0),
        (super::super::JUMP_SPEED * 0.05).to_bits()
    );
    assert_eq!(
        sent(&mut airborne(start), -5000.0),
        (-super::super::fall_speed(None) * 0.05).to_bits()
    );
    let mut unread = setup(start).with_falls(true).with_airborne_speed(true);
    assert_eq!(sent(&mut unread, 30.0), 0.0f32.to_bits());
    let mut session = airborne(start);
    assert!(session
        .send_move(
            fall.as_ref()
                .map(|request| request.clone().airborne_at(f32::NAN))
                .as_ref(),
            now,
            |_| panic!("a non-number is sent")
        )
        .is_err());
}

#[test]
fn a_generation_that_does_not_send_its_vertical_speed_sends_0() {
    // The Mac-era program's field is unread, so it keeps sending 0 on land
    // (6.617).
    let start = Instant::now();
    let now = start + Duration::from_millis(100);
    let mut fall = request(now, 0.0);
    fall.command.mode = MovementMode::Fall;
    fall.command.position.z = -1.0;
    let mut session = setup(start).with_falls(true);
    assert_eq!(
        sent_vertical(
            &mut session,
            &[fall.map(|request| request.airborne_at(-20.0))]
        ),
        [0.0f32.to_bits()]
    );
    assert!(!crate::GameDialect::EqMac.sends_airborne_speed());
    assert!(crate::GameDialect::Titanium.sends_airborne_speed());
}

#[test]
fn a_jump_rises_past_a_step_once_the_session_announces_it() {
    let start = Instant::now();
    let now = start + Duration::from_millis(50);
    // The first 50 ms of a 44.55 u/s jump rise 2.03 units, past a step.
    let mut rise = request(now, 0.0);
    rise.command.mode = MovementMode::Fall;
    rise.command.position.z = 2.03;
    let jump = Some((
        super::super::JUMP_SPEED,
        super::super::gravity_per_second(None),
    ));
    let mut session = setup(start).with_falls(true).with_jump(jump);
    assert!(session
        .send_move(rise.as_ref(), now, |_| panic!("no jump was announced"))
        .is_err());
    session.jumped();
    session.send_move(rise.as_ref(), now, |_| Ok(())).unwrap();
    assert_eq!(session.position().z.to_bits(), 2.03f32.to_bits());
    // Without the generation's jump read, the announcement admits nothing.
    let mut unread = setup(start).with_falls(true);
    unread.jumped();
    assert!(unread
        .send_move(rise.as_ref(), now, |_| panic!("the jump is unread"))
        .is_err());
}

#[test]
fn an_announced_jump_refuses_diagonal_credit_without_consuming_the_sample() {
    use crate::movement::{DiagonalAlong, GroundedDiagonal, MovementOptions, StrafeSide};

    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut session = setup(start).with_falls(true).with_jump(Some((
        super::super::JUMP_SPEED,
        super::super::gravity_per_second(None),
    )));
    grant_grounded_diagonal(&mut session, start);
    let mode = MovementMode::GroundedDiagonal(GroundedDiagonal {
        along: DiagonalAlong::Run,
        side: StrafeSide::Right,
    });
    let mut step = request(at(100), -0.3);
    step.command.mode = mode;
    step.command.position.y = 0.6;
    step.command.position.z = 0.5;
    let submit = |session: &mut MotionSession, sample: &Stamped<MovementRequest>| {
        session
            .send_move_sample(sample.as_ref(), sample.stamp.created, |_| Ok(()))
            .unwrap();
    };
    submit(&mut session, &step);
    assert_eq!(session.position(), step.command.position);

    // The host marks the jump only after its notice was submitted.
    assert_eq!(session.jump().unwrap().opcode, JUMP_OPCODE);
    session.jumped();
    let diagonal = |accepted: Position, now| {
        let mut combined = request(now, 0.0);
        combined.command.mode = mode;
        combined.command.position = Position {
            x: accepted.x - 0.15,
            y: accepted.y + 0.3,
            ..accepted
        };
        combined
    };
    let reject = |session: &mut MotionSession, now| {
        let accepted = session.position();
        let sampled = session.guard.sampled;
        let jump = session.guard.jumped_at;
        let sequence = session.counter.entries();
        let combined = diagonal(accepted, now);
        let refusal =
            session.send_move_sample(combined.as_ref(), now, |_| panic!("diagonal during jump"));
        assert_eq!(
            refusal.unwrap_err().to_string(),
            "grounded diagonal movement is unavailable during a tracked jump"
        );
        assert_eq!(session.position(), accepted);
        assert_eq!(session.guard.sampled, sampled);
        assert_eq!(session.guard.jumped_at, jump);
        assert_eq!(session.counter.entries(), sequence);
    };

    let ordinary = MovementOptions::default();
    let flight = MovementOptions {
        fly: true,
        ..ordinary
    };
    // Toggling flight twice before the first jump sample cannot make the
    // pending jump eligible for ground credit, even with unchanged Z.
    session.set_options(flight, at(105)).unwrap();
    session.set_options(ordinary, at(110)).unwrap();
    reject(&mut session, at(150));
    let ascent = request(at(150), step.command.position.x).map(|request| MovementRequest {
        mode: MovementMode::Fall,
        position: Position {
            z: step.command.position.z + 2.03,
            ..step.command.position
        },
        ..request
    });
    submit(&mut session, &ascent);
    session
        .set_options(
            MovementOptions {
                run_speed_multiplier: RunSpeedMultiplier::from_percent(110).unwrap(),
                walk_while_stunned: true,
                ..ordinary
            },
            at(155),
        )
        .unwrap();
    // An unrelated option change may retire voluntary input, but it
    // cannot make a known airborne step eligible for a ground chord.
    reject(&mut session, at(200));
    session.set_options(flight, at(205)).unwrap();
    let cardinal = request(at(250), ascent.command.position.x).map(|request| MovementRequest {
        position: Position {
            y: ascent.command.position.y + 0.2,
            ..ascent.command.position
        },
        ..request
    });
    submit(&mut session, &cardinal);
    assert_eq!(session.position(), cardinal.command.position);
    // A sample accepted under the flight budget does not establish landing.
    session.set_options(ordinary, at(255)).unwrap();
    reject(&mut session, at(300));

    // Ordinary sample progression still retires the ascent tracker at its
    // apex. This only ends the jump-specific guard against a ground chord.
    let mut past_apex = cardinal;
    past_apex.stamp.created = at(400);
    submit(&mut session, &past_apex);
    assert!(session.guard.jumped_at.is_none());
    let grounded = diagonal(past_apex.command.position, at(450));
    submit(&mut session, &grounded);
    assert_eq!(session.position(), grounded.command.position);
}

#[test]
fn the_wire_velocity_covers_the_stamp_interval_not_the_processing_one() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut session = setup(start);
    let mut sent = Vec::new();
    // 0.6 units over a 100 ms stamp interval, processed 30 ms late.
    session
        .send_move_sample(request(at(100), 0.6).as_ref(), at(130), |sample| {
            sent.push(*sample);
            Ok(())
        })
        .unwrap();
    // Processed 75 ms after the first, stamped 100 ms after it.
    session
        .send_move_sample(request(at(200), 1.2).as_ref(), at(205), |sample| {
            sent.push(*sample);
            Ok(())
        })
        .unwrap();
    // 6 units per second at a velocity scale of 0.05.
    for sample in sent {
        assert!((sample.delta[0] - 0.3).abs() < 1e-4, "{sample:?}");
    }
}

fn mac_era(start: Instant) -> MotionSession {
    setup(start).with_gate(Some(UpdateGate::Flagged {
        pack: crate::quarm::client_update,
        rule: crate::movement::EQMAC_FLAGS,
    }))
}

/// Feeds a host sample (when `x` is some) and a pass of the gate at each
/// 100 ms step from `from` to `to`, counting the updates that go out.
fn passes(
    session: &mut MotionSession,
    start: Instant,
    steps: std::ops::RangeInclusive<u64>,
    x: impl Fn(u64) -> Option<f32>,
) -> Vec<u64> {
    let mut sent = Vec::new();
    for step in steps {
        let now = start + Duration::from_millis(step * 100);
        if let Some(x) = x(step) {
            // Every host sample is accepted: 100 ms apart is past the
            // guard's 50 ms floor, and 0.5 units fits its budget.
            session
                .send_move_sample(request(now, x).as_ref(), now, |_| {
                    sent.push(step * 100);
                    Ok(())
                })
                .unwrap();
        }
        if session
            .tick_sample(now, |sample| {
                crate::quarm::client_update(sample)?;
                Ok(())
            })
            .unwrap()
        {
            sent.push(step * 100);
        }
    }
    sent
}

#[test]
fn the_mac_era_gate_sends_a_steady_run_once_a_second() {
    let start = Instant::now();
    let mut session = mac_era(start);
    // Running straight at 5 units a second: the start goes out at once,
    // then only the 1 s timer lets the next out, each more than 1000 ms on.
    #[allow(clippy::cast_precision_loss)]
    let sent = passes(&mut session, start, 1..=25, |step| Some(step as f32 * 0.5));
    assert_eq!(sent, [100, 1200, 2300]);
    // A gap without input sends nothing new for a moving player.
    let gap = passes(&mut session, start, 26..=29, |_| None);
    assert_eq!(gap, Vec::<u64>::new());
    // The host's stop is a speed change: due at once, out on the first pass
    // more than 150 ms after the last update.
    let stop = passes(&mut session, start, 30..=33, |_| Some(12.5));
    assert_eq!(stop, [3000]);
}

#[test]
fn the_mac_era_gate_repeats_a_still_update_six_times_then_holds_it() {
    let start = Instant::now();
    let mut session = mac_era(start);
    let sent = passes(&mut session, start, 1..=100, |_| None);
    // The first, then six repeats a timer apart; then nothing.
    assert_eq!(sent, [100, 1200, 2300, 3400, 4500, 5600, 6700]);
    // Still due, so the first change goes out at once.
    let moved = passes(&mut session, start, 101..=101, |_| Some(0.5));
    assert_eq!(moved, [10_100]);
}

#[test]
fn the_mac_era_gate_lets_a_turn_out_no_sooner_than_150_ms_after_the_last() {
    let start = Instant::now();
    let mut session = mac_era(start);
    let at = |ms| start + Duration::from_millis(ms);
    let mut sent = 0;
    session
        .tick_sample(at(100), |_| {
            sent += 1;
            Ok(())
        })
        .unwrap();
    assert_eq!(sent, 1);
    // A 3-unit turn 100 ms later is due at once but held by the spacing.
    let mut turn = request(at(200), 0.0);
    turn.command.position.heading = 3.0;
    session
        .send_move_sample(turn.as_ref(), at(200), |_| panic!("inside 150 ms"))
        .unwrap();
    assert!(!session
        .tick_sample(at(250), |_| panic!("at 150 ms"))
        .unwrap());
    assert!(session.tick_sample(at(251), |_| Ok(())).unwrap());
}

#[test]
fn the_mac_era_gate_sends_after_a_jump_and_titanium_waits_for_its_tick() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut session = mac_era(start).with_falls(true);
    assert!(session.tick_sample(at(100), |_| Ok(())).unwrap());
    // Nothing is due until the timer, unless a jump marks it.
    assert!(!session.tick_sample(at(400), |_| panic!("not due")).unwrap());
    session.jumped();
    assert!(session.tick_sample(at(500), |_| Ok(())).unwrap());

    let mut titanium = titanium_flagged(start);
    titanium
        .send_move(request(at(300), 0.5).as_ref(), at(300), |_| Ok(()))
        .unwrap();
    // A stop marks an update due. An unchanged sample waits for the timer.
    titanium
        .send_move(request(at(700), 0.5).as_ref(), at(700), |_| Ok(()))
        .unwrap();
    titanium
        .send_move(request(at(1100), 0.5).as_ref(), at(1100), |_| {
            panic!("no change")
        })
        .unwrap();
    assert!(titanium.held.is_some());
    assert!(titanium.tick_sample(at(1301), |_| Ok(())).unwrap());
    assert!(titanium.held.is_none());
}
#[test]
fn a_grounded_climb_rises_the_bodys_reach_each_step_once_set() {
    let start = Instant::now();
    let now = start + Duration::from_millis(250);
    // Five steps at a human's Titanium reach of 3.15 are 15.75 units.
    let mut climb = request(now, 1.0);
    climb.command.position.z = 15.75;
    let mut session = setup(start);
    assert!(session
        .send_move(climb.as_ref(), now, |_| panic!("no climb was set"))
        .is_err());
    session.set_climb(3.15);
    let mut over = request(now, 1.0);
    over.command.position.z = 15.8;
    assert!(session
        .send_move(over.as_ref(), now, |_| panic!("past the body's reach"))
        .is_err());
    session.send_move(climb.as_ref(), now, |_| Ok(())).unwrap();
    assert_eq!(session.position().z.to_bits(), 15.75f32.to_bits());
}

#[test]
fn withdrawn_forward_without_support_cannot_spend_the_next_fall_samples_time() {
    let start = Instant::now();
    let mut session = MotionSession::new(11, 7, Position::default(), start)
        .unwrap()
        .with_falls(true);
    let first = start + Duration::from_millis(100);
    let unsupported = request(first, 0.0);
    let refused = session
        .send_move_sample(unsupported.as_ref(), first, |_| {
            panic!("unsupported withdrawn forward")
        })
        .unwrap_err();
    assert_eq!(
        refused.to_string(),
        "player input is withdrawn; only vertical descent is allowed"
    );
    assert_eq!(session.sampled(), start);
    assert_eq!(session.counter.entries(), 0);
    let later = first + Duration::from_millis(20);
    let mut fall = request(later, 0.0);
    fall.command.mode = MovementMode::Fall;
    fall.command.position.z = -0.1;
    session
        .send_move_sample(fall.as_ref(), later, |sample| {
            assert_eq!(sample.position, fall.command.position);
            Ok(())
        })
        .unwrap();
    assert_eq!(session.sampled(), later);
    assert_eq!(session.counter.entries(), 1);
}

#[test]
fn withdrawn_input_allows_only_fresh_vertical_descent_and_no_jump() {
    let start = Instant::now();
    let mut session = setup(start).with_falls(true);
    session.withdraw();
    let epoch = Instant::now();
    assert!(session.check_jump().is_err());
    let mut falling = request(epoch + Duration::from_millis(100), 0.0);
    falling.command.mode = MovementMode::Fall;
    falling.command.position.z = -1.0;
    let now = falling.stamp.created;
    for position in [
        Position {
            x: 0.001,
            ..falling.command.position
        },
        Position {
            heading: 1.0,
            ..falling.command.position
        },
        Position {
            z: 0.001,
            ..falling.command.position
        },
    ] {
        let bad = falling.stamp.on(MovementRequest {
            position,
            ..falling.command.clone()
        });
        assert!(session
            .send_move(bad.as_ref(), now, |_| panic!("input while withdrawn"))
            .is_err());
    }
    session
        .send_move(falling.as_ref(), now, |_| Ok(()))
        .unwrap();
    let before = session.position();
    session
        .calibrate(setup(start).calibration().unwrap(), now)
        .unwrap();
    let stale = request(start, 0.3);
    assert!(session
        .send_move(stale.as_ref(), now, |_| panic!("stale input restored"))
        .is_err());
    assert_eq!(session.position(), before);
    assert!(session.check_jump().is_ok());
}

#[test]
#[allow(clippy::float_cmp, reason = "Exact checked and assigned positions")]
fn prepared_move_drop_preserves_owner_and_rejects_a_foreign_admission() {
    let start = Instant::now();
    let now = start + Duration::from_millis(100);
    let mut session = setup(start);
    let motion = request(now, 0.5);
    let mut foreign = motion.clone();
    foreign.stamp.session_id += 1;
    assert!(session
        .prepare_move_sample(foreign.stamp, &foreign.command, now)
        .is_err());
    {
        let prepared = session
            .prepare_move_sample(motion.stamp, &motion.command, now)
            .unwrap();
        assert_eq!(prepared.sample.position, motion.command.position);
        assert_eq!(prepared.sample.sequence, 0);
        assert!(matches!(prepared.release, Release::Send));
    }
    assert_eq!(session.position(), Position::default());
    assert_eq!(session.counter.entries(), 0);
    assert_eq!(session.last_sent, start);
    // Dropping a checked candidate did not consume its guard time budget.
    session
        .send_move_sample(motion.as_ref(), now, |sample| {
            assert_eq!(sample.position, motion.command.position);
            assert_eq!(sample.sequence, 0);
            Ok(())
        })
        .unwrap();
}

#[test]
#[allow(clippy::float_cmp, reason = "Exact checked and assigned positions")]
fn prepared_held_sample_commits_locally_then_releases_the_same_sample() {
    let start = Instant::now();
    let now = start + Duration::from_millis(100);
    let mut session = setup(start).with_gate(Some(spacing_gate(Duration::from_millis(280))));
    let motion = request(now, 0.5);
    let prepared = session
        .prepare_move_sample(motion.stamp, &motion.command, now)
        .unwrap();
    assert!(matches!(prepared.release, Release::Hold));
    let expected = prepared.sample;
    prepared
        .submit(|_| panic!("held acceptance must not send"))
        .unwrap();
    assert_eq!(session.position(), expected.position);
    assert_eq!(session.counter.entries(), 0);
    assert_eq!(session.last_sent, start);
    assert!(!session
        .tick_sample(start + Duration::from_millis(280), |_| panic!(
            "strict spacing"
        ))
        .unwrap());
    session
        .tick_sample(start + Duration::from_millis(281), |sample| {
            assert_eq!(*sample, expected);
            Ok(())
        })
        .unwrap();
    assert_eq!(session.counter.entries(), 1);
}

#[test]
#[allow(clippy::float_cmp, reason = "Exact checked and assigned positions")]
fn held_candidate_accepts_input_once_without_a_send_or_extra_budget() {
    let start = Instant::now();
    let mut session = setup(start).with_gate(Some(spacing_gate(Duration::from_millis(280))));
    let first = start + Duration::from_millis(300);
    let still = request(first, 0.0);
    session
        .send_move_sample(still.as_ref(), first, |_| Ok(()))
        .unwrap();
    let now = first + Duration::from_millis(100);
    let next = request(now, 0.0);
    let prepared = session
        .prepare_move_sample(next.stamp, &next.command, now)
        .unwrap();
    assert!(matches!(prepared.release, Release::Hold));
    assert_eq!(prepared.sample.position, next.command.position);
    prepared
        .submit(|_| panic!("held sample must not send"))
        .unwrap();
    assert_eq!(session.counter.entries(), 1);
    assert_eq!(session.last_sent, first);
    assert!(session
        .send_move_sample(next.as_ref(), now, |_| panic!("duplicate input stamp"))
        .is_err());
}

#[test]
#[allow(clippy::float_cmp, reason = "Exact checked and assigned positions")]
fn failed_prepared_send_preserves_motion_without_undoing_external_effects() {
    let start = Instant::now();
    let now = start + Duration::from_millis(100);
    let mut session = setup(start);
    let motion = request(now, 0.5);
    let mut external_effects = Vec::new();
    assert!(session
        .send_move_sample(motion.as_ref(), now, |sample| {
            external_effects.push(sample.position);
            anyhow::bail!("synthetic terminal execution failure")
        })
        .is_err());
    assert_eq!(external_effects, [motion.command.position]);
    assert_eq!(session.position(), Position::default());
    assert_eq!(session.counter.entries(), 0);
    assert_eq!(session.last_sent, start);
    // Test-only inspection of preserved state; session-level execution errors
    // may still require terminal teardown rather than a production retry.
    session
        .send_move_sample(motion.as_ref(), now, |sample| {
            assert_eq!(sample.sequence, 0);
            Ok(())
        })
        .unwrap();
}

#[test]
fn run_speed_multiplier_changes_the_worker_budget_until_reset() {
    use crate::movement::MovementOptions;

    let start = Instant::now();
    let now = start + Duration::from_millis(100);
    assert_eq!(RunSpeedMultiplier::default().percent(), 100);
    assert!(RunSpeedMultiplier::from_percent(99).is_none());
    assert!(RunSpeedMultiplier::from_percent(141).is_none());
    assert!(RunSpeedMultiplier::from_percent(u16::MAX).is_none());

    // The host's 6 units/second forward grant covers these distances in 100 ms.
    for (percent, distance) in [(100, 0.60), (110, 0.66), (120, 0.72), (140, 0.84)] {
        let mut session = setup(start);
        session
            .set_options(
                MovementOptions {
                    run_speed_multiplier: RunSpeedMultiplier::from_percent(percent).unwrap(),
                    ..Default::default()
                },
                start,
            )
            .unwrap();
        assert!(session
            .send_move(request(now, distance + 0.02).as_ref(), now, |_| panic!(
                "over budget"
            ))
            .is_err());
        session
            .send_move(request(now, distance).as_ref(), now, |_| Ok(()))
            .unwrap();
        session
            .set_options(MovementOptions::default(), now)
            .unwrap();
        let later = now + Duration::from_millis(100);
        assert!(session
            .send_move(request(later, distance + 0.65).as_ref(), later, |_| panic!(
                "over reset budget"
            ))
            .is_err());
        session
            .send_move(request(later, distance + 0.60).as_ref(), later, |_| Ok(()))
            .unwrap();
    }
}

#[test]
fn changing_run_speed_keeps_the_moving_sample_and_its_send_deadline() {
    use crate::movement::MovementOptions;

    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut session = setup(start).with_gate(Some(spacing_gate(Duration::from_millis(280))));
    session
        .set_options(
            MovementOptions {
                run_speed_multiplier: RunSpeedMultiplier::MAX,
                ..Default::default()
            },
            start,
        )
        .unwrap();
    session
        .send_move_sample(request(at(300), 0.5).as_ref(), at(300), |_| Ok(()))
        .unwrap();
    session
        .send_move_sample(request(at(400), 1.3).as_ref(), at(400), |_| {
            panic!("moving sample bypassed pacing")
        })
        .unwrap();
    let held = session.held.unwrap();
    assert!(MotionSession::moving_update(&held));
    session
        .set_options(MovementOptions::default(), at(450))
        .unwrap();
    assert!(session.moving);
    assert_eq!(session.held, Some(held));
    assert!(!session
        .tick_sample(at(579), |_| panic!("speed change bypassed pacing"))
        .unwrap());
    assert!(session
        .tick_sample(at(581), |sample| {
            assert_eq!(*sample, held);
            Ok(())
        })
        .unwrap());

    // 50 ms at the faster option and 150 without it: 0.42 and 0.90.
    let now = at(600);
    assert!(session
        .send_move_sample(request(now, 1.3 + 1.34).as_ref(), now, |_| panic!(
            "old speed budget"
        ))
        .is_err());
    session
        .send_move_sample(request(now, 2.5).as_ref(), now, |_| {
            panic!("next moving sample bypassed pacing")
        })
        .unwrap();
    assert!(MotionSession::moving_update(&session.held.unwrap()));
    session
        .set_options(
            MovementOptions {
                fly: true,
                ..Default::default()
            },
            at(610),
        )
        .unwrap();
    assert!(!session.moving);
    assert!(!MotionSession::moving_update(&session.held.unwrap()));
}

#[test]
fn the_run_speed_multiplier_scales_flight_travel_only_horizontally() {
    use crate::movement::MovementOptions;

    let start = Instant::now();
    let now = start + Duration::from_millis(100);
    let mut session = setup(start);
    session
        .set_options(
            MovementOptions {
                run_speed_multiplier: RunSpeedMultiplier::MAX,
                fly: true,
                ..Default::default()
            },
            start,
        )
        .unwrap();
    // At 6 units/s the horizontal limit is 0.84 and the vertical limit is 0.60.
    let mut flight = request(now, 0.8);
    flight.command.position.z = 0.8;
    let refused = session
        .send_move_sample(flight.as_ref(), now, |_| {
            panic!("boosted ascent escaped the vertical gate")
        })
        .unwrap_err();
    assert_eq!(
        refused.to_string(),
        "vertical motion requires a supported movement mode"
    );
    assert_eq!(session.position(), Position::default());
    flight.command.position.z = 0.6;
    session
        .send_move_sample(flight.as_ref(), now, |sample| {
            assert_eq!(sample.position, flight.command.position);
            Ok(())
        })
        .unwrap();
    assert_eq!(session.position(), flight.command.position);
}

#[test]
fn flying_changes_only_the_vertical_gate_and_still_needs_current_valid_motion() {
    let start = Instant::now();
    let now = start + Duration::from_millis(100);
    let mut proposal = request(now, 0.0);
    proposal.command.position.z = 2.5;
    let mut session = setup(start);
    let mut calibration = session.calibration().unwrap();
    calibration.units_per_second = 30.0;
    session.calibrate(calibration, start).unwrap();
    assert!(session
        .send_move(proposal.as_ref(), now, |_| Ok(()))
        .is_err());
    session
        .set_options(
            super::super::MovementOptions {
                fly: true,
                ..Default::default()
            },
            start,
        )
        .unwrap();
    let mut foreign = proposal.clone();
    foreign.stamp.session_id = 99;
    assert!(session
        .send_move(foreign.as_ref(), now, |_| Ok(()))
        .is_err());
    let mut excessive = proposal.clone();
    excessive.command.position.z = 3.1;
    assert!(session
        .send_move(excessive.as_ref(), now, |_| Ok(()))
        .is_err());
    let mut invalid = proposal.clone();
    invalid.command.position.z = f32::NAN;
    assert!(session
        .send_move(invalid.as_ref(), now, |_| Ok(()))
        .is_err());
    session.guard.bounds = Some(super::super::MovementBounds::new([-1.0; 3], [1.0; 3]).unwrap());
    assert!(session
        .send_move(proposal.as_ref(), now, |_| Ok(()))
        .is_err());
    session.guard.bounds = None;
    session
        .send_move(proposal.as_ref(), now, |_| Ok(()))
        .unwrap();
    let later = now + Duration::from_millis(100);
    let mut descent = request(later, 0.0);
    descent.command.position.z = 0.0;
    session
        .send_move(descent.as_ref(), later, |_| Ok(()))
        .unwrap();
    session.withdraw();
    let mut no_speed = request(later + Duration::from_millis(100), 0.0);
    no_speed.command.position.z = 1.0;
    assert!(session
        .send_move(no_speed.as_ref(), no_speed.stamp.created, |_| Ok(()))
        .is_err());
}

#[test]
fn caller_stamped_options_preserve_same_frame_motion_without_idle_credit() {
    let start = Instant::now();
    let caller = start + Duration::from_millis(100);
    let processing = caller + Duration::from_millis(25);
    let mut session = setup(start);
    let options = super::super::MovementOptions {
        run_speed_multiplier: RunSpeedMultiplier::from_percent(110).unwrap(),
        ..Default::default()
    };
    // A sample made before a change that comes after it still counts, unless
    // the change is of what the player may do.
    let before = request(caller.checked_sub(Duration::from_millis(1)).unwrap(), 0.2);
    for (fly, counts) in [(false, true), (true, false)] {
        let mut other = setup(start);
        other
            .set_options(super::super::MovementOptions { fly, ..options }, caller)
            .unwrap();
        let sent = other.send_move(before.as_ref(), processing, |_| Ok(()));
        assert_eq!(sent.is_ok(), counts, "fly {fly}");
    }
    session.set_options(options, caller).unwrap();
    session
        .send_move(request(caller, 0.65).as_ref(), processing, |_| Ok(()))
        .unwrap();
    assert!(session
        .set_options(
            super::super::MovementOptions::default(),
            caller.checked_sub(Duration::from_millis(1)).unwrap()
        )
        .is_err());
    let later = caller + Duration::from_millis(100);
    assert!(session
        .send_move(
            request(later, 1.4).as_ref(),
            processing + Duration::from_millis(100),
            |_| Ok(())
        )
        .is_err());
    assert_eq!(session.position().x, 0.65);
}

#[test]
fn a_boosted_forward_step_can_finish_as_a_fall_within_the_same_budget() {
    let start = Instant::now();
    let now = start + Duration::from_millis(100);
    let mut fall = request(now, 0.84);
    fall.command.mode = MovementMode::Fall;
    fall.command.position.z = -0.5;
    let mut session = setup(start).with_falls(true);
    assert!(session
        .send_move(fall.as_ref(), now, |_| panic!(
            "unboosted fall exceeded its budget"
        ))
        .is_err());
    session
        .set_options(
            super::super::MovementOptions {
                run_speed_multiplier: RunSpeedMultiplier::MAX,
                ..Default::default()
            },
            start,
        )
        .unwrap();
    let mut too_far = fall.clone();
    too_far.command.position.x = 0.87;
    assert!(session
        .send_move(too_far.as_ref(), now, |_| panic!(
            "boosted fall exceeded its budget"
        ))
        .is_err());
    session.send_move(fall.as_ref(), now, |_| Ok(())).unwrap();
    assert_eq!(session.position(), fall.command.position);
}

#[test]
fn swim_budget_is_three_dimensional_and_vertical_strokes_are_voluntary() {
    let start = Instant::now();
    let now = start + Duration::from_millis(100);
    let mut proposal = request(now, 0.0);
    proposal.command.mode = MovementMode::Swim;
    proposal.command.position.z = -0.08;

    let mut session = setup(start);
    assert!(session
        .send_move_sample(proposal.as_ref(), now, |_| panic!("ungranted stroke"))
        .is_err());
    let mut session = session.with_swimming(true);
    assert!(
        !session.is_passive(proposal.as_ref()),
        "a dive is not gravity"
    );
    proposal.command.position.x = 0.08;
    assert!(session
        .send_move_sample(proposal.as_ref(), now, |_| panic!(
            "axes exceed the shared budget"
        ))
        .is_err());
    assert_eq!(session.position(), Position::default());

    proposal.command.position.x = 0.0;
    assert!(session
        .send_move_sample(proposal.as_ref(), now, |_| anyhow::bail!(
            "failed transport"
        ))
        .is_err());
    assert_eq!(session.position(), Position::default());
    session
        .send_move_sample(proposal.as_ref(), now, |sample| {
            assert_eq!(sample.position, proposal.command.position);
            assert!((sample.delta[2] + 0.04).abs() < 1e-6);
            assert_eq!(sample.animation, 0);
            assert_eq!(sample.packet()?.body.len(), 36);
            Ok(())
        })
        .unwrap();
    assert!(session.stop_pending(), "vertical motion requires a stop");
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One chronological trace checks accept, rejection, correction, and rearm"
)]
fn shoreline_replays_wet_and_dry_frames_without_borrowing_from_another_sample() {
    use crate::movement::{
        ShorelineFrame, ShorelineStroke, ShorelineTrace, ShorelineVelocity, SHORELINE_FRAMES,
    };

    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut session = setup(start)
        .with_swimming(true)
        .with_heading_snapshots(true)
        .with_jump(Some((44.55, 160.0)));
    let grant = session.calibration().unwrap().units_per_second;
    let swim = Stamp {
        session_id: 11,
        created: at(100),
    }
    .on(MovementRequest::new(
        MovementMode::Swim,
        Position::default(),
    ));
    let make = |start, finish, times: &[ShorelineFrame]| {
        let mut frames = [ShorelineFrame::EMPTY; SHORELINE_FRAMES];
        frames[..times.len()].copy_from_slice(times);
        MovementMode::Shoreline(ShorelineTrace {
            start,
            finish,
            frames,
        })
    };
    let wet = ShorelineFrame::new(16, true, false, ShorelineStroke::new([0.0, 0.9, 0.4])).unwrap();
    let turned =
        ShorelineFrame::new(16, true, false, ShorelineStroke::new([0.9, 0.0, -0.4])).unwrap();
    let released = ShorelineFrame::new(0, true, false, ShorelineStroke::default()).unwrap();
    let dry = ShorelineFrame::new(7, false, false, ShorelineStroke::default()).unwrap();
    let mut physics = ShorelineVelocity::start(0.0);
    physics.advance(wet, grant, 160.0);
    let ([x, y], z) = physics.travel(wet);
    let proposal = Stamp {
        session_id: 11,
        created: at(200),
    }
    .on(MovementRequest::new(
        make(true, false, &[wet]),
        Position {
            x,
            y,
            z,
            ..Position::default()
        },
    ));
    assert!(session
        .send_move_sample(proposal.as_ref(), at(200), |_| panic!("start without swim"))
        .is_err());
    session
        .send_move_sample(swim.as_ref(), at(100), |_| Ok(()))
        .unwrap();
    // A frame longer than the bound cannot be built at all.
    assert!(ShorelineFrame::new(51, true, false, ShorelineStroke::new([0.0, 0.9, 0.4])).is_none());
    // A start must be one wet, upward frame.
    let level =
        ShorelineFrame::new(16, true, false, ShorelineStroke::new([0.0, 1.0, 0.0])).unwrap();
    for bad in [
        make(true, false, &[level]),
        make(true, false, &[dry]),
        make(true, false, &[wet, wet]),
    ] {
        let request = Stamp {
            session_id: 11,
            created: at(200),
        }
        .on(MovementRequest::new(bad, Position::default()));
        assert!(session
            .send_move_sample(request.as_ref(), at(200), |_| panic!("bad start frame"))
            .is_err());
    }
    // Motion beyond the replayed travel is refused on every axis. Shorter
    // motion inside the box stays allowed: collision may stop a frame early.
    let travel = proposal.command.position;
    for (x, y, z) in [
        (travel.x + 0.5, travel.y, travel.z),
        (travel.x, travel.y + 0.5, travel.z),
        (travel.x, travel.y, travel.z + 0.5),
        (travel.x, travel.y, -0.5),
    ] {
        let beyond = Position { x, y, z, ..travel };
        let request = Stamp {
            session_id: 11,
            created: at(200),
        }
        .on(MovementRequest::new(proposal.command.mode, beyond));
        assert!(session
            .send_move_sample(request.as_ref(), at(200), |_| panic!(
                "beyond replayed travel"
            ))
            .is_err());
    }
    assert_eq!(session.position(), swim.command.position);
    assert!(session
        .send_move_sample(proposal.as_ref(), at(200), |_| anyhow::bail!("transport"))
        .is_err());
    assert_eq!(session.position(), swim.command.position);
    session
        .send_move_sample(proposal.as_ref(), at(200), |packet| {
            assert!((packet.delta[2] - physics.vertical).abs() < 1e-6);
            assert_eq!(packet.packet()?.body.len(), 36);
            Ok(())
        })
        .unwrap();

    let old_position = session.position();
    let mut too_long = Stamp {
        session_id: 11,
        created: at(300),
    }
    .on(MovementRequest::new(
        make(false, false, &[wet; 7]),
        old_position,
    ));
    assert!(session
        .send_move_sample(too_long.as_ref(), at(300), |_| panic!("borrowed time"))
        .is_err());
    too_long.stamp.session_id = 12;
    assert!(session
        .send_move_sample(too_long.as_ref(), at(300), |_| panic!("other admission"))
        .is_err());

    let mut next = old_position;
    let frames = [turned, released, dry, dry];
    for frame in frames {
        physics.advance(frame, grant, 160.0);
        let ([x, y], z) = physics.travel(frame);
        next.x += x;
        next.y += y;
        next.z += z;
    }
    assert!(next.x > old_position.x);
    next.heading = 128.0;
    let mut continued = Stamp {
        session_id: 11,
        created: at(300),
    }
    .on(MovementRequest::new(make(false, false, &frames), next));
    continued.command.heading = HeadingUpdate::Snapshot;
    session
        .send_move_sample(continued.as_ref(), at(300), |packet| {
            assert_eq!(packet.position.heading, 128.0);
            assert_eq!(
                packet.delta,
                [
                    physics.horizontal[0],
                    physics.horizontal[1],
                    physics.vertical,
                ]
            );
            Ok(())
        })
        .unwrap();
    let swim = Stamp {
        session_id: 11,
        created: at(400),
    }
    .on(MovementRequest::new(MovementMode::Swim, next));
    session
        .send_move_sample(swim.as_ref(), at(400), |_| Ok(()))
        .unwrap();
    let early = Stamp {
        session_id: 11,
        created: at(500),
    }
    .on(MovementRequest::new(proposal.command.mode, next));
    assert!(session
        .send_move_sample(early.as_ref(), at(500), |_| panic!("cooldown bypass"))
        .is_err());

    let mut corrected = setup(start)
        .with_swimming(true)
        .with_jump(Some((44.55, 160.0)));
    let calibration = corrected.calibration().unwrap();
    let initial = Stamp {
        session_id: 11,
        created: at(100),
    }
    .on(MovementRequest::new(
        MovementMode::Swim,
        Position::default(),
    ));
    corrected
        .send_move_sample(initial.as_ref(), at(100), |_| Ok(()))
        .unwrap();
    corrected
        .send_move_sample(proposal.as_ref(), at(200), |_| Ok(()))
        .unwrap();
    corrected.correct(next, at(250)).unwrap();
    corrected.calibrate(calibration, at(250)).unwrap();
    let stale = Stamp {
        session_id: 11,
        created: at(350),
    }
    .on(MovementRequest::new(make(false, true, &[dry]), next));
    assert!(corrected
        .send_move_sample(stale.as_ref(), at(350), |_| panic!(
            "correction retained arc"
        ))
        .is_err());
}

#[test]
fn correction_drops_held_swim_and_requires_a_new_grant_and_input() {
    let start = Instant::now();
    let stroke = start + Duration::from_millis(100);
    let correction = start + Duration::from_millis(200);
    let stop = start + Duration::from_millis(300);
    let later = start + Duration::from_millis(600);
    let mut session = setup(start)
        .with_swimming(true)
        .with_gate(Some(spacing_gate(Duration::from_millis(280))));
    let calibration = session.calibration().unwrap();
    let mut old = request(stroke, 0.0);
    old.command.mode = MovementMode::Swim;
    old.command.position.z = 0.08;
    session
        .send_move_sample(old.as_ref(), stroke, |_| panic!("stroke bypassed pacing"))
        .unwrap();
    let placed = Position {
        x: 25.0,
        z: -12.0,
        ..Position::default()
    };
    session.correct(placed, correction).unwrap();
    assert!(session
        .tick_sample(stop, |sample| {
            assert_eq!(sample.position, placed);
            assert_eq!(sample.delta, [0.0; 3]);
            Ok(())
        })
        .unwrap());
    let mut fresh = Stamp {
        session_id: 11,
        created: later,
    }
    .on(MovementRequest::new(MovementMode::Swim, placed));
    fresh.command.position.z += 0.08;
    assert!(session
        .send_move_sample(fresh.as_ref(), later, |_| panic!(
            "correction did not revoke input"
        ))
        .is_err());
    session.calibrate(calibration, correction).unwrap();
    assert!(session
        .send_move_sample(old.as_ref(), correction, |_| panic!(
            "replayed a pre-correction stroke"
        ))
        .is_err());
    assert!(session
        .send_move_sample(fresh.as_ref(), later, |sample| {
            assert_eq!(sample.position, fresh.command.position);
            assert!(sample.delta[2] > 0.0);
            Ok(())
        })
        .is_ok());
}

#[test]
fn titanium_counter_carries_its_frames_and_earlier_updates_from_each_admission() {
    use crate::movement::TITANIUM_UPDATE_COUNTER;
    let titanium = |start: Instant| titanium_flagged(start).with_counter(TITANIUM_UPDATE_COUNTER);
    let sent = |motion: &mut MotionSession, at: Instant, x: f32| {
        let mut counter = None;
        let mut turn = request(at, x);
        turn.command.position.heading = motion.position().heading + 3.0;
        motion
            .send_move_sample(turn.as_ref(), at, |sample| {
                counter = Some(sample.sequence);
                Ok(())
            })
            .unwrap();
        counter
    };
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut motion = titanium(start);
    // 300 ms is 19 frames at 65 a second; no update has gone out yet.
    assert_eq!(sent(&mut motion, at(300), 0.5), Some(19));
    // 600 ms is 39 frames, and the first update recorded one entry.
    assert_eq!(sent(&mut motion, at(600), 1.0), Some(40));
    // A held update takes the counter as it goes out, not as it was held.
    assert_eq!(sent(&mut motion, at(700), 1.2), None);
    let mut ticked = None;
    assert!(motion
        .tick_sample(at(900), |sample| {
            ticked = Some(sample.sequence);
            Ok(())
        })
        .unwrap());
    assert_eq!(ticked, Some(58 + 2));
    // A failed send records nothing. Each turn crosses the native heading
    // threshold, so these updates are due independently of the 1 s tick.
    let mut failed = request(at(1200), 1.4);
    failed.command.position.heading = motion.position().heading + 3.0;
    assert!(motion
        .send_move_sample(failed.as_ref(), at(1200), |_| {
            anyhow::bail!("synthetic transport failure")
        })
        .is_err());
    assert_eq!(sent(&mut motion, at(1200), 1.4), Some(78 + 3));

    // A new admission starts again from 0.
    let readmitted = at(5000);
    let mut motion = titanium(readmitted);
    assert_eq!(
        sent(&mut motion, readmitted + Duration::from_millis(300), 0.5),
        Some(19)
    );
}

#[test]
fn titanium_counter_records_the_pad_region_and_its_warp() {
    use crate::{movement::TITANIUM_UPDATE_COUNTER, zoning::LocalPad};
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut motion = titanium_flagged(start).with_counter(TITANIUM_UPDATE_COUNTER);
    motion
        .send_move_sample(request(at(300), 0.5).as_ref(), at(300), |_| Ok(()))
        .unwrap();
    let entry = motion.position();
    let landing = Position {
        x: -20.0,
        z: 6.0,
        ..entry
    };
    let mut reported = None;
    let revision = motion
        .cross_pad(LocalPad::new(entry, landing), at(400), at(400), |sample| {
            reported = Some(sample.sequence);
            Ok(())
        })
        .unwrap();
    // 26 frames, the first update's entry, the region's two and the warp's
    // entry at the old place.
    assert_eq!(reported, Some(26 + 1 + 2 + 1));
    assert!(!motion
        .tick_sample(at(1301), |_| panic!("raw landing escaped"))
        .unwrap());
    motion
        .finish_pad(
            11,
            revision,
            crate::zoning::PadArrivalStep {
                floor: None,
                stand_height: 3.75,
                vertical_speed: 0.0,
            },
            at(1301),
            at(1301),
        )
        .unwrap();
    let mut landed = None;
    assert!(motion
        .tick_sample(at(1301), |sample| {
            assert_eq!(sample.position, landing);
            landed = Some(sample.sequence);
            Ok(())
        })
        .unwrap());
    // 84 frames, and the entry report's own entry and the landing's.
    assert_eq!(landed, Some(84 + 4 + 2));
}

pub(super) fn titanium_flagged(start: Instant) -> MotionSession {
    setup(start).with_gate(Some(UpdateGate::Flagged {
        pack: |sample| sample.packet(),
        rule: crate::movement::TITANIUM_FLAGS,
    }))
}

/// As [`passes`], with the host's request built by `make` at each step.
fn titanium_passes(
    session: &mut MotionSession,
    start: Instant,
    steps: std::ops::RangeInclusive<u64>,
    make: impl Fn(u64, Instant) -> Option<Stamped<MovementRequest>>,
) -> Vec<(u64, u16)> {
    let mut sent = Vec::new();
    for step in steps {
        let now = start + Duration::from_millis(step * 100);
        if let Some(request) = make(step, now) {
            session
                .send_move_sample(request.as_ref(), now, |sample| {
                    sent.push((step * 100, sample.sequence));
                    Ok(())
                })
                .unwrap();
        }
        let mut ticked = None;
        if session
            .tick_sample(now, |sample| {
                sample.packet()?;
                ticked = Some(sample.sequence);
                Ok(())
            })
            .unwrap()
        {
            sent.push((step * 100, ticked.unwrap()));
        }
    }
    sent
}

fn times(sent: &[(u64, u16)]) -> Vec<u64> {
    sent.iter().map(|(at, _)| *at).collect()
}

#[test]
fn titanium_flag_sends_a_steady_run_once_a_second_and_a_turn_more_often() {
    let start = Instant::now();
    let mut session = titanium_flagged(start);
    // Running straight at 5 units a second: the start's speed change goes
    // out more than 280 ms after admission, then only the 1 s tick.
    #[allow(clippy::cast_precision_loss)]
    let sent = titanium_passes(&mut session, start, 1..=25, |step, now| {
        Some(request(now, step as f32 * 0.5))
    });
    assert_eq!(times(&sent), [300, 1200, 2300]);

    // Turning 4 units a step: each turn of 2 or more marks one due, and it
    // goes out more than 280 ms after the last.
    let mut session = titanium_flagged(start);
    #[allow(clippy::cast_precision_loss)]
    let sent = titanium_passes(&mut session, start, 1..=12, |step, now| {
        let mut turn = request(now, 0.0);
        turn.command.position.heading = step as f32 * 4.0;
        Some(turn)
    });
    assert_eq!(times(&sent), [300, 600, 900, 1200]);
}

#[test]
fn titanium_a_stall_mid_run_sends_no_stop_and_the_run_goes_on_by_the_tick() {
    let start = Instant::now();
    let mut session = titanium_flagged(start);
    let mut sent = Vec::new();
    let mut x = 0.0;
    // Running 0.5 a step, with no input from 900 ms to 1300 ms: the host
    // stalled, as a locked desktop stalls a client's frames, and goes on
    // from where it was.
    for step in 1..=25_u64 {
        let now = start + Duration::from_millis(step * 100);
        if !(9..=13).contains(&step) {
            x += 0.5;
            let moved = request(now, x);
            session
                .send_move_sample(moved.as_ref(), now, |sample| {
                    sent.push((step * 100, sample.animation));
                    Ok(())
                })
                .unwrap();
        }
        session
            .tick_sample(now, |sample| {
                sent.push((step * 100, sample.animation));
                Ok(())
            })
            .unwrap();
    }
    // No still went out: the tick in the gap sends the last move held, and
    // the run goes on by the 1 s tick, not by a speed change from a stop.
    assert_eq!(sent, [(300, 12), (1200, 12), (2300, 12)]);
    assert!(session.stop_pending());
}

#[test]
fn titanium_flag_heading_wraps_and_drift_adds_up_from_the_last_flagged_value() {
    use crate::movement::{gate::Flags, TITANIUM_FLAGS};
    let start = Instant::now();
    let sample = |heading: f32| PositionPacket {
        spawn_id: 7,
        sequence: 0,
        position: Position {
            heading,
            ..Position::default()
        },
        delta: [0.0; 3],
        animation: 0,
        delta_heading: 0,
    };
    let mut flags = Flags::default();
    // The first observation is the tick's; 0 to 510 is a turn of 2 back
    // across the wrap, not 510.
    flags.observe(&sample(510.0), start, &TITANIUM_FLAGS, false);
    assert!(flags.release_frozen(Duration::from_secs(1), Duration::ZERO));
    flags.observe(&sample(511.0), start, &TITANIUM_FLAGS, false);
    assert!(!flags.release_frozen(Duration::from_secs(1), Duration::ZERO));
    // 510 to 0 is a turn of 2 forward across the wrap.
    flags.observe(&sample(0.0), start, &TITANIUM_FLAGS, false);
    assert!(flags.release_frozen(Duration::from_secs(1), Duration::ZERO));
    // Three drifts of 0.75 add up from the last flagged heading.
    for (heading, due) in [(0.75, false), (1.5, false), (2.25, true)] {
        flags.observe(&sample(heading), start, &TITANIUM_FLAGS, false);
        assert_eq!(
            flags.release_frozen(Duration::from_secs(1), Duration::ZERO),
            due
        );
    }
    // The speed is tracked apart: 8 in the field is 0.2 of the speed.
    for (animation, due) in [(7, false), (8, true), (15, false), (16, true)] {
        let moving = PositionPacket {
            animation,
            ..sample(2.25)
        };
        flags.observe(&moving, start, &TITANIUM_FLAGS, false);
        assert_eq!(
            flags.release_frozen(Duration::from_secs(1), Duration::ZERO),
            due
        );
    }
}

#[test]
fn titanium_flag_sends_strafing_and_a_jump_more_often_than_the_tick() {
    let start = Instant::now();
    let mut session = MotionSession::new(11, 7, Position::default(), start)
        .unwrap()
        .with_gate(Some(UpdateGate::Flagged {
            pack: |sample| sample.packet(),
            rule: crate::movement::TITANIUM_FLAGS,
        }));
    session
        .calibrate(
            MotionCalibration {
                swim_backward_units_per_second: None,
                swim: None,
                diagonal: DiagonalRates::default(),
                walk: None,
                strafe: Some(StrafeCalibration {
                    units_per_second: 6.0,
                    velocity_scale: 0.05,
                    animation: 12,
                    walk_units_per_second: None,
                }),
                backward: None,
                units_per_second: 6.0,
                velocity_scale: 0.05,
                animation: 12,
            },
            start,
        )
        .unwrap();
    // A strafe at a steady speed: every sample marks one due.
    #[allow(clippy::cast_precision_loss)]
    let sent = titanium_passes(&mut session, start, 1..=12, |step, now| {
        Some(
            Stamp {
                session_id: 11,
                created: now,
            }
            .on(MovementRequest::new(
                MovementMode::Strafe(crate::movement::Pace::Run),
                Position {
                    y: step as f32 * 0.5,
                    ..Position::default()
                },
            )),
        )
    });
    assert_eq!(times(&sent), [300, 600, 900, 1200]);

    // A steady run, then a jump at 1500 ms: it goes out at once.
    let mut session = titanium_flagged(start).with_jump(Some((44.55, 400.0)));
    #[allow(clippy::cast_precision_loss)]
    let sent = titanium_passes(&mut session, start, 1..=16, |step, now| {
        Some(request(now, step as f32 * 0.5))
    });
    assert_eq!(times(&sent), [300, 1200]);
    session.jumped();
    let now = start + Duration::from_millis(1700);
    let mut jumped = false;
    session
        .send_move_sample(request(now, 8.5).as_ref(), now, |_| {
            jumped = true;
            Ok(())
        })
        .unwrap();
    assert!(jumped);
}

#[test]
fn titanium_frozen_sends_from_the_tick_with_the_last_counter_and_a_stun_sends_nothing() {
    use crate::movement::{Hold, TITANIUM_UPDATE_COUNTER};
    let start = Instant::now();
    let mut session = titanium_flagged(start).with_counter(TITANIUM_UPDATE_COUNTER);
    // One ordinary update first, at 300 ms: 19 frames.
    let sent = titanium_passes(&mut session, start, 1..=3, |step, now| {
        (step == 1).then(|| request(now, 0.5))
    });
    assert_eq!(sent, [(300, 19)]);
    session.set_hold(Hold::Frozen);
    let sent = titanium_passes(&mut session, start, 4..=40, |_, _| None);
    // Only the tick marks one due, more than 560 ms after the last update,
    // and each repeats the last counter written without recording one.
    assert_eq!(sent, [(1200, 19), (2300, 19), (3400, 19)]);
    // Unfrozen, the frames counted all along: 4,500 ms is 292 frames, and
    // the frozen updates recorded nothing.
    session.set_hold(Hold::None);
    let sent = titanium_passes(&mut session, start, 45..=45, |_, now| {
        Some(request(now, 1.0))
    });
    assert_eq!(sent, [(4500, 292 + 1)]);

    // Stunned and not frozen: nothing goes out, not even the tick's.
    session.set_hold(Hold::Stunned);
    assert_eq!(
        titanium_passes(&mut session, start, 46..=80, |_, _| None),
        []
    );
}

#[test]
fn titanium_backs_up_in_water_at_its_rate_and_on_land_at_once_again() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut session = MotionSession::new(11, 7, Position::default(), start)
        .unwrap()
        .with_swimming(true);
    session
        .calibrate(
            MotionCalibration {
                diagonal: DiagonalRates::default(),
                walk: None,
                strafe: None,
                backward: Some(BackwardCalibration {
                    units_per_second: 6.0,
                    velocity_scale: 0.05,
                    animation: -12,
                }),
                units_per_second: 6.0,
                velocity_scale: 0.05,
                animation: 12,
                // Unbuffed: no backing up in water.
                swim_backward_units_per_second: Some(0.0),
                swim: None,
            },
            start,
        )
        .unwrap();
    let to = |mode, y: f32, ms| {
        Stamp {
            session_id: 11,
            created: at(ms),
        }
        .on(MovementRequest::new(
            mode,
            Position {
                y,
                ..Position::default()
            },
        ))
    };
    // Heading 0 faces +y. Swimming forward is fine; backing into the water
    // from land takes the water's rate at once.
    session
        .send_move_sample(to(MovementMode::Swim, 0.05, 100).as_ref(), at(100), |_| {
            Ok(())
        })
        .unwrap();
    let refused = session
        .send_move_sample(to(MovementMode::Swim, 0.0, 200).as_ref(), at(200), |_| {
            panic!("backing up in water without a buff")
        })
        .unwrap_err();
    assert!(
        refused.to_string().contains("backing up in water"),
        "{refused}"
    );
    // A swim stroke that only sinks or rises still goes.
    let mut sink = to(MovementMode::Swim, 0.05, 200);
    sink.command.position.z = -0.05;
    session
        .send_move_sample(sink.as_ref(), at(200), |_| Ok(()))
        .unwrap();
    // Backing out of the water onto land resumes the land rate at once.
    let mut ashore = to(MovementMode::Backward, -0.2, 300);
    ashore.command.position.z = -0.05;
    session
        .send_move_sample(ashore.as_ref(), at(300), |_| Ok(()))
        .unwrap();
    // And back into the water, the water's rate again.
    let mut wet = to(MovementMode::Swim, -0.25, 400);
    wet.command.position.z = -0.05;
    let refused = session
        .send_move_sample(wet.as_ref(), at(400), |_| panic!("backing into water"))
        .unwrap_err();
    assert!(
        refused.to_string().contains("backing up in water"),
        "{refused}"
    );
    // With a buff's rate, backing up in water goes, within the water's share.
    let mut buffed = session.calibration().unwrap();
    buffed.swim_backward_units_per_second = Some(6.0);
    session.calibrate(buffed, at(400)).unwrap();
    let share = super::super::swim_speed(6.0) * 0.1;
    let mut back = to(MovementMode::Swim, -0.2 - share, 500);
    back.command.position.z = -0.05;
    session
        .send_move_sample(back.as_ref(), at(500), |_| Ok(()))
        .unwrap();
}

fn slower(units_per_second: f32) -> MotionCalibration {
    MotionCalibration {
        swim_backward_units_per_second: None,
        swim: None,
        diagonal: DiagonalRates::default(),
        walk: None,
        strafe: None,
        backward: None,
        units_per_second,
        velocity_scale: 0.05,
        animation: 12,
    }
}

fn ms(start: Instant, millis: u64) -> Instant {
    start + Duration::from_millis(millis)
}

fn sends(session: &mut MotionSession, created: Instant, x: f32) -> bool {
    session
        .send_move(request(created, x).as_ref(), created, |_| Ok(()))
        .is_ok()
}

#[test]
fn a_speed_change_in_place_bounds_each_span_at_its_own_speed() {
    // Run 2026-11-11 rows 4 and 5: each change of speed reset the guard's
    // stamps, so the sample under way was refused and the player held.
    let start = Instant::now();
    let mut session = setup(start);
    assert!(sends(&mut session, ms(start, 100), 0.6));
    session.calibrate(slower(3.0), ms(start, 150)).unwrap();
    // 50 ms at 6 and 50 ms at 3: 0.45, never the 0.6 the old speed allows.
    assert!(!sends(&mut session, ms(start, 200), 0.6 + 0.47));
    assert!(sends(&mut session, ms(start, 200), 0.6 + 0.44));
    // The change is spent: the next sample runs at 3 alone.
    assert!(!sends(&mut session, ms(start, 300), 1.04 + 0.32));
    assert!(sends(&mut session, ms(start, 300), 1.04 + 0.29));
}

#[test]
fn a_sample_made_before_a_change_is_neither_stale_nor_too_frequent() {
    let start = Instant::now();
    let mut session = setup(start);
    assert!(sends(&mut session, ms(start, 100), 0.6));
    session.calibrate(slower(3.0), ms(start, 170)).unwrap();
    // Made before the change and taken after it, it earns 60 ms at 6 alone.
    let made = ms(start, 160);
    assert!(session
        .send_move(request(made, 0.6 + 0.38).as_ref(), ms(start, 180), |_| Ok(
            ()
        ))
        .is_err());
    session
        .send_move(request(made, 0.6 + 0.35).as_ref(), ms(start, 180), |_| {
            Ok(())
        })
        .unwrap();
    // The next earns 10 ms at 6 and 60 at 3: 0.24. Made 60 ms after the
    // change, it is not too frequent.
    assert!(!sends(&mut session, ms(start, 230), 0.95 + 0.26));
    assert!(sends(&mut session, ms(start, 230), 0.95 + 0.23));
}

#[test]
fn two_changes_in_one_interval_each_count_for_their_own_span() {
    let start = Instant::now();
    let mut session = setup(start);
    assert!(sends(&mut session, ms(start, 100), 0.6));
    session.calibrate(slower(3.0), ms(start, 130)).unwrap();
    session.calibrate(slower(12.0), ms(start, 160)).unwrap();
    // 30 ms at 6, 30 at 3 and 40 at 12: 0.18 + 0.09 + 0.48 = 0.75.
    assert!(!sends(&mut session, ms(start, 200), 0.6 + 0.77));
    assert!(sends(&mut session, ms(start, 200), 0.6 + 0.74));
}

#[test]
fn a_root_earns_no_distance_but_takes_turns_and_keeps_what_came_before() {
    let start = Instant::now();
    let mut session = setup(start);
    assert!(sends(&mut session, ms(start, 100), 0.6));
    session.root(ms(start, 150)).unwrap();
    assert!(session.rooted());
    assert!(session.calibration().is_none());
    // The 50 ms before the root earn 0.3; the time rooted earns nothing.
    assert!(!sends(&mut session, ms(start, 200), 0.6 + 0.32));
    assert!(sends(&mut session, ms(start, 200), 0.6 + 0.29));
    // Rooted: a step is refused, a turn in place goes out at no speed.
    assert!(!sends(&mut session, ms(start, 300), 0.89 + 0.02));
    let mut turn = request(ms(start, 300), 0.89);
    turn.command.position.heading = 24.0;
    session
        .send_move(turn.as_ref(), ms(start, 300), |packet| {
            let body = &packet.body[..];
            assert_eq!(word(body, 20) & 0x3ff, 0, "no animation rooted");
            assert_ne!((word(body, 20) >> 10) & 0x3ff, 0, "the turn rate goes out");
            Ok(())
        })
        .unwrap();
    assert_eq!(session.position().heading, 24.0);
    // No jump while rooted, unless the generation's program allows one.
    assert!(session.check_jump().is_err());
}

#[test]
fn time_rooted_earns_nothing_when_the_root_ends_in_the_same_interval() {
    let start = Instant::now();
    let mut session = setup(start);
    assert!(sends(&mut session, ms(start, 100), 0.6));
    session.root(ms(start, 120)).unwrap();
    session.calibrate(slower(6.0), ms(start, 200)).unwrap();
    assert!(!session.rooted());
    // 20 ms at 6, 80 rooted, 50 at 6: 0.12 + 0.30 = 0.42.
    assert!(!sends(&mut session, ms(start, 250), 0.6 + 0.44));
    assert!(sends(&mut session, ms(start, 250), 0.6 + 0.41));
}

#[test]
fn a_withdrawal_or_correction_ends_a_root_and_resets_the_stamps() {
    let start = Instant::now();
    let mut session = setup(start).with_falls(true).with_rooted_jumps(true);
    session.root(ms(start, 50)).unwrap();
    session.check_jump().unwrap();
    session.withdraw();
    assert!(!session.rooted());
    assert!(session.check_jump().is_err());
    session.root(ms(start, 100)).unwrap();
    session
        .correct(Position::default(), ms(start, 150))
        .unwrap();
    assert!(!session.rooted());
    // A grant after the reset starts afresh from it.
    session.calibrate(slower(6.0), ms(start, 200)).unwrap();
    assert_eq!(session.guard.sampled, ms(start, 200));
}

#[test]
fn a_ducked_diagonal_takes_the_ducked_forward_rate_and_the_read_lateral() {
    // Read R28: ducked, a forward-plus-strafe sample goes forward at the
    // ducked rate (0.23 for a 0.46 walk) and sideways on half the raw run
    // base (0.35 for a 0.7 run), with no ducking factor on the sideways part.
    use crate::movement::{
        titanium_speeds, DiagonalAlong, GroundedDiagonal, SpeedState, StrafeSide,
    };
    let ducked = titanium_speeds(&SpeedState {
        run: 0.7,
        walk: 0.46,
        level: 50,
        hit_points: Some((500, 500)),
        rate: 0,
        weight: 0,
        capacity: 100,
        sneaking: false,
        ducking: true,
        zone_id: 1,
        swimming_skill: None,
    })
    .motion
    .unwrap();
    let start = Instant::now();
    let now = start + Duration::from_millis(100);
    let units = crate::movement::speeds::EQMAC_UNITS_PER_INPUT * 0.1;
    let (along, lateral) = (0.23 * units, 0.35 * units);
    let diagonal = |x: f32, y: f32| {
        let mut motion = request(now, x);
        motion.command.mode = MovementMode::GroundedDiagonal(GroundedDiagonal {
            along: DiagonalAlong::Run,
            side: StrafeSide::Right,
        });
        motion.command.position.y = y;
        motion
    };
    let fresh = || {
        let mut session = MotionSession::new(11, 7, Position::default(), start).unwrap();
        session.calibrate(ducked, start).unwrap();
        session
    };
    for over in [
        diagonal(-lateral, along * 1.05),
        diagonal(-lateral * 1.05, along),
    ] {
        assert!(fresh()
            .send_move_sample(over.as_ref(), now, |_| panic!("diagonal over the read"))
            .is_err());
    }
    fresh()
        .send_move_sample(
            diagonal(-lateral * 0.99, along * 0.99).as_ref(),
            now,
            |_| Ok(()),
        )
        .unwrap();
}

/// A Titanium swimmer's calibration at run 0.7, the given Swimming skill.
fn titanium_swimmer(skill: Option<u32>, zone_id: u16) -> MotionCalibration {
    crate::movement::titanium_speeds(&crate::movement::SpeedState {
        run: 0.7,
        walk: 0.46,
        level: 50,
        hit_points: Some((500, 500)),
        rate: 0,
        weight: 0,
        capacity: 100,
        sneaking: false,
        ducking: false,
        zone_id,
        swimming_skill: skill,
    })
    .motion
    .unwrap()
}

fn swimming_session(start: Instant, calibration: MotionCalibration) -> MotionSession {
    let mut session = MotionSession::new(11, 7, Position::default(), start)
        .unwrap()
        .with_swimming(true)
        .with_falls(true)
        .with_jump(Some((44.55, 160.0)));
    session.calibrate(calibration, start).unwrap();
    session
}

fn swim_to(
    position: Position,
    ms: u64,
    start: Instant,
    mode: MovementMode,
) -> Stamped<MovementRequest> {
    Stamp {
        session_id: 11,
        created: start + Duration::from_millis(ms),
    }
    .on(MovementRequest::new(mode, position))
}

#[test]
fn titanium_swim_speed_adds_the_skill_standing_and_not_sneaking() {
    use crate::movement::water::{LIQUID_5, LIQUID_5_POEARTHB};
    let skilled = titanium_swimmer(Some(100), 1).swim.unwrap();
    assert!((skilled.forward - 1.7).abs() < 1e-5, "{skilled:?}");
    assert!((skilled.walk - 1.46).abs() < 1e-5, "{skilled:?}");
    assert_eq!(skilled.backward, 0.0);
    assert_eq!(skilled.set, LIQUID_5);
    // 10 s units a second level, the program's steady state for WT water.
    assert!((skilled.caps().horizontal - 17.0).abs() < 1e-3);
    let unknown = titanium_swimmer(None, 1).swim.unwrap();
    assert!((unknown.forward - 0.7).abs() < 1e-5);
    assert_eq!(
        titanium_swimmer(None, 222).swim.unwrap().set,
        LIQUID_5_POEARTHB
    );
    let sneaking = crate::movement::titanium_speeds(&crate::movement::SpeedState {
        run: 0.7,
        walk: 0.46,
        level: 50,
        hit_points: Some((500, 500)),
        rate: 0,
        weight: 0,
        capacity: 100,
        sneaking: true,
        ducking: false,
        zone_id: 1,
        swimming_skill: Some(100),
    })
    .motion
    .unwrap()
    .swim
    .unwrap();
    assert!((sneaking.forward - 0.23).abs() < 1e-5, "{sneaking:?}");
    assert!(crate::movement::eqmac_speeds(&crate::movement::SpeedState {
        run: 0.7,
        walk: 0.46,
        level: 50,
        hit_points: Some((500, 500)),
        rate: 0,
        weight: 0,
        capacity: 100,
        sneaking: false,
        ducking: false,
        zone_id: 1,
        swimming_skill: Some(100),
    })
    .motion
    .unwrap()
    .swim
    .is_none());
}

#[test]
fn titanium_swim_bounds_each_axis_by_its_own_steady_rate() {
    let start = Instant::now();
    let calibration = titanium_swimmer(Some(100), 1);
    let caps = calibration.swim.unwrap().caps();
    let mut session = swimming_session(start, calibration);
    // Straight up: full horizontal and full rise at once, past what one
    // shared 3-axis budget would take.
    let up = Position {
        y: caps.horizontal * 0.1,
        z: caps.up * 0.1,
        ..Position::default()
    };
    assert!(up.y.hypot(up.z) > caps.up * 0.1 + 0.01);
    session
        .send_move_sample(
            swim_to(up, 100, start, MovementMode::Swim).as_ref(),
            start + Duration::from_millis(100),
            |_| Ok(()),
        )
        .unwrap();
    for (axis, over) in [(0, 1.01), (1, 1.01), (2, 1.01)] {
        let mut session = swimming_session(start, calibration);
        let mut to = Position::default();
        match axis {
            0 => to.y = caps.horizontal * 0.1 * over + 0.02,
            1 => to.z = caps.up * 0.1 * over + 0.02,
            _ => to.z = -(caps.down * 0.1 * over + 0.02),
        }
        let refused = session.send_move_sample(
            swim_to(to, 100, start, MovementMode::Swim).as_ref(),
            start + Duration::from_millis(100),
            |_| panic!("an over-fast stroke went out"),
        );
        assert!(refused.is_err(), "axis {axis}");
    }
}

#[test]
fn a_rooted_swimmer_still_sinks_within_the_water_gravity() {
    let start = Instant::now();
    let calibration = titanium_swimmer(Some(50), 1);
    let mut session = swimming_session(start, calibration);
    session.root(start).unwrap();
    let idle = crate::movement::water::WetCaps::new(calibration.swim.unwrap().set, 0.0, 0.0);
    let sunk = Position {
        z: -idle.down * 0.2,
        ..Position::default()
    };
    session
        .send_move_sample(
            swim_to(sunk, 200, start, MovementMode::Swim).as_ref(),
            start + Duration::from_millis(200),
            |_| Ok(()),
        )
        .unwrap();
    let mut moved = sunk;
    moved.y = 0.5;
    assert!(session
        .send_move_sample(
            swim_to(moved, 400, start, MovementMode::Swim).as_ref(),
            start + Duration::from_millis(400),
            |_| panic!("a rooted stroke")
        )
        .is_err());
}

/// Zone 222's own set is level 5's only, so a stroke in its slower water
/// moves by the 6-8 set, faster than poearthb's WT water allows (read
/// R49-26). The bound covers both sets.
#[test]
fn a_stroke_in_poearthb_slower_water_stays_within_the_bound() {
    use crate::movement::water::{
        WetInput, WetKind, WetVelocity, LIQUID_5_POEARTHB, LIQUID_6_TO_8,
    };
    let start = Instant::now();
    let calibration = titanium_swimmer(Some(100), 222);
    let swim = calibration.swim.unwrap();
    assert_eq!(swim.set_for(WetKind::Normal), LIQUID_5_POEARTHB);
    assert_eq!(swim.set_for(WetKind::Slower), LIQUID_6_TO_8);
    let wt_only = crate::movement::water::WetCaps::new(swim.set, swim.forward, swim.forward);
    assert!(swim.caps().horizontal > wt_only.horizontal * 2.0);
    let mut session = swimming_session(start, calibration);
    let mut velocity = WetVelocity::default();
    let mut at = Position::default();
    for step in 1..=30_u64 {
        let ([_, y], z) = velocity.advance(
            swim.set_for(WetKind::Slower),
            WetInput {
                horizontal: [0.0, swim.forward],
                vertical: 0.0,
                jump: false,
            },
            0.1,
        );
        at.y += y;
        at.z += z;
        session
            .send_move_sample(
                swim_to(at, step * 100, start, MovementMode::Swim).as_ref(),
                start + Duration::from_millis(step * 100),
                |_| Ok(()),
            )
            .unwrap_or_else(|error| panic!("step {step}: {error}"));
    }
    // Settled near 20/3 x 1.7 = 11.3 u/s, where poearthb's WT caps at 2.3.
    assert!(at.y > 25.0, "{at:?}");
}

/// Samples across the water line, sample by sample through the bound:
/// a run off a bank, a fall at terminal speed into water, and a rise out
/// of it into a fall. The client clamps the entry velocity to the caps.
#[test]
fn samples_that_cross_the_water_line_stay_within_the_bound() {
    use crate::movement::water::{WetInput, WetVelocity};
    let start = Instant::now();
    let calibration = titanium_swimmer(Some(100), 1);
    let swim = calibration.swim.unwrap();
    let caps = swim.caps();
    for (entry, label) in [
        (
            WetVelocity::from_units_per_second([0.0, 29.87], 0.0),
            "run off a bank",
        ),
        (
            WetVelocity::from_units_per_second([0.0, 0.0], -264.0),
            "terminal fall",
        ),
    ] {
        let mut session = swimming_session(start, calibration);
        let mut velocity = entry;
        velocity.clamp(caps);
        let mut at = Position::default();
        for step in 1..=20_u64 {
            let ([_, y], z) = velocity.advance(
                swim.set,
                WetInput {
                    horizontal: [0.0, swim.forward],
                    vertical: 0.0,
                    jump: false,
                },
                0.1,
            );
            at.y += y;
            at.z += z;
            session
                .send_move_sample(
                    swim_to(at, step * 100, start, MovementMode::Swim).as_ref(),
                    start + Duration::from_millis(step * 100),
                    |_| Ok(()),
                )
                .unwrap_or_else(|error| panic!("{label} step {step}: {error}"));
        }
    }
    // Straight up to the surface, then a sample out of the water that rises
    // on before it drops: a rising body goes as its land mode.
    let mut session = swimming_session(start, calibration);
    let mut velocity = WetVelocity::default();
    let mut at = Position::default();
    for step in 1..=10_u64 {
        let (_, z) = velocity.advance(
            swim.set,
            WetInput {
                horizontal: [0.0, 0.0],
                vertical: swim.forward,
                jump: false,
            },
            0.1,
        );
        at.z += z;
        session
            .send_move_sample(
                swim_to(at, step * 100, start, MovementMode::Swim).as_ref(),
                start + Duration::from_millis(step * 100),
                |_| Ok(()),
            )
            .unwrap();
    }
    let rising = velocity.units_per_second().1;
    assert!(rising > 20.0, "{rising}");
    // The dry step: no input, the same gravity (0.4 a tick each tick,
    // 160 a second squared).
    let hop = rising * 0.1 - 160.0 * 0.01 / 2.0;
    assert!(hop > crate::movement::MAX_GROUNDED_STEP, "{hop}");
    at.z += hop;
    session
        .send_move_sample(
            swim_to(at, 1_100, start, MovementMode::Forward).as_ref(),
            start + Duration::from_millis(1_100),
            |_| Ok(()),
        )
        .unwrap();
    // Without the swim sample before it, that rise is refused.
    let mut dry = swimming_session(start, calibration);
    let hop = Position {
        z: rising * 0.1 - 160.0 * 0.01 / 2.0,
        ..Position::default()
    };
    assert!(dry
        .send_move_sample(
            swim_to(hop, 100, start, MovementMode::Fall).as_ref(),
            start + Duration::from_millis(100),
            |_| panic!("a dry rise")
        )
        .is_err());
}

/// Uses the ordinary Titanium gate and counter, including the explicit old
/// position update. No custom spacing or invented movement passes.
fn pending_pad(start: Instant) -> (MotionSession, u64, Position, MotionCalibration) {
    let at = |ms| start + Duration::from_millis(ms);
    let mut motion = titanium_flagged(start)
        .with_counter(crate::movement::TITANIUM_UPDATE_COUNTER)
        .with_falls(true)
        .with_airborne_speed(true)
        .with_jump(Some((44.55, 160.0)));
    let calibration = motion.calibration().unwrap();
    motion
        .send_move_sample(request(at(300), 0.5).as_ref(), at(300), |_| Ok(()))
        .unwrap();
    let entry = motion.position();
    let landing = Position {
        x: -8.0,
        y: -394.0,
        z: 38.0,
        ..entry
    };
    let revision = motion
        .cross_pad(
            crate::zoning::LocalPad::new(entry, landing),
            at(400),
            at(400),
            |sample| {
                assert_eq!(sample.position, entry);
                assert_eq!(sample.sequence, 30);
                Ok(())
            },
        )
        .unwrap();
    // The motion feature retains the known grant at a local crossing.
    motion.calibrate(calibration, at(400)).unwrap();
    (motion, revision, landing, calibration)
}

#[test]
fn pad_completion_and_due_tick_in_either_order_send_only_the_first_step() {
    use crate::zoning::PadArrivalStep;
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    for tick_first in [false, true] {
        let (mut motion, revision, landing, _) = pending_pad(start);
        let due = motion.last_sent;
        let counter = motion.counter.value(at(1301));
        assert!(!motion
            .tick_sample(at(579), |_| panic!("raw placement escaped"))
            .unwrap());
        if tick_first {
            assert!(!motion
                .tick_sample(at(1301), |_| panic!("raw placement escaped"))
                .unwrap());
        }
        let completed = motion
            .finish_pad(
                11,
                revision,
                PadArrivalStep {
                    floor: Some(38.0),
                    stand_height: 3.75,
                    vertical_speed: -12.0,
                },
                at(1301),
                at(1301),
            )
            .unwrap();
        assert_eq!(motion.last_sent, due);
        assert_eq!(motion.counter.value(at(1301)), counter);
        assert_eq!(completed.crossing.landing, landing);
        assert_eq!(
            completed.position,
            Position {
                z: 41.75,
                ..landing
            }
        );
        assert!(motion
            .tick_sample(at(1301), |sample| {
                assert_eq!(sample.position, completed.position);
                assert_eq!(sample.delta[2].to_bits(), 0.0_f32.to_bits());
                assert_eq!(sample.sequence, 90);
                Ok(())
            })
            .unwrap());
        assert!(!motion
            .tick_sample(at(1302), |_| panic!("duplicate update"))
            .unwrap());
        assert!(motion
            .finish_pad(
                11,
                revision,
                PadArrivalStep {
                    floor: Some(38.0),
                    stand_height: 3.75,
                    vertical_speed: 0.0
                },
                at(1302),
                at(1302)
            )
            .is_err());
    }
}

#[test]
fn pad_completion_keeps_the_existing_deadline_when_the_host_finishes_early() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let (mut motion, revision, _, _) = pending_pad(start);
    motion
        .finish_pad(
            11,
            revision,
            crate::zoning::PadArrivalStep {
                floor: Some(38.0),
                stand_height: 3.75,
                vertical_speed: 0.0,
            },
            at(410),
            at(410),
        )
        .unwrap();
    assert!(!motion
        .tick_sample(at(1300), |_| panic!("completion accelerated the gate"))
        .unwrap());
    assert!(motion.tick_sample(at(1301), |_| Ok(())).unwrap());
}

#[test]
fn refused_current_pad_completion_can_be_corrected_without_resetting_the_gate() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let (mut motion, revision, landing, _) = pending_pad(start);
    let mut step = crate::zoning::PadArrivalStep {
        floor: Some(100.0),
        stand_height: 3.75,
        vertical_speed: -12.0,
    };
    assert!(motion
        .finish_pad(11, revision, step, at(410), at(410))
        .is_err());
    assert_eq!(motion.position(), landing);
    assert!(!motion
        .tick_sample(at(1301), |_| panic!("refusal released raw placement"))
        .unwrap());
    step.floor = Some(38.0);
    let completed = motion
        .finish_pad(11, revision, step, at(410), at(1302))
        .unwrap();
    assert!((completed.position.z - 41.75).abs() < f32::EPSILON);
    assert!(motion
        .tick_sample(at(1302), |sample| {
            assert_eq!(sample.position, completed.position);
            assert_eq!(sample.sequence, 90);
            Ok(())
        })
        .unwrap());
}

#[test]
fn pad_completion_rejects_stale_admission_revision_and_superseding_placements() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let step = crate::zoning::PadArrivalStep {
        floor: Some(38.0),
        stand_height: 3.75,
        vertical_speed: 0.0,
    };
    let (mut motion, revision, landing, _) = pending_pad(start);
    for (admission, token, created) in [
        (12, revision, at(500)),
        (11, revision + 1, at(500)),
        (11, revision, at(399)),
        (11, revision, at(501)),
    ] {
        assert!(motion
            .finish_pad(admission, token, step, created, at(500))
            .is_err());
        assert_eq!(motion.position(), landing);
    }
    let back = request(at(500), -8.0);
    assert!(motion
        .prepare_move_sample(back.stamp, &back.command, at(500))
        .is_err());
    let correction = Position { z: 50.0, ..landing };
    motion.correct(correction, at(500)).unwrap();
    assert!(motion
        .finish_pad(11, revision, step, at(501), at(501))
        .is_err());
    assert_eq!(motion.position(), correction);
    let (mut motion, revision, _, _) = pending_pad(start);
    motion.suspend(); // The transfer/death path.
    assert!(motion
        .finish_pad(11, revision, step, at(500), at(500))
        .is_err());
    let mut readmitted = MotionSession::new(12, 7, landing, at(500)).unwrap();
    assert!(readmitted
        .finish_pad(11, revision, step, at(501), at(501))
        .is_err());
}

#[test]
fn pad_above_floor_or_probe_miss_preserves_velocity_then_ordinary_fall_runs() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    for floor in [None, Some(20.0), Some(34.25)] {
        let (mut motion, revision, landing, _) = pending_pad(start);
        let completed = motion
            .finish_pad(
                11,
                revision,
                crate::zoning::PadArrivalStep {
                    floor,
                    stand_height: 3.75,
                    vertical_speed: -12.0,
                },
                at(410),
                at(410),
            )
            .unwrap();
        assert_eq!(completed.position, landing);
        assert!((motion.held.unwrap().delta[2] + 0.6).abs() < 0.00001);
        let mut falling = Stamp {
            session_id: 11,
            created: at(510),
        }
        .on(MovementRequest::new(
            MovementMode::Fall,
            Position { z: 36.8, ..landing },
        ));
        falling.command.vertical_speed = Some(-12.0);
        motion
            .send_move_sample(falling.as_ref(), at(510), |_| {
                panic!("ordinary deadline accelerated")
            })
            .unwrap();
        assert!(motion
            .tick_sample(at(581), |sample| {
                assert_eq!(sample.position, falling.command.position);
                Ok(())
            })
            .unwrap());
    }
}

#[test]
fn pad_completion_keeps_an_actual_upward_velocity_without_restarting_jump_rules() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let (mut motion, revision, landing, _) = pending_pad(start);
    let jump = motion.guard.jump;
    motion
        .finish_pad(
            11,
            revision,
            crate::zoning::PadArrivalStep {
                floor: None,
                stand_height: 3.75,
                vertical_speed: 8.0,
            },
            at(410),
            at(410),
        )
        .unwrap();
    assert_eq!(motion.guard.jump, jump);
    assert_eq!(motion.position(), landing);
    assert!((motion.held.unwrap().delta[2] - 0.4).abs() < 0.00001);
    assert_eq!(motion.guard.surfacing, Some((at(410), 8.0)));
}

/// A Titanium swimmer at full health, unbuffed: backing up in water takes
/// no rate of its own, and the grant reads the generation's water.
fn unbuffed_swim_session(start: Instant) -> MotionSession {
    use crate::movement::{titanium_speeds, SpeedState};
    let calibration = titanium_speeds(&SpeedState {
        run: 0.7,
        walk: 0.46,
        level: 50,
        hit_points: Some((500, 500)),
        rate: 0,
        weight: 0,
        capacity: 100,
        sneaking: false,
        ducking: false,
        zone_id: 1,
        swimming_skill: Some(100),
    })
    .motion
    .unwrap();
    assert!(calibration.swim.is_some());
    let mut session = MotionSession::new(11, 7, Position::default(), start)
        .unwrap()
        .with_swimming(true)
        .with_heading_snapshots(true);
    session.calibrate(calibration, start).unwrap();
    session
}

fn stroke_to(x: f32, y: f32, heading: f32, at: Instant) -> Stamped<MovementRequest> {
    let mut request = Stamp {
        session_id: 11,
        created: at,
    }
    .on(MovementRequest::new(
        MovementMode::Swim,
        Position {
            x,
            y,
            heading,
            ..Position::default()
        },
    ));
    request.command.heading = HeadingUpdate::Snapshot;
    request
}

#[test]
fn a_turning_stroke_may_carry_momentum_behind_its_new_heading() {
    // The live refusal: strafing left near the bottom of Timorous Deep
    // while the mouse turned right, heading 123.3 to 109.3 in 149 ms, the
    // stroke ending 0.47 units mostly behind the new heading.
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut session = unbuffed_swim_session(start);
    session
        .send_move_sample(
            stroke_to(0.0, 0.0, 123.3188, at(135)).as_ref(),
            at(135),
            |_| Ok(()),
        )
        .unwrap();
    session
        .send_move_sample(
            stroke_to(0.0671, -0.467, 109.275_32, at(284)).as_ref(),
            at(284),
            |_| Ok(()),
        )
        .unwrap();
    // A whole turn of carried strafe, still within the horizontal cap.
    let mut ms = 284;
    let (mut x, mut y, mut heading) = (0.0671_f32, -0.467_f32, 109.275_32_f32);
    for _ in 0..8 {
        ms += 150;
        heading = (heading - 18.0).rem_euclid(512.0);
        let behind = (heading / 512.0 * std::f32::consts::TAU).sin_cos();
        x -= 0.5 * behind.0;
        y -= 0.5 * behind.1;
        session
            .send_move_sample(
                stroke_to(x, y, heading, at(ms)).as_ref(),
                at(ms),
                |_| Ok(()),
            )
            .unwrap_or_else(|error| panic!("turning stroke at {ms} ms refused: {error}"));
    }
}

/// Swims the program's wet step (0x4bfe0f) with the unbuffed swimmer's
/// inputs from rest, the heading turning at `turn(seconds)` heading units a
/// second, and sends each `interval(n)`-millisecond sample's endpoint.
/// Returns the first refusal.
fn swim_turning(
    forward: f32,
    strafe: f32,
    turn: impl Fn(f32) -> f32,
    interval: impl Fn(usize) -> u64,
) -> Option<String> {
    use crate::movement::water::{WetInput, WetVelocity};
    use crate::movement::{titanium_speeds, SpeedState};
    let swim = titanium_speeds(&SpeedState {
        run: 0.7,
        walk: 0.46,
        level: 50,
        hit_points: Some((500, 500)),
        rate: 0,
        weight: 0,
        capacity: 100,
        sneaking: false,
        ducking: false,
        zone_id: 1,
        swimming_skill: Some(100),
    })
    .motion
    .unwrap()
    .swim
    .unwrap();
    let start = Instant::now();
    let mut session = unbuffed_swim_session(start);
    let mut velocity = WetVelocity::default();
    let (mut x, mut y, mut heading) = (0.0_f32, 0.0_f32, 0.0_f32);
    let mut ms = 0_u64;
    for sample in 0..40 {
        let until = ms + interval(sample);
        while ms < until {
            let seconds = Duration::from_millis(ms).as_secs_f32();
            let (sin, cos) = (heading / 512.0 * std::f32::consts::TAU).sin_cos();
            // Ahead is (sin, cos), as the backing check reads it; strafe
            // input is square to it, never behind.
            let input = WetInput {
                horizontal: [
                    (forward * swim.forward).mul_add(sin, strafe * swim.strafe * cos),
                    (forward * swim.forward).mul_add(cos, -strafe * swim.strafe * sin),
                ],
                ..WetInput::default()
            };
            let (travel, _) = velocity.advance(swim.set, input, 0.001);
            x += travel[0];
            y += travel[1];
            heading = turn(seconds).mul_add(0.001, heading).rem_euclid(512.0);
            ms += 1;
        }
        let at = start + Duration::from_millis(ms);
        if let Err(error) =
            session.send_move_sample(stroke_to(x, y, heading, at).as_ref(), at, |_| Ok(()))
        {
            return Some(format!("sample {sample} at {ms} ms: {error}"));
        }
    }
    None
}

#[test]
fn the_wet_step_strafing_through_a_mouse_turn_is_never_refused_as_backing() {
    // The live refusals turned about 14 heading units in 149 ms (94 a
    // second) while strafing; cover slow to very fast mouse turns either
    // way, strafing either side or swimming forward, at the sample
    // spacings the client sends.
    let spacings: [&dyn Fn(usize) -> u64; 3] =
        [&|_| 149, &|n| [60, 149, 240, 95, 180][n % 5], &|n| {
            50 + (n as u64 * 37) % 200
        }];
    for rate in [5.0, 20.0, 50.0, 94.0, 150.0, 300.0, 700.0, 1_200.0] {
        for (forward, strafe) in [(0.0, 1.0), (0.0, -1.0), (1.0, 0.0)] {
            for turn_sign in [1.0, -1.0] {
                for spacing in spacings {
                    let steady = |_| turn_sign * rate;
                    // The mouse sweeping back and forth.
                    let sweep = |seconds: f32| turn_sign * rate * (seconds * 4.0).sin().signum();
                    // Turning, then held a while, then turning again.
                    let pause = |seconds: f32| {
                        if (seconds % 1.5) < 0.9 {
                            turn_sign * rate
                        } else {
                            0.0
                        }
                    };
                    for (name, refused) in [
                        ("steady", swim_turning(forward, strafe, steady, spacing)),
                        ("sweep", swim_turning(forward, strafe, sweep, spacing)),
                        ("pause", swim_turning(forward, strafe, pause, spacing)),
                    ] {
                        assert!(
                            refused.is_none(),
                            "{name} turn {} at {rate}/s, forward {forward}, strafe {strafe}: {}",
                            turn_sign,
                            refused.unwrap_or_default()
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn a_held_heading_backs_up_only_as_far_as_momentum_from_the_last_turn_carries() {
    // Heading 128 faces +x; behind is -x.
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut session = unbuffed_swim_session(start);
    session
        .send_move_sample(
            stroke_to(0.0, 0.0, 300.0, at(100)).as_ref(),
            at(100),
            |_| Ok(()),
        )
        .unwrap();
    // The turn to 128: momentum from facing 300 may now lie behind.
    session
        .send_move_sample(
            stroke_to(-0.5, 0.0, 128.0, at(250)).as_ref(),
            at(250),
            |_| Ok(()),
        )
        .unwrap();
    // Held just after the turn, what the turn carried glides on behind.
    session
        .send_move_sample(
            stroke_to(-1.5, 0.0, 128.0, at(400)).as_ref(),
            at(400),
            |_| Ok(()),
        )
        .unwrap();
    // Two seconds on at the same heading the carried share has died away
    // (0.95 a frame), and unbuffed input adds none behind: refused.
    let mut ms = 400;
    while ms < 2_400 {
        ms += 150;
        session
            .send_move_sample(stroke_to(-1.5, 0.0, 128.0, at(ms)).as_ref(), at(ms), |_| {
                Ok(())
            })
            .unwrap();
    }
    let refused = session
        .send_move_sample(
            stroke_to(-1.8, 0.0, 128.0, at(ms + 150)).as_ref(),
            at(ms + 150),
            |_| panic!("backing up in water long after the last turn"),
        )
        .unwrap_err();
    assert!(
        refused.to_string().contains("backing up in water"),
        "{refused}"
    );
    // Forward and sideways still go.
    session
        .send_move_sample(
            stroke_to(-1.0, 0.5, 128.0, at(ms + 150)).as_ref(),
            at(ms + 150),
            |_| Ok(()),
        )
        .unwrap();
}

#[test]
fn a_heading_that_only_wiggles_earns_backing_only_in_proportion_to_its_arc() {
    // Heading 128 faces +x; behind is -x.
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut session = unbuffed_swim_session(start);
    // A swimmer moving at a held heading, long enough that nothing carried
    // from before is left behind it.
    let mut ms = 100;
    let mut x = 0.0;
    session
        .send_move_sample(
            stroke_to(x, 0.0, 128.0, at(ms)).as_ref(),
            at(ms),
            |_| Ok(()),
        )
        .unwrap();
    while ms < 2_100 {
        ms += 150;
        x += 1.0;
        session
            .send_move_sample(
                stroke_to(x, 0.0, 128.0, at(ms)).as_ref(),
                at(ms),
                |_| Ok(()),
            )
            .unwrap();
    }
    // A wiggle of 0.003 heading units each stroke may bring round only
    // that sine's share of the velocity, so backing at well under the cap
    // (1.0 of the 2.55 units the cap allows in 150 ms) is still refused.
    let mut refused = None;
    for (stroke, heading) in [128.003, 128.0, 128.003, 128.0].into_iter().enumerate() {
        ms += 150;
        #[allow(clippy::cast_precision_loss)]
        let back = x - 1.0 * (stroke + 1) as f32;
        match session.send_move_sample(
            stroke_to(back, 0.0, heading, at(ms)).as_ref(),
            at(ms),
            |_| Ok(()),
        ) {
            Ok(()) => {}
            Err(error) => {
                refused = Some(error);
                break;
            }
        }
    }
    let refused = refused.expect("a wiggling heading backed up near the cap");
    assert!(
        refused.to_string().contains("backing up in water"),
        "{refused}"
    );
}

#[test]
fn entering_the_water_backing_up_glides_on_only_as_its_momentum_carries() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut session = unbuffed_swim_session(start);
    // Backing up on land at heading 128.
    let mut ashore = Stamp {
        session_id: 11,
        created: at(150),
    }
    .on(MovementRequest::new(
        MovementMode::Backward,
        Position {
            x: -1.5,
            heading: 128.0,
            ..Position::default()
        },
    ));
    ashore.command.heading = HeadingUpdate::Snapshot;
    session
        .send_move_sample(ashore.as_ref(), at(150), |_| Ok(()))
        .unwrap();
    // Into the water: the land momentum may carry on behind for a moment.
    session
        .send_move_sample(
            stroke_to(-2.5, 0.0, 128.0, at(300)).as_ref(),
            at(300),
            |_| Ok(()),
        )
        .unwrap();
    let mut ms = 300;
    while ms < 2_300 {
        ms += 150;
        session
            .send_move_sample(stroke_to(-2.5, 0.0, 128.0, at(ms)).as_ref(), at(ms), |_| {
                Ok(())
            })
            .unwrap();
    }
    assert!(session
        .send_move_sample(
            stroke_to(-2.8, 0.0, 128.0, at(ms + 150)).as_ref(),
            at(ms + 150),
            |_| Ok(())
        )
        .is_err());
}

/// Whatever the order of run speed option changes, a
/// sample covers exactly what each span earns at the faster of its own option
/// and the one in force, and never more than the option's limit.
#[test]
fn no_order_of_option_changes_earns_more_than_the_faster_option() {
    use crate::movement::MovementOptions;
    use std::cell::Cell;
    let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) % n
    };
    let option = |percent: u16| MovementOptions {
        run_speed_multiplier: RunSpeedMultiplier::from_percent(percent).unwrap(),
        ..Default::default()
    };
    let factor = |percent: u16| f32::from(percent) / 100.0;
    let seconds = |micros: u64| Duration::from_micros(micros).as_secs_f32();
    let (mut count, mut crossed, mut late, mut unordered) = (0, 0, 0, 0);
    for case in 0..6_000 {
        let start = Instant::now();
        let at = |micros: u64| start + Duration::from_micros(micros);
        let mut session = setup(start);
        let mut percent = 100 + u16::try_from(next(41)).unwrap();
        session.set_options(option(percent), start).unwrap();
        // The options as the session has them: (in force until, percent).
        let mut spans: Vec<(u64, u16)> = Vec::new();
        let (mut x, mut last) = (0.0_f32, 0_u64);
        for round in 0..5 {
            let gap = 50_000 + next(260_000);
            let created = last + gap;
            let mut changes = Vec::new();
            for _ in 0..next(6) {
                let stamp = last + next(gap + 30_000);
                changes.push((stamp, 100 + u16::try_from(next(41)).unwrap()));
            }
            if next(3) == 0 {
                unordered += 1;
            } else {
                changes.sort_unstable();
            }
            for (stamp, to) in changes {
                if to == percent {
                    continue;
                }
                session.set_options(option(to), at(stamp)).unwrap();
                let until = spans.last().map_or(stamp, |ended| ended.0.max(stamp));
                spans.push((until, percent));
                percent = to;
                crossed += u32::from(until < created);
                late += u32::from(until >= created);
            }
            // What the spans add up to over the interval, at most 250 ms.
            let from = created.saturating_sub(250_000).max(last);
            let (mut most, mut own, mut cursor) = (0.0_f32, 0.0_f32, from);
            for (until, run) in spans.iter().copied().chain([(u64::MAX, percent)]) {
                let to = until.min(created);
                if to > cursor {
                    most += seconds(to - cursor) * 6.0 * factor(run.max(percent));
                    own += seconds(to - cursor) * 6.0 * factor(run);
                    cursor = to;
                }
            }
            assert!(most <= seconds(created - from) * 6.0 * 1.4 + 1e-4 && own <= most + 1e-4);
            let now = at(created + 1_000);
            let taken = |session: &mut MotionSession, far: f32| {
                let reached = Cell::new(false);
                let request = request(at(created), x + far);
                let _ = session.send_move_sample(request.as_ref(), now, |_| {
                    reached.set(true);
                    anyhow::bail!("probe")
                });
                reached.get()
            };
            let note = format!(
                "case {case} round {round}: {spans:?} now {percent}, {last} to {created}, \
                 most {most} own {own}"
            );
            assert!(!taken(&mut session, most + 0.03), "too far; {note}");
            assert!(taken(&mut session, most - 0.012), "its due; {note}");
            assert!(taken(&mut session, own - 0.012), "its own pace; {note}");
            // Go on from somewhere within it.
            x += own * f32::from(u16::try_from(next(101)).unwrap()) / 100.0;
            session
                .send_move_sample(request(at(created), x).as_ref(), now, |_| Ok(()))
                .unwrap_or_else(|error| panic!("{error}; {note}"));
            last = created;
            count += 1;
        }
    }
    assert!(
        count == 30_000 && crossed > 10_000 && late > 1_000 && unordered > 5_000,
        "{count} {crossed} {late} {unordered}"
    );
}

/// Flight's climb takes no option, so a faster option
/// that ended within the sample adds nothing to it.
#[test]
fn a_lowered_option_in_flight_leaves_the_climb_at_the_grant() {
    use crate::movement::MovementOptions;
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let flying = |run_speed_multiplier| MovementOptions {
        run_speed_multiplier,
        fly: true,
        ..Default::default()
    };
    let mut session = setup(start);
    session
        .set_options(flying(RunSpeedMultiplier::MAX), start)
        .unwrap();
    session
        .set_options(flying(RunSpeedMultiplier::NORMAL), at(150))
        .unwrap();
    // 200 ms at 6 units/s: 1.2 up, whatever the option was before.
    let mut climb = request(at(200), 0.5);
    climb.command.position.z = 1.25;
    assert!(session
        .send_move_sample(climb.as_ref(), at(200), |_| panic!(
            "the earlier option raised the climb"
        ))
        .is_err());
    climb.command.position.z = 1.19;
    session
        .send_move_sample(climb.as_ref(), at(200), |_| Ok(()))
        .unwrap();
}

/// Past the limit of changes kept before one sample, the
/// time before counts as standing still, never as the fastest of them.
#[test]
fn more_changes_than_are_kept_count_as_time_standing_still() {
    use crate::movement::MovementOptions;
    let start = Instant::now();
    let at = |ms: u64| start + Duration::from_millis(ms);
    let option = |percent| MovementOptions {
        run_speed_multiplier: RunSpeedMultiplier::from_percent(percent).unwrap(),
        ..Default::default()
    };
    let mut session = setup(start);
    let mut changes = 0;
    while session.earlier.len() < MAX_EARLIER {
        changes += 1;
        let percent = if changes % 2 == 0 { 100 } else { 140 };
        session.set_options(option(percent), at(changes)).unwrap();
    }
    assert!(changes >= 63, "{changes}");
    // One more: all before it is forgotten.
    let last = changes + 1;
    session.set_options(option(120), at(last)).unwrap();
    // Only the time since counts, at the option now.
    #[allow(clippy::cast_precision_loss)]
    let due = (200 - last) as f32 / 1000.0 * 6.0 * 1.2;
    assert!(session
        .send_move_sample(request(at(200), due + 0.03).as_ref(), at(200), |_| panic!(
            "forgotten time moved the player"
        ))
        .is_err());
    session
        .send_move_sample(request(at(200), due - 0.012).as_ref(), at(200), |_| Ok(()))
        .unwrap();
}
