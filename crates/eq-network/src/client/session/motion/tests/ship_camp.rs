//! A seated rider's ordinary carrier reports and immediate server logout.
use super::*;
use crate::client::session::{camp::Camp, ZoneExit};
use eq_network_game::{
    command,
    movement::{carrier_world, CarrierSample},
    world::{CampEnd, CampStatus, SpawnKind},
    zoning::LeaveCommand,
    GameDialect,
};

struct Ride {
    world: World,
    camp: Camp,
    stamp: Stamp,
    sample: CarrierSample,
    boat: Position,
    local: Position,
}

fn aboard() -> Ride {
    let start = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    world.player.admit(testing::player(7));
    let mut spawn = testing::spawn(399, SpawnKind::Npc);
    spawn.race = 72;
    spawn.position = Position::default();
    world.carriers.observe(
        &WorldEvent::Spawns(vec![spawn]),
        GameDialect::Titanium,
        start,
    );
    let first = world.carriers.latest(399).unwrap().sample();
    let local = Position {
        x: 16.,
        heading: 509.,
        ..Position::default()
    };
    let mut motion = MotionSession::new(5, 7, local, start).unwrap();
    let on = Stamp {
        session_id: 5,
        created: start + Duration::from_millis(100),
    };
    motion.allow_carrier(Some((first, Position::default())));
    let attached = on
        .on(MovementRequest::new(MovementMode::Forward, local).supported_by(Support::Spawn(first)));
    motion
        .send_move_sample(attached.as_ref(), on.created, |_| Ok(()))
        .unwrap();
    world.body.write(&OWNER).admit(motion);
    let boat = Position {
        x: 80.,
        y: 20.,
        z: 7.,
        heading: 16.,
    };
    let stamp = Stamp {
        session_id: 5,
        created: start + Duration::from_millis(200),
    };
    world.carriers.observe(
        &WorldEvent::Position {
            spawn_id: 399,
            position: boat,
            velocity: [0.; 3],
            forward: 0.,
            turn: 0.0,
        },
        GameDialect::Titanium,
        stamp.created,
    );
    let sample = world.carriers.latest(399).unwrap().sample();
    let mut camp = Camp::default();
    let open = testing::run(|out| {
        camp.handle(
            &ClientCommand::Leave(stamp.on(LeaveCommand::Camp)),
            &mut world,
            out,
        )
    });
    open.result.unwrap();
    assert_eq!(open.sent, [command::titanium_camp()]);
    Ride {
        world,
        camp,
        stamp,
        sample,
        boat,
        local,
    }
}

impl Ride {
    fn request(&self, local: Position) -> MovementRequest {
        MovementRequest::new(MovementMode::Forward, carrier_world(self.boat, local))
            .supported_by(Support::Spawn(self.sample))
    }

    fn immediate_logout(mut self, step: StepCommand, keeps_camp: bool) {
        let outcome = testing::run(|out| {
            self.camp.notice(
                &ClientCommand::Step(self.stamp.on(step)),
                &mut self.world,
                out,
            )?;
            self.camp.observe(&Message::LoggedOut, &mut self.world, out)
        });
        outcome.result.unwrap();
        if keeps_camp {
            assert_eq!(outcome.sent.len(), 0);
            assert!(matches!(
                outcome.events.as_slice(),
                [ClientEvent::World(WorldEvent::Camp(CampStatus::Camped))]
            ));
            assert!(matches!(self.world.exit(), Some(ZoneExit::CharacterSelect)));
        } else {
            assert!(outcome.events.iter().any(|event| matches!(
                event,
                ClientEvent::World(WorldEvent::Camp(CampStatus::Abandoned {
                    by: CampEnd::Moving
                }))
            )));
            assert!(self.world.exit().is_none());
        }
    }
}

#[test]
fn ship_camp_survives_passive_translation_and_yaw_until_gm_logout() {
    for ground in [false, true] {
        let ride = aboard();
        let request = ride.request(ride.local);
        let step = if ground {
            StepCommand::Ground {
                request,
                state: GroundState::new([0.; 2], false).unwrap(),
            }
        } else {
            StepCommand::Move(request)
        };
        ride.immediate_logout(step, true);
    }
}

#[test]
fn ship_camp_ends_for_the_riders_own_motion_or_unverified_support() {
    for offset in [
        Position {
            x: 1.,
            ..Position::default()
        },
        Position {
            heading: 1.,
            ..Position::default()
        },
        Position {
            z: 1.,
            ..Position::default()
        },
    ] {
        let ride = aboard();
        let local = Position {
            x: ride.local.x + offset.x,
            z: ride.local.z + offset.z,
            heading: ride.local.heading + offset.heading,
            ..ride.local
        };
        let request = ride.request(local);
        ride.immediate_logout(StepCommand::Move(request), false);
    }
    let ride = aboard();
    let request = ride.request(ride.local);
    ride.immediate_logout(
        StepCommand::Ground {
            request,
            state: GroundState::new([0.; 2], true).unwrap(),
        },
        false,
    );
    let ride = aboard();
    let mut request = ride.request(ride.local);
    let mut unknown = ride.sample;
    unknown.serial = u64::MAX;
    request.support = Some(Support::Spawn(unknown));
    ride.immediate_logout(StepCommand::Move(request), false);
    // Holding a fixed world pose while the deck moves changes the rider's place on it.
    let ride = aboard();
    let mut request = ride.request(ride.local);
    request.position = ride.world.body.position().unwrap();
    ride.immediate_logout(
        StepCommand::Ground {
            request,
            state: GroundState::new([0.; 2], false).unwrap(),
        },
        false,
    );
}
