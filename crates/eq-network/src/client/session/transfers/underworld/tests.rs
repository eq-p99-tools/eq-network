use super::*;
use crate::client::{
    session::{
        feature::{testing, Feature},
        transfers::{Home, Transfers},
    },
    ClientConfig, InstalledZoneBoundaries, ServerProtocol,
};
use eq_network_game::{
    movement::MotionSession,
    stamp::Stamp,
    zoning::{ZoneLineDestination, ZoningCommand},
};
use std::{sync::Arc, time::Instant};

#[derive(Debug)]
struct Geometry;
impl InstalledZoneBoundaries for Geometry {
    fn entered(&self, _: &str, _: Position, _: Position) -> Option<ZoneLineDestination> {
        None
    }
    fn underworld_stand(&self, _: &eq_network_game::world::PlayerState, _: bool) -> Option<f32> {
        Some(3.)
    }
}

fn fixture(origin: Position, zone: u16, protocol: ServerProtocol) -> World {
    let mut config = ClientConfig::new("Example", "Example", "Example", "Tester");
    config.protocol = protocol;
    config.installed_zone_boundaries = Some(Arc::new(Geometry));
    let mut world = World::for_zone(5, &config);
    let now = Instant::now();
    *world.zone = (zone, 0);
    *world.admitted = Some(now);
    *world.underworld = Some(Header {
        lowest: -50.,
        safe: [22., 33., 44.],
        classic_reduced: false,
    });
    world.player.admit(testing::player(7));
    world
        .body
        .admit(MotionSession::new(5, 7, origin, now).unwrap());
    world
}

fn check_at(world: &mut World, transfers: &mut Transfers, visit: u64) -> testing::Outcome<Handled> {
    testing::run(|out| {
        let command = ClientCommand::Zoning(
            Stamp {
                session_id: visit,
                created: out.now,
            }
            .on(ZoningCommand::CheckUnderworld),
        );
        transfers.carry_out(&command, world, out)
    })
}

#[test]
fn underworld_reports_only_the_admitted_origin_then_places_without_a_server_reply() {
    let from = Position {
        x: 1.,
        y: -2.,
        z: -48.,
        heading: 128.,
    };
    for protocol in [ServerProtocol::Project1999, ServerProtocol::EqEmu] {
        let mut transfers = Transfers::new("Tester", Home::Offered);
        let mut world = fixture(from, 0x47, protocol);
        assert_eq!(check_at(&mut world, &mut transfers, 4).sent, []);
        let result = check_at(&mut world, &mut transfers, 5);
        result.result.unwrap();
        let [report] = result.sent.as_slice() else {
            panic!("one underworld report")
        };
        assert_eq!(report.opcode, 0x7186);
        assert_eq!(
            report.body,
            [7, 0, 0, 0, 0, 0, 128, 63, 0, 0, 0, 192, 0, 0, 64, 194]
        );
        let landing = Position {
            x: 22.,
            y: 33.,
            z: 44.,
            heading: 128.,
        };
        assert_eq!(world.body.position(), Some(landing));
        assert!(
            matches!(world.take_news().as_slice(), [Message::Event(WorldEvent::ZoningAnswer(Admitted {
            session_id: 5, event: ZoningAnswer::UnderworldReturn { spawn_id:7, from: before, landing: after }
        }))] if *before == from && *after == landing)
        );
        assert_eq!(check_at(&mut world, &mut transfers, 5).sent, []);
    }
}

#[test]
fn underworld_requires_an_active_visit_header_and_its_titanium_body_facts() {
    let from = Position {
        z: -100.,
        ..Position::default()
    };
    let mut transfers = Transfers::new("Tester", Home::Offered);
    let mut world = fixture(from, 1, ServerProtocol::Quarm);
    let absent = check_at(&mut world, &mut transfers, 5);
    assert!(absent.result.is_err());
    assert_eq!(absent.sent, []);
    let mut world = fixture(from, 1, ServerProtocol::Project1999);
    *world.admitted = None;
    let inactive = check_at(&mut world, &mut transfers, 5);
    assert!(inactive.result.is_err());
    assert_eq!(inactive.sent, []);
    *world.admitted = Some(Instant::now());
    *world.underworld = None;
    let no_header = check_at(&mut world, &mut transfers, 5);
    assert!(no_header.result.is_err());
    assert_eq!(no_header.sent, []);
    assert_eq!(world.body.position(), Some(from));
}

#[test]
fn underworld_threshold_is_strict_and_zone_47_uses_received_point_eleven() {
    let from = Position {
        z: -47.,
        ..Position::default()
    };
    let mut world = fixture(from, 0x47, ServerProtocol::EqEmu);
    let mut transfers = Transfers::new("Tester", Home::Offered);
    let equal = check_at(&mut world, &mut transfers, 5);
    assert!(equal.result.is_err());
    assert_eq!(equal.sent, []);
    world
        .correct_own(Position { z: -48., ..from }, Instant::now())
        .unwrap();
    let mut record = [0; 28];
    record[..4].copy_from_slice(&1u32.to_le_bytes());
    record[4..8].copy_from_slice(&11u32.to_le_bytes());
    record[24..26].copy_from_slice(&42u16.to_le_bytes());
    transfers.points = eq_network_game::zoning::ZonePoints::decode(&record).unwrap();
    let crossed = check_at(&mut world, &mut transfers, 5);
    crossed.result.unwrap();
    assert!(crossed
        .sent
        .iter()
        .any(|p| p.opcode == eq_network_game::zoning::CHANGE_OPCODE));
    assert!(crossed.sent.iter().all(|p| p.opcode != 0x7186));
    assert_eq!(
        world.lifecycle.pending().map(|offer| offer.zone_id),
        Some(42)
    );
}
