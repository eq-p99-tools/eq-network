use super::*;
use crate::client::session::{camp::Camp, ZoneExit};
use eq_network_game::{command, world::CampStatus, zoning::LeaveCommand};

fn camp_at(origin: Position, to: Position, state: GroundState, stays: bool) {
    let started = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
    let stamp = Stamp {
        session_id: 5,
        created: started + Duration::from_millis(100),
    };
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    world.player.admit(testing::player(7));
    world
        .body
        .write(&OWNER)
        .admit(MotionSession::new(5, 7, origin, started).unwrap());
    let mut camp = Camp::default();
    let begin = testing::run(|out| {
        camp.handle(
            &ClientCommand::Leave(stamp.on(LeaveCommand::Camp)),
            &mut world,
            out,
        )
    });
    begin.result.unwrap();
    assert_eq!(begin.sent, [command::titanium_camp()]);
    let outcome = testing::run(|out| {
        camp.notice(
            &ClientCommand::Step(stamp.on(StepCommand::Ground {
                request: MovementRequest::new(MovementMode::Forward, to),
                state,
            })),
            &mut world,
            out,
        )?;
        camp.observe(&Message::LoggedOut, &mut world, out)
    });
    outcome.result.unwrap();
    if stays {
        assert_eq!(
            outcome.sent.len(),
            0,
            "a motionless ground report must not send Standing"
        );
        assert!(matches!(
            outcome.events.as_slice(),
            [ClientEvent::World(WorldEvent::Camp(CampStatus::Camped))]
        ));
        assert!(matches!(world.exit(), Some(ZoneExit::CharacterSelect)));
    } else {
        assert_eq!(outcome.sent.len(), 1);
        assert!(matches!(
            outcome.events.last(),
            Some(ClientEvent::World(WorldEvent::Camp(
                CampStatus::Abandoned { .. }
            )))
        ));
        assert!(world.exit().is_none());
    }
}

#[test]
fn a_still_ground_frame_can_round_the_floor_height_without_abandoning_camp() {
    let origin = Position {
        x: -700.,
        y: 2550.,
        z: 2.995_138_4,
        heading: 0.,
    };
    let idle = GroundState::new([0.; 2], false).unwrap();
    for z in [origin.z, origin.z.next_up(), origin.z.next_down()] {
        camp_at(origin, Position { z, ..origin }, idle, true);
    }
}

#[test]
fn a_still_ground_frame_that_only_turns_keeps_the_camp() {
    // Titanium's turn keys only rotate a seated player (0x4a2019, 0x4a2347).
    let origin = Position {
        z: 2.995_138_4,
        ..Position::default()
    };
    let idle = GroundState::new([0.; 2], false).unwrap();
    camp_at(
        origin,
        Position {
            heading: 1.,
            ..origin
        },
        idle,
        true,
    );
}

#[test]
fn real_ground_input_and_displacement_still_abandon_camp() {
    let origin = Position {
        z: 2.995_138_4,
        ..Position::default()
    };
    let idle = GroundState::new([0.; 2], false).unwrap();
    for to in [
        Position { x: 1., ..origin },
        Position {
            z: origin.z.next_up().next_up(),
            ..origin
        },
        Position {
            z: origin.z + 1.,
            ..origin
        },
    ] {
        camp_at(origin, to, idle, false);
    }
    camp_at(
        origin,
        Position {
            z: origin.z.next_up(),
            ..origin
        },
        GroundState::new([0.; 2], true).unwrap(),
        false,
    );
    camp_at(
        origin,
        Position {
            z: origin.z.next_up(),
            ..origin
        },
        GroundState::new([1., 0.], false).unwrap(),
        false,
    );
}

#[test]
fn only_the_unassisted_ground_sample_can_report_floor_roundoff() {
    let from = Position {
        z: 2.995_138_4,
        ..Position::default()
    };
    let idle = GroundState::new([0.; 2], false).unwrap();
    let to = Position {
        z: from.z.next_up(),
        ..from
    };
    let ground = MovementRequest::new(MovementMode::Forward, to);
    assert!(idle_floor_roundoff(from, &ground, idle));
    let mut airborne = ground.clone();
    airborne.vertical_speed = Some(0.);
    for request in [
        airborne,
        ground.supported_by(Support::Door(4)),
        MovementRequest::new(MovementMode::Swim, to),
    ] {
        assert!(!idle_floor_roundoff(from, &request, idle));
    }
    // An adjacent float at a very large coordinate can cover real travel.
    let high = Position { z: 65_536., ..from };
    let high_step = MovementRequest::new(
        MovementMode::Forward,
        Position {
            z: high.z.next_up(),
            ..high
        },
    );
    assert!(!idle_floor_roundoff(high, &high_step, idle));
}

#[test]
fn a_rounding_adjustment_by_the_movement_owner_keeps_the_player_seated() {
    let start = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
    let stamp = Stamp {
        session_id: 5,
        created: start + Duration::from_millis(100),
    };
    let origin = Position {
        x: -700.,
        y: 2550.,
        z: 2.995_138_4,
        heading: 0.,
    };
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    world.player.admit(testing::player(7));
    world
        .body
        .write(&OWNER)
        .admit(MotionSession::new(5, 7, origin, start).unwrap());
    testing::run(|out| world.posture.set(7, Posture::Sitting, out))
        .result
        .unwrap();
    let sampled = Position {
        z: origin.z.next_up(),
        ..origin
    };
    let step = stamp.on(MovementRequest::new(MovementMode::Forward, sampled));
    let result = testing::run(|out| {
        Motion::step_with_ground(
            step.as_ref(),
            Some(GroundState::new([0.; 2], false).unwrap()),
            stamp.created,
            &mut world,
            out,
        )
    });
    result.result.unwrap();
    assert_eq!(world.posture.current(), Some(PostureState::Sitting));
    assert_eq!(result.sent.len(), 0, "no Standing appearance");
}
