use super::*;

fn walker(heading: f32, forward: f32) -> Carried {
    Carried::reported(
        GameDialect::EqMac,
        SpawnKind::Player,
        1,
        Position {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            heading,
        },
        [0.0; 3],
        forward,
    )
}

#[test]
fn eqmac_carries_a_spawn_along_its_heading_at_the_programs_speed() {
    // A speed byte of 7, facing +X, at one frame a tick.
    let mut spawn = walker(128.0, 0.7);
    for _ in 0..200 {
        carry(GameDialect::EqMac, &mut spawn, Duration::from_millis(50));
    }
    assert!((spawn.velocity[0] - 29.87).abs() < 0.05, "{spawn:?}");
    assert!(spawn.velocity[1].abs() < 0.001);
    // 200 ticks at 1.4933 a tick, less the 0.625 / 0.375 ticks the
    // speed takes to settle.
    assert!(
        (spawn.position.x - 1.493_33 * (200.0 - 0.625 / 0.375)).abs() < 0.05,
        "{spawn:?}"
    );
    assert_eq!(spawn.since_report, Duration::from_secs(10));
    // The first tick moves 0.56 units, not the full speed.
    let mut spawn = walker(0.0, 0.7);
    carry(GameDialect::EqMac, &mut spawn, Duration::from_millis(50));
    assert!((spawn.position.y - 0.56).abs() < 0.001, "{spawn:?}");
}

#[test]
fn eqmac_steps_once_a_call_and_moves_by_the_frames_time() {
    // One call updates the speed once and moves by the time it was
    // given: 30 ms is 0.6 of a 50 ms span, so 0.56 × 0.6.
    let mut spawn = walker(0.0, 0.7);
    carry(GameDialect::EqMac, &mut spawn, Duration::from_millis(30));
    assert!((spawn.position.y - 0.336).abs() < 0.001, "{spawn:?}");
    assert!((spawn.velocity[1] - 11.2).abs() < 0.001, "{spawn:?}");
    // The climb goes by calls, but the speed it settles at doesn't
    // depend on the frame rate: 29.87 at 60 frames a second as at 20.
    for _ in 0..600 {
        carry(
            GameDialect::EqMac,
            &mut spawn,
            Duration::from_micros(16_667),
        );
    }
    assert!((spawn.velocity[1] - 29.87).abs() < 0.05, "{spawn:?}");
}

#[test]
fn eqmac_slows_a_reported_motion_and_holds_a_stale_one() {
    let mut spawn = Carried::reported(
        GameDialect::EqMac,
        SpawnKind::Player,
        1,
        Position::default(),
        [20.0, 0.0, -5.0],
        0.0,
    );
    carry(GameDialect::EqMac, &mut spawn, Duration::from_millis(50));
    assert!((spawn.velocity[0] - 12.5).abs() < 0.001, "{spawn:?}");
    assert!((spawn.position.x - 0.625).abs() < 0.001);
    assert!((spawn.velocity[2] + 3.125).abs() < 0.001);
    // A long frame updates the speed once and moves by at most three
    // 50 ms spans of it: 0.56 × 3.
    let mut spawn = walker(0.0, 0.7);
    carry(GameDialect::EqMac, &mut spawn, Duration::from_millis(1020));
    assert!((spawn.position.y - 1.68).abs() < 0.001, "{spawn:?}");
    // Over 12 s without a report, a walker stops where it is.
    let mut spawn = walker(0.0, 0.7);
    spawn.since_report = Duration::from_secs(12);
    carry(GameDialect::EqMac, &mut spawn, Duration::from_millis(50));
    let held = spawn.position;
    carry(GameDialect::EqMac, &mut spawn, Duration::from_millis(50));
    assert_eq!(spawn.position, held);
    // Races 0x48 and 0x49 keep level.
    let boat = Carried::reported(
        GameDialect::EqMac,
        SpawnKind::Npc,
        0x48,
        Position::default(),
        [1.0, 2.0, 3.0],
        0.0,
    );
    assert_eq!(boat.velocity, [1.0, 2.0, 0.0]);
}

/// How a server walks a spawn north and reports it: at `speed` units a
/// second, each `spacing` units, with this velocity and forward input in
/// each report.
struct Walk {
    dialect: GameDialect,
    kind: SpawnKind,
    speed: f32,
    spacing: f32,
    velocity: [f32; 3],
    forward: f32,
}

/// Walks a spawn as `walk` says, carrying it at `fps` frames a second
/// between reports, and gives how far the carried spawn is from each
/// report as it lands.
fn walk_misses(walk: &Walk, fps: u32) -> Vec<f32> {
    let frame = Duration::from_secs(1) / fps;
    let between = walk.spacing / walk.speed;
    let report = |y: f32| {
        Carried::reported(
            walk.dialect,
            walk.kind,
            1,
            Position {
                x: 0.0,
                y,
                z: 0.0,
                heading: 0.0,
            },
            walk.velocity,
            walk.forward,
        )
    };
    let mut spawn = report(0.0);
    let mut misses = Vec::new();
    for leg in 1..=12_u8 {
        let next = walk.spacing * f32::from(leg);
        while (spawn.since_report + frame).as_secs_f32() <= between {
            carry(walk.dialect, &mut spawn, frame);
        }
        misses.push(spawn.position.y - next);
        spawn = report(next);
    }
    misses
}

/// Walks an NPC as the TAKP server moves one and reports it. The server
/// moves it 2.32 units a second for each unit of the speed byte
/// (`EQMacEmu` `zone/mob_movement_manager.cpp`, `MoveToCommand`: frame
/// time × speed × 0.4 × 1.45, with the byte at a quarter of the speed
/// in `zone/waypoints.cpp`, `SetRunAnimation`), and reports it each 10
/// units it moves, with the forward input and no velocity.
fn misses(kind: SpawnKind, byte: u8, fps: u32) -> Vec<f32> {
    walk_misses(
        &Walk {
            dialect: GameDialect::EqMac,
            kind,
            speed: 2.32 * f32::from(byte),
            spacing: 10.0,
            velocity: [0.0; 3],
            forward: f32::from(byte) / 10.0,
        },
        fps,
    )
}

#[test]
fn eqmac_carries_an_npc_at_the_servers_pace_between_its_reports() {
    for fps in [30, 60, 144] {
        for byte in [4, 5, 7] {
            let misses = misses(SpawnKind::Npc, byte, fps);
            assert!(
                misses.iter().all(|miss| miss.abs() <= 1.5),
                "{fps} fps, byte {byte}: {misses:?}"
            );
        }
    }
    // A player's spawn keeps the full damping and runs well ahead of
    // the same reports.
    let misses = misses(SpawnKind::Player, 5, 60);
    assert!(misses.iter().all(|miss| *miss > 5.0), "{misses:?}");
}

#[test]
fn eqmac_settles_an_npc_at_half_a_players_pace_and_restarts_on_a_report() {
    let settle = |kind| {
        let mut spawn = Carried::reported(
            GameDialect::EqMac,
            kind,
            1,
            Position::default(),
            [0.0; 3],
            0.5,
        );
        for _ in 0..100 {
            carry(GameDialect::EqMac, &mut spawn, Duration::from_millis(50));
        }
        spawn.velocity[1] / 5.0
    };
    // Per unit of the speed byte: 2.327 for an NPC, 4.267 for a player.
    assert!((settle(SpawnKind::Npc) - 2.327).abs() < 0.001);
    assert!((settle(SpawnKind::Player) - 4.267).abs() < 0.001);
    // From a report's zero speed, an NPC is at 69, 90 and 97 % of it
    // after one, two and three calls, whatever their length.
    let mut spawn = Carried::reported(
        GameDialect::EqMac,
        SpawnKind::Npc,
        1,
        Position::default(),
        [0.0; 3],
        0.5,
    );
    let steady = 0.5 * 0.8 / (1.0 - 0.3125) * 20.0;
    for (millis, share) in [(16, 0.6875), (7, 0.902_34), (33, 0.969_48)] {
        carry(
            GameDialect::EqMac,
            &mut spawn,
            Duration::from_millis(millis),
        );
        assert!(
            (spawn.velocity[1] / steady - share).abs() < 0.001,
            "{spawn:?}"
        );
    }
    // Only the horizontal speed is damped harder.
    let mut falling = Carried::reported(
        GameDialect::EqMac,
        SpawnKind::Npc,
        1,
        Position::default(),
        [0.0, 0.0, -20.0],
        0.0,
    );
    carry(GameDialect::EqMac, &mut falling, Duration::from_millis(50));
    assert!((falling.velocity[2] + 12.5).abs() < 0.001, "{falling:?}");
    // A report replaces where it is and its speed outright.
    let reported = Carried::reported(
        GameDialect::EqMac,
        SpawnKind::Npc,
        1,
        Position {
            x: 3.0,
            y: 4.0,
            z: 5.0,
            heading: 128.0,
        },
        [1.0, 2.0, 0.0],
        0.4,
    );
    assert_eq!(
        (reported.position.x, reported.velocity, reported.forward),
        (3.0, [1.0, 2.0, 0.0], 0.4)
    );
    assert_eq!(reported.since_report, Duration::ZERO);
}

/// A Titanium report's motion for an animation value and deltas in u/s,
/// as the decoder gives it: the input is the animation over 40.
fn titanium(kind: SpawnKind, race: u32, velocity: [f32; 3], animation: f32) -> Carried {
    Carried::reported(
        GameDialect::Titanium,
        kind,
        race,
        Position::default(),
        velocity,
        animation / 40.0,
    )
}

#[test]
fn titanium_relaxes_a_p99_npc_from_its_deltas_to_its_animations_pace() {
    // P99 packs an NPC's deltas at about 2.2 times its speed in the
    // program's unit; an animation value of 20 is 11.64 a second.
    let steady = 0.582 * 20.0;
    for millis in [7, 16, 33] {
        let mut spawn = titanium(SpawnKind::Npc, 1, [0.0, 2.2 * steady, 0.0], 20.0);
        for _ in 0..3 {
            carry(
                GameDialect::Titanium,
                &mut spawn,
                Duration::from_millis(millis),
            );
        }
        // Within 4 % after three calls, whatever their length.
        assert!(
            (spawn.velocity[1] / steady - 1.0).abs() < 0.04,
            "{millis} ms: {spawn:?}"
        );
        for _ in 0..30 {
            carry(
                GameDialect::Titanium,
                &mut spawn,
                Duration::from_millis(millis),
            );
        }
        assert!((spawn.velocity[1] - 11.636).abs() < 0.01, "{spawn:?}");
    }
    // Reported as P99 walks it, each 10 units, it lands near each report.
    for fps in [30, 60, 144] {
        let misses = walk_misses(
            &Walk {
                dialect: GameDialect::Titanium,
                kind: SpawnKind::Npc,
                speed: steady,
                spacing: 10.0,
                velocity: [0.0, 2.2 * steady, 0.0],
                forward: 0.5,
            },
            fps,
        );
        assert!(
            misses.iter().all(|miss| miss.abs() <= 1.5),
            "{fps} fps: {misses:?}"
        );
    }
}

#[test]
fn titanium_carries_a_player_at_the_speed_its_deltas_give() {
    // A running player, 42.67 a second for each unit of input: its
    // deltas give its speed, and its input settles there.
    let speed = 42.667 * 1.05;
    for fps in [30, 60, 144] {
        let misses = walk_misses(
            &Walk {
                dialect: GameDialect::Titanium,
                kind: SpawnKind::Player,
                speed,
                spacing: 30.0,
                velocity: [0.0, speed, 0.0],
                forward: 1.05,
            },
            fps,
        );
        assert!(
            misses.iter().all(|miss| miss.abs() <= 1.5),
            "{fps} fps: {misses:?}"
        );
    }
    // A player's speed keeps the full damping: from its deltas alone it
    // slows, to 62.5 % after one call.
    let mut spawn = titanium(SpawnKind::Player, 1, [0.0, 20.0, 0.0], 0.0);
    carry(GameDialect::Titanium, &mut spawn, Duration::from_millis(50));
    assert!((spawn.velocity[1] - 12.5).abs() < 0.001, "{spawn:?}");
}

#[test]
fn titanium_carries_an_eqemu_npc_on_its_animation_alone() {
    // Newer EQEmu sends no deltas; it moves an NPC 0.58 a second for
    // each unit of its animation value and reports it at each path
    // node, here 40 units apart.
    for animation in [10_u8, 20, 28] {
        for fps in [30, 60, 144] {
            let misses = walk_misses(
                &Walk {
                    dialect: GameDialect::Titanium,
                    kind: SpawnKind::Npc,
                    speed: 0.58 * f32::from(animation),
                    spacing: 40.0,
                    velocity: [0.0; 3],
                    forward: f32::from(animation) / 40.0,
                },
                fps,
            );
            assert!(
                misses.iter().all(|miss| miss.abs() <= 1.5),
                "animation {animation}, {fps} fps: {misses:?}"
            );
        }
    }
}

#[test]
fn titanium_keeps_level_races_and_has_no_stale_rule() {
    for race in [0x48, 0x49, 0x194] {
        assert_eq!(
            titanium(SpawnKind::Npc, race, [1.0, 2.0, 3.0], 0.0).velocity,
            [1.0, 2.0, 0.0]
        );
    }
    // 0x194 keeps its vertical motion on EQMac.
    let mac = Carried::reported(
        GameDialect::EqMac,
        SpawnKind::Npc,
        0x194,
        Position::default(),
        [1.0, 2.0, 3.0],
        0.0,
    );
    assert_eq!(mac.velocity, [1.0, 2.0, 3.0]);
    // Over 12 s without a report, a Titanium walker keeps walking.
    let mut spawn = titanium(SpawnKind::Npc, 1, [0.0; 3], 20.0);
    spawn.since_report = Duration::from_secs(13);
    carry(GameDialect::Titanium, &mut spawn, Duration::from_millis(50));
    assert!(spawn.position.y > 0.0, "{spawn:?}");
}

#[test]
fn both_generations_stand_a_carried_spawn_on_its_floor() {
    for dialect in [GameDialect::EqMac, GameDialect::Titanium] {
        assert_eq!(between_reports(dialect), ZBetween::OnFloor);
    }
}

#[test]
fn a_reported_heading_rate_turns_the_spawn_by_capped_spans_and_wraps() {
    let turning = |heading: f32, rate: f32| {
        let mut spawn = titanium(SpawnKind::Npc, 72, [0.0; 3], 0.0).turning(rate);
        spawn.position.heading = heading;
        spawn
    };
    // 40 units a second for a 50 ms call is 2 units.
    let mut spawn = turning(100.0, 40.0);
    carry(GameDialect::Titanium, &mut spawn, Duration::from_millis(50));
    assert!((spawn.position.heading - 102.0).abs() < 1e-4);
    // Twenty calls make the second's 40 units, whatever the frame rate.
    let mut spawn = turning(100.0, 40.0);
    for _ in 0..20 {
        carry(GameDialect::Titanium, &mut spawn, Duration::from_millis(50));
    }
    assert!((spawn.position.heading - 140.0).abs() < 1e-3);
    // One long call counts three spans at most, and no debt is kept.
    let mut spawn = turning(100.0, 40.0);
    carry(GameDialect::Titanium, &mut spawn, Duration::from_secs(1));
    assert!((spawn.position.heading - 106.0).abs() < 1e-4);
    // Both ends wrap at a full turn.
    let mut spawn = turning(511.0, 40.0);
    carry(GameDialect::Titanium, &mut spawn, Duration::from_millis(50));
    assert!((spawn.position.heading - 1.0).abs() < 1e-4);
    let mut spawn = turning(1.0, -40.0);
    carry(GameDialect::Titanium, &mut spawn, Duration::from_millis(50));
    assert!((spawn.position.heading - 511.0).abs() < 1e-4);
    // No rate, no turn; a rate that is not a number is none.
    let mut spawn = turning(100.0, f32::NAN);
    carry(GameDialect::Titanium, &mut spawn, Duration::from_millis(50));
    assert!((spawn.position.heading - 100.0).abs() < f32::EPSILON);
}
