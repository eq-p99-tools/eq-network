use super::super::feature::testing;
use super::*;
use eq_network_game::{movement::MotionAnswer, stamp::Admitted};
use eq_network_game::{
    movement::{CarrierSample, MovementMode},
    world::SpawnKind,
    GameDialect,
};

fn setup(start: Instant) -> (World, CarrierSample) {
    let mut world = World::new(5);
    world.player.admit(testing::player(7));
    world
        .body
        .admit(MotionSession::new(5, 7, world.player.as_ref().unwrap().position, start).unwrap());
    let mut boat = testing::spawn(8, SpawnKind::Npc);
    boat.race = 141;
    world.spawns.insert(boat.clone());
    world.carriers.observe(
        &WorldEvent::Spawns(vec![boat]),
        GameDialect::Titanium,
        start,
    );
    let sample = world.carriers.latest(8).unwrap().sample();
    (world, sample)
}

#[test]
fn accepted_boat_support_changes_only_on_an_accepted_proposal() {
    let start = Instant::now();
    let (mut world, sample) = setup(start);
    let at = start + Duration::from_millis(100);
    let accepted = Stamp {
        session_id: 5,
        created: at,
    }
    .on(MovementRequest::new(
        MovementMode::Forward,
        world.body.position().unwrap(),
    ))
    .map(|request| request.supported_by(Support::Spawn(sample)));
    let outcome = testing::run(|out| Motion::step_at(accepted.as_ref(), at, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(world.body.carrier_support(), Some(sample));
    let later = at + Duration::from_millis(100);
    let rejected = Stamp {
        session_id: 5,
        created: later,
    }
    .on(MovementRequest::new(
        MovementMode::Forward,
        Position {
            x: 1000.0,
            ..accepted.command.position
        },
    ));
    let outcome = testing::run(|out| Motion::step_at(rejected.as_ref(), later, &mut world, out));
    outcome.result.unwrap();
    assert!(outcome.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
            event: MotionAnswer::Sent {
                refused: Some(_),
                ..
            },
            ..
        }))
    )));
    assert_eq!(world.body.carrier_support(), Some(sample));
    world
        .body
        .motion_mut()
        .unwrap()
        .calibrate(
            MotionCalibration {
                units_per_second: 6.0,
                velocity_scale: 0.05,
                animation: 12,
                backward: None,
                walk: None,
                strafe: None,
                diagonal: DiagonalRates::default(),
                swim_backward_units_per_second: None,
                swim: None,
            },
            later,
        )
        .unwrap();
    let later = later + Duration::from_millis(100);
    let unlinked = Stamp {
        session_id: 5,
        created: later,
    }
    .on(MovementRequest::new(
        MovementMode::Forward,
        accepted.command.position,
    ));
    let outcome = testing::run(|out| Motion::step_at(unlinked.as_ref(), later, &mut world, out));
    outcome.result.unwrap();
    assert!(outcome.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
            event: MotionAnswer::Sent { refused: None, .. },
            ..
        }))
    )));
    assert_eq!(world.body.carrier_support(), None);
}

#[test]
fn invalid_correction_preserves_support_but_correction_suspend_and_admission_clear_it() {
    let now = Instant::now();
    let (mut world, sample) = setup(now);
    world.body.record_carrier_support(Some(sample));
    let mut player = testing::player(7);
    let invalid = Position {
        x: f32::NAN,
        ..player.position
    };
    assert!(world.body.correct(&mut player, invalid, now).is_err());
    assert_eq!(world.body.carrier_support(), Some(sample));
    let position = player.position;
    world.body.correct(&mut player, position, now).unwrap();
    assert_eq!(world.body.carrier_support(), None);
    world.body.record_carrier_support(Some(sample));
    world.body.suspend();
    assert_eq!(world.body.carrier_support(), None);
    world.body.record_carrier_support(Some(sample));
    world
        .body
        .admit(MotionSession::new(6, 7, position, now).unwrap());
    assert_eq!(world.body.carrier_support(), None);
}

#[test]
fn no_move_is_sent_while_an_arrival_aboard_is_held() {
    let start = Instant::now();
    let (mut world, sample) = setup(start);
    *world.arrival = Some(super::super::riders::Pending::Aboard {
        sample,
        local: Position::default(),
        until: start + Duration::from_secs(60),
    });
    let held = Stamp {
        session_id: 5,
        created: start,
    }
    .on(MovementRequest::new(
        MovementMode::Forward,
        world.body.position().unwrap(),
    ));
    let outcome = testing::run(|out| Motion::step(held.as_ref(), &mut world, out));
    outcome.result.unwrap();
    assert_eq!(outcome.sent, []);
    assert_eq!(outcome.unreliable, []);
    assert!(outcome.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
            event: MotionAnswer::Refused { .. },
            ..
        }))
    )));
}
