use super::*;
use crate::client::session::{camp::Camp, ZoneExit};
use eq_network_game::movement::HeadingUpdate;
use eq_network_game::{command, world::CampStatus, zoning::LeaveCommand};

fn camp_at(origin: Position, to: Position, state: GroundState, stays: bool) {
    // The request's own word is the default one: the state wins.
    camp_through(
        origin,
        StepCommand::Ground {
            request: MovementRequest::new(MovementMode::Forward, to),
            state,
        },
        stays,
    );
}

fn camp_through(origin: Position, step: StepCommand, stays: bool) {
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
        camp.notice(&ClientCommand::Step(stamp.on(step)), &mut world, out)?;
        camp.observe(&Message::LoggedOut, &mut world, out)
    });
    outcome.result.unwrap();
    if stays {
        assert_eq!(
            outcome.sent.len(),
            0,
            "what the player did not ask for must not send Standing"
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
fn a_still_ground_frame_at_the_session_point_keeps_the_camp() {
    // The frames a host makes before it learns the player sat.
    let origin = Position {
        x: -700.,
        y: 2550.,
        z: 2.995_138_4,
        heading: 0.,
    };
    let idle = GroundState::new([0.; 2], false).unwrap();
    camp_at(origin, origin, idle, true);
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
fn a_turn_keeps_the_camp() {
    // Titanium's turn keys only rotate a seated player (0x4a2019, 0x4a2347).
    let origin = Position {
        z: 2.995_138_4,
        ..Position::default()
    };
    for heading in [origin.heading, 1., 300.] {
        for update in [HeadingUpdate::Rate, HeadingUpdate::Snapshot] {
            camp_through(origin, StepCommand::Turn { heading, update }, true);
        }
    }
}

#[test]
fn a_camp_ends_for_what_the_player_asks_and_not_for_where_the_body_goes() {
    // Its floor and gravity never touch the program's posture (0x48b6c5,
    // 0x48bb83); its movement input does (0x4a1d74).
    let origin = Position {
        z: 2.995_138_4,
        ..Position::default()
    };
    let (still, sliding) = ([0.; 2], [1., 0.]);
    for to in [
        origin,
        Position {
            z: origin.z.next_up(),
            ..origin
        },
        Position {
            z: origin.z + 1.,
            ..origin
        },
        Position {
            z: origin.z - 40.,
            ..origin
        },
        Position { x: 1., ..origin },
    ] {
        for velocity in [still, sliding] {
            for forward in [false, true] {
                let state = GroundState::new(velocity, forward).unwrap();
                camp_at(origin, to, state, !forward);
            }
        }
        let request = MovementRequest::new(MovementMode::Forward, to);
        camp_through(origin, StepCommand::Move(request.clone()), false);
        camp_through(origin, StepCommand::Move(request.unasked()), true);
    }
}
