use super::*;

#[test]
fn swim_backing_bounds_only_the_share_behind_the_ending_heading() {
    // Heading 128 faces +x and 384 faces -x; a stroke the other way backs up.
    for (heading, forward) in [(128.0, 1.0), (384.0, -1.0)] {
        assert!(swim_backing(heading, [-2.0 * forward, 0.0, 0.0], 1.0).is_err());
        assert!(swim_backing(heading, [-0.5 * forward, 0.0, 0.0], 1.0).is_ok());
        assert!(swim_backing(heading, [2.0 * forward, 0.0, 0.0], 0.0).is_ok());
        // Sideways or up and down is not behind.
        assert!(swim_backing(heading, [0.0, 3.0, -3.0], 0.0).is_ok());
    }
}

#[test]
fn a_fall_tends_to_99_steps_of_the_zones_gravity() {
    assert!((fall_speed(None) - 792.0).abs() < 0.01);
    assert!((EQMAC_FALL_SPEED - 792.0).abs() < 0.01);
    assert!((fall_speed(Some(0.8)) - 1584.0).abs() < 0.01);
    // A header of 0 pulls nothing; a broken one counts as the default.
    assert!(fall_speed(Some(0.0)).abs() < f32::EPSILON);
    assert!((fall_speed(Some(-1.0)) - 792.0).abs() < 0.01);
    assert!((fall_speed(Some(f32::NAN)) - 792.0).abs() < 0.01);
}
#[test]
fn grounded_stairs_allow_two_units_but_reject_larger_vertical_changes() {
    let start = Instant::now();
    let now = start + Duration::from_millis(100);
    let mut guard = MovementGuard::new(7, Position::default(), start);
    guard.set_speed(Some(30.0), start);
    let mut request = Stamp {
        session_id: 7,
        created: now,
    }
    .on(MovementRequest {
        mode: MovementMode::Forward,
        heading: HeadingUpdate::Rate,
        position: Position {
            x: 1.0,
            z: 2.01,
            ..Position::default()
        },
        support: None,
        vertical_speed: None,
        history: None,
        asked: true,
        deflected: false,
    });
    assert!(guard.accept(request.as_ref(), now).is_err());
    request.command.position.z = 2.0;
    assert!(guard.accept(request.as_ref(), now).is_ok());
}

#[test]
fn a_grounded_climb_gets_the_players_reach_a_program_step() {
    let start = Instant::now();
    let now = start + Duration::from_millis(250);
    let mut guard = MovementGuard::new(7, Position::default(), start);
    guard.set_speed(Some(30.0), start);
    let mut request = Stamp {
        session_id: 7,
        created: now,
    }
    .on(MovementRequest {
        mode: MovementMode::Forward,
        heading: HeadingUpdate::Rate,
        position: Position {
            x: 1.0,
            z: 2.1,
            ..Position::default()
        },
        support: None,
        vertical_speed: None,
        history: None,
        asked: true,
        deflected: false,
    });
    // Without the player's climb, one riser a sample however long.
    assert!(guard.accept(request.as_ref(), now).is_err());
    // A human's Titanium reach, 3.15 a step: a quarter second is five
    // steps, so up to 15.75 units, and no more.
    guard.set_climb(3.15);
    request.command.position.z = 15.8;
    assert!(guard.accept(request.as_ref(), now).is_err());
    request.command.position.z = 15.75;
    assert!(guard.accept(request.as_ref(), now).is_ok());
    // Coming down stays one riser; past it the client's walk falls.
    let later = now + Duration::from_millis(250);
    request.stamp.created = later;
    request.command.position.z = 13.7;
    assert!(guard.accept(request.as_ref(), later).is_err());
    request.command.position.z = 13.75;
    assert!(guard.accept(request.as_ref(), later).is_ok());
    // A climb that is not a positive number is ignored.
    guard.set_climb(f32::NAN);
    guard.set_climb(0.0);
    assert_eq!(guard.climb, Some(3.15));
}

#[test]
fn whole_steps_count_once_and_a_part_step_counts_whole() {
    assert_eq!(program_steps(0.05), 1);
    assert_eq!(program_steps(0.1), 2);
    assert_eq!(program_steps(0.15), 3);
    assert_eq!(program_steps(0.25), 5);
    assert_eq!(program_steps(0.051), 2);
    assert_eq!(program_steps(0.0), 1);
    assert_eq!(program_steps(f32::NAN), 1);
    assert!((climb_reach(3.0, 3) - 9.0).abs() < f32::EPSILON);
    assert!((climb_reach(2.5, 0) - 2.5).abs() < f32::EPSILON);
}

#[test]
fn falls_descend_at_most_at_terminal_speed_and_never_rise() {
    let start = Instant::now();
    let mut guard = MovementGuard::new(7, Position::default(), start);
    guard.set_speed(Some(30.0), start);
    let now = start + Duration::from_millis(100);
    let mut request = Stamp {
        session_id: 7,
        created: now,
    }
    .on(MovementRequest {
        mode: MovementMode::Forward,
        heading: HeadingUpdate::Rate,
        position: Position {
            x: 1.0,
            z: -5.0,
            ..Position::default()
        },
        support: None,
        vertical_speed: None,
        history: None,
        asked: true,
        deflected: false,
    });
    // Grounded modes still refuse the drop.
    assert!(guard.accept(request.as_ref(), now).is_err());
    // 100 ms allows 4 units at terminal speed plus one grounded step.
    request.command.mode = MovementMode::Fall;
    request.command.position.z = -6.1;
    assert!(guard.accept(request.as_ref(), now).is_err());
    request.command.position.z = -5.0;
    assert!(guard.accept(request.as_ref(), now).is_ok());
    let later = now + Duration::from_millis(100);
    request.stamp.created = later;
    request.command.position.z = -2.9;
    assert!(guard.accept(request.as_ref(), later).is_err());
}
fn rising(z: f32, created: Instant) -> Stamped<MovementRequest> {
    Stamp {
        session_id: 7,
        created,
    }
    .on(MovementRequest {
        mode: MovementMode::Fall,
        heading: HeadingUpdate::Rate,
        position: Position {
            z,
            ..Position::default()
        },
        support: None,
        vertical_speed: None,
        history: None,
        asked: true,
        deflected: false,
    })
}

fn jumping_guard(start: Instant) -> MovementGuard {
    let mut guard = MovementGuard::new(7, Position::default(), start);
    guard.set_speed(Some(30.0), start);
    guard.set_jump(JUMP_SPEED, gravity_per_second(None));
    guard
}

#[test]
fn a_jump_rises_as_its_speed_less_gravity_over_each_interval() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut guard = jumping_guard(start);
    // No jump announced: one step up only.
    assert!(guard
        .accept(rising(2.1, at(100)).as_ref(), at(100))
        .is_err());
    // 0.1 s of a 44.55 u/s jump against 160 u/s² rises 3.655 units, and
    // one step more is allowed.
    guard.jumped();
    assert!(guard
        .accept(rising(5.7, at(100)).as_ref(), at(100))
        .is_err());
    assert!(guard.accept(rising(5.6, at(100)).as_ref(), at(100)).is_ok());
    // From 0.1 s to 0.2 s it rises 2.055 more.
    assert!(guard
        .accept(rising(9.7, at(200)).as_ref(), at(200))
        .is_err());
    assert!(guard.accept(rising(9.6, at(200)).as_ref(), at(200)).is_ok());
    // The top comes at 0.278 s: 0.2 s to 0.3 s rises 0.495 more.
    assert!(guard
        .accept(rising(12.2, at(300)).as_ref(), at(300))
        .is_err());
    assert!(guard
        .accept(rising(12.0, at(300)).as_ref(), at(300))
        .is_ok());
    // Past the top, one step only.
    assert!(guard
        .accept(rising(14.1, at(400)).as_ref(), at(400))
        .is_err());
    assert!(guard
        .accept(rising(14.0, at(400)).as_ref(), at(400))
        .is_ok());
}

/// A player who stood still launches in the last 50 ms of the first sample,
/// however long it is, and a slow client tells the next one late.
#[test]
fn a_jump_out_of_a_rest_keeps_its_rise_for_a_late_sample() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let gravity = gravity_per_second(None);
    let height = |seconds: f32| {
        let seconds = seconds.min(JUMP_SPEED / gravity);
        JUMP_SPEED * seconds - gravity * seconds * seconds / 2.0
    };
    for rested in [50, 100, 250, 5000] {
        for (late, seconds) in [(50, 0.05), (100, 0.1), (150, 0.15), (250, 0.25)] {
            let mut guard = jumping_guard(start);
            guard.jumped();
            let mut first = rising(height(0.05), at(rested));
            first.command.vertical_speed = Some(gravity.mul_add(-0.05, JUMP_SPEED));
            guard.accept(first.as_ref(), at(rested)).unwrap();
            let then = at(rested + late);
            // All the jump has left to give, one step more, and no further.
            let most = height(0.05 + seconds) + MAX_GROUNDED_STEP;
            assert!(guard
                .clone()
                .accept(rising(most + 0.05, then).as_ref(), then)
                .is_err());
            guard
                .accept(rising(most - 0.05, then).as_ref(), then)
                .unwrap_or_else(|reason| panic!("{rested} {late}: {reason:#}"));
        }
    }
}

#[test]
fn a_hurt_or_burdened_jump_rises_from_its_share_of_the_speed() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut guard = jumping_guard(start);
    // At half the speed, 0.1 s rises 2.2275 - 0.8 = 1.4275 units, and
    // one step more is allowed.
    guard.set_jump_factor(0.5);
    guard.jumped();
    // A factor that changes in the air leaves the jump as it started.
    guard.set_jump_factor(1.0);
    assert!(guard
        .accept(rising(3.5, at(100)).as_ref(), at(100))
        .is_err());
    assert!(guard.accept(rising(3.3, at(100)).as_ref(), at(100)).is_ok());
    // Out of range, the factor is held to 0..1 or counts as 1.
    guard.set_jump_factor(f32::NAN);
    assert!((guard.jump_factor - 1.0).abs() < f32::EPSILON);
    guard.set_jump_factor(2.0);
    assert!((guard.jump_factor - 1.0).abs() < f32::EPSILON);
    guard.set_jump_factor(-1.0);
    assert!(guard.jump_factor.abs() < f32::EPSILON);
}

#[test]
fn a_correction_ends_the_jumps_rise() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut guard = jumping_guard(start);
    guard.jumped();
    guard.correct(Position::default(), at(10));
    guard.set_speed(Some(30.0), at(10));
    assert!(guard
        .accept(rising(3.0, at(110)).as_ref(), at(110))
        .is_err());
    assert!(guard.accept(rising(2.0, at(110)).as_ref(), at(110)).is_ok());
}

#[test]
fn without_a_read_jump_an_announcement_admits_no_rise() {
    let start = Instant::now();
    let now = start + Duration::from_millis(100);
    let mut guard = MovementGuard::new(7, Position::default(), start);
    guard.set_speed(Some(30.0), start);
    guard.set_jump(f32::NAN, 160.0);
    guard.jumped();
    assert!(guard.accept(rising(2.1, now).as_ref(), now).is_err());
    assert!((gravity_per_second(None) - 160.0).abs() < 0.01);
    assert!((JUMP_SPEED - 44.55).abs() < 0.01);
}

fn forward(x: f32, created: Instant) -> Stamped<MovementRequest> {
    Stamp {
        session_id: 7,
        created,
    }
    .on(MovementRequest {
        mode: MovementMode::Forward,
        heading: HeadingUpdate::Rate,
        position: Position {
            x,
            ..Position::default()
        },
        support: None,
        vertical_speed: None,
        history: None,
        asked: true,
        deflected: false,
    })
}

#[test]
fn a_sample_processed_late_is_budgeted_on_its_stamps() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut guard = MovementGuard::new(7, Position::default(), start);
    guard.set_speed(Some(30.0), start);
    // Stamped 100 ms after the last, processed 30 ms late: 3 units fit.
    assert!(guard
        .accept(forward(3.0, at(100)).as_ref(), at(130))
        .is_ok());
    // The next is stamped 100 ms later but processed only 75 ms after the
    // first; its stamps still cover the 3 units it moves.
    assert!(guard
        .accept(forward(6.0, at(200)).as_ref(), at(205))
        .is_ok());
}

#[test]
fn a_stamp_interval_too_short_for_the_distance_is_refused() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut guard = MovementGuard::new(7, Position::default(), start);
    guard.set_speed(Some(30.0), start);
    assert!(guard
        .accept(forward(3.0, at(100)).as_ref(), at(100))
        .is_ok());
    // Processed 100 ms later, but stamped only 60 ms after the last: 1.8 units.
    assert!(guard
        .accept(forward(6.0, at(160)).as_ref(), at(200))
        .is_err());
    assert!(guard
        .accept(forward(4.8, at(160)).as_ref(), at(200))
        .is_ok());
}

#[test]
fn the_floor_and_cap_apply_to_the_stamp_interval() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut guard = MovementGuard::new(7, Position::default(), start);
    guard.set_speed(Some(30.0), start);
    assert!(guard.accept(forward(1.5, at(50)).as_ref(), at(50)).is_ok());
    // Stamped 40 ms after the last, though processed 100 ms after it.
    assert!(guard
        .accept(forward(2.0, at(90)).as_ref(), at(150))
        .is_err());
    // Stamped 400 ms after the last: the budget stops at 0.25 s, 7.5 units.
    assert!(guard
        .accept(forward(9.1, at(450)).as_ref(), at(450))
        .is_err());
    assert!(guard
        .accept(forward(9.0, at(450)).as_ref(), at(450))
        .is_ok());
}

#[test]
fn layout_keeps_axis_order_heading_and_signed_animation() {
    let packet = PositionPacket {
        spawn_id: 7,
        sequence: 9,
        position: Position {
            x: 12.0,
            y: -8.0,
            z: 3.0,
            heading: 256.0,
        },
        delta: [1.0, 2.0, 3.0],
        animation: -12,
        delta_heading: -240,
    }
    .encode()
    .unwrap();
    assert_eq!(&packet[4..8], &(-8f32).to_le_bytes());
    assert_eq!(&packet[12..16], &1f32.to_le_bytes());
    assert_eq!(&packet[16..20], &2f32.to_le_bytes());
    assert_eq!(&packet[24..28], &12f32.to_le_bytes());
    assert_eq!(&packet[32..34], &1024u16.to_le_bytes());
    assert_eq!(
        u32::from_le_bytes(packet[20..24].try_into().unwrap()) & 0x3ff,
        1012
    );
    let bits = u32::from_le_bytes(packet[20..24].try_into().unwrap());
    assert_eq!((bits >> 10) & 0x3ff, 784);
    assert_eq!(bits >> 20, 2);
}
#[test]
fn optional_bounds_do_not_disable_speed_validation() {
    let start = Instant::now();
    let mut guard = MovementGuard::new(3, Position::default(), start);
    guard.set_speed(Some(6.0), start);
    let now = start + Duration::from_millis(100);
    let mut request = Stamp {
        session_id: 3,
        created: now,
    }
    .on(MovementRequest {
        mode: MovementMode::Forward,
        heading: HeadingUpdate::Rate,
        position: Position {
            x: 1.0,
            ..Position::default()
        },
        support: None,
        vertical_speed: None,
        history: None,
        asked: true,
        deflected: false,
    });
    assert!(guard.accept(request.as_ref(), now).is_err());
    request.command.position.x = 0.5;
    assert!(guard.accept(request.as_ref(), now).is_ok());
}

#[test]
fn rejects_reconnect_replay_stalls_and_excessive_diagonal_distance() {
    let start = Instant::now();
    let mut guard = MovementGuard::new(3, Position::default(), start);
    let mut request = Stamp {
        session_id: 3,
        created: start,
    }
    .on(MovementRequest {
        mode: MovementMode::Forward,
        heading: HeadingUpdate::Rate,
        position: Position {
            x: 1.0,
            y: 1.0,
            ..Position::default()
        },
        support: None,
        vertical_speed: None,
        history: None,
        asked: true,
        deflected: false,
    });
    assert!(guard.accept(request.as_ref(), start).is_err());
    guard
        .set_bounds(MovementBounds::new([-10.0; 3], [10.0; 3]).unwrap())
        .unwrap();
    guard.set_speed(Some(6.0), start);
    let now = start + Duration::from_millis(200);
    request.stamp.created = now;
    assert!(guard.accept(request.as_ref(), now).is_err()); // diagonal exceeds 1.2 units
    request.command.position.y = 0.0;
    assert!(guard.accept(request.as_ref(), now).is_ok());
    request.stamp.session_id = 2;
    assert!(guard.accept(request.as_ref(), now).is_err());
    request.stamp.session_id = 3;
    assert!(guard
        .accept(request.as_ref(), now + Duration::from_secs(1))
        .is_err());
    guard.correct(Position::default(), now);
    assert!(guard.accept(request.as_ref(), now).is_err());
}
#[test]
fn safe_bounds_cannot_drift_and_server_corrections_do_not_reanchor_them() {
    let start = Instant::now();
    let mut guard = MovementGuard::new(1, Position::default(), start);
    let bounds = MovementBounds::new([-0.5, -0.5, -0.1], [0.5, 0.5, 0.1]).unwrap();
    guard.set_bounds(bounds).unwrap();
    assert!(guard.set_bounds(bounds).is_err());
    guard.set_speed(Some(6.0), start);
    let now = start + Duration::from_millis(200);
    let mut request = Stamp {
        session_id: 1,
        created: now,
    }
    .on(MovementRequest {
        mode: MovementMode::Forward,
        heading: HeadingUpdate::Rate,
        position: Position {
            x: 0.51,
            ..Position::default()
        },
        support: None,
        vertical_speed: None,
        history: None,
        asked: true,
        deflected: false,
    });
    assert!(guard.accept(request.as_ref(), now).is_err());
    request.command.position.x = 0.5;
    assert!(guard.accept(request.as_ref(), now).is_ok());
    assert!(guard.accept(request.as_ref(), now).is_err());
    guard.correct(
        Position {
            x: 1.0,
            ..Position::default()
        },
        now,
    );
    guard.set_speed(Some(6.0), now);
    request.stamp.created = now + Duration::from_millis(200);
    assert!(guard
        .accept(request.as_ref(), request.stamp.created)
        .is_err());
    assert!(MovementBounds::new([f32::NAN; 3], [1.0; 3]).is_err());
    assert!(MovementBounds::new([2.0; 3], [1.0; 3]).is_err());
}

#[test]
fn idle_time_cannot_be_spent_on_a_teleport() {
    let start = Instant::now();
    let mut guard = MovementGuard::new(1, Position::default(), start);
    guard
        .set_bounds(MovementBounds::new([-10.0; 3], [10.0; 3]).unwrap())
        .unwrap();
    guard.set_speed(Some(6.0), start);
    let now = start + Duration::from_secs(60);
    assert!(guard
        .accept(
            (Stamp {
                session_id: 1,
                created: now
            }
            .on(MovementRequest {
                mode: MovementMode::Forward,
                heading: HeadingUpdate::Rate,
                position: Position {
                    x: 10.0,
                    ..Position::default()
                },
                support: None,
                vertical_speed: None,
                history: None,
                asked: true,
                deflected: false,
            }))
            .as_ref(),
            now
        )
        .is_err());
}

#[test]
fn the_named_limits_are_the_ones_the_guard_applies() {
    use crate::movement::{MAX_SAMPLE_INTERVAL, MIN_SAMPLE_INTERVAL, SAMPLE_FRESHNESS};
    let start = Instant::now();
    let nanosecond = Duration::from_nanos(1);
    let fresh = || {
        let mut guard = MovementGuard::new(7, Position::default(), start);
        guard.set_speed(Some(30.0), start);
        guard
    };
    let soonest = start + MIN_SAMPLE_INTERVAL;
    assert!(fresh()
        .accept(forward(0.1, soonest).as_ref(), soonest)
        .is_ok());
    let sooner = start + Duration::from_millis(49);
    assert!(fresh()
        .accept(forward(0.1, sooner).as_ref(), sooner)
        .is_err());
    // A second's gap is budgeted as the longest sample.
    let late = start + Duration::from_secs(1);
    let most = 30.0 * MAX_SAMPLE_INTERVAL.as_secs_f32();
    assert!(fresh().accept(forward(most, late).as_ref(), late).is_ok());
    assert!(fresh()
        .accept(forward(most + 0.1, late).as_ref(), late)
        .is_err());
    let taken = late + SAMPLE_FRESHNESS;
    assert!(fresh().accept(forward(0.1, late).as_ref(), taken).is_ok());
    assert!(fresh()
        .accept(forward(0.1, late).as_ref(), taken + nanosecond)
        .is_err());
}
