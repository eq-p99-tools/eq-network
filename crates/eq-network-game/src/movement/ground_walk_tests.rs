//! Walking every way on ground frames: the program's own step is never
//! refused, and nothing faster passes.
use super::{super::TITANIUM_FLAGS, *};
use crate::movement::{
    titanium_speeds, DiagonalAlong, GroundedDiagonal, Pace, SpeedState, StrafeSide,
    TITANIUM_UPDATE_COUNTER,
};

fn at_speed(rate: i16) -> MotionCalibration {
    titanium_speeds(&SpeedState {
        run: 0.7,
        walk: 0.46,
        level: 50,
        hit_points: None,
        rate,
        weight: 0,
        capacity: 0,
        sneaking: false,
        ducking: false,
        zone_id: 1,
        swimming_skill: None,
    })
    .motion
    .unwrap()
}

fn owner(start: Instant) -> MotionSession {
    let mut owner = MotionSession::new(7, 9, Position::default(), start)
        .unwrap()
        .with_heading_snapshots(true)
        .with_counter(TITANIUM_UPDATE_COUNTER)
        .with_gate(Some(UpdateGate::Flagged {
            pack: |p| p.packet(),
            rule: TITANIUM_FLAGS,
        }));
    owner.calibrate(at_speed(0), start).unwrap();
    owner
}

/// A run, a turn in it and its release, as they went out before the session
/// took any other movement: every byte of them stays.
#[test]
fn a_forward_run_sends_what_it_always_sent() {
    let start = Instant::now();
    let mut owner = owner(start);
    let grant = at_speed(0);
    let (mut place, mut velocity) = (Position::default(), [0.0_f32; 2]);
    let mut sent = Vec::new();
    for frame in 1..=150_u64 {
        let at = start + Duration::from_millis(16 * frame);
        let held = (10..100).contains(&frame);
        if (40..60).contains(&frame) {
            place.heading += 4.0;
        }
        let (sin, cos) = (place.heading / 512.0 * std::f32::consts::TAU).sin_cos();
        let push = if held {
            grant.units_per_second * 0.375 * 0.9999
        } else {
            0.0
        };
        velocity = [
            velocity[0].mul_add(0.625, sin * push),
            velocity[1].mul_add(0.625, cos * push),
        ];
        if velocity[0].hypot(velocity[1]) < 0.01 {
            velocity = [0.0; 2];
        }
        place.x += velocity[0] * 0.016;
        place.y += velocity[1] * 0.016;
        let request = Stamp {
            session_id: 7,
            created: at,
        }
        .on(MovementRequest::new(MovementMode::Forward, place));
        let state = GroundState::new(velocity, held).unwrap();
        let mut report = |p: &PositionPacket| {
            let bytes = p.packet().unwrap().body;
            sent.push(format!(
                "{frame} {}",
                bytes
                    .iter()
                    .fold(String::new(), |hex, b| format!("{hex}{b:02x}"))
            ));
            Ok(())
        };
        let result = owner
            .try_send_ground_sample(request.as_ref(), state, at, &mut report)
            .unwrap();
        if result == GroundSampleResult::WaitingForInterval {
            owner
                .observe_ground_input(request.stamp, MovementMode::Forward, held, at)
                .unwrap();
        }
        owner.tick_sample(at, &mut report).unwrap();
    }
    assert_eq!(
        sent,
        [
            "20 090014007ada8e400000000000000000860abe3f1c002000000000000000000000000000",
            "40 09002a00bc406041000000009013e13c870abf3f1cf82000860c103c0000000010000000",
            "60 09004000e0e5b041000000005bb1983fe24c633f1cec22004d1e89400000000040010000",
            "80 09005600e69edb41000000008fea9e3feb5e543f1c002000184743410000000040010000",
            "100 09006c0030a60242000000005ba5463f21bb043f000020007d03a0410000000040010000",
            "127 0900890033c10342000000000000000000000000000020009652a3410000000040010000",
        ]
    );
}

/// Every way to walk, as the keys select it.
fn movements() -> Vec<MovementMode> {
    let mut all = vec![
        MovementMode::Forward,
        MovementMode::Walk,
        MovementMode::Backward,
        MovementMode::Strafe(Pace::Run),
        MovementMode::Strafe(Pace::Walk),
    ];
    for along in [
        DiagonalAlong::Run,
        DiagonalAlong::Walk,
        DiagonalAlong::Backward { walking: false },
        DiagonalAlong::Backward { walking: true },
    ] {
        for side in [StrafeSide::Left, StrafeSide::Right] {
            all.push(MovementMode::GroundedDiagonal(GroundedDiagonal {
                along,
                side,
            }));
        }
    }
    all
}

/// A host that moves its player as the program does.
#[derive(Clone, Copy)]
struct Host {
    place: [f64; 2],
    heading: f32,
    velocity: [f32; 2],
}

impl Host {
    const RESTING: Self = Self {
        place: [0.0; 2],
        heading: 0.0,
        velocity: [0.0; 2],
    };

    /// One frame of the program's step with these keys down (0x4bfe0f).
    /// A lone strafe goes `right` or left.
    fn frame(
        &mut self,
        keys: Option<MovementMode>,
        right: bool,
        grant: MotionCalibration,
        seconds: f32,
    ) {
        let mut push = [0.0_f32; 2];
        if let Some(mode) = keys {
            let (sin, cos) = (self.heading / 512.0 * std::f32::consts::TAU).sin_cos();
            let (along, diagonal) = mode.parts();
            let rates = Rates::of(grant, along, diagonal).unwrap();
            let side = |right: bool| if right { 1.0 } else { -1.0 };
            let (ahead, aside) = match along {
                MovementMode::Strafe(_) => (0.0, rates.speed * side(right)),
                _ => (
                    if along == MovementMode::Backward {
                        -rates.speed
                    } else {
                        rates.speed
                    },
                    diagonal.map_or(0.0, |diagonal| {
                        rates.lateral.unwrap() * side(diagonal.side == StrafeSide::Right)
                    }),
                ),
            };
            push = [
                ahead.mul_add(sin, -aside * cos),
                ahead.mul_add(cos, aside * sin),
            ];
        }
        for ((velocity, push), place) in self.velocity.iter_mut().zip(push).zip(&mut self.place) {
            *velocity = velocity.mul_add(0.625, push * 0.375);
            *place += f64::from(*velocity) * f64::from(seconds);
        }
    }

    #[allow(clippy::cast_possible_truncation, reason = "The wire is f32")]
    fn request(&self, mode: MovementMode, created: Instant) -> Stamped<MovementRequest> {
        let mut request = MovementRequest::new(
            mode,
            Position {
                x: self.place[0] as f32,
                y: self.place[1] as f32,
                z: 0.0,
                heading: self.heading,
            },
        );
        request.heading = HeadingUpdate::Snapshot;
        Stamp {
            session_id: 7,
            created,
        }
        .on(request)
    }
}

/// Gives one frame to the session as the zone worker does, and says what it
/// sent.
fn give(
    owner: &mut MotionSession,
    host: &Host,
    keys: Option<MovementMode>,
    created: Instant,
    now: Instant,
) -> Result<Option<PositionPacket>> {
    let mode = keys.unwrap_or_default();
    let request = host.request(mode, created);
    let state = GroundState::new(host.velocity, keys.is_some())?;
    let mut sent = None;
    if owner.try_send_ground_sample(request.as_ref(), state, now, |p| {
        sent = Some(*p);
        Ok(())
    })? == GroundSampleResult::WaitingForInterval
    {
        owner.observe_ground_input(request.stamp, mode, keys.is_some(), now)?;
    }
    if sent.is_none() {
        owner.tick_sample(now, |p| {
            sent = Some(*p);
            Ok(())
        })?;
    }
    Ok(sent)
}

#[test]
fn every_way_to_walk_reports_its_own_velocity_and_forward_input() {
    let grant = at_speed(0);
    for mode in movements() {
        let start = Instant::now();
        let mut owner = owner(start);
        let mut host = Host::RESTING;
        host.heading = 100.0;
        let mut held = None;
        let mut last = None;
        for frame in 1..=150_u64 {
            let at = start + Duration::from_millis(16 * frame);
            let keys = (frame < 100).then_some(mode);
            host.frame(keys, true, grant, 0.016);
            let sent = give(&mut owner, &host, keys, at, at)
                .unwrap_or_else(|error| panic!("{mode:?} frame {frame}: {error}"));
            if frame < 100 {
                held = sent.or(held);
            } else {
                last = sent.or(last);
            }
        }
        let (held, last) = (held.unwrap(), last.unwrap());
        let (along, diagonal) = mode.parts();
        let rates = Rates::of(grant, along, diagonal).unwrap();
        assert_eq!(held.animation, rates.animation, "{mode:?}");
        let speed = held.delta[0].hypot(held.delta[1]) / rates.velocity_scale;
        let steady = rates.across(super::super::RunSpeedMultiplier::NORMAL);
        assert!((speed - steady).abs() < 0.01 * steady, "{mode:?} {speed}");
        assert_eq!((last.animation, last.delta[2]), (0, 0.0), "{mode:?}");
        assert!(last.delta[0].hypot(last.delta[1]) < 0.01, "{mode:?}");
    }
}

/// The program's own step through any keys, turns, frame lengths and speed
/// changes, with the host hearing of each new speed late and the session
/// taking each frame late. Nothing of it is refused.
#[test]
fn no_honest_frame_is_refused() {
    use rand::{rngs::StdRng, Rng, SeedableRng};
    let all = movements();
    for seed in 0..600_u64 {
        let mut random = StdRng::seed_from_u64(seed);
        let delay = Duration::from_millis([0, 50, 200][usize::try_from(seed % 3).unwrap()]);
        let longest = [16_u64, 40, 150][usize::try_from(seed / 3 % 3).unwrap()];
        let start = Instant::now();
        let mut owner = owner(start);
        let mut host = Host::RESTING;
        host.place = [random.gen_range(-3000.0..3000.0); 2];
        owner
            .correct(
                host.request(MovementMode::Forward, start).command.position,
                start,
            )
            .unwrap();
        owner.calibrate(at_speed(0), start).unwrap();
        // The speeds the session took, newest last, and those still to come.
        let mut taken = vec![(start, at_speed(0))];
        let mut next = start + Duration::from_millis(random.gen_range(100..900));
        let (mut keys, mut right) = (None, true);
        let mut at = start;
        for frame in 0..400 {
            let step = Duration::from_millis(random.gen_range(5..=longest));
            at += step;
            // The session takes the frame some time before the next one.
            let now = at + Duration::from_millis(random.gen_range(0..5));
            while next <= now {
                let grant = at_speed(random.gen_range(-60..=80));
                owner.calibrate(grant, next).unwrap();
                taken.push((next, grant));
                next += Duration::from_millis(random.gen_range(20..900));
            }
            if random.gen_bool(0.12) {
                keys = random
                    .gen_bool(0.8)
                    .then(|| all[random.gen_range(0..all.len())]);
                right = random.gen_bool(0.5);
            }
            if random.gen_bool(0.3) {
                host.heading = (host.heading + random.gen_range(-90.0..90.0)).rem_euclid(512.0);
            }
            let heard = taken
                .iter()
                .rev()
                .find(|(since, _)| *since + delay < at)
                .map_or(taken[0].1, |(_, grant)| *grant);
            // A stopped simulation repeats its last frame.
            if !random.gen_bool(0.03) {
                host.frame(keys, right, heard, step.as_secs_f32());
            }
            give(&mut owner, &host, keys, at, now)
                .unwrap_or_else(|error| panic!("seed {seed} frame {frame} {keys:?}: {error}"));
        }
    }
}

#[test]
fn a_steady_pace_two_in_a_hundred_over_the_grant_is_refused() {
    let grant = at_speed(0);
    for mode in movements() {
        for frame_ms in [5_u64, 16, 50, 150] {
            // Faster by its velocity too, or only by its place.
            for honest_velocity in [false, true] {
                let start = Instant::now();
                let mut owner = owner(start);
                let mut host = Host::RESTING;
                let refused = (1..=200).any(|frame| {
                    let step = Duration::from_millis(frame_ms);
                    let at = start + step * frame;
                    host.frame(Some(mode), true, grant, step.as_secs_f32());
                    let mut fast = host;
                    fast.place = host.place.map(|p| p * 1.02);
                    if !honest_velocity {
                        fast.velocity = host.velocity.map(|v| v * 1.02);
                    }
                    give(&mut owner, &fast, Some(mode), at, at).is_err()
                });
                assert!(refused, "{mode:?} {frame_ms} ms {honest_velocity}");
            }
        }
    }
}

#[test]
fn a_slide_after_a_run_goes_on_under_a_slower_movement() {
    let grant = at_speed(0);
    for mode in movements() {
        let start = Instant::now();
        let mut owner = owner(start);
        let mut host = Host::RESTING;
        for frame in 1..=60_u64 {
            let at = start + Duration::from_millis(16 * frame);
            let keys = if frame <= 30 {
                MovementMode::Forward
            } else {
                mode
            };
            host.frame(Some(keys), false, grant, 0.016);
            give(&mut owner, &host, Some(keys), at, at).unwrap();
        }
        // The slide is gone: the old speed is the slower movement's to
        // refuse.
        let steady = Rates::of(grant, mode.parts().0, mode.parts().1)
            .unwrap()
            .across(super::super::RunSpeedMultiplier::NORMAL);
        if steady < grant.units_per_second * 0.99 {
            host.velocity = [0.0, grant.units_per_second];
            let at = start + Duration::from_millis(16 * 61);
            assert!(give(&mut owner, &host, Some(mode), at, at).is_err());
        }
    }
}

#[test]
fn the_first_frame_after_another_step_starts_from_that_step_s_own_speed() {
    let grant = at_speed(0);
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let land = |speed: f32| {
        let mut owner = owner(start).with_falls(true);
        let mut host = Host::RESTING;
        host.place[1] = f64::from(speed) * 0.1;
        let mut landing = host.request(MovementMode::Fall, at(100));
        landing.command.heading = HeadingUpdate::Rate;
        owner
            .send_move_sample(landing.as_ref(), at(100), |_| Ok(()))
            .unwrap();
        host.velocity = [0.0, speed];
        (owner, host)
    };
    // Landing at a run, the run goes on.
    let (mut session, mut host) = land(grant.units_per_second);
    host.frame(Some(MovementMode::Forward), true, grant, 0.05);
    give(
        &mut session,
        &host,
        Some(MovementMode::Forward),
        at(150),
        at(150),
    )
    .unwrap();
    // Landing at a crawl does not lend a run.
    let (mut session, mut host) = land(3.0);
    host.velocity = [0.0, grant.units_per_second];
    host.frame(Some(MovementMode::Forward), true, grant, 0.05);
    assert!(give(
        &mut session,
        &host,
        Some(MovementMode::Forward),
        at(150),
        at(150)
    )
    .is_err());
    // A correction starts from rest, wherever the player was going.
    let (mut session, mut host) = land(grant.units_per_second);
    session
        .correct(
            host.request(MovementMode::Forward, start).command.position,
            at(110),
        )
        .unwrap();
    session.calibrate(grant, at(110)).unwrap();
    host.frame(Some(MovementMode::Forward), true, grant, 0.05);
    assert!(give(
        &mut session,
        &host,
        Some(MovementMode::Forward),
        at(160),
        at(160)
    )
    .is_err());
}

#[test]
fn a_refused_frame_is_never_the_last_frame_seen() {
    let grant = at_speed(0);
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut owner = owner(start);
    let mut fast = Host::RESTING;
    fast.velocity = [0.0, grant.units_per_second];
    for ms in [60, 70, 80, 90] {
        assert!(give(
            &mut owner,
            &fast,
            Some(MovementMode::Forward),
            at(ms),
            at(ms)
        )
        .is_err());
    }
    let mut host = Host::RESTING;
    host.frame(Some(MovementMode::Forward), true, grant, 0.1);
    give(
        &mut owner,
        &host,
        Some(MovementMode::Forward),
        at(100),
        at(100),
    )
    .unwrap();
}

#[test]
fn a_tapped_or_held_sidestep_still_asks_for_its_report() {
    let grant = at_speed(0);
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    // Held, it reports at the gate's own pace and not the 1 s tick's.
    let mut held = owner(start);
    let mut host = Host::RESTING;
    let mode = MovementMode::Strafe(Pace::Run);
    let reports = (1..=125_u64)
        .filter(|frame| {
            host.frame(Some(mode), true, grant, 0.016);
            let now = at(16 * frame);
            give(&mut held, &host, Some(mode), now, now)
                .unwrap()
                .is_some()
        })
        .count();
    assert_eq!(reports, 6);
    // Tapped between two samples, it asks for one report all the same.
    let mut tapped = owner(start);
    let mut host = Host::RESTING;
    assert!(give(&mut tapped, &host, None, at(300), at(300))
        .unwrap()
        .is_some());
    let mut sent = 0;
    for frame in 1..=40_u64 {
        let keys = (frame == 1).then_some(mode);
        host.frame(keys, true, grant, 0.016);
        let now = at(300 + 16 * frame);
        sent += usize::from(give(&mut tapped, &host, keys, now, now).unwrap().is_some());
    }
    assert_eq!(sent, 1);
}
