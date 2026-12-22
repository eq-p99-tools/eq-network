//! Production movement-owner and station-entry controls, with a logical clock.
use super::*;
use crate::client::session::wire::{Titanium, Wire};
use eq_network_game::movement::{
    DiagonalRates, HeadingUpdate, MotionCalibration, MotionSession, MovementMode, MovementRequest,
};
use eq_network_game::world::Position;
use std::time::Duration;

fn at(start: Instant, millis: u64) -> Instant {
    start + Duration::from_millis(millis)
}

fn fixture(ordinary: bool) -> (Features, World, Instant) {
    let (mut features, mut world) = at_forge();
    if ordinary {
        features.tradeskills.scope = StationItems::Ordinary;
    }
    let mut inventory = Inventory::default();
    inventory.apply(InventoryUpdate::Snapshot(Vec::new()));
    *world.inventory = inventory.into();
    let start = Instant::now();
    let mut motion = MotionSession::new(5, 7, Position::default(), start)
        .unwrap()
        .with_gate(Titanium.update_gate());
    motion
        .calibrate(
            MotionCalibration {
                swim_backward_units_per_second: None,
                swim: None,
                diagonal: DiagonalRates::default(),
                units_per_second: 6.0,
                velocity_scale: 0.05,
                animation: 12,
                backward: None,
                walk: None,
                strafe: None,
            },
            start,
        )
        .unwrap();
    world.body.admit(motion);
    (features, world, start)
}

fn step(world: &mut World, now: Instant, position: Position) {
    let request = MovementRequest {
        position,
        mode: MovementMode::Forward,
        heading: HeadingUpdate::Rate,
        support: None,
        vertical_speed: None,
        history: None,
        asked: true,
        deflected: false,
    };
    world
        .body
        .motion_mut()
        .unwrap()
        .send_move_sample(
            Stamp {
                session_id: 5,
                created: now,
            }
            .on(&request),
            now,
            |_| Ok(()),
        )
        .unwrap();
    let mut player = testing::player(7);
    player.position = world.body.position().unwrap();
    world.player.admit(player);
}

fn try_open(features: &mut Features, world: &mut World, now: Instant) -> usize {
    let command = ClientCommand::Container(
        Stamp {
            session_id: 5,
            created: now,
        }
        .on(ContainerCommand::Open { drop_id: 5 }),
    );
    let outcome = testing::run(|out| {
        out.now = now;
        features.tradeskills.handle(&command, world, out)
    });
    outcome.result.unwrap();
    for packet in &outcome.sent {
        assert_eq!(packet.opcode, eq_network_game::objects::CLICK_OPCODE);
    }
    outcome.sent.len()
}

fn opened(features: &mut Features, world: &mut World, now: Instant) {
    let message = Message::Event(WorldEvent::Objects(ObjectUpdate::Container(view(true))));
    let outcome = testing::run(|out| {
        out.now = now;
        features.objects.observe(&message, world, out)?;
        features.tradeskills.observe(&message, world, out)
    });
    outcome.result.unwrap();
    assert_eq!(outcome.sent, []);
    assert!(world.container.is_open());
}

#[test]
fn a_station_open_and_action_accept_turn_only_motion_without_clearing_the_stop_fence() {
    for ordinary in [false, true] {
        let (mut features, mut world, start) = fixture(ordinary);
        step(
            &mut world,
            at(start, 300),
            Position {
                heading: 8.0,
                ..Position::default()
            },
        );
        assert_eq!(world.body.stop_pending(), Some(true));
        assert_eq!(world.body.travel_pending(), Some(false));
        assert_eq!(try_open(&mut features, &mut world, at(start, 400)), 1);
        assert!(!world.container.is_open(), "request is not an open reply");
        assert_eq!(try_open(&mut features, &mut world, at(start, 401)), 0);
        opened(&mut features, &mut world, at(start, 450));
        assert!(world.container.is_open());
        world
            .container
            .check_action(
                &world,
                at(start, 500),
                eq_network_game::reach::TITANIUM.objects,
            )
            .unwrap();
        assert_eq!(
            world.body.stop_pending(),
            Some(true),
            "other consumers keep their stop fence"
        );
    }
}

#[test]
fn a_server_correction_after_a_turn_does_not_require_a_real_step_to_open_a_station() {
    for ordinary in [false, true] {
        let (mut features, mut world, start) = fixture(ordinary);
        step(
            &mut world,
            at(start, 300),
            Position {
                heading: 8.0,
                ..Position::default()
            },
        );
        world
            .correct_own(
                Position {
                    x: 1.0,
                    heading: 8.0,
                    ..Position::default()
                },
                at(start, 400),
            )
            .unwrap();
        assert_eq!(world.body.stop_pending(), Some(true));
        assert_eq!(world.body.travel_pending(), Some(false));
        assert_eq!(try_open(&mut features, &mut world, at(start, 500)), 1);
        opened(&mut features, &mut world, at(start, 550));
        world
            .container
            .check_action(
                &world,
                at(start, 600),
                eq_network_game::reach::TITANIUM.objects,
            )
            .unwrap();
    }
}

#[test]
fn translation_and_its_unsent_stop_keep_new_station_requests_blocked() {
    for ordinary in [false, true] {
        let (mut features, mut world, start) = fixture(ordinary);
        let walking = Position {
            x: 0.5,
            ..Position::default()
        };
        step(&mut world, at(start, 300), walking);
        assert_eq!(world.body.travel_pending(), Some(true));
        assert_eq!(try_open(&mut features, &mut world, at(start, 310)), 0);
        step(&mut world, at(start, 400), walking);
        assert_eq!(
            world.body.travel_pending(),
            Some(true),
            "accepted paced stop is not sent"
        );
        assert_eq!(try_open(&mut features, &mut world, at(start, 410)), 0);
        assert!(world
            .body
            .motion_mut()
            .unwrap()
            .tick_sample(at(start, 2000), |_| anyhow::bail!(
                "synthetic stop send failure"
            ))
            .is_err());
        assert_eq!(world.body.travel_pending(), Some(true));
        assert_eq!(try_open(&mut features, &mut world, at(start, 2010)), 0);
        assert!(world
            .body
            .motion_mut()
            .unwrap()
            .tick_sample(at(start, 2020), |_| Ok(()))
            .unwrap());
        assert_eq!(world.body.travel_pending(), Some(false));
        assert_eq!(try_open(&mut features, &mut world, at(start, 2030)), 1);
    }
}

#[test]
fn a_correction_during_translation_preserves_the_pending_transport_stop() {
    let (mut features, mut world, start) = fixture(true);
    step(
        &mut world,
        at(start, 300),
        Position {
            x: 0.5,
            ..Position::default()
        },
    );
    world
        .correct_own(
            Position {
                x: 1.0,
                ..Position::default()
            },
            at(start, 400),
        )
        .unwrap();
    assert_eq!(world.body.travel_pending(), Some(true));
    assert_eq!(try_open(&mut features, &mut world, at(start, 500)), 0);
    assert!(world
        .body
        .motion_mut()
        .unwrap()
        .tick_sample(at(start, 2000), |_| Ok(()))
        .unwrap());
    assert_eq!(world.body.travel_pending(), Some(false));
    assert_eq!(try_open(&mut features, &mut world, at(start, 2010)), 1);
}

#[test]
fn an_open_station_cannot_be_used_during_translation_or_its_unsent_stop() {
    let (mut features, mut world, start) = fixture(true);
    assert_eq!(try_open(&mut features, &mut world, at(start, 10)), 1);
    opened(&mut features, &mut world, at(start, 20));
    step(
        &mut world,
        at(start, 300),
        Position {
            x: 0.5,
            ..Position::default()
        },
    );
    assert!(world
        .container
        .check_action(
            &world,
            at(start, 310),
            eq_network_game::reach::TITANIUM.objects
        )
        .is_err());
    step(
        &mut world,
        at(start, 400),
        Position {
            x: 0.5,
            ..Position::default()
        },
    );
    assert!(world
        .container
        .check_action(
            &world,
            at(start, 410),
            eq_network_game::reach::TITANIUM.objects
        )
        .is_err());
    assert!(world
        .body
        .motion_mut()
        .unwrap()
        .tick_sample(at(start, 2000), |_| Ok(()))
        .unwrap());
    world
        .container
        .check_action(
            &world,
            at(start, 2010),
            eq_network_game::reach::TITANIUM.objects,
        )
        .unwrap();
}
