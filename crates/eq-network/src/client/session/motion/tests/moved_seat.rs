//! A seated player whom the world moves stays seated and camps on: only the
//! player's own input, damage and commands change a posture, and the camp
//! follows the posture (0x4a1d74, 0x4a56e3, 0x483556). A ship's rider is in
//! [`super::ship_camp`].
use super::*;
use crate::client::session::camp::Camp;
use eq_network_game::{
    command,
    doors::Door,
    world::{CampEnd, CampStatus},
    zoning::{LeaveCommand, SameZoneRelocation},
};

struct Sitter {
    start: Instant,
    world: World,
    camp: Camp,
}

/// Seated and counting down a camp.
fn sitter() -> Sitter {
    let start = Instant::now().checked_sub(Duration::from_secs(5)).unwrap();
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    world.player.admit(testing::player(7));
    let mut motion = MotionSession::new(5, 7, at(0.), start)
        .unwrap()
        .with_falls(true);
    motion
        .calibrate(
            MotionCalibration {
                swim_backward_units_per_second: None,
                swim: None,
                units_per_second: 6.0,
                velocity_scale: 0.05,
                animation: 12,
                backward: None,
                walk: None,
                strafe: None,
                diagonal: DiagonalRates::default(),
            },
            start,
        )
        .unwrap();
    world.body.write(&OWNER).admit(motion);
    let mut camp = Camp::default();
    let camping = ClientCommand::Leave(stamp(start).on(LeaveCommand::Camp));
    let begun = testing::run(|out| {
        world.posture.set(7, Posture::Sitting, out)?;
        camp.handle(&camping, &mut world, out)
    });
    begun.result.unwrap();
    assert_eq!(begun.sent.last(), Some(&command::titanium_camp()));
    Sitter { start, world, camp }
}

fn stamp(created: Instant) -> Stamp {
    Stamp {
        session_id: 5,
        created,
    }
}

impl Sitter {
    /// One step as the zone delivers it: to the camp, then to its owner.
    fn step(&mut self, ms: u64, step: StepCommand) -> Vec<ClientEvent> {
        let now = self.start + Duration::from_millis(ms);
        let command = ClientCommand::Step(stamp(now).on(step));
        let outcome = testing::run(|out| {
            self.camp.notice(&command, &mut self.world, out)?;
            let ClientCommand::Step(step) = &command else {
                unreachable!()
            };
            match &step.command {
                StepCommand::Move(request) => {
                    Motion::step_at(step.stamp.on(request), now, &mut self.world, out)
                }
                StepCommand::Ground { request, state } => Motion::step_with_ground(
                    step.stamp.on(request),
                    Some(*state),
                    now,
                    &mut self.world,
                    out,
                ),
                StepCommand::Swim { .. } | StepCommand::Turn { .. } => unreachable!(),
            }?;
            self.camp.tick(now, &mut self.world, out)
        });
        outcome.result.unwrap();
        outcome.events
    }

    fn assert_undisturbed(&self, events: &[ClientEvent]) {
        assert_eq!(self.world.posture.current(), Some(PostureState::Sitting));
        assert_eq!(abandoned(events), None, "{events:?}");
    }
}

fn abandoned(events: &[ClientEvent]) -> Option<CampEnd> {
    events.iter().find_map(|event| match event {
        ClientEvent::World(WorldEvent::Camp(CampStatus::Abandoned { by })) => Some(*by),
        _ => None,
    })
}

fn refused(events: &[ClientEvent]) -> bool {
    events.iter().any(|event| {
        matches!(
            event,
            ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
                event: MotionAnswer::Sent {
                    refused: Some(_),
                    ..
                },
                ..
            }))
        )
    })
}

fn moved(to: Position) -> MovementRequest {
    MovementRequest::new(MovementMode::Forward, to).unasked()
}

#[test]
fn a_fall_or_a_floor_that_lifts_the_body_leaves_the_player_seated() {
    let to = |rise| {
        moved(Position {
            z: at(0.).z + rise,
            ..at(0.)
        })
    };
    let mut fall = to(-3.).airborne_at(-20.);
    fall.mode = MovementMode::Fall;
    let still = GroundState::new([0.; 2], false).unwrap();
    // The floor gives a body whose size changes another height.
    for step in [
        StepCommand::Move(fall),
        StepCommand::Move(to(0.6)),
        StepCommand::Move(to(-0.6)),
        StepCommand::Ground {
            request: to(0.6),
            state: still,
        },
        StepCommand::Ground {
            request: to(-0.6),
            state: still,
        },
    ] {
        let mut sitter = sitter();
        let events = sitter.step(1000, step);
        assert!(!refused(&events), "{events:?}");
        sitter.assert_undisturbed(&events);
    }
}

#[test]
fn a_lift_carries_a_seated_player_who_camps_on() {
    let mut sitter = sitter();
    let mut lift = Door {
        id: 4,
        model: "LIFT".into(),
        position: Position::default(),
        incline: 0,
        size: 100,
        open_type: 59,
        state_at_spawn: 0,
        invert_state: 0,
        parameter: 9,
        action: None,
    };
    sitter.world.lifts.spawned(&lift, sitter.start);
    lift.action = Some(2);
    sitter.world.lifts.moved(&lift, sitter.start);
    let top = (1..=16_u8).map(|step| (u64::from(step) * 100, (0.9 * f32::from(step)).min(9.)));
    for (ms, rise) in top {
        let to = Position {
            z: at(0.).z + rise,
            ..at(0.)
        };
        let events = sitter.step(
            ms + 100,
            StepCommand::Move(moved(to).supported_by(Support::Door(4))),
        );
        assert!(!refused(&events), "{ms}: {events:?}");
        assert_eq!(sitter.world.body.position(), Some(to));
        sitter.assert_undisturbed(&events);
    }
}

#[test]
fn a_server_move_leaves_the_player_seated_and_camping() {
    let to = at(40.);
    for event in [
        WorldEvent::Position {
            spawn_id: 7,
            position: to,
            velocity: [0.; 3],
            forward: 0.,
            turn: 0.,
        },
        WorldEvent::SameZoneRelocated(SameZoneRelocation {
            session_id: 5,
            spawn_id: 7,
            position: to,
        }),
    ] {
        let mut sitter = sitter();
        let now = sitter.start + Duration::from_millis(500);
        let message = Message::Event(event);
        sitter.world.correct_own(to, now).unwrap();
        let heard = testing::run(|out| {
            Motion::new(true, true, None).observe(&message, &mut sitter.world, out)?;
            sitter.camp.observe(&message, &mut sitter.world, out)?;
            sitter.camp.tick(now, &mut sitter.world, out)
        });
        heard.result.unwrap();
        sitter.assert_undisturbed(&heard.events);
        // The still frame the host answers with, settled on the new floor.
        let settled = Position {
            z: to.z - 0.1,
            ..to
        };
        let events = sitter.step(1000, StepCommand::Move(moved(settled)));
        sitter.assert_undisturbed(&events);
    }
}

#[test]
fn the_players_own_step_stands_them_and_ends_the_camp() {
    // Even one that gets nowhere: the input stands the program's player.
    for x in [0., 0.5] {
        for ground in [false, true] {
            let mut sitter = sitter();
            let request = MovementRequest::new(MovementMode::Forward, at(x));
            let step = if ground {
                StepCommand::Ground {
                    request,
                    state: GroundState::new([0.; 2], true).unwrap(),
                }
            } else {
                StepCommand::Move(request)
            };
            let events = sitter.step(1000, step);
            assert_eq!(sitter.world.posture.current(), Some(PostureState::Standing));
            assert_eq!(abandoned(&events), Some(CampEnd::Moving), "{events:?}");
        }
    }
}

#[test]
fn a_camp_ends_when_the_server_changes_the_posture() {
    let mut sitter = sitter();
    let outcome = testing::run(|out| {
        // The same word again changes nothing.
        sitter.world.posture.observed(PostureState::Sitting);
        sitter.camp.tick(sitter.start, &mut sitter.world, out)
    });
    outcome.result.unwrap();
    sitter.assert_undisturbed(&outcome.events);
    let outcome = testing::run(|out| {
        // A stand and a new seat between two ticks still ends it.
        sitter.world.posture.observed(PostureState::Standing);
        sitter.world.posture.observed(PostureState::Sitting);
        sitter.camp.tick(sitter.start, &mut sitter.world, out)
    });
    outcome.result.unwrap();
    assert_eq!(abandoned(&outcome.events), Some(CampEnd::Other));
}
