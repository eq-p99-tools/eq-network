//! State sampling retains the ordinary transaction, budgets and native gate.
#![allow(
    clippy::float_cmp,
    reason = "Exact assigned samples and unchanged ownership are the assertion"
)]
use super::{
    tests::{request, setup},
    *,
};

#[test]
fn ground_state_separates_travel_velocity_and_forward_input() {
    let start = Instant::now();
    let mut owner = running(setup(start));
    for (ms, x, velocity) in [(100, 0.35, 2.), (200, 0.45, 0.)] {
        let sample = request(start + Duration::from_millis(ms), x);
        owner
            .try_send_ground_sample(
                sample.as_ref(),
                GroundState::new([velocity, 0.], false).unwrap(),
                sample.stamp.created,
                |p| {
                    assert_eq!(p.position, sample.command.position);
                    assert_eq!(p.delta, [velocity * 0.05, 0., 0.]);
                    assert_eq!(p.animation, 0);
                    Ok(())
                },
            )
            .unwrap();
    }
    assert!(
        !owner.stop_pending(),
        "no third zero-endpoint request needed"
    );
}

#[test]
fn ground_state_keeps_merged_history_recording_inside_the_same_transaction() {
    use crate::movement::{MovementPath, MovementPoint, TITANIUM_UPDATE_COUNTER};
    let start = Instant::now();
    let mut owner = running(setup(start))
        .with_counter(TITANIUM_UPDATE_COUNTER)
        .with_history(true);
    let mut sample = request(start + Duration::from_millis(100), 0.3);
    sample.command.history = Some(
        MovementPath::new(vec![
            MovementPoint {
                elapsed: Duration::ZERO,
                position: Position::default(),
            },
            MovementPoint {
                elapsed: Duration::from_millis(50),
                position: Position {
                    x: 0.1,
                    ..Position::default()
                },
            },
            MovementPoint {
                elapsed: Duration::from_millis(100),
                position: sample.command.position,
            },
        ])
        .unwrap(),
    );
    let state = GroundState::new([1., 0.], false).unwrap();
    assert!(owner
        .try_send_ground_sample(
            sample.as_ref(),
            state,
            sample.stamp.created,
            |_| anyhow::bail!("failed transport")
        )
        .is_err());
    assert_eq!(owner.position(), Position::default());
    assert_eq!(owner.history.as_ref().unwrap().frames, 0);
    assert_eq!(owner.discarded_history_paths(), (0, None));
    owner
        .try_send_ground_sample(sample.as_ref(), state, sample.stamp.created, |_| Ok(()))
        .unwrap();
    assert_eq!(owner.position(), sample.command.position);
    assert_eq!(owner.current_ground, Some(state));
    assert!(owner.history.as_ref().unwrap().frames > 0);
    assert_eq!(owner.discarded_history_paths(), (0, None));
}

#[test]
fn ground_state_waits_for_a_new_genuine_stamp_without_owner_changes() {
    let start = Instant::now();
    let mut owner = setup(start);
    let state = GroundState::new([1., 0.], true).unwrap();
    let first = request(start + Duration::from_millis(100), 0.1);
    owner
        .try_send_ground_sample(first.as_ref(), state, first.stamp.created, |_| Ok(()))
        .unwrap();
    let before = (
        owner.position(),
        owner.sampled(),
        owner.last_sent,
        owner.counter.entries(),
        owner.stop_context(),
    );
    let early = request(start + Duration::from_millis(116), 0.15);
    for now in [early.stamp.created, start + Duration::from_millis(150)] {
        assert_eq!(
            owner
                .try_send_ground_sample(early.as_ref(), state, now, |_| panic!("early transport"))
                .unwrap(),
            GroundSampleResult::WaitingForInterval
        );
        assert_eq!(
            (
                owner.position(),
                owner.sampled(),
                owner.last_sent,
                owner.counter.entries(),
                owner.stop_context()
            ),
            before
        );
    }
    let fresh = request(start + Duration::from_millis(150), 0.2);
    assert_eq!(
        owner
            .try_send_ground_sample(fresh.as_ref(), state, fresh.stamp.created, |_| Ok(()))
            .unwrap(),
        GroundSampleResult::Accepted
    );
}

#[test]
fn ground_state_preserves_caps_and_transport_rollback() {
    let start = Instant::now();
    for velocity in [[6.01, 0.], [0., 6.01], [4.3, 4.3]] {
        let mut owner = running(setup(start));
        let sample = request(start + Duration::from_millis(100), 0.5);
        assert!(owner
            .try_send_ground_sample(
                sample.as_ref(),
                GroundState::new(velocity, true).unwrap(),
                sample.stamp.created,
                |_| panic!("excess velocity")
            )
            .is_err());
        assert_eq!(
            (owner.position(), owner.sampled()),
            (Position::default(), start)
        );
    }
    let mut owner = running(setup(start));
    let sample = request(start + Duration::from_millis(100), 1.0);
    assert!(owner
        .try_send_ground_sample(
            sample.as_ref(),
            GroundState::new([0.; 2], false).unwrap(),
            sample.stamp.created,
            |_| panic!("excess position")
        )
        .is_err());
    let valid = request(start + Duration::from_millis(100), 0.37);
    let state = GroundState::new([0.; 2], false).unwrap();
    assert!(owner
        .try_send_ground_sample(
            valid.as_ref(),
            state,
            valid.stamp.created,
            |_| anyhow::bail!("test transport refusal")
        )
        .is_err());
    assert_eq!(
        (owner.position(), owner.sampled()),
        (Position::default(), start)
    );
    assert!(owner.last_update.is_none());
    owner
        .try_send_ground_sample(valid.as_ref(), state, valid.stamp.created, |_| Ok(()))
        .unwrap();
    assert_eq!(owner.position(), valid.command.position);
    assert!(GroundState::new([f32::NAN, 0.], true).is_err());
    assert!(GroundState::new([0., f32::INFINITY], false).is_err());
}

/// A player whose last accepted step ran at the granted 6 units a second.
fn running(mut owner: MotionSession) -> MotionSession {
    owner.ground_frames = GroundFrames::after_step(6.);
    owner
}

fn native_owner(start: Instant) -> MotionSession {
    running(setup(start)).with_gate(Some(UpdateGate::Flagged {
        pack: |p| p.packet(),
        rule: super::super::TITANIUM_FLAGS,
    }))
}

#[test]
fn ground_state_coalesces_a_gated_start_stop_into_one_native_report() {
    let start = Instant::now();
    let mut owner = running(native_owner(start));
    for (ms, x, velocity, input) in [(100, 0.4, 6., true), (200, 0.6, 0., false)] {
        let sample = request(start + Duration::from_millis(ms), x);
        owner
            .try_send_ground_sample(
                sample.as_ref(),
                GroundState::new([velocity, 0.], input).unwrap(),
                sample.stamp.created,
                |_| panic!("inside native spacing"),
            )
            .unwrap();
    }
    let mut reports = Vec::new();
    assert!(owner
        .tick_sample(start + Duration::from_millis(281), |p| {
            reports.push(*p);
            Ok(())
        })
        .unwrap());
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].position.x, 0.6);
    assert_eq!(reports[0].delta, [0.; 3]);
    assert_eq!(reports[0].animation, 0);
    assert!(!owner
        .tick_sample(start + Duration::from_millis(300), |_| panic!(
            "forced final report"
        ))
        .unwrap());
}

#[test]
fn ground_state_separate_start_stop_have_two_reports_without_a_third() {
    let start = Instant::now();
    let mut owner = running(native_owner(start));
    let mut reports = Vec::new();
    for (ms, x, velocity, input) in [
        (300, 0.5, 6., true),
        (400, 0.6, 0.5, false),
        (500, 0.62, 0., false),
    ] {
        let sample = request(start + Duration::from_millis(ms), x);
        owner
            .try_send_ground_sample(
                sample.as_ref(),
                GroundState::new([velocity, 0.], input).unwrap(),
                sample.stamp.created,
                |p| {
                    reports.push(*p);
                    Ok(())
                },
            )
            .unwrap();
    }
    assert_eq!(reports.len(), 1);
    assert!(owner
        .tick_sample(start + Duration::from_millis(581), |p| {
            reports.push(*p);
            Ok(())
        })
        .unwrap());
    assert_eq!(reports.len(), 2);
    assert_eq!(reports[1].position.x, 0.62);
    assert_eq!(reports[1].delta, [0.; 3]);
    assert_eq!(reports[1].animation, 0);
    assert!(!owner
        .tick_sample(start + Duration::from_millis(582), |_| panic!(
            "forced third report"
        ))
        .unwrap());
}

#[test]
fn ground_state_matches_the_legacy_float_interval_boundary_and_packet() {
    let start = Instant::now();
    for nanos in [49_999_990, 49_999_999, 50_000_000, 50_000_001] {
        let (mut old, mut new) = (setup(start), setup(start));
        let sample = request(start + Duration::from_nanos(nanos), 0.1);
        let state = GroundState::new(
            [
                sample.command.position.x / old.guard.interval(sample.stamp.created),
                0.,
            ],
            true,
        )
        .unwrap();
        let mut old_packet = None;
        let legacy = old.send_move_sample(sample.as_ref(), sample.stamp.created, |p| {
            old_packet = Some(p.packet()?.body);
            Ok(())
        });
        let mut new_packet = None;
        let result = new
            .try_send_ground_sample(sample.as_ref(), state, sample.stamp.created, |p| {
                new_packet = Some(p.packet()?.body);
                Ok(())
            })
            .unwrap();
        assert_eq!(legacy.is_ok(), result == GroundSampleResult::Accepted);
        assert_eq!(old_packet, new_packet);
    }
}

/// A frame's travel, velocity and animation as a ground sample, accepted
/// or not, leaving everything unchanged when refused.
fn ground(
    owner: &mut MotionSession,
    created: Instant,
    x: f32,
    velocity: f32,
) -> Result<Option<PositionPacket>> {
    let sample = request(created, x);
    let before = (owner.position(), owner.sampled());
    let mut sent = None;
    let result = owner.try_send_ground_sample(
        sample.as_ref(),
        GroundState::new([velocity, 0.], true).unwrap(),
        created,
        |packet| {
            sent = Some(*packet);
            Ok(())
        },
    );
    match result {
        Ok(GroundSampleResult::Accepted) => {
            assert_eq!(owner.position(), sample.command.position);
            Ok(sent)
        }
        Ok(other) => panic!("unexpected {other:?}"),
        Err(error) => {
            assert_eq!((owner.position(), owner.sampled()), before);
            Err(error)
        }
    }
}

#[test]
fn ground_state_keeps_moving_across_a_speed_change_in_place() {
    // A speed buff (6 to 12 units a second) granted in place halfway into
    // the sample under way. The ground frames after it once all failed the
    // same way, so no sample was ever accepted again and the player froze.
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut owner = running(setup(start));
    let mut faster = owner.calibration().unwrap();
    faster.units_per_second = 12.;
    owner.calibrate(faster, at(50)).unwrap();
    // The first frame that knows of it: 0.625 of 6 and 0.375 of 12, 8.25.
    assert!(ground(&mut owner, at(100), 0.8, 8.3).is_err());
    assert!(ground(&mut owner, at(100), 0.85, 8.25).is_err());
    let packet = ground(&mut owner, at(100), 0.825, 8.25).unwrap().unwrap();
    assert_eq!(packet.delta, [8.25 * 0.05, 0., 0.]);
    assert_eq!(packet.animation, 12);
    // Every later frame nears the new speed, and goes no further than that.
    let (mut x, mut speed) = (0.825, 8.25_f32);
    for ms in (150..=1000).step_by(50) {
        speed = speed.mul_add(0.625, 12. * 0.375);
        assert!(ground(&mut owner, at(ms), x + speed * 0.05 + 0.02, speed).is_err());
        x += speed * 0.05;
        ground(&mut owner, at(ms), x, speed).unwrap();
    }
    assert!((speed - 12.).abs() < 0.01);
}

#[test]
fn ground_state_slowed_in_place_slides_down_from_when_the_host_can_have_heard() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut owner = running(setup(start));
    let mut snared = owner.calibration().unwrap();
    snared.units_per_second = 3.;
    owner.calibrate(snared, at(50)).unwrap();
    // The host may not have heard of the snare for 250 ms.
    for ms in [100_u64, 200, 300] {
        #[allow(clippy::cast_precision_loss, reason = "Small test times")]
        let x = ms as f32 * 0.006;
        assert!(ground(&mut owner, at(ms), x, 6.01).is_err());
        ground(&mut owner, at(ms), x, 6.).unwrap();
    }
    // Then its frames go by the program's step toward the slower speed.
    let first = 6. * 0.625 + 3. * 0.375;
    assert!(ground(&mut owner, at(350), 1.8 + 0.2, 6.).is_err());
    assert!(ground(&mut owner, at(350), 1.8 + first * 0.05 + 0.02, first).is_err());
    ground(&mut owner, at(350), 1.8 + first * 0.05, first).unwrap();
}

#[test]
fn ground_state_keeps_moving_as_the_run_speed_option_changes() {
    use crate::movement::{MovementOptions, RunSpeedMultiplier};
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let option = |percent| MovementOptions {
        run_speed_multiplier: RunSpeedMultiplier::from_percent(percent).unwrap(),
        ..MovementOptions::default()
    };
    let mut owner = setup(start);
    owner.set_options(option(140), start).unwrap();
    let mut owner = running(owner);
    // The host speeds up to its option.
    let (mut x, mut speed) = (0., 6.0_f32);
    for ms in (50..=600).step_by(50) {
        speed = speed.mul_add(0.625, 8.4 * 0.375);
        x += speed * 0.05;
        ground(&mut owner, at(ms), x, speed).unwrap();
    }
    // Its last frame at the faster option comes after the slower one, which
    // it was made just before.
    owner.set_options(option(100), at(651)).unwrap();
    speed = speed.mul_add(0.625, 8.4 * 0.375);
    x += speed * 0.05;
    ground(&mut owner, at(650), x, speed).unwrap();
    // Then it slows down, and gains nothing from the option it had.
    for ms in (700..=1200).step_by(50) {
        speed = speed.mul_add(0.625, 6. * 0.375);
        x += speed * 0.05;
        assert!(ground(&mut owner, at(ms), x + 0.02 + speed * 0.05, speed).is_err());
        ground(&mut owner, at(ms), x, speed).unwrap();
    }
    assert!(ground(&mut owner, at(1250), x + 7. * 0.05, 7.).is_err());
    assert!((speed - 6.).abs() < 0.02);
}

#[test]
fn ground_state_rooted_and_freed_in_place_earns_nothing_while_rooted() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut owner = running(setup(start));
    ground(&mut owner, at(60), 0.36, 6.).unwrap();
    ground_waits(&mut owner, at(90), 0.54, 6.);
    owner.root(at(95)).unwrap();
    // What the frames before the root earned stays; no frame earns more.
    assert!(ground(&mut owner, at(120), 0.56, 0.1).is_err());
    assert!(ground(&mut owner, at(120), 0.56, 0.).is_err());
    ground(&mut owner, at(120), 0.54, 0.).unwrap();
    assert!(ground(&mut owner, at(170), 0.56, 0.).is_err());
    ground(&mut owner, at(170), 0.54, 0.).unwrap();
    // Freed, the player starts from rest.
    owner
        .calibrate(setup(start).calibration().unwrap(), at(180))
        .unwrap();
    assert!(ground(&mut owner, at(230), 0.54 + 0.05, 2.3).is_err());
    ground(&mut owner, at(230), 0.54 + 0.11, 2.25).unwrap();
}

/// A frame inside the shortest interval, seen and not taken.
fn ground_waits(owner: &mut MotionSession, created: Instant, x: f32, velocity: f32) {
    let sample = request(created, x);
    let state = GroundState::new([velocity, 0.], true).unwrap();
    assert_eq!(
        owner
            .try_send_ground_sample(sample.as_ref(), state, created, |_| panic!("early"))
            .unwrap(),
        GroundSampleResult::WaitingForInterval
    );
}

#[test]
fn ground_state_a_wait_passes_after_a_root_whatever_velocity_it_holds() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut owner = running(setup(start));
    ground(&mut owner, at(60), 0.36, 6.).unwrap();
    owner.root(at(70)).unwrap();
    // The host's simulation stands still, holding what it had.
    ground(&mut owner, at(120), 0.36, 6.).unwrap();
    // It goes nowhere, and no wait earned travel for later.
    assert!(ground(&mut owner, at(180), 0.38, 6.).is_err());
    assert!(ground(&mut owner, at(180), 0.38, 0.).is_err());
}

#[test]
fn ground_state_does_not_cross_a_correction_epoch() {
    let start = Instant::now();
    let mut owner = setup(start);
    let state = GroundState::new([1., 0.], true).unwrap();
    let next = request(start + Duration::from_millis(200), 0.2);
    owner
        .try_send_ground_sample(next.as_ref(), state, next.stamp.created, |_| Ok(()))
        .unwrap();
    let corrected = Position {
        x: -1.,
        ..Position::default()
    };
    let now = start + Duration::from_millis(250);
    let mut changed = owner.calibration().unwrap();
    owner.correct(corrected, now).unwrap();
    changed.units_per_second = 3.;
    owner.calibrate(changed, now).unwrap();
    assert!(owner
        .try_send_ground_sample(next.as_ref(), state, now, |_| panic!(
            "old correction epoch"
        ))
        .is_err());
    assert_eq!(owner.position(), corrected);
}

#[test]
fn ground_state_input_request_survives_a_tap_inside_the_minimum_interval() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut owner = native_owner(start);
    let idle = request(at(300), 0.);
    owner
        .try_send_ground_sample(
            idle.as_ref(),
            GroundState::new([0.; 2], false).unwrap(),
            at(300),
            |_| Ok(()),
        )
        .unwrap();
    for (ms, x, velocity, input) in [(316, 0.03, 2., true), (333, 0.05, 1., false)] {
        let sample = request(at(ms), x);
        owner
            .observe_ground_input(
                sample.stamp,
                MovementMode::Forward,
                input,
                sample.stamp.created,
            )
            .unwrap();
        assert_eq!(
            owner
                .try_send_ground_sample(
                    sample.as_ref(),
                    GroundState::new([velocity, 0.], input).unwrap(),
                    sample.stamp.created,
                    |_| panic!("too-early pose sent")
                )
                .unwrap(),
            GroundSampleResult::WaitingForInterval
        );
        assert_eq!(owner.position(), idle.command.position);
    }
    let final_state = request(at(350), 0.06);
    owner
        .observe_ground_input(
            final_state.stamp,
            MovementMode::Forward,
            false,
            final_state.stamp.created,
        )
        .unwrap();
    owner
        .try_send_ground_sample(
            final_state.as_ref(),
            GroundState::new([0.; 2], false).unwrap(),
            final_state.stamp.created,
            |_| panic!("inside native spacing"),
        )
        .unwrap();
    let mut count = 0;
    assert!(owner
        .tick_sample(at(581), |p| {
            count += 1;
            assert_eq!(p.position, final_state.command.position);
            assert_eq!(p.delta, [0.; 3]);
            Ok(())
        })
        .unwrap());
    assert_eq!(count, 1);
    assert!(!owner
        .tick_sample(at(582), |_| panic!("extra final report"))
        .unwrap());
}

#[test]
fn ground_state_waits_instead_of_sending_a_stale_current_state() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut owner = running(native_owner(start));
    let mut sent = Vec::new();
    let first = request(at(300), 0.4);
    owner
        .try_send_ground_sample(
            first.as_ref(),
            GroundState::new([6., 0.], true).unwrap(),
            at(300),
            |p| {
                sent.push(*p);
                Ok(())
            },
        )
        .unwrap();
    let early = request(at(316), 0.45);
    let released = GroundState::new([2., 0.], false).unwrap();
    assert_eq!(
        owner
            .try_send_ground_sample(early.as_ref(), released, at(316), |_| panic!("unadmitted"))
            .unwrap(),
        GroundSampleResult::WaitingForInterval
    );
    owner
        .observe_ground_input(early.stamp, MovementMode::Forward, false, at(316))
        .unwrap();
    assert!(!owner
        .tick_sample(at(581), |_| panic!("stale running snapshot"))
        .unwrap());
    assert_eq!(owner.sampled(), first.stamp.created);
    let rest = request(at(600), 0.5);
    owner
        .try_send_ground_sample(
            rest.as_ref(),
            GroundState::new([0.; 2], false).unwrap(),
            at(600),
            |p| {
                sent.push(*p);
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].position, rest.command.position);
    assert_eq!(sent[1].delta, [0.; 3]);
}

#[test]
fn ground_state_redundant_idle_observations_do_not_strand_the_pending_report() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut owner = running(native_owner(start));
    for (ms, x, state) in [
        (300, 0.4, GroundState::new([6., 0.], true).unwrap()),
        (400, 0.5, GroundState::new([0.; 2], false).unwrap()),
    ] {
        let sample = request(at(ms), x);
        owner
            .try_send_ground_sample(sample.as_ref(), state, at(ms), |_| Ok(()))
            .unwrap();
    }
    let duplicate = request(at(416), 0.5);
    assert_eq!(
        owner
            .try_send_ground_sample(
                duplicate.as_ref(),
                GroundState::new([0.; 2], false).unwrap(),
                at(416),
                |_| panic!("inside minimum interval")
            )
            .unwrap(),
        GroundSampleResult::WaitingForInterval
    );
    assert_eq!(owner.sampled(), at(400), "no acceptance of redundant time");
    assert!(owner
        .tick_sample(at(581), |p| {
            assert_eq!(p.position, duplicate.command.position);
            assert_eq!(p.delta, [0.; 3]);
            Ok(())
        })
        .unwrap());
    assert!(!owner.stop_pending());
}

#[test]
fn ground_state_refusals_preserve_waiting_and_correction_root_clear_it() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut owner = running(native_owner(start));
    let first = request(at(300), 0.4);
    owner
        .try_send_ground_sample(
            first.as_ref(),
            GroundState::new([6., 0.], true).unwrap(),
            at(300),
            |_| Ok(()),
        )
        .unwrap();
    let waiting = request(at(316), 0.45);
    owner
        .try_send_ground_sample(
            waiting.as_ref(),
            GroundState::new([2., 0.], false).unwrap(),
            at(316),
            |_| Ok(()),
        )
        .unwrap();
    let before = (
        owner.position(),
        owner.sampled(),
        owner.ground_waiting,
        owner.current_ground,
    );
    let invalid = request(at(400), 2.0);
    assert!(owner
        .try_send_ground_sample(
            invalid.as_ref(),
            GroundState::new([2., 0.], false).unwrap(),
            at(400),
            |_| Ok(())
        )
        .is_err());
    assert_eq!(
        (
            owner.position(),
            owner.sampled(),
            owner.ground_waiting,
            owner.current_ground
        ),
        before
    );
    owner.root(at(420)).unwrap();
    assert_eq!(owner.ground_waiting, None);
    assert_eq!(owner.current_ground, None);
    owner.correct(Position::default(), at(500)).unwrap();
    assert_eq!(owner.ground_waiting, None);
}

#[test]
fn ground_state_stopped_producer_releases_accepted_report_at_the_next_eligible_tick() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut owner = native_owner(start);
    // Its usual >280ms gate holds an accepted idle state. A changed frame
    // arrives inside the unchanged 50ms local interval, then the host stops.
    let accepted = request(at(260), 0.0);
    let idle = GroundState::new([0.; 2], false).unwrap();
    owner
        .try_send_ground_sample(accepted.as_ref(), idle, at(260), |_| panic!("wire gate"))
        .unwrap();
    let waiting = request(at(276), 0.01);
    assert_eq!(
        owner
            .try_send_ground_sample(
                waiting.as_ref(),
                GroundState::new([1., 0.], true).unwrap(),
                at(276),
                |_| panic!("no acceptance")
            )
            .unwrap(),
        GroundSampleResult::WaitingForInterval
    );
    owner
        .observe_ground_input(waiting.stamp, MovementMode::Forward, true, at(276))
        .unwrap();
    for ms in [281, 309] {
        assert!(!owner
            .tick_sample(at(ms), |_| panic!("minimum interval has not passed"))
            .unwrap());
    }
    // A refused handback must not leave the waiting producer's report hold
    // in force. This ordinary request is still inside the same minimum.
    let refused = request(at(309), 100.0);
    assert!(owner
        .send_move_sample(refused.as_ref(), at(309), |_| Ok(()))
        .is_err());
    let mut packets = Vec::new();
    assert!(
        owner
            .tick_sample(at(310), |packet| {
                packets.push(*packet);
                Ok(())
            })
            .unwrap(),
        "stopped producer suppressed the accepted report"
    );
    assert_eq!(packets.len(), 1);
    assert_eq!(packets[0].position, accepted.command.position);
    assert_eq!(packets[0].delta, [0.; 3]);
    assert_eq!(packets[0].animation, 0);
    assert_eq!(owner.position(), accepted.command.position);
    assert_eq!(
        owner.sampled(),
        accepted.stamp.created,
        "tick did not admit the waiting suffix"
    );
    // Expiring report suppression must not forget the newest observation's
    // ordering and admit an older queued frame as if it had arrived first.
    let older = request(at(275), 0.01);
    assert!(owner
        .try_send_ground_sample(older.as_ref(), idle, at(310), |_| Ok(()))
        .is_err());
    assert!(!owner
        .tick_sample(at(311), |_| panic!("extra release report"))
        .unwrap());
    assert!(
        owner
            .tick_sample(at(1310), |packet| {
                packets.push(*packet);
                Ok(())
            })
            .unwrap(),
        "stationary heartbeat stayed silent"
    );
    assert_eq!(packets[1].position, accepted.command.position);
}

#[test]
fn ground_state_stopped_producer_does_not_silence_the_ungated_stationary_heartbeat() {
    let start = Instant::now();
    let mut owner = setup(start);
    let accepted = request(start + Duration::from_millis(100), 0.0);
    let idle = GroundState::new([0.; 2], false).unwrap();
    owner
        .try_send_ground_sample(accepted.as_ref(), idle, accepted.stamp.created, |_| Ok(()))
        .unwrap();
    let waiting = request(start + Duration::from_millis(116), 0.01);
    assert_eq!(
        owner
            .try_send_ground_sample(
                waiting.as_ref(),
                GroundState::new([1., 0.], true).unwrap(),
                waiting.stamp.created,
                |_| panic!("no acceptance")
            )
            .unwrap(),
        GroundSampleResult::WaitingForInterval
    );
    let due = accepted.stamp.created + super::super::STATIONARY_HEARTBEAT;
    let before = (owner.position(), owner.sampled(), owner.last_sent);
    assert!(owner
        .tick_sample(due, |_| anyhow::bail!("failed heartbeat transport"))
        .is_err());
    assert_eq!((owner.position(), owner.sampled(), owner.last_sent), before);
    assert!(
        owner
            .tick_sample(due, |packet| {
                assert_eq!(packet.position, accepted.command.position);
                assert_eq!(packet.delta, [0.; 3]);
                assert_eq!(packet.animation, 0);
                Ok(())
            })
            .unwrap(),
        "stopped producer suppressed the stationary heartbeat"
    );
    assert_eq!(owner.sampled(), accepted.stamp.created);
}
