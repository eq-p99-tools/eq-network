//! One item that does not read costs its own slot, which stays taken, and
//! nothing beside it.
use super::tests::wire;
use super::*;
use crate::message::{Message, Part};
use crate::world::WorldEvent;
use crate::GameDialect;

const BAD: i32 = 24;

/// A Titanium item whose size is no number.
fn broken(record: &str) -> String {
    let start = record.find('"').unwrap() + 1;
    let mut fields: Vec<_> = record[start..].split('|').collect();
    fields[8] = "odd";
    format!("{}{}", &record[..start], fields.join("|"))
}

fn plain(slot: i32) -> String {
    wire(slot, 42, 0, false, 0, &[])
}

/// The inventory a full Titanium snapshot leaves.
fn admitted(records: &[String]) -> Inventory {
    let mut inventory = Inventory::default();
    inventory.apply(
        decode(0x5394, records.concat().as_bytes())
            .unwrap()
            .unwrap(),
    );
    inventory
}

fn actor() -> InventoryActor {
    InventoryActor {
        bank_access: true,
        dual_wield: None,
        deity: None,
        class: Some(1),
        race: 1,
        level: 60,
        trade_slots: 8,
        trade_no_drop: true,
        world_container: true,
    }
}

fn plan(inventory: &Inventory, from: i32, to: i32) -> anyhow::Result<InventoryUpdate> {
    inventory.plan_move(
        &InventoryMove {
            sequence: None,
            revision: inventory.revision(),
            from: InventorySlot(from),
            to: InventorySlot(to),
            quantity: MoveQuantity::Whole,
        },
        actor(),
    )
}

fn held(inventory: &Inventory, slot: i32) -> &InventoryItem {
    &inventory.items()[&InventorySlot(slot)]
}

#[test]
fn one_bad_item_leaves_the_rest_of_a_snapshot_current() {
    let whole = admitted(&[plain(23), plain(BAD), plain(25)]);
    let inventory = admitted(&[plain(23), broken(&plain(BAD)), plain(25)]);
    assert!(inventory.received() && !inventory.stale());
    for slot in [23, 25] {
        assert_eq!(held(&inventory, slot), held(&whole, slot));
        assert!(plan(&inventory, slot, 30).is_ok());
    }
    let bad = held(&inventory, BAD);
    assert!(bad.is_unreadable());
    assert_eq!(bad.details.id, 42);
    assert_eq!(bad.details.name, "Test item 42");
    // Its record still said what it weighs.
    let weight = |inventory: &Inventory| inventory.carried_weight_tenths(GameDialect::Titanium, 0);
    assert_eq!(weight(&inventory), weight(&whole));
    assert!(weight(&inventory).is_ok());
}

#[test]
fn an_item_whose_text_falls_apart_costs_only_its_slot() {
    let cut = "7|0|24|0|1|0|123|0|-1|0|0|\"0|no end\0".to_owned();
    let inventory = admitted(&[plain(23), cut, plain(25)]);
    assert!(!inventory.stale());
    assert_eq!(inventory.items().len(), 3);
    let unreadable = held(&inventory, BAD).rules.unreadable.as_ref().unwrap();
    assert_eq!(unreadable.reason, "unterminated item definition");
    // What it weighs is not known, so no load is given, light or heavy.
    assert_eq!(
        inventory.carried_weight_tenths(GameDialect::Titanium, 0),
        Err(WeightUnavailable::Inventory)
    );
    // One that names no slot could be anywhere.
    for slot in ["odd", "8000"] {
        let cut = format!("7|0|{slot}|0|1|0|123|0|-1|0|0|\"0|no end\0");
        assert!(decode(0x5394, (plain(23) + &cut).as_bytes()).is_err());
    }
}

#[test]
fn an_unreadable_item_is_never_an_empty_slot_and_can_do_nothing() {
    let inventory = admitted(&[broken(&plain(BAD)), plain(30)]);
    let refusal = inventory.usable(InventorySlot(BAD)).unwrap_err();
    assert_eq!(inventory.usable(InventorySlot(25)), Ok(None));
    // Neither onto it, by hand or by itself, nor off it.
    assert_eq!(plan(&inventory, 30, BAD).unwrap_err().to_string(), refusal);
    let packs: Vec<_> = (22..30)
        .filter(|slot| *slot != BAD)
        .map(plain)
        .chain([broken(&plain(BAD)), plain(30)])
        .collect();
    assert!(admitted(&packs).auto_store_destination(actor()).is_err());
    let inventory = admitted(&[broken(&plain(BAD))]);
    for to in [30, 25, 2000] {
        assert_eq!(plan(&inventory, BAD, to).unwrap_err().to_string(), refusal);
    }
    assert_eq!(
        inventory
            .check_item_cast(inventory.revision(), InventorySlot(BAD), 60, 1)
            .unwrap_err()
            .reason(),
        refusal
    );
    // From the cursor it goes to no slot, no trade and no fire.
    let inventory = admitted(&[broken(&plain(30))]);
    for to in [25, 3000, 4000] {
        assert_eq!(plan(&inventory, 30, to).unwrap_err().to_string(), refusal);
    }
    assert_eq!(
        inventory
            .plan_destroy(
                MoveRules::EqEmu,
                &InventoryDestroy {
                    revision: inventory.revision(),
                    item: held(&inventory, 30).clone(),
                }
            )
            .unwrap_err()
            .to_string(),
        refusal
    );
}

#[test]
fn an_unreadable_bag_keeps_what_it_holds_in_place() {
    let inside = |quote: bool| {
        let bag = wire(BAD, 500, 8, false, 0, &[(1, wire(0, 43, 0, false, 1, &[]))]);
        if quote {
            broken(&bag)
        } else {
            bag
        }
    };
    let child = InventorySlot(BAD).child(1).unwrap().0;
    let whole = admitted(&[inside(false), plain(30)]);
    let inventory = admitted(&[inside(true), plain(30)]);
    assert!(held(&inventory, BAD).is_unreadable());
    assert_eq!(held(&inventory, child), held(&whole, child));
    // How much of it is free is not known, so nothing goes in or out.
    assert!(plan(&whole, 30, child + 1).is_ok());
    assert!(plan(&inventory, 30, child + 1).is_err());
    assert!(plan(&admitted(&[inside(true)]), child, 30).is_err());
    // Its weight reduction is not known: its contents weigh in full.
    let weight = |inventory: &Inventory| {
        inventory
            .carried_weight_tenths(GameDialect::Titanium, 0)
            .unwrap()
    };
    assert!(weight(&inventory) > weight(&whole));
    // Contents with no slot of their own leave its weight unknown.
    let worn = wire(13, 500, 8, false, 0, &[(1, wire(0, 43, 0, false, 1, &[]))]);
    assert!(admitted(&[worn])
        .carried_weight_tenths(GameDialect::Titanium, 0)
        .is_err());
}

#[test]
fn a_worn_unreadable_item_leaves_the_worn_stats_open_and_no_move_does() {
    let inventory = admitted(&[broken(&plain(13)), plain(22)]);
    assert!(inventory.equipment_stats_uncertain());
    assert!(!inventory.equipment_history_uncertain());
    let carried = admitted(&[broken(&plain(BAD))]);
    assert!(!carried.equipment_stats_uncertain());
    // What the other hand may hold depends on it.
    let mut second = held(&admitted(&[plain(30)]), 30).clone();
    second.details.slots = 1 << 14;
    second.details.classes = u32::MAX;
    second.details.races = u32::MAX;
    second.rules.item_type = 8;
    let mut inventory = admitted(&[broken(&plain(13))]);
    inventory.apply(InventoryUpdate::Cursor(vec![second.clone()]));
    assert!(plan(&inventory, 30, 14).is_err());
    let mut free = admitted(&[]);
    free.apply(InventoryUpdate::Cursor(vec![second]));
    assert!(plan(&free, 30, 14).is_ok());
}

#[test]
fn the_next_word_on_a_slot_reads_again() {
    let mut item = 0x69_u32.to_le_bytes().to_vec();
    item.extend(plain(BAD).bytes());
    for update in [
        decode(0x3397, &item).unwrap().unwrap(),
        InventoryUpdate::Remove(InventorySlot(BAD)),
    ] {
        let mut inventory = admitted(&[broken(&plain(BAD)), plain(25)]);
        inventory.apply(update);
        assert!(inventory.usable(InventorySlot(BAD)).is_ok());
        assert!(!inventory.stale());
    }
}

#[test]
fn a_count_that_does_not_read_costs_one_slot() {
    let odd = |slot: i32| {
        let body: Vec<_> = [slot.to_le_bytes(), [0xff; 4], [0; 4]].concat();
        decode(0x4d81, &body).unwrap().unwrap()
    };
    let mut inventory = admitted(&[plain(23), plain(BAD)]);
    let weight = inventory.carried_weight_tenths(GameDialect::Titanium, 0);
    inventory.apply(odd(BAD));
    assert!(!inventory.stale());
    assert!(held(&inventory, BAD).is_unreadable());
    assert_eq!(held(&inventory, BAD).details.name, "Test item 42");
    assert!(plan(&inventory, 23, 30).is_ok());
    // Using some of it up cannot have made it heavier.
    assert_eq!(
        inventory.carried_weight_tenths(GameDialect::Titanium, 0),
        weight
    );
    // On the cursor more may wait behind the item it was about.
    let mut inventory = admitted(&[plain(23), plain(30)]);
    inventory.apply(odd(30));
    assert!(inventory.stale());
}

#[test]
fn spending_from_an_unreadable_item_does_not_empty_its_slot() {
    let consume = |opcode: u16| {
        let body: Vec<_> = [BAD.to_le_bytes(), [0xff; 4], [0xff; 4]].concat();
        decode(opcode, &body).unwrap().unwrap()
    };
    for update in [
        consume(0x4d81),
        consume(0x1c4a),
        InventoryUpdate::Used(InventorySlot(BAD)),
        InventoryUpdate::Unknown(InventorySlot(BAD)),
        InventoryUpdate::Deduct {
            slot: InventorySlot(BAD),
            quantity: 1,
        },
    ] {
        let mut inventory = admitted(&[broken(&plain(BAD)), plain(30)]);
        inventory.apply(update.clone());
        assert!(held(&inventory, BAD).is_unreadable(), "{update:?}");
        assert!(plan(&inventory, 30, BAD).is_err(), "{update:?}");
        assert!(!inventory.stale(), "{update:?}");
    }
}

#[test]
fn a_bag_with_an_unreadable_item_in_it_is_handed_to_nobody() {
    let bag = |inside: String| wire(30, 500, 8, false, 0, &[(1, inside)]);
    let child = wire(0, 43, 0, false, 1, &[]);
    // An NPC takes NO DROP items, a player does not; neither takes this.
    for trade_no_drop in [true, false] {
        let hand = |inventory: &Inventory| {
            inventory.plan_move(
                &InventoryMove {
                    sequence: None,
                    revision: inventory.revision(),
                    from: InventorySlot::CURSOR,
                    to: InventorySlot(3000),
                    quantity: MoveQuantity::Whole,
                },
                InventoryActor {
                    trade_no_drop,
                    ..actor()
                },
            )
        };
        let mut inventory = admitted(&[bag(child.clone())]);
        let inside = InventorySlot::CURSOR.child(1).unwrap();
        // The bag alone could be handed over.
        inventory
            .items
            .get_mut(&inside)
            .unwrap()
            .details
            .flags
            .clear();
        inventory
            .items
            .get_mut(&InventorySlot::CURSOR)
            .unwrap()
            .details
            .flags
            .clear();
        assert!(hand(&inventory).is_ok());
        inventory
            .items
            .insert(inside, InventoryItem::unreadable(inside, "odd"));
        assert_eq!(
            hand(&inventory).unwrap_err().to_string(),
            inventory.usable(inside).unwrap_err()
        );
    }
}

#[test]
fn a_delete_that_names_two_slots_leaves_the_inventory_unknown() {
    let body: Vec<_> = [23_i32.to_le_bytes(), 25_i32.to_le_bytes(), [0xff; 4]].concat();
    for opcode in [0x420f, 0x4d81, 0x1c4a] {
        assert_eq!(
            decode(opcode, &body).unwrap(),
            Some(InventoryUpdate::Invalidated)
        );
    }
}

#[test]
fn a_view_with_an_unreadable_item_is_still_refused() {
    assert!(titanium::parse(plain(0).as_bytes()).is_ok());
    assert!(titanium::parse(broken(&plain(0)).as_bytes()).is_err());
    let place = InventorySlot(3000);
    assert!(titanium::parse_at(plain(0).as_bytes(), place).is_ok());
    assert!(titanium::parse_at(broken(&plain(0)).as_bytes(), place).is_err());
}

#[test]
fn each_packet_tells_of_its_unreadable_items_once() {
    let bad: Vec<_> = (0..6).map(|index| broken(&plain(22 + index))).collect();
    let messages = crate::message::titanium(0x5394, (bad.concat() + &plain(28)).as_bytes());
    let [Message::Unreadable {
        part: Part::Item,
        error,
    }, Message::Event(WorldEvent::Inventory(InventoryUpdate::Snapshot(items)))] = &messages[..]
    else {
        panic!("{messages:?}");
    };
    assert_eq!(items.len(), 7);
    assert!(error.contains("slot 22 (item 42)"), "{error}");
    assert!(error.ends_with("and 2 more"), "{error}");
    let good = crate::message::titanium(0x5394, plain(28).as_bytes());
    assert!(matches!(good[..], [Message::Event(_)]));
}
