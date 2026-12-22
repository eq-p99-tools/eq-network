//! Synthetic reset-matched controls; no client, socket or installed data.
use super::*;
use crate::movement::{
    water::*, Pace, SpeedState, StrafeSide, SwimControl, SwimControls, SwimInput,
};

#[test]
fn admission_and_correction_resets_survive_waiting_for_calibration_only() {
    let start = Instant::now();
    let mut session = MotionSession::new(11, 7, Position::default(), start)
        .unwrap()
        .with_swimming(true)
        .with_heading_snapshots(true);
    for corrected in [false, true] {
        if corrected {
            session
                .correct(Position::default(), start + Duration::from_millis(100))
                .unwrap();
        }
        session.withdraw();
        assert!(session.swim_basis().is_none(), "ungranted is not usable");
        session
            .calibrate(calibration(0), start + Duration::from_millis(200))
            .unwrap();
        let basis = session.swim_basis().unwrap();
        assert!(basis.is_reset());
        assert_eq!(
            basis.started_at(),
            if corrected {
                start + Duration::from_millis(100)
            } else {
                start
            }
        );
    }
}

#[test]
fn recalibration_cannot_turn_an_accepted_zero_move_into_a_reset() {
    let start = Instant::now();
    let mut session = owner(start, 0);
    let request = Stamp {
        session_id: 11,
        created: start + Duration::from_millis(100),
    }
    .on(MovementRequest::new(
        MovementMode::Forward,
        session.position(),
    ));
    session
        .send_move_sample(request.as_ref(), request.stamp.created, |_| Ok(()))
        .unwrap();
    assert!(session.swim_basis().is_none());
    session.withdraw();
    session
        .calibrate(calibration(0), start + Duration::from_millis(200))
        .unwrap();
    assert!(
        session.swim_basis().is_none(),
        "zero displacement is no reset proof"
    );
}

fn applied_idle(seconds: f32) -> Vec<SwimControl> {
    let mut left = seconds;
    let mut until = Duration::ZERO;
    let mut pieces = Vec::new();
    while left > 0. {
        let seconds = left.min(WET_FRAME_SECONDS);
        until += Duration::from_secs_f32(seconds);
        pieces.push(
            SwimControl::applied(until, 0., WetKind::Normal, SwimInput::Idle, seconds).unwrap(),
        );
        left -= seconds;
    }
    pieces
}

#[test]
fn actual_ordinary_calls_keep_owned_rounding_debt_without_guessing_a_phase() {
    for rate in [0, 25] {
        for input in [
            SwimInput::Idle,
            SwimInput::Backward,
            SwimInput::Strafe(StrafeSide::Left, Pace::Run),
            SwimInput::Strafe(StrafeSide::Right, Pace::Run),
        ] {
            for turn in [-16_f32, 0., 16.] {
                let start = Instant::now();
                let mut session = owner(start, rate);
                let swim = calibration(rate).swim.unwrap();
                let mut physical = WetVelocity::default();
                let mut overdue = 0;
                for frame in 0..100_u16 {
                    let basis = session.swim_basis().unwrap();
                    let before = session.position();
                    let heading = before.heading;
                    let pose = (heading + turn).rem_euclid(512.);
                    let (sin, cos) = (heading / 512. * std::f32::consts::TAU).sin_cos();
                    let across = match input {
                        SwimInput::Strafe(StrafeSide::Left, _) => swim.strafe,
                        SwimInput::Strafe(StrafeSide::Right, _) => -swim.strafe,
                        _ => 0.,
                    };
                    let along = if input == SwimInput::Backward {
                        -swim.backward
                    } else {
                        0.
                    };
                    let native = WetInput {
                        horizontal: [cos * across + sin * along, -sin * across + cos * along],
                        vertical: 0.,
                        jump: false,
                    };
                    physical.clamp(swim.caps());
                    let mut left = if frame == 0 { 0.1_f32 } else { 0.116_669_f32 };
                    let mut until = Duration::ZERO;
                    let mut pieces = Vec::new();
                    let mut moved = [0.; 3];
                    while left > 0. {
                        let seconds = left.min(WET_FRAME_SECONDS);
                        let (flat, up) = physical.advance(swim.set, native, seconds);
                        moved[0] += flat[0];
                        moved[1] += flat[1];
                        moved[2] += up;
                        until += Duration::from_secs_f32(seconds);
                        pieces.push(
                            SwimControl::applied(until, heading, WetKind::Normal, input, seconds)
                                .unwrap(),
                        );
                        left -= seconds;
                    }
                    overdue += u16::from(physical.frame_phase().is_none());
                    assert!(physical.has_ordinary_call_clock());
                    let controls = SwimControls::from_applied(basis, pieces, pose).unwrap();
                    let now = start + Duration::from_micros(u64::from(frame + 1) * 116_669);
                    let request = request(before, moved, pose, now);
                    session
                        .inspect_swim_replay(request.as_ref(), &controls)
                        .unwrap();
                    assert_eq!(
                        session.swim_basis(),
                        Some(basis),
                        "inspection must not commit"
                    );
                    session
                        .send_swim_sample(request.as_ref(), Some(&controls), now, |_| Ok(()))
                        .unwrap();
                    assert!(session.swim_basis().is_some());
                }
                assert!(
                    overdue > 0,
                    "fixture must actually cross the nominal phase-view boundary"
                );
            }
        }
    }
}

#[test]
fn tiny_call_tapes_and_unknown_entry_cannot_claim_an_observed_ordinary_clock() {
    let start = Instant::now();
    let mut session = owner(start, 0);
    let basis = session.swim_basis().unwrap();
    let tiny = (1..=20)
        .map(|micro| {
            SwimControl::applied(
                Duration::from_micros(micro),
                0.,
                WetKind::Normal,
                SwimInput::Idle,
                1e-6,
            )
            .unwrap()
        })
        .collect();
    assert!(SwimControls::from_applied(basis, tiny, 0.).is_err());
    let controls = SwimControls::from_applied(basis, applied_idle(0.1), 0.).unwrap();
    session.withdraw_swim_controls();
    let request = request(
        Position::default(),
        [0.; 3],
        0.,
        start + Duration::from_millis(100),
    );
    assert!(session
        .inspect_swim_replay(request.as_ref(), &controls)
        .is_err());
    session
        .send_swim_sample(
            request.as_ref(),
            Some(&controls),
            request.stamp.created,
            |_| Ok(()),
        )
        .unwrap();
    assert!(session.swim_basis().is_none());
}

#[test]
fn actual_applied_clock_keeps_input_facing_separate_from_the_later_pose() {
    for turn in [-16_f32, 16.] {
        let start = Instant::now();
        let mut session = owner(start, 0);
        let mut physical = WetVelocity::default();
        let swim = calibration(0).swim.unwrap();
        let mut path = 0_f32;
        for frame in 0..100_u16 {
            let basis = session.swim_basis().unwrap();
            let before = session.position();
            let heading = before.heading;
            let pose = (heading + turn).rem_euclid(512.);
            let (sin, cos) = (heading / 512. * std::f32::consts::TAU).sin_cos();
            let mut until = Duration::ZERO;
            let mut pieces = Vec::new();
            let mut travel = [0.; 3];
            let mut left = 0.1_f32;
            while left > 0. {
                let seconds = left.min(WET_FRAME_SECONDS);
                let input = WetInput {
                    horizontal: [cos * swim.strafe, -sin * swim.strafe],
                    vertical: 0.,
                    jump: false,
                };
                let (across, up) = physical.advance(swim.set, input, seconds);
                travel[0] += across[0];
                travel[1] += across[1];
                travel[2] += up;
                until += Duration::from_secs_f32(seconds);
                pieces.push(
                    SwimControl::applied(
                        until,
                        heading,
                        WetKind::Normal,
                        SwimInput::Strafe(StrafeSide::Left, Pace::Run),
                        seconds,
                    )
                    .unwrap(),
                );
                left -= seconds;
            }
            let controls = SwimControls::from_applied(basis, pieces, pose).unwrap();
            let now = start + Duration::from_millis(u64::from(frame + 1) * 100);
            session
                .wet
                .trial(
                    11,
                    &controls,
                    calibration(0),
                    pose,
                    now,
                    session.guard.sampled,
                    [before.x, before.y, before.z],
                )
                .expect("exact physical calls must replay before ordinary endpoint validation");
            let request = request(before, travel, pose, now);
            session
                .send_swim_sample(request.as_ref(), Some(&controls), now, |_| Ok(()))
                .unwrap();
            assert!(
                session.swim_basis().is_some(),
                "actual model replay lost continuity at {frame}"
            );
            path += travel[0].hypot(travel[1]);
        }
        let end = session.position();
        let net = end.x.hypot(end.y);
        assert!(path > 50. && net < path);
        eprintln!("synthetic applied left strafe turn={turn}: accepted=100 refused=0 path_xy={path} net_xy={net}");
    }
}

#[test]
fn applied_clock_retains_waits_without_invented_idle_and_cannot_spend_extra_time() {
    let start = Instant::now();
    let mut session = owner(start, 0);
    let basis = session.swim_basis().unwrap();
    let controls = SwimControls::from_applied(basis, applied_idle(0.1), 0.).unwrap();
    let first = request(
        Position::default(),
        [0.; 3],
        0.,
        start + Duration::from_millis(200),
    );
    session
        .send_swim_sample(first.as_ref(), Some(&controls), first.stamp.created, |_| {
            Ok(())
        })
        .unwrap();
    assert!(session.swim_basis().is_some());
    let control = SwimControl::applied(
        Duration::from_secs_f32(0.1),
        0.,
        WetKind::Normal,
        SwimInput::Idle,
        WET_FRAME_SECONDS,
    )
    .unwrap();
    assert!(SwimControls::from_applied(basis, vec![control], 0.).is_err());
    let controls =
        SwimControls::from_applied(session.swim_basis().unwrap(), applied_idle(0.2), 0.).unwrap();
    let request = request(
        session.position(),
        [0.; 3],
        0.,
        first.stamp.created + Duration::from_millis(100),
    );
    session
        .send_swim_sample(
            request.as_ref(),
            Some(&controls),
            request.stamp.created,
            |_| Ok(()),
        )
        .unwrap();
    assert!(
        session.swim_basis().is_none(),
        "extra model time must fall back without proof"
    );
}

#[test]
fn stale_swim_request_does_not_destroy_a_real_corrected_reset() {
    let start = Instant::now();
    let mut session = owner(start, 0);
    let old = session.swim_basis().unwrap();
    let stale = request(
        Position::default(),
        [0.; 3],
        0.,
        start + Duration::from_millis(100),
    );
    let controls = SwimControls::new(old, vec![piece(100, 0., SwimInput::Idle)]).unwrap();
    let corrected = start + Duration::from_millis(200);
    session.correct(Position::default(), corrected).unwrap();
    session.calibrate(calibration(0), corrected).unwrap();
    let fresh = session.swim_basis();
    assert!(fresh.unwrap().is_reset());
    assert_ne!(fresh, Some(old));
    assert!(session
        .send_swim_sample(stale.as_ref(), Some(&controls), corrected, |_| panic!(
            "stale send"
        ))
        .is_err());
    assert_eq!(session.swim_basis(), fresh);
}

fn calibration(rate: i16) -> MotionCalibration {
    super::super::titanium_speeds(&SpeedState {
        run: 0.7,
        walk: 0.46,
        level: 50,
        hit_points: Some((500, 500)),
        rate,
        weight: 0,
        capacity: 100,
        sneaking: false,
        ducking: false,
        zone_id: 1,
        swimming_skill: Some(100),
    })
    .motion
    .unwrap()
}

fn owner(start: Instant, rate: i16) -> MotionSession {
    let mut session = MotionSession::new(11, 7, Position::default(), start)
        .unwrap()
        .with_swimming(true)
        .with_heading_snapshots(true)
        .with_falls(true);
    session.calibrate(calibration(rate), start).unwrap();
    session
}

fn request(at: Position, moved: [f32; 3], heading: f32, now: Instant) -> Stamped<MovementRequest> {
    let mut request = Stamp {
        session_id: 11,
        created: now,
    }
    .on(MovementRequest::new(
        MovementMode::Swim,
        Position {
            x: at.x + moved[0],
            y: at.y + moved[1],
            z: at.z + moved[2],
            heading,
        },
    ));
    request.command.heading = HeadingUpdate::Snapshot;
    request
}

fn piece(ms: u64, heading: f32, input: SwimInput) -> SwimControl {
    SwimControl::new(Duration::from_millis(ms), heading, WetKind::Normal, input).unwrap()
}

// Independent oracle uses the actual recurrence, not the validator's input builder.
fn reference(
    velocity: &mut WetVelocity,
    calibrated: MotionCalibration,
    heading: f32,
    input: SwimInput,
    kind: WetKind,
    seconds: f32,
) -> [f32; 3] {
    reference_and_distance(velocity, calibrated, heading, input, kind, seconds).0
}

fn reference_and_distance(
    velocity: &mut WetVelocity,
    calibrated: MotionCalibration,
    heading: f32,
    input: SwimInput,
    kind: WetKind,
    seconds: f32,
) -> ([f32; 3], f32) {
    let swim = calibrated.swim.unwrap();
    let forward = |pace| match pace {
        Pace::Run => swim.forward,
        Pace::Walk => swim.walk,
    };
    let handedness = |side| match side {
        StrafeSide::Left => 1.,
        StrafeSide::Right => -1.,
    };
    let (side, along) = match input {
        SwimInput::Idle => (0., 0.),
        SwimInput::Forward(pace) => (0., forward(pace)),
        SwimInput::Backward => (0., -swim.backward),
        SwimInput::Strafe(side, pace) => {
            let strafe = calibrated.strafe.unwrap();
            let scale = match pace {
                Pace::Run => 1.,
                Pace::Walk => {
                    strafe
                        .walk_units_per_second
                        .unwrap_or(strafe.units_per_second)
                        / strafe.units_per_second
                }
            };
            (handedness(side) * swim.strafe * scale, 0.)
        }
        SwimInput::ForwardStrafe(side, pace) => {
            let r = forward(pace) / 2_f32.sqrt();
            (handedness(side) * r, r)
        }
    };
    let (sin, cos) = (heading / 512. * std::f32::consts::TAU).sin_cos();
    velocity.clamp(swim.caps());
    let input = WetInput {
        horizontal: [sin * along + cos * side, cos * along - sin * side],
        vertical: 0.,
        jump: false,
    };
    let mut left = seconds;
    let mut total = [0.; 3];
    let mut traveled = 0.;
    while left > 0. {
        let piece = velocity
            .advance_piece(WetFrameMedium::Water(swim.set_for(kind)), input, left)
            .unwrap();
        total[0] += piece.horizontal[0];
        total[1] += piece.horizontal[1];
        total[2] += piece.vertical;
        traveled += piece.horizontal[0].hypot(piece.horizontal[1]);
        left -= piece.seconds;
    }
    (total, traveled)
}

fn candidate(
    session: &mut MotionSession,
    velocity: &mut WetVelocity,
    frames: &[(Duration, f32, SwimInput, WetKind)],
) -> (Stamped<MovementRequest>, SwimControls) {
    let basis = session.swim_basis().unwrap();
    let mut moved = [0.; 3];
    let mut previous = Duration::ZERO;
    let mut controls = Vec::new();
    for &(until, heading, input, kind) in frames {
        let delta = reference(
            velocity,
            session.calibration().unwrap(),
            heading,
            input,
            kind,
            until.checked_sub(previous).unwrap().as_secs_f32(),
        );
        for (total, delta) in moved.iter_mut().zip(delta) {
            *total += delta;
        }
        controls.push(SwimControl::new(until, heading, kind, input).unwrap());
        previous = until;
    }
    let now = basis.started_at() + previous;
    let request = request(session.position(), moved, frames.last().unwrap().1, now);
    let controls = SwimControls::new(basis, controls).unwrap();
    (request, controls)
}

fn advance(
    session: &mut MotionSession,
    velocity: &mut WetVelocity,
    frames: &[(Duration, f32, SwimInput, WetKind)],
) -> (Stamped<MovementRequest>, SwimControls) {
    let (request, controls) = candidate(session, velocity, frames);
    session
        .send_swim_sample(
            request.as_ref(),
            Some(&controls),
            request.stamp.created,
            |_| Ok(()),
        )
        .unwrap();
    assert_eq!(session.position(), request.command.position);
    assert!(session.swim_basis().is_some());
    (request, controls)
}

#[test]
fn actual_left_and_right_turn_settle_reverse_controls_keep_earned_drift() {
    for side in [StrafeSide::Left, StrafeSide::Right] {
        let start = Instant::now();
        let mut session = owner(start, 0);
        let mut velocity = WetVelocity::default();
        for step in 1..=30_u16 {
            let heading = match step {
                1..=5 => 0.,
                6..=15 => f32::from(step - 5) * 12.,
                16..=20 => 120.,
                _ => (120. - f32::from(step - 20) * 16.).rem_euclid(512.),
            };
            advance(
                &mut session,
                &mut velocity,
                &[(
                    Duration::from_millis(100),
                    heading,
                    SwimInput::Strafe(side, Pace::Run),
                    WetKind::Normal,
                )],
            );
        }
        assert!(session.position().x.hypot(session.position().y) > 0.1);
    }
}

#[test]
fn three_angular_conditions_use_observed_frames_and_report_path_separately_from_chord() {
    for milliseconds in [50_u64, 100, 250] {
        for degrees in [0_f32, 18., 97.56] {
            let start = Instant::now();
            let mut session = owner(start, 0);
            let mut velocity = WetVelocity::default();
            let mut traveled = 0.;
            let mut report_chords = 0.;
            let mut accepted_3d_path = 0.;
            let mut accepted = 0_u16;
            let mut elapsed = 0_u64;
            while elapsed < 10_000 {
                let before = session.position();
                // Multiple real input observations inside each report interval.
                let mut frames = Vec::new();
                let mut at = 0_u64;
                while at < milliseconds {
                    at = (at + 10).min(milliseconds);
                    let seconds = Duration::from_millis(elapsed + at).as_secs_f32();
                    let heading = (degrees * seconds / 360. * 512.).rem_euclid(512.);
                    frames.push((
                        Duration::from_millis(at),
                        heading,
                        SwimInput::Strafe(StrafeSide::Left, Pace::Run),
                        WetKind::Normal,
                    ));
                }
                let mut path_velocity = velocity;
                let mut previous = Duration::ZERO;
                for &(until, heading, input, kind) in &frames {
                    traveled += reference_and_distance(
                        &mut path_velocity,
                        calibration(0),
                        heading,
                        input,
                        kind,
                        until.checked_sub(previous).unwrap().as_secs_f32(),
                    )
                    .1;
                    previous = until;
                }
                let (request, _) = advance(&mut session, &mut velocity, &frames);
                report_chords += (request.command.position.x - before.x)
                    .hypot(request.command.position.y - before.y);
                accepted_3d_path += (request.command.position.x - before.x)
                    .hypot(request.command.position.y - before.y)
                    .hypot(request.command.position.z - before.z);
                accepted += 1;
                elapsed += milliseconds;
            }
            let chord = session.position().x.hypot(session.position().y);
            assert!(traveled > 50. && chord <= traveled + 0.01);
            assert!(report_chords <= traveled + 0.01 && chord <= report_chords + 0.01);
            if degrees > 1. {
                assert!(traveled > chord + 1.);
            }
            let net = [
                session.position().x,
                session.position().y,
                session.position().z,
            ];
            eprintln!("offline_synthetic seconds=10 angular_rate={degrees} sample_ms={milliseconds} accepted={accepted} refused=0 oracle_horizontal_travel={traveled} sum_accepted_horizontal_lengths={report_chords} sum_accepted_3d_lengths={accepted_3d_path} net_displacement={net:?} net_horizontal_length={chord}; local acceptance, not a live replay or server ACK");
        }
    }
}

#[test]
fn partial_frames_and_mixed_normal_controls_match_the_real_recurrence() {
    for rate in [0, 50] {
        let start = Instant::now();
        let mut session = owner(start, rate);
        let mut velocity = WetVelocity::default();
        let inputs = [
            SwimInput::Idle,
            SwimInput::Forward(Pace::Run),
            SwimInput::Backward,
            SwimInput::Strafe(StrafeSide::Left, Pace::Walk),
            SwimInput::Strafe(StrafeSide::Right, Pace::Run),
            SwimInput::ForwardStrafe(StrafeSide::Right, Pace::Run),
            SwimInput::Forward(Pace::Walk),
        ];
        let mut random = 71_u32;
        for sample in 0..120_u16 {
            let mut frames = Vec::new();
            for time in [7_u64, 19, 38, 73, 100] {
                random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let index = usize::try_from(random % 7).unwrap();
                let heading = f32::from(u16::try_from(random % 512).unwrap());
                let kind = if sample % 2 == 0 {
                    WetKind::Normal
                } else {
                    WetKind::Slower
                };
                frames.push((Duration::from_millis(time), heading, inputs[index], kind));
            }
            advance(&mut session, &mut velocity, &frames);
        }
    }
}

#[test]
fn repeated_fixed_heading_backward_obeys_the_existing_zero_and_buffed_rates() {
    for rate in [0, 50] {
        let start = Instant::now();
        let mut session = owner(start, rate);
        let mut velocity = WetVelocity::default();
        let maximum = WetCaps::new(
            calibration(rate).swim.unwrap().set,
            calibration(rate).swim.unwrap().backward,
            0.,
        )
        .horizontal;
        for _ in 0..120 {
            let before = session.position();
            let (request, _) = advance(
                &mut session,
                &mut velocity,
                &[(
                    Duration::from_millis(100),
                    0.,
                    SwimInput::Backward,
                    WetKind::Normal,
                )],
            );
            assert!(before.y - request.command.position.y <= maximum * 0.1 + 0.01);
        }
        let basis = session.swim_basis().unwrap();
        let controls = SwimControls::new(basis, vec![piece(100, 0., SwimInput::Backward)]).unwrap();
        let mut bad = request(
            session.position(),
            [0., -maximum * 0.1 - 0.03, 0.],
            0.,
            basis.started_at() + Duration::from_millis(100),
        );
        // This exceeds only the old backward limit, not an invented total rate.
        bad.command.position.x = session.position().x;
        assert!(session
            .send_swim_sample(
                bad.as_ref(),
                Some(&controls),
                bad.stamp.created,
                |_| panic!("excess backward sent")
            )
            .is_err());
    }
}

#[test]
fn earned_coast_is_integrated_without_an_endpoint_rectangle_or_ninety_frame_cutoff() {
    let mut session = owner(Instant::now(), 0);
    let mut velocity = WetVelocity::default();
    for _ in 0..20 {
        advance(
            &mut session,
            &mut velocity,
            &[(
                Duration::from_millis(100),
                0.,
                SwimInput::Strafe(StrafeSide::Left, Pace::Run),
                WetKind::Normal,
            )],
        );
    }
    for milliseconds in [50, 100, 250, 250, 250, 250, 250, 250] {
        advance(
            &mut session,
            &mut velocity,
            &[(
                Duration::from_millis(milliseconds),
                384.,
                SwimInput::Idle,
                WetKind::Normal,
            )],
        );
    }
    let basis = session.swim_basis().unwrap();
    let controls = SwimControls::new(basis, vec![piece(100, 384., SwimInput::Idle)]).unwrap();
    let cap = calibration(0).swim.unwrap().caps().horizontal;
    let bad = request(
        session.position(),
        [cap * 0.1, 0., 0.],
        384.,
        basis.started_at() + Duration::from_millis(100),
    );
    assert!(session
        .send_swim_sample(
            bad.as_ref(),
            Some(&controls),
            bad.stamp.created,
            |_| panic!("sustained reversed excess sent")
        )
        .is_err());
}

#[test]
fn failed_send_does_not_commit_trial_and_stale_receipts_cannot_restore_it() {
    let start = Instant::now();
    let mut session = owner(start, 0);
    let mut velocity = WetVelocity::default();
    let moved = reference(
        &mut velocity,
        calibration(0),
        0.,
        SwimInput::Forward(Pace::Run),
        WetKind::Normal,
        0.1,
    );
    let basis = session.swim_basis().unwrap();
    let controls =
        SwimControls::new(basis, vec![piece(100, 0., SwimInput::Forward(Pace::Run))]).unwrap();
    let request = request(
        session.position(),
        moved,
        0.,
        start + Duration::from_millis(100),
    );
    let before = format!("{session:?}");
    assert!(session
        .send_swim_sample(
            request.as_ref(),
            Some(&controls),
            request.stamp.created,
            |_| anyhow::bail!("mock failed send")
        )
        .is_err());
    assert_eq!(format!("{session:?}"), before);
    session
        .send_swim_sample(
            request.as_ref(),
            Some(&controls),
            request.stamp.created,
            |_| Ok(()),
        )
        .unwrap();
    assert_ne!(session.swim_basis(), Some(basis));
    assert!(session
        .send_swim_sample(
            request.as_ref(),
            Some(&controls),
            request.stamp.created,
            |_| panic!("stale move sent")
        )
        .is_err());
}

#[test]
fn only_a_step_turned_by_a_solid_may_end_a_frame_behind_its_heading() {
    let start = Instant::now();
    let caps = calibration(0).swim.unwrap().caps();
    // A rising frame's push is longer than its travel ahead: a hop's first
    // one rises about 0.7 on top of the stroke.
    let frame = caps.frame;
    assert!(frame > caps.horizontal / 60.0 + 0.7, "{frame}");
    assert!(frame < 1.5, "{frame}");
    let sent = |behind: f32, deflected: bool| {
        let mut session = owner(start, 0);
        let mut step = request(
            Position::default(),
            [0., -behind, 0.],
            0.,
            start + Duration::from_millis(100),
        );
        step.command.deflected = deflected;
        session
            .send_swim_sample(step.as_ref(), None, step.stamp.created, |_| Ok(()))
            .is_ok()
    };
    assert!(!sent(frame * 0.9, false));
    assert!(sent(frame * 0.9, true));
    assert!(!sent(frame * 1.1 + 0.02, true));
}

#[test]
fn uncertainty_does_not_gain_directional_credit_even_inside_the_total_cap() {
    for heading in [12., 64., 128., 256.] {
        let start = Instant::now();
        let mut session = owner(start, 0);
        let radians = heading / 512. * std::f32::consts::TAU;
        // From rest, a stroke that turns can point all its own input
        // behind, which builds about 0.3 units in 100 ms at this cap; more
        // than that behind is not the program's.
        let bad = request(
            Position::default(),
            [-0.4 * radians.sin(), -0.4 * radians.cos(), 0.],
            heading,
            start + Duration::from_millis(100),
        );
        assert!(session
            .send_swim_sample(bad.as_ref(), None, bad.stamp.created, |_| panic!(
                "unknown backward motion sent"
            ))
            .is_err());
        assert!(session.swim_basis().is_none());
    }
}

#[test]
fn omitted_or_unexplained_controls_use_legacy_checks_and_never_seed_from_average() {
    let start = Instant::now();
    let mut session = owner(start, 0);
    let basis = session.swim_basis().unwrap();
    let controls = SwimControls::new(basis, vec![piece(100, 0., SwimInput::Idle)]).unwrap();
    let request = request(
        Position::default(),
        [0., 0.2, 0.],
        0.,
        start + Duration::from_millis(100),
    );
    // The old ordinary forward endpoint is legal, though this trace cannot explain it.
    session
        .send_swim_sample(
            request.as_ref(),
            Some(&controls),
            request.stamp.created,
            |_| Ok(()),
        )
        .unwrap();
    assert!(session.swim_basis().is_none());
    session
        .correct(request.command.position, request.stamp.created)
        .unwrap();
    session
        .calibrate(calibration(0), request.stamp.created)
        .unwrap();
    assert!(session.swim_basis().is_some());
    let next = request.stamp.created + Duration::from_millis(100);
    let idle = super::super::Stamp {
        session_id: 11,
        created: next,
    }
    .on(MovementRequest::new(
        MovementMode::Swim,
        request.command.position,
    ));
    session
        .send_swim_sample(idle.as_ref(), None, next, |_| Ok(()))
        .unwrap();
    assert!(session.swim_basis().is_none());
}

#[test]
fn real_correction_replaces_the_anchor_but_local_unknown_entry_cannot_reset_it() {
    let start = Instant::now();
    let mut session = owner(start, 0);
    let old = session.swim_basis().unwrap();
    let corrected = Position {
        x: 10.,
        ..Position::default()
    };
    let now = start + Duration::from_secs(1);
    session.correct(corrected, now).unwrap();
    assert!(session.swim_basis().is_none()); // calibration revoked
    session.calibrate(calibration(0), now).unwrap();
    assert_ne!(session.swim_basis(), Some(old));
    let controls = SwimControls::new(old, vec![piece(100, 0., SwimInput::Idle)]).unwrap();
    let bad = request(
        corrected,
        [0., -0.1, 0.],
        0.,
        now + Duration::from_millis(100),
    );
    assert!(session
        .send_swim_sample(
            bad.as_ref(),
            Some(&controls),
            bad.stamp.created,
            |_| panic!("pre-correction state reused")
        )
        .is_err());
    session.withdraw_swim_controls();
    session.calibrate(calibration(0), now).unwrap();
    assert!(session.swim_basis().is_none());
}

#[test]
fn complete_span_is_required_and_no_input_precedes_its_grant() {
    let start = Instant::now();
    let mut session = MotionSession::new(11, 7, Position::default(), start)
        .unwrap()
        .with_swimming(true)
        .with_heading_snapshots(true);
    session
        .calibrate(calibration(0), start + Duration::from_millis(50))
        .unwrap();
    let basis = session.swim_basis().unwrap();
    let controls = SwimControls::new(
        basis,
        vec![
            piece(50, 0., SwimInput::Idle),
            piece(150, 0., SwimInput::Forward(Pace::Run)),
        ],
    )
    .unwrap();
    let mut velocity = WetVelocity::default();
    let mut moved = reference(
        &mut velocity,
        calibration(0),
        0.,
        SwimInput::Idle,
        WetKind::Normal,
        0.05,
    );
    let after = reference(
        &mut velocity,
        calibration(0),
        0.,
        SwimInput::Forward(Pace::Run),
        WetKind::Normal,
        0.1,
    );
    for (a, b) in moved.iter_mut().zip(after) {
        *a += b;
    }
    let request = request(
        Position::default(),
        moved,
        0.,
        start + Duration::from_millis(150),
    );
    session
        .send_swim_sample(
            request.as_ref(),
            Some(&controls),
            request.stamp.created,
            |_| Ok(()),
        )
        .unwrap();
    assert!(session.swim_basis().is_some());
    let basis = session.swim_basis().unwrap();
    let incomplete = SwimControls::new(basis, vec![piece(50, 128., SwimInput::Idle)]).unwrap();
    let bad = super::super::Stamp {
        session_id: 11,
        created: request.stamp.created + Duration::from_millis(100),
    }
    .on(MovementRequest::new(
        MovementMode::Swim,
        Position {
            x: session.position().x - 0.1,
            heading: 128.,
            ..session.position()
        },
    ));
    assert!(session
        .send_swim_sample(
            bad.as_ref(),
            Some(&incomplete),
            bad.stamp.created,
            |_| panic!("incomplete span credited")
        )
        .is_err());
}

#[test]
fn malformed_observations_have_no_phase_or_velocity_escape_hatch() {
    let session = owner(Instant::now(), 0);
    let basis = session.swim_basis().unwrap();
    for heading in [f32::NAN, f32::INFINITY, -1., 512.] {
        assert!(SwimControl::new(
            Duration::from_millis(100),
            heading,
            WetKind::Normal,
            SwimInput::Idle,
        )
        .is_err());
    }
    for pieces in [
        vec![],
        vec![piece(0, 0., SwimInput::Idle)],
        vec![
            piece(100, 0., SwimInput::Idle),
            piece(100, 0., SwimInput::Idle),
        ],
        vec![piece(251, 0., SwimInput::Idle)],
        vec![piece(1, 0., SwimInput::Idle); 65],
    ] {
        assert!(SwimControls::new(basis, pieces).is_err());
    }
}

#[test]
fn native_pitch_keeps_full_horizontal_input_and_no_fraction_can_fit_an_endpoint() {
    let start = Instant::now();
    let calibrated = calibration(0);
    let swim = calibrated.swim.unwrap();
    let mut horizontal: Option<f32> = None;
    for pitch in [
        0.0_f32,
        std::f32::consts::FRAC_PI_4,
        -std::f32::consts::FRAC_PI_4,
    ] {
        let mut session = owner(start, 0);
        let mut physical = WetVelocity::default();
        // The native/controller path keeps full horizontal input and adds
        // sin(pitch) only to vertical input; this is a synthetic oracle.
        let (across, up) = physical.advance(
            swim.set_for(WetKind::Normal),
            WetInput {
                horizontal: [0., swim.forward],
                vertical: swim.forward * pitch.sin(),
                jump: false,
            },
            0.1,
        );
        if let Some(expected) = horizontal {
            assert!((across[1] - expected).abs() < 1e-6);
        }
        horizontal = Some(across[1]);
        let basis = session.swim_basis().unwrap();
        let controls =
            SwimControls::new(basis, vec![piece(100, 0., SwimInput::Forward(Pace::Run))]).unwrap();
        let request = request(
            session.position(),
            [across[0], across[1], up],
            0.,
            start + Duration::from_millis(100),
        );
        session
            .send_swim_sample(
                request.as_ref(),
                Some(&controls),
                request.stamp.created,
                |_| Ok(()),
            )
            .unwrap();
        assert!(session.swim_basis().is_some());
    }
    let mut session = owner(start, 0);
    let basis = session.swim_basis().unwrap();
    let controls =
        SwimControls::new(basis, vec![piece(100, 0., SwimInput::Forward(Pace::Run))]).unwrap();
    let endpoint = request(
        session.position(),
        [0., horizontal.unwrap() * 0.5, 0.],
        0.,
        start + Duration::from_millis(100),
    );
    // A shorter endpoint can be legal under the old cap after collision,
    // but no caller-selected fraction can grant it owned replay continuity.
    session
        .send_swim_sample(
            endpoint.as_ref(),
            Some(&controls),
            endpoint.stamp.created,
            |_| Ok(()),
        )
        .unwrap();
    assert!(session.swim_basis().is_none());
}

#[test]
fn sub_rounding_clock_pieces_cannot_recover_an_unavailable_phase() {
    let start = Instant::now();
    let mut session = owner(start, 0);
    let basis = session.swim_basis().unwrap();
    let mut pieces = Vec::new();
    for micros in 1..=20 {
        pieces.push(
            SwimControl::new(
                Duration::from_micros(micros),
                0.,
                WetKind::Normal,
                SwimInput::Idle,
            )
            .unwrap(),
        );
    }
    pieces.push(piece(100, 0., SwimInput::Idle));
    let controls = SwimControls::new(basis, pieces).unwrap();
    assert!(session
        .wet
        .trial(
            11,
            &controls,
            calibration(0),
            0.,
            start + Duration::from_millis(100),
            start,
            [0.0; 3],
        )
        .is_err());
    let request = request(
        Position::default(),
        [0.; 3],
        0.,
        start + Duration::from_millis(100),
    );
    // The ordinary still sample remains legal, but cannot resurrect a phase.
    session
        .send_swim_sample(
            request.as_ref(),
            Some(&controls),
            request.stamp.created,
            |_| Ok(()),
        )
        .unwrap();
    assert!(session.swim_basis().is_none());
}

#[test]
fn calibration_modes_holds_and_explicit_withdrawal_destroy_continuity() {
    let start = Instant::now();
    for seam in 0..9 {
        let mut session = owner(start, 0);
        let mut velocity = WetVelocity::default();
        advance(
            &mut session,
            &mut velocity,
            &[(
                Duration::from_millis(100),
                0.,
                SwimInput::Forward(Pace::Run),
                WetKind::Normal,
            )],
        );
        let now = start + Duration::from_millis(100);
        match seam {
            0 => session.calibrate(calibration(50), now).unwrap(),
            1 => session.withdraw_swim_controls(),
            2 => session.set_hold(Hold::Stunned),
            3 => session.stop_voluntary(),
            4 => session.withdraw(),
            5 => {
                let request = Stamp {
                    session_id: 11,
                    created: now + Duration::from_millis(100),
                }
                .on(MovementRequest::new(
                    MovementMode::Forward,
                    Position {
                        y: session.position().y + 0.1,
                        ..session.position()
                    },
                ));
                session
                    .send_move_sample(request.as_ref(), request.stamp.created, |_| Ok(()))
                    .unwrap();
            }
            6 => {
                let mut options = session.options();
                options.fly = true;
                session.set_options(options, now).unwrap();
            }
            7 => session = session.with_swimming(false).with_swimming(true),
            _ => {
                session = session
                    .with_heading_snapshots(false)
                    .with_heading_snapshots(true);
            }
        }
        assert!(session.swim_basis().is_none());
    }
}

#[test]
fn a_server_reset_during_a_hold_does_not_authorize_wet_input_until_new_continuity() {
    let start = Instant::now();
    let mut session = owner(start, 0);
    session.set_hold(Hold::Frozen);
    let now = start + Duration::from_secs(1);
    session.correct(Position::default(), now).unwrap();
    session.calibrate(calibration(0), now).unwrap();
    assert!(session.swim_basis().is_none());
    session.set_hold(Hold::None);
    assert!(session.swim_basis().is_none());
    session.correct(Position::default(), now).unwrap();
    session.calibrate(calibration(0), now).unwrap();
    assert!(session.swim_basis().is_some());
}

#[test]
fn a_replayed_horizontal_endpoint_still_obeys_vertical_caps_and_ordinary_timing() {
    let start = Instant::now();
    let mut session = owner(start, 0);
    let basis = session.swim_basis();
    let mut velocity = WetVelocity::default();
    let (mut proposed, controls) = candidate(
        &mut session,
        &mut velocity,
        &[(
            Duration::from_millis(100),
            0.,
            SwimInput::Forward(Pace::Run),
            WetKind::Normal,
        )],
    );
    proposed.command.position.z += 100.;
    assert!(session
        .send_swim_sample(
            proposed.as_ref(),
            Some(&controls),
            proposed.stamp.created,
            |_| panic!("vertical cap bypassed")
        )
        .is_err());
    assert_eq!(session.swim_basis(), basis);
    let too_soon = request(
        Position::default(),
        [0., -0.1, 0.],
        0.,
        start + Duration::from_millis(10),
    );
    assert!(session
        .send_swim_sample(too_soon.as_ref(), None, too_soon.stamp.created, |_| panic!(
            "cadence bypassed"
        ))
        .is_err());
}

#[test]
fn accepting_owned_controls_does_not_change_the_existing_report_gate() {
    let start = Instant::now();
    let gate = UpdateGate::Flagged {
        pack: |sample| sample.packet(),
        rule: FlagRule {
            spacing: Duration::from_millis(280),
            heading_step: 0.,
            ..super::super::TITANIUM_FLAGS
        },
    };
    let mut controlled = owner(start, 0).with_gate(Some(gate));
    let mut legacy = owner(start, 0).with_gate(Some(gate));
    let mut velocity = WetVelocity::default();
    let mut controlled_packets = Vec::new();
    let mut legacy_packets = Vec::new();
    for _ in 0..24 {
        let (request, controls) = candidate(
            &mut controlled,
            &mut velocity,
            &[(
                Duration::from_millis(100),
                0.,
                SwimInput::Forward(Pace::Run),
                WetKind::Normal,
            )],
        );
        controlled
            .send_swim_sample(
                request.as_ref(),
                Some(&controls),
                request.stamp.created,
                |packet| {
                    controlled_packets.push(*packet);
                    Ok(())
                },
            )
            .unwrap();
        legacy
            .send_move_sample(request.as_ref(), request.stamp.created, |packet| {
                legacy_packets.push(*packet);
                Ok(())
            })
            .unwrap();
        assert_eq!(controlled.position(), legacy.position());
        assert!(controlled.swim_basis().is_some());
    }
    assert_eq!(controlled_packets, legacy_packets);
    assert!(controlled_packets.len() < 24 && controlled_packets.len() > 1);
}

#[test]
fn foreign_receipts_and_favorable_endpoint_arcs_do_not_authorize_backing() {
    let start = Instant::now();
    let mut foreign = MotionSession::new(12, 7, Position::default(), start)
        .unwrap()
        .with_swimming(true)
        .with_heading_snapshots(true);
    foreign.calibrate(calibration(0), start).unwrap();
    let mut session = owner(start, 0);
    let controls = SwimControls::new(
        foreign.swim_basis().unwrap(),
        vec![piece(100, 0., SwimInput::Idle)],
    )
    .unwrap();
    let bad = request(
        Position::default(),
        [0., -0.1, 0.],
        0.,
        start + Duration::from_millis(100),
    );
    assert!(session
        .send_swim_sample(
            bad.as_ref(),
            Some(&controls),
            bad.stamp.created,
            |_| panic!("foreign basis used")
        )
        .is_err());
    for quarter in 1..=8_u16 {
        let mut session = owner(start, 0);
        let from_heading = (f32::from(quarter - 1) * 128.).rem_euclid(512.);
        let to_heading = (from_heading + 128.).rem_euclid(512.);
        let (sin, cos) = (to_heading / 512. * std::f32::consts::TAU).sin_cos();
        let controls = SwimControls::new(
            session.swim_basis().unwrap(),
            vec![piece(
                100,
                from_heading,
                SwimInput::Strafe(StrafeSide::Right, Pace::Run),
            )],
        )
        .unwrap();
        // Beyond what a turning stroke's own input builds from rest.
        let bad = request(
            Position::default(),
            [-0.4 * sin, -0.4 * cos, 0.],
            to_heading,
            start + Duration::from_millis(100),
        );
        assert!(session
            .send_swim_sample(
                bad.as_ref(),
                Some(&controls),
                bad.stamp.created,
                |_| panic!("fitted heading arc used")
            )
            .is_err());
    }
}

#[path = "swim_scene_tests.rs"]
mod scene_tests;
