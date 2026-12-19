use super::*;
use eq_network_game::food::{FoodAnswer, FoodCommand, Meal, Nourishment};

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
fn automatic_meals_search_each_bag_before_later_general_slots() {
    use eq_network_game::food::{consume, eqmac_consume};

    for protocol in PROTOCOLS {
        for choice in [AutoEat::Plain, AutoEat::Anything] {
            let mut items = bag_meals();
            for (slot, kind) in [(252, 15), (28, 14), (29, 15)] {
                let mut item = stack(slot, 2);
                item.rules.item_type = kind;
                items.push(item);
            }
            let (mut features, mut world) = setup(protocol, items);
            let pick = ClientCommand::Food(
                Stamp::now(world.session_id()).on(FoodCommand::AutoEat { auto_eat: choice }),
            );
            assert!(submit(protocol, &mut features, &mut world, &pick)
                .result
                .unwrap());
            let report = Message::Event(WorldEvent::Nourishment(Nourishment {
                food: 100,
                water: 100,
                fatigue: None,
            }));
            let wire = servers::server_type(protocol).wire();
            let outcome = testing::run_on(wire, |out| features.observe(&report, &mut world, out));
            outcome.result.unwrap();
            let packet = |slot, meal| match protocol {
                ServerProtocol::Quarm | ServerProtocol::Takp => {
                    eqmac_consume(InventorySlot(slot), meal, false).unwrap()
                }
                _ => consume(InventorySlot(slot), meal, false),
            };
            assert_eq!(
                outcome.sent,
                [packet(260, Meal::Food), packet(251, Meal::Drink)],
                "{protocol:?} {choice:?}"
            );
            for (slot, count) in [(251, 1), (252, 2), (260, 1), (28, 2), (29, 2)] {
                assert_eq!(
                    world.inventory.items()[&InventorySlot(slot)].stack_count,
                    Some(count)
                );
            }
        }
    }
}

#[test]
fn automatic_meals_stop_at_the_last_real_bag_cell() {
    use eq_network_game::food::{consume, Shortage};

    let protocol = ServerProtocol::Project1999;
    let wire = servers::server_type(protocol).wire();
    for slot in [254, 255, 260] {
        let mut bag = testing::item(22);
        bag.bag_slots = 4;
        let mut ration = stack(slot, 2);
        ration.rules.item_type = 14;
        let (mut features, mut world) = setup(protocol, vec![bag, ration]);
        let slot = InventorySlot(slot);
        assert_eq!(world.inventory.items()[&slot].stack_count, Some(2));
        let report = Message::Event(WorldEvent::Nourishment(Nourishment {
            food: 100,
            water: 6000,
            fatigue: None,
        }));
        let outcome = testing::run_on(wire, |out| features.observe(&report, &mut world, out));
        outcome.result.unwrap();
        if slot == InventorySlot(254) {
            assert_eq!(outcome.sent, [consume(slot, Meal::Food, false)]);
            assert_eq!(world.inventory.items()[&slot].stack_count, Some(1));
        } else {
            assert!(outcome.sent.is_empty(), "{slot:?} {:?}", outcome.sent);
            assert_eq!(world.inventory.items()[&slot].stack_count, Some(2));
            assert!(
                outcome.events.iter().any(|event| matches!(
                    event,
                    ClientEvent::World(WorldEvent::NothingToEat {
                        food: Some(Shortage::Nothing),
                        water: None
                    })
                )),
                "{slot:?} {:?}",
                outcome.events
            );
        }
    }
}
