use super::*;
use eq_network_game::food::{FoodAnswer, FoodCommand, Nourishment, Shortage};

const PROTOCOLS: [ServerProtocol; 4] = [
    ServerProtocol::Project1999,
    ServerProtocol::EqEmu,
    ServerProtocol::Quarm,
    ServerProtocol::Takp,
];

fn bag_meals() -> Vec<InventoryItem> {
    let mut bag = testing::item(22);
    bag.bag_slots = 10;
    let mut drink = stack(251, 2);
    drink.rules.item_type = 15;
    let mut ration = stack(260, 2);
    ration.rules.item_type = 14;
    vec![bag, drink, ration]
}

#[test]
fn manual_meals_refuse_both_ends_of_a_bag_without_submission_or_deduction() {
    for protocol in PROTOCOLS {
        let (mut features, mut world) = setup(protocol, bag_meals());
        let before = world.inventory.items().clone();
        let revision = world.inventory.revision();
        for slot in [251, 260] {
            let command = manual_consume(&world, slot);
            let outcome = submit(protocol, &mut features, &mut world, &command);
            assert!(outcome.result.unwrap());
            assert!(outcome.sent.is_empty(), "{protocol:?} {slot}");
            assert!(
                matches!(
                    outcome.events.as_slice(),
                    [ClientEvent::World(WorldEvent::FoodAnswer(Admitted {
                        session_id: 5,
                        event: FoodAnswer::Refused { .. },
                    }))]
                ),
                "{protocol:?} {slot} {:?}",
                outcome.events
            );
            assert_eq!(world.inventory.items(), &before);
            assert_eq!(world.inventory.revision(), revision);
        }
    }
}

#[test]
fn automatic_meals_ignore_bag_contents_for_both_choices_and_find_later_pack_slots() {
    for protocol in PROTOCOLS {
        for choice in [AutoEat::Plain, AutoEat::Anything] {
            let (mut features, mut world) = setup(protocol, bag_meals());
            let pick = ClientCommand::Food(
                Stamp::now(world.session_id()).on(FoodCommand::AutoEat { auto_eat: choice }),
            );
            assert!(submit(protocol, &mut features, &mut world, &pick)
                .result
                .unwrap());
            let before = world.inventory.items().clone();
            let revision = world.inventory.revision();
            let report = Message::Event(WorldEvent::Nourishment(Nourishment {
                food: 100,
                water: 100,
                fatigue: None,
            }));
            let wire = servers::server_type(protocol).wire();
            let outcome = testing::run_on(wire, |out| features.observe(&report, &mut world, out));
            outcome.result.unwrap();
            assert!(outcome.sent.is_empty(), "{protocol:?} {choice:?}");
            assert!(outcome.events.iter().any(|event| matches!(
                event,
                ClientEvent::World(WorldEvent::NothingToEat {
                    food: Some(Shortage::Nothing),
                    water: Some(Shortage::Nothing),
                })
            )));
            assert_eq!(world.inventory.items(), &before);
            assert_eq!(world.inventory.revision(), revision);
            let mut ration = stack(28, 2);
            ration.rules.item_type = 14;
            let mut water = stack(29, 2);
            water.rules.item_type = 15;
            observe(
                protocol,
                &mut features,
                &mut world,
                InventoryUpdate::Set(vec![ration, water]),
            );
            let outcome = testing::run_on(wire, |out| features.observe(&report, &mut world, out));
            outcome.result.unwrap();
            assert_eq!(outcome.sent.len(), 2, "{protocol:?} {choice:?}");
            for (slot, item) in &before {
                assert_eq!(world.inventory.items().get(slot), Some(item));
            }
            for slot in [28, 29] {
                assert_eq!(
                    world.inventory.items()[&InventorySlot(slot)].stack_count,
                    Some(1)
                );
            }
        }
    }
}
