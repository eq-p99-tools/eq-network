use super::*;
use crate::{inventory::ItemPlacement, items::ItemDetails};
use std::cell::Cell;

#[test]
fn quarm_rejects_untrustworthy_stacks_gm_items_and_orphaned_bag_contents() {
    for (count, capacity, gm) in [
        (Some(0), 20, false),
        (Some(21), 20, false),
        (Some(5), 0, false),
        (None, 1, true),
    ] {
        let mut source = item(22, count, 0);
        source.rules.stack_size = capacity;
        source.rules.eqmac = Some(crate::inventory::EqMacItemRules {
            stack_flag: crate::inventory::EqMacStackFlag::Unstackable,
            gm_flag: if gm { -1 } else { 0 },
        });
        let state = state(vec![source]);
        assert!(state
            .plan_move_for(MoveRules::Quarm, &request(&state, 22, 30), actor())
            .is_err());
    }
    let state = state(vec![item(251, Some(3), 0)]);
    assert!(state
        .plan_move_for(MoveRules::Quarm, &request(&state, 251, 30), actor())
        .is_err());
}

#[test]
fn quarm_reuses_eqmac_placement_checks_for_bags_quivers_and_equipment() {
    for (mut source, destination) in [
        (item(30, None, 2), 13),
        (item(30, None, 0), 0),
        (item(30, None, 0), 11),
    ] {
        if destination == 11 {
            source.rules.item_type = 27;
            source.details.slots = 1 << 11;
        }
        let state = state(vec![source]);
        assert!(state
            .plan_move_for(MoveRules::Quarm, &request(&state, 30, destination), actor())
            .is_err());
    }
    let mut quiver = item(22, None, 2);
    quiver.rules.bag_type = 2;
    let state = state(vec![quiver, item(30, None, 0)]);
    assert!(state
        .plan_move_for(MoveRules::Quarm, &request(&state, 30, 251), actor())
        .is_err());
}

fn item(slot: i32, count: Option<u32>, bag: u8) -> InventoryItem {
    InventoryItem {
        activation: crate::inventory::ItemActivation::default(),
        scroll_spell: None,
        book: None,
        slot: InventorySlot(slot),
        stack_count: count,
        charges: 3,
        bag_slots: bag,
        augments: Default::default(),
        rules: ItemPlacement {
            stack_size: 20,
            size: 1,
            bag_size: 4,
            item_type: 8,
            ..Default::default()
        },
        details: ItemDetails {
            base_held_model: None,
            equipment: None,
            bonuses: None,
            id: 42,
            name: "Synthetic item".into(),
            lore: String::new(),
            weight_tenths: 1,
            slots: (1 << 13) | (1 << 14),
            classes: 1,
            races: 1,
            flags: Vec::new(),
            stats: Vec::new(),
            price: None,
            icon: None,
        },
    }
}
fn actor() -> InventoryActor {
    InventoryActor {
        bank_access: false,
        dual_wield: None,
        deity: None,
        class: Some(1),
        race: 1,
        level: 10,
        trade_slots: 0,
        trade_no_drop: false,
        world_container: false,
    }
}

#[test]
fn bank_moves_require_current_access_and_preserve_filled_bags() {
    let mut inventory = state(vec![item(2000, None, 2), item(2031, Some(7), 0)]);
    let action = request(&inventory, 2000, 30);
    let before = inventory.clone();
    let sent = Cell::new(false);
    assert!(inventory
        .submit_move(&action, actor(), |_| {
            sent.set(true);
            Ok(())
        })
        .is_err());
    assert!(!sent.get());
    assert_eq!(inventory, before);
    let banker = InventoryActor {
        bank_access: true,
        ..actor()
    };
    inventory
        .submit_move(&action, banker, |packet| {
            let body = &packet.body[..];
            assert_eq!(u32::from_le_bytes(body[..4].try_into().unwrap()), 2000);
            assert_eq!(u32::from_le_bytes(body[4..8].try_into().unwrap()), 30);
            Ok(())
        })
        .unwrap();
    assert_eq!(inventory.items[&InventorySlot(331)].stack_count, Some(7));
    assert!(!inventory.items.contains_key(&InventorySlot(2031)));
    // A queued deposit is denied if proximity has been lost before submission.
    let deposit = request(&inventory, 30, 2007);
    assert!(inventory.plan_move(&deposit, actor()).is_err());
    inventory.submit_move(&deposit, banker, |_| Ok(())).unwrap();
    assert_eq!(inventory.items[&InventorySlot(2101)].stack_count, Some(7));
    assert!(!inventory.items.contains_key(&InventorySlot(331)));
}

#[test]
fn bank_contents_obey_capacity_and_shared_bank_stays_unsupported() {
    let inventory = state(vec![
        item(30, Some(7), 0),
        item(2000, None, 2),
        item(2031, Some(18), 0),
    ]);
    let banker = InventoryActor {
        bank_access: true,
        ..actor()
    };
    let mut merge = request(&inventory, 30, 2031);
    merge.quantity = MoveQuantity::Count(NonZeroU32::new(2).unwrap());
    let update = inventory.plan_move(&merge, banker).unwrap();
    let mut merged = inventory.clone();
    merged.apply(update);
    assert_eq!(merged.items[&InventorySlot(2031)].stack_count, Some(20));
    assert_eq!(merged.items[&InventorySlot(30)].stack_count, Some(5));
    // A bank bag's places past its size take items too (`bag_places`).
    for to in [2041, 2111, 2008, 2500, 2531, -1] {
        assert!(inventory
            .plan_move(&request(&inventory, 30, to), banker)
            .is_err());
    }
    for to in [2032, 2033, 2040] {
        assert!(inventory
            .plan_move(&request(&inventory, 30, to), banker)
            .is_ok());
    }
    assert!(inventory
        .plan_move(&request(&inventory, 30, 2031), actor())
        .is_err());
}

#[test]
fn a_world_container_takes_from_the_cursor_and_gives_back_whole_while_open() {
    let open = InventoryActor {
        world_container: true,
        ..actor()
    };
    // A stack on the cursor, a bag in a pack slot and a stack already in the
    // container.
    let inventory = state(vec![
        item(30, Some(7), 0),
        item(22, None, 2),
        item(4001, Some(2), 0),
    ]);
    // Nothing goes in while no container is open.
    assert!(inventory
        .plan_move(&request(&inventory, 30, 4000), actor())
        .is_err());
    // In from the cursor only.
    assert!(inventory
        .plan_move(&request(&inventory, 30, 4000), open)
        .is_ok());
    assert!(inventory
        .plan_move(&request(&inventory, 22, 4000), open)
        .is_err());
    // Out whole, onto an empty cursor.
    assert!(inventory
        .plan_move(&request(&inventory, 4001, 30), open)
        .is_err());
    let emptied = state(vec![item(4001, Some(2), 0)]);
    assert!(emptied
        .plan_move(&request(&emptied, 4001, 30), open)
        .is_ok());
    assert!(emptied
        .plan_move(&request(&emptied, 4001, 22), open)
        .is_err());
    // A bag never goes in.
    let bag = state(vec![item(30, None, 2)]);
    assert!(bag.plan_move(&request(&bag, 30, 4000), open).is_err());
}

#[test]
fn mac_world_moves_are_only_those_quarm_accepts() {
    let open = InventoryActor {
        world_container: true,
        ..actor()
    };
    let mut other = item(30, None, 0);
    other.details.id = 43;
    for rules in [MoveRules::Takp, MoveRules::Quarm] {
        let plan = |inventory: &Inventory, from, to, actor| {
            inventory.plan_move_for(rules, &request(inventory, from, to), actor)
        };
        // In from the cursor, while the container is open.
        let inventory = state(vec![
            item(30, None, 0),
            item(22, None, 2),
            item(251, None, 0),
        ]);
        assert!(plan(&inventory, 30, 4000, actor()).is_err());
        assert!(plan(&inventory, 30, 4000, open).is_ok());
        for from in [22, 251] {
            assert!(plan(&inventory, from, 4000, open).is_err());
        }
        // A cursor item over another in a place swaps, as both servers'
        // `SwapItem` do: the container's item comes onto the cursor.
        let swapping = state(vec![other.clone(), item(4001, None, 0)]);
        let Ok(InventoryUpdate::Prediction(items)) = plan(&swapping, 30, 4001, open) else {
            panic!("a swap with the cursor is accepted");
        };
        let at = |slot| items.iter().find(|item| item.slot == InventorySlot(slot));
        assert_eq!(at(4001).map(|item| item.details.id), Some(43));
        assert_eq!(at(30).map(|item| item.details.id), Some(42));
        // The same stack on the cursor would be merged by the servers whole,
        // whatever count the move names: refused rather than predicted.
        let stacking = state(vec![item(30, Some(3), 0), item(4001, Some(2), 0)]);
        assert!(plan(&stacking, 30, 4001, open).is_err());
        let mut part = request(&stacking, 30, 4001);
        part.quantity = MoveQuantity::Count(NonZeroU32::new(1).unwrap());
        assert!(stacking.plan_move_for(rules, &part, open).is_err());
        let mut part = request(&inventory, 30, 4002);
        part.quantity = MoveQuantity::Count(NonZeroU32::new(1).unwrap());
        assert!(inventory.plan_move_for(rules, &part, open).is_err());
        // Out whole onto the empty cursor only: Quarm also takes an empty
        // carried slot, which the `EQMac` program's cursor moves never name.
        let held = state(vec![item(4001, None, 0), item(22, None, 2)]);
        assert!(plan(&held, 4001, 30, open).is_ok());
        assert!(plan(&held, 4001, 30, actor()).is_err());
        for to in [23, 252, 2000, 3000, 4002] {
            assert!(plan(&held, 4001, to, open).is_err());
        }
        assert!(plan(&swapping, 4001, 30, open).is_err());
    }
}

#[test]
fn a_lore_refused_pickup_leaves_the_item_in_the_container() {
    let open = InventoryActor {
        world_container: true,
        ..actor()
    };
    for count in [None, Some(3)] {
        let mut inventory = state(vec![item(4001, count, 0)]);
        let before = inventory.items[&InventorySlot(4001)].clone();
        let update = inventory
            .plan_move_for(MoveRules::Quarm, &request(&inventory, 4001, 30), open)
            .unwrap();
        inventory.apply(update);
        assert!(inventory.items.contains_key(&InventorySlot(30)));
        // The server's delete of the destination, with the duplicate-lore
        // line: the item is still in its place.
        inventory.apply(InventoryUpdate::Remove(InventorySlot(30)));
        assert_eq!(inventory.items.get(&InventorySlot(4001)), Some(&before));
        assert!(!inventory.items.contains_key(&InventorySlot(30)));
        assert!(!inventory.predicted() && !inventory.stale());
    }
    // A delete of an item that came from the player's own pack is only a
    // delete.
    let mut carried = state(vec![item(22, None, 0)]);
    let update = carried
        .plan_move_for(MoveRules::Quarm, &request(&carried, 22, 30), actor())
        .unwrap();
    carried.apply(update);
    carried.apply(InventoryUpdate::Remove(InventorySlot(30)));
    assert!(carried.items.is_empty());
}

#[test]
fn trade_slots_take_only_what_servers_accept_while_a_window_is_open() {
    let giving = InventoryActor {
        trade_slots: 4,
        trade_no_drop: true,
        ..actor()
    };
    // A stack on the cursor, a bag with something in it, and a stack already
    // handed over.
    let mut inventory = state(vec![
        item(30, Some(7), 0),
        item(22, None, 2),
        item(251, Some(3), 0),
        item(3001, Some(2), 0),
    ]);
    // Nothing goes into a trade slot without an open window, or past its
    // slots.
    assert!(inventory
        .plan_move(&request(&inventory, 30, 3000), actor())
        .is_err());
    assert!(inventory
        .plan_move(&request(&inventory, 30, 3004), giving)
        .is_err());
    // Only from the cursor: EQEmu disconnects anything else.
    assert!(inventory
        .plan_move(&request(&inventory, 251, 3000), giving)
        .is_err());
    // Whole into an empty slot, merged onto the same stack, and nothing else.
    assert!(inventory
        .plan_move(&request(&inventory, 30, 3001), giving)
        .is_err());
    let mut split = request(&inventory, 30, 3000);
    split.quantity = MoveQuantity::Count(NonZeroU32::new(2).unwrap());
    assert!(inventory.plan_move(&split, giving).is_err());
    let mut merge = request(&inventory, 30, 3001);
    merge.quantity = MoveQuantity::Count(NonZeroU32::new(7).unwrap());
    let mut merged = inventory.clone();
    merged.apply(merged.plan_move(&merge, giving).unwrap());
    assert_eq!(merged.items[&InventorySlot(3001)].stack_count, Some(9));
    // What is handed over stays there until the window closes.
    assert!(inventory
        .plan_move(&request(&inventory, 3001, 23), giving)
        .is_err());
    inventory
        .submit_move(&request(&inventory, 30, 3000), giving, |packet| {
            assert_eq!(packet.body[4..8], 3000u32.to_le_bytes());
            Ok(())
        })
        .unwrap();
    // A bag goes over with what it holds.
    inventory.apply(InventoryUpdate::Settled);
    inventory
        .submit_move(&request(&inventory, 22, 30), giving, |_| Ok(()))
        .unwrap();
    inventory
        .submit_move(&request(&inventory, 30, 3002), giving, |_| Ok(()))
        .unwrap();
    assert_eq!(
        inventory.items[&InventorySlot(3002).child(0).unwrap()].stack_count,
        Some(3)
    );
    assert_eq!(InventorySlot(3051).parent(), Some((InventorySlot(3002), 0)));
    // Closing the window empties every trade slot and resolves their
    // predictions; the rest of the inventory is untouched.
    inventory.apply(InventoryUpdate::TradeEmptied);
    assert!(!inventory.items.keys().any(|slot| slot.is_in_trade()));
    assert!(inventory
        .prediction_origins()
        .all(|(slot, _)| !slot.is_in_trade()));
}

#[test]
fn another_player_is_offered_no_no_drop_item_or_bag_holding_one() {
    let trading = InventoryActor {
        trade_slots: 8,
        trade_no_drop: false,
        ..actor()
    };
    let giving = InventoryActor {
        trade_no_drop: true,
        ..trading
    };
    let marks: [fn(&mut InventoryItem); 2] = [
        |item| item.details.flags = vec!["NO DROP".into()],
        // Attuned, or with a no-drop augment in it: no flag says so.
        |item| item.rules.no_drop = true,
    ];
    for mark in marks {
        let mut cursed = item(30, None, 0);
        mark(&mut cursed);
        let inventory = state(vec![cursed]);
        let offer = request(&inventory, 30, 3000);
        assert!(inventory.plan_move(&offer, trading).is_err());
        // An NPC takes it.
        assert!(inventory.plan_move(&offer, giving).is_ok());
        // A bag on the cursor holding one stays with the player.
        let mut held = item(331, None, 0);
        mark(&mut held);
        let inventory = state(vec![item(30, None, 2), held]);
        assert!(inventory
            .plan_move(&request(&inventory, 30, 3001), trading)
            .is_err());
    }
    let plain = state(vec![item(30, None, 2), item(331, None, 0)]);
    assert!(plain.plan_move(&request(&plain, 30, 3001), trading).is_ok());
}

#[test]
fn an_attuneable_item_is_no_drop_once_it_was_worn() {
    let serial = NonZeroU32::new(17);
    // Into an empty slot, and in place of what was worn there.
    for (attuneable, replaced) in [(true, false), (true, true), (false, false), (false, true)] {
        let mut new = item(30, None, 0);
        new.rules.attuneable = attuneable;
        new.rules.ground_drop_serial = serial;
        let mut inventory = state(vec![new]);
        if replaced {
            inventory.apply(InventoryUpdate::Set(vec![item(13, None, 0)]));
        }
        let rules = |inventory: &Inventory, slot: i32| {
            let rules = &inventory.items[&InventorySlot(slot)].rules;
            (rules.no_drop, rules.ground_drop_serial)
        };
        let mut go = |from, to| {
            let action = request(&inventory, from, to);
            inventory.submit_move(&action, actor(), |_| Ok(())).unwrap();
            rules(&inventory, to)
        };
        // Carrying it around changes nothing.
        assert_eq!(go(30, 22), (false, serial));
        assert_eq!(go(22, 30), (false, serial));
        let worn = (attuneable, serial.filter(|_| !attuneable));
        assert_eq!(go(30, 13), worn);
        if replaced {
            assert_eq!(go(30, 23), (false, None));
        }
        assert_eq!(go(13, 30), worn);
    }
}

#[test]
fn automatic_storage_fills_stacks_before_empty_slots_without_equipping() {
    let mut inventory = state(vec![item(30, Some(7), 0), item(22, Some(18), 0)]);
    assert_eq!(
        inventory.auto_store_destination(actor()).unwrap(),
        InventorySlot(22)
    );
    let mut action = request(&inventory, 30, 22);
    action.quantity = MoveQuantity::Count(NonZeroU32::new(2).unwrap());
    inventory.submit_move(&action, actor(), |_| Ok(())).unwrap();
    assert_eq!(
        inventory.auto_store_destination(actor()).unwrap(),
        InventorySlot(23)
    );
    inventory.apply(InventoryUpdate::Invalidated);
    assert!(inventory.auto_store_destination(actor()).is_err());
}

#[test]
fn automatic_storage_respects_bag_capacity_size_and_specialization() {
    let mut items: Vec<_> = (22..=29).map(|slot| item(slot, None, 1)).collect();
    for bag in &mut items {
        bag.rules.bag_type = 2;
    }
    items.push(item(30, None, 0));
    let mut inventory = state(items);
    assert!(inventory.auto_store_destination(actor()).is_err());
    let bag = inventory.items.get_mut(&InventorySlot(29)).unwrap();
    bag.rules.bag_type = 0;
    bag.rules.bag_size = 0;
    assert!(inventory.auto_store_destination(actor()).is_err());
    inventory
        .items
        .get_mut(&InventorySlot(29))
        .unwrap()
        .rules
        .bag_size = 4;
    assert_eq!(
        inventory.auto_store_destination(actor()).unwrap(),
        InventorySlot(321)
    );
    inventory
        .items
        .get_mut(&InventorySlot(30))
        .unwrap()
        .bag_slots = 1;
    assert!(inventory.auto_store_destination(actor()).is_err());
}

#[test]
fn merging_preserves_remainder_and_encodes_exact_quantity() {
    let mut inventory = state(vec![item(30, Some(7), 0), item(22, Some(18), 0)]);
    let mut action = request(&inventory, 30, 22);
    action.quantity = MoveQuantity::Count(NonZeroU32::new(2).unwrap());
    let before = inventory.clone();
    assert!(inventory
        .submit_move(&action, actor(), |_| anyhow::bail!(
            "synthetic send failure"
        ))
        .is_err());
    assert_eq!(inventory, before);
    inventory
        .submit_move(&action, actor(), |packet| {
            let body = &packet.body[..];
            assert_eq!(&body[8..], &2u32.to_le_bytes());
            Ok(())
        })
        .unwrap();
    assert_eq!(inventory.items[&InventorySlot(30)].stack_count, Some(5));
    assert_eq!(inventory.items[&InventorySlot(22)].stack_count, Some(20));
}

#[test]
fn merge_consumes_cursor_and_rejects_invalid_capacity_or_item() {
    let mut inventory = state(vec![item(30, Some(2), 0), item(22, Some(18), 0)]);
    let mut action = request(&inventory, 30, 22);
    action.quantity = MoveQuantity::Count(NonZeroU32::new(3).unwrap());
    assert!(inventory.plan_move(&action, actor()).is_err());
    action.quantity = MoveQuantity::Count(NonZeroU32::new(2).unwrap());
    for capacity in [0, 19] {
        inventory
            .items
            .get_mut(&InventorySlot(22))
            .unwrap()
            .rules
            .stack_size = capacity;
        assert!(inventory.plan_move(&action, actor()).is_err());
    }
    inventory
        .items
        .get_mut(&InventorySlot(22))
        .unwrap()
        .rules
        .stack_size = 20;
    inventory
        .items
        .get_mut(&InventorySlot(22))
        .unwrap()
        .details
        .id = 99;
    assert!(inventory.plan_move(&action, actor()).is_err());
    inventory
        .items
        .get_mut(&InventorySlot(22))
        .unwrap()
        .details
        .id = 42;
    inventory.submit_move(&action, actor(), |_| Ok(())).unwrap();
    assert!(!inventory.items.contains_key(&InventorySlot(30)));
    assert_eq!(inventory.items[&InventorySlot(22)].stack_count, Some(20));
}
fn state(items: Vec<InventoryItem>) -> Inventory {
    let mut state = Inventory::default();
    state.apply(InventoryUpdate::Snapshot(items));
    state
}
fn request(state: &Inventory, from: i32, to: i32) -> InventoryMove {
    InventoryMove {
        sequence: None,
        revision: state.revision(),
        from: InventorySlot(from),
        to: InventorySlot(to),
        quantity: MoveQuantity::Whole,
    }
}
#[test]
fn whole_bag_move_sends_zero_count_and_relocates_contents() {
    let mut state = state(vec![item(22, None, 8), item(251, Some(7), 0)]);
    let request = request(&state, 22, 23);
    let update = state
        .submit_move(&request, actor(), |packet| {
            let body = &packet.body[..];
            assert_eq!(*body, [22, 0, 0, 0, 23, 0, 0, 0, 0, 0, 0, 0]);
            Ok(())
        })
        .unwrap();
    assert!(matches!(update, InventoryUpdate::Prediction(_)));
    assert!(!state.items.contains_key(&InventorySlot(22)));
    assert!(!state.items.contains_key(&InventorySlot(251)));
    assert_eq!(state.items[&InventorySlot(261)].stack_count, Some(7));
    assert!(state.predicted());
}

#[test]
fn cursor_swap_preserves_both_items_and_bag_children() {
    let mut inventory = state(vec![
        item(30, None, 2),
        item(331, Some(3), 0),
        item(22, None, 2),
        item(251, Some(7), 0),
    ]);
    let action = request(&inventory, 30, 22);
    inventory
        .submit_move(&action, actor(), |packet| {
            let body = &packet.body[..];
            assert_eq!(&body[8..], &[0; 4]);
            Ok(())
        })
        .unwrap();
    assert_eq!(inventory.items[&InventorySlot(251)].stack_count, Some(3));
    assert_eq!(inventory.items[&InventorySlot(331)].stack_count, Some(7));
    assert_eq!(inventory.items.len(), 4);
}

#[test]
fn cursor_swap_checks_eligibility_and_keeps_state_on_send_failure() {
    let mut inventory = state(vec![item(30, None, 0), item(13, None, 0)]);
    let action = request(&inventory, 30, 13);
    let original = inventory.clone();
    assert!(inventory
        .submit_move(&action, actor(), |_| anyhow::bail!("send failed"))
        .is_err());
    assert_eq!(inventory, original);
    let stacks = state(vec![item(30, Some(3), 0), item(22, Some(7), 0)]);
    assert!(stacks
        .plan_move(&request(&stacks, 30, 22), actor())
        .is_err());
}
#[test]
fn split_preserves_remaining_stack_and_server_correction_overrides_prediction() {
    let mut state = state(vec![item(22, Some(7), 0)]);
    let mut request = request(&state, 22, 23);
    request.quantity = MoveQuantity::Count(NonZeroU32::new(1).unwrap());
    state
        .submit_move(&request, actor(), |packet| {
            let body = &packet.body[..];
            assert_eq!(*body, [22, 0, 0, 0, 23, 0, 0, 0, 1, 0, 0, 0]);
            Ok(())
        })
        .unwrap();
    assert_eq!(state.items[&InventorySlot(22)].stack_count, Some(6));
    assert_eq!(state.items[&InventorySlot(23)].stack_count, Some(1));
    state.apply(InventoryUpdate::Set(vec![item(22, Some(7), 0)]));
    state.apply(InventoryUpdate::Remove(InventorySlot(23)));
    assert_eq!(state.items[&InventorySlot(22)].stack_count, Some(7));
    assert!(state.plan_move(&request, actor()).is_err());
}
#[test]
fn old_revisions_and_failed_sends_never_mutate_or_retry() {
    let mut state = state(vec![item(22, None, 0)]);
    let original = state.clone();
    let request = request(&state, 22, 23);
    let sends = Cell::new(0);
    assert!(state
        .submit_move(&request, actor(), |_| {
            sends.set(sends.get() + 1);
            anyhow::bail!("synthetic send failure")
        })
        .is_err());
    assert_eq!(state, original);
    assert_eq!(sends.get(), 1);
    // A request for an older revision is never sent.
    let bad = InventoryMove {
        revision: request.revision + 1,
        ..request.clone()
    };
    assert!(state
        .submit_move(&bad, actor(), |_| panic!("invalid request sent"))
        .is_err());
    assert_eq!(state, original);
    state.apply(InventoryUpdate::Invalidated);
    assert!(state.plan_move(&request, actor()).is_err());
}
#[test]
fn placement_rejects_occupied_special_nested_oversized_and_out_of_capacity_slots() {
    let state = state(vec![
        item(22, None, 2),
        item(23, None, 0),
        item(24, None, 8),
    ]);
    for (from, to) in [
        (23, 22),
        (23, 2000),
        (23, 3000),
        (23, -1),
        (30, 25),
        (24, 251),
        (23, 330),
    ] {
        assert!(
            state
                .plan_move(&request(&state, from, to), actor())
                .is_err(),
            "{from} -> {to}"
        );
    }
    // The official client picks up an item onto empty cursor slot 30 first.
    assert!(state.plan_move(&request(&state, 23, 30), actor()).is_ok());
    let mut large = item(23, None, 0);
    large.rules.size = 5;
    let state = super::tests::state(vec![item(22, None, 8), large]);
    assert!(state.plan_move(&request(&state, 23, 251), actor()).is_err());
}
#[test]
fn titanium_moves_use_all_ten_places_of_a_bag_and_the_mac_rules_its_size() {
    // A two-place bag in general slot 22 owns places 251 to 260.
    let inventory = state(vec![
        item(22, None, 2),
        item(30, None, 0),
        item(260, None, 0),
    ]);
    let plan = |rules, from: i32, to: i32| {
        inventory.plan_move_for(rules, &request(&inventory, from, to), actor())
    };
    // Deposit into a place past the bag's size, and the last place.
    for to in [253, 259] {
        assert!(plan(MoveRules::EqEmu, 30, to).is_ok(), "{to}");
        for rules in [MoveRules::Takp, MoveRules::Quarm] {
            assert_eq!(
                plan(rules, 30, to).unwrap_err().to_string(),
                "Outside this bag's capacity"
            );
        }
    }
    // Pick up from one, and swap the cursor item with it.
    let empty = state(vec![item(22, None, 2), item(260, None, 0)]);
    let pickup = empty
        .plan_move_for(MoveRules::EqEmu, &request(&empty, 260, 30), actor())
        .unwrap();
    let mut picked = empty.clone();
    picked.apply(pickup);
    assert!(picked.items.contains_key(&InventorySlot(30)));
    assert!(!picked.items.contains_key(&InventorySlot(260)));
    assert!(plan(MoveRules::EqEmu, 30, 260).is_ok());
    assert!(plan(MoveRules::Takp, 260, 30).is_err());
    // Moving the bag carries what its extra places hold.
    let update = plan(MoveRules::EqEmu, 22, 23).unwrap();
    let mut moved = inventory.clone();
    moved.apply(update);
    assert!(moved.items.contains_key(&InventorySlot(270)));
    // A place belongs to a bag only: no tenth-place-plus-one, no non-bag.
    assert!(plan(MoveRules::EqEmu, 30, 261).is_err());
    let no_bag = state(vec![item(22, None, 0), item(30, None, 0)]);
    assert!(no_bag
        .plan_move_for(MoveRules::EqEmu, &request(&no_bag, 30, 251), actor())
        .is_err());
}

#[test]
fn equipment_checks_masks_handedness_and_allows_unequipping() {
    let mut sword = item(22, None, 0);
    sword.rules.item_type = 1;
    let mut state = state(vec![sword, item(14, None, 0)]);
    assert!(state.plan_move(&request(&state, 22, 13), actor()).is_err());
    state.apply(InventoryUpdate::Remove(InventorySlot(14)));
    assert!(state.plan_move(&request(&state, 22, 13), actor()).is_ok());
    assert!(state.plan_move(&request(&state, 22, 14), actor()).is_err());
    assert!(state.plan_move(&request(&state, 22, 2), actor()).is_err());
    for bad_actor in [
        InventoryActor {
            deity: None,
            class: None,
            ..actor()
        },
        InventoryActor {
            deity: None,
            class: Some(2),
            ..actor()
        },
        InventoryActor { race: 2, ..actor() },
    ] {
        assert!(state
            .plan_move(&request(&state, 22, 13), bad_actor)
            .is_err());
    }
    let mut restricted = item(13, None, 0);
    restricted.details.classes = 0;
    state.apply(InventoryUpdate::Set(vec![restricted]));
    assert!(state.plan_move(&request(&state, 13, 23), actor()).is_ok());
}
#[test]
fn deity_masks_admit_matching_followers_and_both_agnostic_identifiers() {
    for (mask, allowed) in [
        (1u32, vec![140, 396]),
        (2, vec![201]),
        (32768, vec![215]),
        (65536, vec![216]),
    ] {
        let mut restricted = item(30, None, 0);
        restricted.rules.deity_mask = mask;
        let inventory = state(vec![restricted]);
        for deity in [
            None,
            Some(0),
            Some(140),
            Some(201),
            Some(202),
            Some(215),
            Some(216),
            Some(396),
            Some(999),
        ] {
            let actor = InventoryActor { deity, ..actor() };
            assert_eq!(
                inventory
                    .plan_move(&request(&inventory, 30, 13), actor)
                    .is_ok(),
                deity.is_some_and(|id| allowed.contains(&id))
            );
            // Restrictions affect wearing an item, not storing it in an ordinary carried slot.
            assert!(inventory
                .plan_move(&request(&inventory, 30, 22), actor)
                .is_ok());
        }
    }
    let unrestricted = state(vec![item(30, None, 0)]);
    assert!(unrestricted
        .plan_move(&request(&unrestricted, 30, 13), actor())
        .is_ok());
}

#[test]
fn offhand_weapons_require_trained_skill_and_preserve_two_handed_exclusion() {
    for rules in [MoveRules::EqEmu, MoveRules::Takp, MoveRules::Quarm] {
        for item_type in [0, 2, 3, 45] {
            let mut weapon = item(30, None, 0);
            weapon.rules.item_type = item_type;
            let mut inventory = state(vec![weapon]);
            let action = request(&inventory, 30, 14);
            for (skill, eqmac_allowed, titanium_allowed) in [
                (None, false, false),
                (Some(0), false, false),
                (Some(1), true, true),
                (Some(252), true, true),
                (Some(253), false, true),
                (Some(254), false, true),
                (Some(255), false, true),
                (Some(300), false, true),
                (Some(65535), false, true),
            ] {
                assert_eq!(
                    inventory
                        .plan_move_for(
                            rules,
                            &action,
                            InventoryActor {
                                dual_wield: skill,
                                ..actor()
                            }
                        )
                        .is_ok(),
                    if rules == MoveRules::EqEmu {
                        titanium_allowed
                    } else {
                        eqmac_allowed
                    },
                    "{rules:?}, item type {item_type}, skill {skill:?}"
                );
            }
            let trained = InventoryActor {
                dual_wield: Some(1),
                ..actor()
            };
            assert!(inventory.plan_move_for(rules, &action, trained).is_ok());
            let mut primary = item(13, None, 0);
            primary.rules.item_type = 1;
            inventory.apply(InventoryUpdate::Set(vec![primary]));
            assert!(inventory
                .plan_move_for(rules, &request(&inventory, 30, 14), trained)
                .is_err());
        }
        let shield = state(vec![item(30, None, 0)]);
        assert!(shield
            .plan_move_for(rules, &request(&shield, 30, 14), actor())
            .is_ok());
    }
}

#[test]
fn invalid_stack_counts_are_rejected() {
    for count in [None, Some(2)] {
        let state = state(vec![item(22, count, 0)]);
        let mut request = request(&state, 22, 23);
        request.quantity = MoveQuantity::Count(NonZeroU32::new(3).unwrap());
        assert!(state.plan_move(&request, actor()).is_err());
    }
}

#[test]
fn takp_keeps_bags_arrows_and_instruments_out_of_slots_it_refuses() {
    let plan = |rules, state: &Inventory, from: i32, to: i32| {
        state.plan_move_for(rules, &request(state, from, to), actor())
    };
    // A bag that could be worn on the back: EQEmu takes it, TAKP never does.
    let mut bag = item(30, None, 4);
    bag.details.slots = 1 << 8;
    let worn_bag = state(vec![bag]);
    assert!(plan(MoveRules::EqEmu, &worn_bag, 30, 8).is_ok());
    assert!(plan(MoveRules::Takp, &worn_bag, 30, 8).is_err());
    // Arrows that could go in the range slot go only in the ammo slot.
    let mut arrows = item(30, None, 0);
    arrows.rules.item_type = 27;
    arrows.details.slots = (1 << 11) | (1 << 21);
    let quiver = state(vec![arrows]);
    assert!(plan(MoveRules::EqEmu, &quiver, 30, 11).is_ok());
    assert!(plan(MoveRules::Takp, &quiver, 30, 11).is_err());
    assert!(plan(MoveRules::Takp, &quiver, 30, 21).is_ok());
    // An instrument in the secondary hand keeps the primary empty...
    let mut lute = item(14, None, 0);
    lute.rules.item_type = 24;
    let playing = state(vec![lute.clone(), item(30, None, 0)]);
    assert!(plan(MoveRules::EqEmu, &playing, 30, 13).is_ok());
    assert!(plan(MoveRules::Takp, &playing, 30, 13).is_err());
    // ...and goes there only while the primary is empty.
    lute.slot = InventorySlot::CURSOR;
    let armed = state(vec![item(13, None, 0), lute.clone()]);
    assert!(plan(MoveRules::EqEmu, &armed, 30, 14).is_ok());
    assert!(plan(MoveRules::Takp, &armed, 30, 14).is_err());
    assert!(plan(MoveRules::Takp, &state(vec![lute]), 30, 14).is_ok());
    // TAKP has no charm slot.
    let mut charm = item(30, None, 0);
    charm.details.slots = 1;
    let charmed = state(vec![charm]);
    assert!(plan(MoveRules::EqEmu, &charmed, 30, 0).is_ok());
    assert!(plan(MoveRules::Takp, &charmed, 30, 0).is_err());
}

#[test]
fn on_takp_a_cursor_emptied_by_a_move_can_take_the_next_item_immediately() {
    let mut state = state(vec![item(22, None, 0), item(23, None, 0)]);
    for (from, to) in [(22, 30), (30, 24), (23, 30)] {
        let update = state
            .plan_move_for(MoveRules::Takp, &request(&state, from, to), actor())
            .unwrap();
        state.apply(update);
    }
    assert!(state.predicted());
    assert!(!state.stale());
    assert_eq!(state.unresolved_predictions(), 3);
}

#[test]
fn vah_shir_can_equip_what_names_their_race() {
    let mut cloak = item(30, None, 0);
    cloak.details.races = 1 << 13;
    let vah_shir = InventoryActor {
        race: 130,
        ..actor()
    };
    let state = state(vec![cloak]);
    assert!(state.plan_move(&request(&state, 30, 13), vah_shir).is_ok());
    assert!(state.plan_move(&request(&state, 30, 13), actor()).is_err());
}

#[test]
fn takps_item_packets_for_a_moved_bags_contents_confirm_the_move() {
    // A bag with two items, on the cursor, goes into the second pack slot.
    let mut bag = item(30, None, 4);
    bag.details.id = 50;
    let mut first = item(331, Some(3), 0);
    first.details.id = 51;
    let mut second = item(333, None, 0);
    second.details.id = 52;
    let mut state = state(vec![bag, first.clone(), second.clone()]);
    let update = state
        .plan_move_for(MoveRules::Takp, &request(&state, 30, 23), actor())
        .unwrap();
    state.apply(update);
    // TAKP accepts it and sends each item in the bag at its new place
    // (`Client::SwapItem`), which agrees with the prediction.
    for (mut contained, index) in [(first, 0), (second, 2)] {
        contained.slot = InventorySlot(23).child(index).unwrap();
        state.apply(InventoryUpdate::Set(vec![contained]));
    }
    assert!(!state.awaiting_correction());
    assert!(!state.stale());
    assert_eq!(state.items[&InventorySlot(261)].details.id, 51);
    assert_eq!(state.items[&InventorySlot(263)].details.id, 52);
    state.apply(InventoryUpdate::Settled);
    assert!(!state.predicted());
}

#[test]
fn autoinventory_equips_first_then_fills_general_slots_and_bags_in_order() {
    let whole = MoveQuantity::Whole;
    // An item the player can wear goes to the first worn slot it fits.
    let inventory = state(vec![item(30, None, 0)]);
    assert_eq!(
        inventory.auto_inventory_destination(actor()).unwrap(),
        (InventorySlot(13), whole)
    );
    // With both hands full it goes to the first empty general slot.
    let inventory = state(vec![
        item(30, None, 0),
        item(13, None, 0),
        item(14, None, 0),
    ]);
    assert_eq!(
        inventory.auto_inventory_destination(actor()).unwrap(),
        (InventorySlot(22), whole)
    );
    // A general stack takes it before a stack in a bag, and a stack in a bag
    // before an empty general slot.
    let stack = |slot, count| {
        let mut stack = item(slot, Some(count), 0);
        stack.details.slots = 0;
        stack
    };
    let in_bag = state(vec![stack(30, 5), item(22, None, 4), stack(251, 10)]);
    assert_eq!(
        in_bag.auto_inventory_destination(actor()).unwrap(),
        (
            InventorySlot(251),
            MoveQuantity::Count(NonZeroU32::new(5).unwrap())
        )
    );
    let both = state(vec![
        stack(30, 5),
        item(22, None, 4),
        stack(251, 10),
        stack(23, 10),
    ]);
    assert_eq!(
        both.auto_inventory_destination(actor()).unwrap(),
        (
            InventorySlot(23),
            MoveQuantity::Count(NonZeroU32::new(5).unwrap())
        )
    );
    // One move: what the stack has no room for stays on the cursor.
    let nearly = state(vec![stack(30, 5), stack(22, 18)]);
    assert_eq!(
        nearly.auto_inventory_destination(actor()).unwrap(),
        (
            InventorySlot(22),
            MoveQuantity::Count(NonZeroU32::new(2).unwrap())
        )
    );
    // An empty general slot comes before an empty bag slot.
    let plain = state(vec![stack(30, 5), item(22, None, 4)]);
    assert_eq!(
        plain.auto_inventory_destination(actor()).unwrap(),
        (InventorySlot(23), whole)
    );
    // Nothing fits.
    let mut full: Vec<_> = (22..=29).map(|slot| stack(slot, 20)).collect();
    full.push(stack(30, 5));
    assert!(state(full).auto_inventory_destination(actor()).is_err());
    assert!(state(Vec::new())
        .auto_inventory_destination(actor())
        .is_err());
}

#[test]
fn autoinventory_never_equips_what_the_worn_slot_refuses() {
    let general = (InventorySlot(22), MoveQuantity::Whole);
    // A two-hander with the secondary filled.
    let mut two_hander = item(30, None, 0);
    two_hander.rules.item_type = 1;
    two_hander.details.slots = 1 << 13;
    let inventory = state(vec![two_hander, item(14, None, 0)]);
    assert_eq!(
        inventory.auto_inventory_destination(actor()).unwrap(),
        general
    );
    // A secondary item under a two-hander.
    let mut primary = item(13, None, 0);
    primary.rules.item_type = 1;
    let mut off_hand = item(30, None, 0);
    off_hand.details.slots = 1 << 14;
    let inventory = state(vec![off_hand, primary]);
    assert_eq!(
        inventory.auto_inventory_destination(actor()).unwrap(),
        general
    );
    // A race, a class or a level the item refuses.
    for refuse in [
        |item: &mut InventoryItem| item.details.races = 2,
        |item: &mut InventoryItem| item.details.classes = 2,
        |item: &mut InventoryItem| {
            item.details.stats = vec![crate::items::ItemStat {
                label: "Required level".into(),
                value: 20,
            }];
        },
    ] {
        let mut wearable = item(30, None, 0);
        refuse(&mut wearable);
        let inventory = state(vec![wearable]);
        assert_eq!(
            inventory.auto_inventory_destination(actor()).unwrap(),
            general
        );
    }
    // A bag never goes into a bag.
    let mut bag = item(30, None, 4);
    bag.details.slots = 0;
    let mut items: Vec<_> = (22..=29).map(|slot| item(slot, None, 4)).collect();
    items.push(bag);
    assert!(state(items).auto_inventory_destination(actor()).is_err());
}

#[test]
fn autoinventory_stacks_ammunition_onto_the_worn_stack() {
    let ammo = |slot, count| {
        let mut ammo = item(slot, Some(count), 0);
        ammo.details.slots = 1 << 21;
        ammo
    };
    let inventory = state(vec![ammo(30, 5), ammo(21, 10)]);
    assert_eq!(
        inventory.auto_inventory_destination(actor()).unwrap(),
        (
            InventorySlot(21),
            MoveQuantity::Count(NonZeroU32::new(5).unwrap())
        )
    );
}
