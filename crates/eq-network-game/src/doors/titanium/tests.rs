use super::*;

fn door(open_type: u8) -> Door {
    Door {
        id: 3,
        model: "LIFT".into(),
        position: crate::world::Position::default(),
        incline: 0,
        size: 100,
        open_type,
        state_at_spawn: 0,
        invert_state: 0,
        parameter: 0,
        action: None,
    }
}

fn with_field(open_type: u8, field: i16) -> Door {
    Door {
        parameter: u32::from(field.cast_unsigned()) | 0x0005_0000,
        ..door(open_type)
    }
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

/// Whether the door goes back on its own `after` seconds from `at`.
fn returns(door: &Door, at: Instant, after: f32) -> bool {
    returns_at(door, at).is_some_and(|back| near((back - at).as_secs_f32(), after))
}

#[test]
fn a_spawned_door_takes_the_programs_state() {
    let spawned = |open_type: u8, state: u8| {
        let mut door = door(open_type);
        door.state_at_spawn = state;
        spawned_state(&door)
    };
    // 0x4903d4's types keep 1 for spawn states 1 and 2; others take 2.
    for open_type in [50, 51, 52, 54, 58, 153, 155] {
        assert_eq!(spawned(open_type, 1), Some(1), "type {open_type}");
        assert_eq!(spawned(open_type, 2), Some(1), "type {open_type}");
    }
    for open_type in [0, 53, 59, 65, 152, 156] {
        assert_eq!(spawned(open_type, 1), Some(2), "type {open_type}");
        assert_eq!(spawned(open_type, 2), Some(2), "type {open_type}");
    }
    assert_eq!(spawned(50, 3), Some(0));
    assert_eq!(spawned(50, 0), Some(0));
    assert_eq!(spawned(50, 7), Some(7));
    // After the server moves it, the state is the unread mover's.
    let mut moved = door(50);
    moved.action = Some(2);
    assert_eq!(spawned_state(&moved), None);
}

#[test]
fn only_state_1_with_minus_2_ignores_clicks() {
    let marked = |open_type: u8, field: i16, state: u8| {
        let mut door = with_field(open_type, field);
        door.state_at_spawn = state;
        ignores_clicks(&door)
    };
    assert!(marked(50, -2, 1));
    assert!(marked(153, -2, 2));
    assert!(!marked(50, -2, 0));
    assert!(!marked(50, -1, 1));
    assert!(!marked(50, -3, 1));
    // A type the program puts in state 2.
    assert!(!marked(0, -2, 1));
}

#[test]
fn the_field_is_the_params_low_half_signed_and_sets_the_travel() {
    assert_eq!(field(&with_field(59, -40)), -40);
    assert_eq!(Vertical::of(&with_field(59, -40)).unwrap().travel, 40.0);
    assert_eq!(Vertical::of(&with_field(59, -2)).unwrap().travel, 0.0);
    assert_eq!(Vertical::of(&with_field(75, -1)).unwrap().travel, 22.0);
    assert_eq!(Vertical::of(&with_field(75, 0)).unwrap().travel, 22.0);
    assert_eq!(Vertical::of(&with_field(76, 30)).unwrap().travel, 30.0);
    assert_eq!(Vertical::of(&with_field(80, 30)).unwrap().travel, -30.0);
}

#[test]
fn rates_are_twenty_units_a_second_for_each_unit_of_rate() {
    let lift = Vertical::of(&with_field(59, 100)).unwrap();
    assert!(near(lift.open_speed, 9.0) && near(lift.close_speed, 9.0));
    let step = Vertical::of(&door(60)).unwrap();
    assert_eq!(step.travel, 8.0);
    assert!(near(step.open_speed, 9.0) && near(step.close_speed, 5.0));
    let sink = Vertical::of(&door(146)).unwrap();
    assert_eq!(sink.travel, -10.0);
    assert_eq!((sink.open_speed, sink.close_speed), (20.0, 20.0));
    assert_eq!(Vertical::of(&door(141)).unwrap().travel, 128.0);
    for none in [0, 5, 15, 58, 82, 119] {
        assert_eq!(Vertical::of(&door(none)), None, "type {none}");
    }
}

#[test]
fn slides_follow_the_heading_axis_and_seventy_nine_and_eighty_one_reverse() {
    let mut slide = door(15);
    for (heading, direction) in [
        (128.0, [0.0, 1.0, 0.0]),
        (384.0, [0.0, -1.0, 0.0]),
        (256.0, [1.0, 0.0, 0.0]),
        (0.0, [-1.0, 0.0, 0.0]),
        (100.0, [-1.0, 0.0, 0.0]),
    ] {
        slide.position.heading = heading;
        let found = Slide::of(&slide).unwrap();
        assert_eq!((found.distance, found.direction), (10.0, direction));
        assert!(near(found.open_speed, 7.0) && near(found.close_speed, 7.0));
    }
    let mut reversed = with_field(79, 0);
    reversed.position.heading = 128.0;
    let found = Slide::of(&reversed).unwrap();
    assert_eq!((found.distance, found.direction), (22.0, [0.0, -1.0, 0.0]));
    assert_eq!(Slide::of(&with_field(78, 12)).unwrap().distance, 12.0);
    assert_eq!(Slide::of(&door(59)), None);
}

#[test]
fn each_sliding_type_has_its_own_travel_and_the_second_block_its_own_axis() {
    let travel = |door: &Door| Slide::of(door).map(|slide| slide.distance);
    for (kind, distance) in [
        (10, 8.0),
        (12, 8.0),
        (17, 10.0),
        (20, 14.0),
        (22, 14.0),
        (26, 22.0),
        (45, 1.0),
        (125, 10.0),
        (152, 10.0),
    ] {
        assert_eq!(travel(&door(kind)), Some(distance), "type {kind}");
    }
    assert_eq!(travel(&with_field(26, -12)), Some(12.0));
    assert_eq!(travel(&with_field(26, -2)), Some(22.0));
    for still in [0, 9, 13, 14, 18, 19, 23, 24, 28, 54, 57, 58, 60, 140] {
        assert_eq!(travel(&door(still)), None, "type {still}");
    }
    let mut slide = door(125);
    for (heading, direction) in [
        (0.0, [0.0, 1.0, 0.0]),
        (128.0, [1.0, 0.0, 0.0]),
        (256.0, [0.0, -1.0, 0.0]),
        (384.0, [-1.0, 0.0, 0.0]),
        (100.0, [-1.0, 0.0, 0.0]),
    ] {
        slide.position.heading = heading;
        assert_eq!(Slide::of(&slide).unwrap().direction, direction);
    }
    let quick = Slide::of(&slide).unwrap();
    assert!(near(quick.open_speed, 15.0) && near(quick.close_speed, 7.0));
}

#[test]
fn hinges_turn_about_the_vertical_and_drawbridges_levers_and_pendulums_tip() {
    use TurnAxis::{Heading, Incline};
    for (kind, axis, by, open, close) in [
        (0, Heading, 128.0, 160.0, 160.0),
        (4, Heading, 128.0, 160.0, 160.0),
        (8, Heading, 128.0, 160.0, 160.0),
        (5, Heading, -128.0, 160.0, 160.0),
        (7, Heading, -128.0, 160.0, 160.0),
        (30, Incline, -128.0, 200.0, 80.0),
        (35, Incline, -128.0, 320.0, 160.0),
        (36, Incline, 128.0, 320.0, 160.0),
        (40, Incline, -128.0, 160.0, 160.0),
        (130, Incline, -248.0, 320.0, 320.0),
    ] {
        let turn = Turn::of(&door(kind)).unwrap();
        assert_eq!((turn.axis, turn.by), (axis, by), "type {kind}");
        assert!(
            near(turn.open_speed, open) && near(turn.close_speed, close),
            "type {kind}"
        );
    }
    for still in [9, 15, 31, 37, 41, 54, 58, 59, 65, 100, 105, 131] {
        assert_eq!(Turn::of(&door(still)), None, "type {still}");
    }
    // The angle a door stands tipped at as placed; -128 comes unsigned.
    let tipped = |incline| Door { incline, ..door(0) }.tipped();
    assert_eq!([tipped(0), tipped(384), tipped(512)], [0.0, 384.0, 0.0]);
    assert_eq!(tipped((-128_i32).cast_unsigned()), 384.0);
}

#[test]
fn the_floor_sweep_takes_only_the_programs_types_and_every_door_is_a_wall() {
    for floor in [30, 45, 50, 51, 54, 59, 153, 155] {
        assert!(Solidity::of(floor, 1).floor, "type {floor}");
    }
    for not in [0, 5, 8, 15, 29, 46, 52, 53, 60, 65, 120, 156] {
        assert!(!Solidity::of(not, 1).floor, "type {not}");
    }
    assert!(Solidity::of(27, 154).floor && !Solidity::of(27, 1).floor);
    assert!(Solidity::of(26, 205).floor && Solidity::of(26, 212).floor);
    assert!(Solidity::of(8, 208).floor && !Solidity::of(8, 1).floor);
    // 0x42cdb1 collides with every door actor: a shut portcullis (65)
    // stops the player like a hinged door, in any zone.
    for open_type in 0..=u8::MAX {
        for zone in [1, 59, 154] {
            assert!(Solidity::of(open_type, zone).wall, "type {open_type}");
        }
    }
    assert_eq!(Solidity::default(), Solidity::BOTH);
}

#[test]
fn the_programs_return_times_by_type_and_field() {
    let after = |open_type, field| returns_after(&with_field(open_type, field));
    assert_eq!(after(0, 0), Some(Duration::from_secs(10)));
    assert_eq!(after(5, 0), Some(Duration::from_secs(10)));
    assert_eq!(after(1, 0), Some(Duration::from_secs(20)));
    assert_eq!(after(59, 170), Some(Duration::from_secs(20)));
    assert_eq!(after(59, 171), None);
    assert_eq!(after(5, -2), None);
    assert_eq!(after(5, -3), None);
    assert_eq!(after(5, -1), Some(Duration::from_secs(10)));
    assert_eq!(after(40, 1500), Some(Duration::from_millis(1500)));
    assert_eq!(after(45, 32001), Some(Duration::from_mins(30)));
    assert_eq!(after(50, 0), Some(Duration::from_secs(20)));
    assert_eq!(after(116, 0), Some(Duration::from_secs(6)));
    assert_eq!(after(58, 0), Some(Duration::from_secs(2)));
    assert_eq!(after(106, 0), None);
    assert_eq!(after(115, 0), Some(Duration::from_millis(1)));
    assert_eq!(after(130, 0), Some(Duration::from_millis(800)));
    assert_eq!(after(150, 0), Some(Duration::from_secs(4)));
    assert_eq!(after(152, 0), Some(Duration::from_secs(3)));
}

#[test]
fn only_forty_and_forty_five_return_by_a_click_naming_no_player() {
    assert!(returns_by_click(&door(40)) && returns_by_click(&door(45)));
    assert!(!returns_by_click(&door(50)) && !returns_by_click(&door(59)));
    let click = return_click(9);
    assert_eq!(click.opcode, 0x043b);
    assert_eq!(
        click.body,
        [9, 0, 0, 0, 0xfe, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
    );
}

#[test]
fn a_door_away_from_its_rest_goes_back_and_an_inverted_one_by_the_open_action() {
    let mut plain = door(5);
    assert!(!away(&plain));
    plain.state_at_spawn = 1;
    assert!(away(&plain));
    plain.action = Some(3);
    assert!(!away(&plain));
    assert_eq!(return_action(&plain), 3);
    let mut inverted = door(5);
    inverted.invert_state = 1;
    assert!(away(&inverted));
    inverted.state_at_spawn = 1;
    assert!(!away(&inverted));
    inverted.action = Some(3);
    assert!(away(&inverted));
    assert_eq!(return_action(&inverted), 2);
}

#[test]
fn a_lift_says_when_it_sinks_and_when_it_goes_back_from_where_it_stood() {
    let start = Instant::now();
    let mut lifts = Lifts::default();
    // Spawned open (state 1), 90 up: back down 20 s from its spawn.
    let mut open = Door {
        parameter: 90,
        state_at_spawn: 1,
        ..door(59)
    };
    lifts.spawned(&open, start);
    assert_eq!(lifts.returns_at(3), Some(start + Duration::from_secs(20)));
    assert!(!lifts.sinks(3, start, start + Duration::from_secs(19)));
    assert!(lifts.sinks(
        3,
        start + Duration::from_secs(19),
        start + Duration::from_secs(21)
    ));
    // Opened again mid-return from 45 up: 5 s to the top, then 20 s.
    open.action = Some(2);
    let at = start + Duration::from_secs(25);
    lifts.moved(&open, at);
    assert!((lifts.offset(3, at).unwrap() - 45.0).abs() < 0.01);
    assert_eq!(lifts.returns_at(3), Some(at + Duration::from_secs(25)));
    assert_eq!(
        returns_at(&open, at),
        Some(at + Duration::from_secs(30)),
        "the table's full-travel estimate differs"
    );
}

#[test]
fn a_door_returns_after_arrival_or_during_a_long_travel() {
    let at = Instant::now();
    let mut hinge = door(5);
    hinge.action = Some(2);
    // Its quarter turn takes 0.8 s, then 10 s.
    assert!(returns(&hinge, at, 10.8));
    hinge.action = Some(3);
    assert_eq!(returns_at(&hinge, at), None);
    // 90 units at 9 a second is 10 s, so 20 s after arrival.
    let mut lift = with_field(59, 90);
    lift.action = Some(2);
    let back = returns_at(&lift, at).unwrap();
    assert!(back > at + Duration::from_millis(29_990) && back < at + Duration::from_millis(30_010));
    // A pendulum turns back as it arrives, before its 0.8 s are up.
    let mut quick = with_field(130, 0);
    quick.action = Some(2);
    assert!(returns(&quick, at, 0.775));
}

#[test]
fn a_lift_rises_on_the_servers_open_and_its_own_return_brings_it_down() {
    let start = Instant::now();
    let mut lifts = Lifts::default();
    let mut lift = with_field(59, 45);
    lifts.spawned(&lift, start);
    assert_eq!(lifts.offset(3, start), Some(0.0));
    lift.action = Some(2);
    lifts.moved(&lift, start);
    let half = start + Duration::from_millis(2500);
    assert!(near(lifts.offset(3, half).unwrap(), 22.5));
    assert!(near(lifts.rise(3, start, half), 22.5));
    let top = start + Duration::from_secs(5);
    assert!(near(lifts.offset(3, top).unwrap(), 45.0));
    assert!(!lifts.moves(3, top, top + Duration::from_secs(19)));
    // 20 s after arriving it goes back down at its closing speed.
    let back = top + Duration::from_secs(20);
    assert!(near(
        lifts.offset(3, back + Duration::from_secs(1)).unwrap(),
        36.0
    ));
    assert_eq!(lifts.rise(3, back, back + Duration::from_secs(1)), 0.0);
    assert!(near(
        lifts.offset(3, back + Duration::from_secs(9)).unwrap(),
        0.0
    ));
}

#[test]
fn the_servers_close_during_the_own_return_neither_jumps_nor_doubles_the_step() {
    let start = Instant::now();
    let mut lifts = Lifts::default();
    let mut lift = with_field(59, 45);
    lifts.spawned(&lift, start);
    lift.action = Some(2);
    lifts.moved(&lift, start);
    let returning = start + Duration::from_secs(26);
    let before = lifts.offset(3, returning).unwrap();
    assert!(near(before, 36.0));
    lift.action = Some(3);
    lifts.moved(&lift, returning);
    assert!(near(lifts.offset(3, returning).unwrap(), before));
    let later = returning + Duration::from_secs(1);
    assert!(near(lifts.offset(3, later).unwrap(), 27.0));
}

#[test]
fn a_close_part_way_up_runs_back_from_there_at_the_closing_speed() {
    let start = Instant::now();
    let mut lifts = Lifts::default();
    let mut step = door(65);
    lifts.spawned(&step, start);
    step.action = Some(2);
    lifts.moved(&step, start);
    let turn = start + Duration::from_millis(500);
    step.action = Some(3);
    lifts.moved(&step, turn);
    let later = turn + Duration::from_millis(400);
    assert!(near(lifts.offset(3, later).unwrap(), 2.5));
    assert_eq!(lifts.rise(3, turn, later), 0.0);
}

#[test]
fn a_lift_carries_only_a_rider_within_reach_of_a_floor_it_stands_players_on() {
    let start = Instant::now();
    let mut lifts = Lifts::default();
    let mut lift = with_field(59, 45);
    lift.position.z = 5.0;
    lifts.spawned(&lift, start);
    lift.action = Some(2);
    lifts.moved(&lift, start);
    let from = start + Duration::from_secs(1);
    let to = from + Duration::from_millis(500);
    let at = |x: f32, z: f32| crate::world::Position {
        x,
        z,
        ..crate::world::Position::default()
    };
    // At 1 s the lift stands 9 up, at z 14: a rider 310 away in 3D rides.
    let edge = (RIDER_REACH * RIDER_REACH - 9.0 * 9.0).sqrt();
    assert!(near(
        lifts.carry(3, 1, (at(0.0, 14.0), from), from, to),
        4.5
    ));
    assert!(near(
        lifts.carry(3, 1, (at(edge - 0.01, 5.0), from), from, to),
        4.5
    ));
    assert_eq!(
        lifts.carry(3, 1, (at(edge + 0.01, 5.0), from), from, to),
        0.0
    );
    assert_eq!(
        lifts.carry(3, 1, (at(RIDER_REACH, 14.0), from), from, to),
        0.0 + 4.5 * 1.0
    );
    assert_eq!(
        lifts.carry(3, 1, (at(RIDER_REACH + 0.01, 14.0), from), from, to),
        0.0
    );
    assert_eq!(lifts.carry(9, 1, (at(0.0, 14.0), from), from, to), 0.0);
    // Once the lift stands still at the top it carries no one.
    let top = start + Duration::from_secs(6);
    assert_eq!(
        lifts.carry(
            3,
            1,
            (at(0.0, 50.0), top),
            top,
            top + Duration::from_secs(1)
        ),
        0.0
    );
    // A vertical door the floor sweep skips carries no one.
    let mut step = door(65);
    step.id = 4;
    lifts.spawned(&step, start);
    step.action = Some(2);
    lifts.moved(&step, start);
    assert_eq!(lifts.carry(4, 1, (at(0.0, 0.0), start), start, from), 0.0);
}

#[test]
fn a_door_takes_the_hosts_radius_while_it_draws_that_model() {
    let radius = |door_id, model: &str, radius| crate::doors::DoorRadius {
        door_id,
        model: model.into(),
        radius,
    };
    let mut lifts = Lifts::default();
    let lift = door(59);
    assert_eq!(lifts.reach(&lift), RIDER_REACH);
    assert!(near(RIDER_REACH, 310.0));
    lifts.set_radii(&[radius(3, "LIFT", 40.0), radius(4, "LIFT", 55.0)]);
    assert!(near(lifts.reach(&lift), 250.0));
    // Another model under the same ID keeps the program's no-model reach.
    let other = Door {
        model: "GATE".into(),
        ..door(59)
    };
    assert_eq!(lifts.reach(&other), RIDER_REACH);
    // Each list replaces the last, and a radius that is not a positive
    // number is left out.
    for bad in [0.0, -5.0, f32::NAN, f32::INFINITY] {
        lifts.set_radii(&[radius(3, "LIFT", bad)]);
        assert_eq!(lifts.reach(&lift), RIDER_REACH, "{bad}");
    }
    // A door removal forgets the motion but not the radii, which the
    // host sends once for a list that doesn't change.
    lifts.set_radii(&[radius(3, "LIFT", 40.0)]);
    lifts.clear();
    assert!(near(lifts.reach(&lift), 250.0));
}

#[test]
fn a_lift_carries_a_rider_within_its_own_reach() {
    let start = Instant::now();
    let mut lifts = Lifts::default();
    let mut lift = with_field(59, 45);
    lifts.spawned(&lift, start);
    lifts.set_radii(&[crate::doors::DoorRadius {
        door_id: 3,
        model: "LIFT".into(),
        radius: 40.0,
    }]);
    lift.action = Some(2);
    lifts.moved(&lift, start);
    let from = start + Duration::from_secs(1);
    let to = from + Duration::from_millis(500);
    // At 1 s the lift stands 9 up; a rider at that height is judged by
    // the 10 + 40 + 200 = 250 reach, not the no-model 310.
    let at = |x: f32| crate::world::Position {
        x,
        z: 9.0,
        ..crate::world::Position::default()
    };
    assert!(near(lifts.carry(3, 1, (at(249.99), from), from, to), 4.5));
    assert_eq!(lifts.carry(3, 1, (at(250.01), from), from, to), 0.0);
    assert_eq!(lifts.carry(3, 1, (at(300.0), from), from, to), 0.0);
}

#[test]
fn a_tall_lift_carries_its_rider_all_the_way_up_judged_where_it_stands_now() {
    let start = Instant::now();
    let mut lifts = Lifts::default();
    // Field 400: 400 up at 9 a second, past the rider reach.
    let mut lift = with_field(59, 400);
    lifts.spawned(&lift, start);
    lift.action = Some(2);
    lifts.moved(&lift, start);
    let mut z = 0.0;
    for step in 1..=450_u64 {
        let then = start + Duration::from_millis((step - 1) * 100);
        let now = start + Duration::from_millis(step * 100);
        let rider = crate::world::Position {
            z,
            ..crate::world::Position::default()
        };
        // The account runs from the start; the reach from the last sample.
        let risen = lifts.carry(3, 1, (rider, then), start, now);
        assert!(risen >= lifts.rise(3, start, now) - 1e-3, "stranded at {z}");
        z = lifts.offset(3, now).unwrap();
    }
    assert!((z - 400.0).abs() < 1e-3);
    // Judged at the start instead, the rider is out of reach by now.
    let top = crate::world::Position {
        z: 400.0,
        ..crate::world::Position::default()
    };
    assert_eq!(
        lifts.carry(3, 1, (top, start), start, start + Duration::from_secs(45)),
        0.0
    );
}

fn spawned(open_type: u8, state: u8, rest: u8) -> Door {
    Door {
        state_at_spawn: state,
        invert_state: rest,
        ..door(open_type)
    }
}

#[test]
fn a_hinged_door_spawned_opening_swings_open_and_closes_its_delay_after_spawn() {
    // Read R49-28b, "State 2, hinged": states 1 and 2 both open, and the
    // door closes its delay after spawn when its rest is 0.
    let at = Instant::now();
    for state in [1, 2] {
        for (open_type, delay) in [(0, 10), (5, 10), (1, 20), (8, 20)] {
            let hinge = spawned(open_type, state, 0);
            assert_eq!(spawned_state(&hinge), Some(2));
            assert_eq!(endpoint(&hinge), Some(true));
            assert_eq!(
                returns_at(&hinge, at),
                Some(at + Duration::from_secs(delay)),
                "{open_type} {state}"
            );
            assert_eq!(return_action(&hinge), CLOSE);
        }
    }
    // At rest already: shut (0, or 3 which spawns as 0) with rest 0.
    for state in [0, 3] {
        let hinge = spawned(0, state, 0);
        assert_eq!(endpoint(&hinge), Some(false));
        assert_eq!(returns_at(&hinge, at), None, "{state}");
    }
    // A door whose rest is open goes back opening (state 2 for rest 1).
    let inverted = spawned(0, 0, 1);
    assert_eq!(
        returns_at(&inverted, at),
        Some(at + Duration::from_secs(10))
    );
    assert_eq!(return_action(&inverted), OPEN);
    // Not built, so no return: a rest above 1, and state 4's 60 s.
    assert_eq!(returns_at(&spawned(0, 2, 2), at), None);
    let four = spawned(0, 4, 0);
    assert_eq!(endpoint(&four), None);
    assert_eq!(returns_at(&four, at), None);
}

#[test]
fn a_lift_spawned_opening_goes_back_its_delay_after_spawn_even_mid_rise() {
    let start = Instant::now();
    let mut lifts = Lifts::default();
    // Type 60 rises 8 in about 0.89 s; its 20 s run from spawn, not from
    // its arrival.
    lifts.spawned(&spawned(60, 2, 0), start);
    assert_eq!(lifts.returns_at(3), Some(start + Duration::from_secs(20)));
    assert!(near(
        lifts.offset(3, start + Duration::from_secs(19)).unwrap(),
        8.0
    ));
    let closing = start + Duration::from_secs(21);
    assert!(near(lifts.offset(3, closing).unwrap(), 8.0 - 0.25 * 20.0));
    // Type 75 rising 200 at 9 a second is still rising at 20 s: it turns
    // there, at 180, and goes down at 0.25 x 20.
    let mut tall = with_field(75, 200);
    tall.state_at_spawn = 2;
    lifts.spawned(&tall, start);
    assert_eq!(lifts.returns_at(3), Some(start + Duration::from_secs(20)));
    let turned = start + Duration::from_secs(20);
    assert!(near(lifts.offset(3, turned).unwrap(), 180.0));
    assert!(near(
        lifts.offset(3, turned + Duration::from_secs(1)).unwrap(),
        175.0
    ));
    // Never: +0x66 of -2 or -3, and type 59 with +0x66 above 170.
    for never in [with_field(60, -2), with_field(60, -3), with_field(59, 171)] {
        let never = Door {
            state_at_spawn: 2,
            ..never
        };
        lifts.spawned(&never, start);
        assert_eq!(lifts.returns_at(3), None, "{}", never.open_type);
    }
}

#[test]
fn the_movers_skipped_types_stand_at_their_base_and_never_go_back() {
    let at = Instant::now();
    for open_type in [50, 51, 52, 54, 55, 56, 57, 58, 153, 154, 155] {
        for state in [1, 2] {
            let skipped = spawned(open_type, state, 0);
            assert!(mover_skips(&skipped));
            assert_eq!(spawned_state(&skipped), Some(1));
            assert_eq!(endpoint(&skipped), Some(false));
            assert_eq!(returns_at(&skipped, at), None, "{open_type}");
        }
        // Nor after an action: the mover never times them.
        let mut moved = with_field(open_type, 500);
        moved.action = Some(2);
        assert_eq!(returns_at(&moved, at), None, "{open_type}");
    }
    assert!(!mover_skips(&door(53)));
    assert_eq!(spawned_state(&spawned(53, 1, 0)), Some(2));
}

#[test]
fn a_door_of_types_110_to_152_closes_as_soon_as_it_stands_open() {
    let start = Instant::now();
    let mut lifts = Lifts::default();
    // Type 140 sinks 10 at 1 x 20 a second: open at 0.5 s, and closing
    // at once, at 0.25 x 20, though its delay is 2 s.
    lifts.spawned(&spawned(140, 2, 0), start);
    let open = start + Duration::from_millis(500);
    assert_eq!(lifts.returns_at(3), Some(open));
    assert!(near(lifts.offset(3, open).unwrap(), -10.0));
    assert!(near(
        lifts.offset(3, open + Duration::from_millis(500)).unwrap(),
        -7.5
    ));
    // After the server's open too.
    let mut moved = spawned(140, 0, 0);
    lifts.spawned(&moved, start);
    moved.action = Some(2);
    lifts.moved(&moved, start);
    assert_eq!(lifts.returns_at(3), Some(open));
    // One that turns or slides does the same: 248 at 320 a second, and 10
    // at 20.
    assert!(returns(&spawned(130, 2, 0), start, 0.775));
    assert!(returns(&spawned(150, 2, 0), start, 0.5));
    // A type whose motion isn't known keeps its timer.
    assert!(returns(&spawned(135, 2, 0), start, 3.0));
    assert!(!closes_once_open(&door(115)));
}

#[test]
fn every_spawned_lift_starts_at_its_base_and_one_opening_rises() {
    let now = Instant::now();
    let mut lifts = Lifts::default();
    let mut lift = with_field(59, 18);
    // States 1 and 2 are both opening (2) for a type the mover steps:
    // placed at the base, it rises at 0.45 x 20 a second (read R49-28b).
    for state in [1, 2] {
        lift.state_at_spawn = state;
        lifts.spawned(&lift, now);
        assert_eq!(lifts.offset(3, now), Some(0.0), "{state}");
        assert!(near(
            lifts.offset(3, now + Duration::from_secs(1)).unwrap(),
            9.0
        ));
        assert!(near(
            lifts.offset(3, now + Duration::from_secs(3)).unwrap(),
            18.0
        ));
    }
    lift.state_at_spawn = 3;
    lifts.spawned(&lift, now);
    assert_eq!(lifts.offset(3, now + Duration::from_secs(1)), Some(0.0));
    // An action on a door that isn't vertical, or unknown, changes nothing.
    lifts.spawned(&door(5), now);
    assert_eq!(lifts.offset(3, now), None);
    lifts.moved(&door(5), now);
    assert_eq!(lifts.offset(3, now), None);
    lifts.spawned(&lift, now);
    lifts.clear();
    assert_eq!(lifts.offset(3, now), None);
}
