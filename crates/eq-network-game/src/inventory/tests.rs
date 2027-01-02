use super::*;

#[test]
fn projected_cursor_eligibility_keeps_correction_drop_and_trade_fences() {
    let cursor = InventorySlot::CURSOR;
    let at = |slot, id| titanium::parse(wire(slot, id, 0, false, 0, &[]).as_bytes()).unwrap();
    let mut inventory = Inventory::default();
    inventory.apply(InventoryUpdate::Snapshot(at(cursor.0, 42)));
    inventory.apply(InventoryUpdate::Prediction(at(22, 42)));
    inventory.apply(InventoryUpdate::Settled);
    assert!(inventory.projected_cursor_empty());
    assert!(!inventory.custody_known(cursor));
    assert!(!inventory.custody_known(InventorySlot(22)));

    inventory.apply(InventoryUpdate::Set(at(24, 44)));
    assert!(inventory.projected_cursor_empty());
    // The move had its time to be refused: this is what came of the slot since.
    inventory.apply(InventoryUpdate::Set(at(22, 43)));
    assert!(inventory.projected_cursor_empty());
    inventory.apply(InventoryUpdate::Cursor(at(cursor.0, 45)));
    assert!(!inventory.custody_known(cursor));
    assert!(!inventory.projected_cursor_empty());
    inventory.apply(InventoryUpdate::Snapshot(at(cursor.0, 46)));
    assert!(inventory.custody_known(cursor));

    let mut drop = inventory.clone();
    let mut item = drop.items()[&cursor].clone();
    item.rules.ground_drop_serial = Some(NonZeroU32::MIN);
    drop.apply(InventoryUpdate::Set(vec![item.clone()]));
    drop.apply(InventoryUpdate::GroundDropProjected(
        InventoryDropProjection {
            revision: drop.revision(),
            item: Box::new(item),
        },
    ));
    drop.apply(InventoryUpdate::Settled);
    assert!(drop.projected_cursor_empty());

    // A destroy fences the cursor until the refusal window passes; `EQEmu`
    // accepts one in silence.
    let mut destroy = inventory.clone();
    destroy.apply(InventoryUpdate::DestroyCursor);
    assert!(!destroy.projected_cursor_empty());
    destroy.apply(InventoryUpdate::Settled);
    assert!(destroy.projected_cursor_empty());

    inventory.apply(InventoryUpdate::Prediction(at(3000, 46)));
    inventory.apply(InventoryUpdate::Settled);
    assert!(!inventory.projected_cursor_empty());
    let mut kept = inventory.clone();
    inventory.apply(InventoryUpdate::Snapshot(Vec::new()));
    assert!(inventory.projected_cursor_empty());
    assert!(inventory.custody_known(cursor));

    // The window closed and its refusal window passed without a return:
    // the receiver kept the item, so nothing more comes back to the cursor.
    kept.apply(InventoryUpdate::TradeEmptied);
    assert!(!kept.projected_cursor_empty());
    assert!(kept.has_settleable_moves());
    kept.apply(InventoryUpdate::Settled);
    assert!(kept.projected_cursor_empty());
    assert!(!kept.has_settleable_moves());
}

/// An item put in a pack slot from the cursor, and what the server may then
/// say of that slot: it used the item up, or changed it.
#[test]
fn only_a_record_inside_the_refusal_window_doubts_a_move_from_the_cursor() {
    let cursor = InventorySlot::CURSOR;
    let at = |slot: InventorySlot, id| {
        titanium::parse(wire(slot.0, id, 0, false, 0, &[]).as_bytes()).unwrap()
    };
    let pack = InventorySlot(25);
    for record in [
        InventoryUpdate::Remove(pack),
        InventoryUpdate::Set(at(pack, 43)),
    ] {
        let mut placed = Inventory::default();
        placed.apply(InventoryUpdate::Snapshot(at(cursor, 42)));
        placed.apply(InventoryUpdate::Prediction(at(pack, 42)));

        let mut settled = placed.clone();
        settled.apply(InventoryUpdate::Settled);
        assert!(!settled.custody_known(pack));
        settled.apply(record.clone());
        assert!(settled.projected_cursor_empty(), "{record:?}");
        assert!(!settled.has_settleable_moves());

        // Inside the window the item may still be on the server's cursor.
        let mut doubted = placed.clone();
        doubted.apply(record.clone());
        assert!(!doubted.projected_cursor_known(), "{record:?}");
        let mut told = doubted.clone();
        told.apply(InventoryUpdate::Set(at(cursor, 42)));
        assert!(told.projected_cursor_known());
        doubted.apply(InventoryUpdate::Settled);
        assert!(doubted.projected_cursor_empty());

        // `EQEmu` refuses it with the cursor's slot first, then the pack's
        // (`SwapItemResync`), so nothing follows to end the doubt.
        let mut refused = placed;
        refused.apply(InventoryUpdate::Set(at(cursor, 42)));
        refused.apply(record);
        assert!(!refused.projected_cursor_known());
        assert!(!refused.predicted());
        assert!(refused.has_settleable_moves());
        refused.apply(InventoryUpdate::Settled);
        assert!(refused.projected_cursor_known());
        assert_eq!(refused.items()[&cursor].details.id, 42);
        assert!(!refused.has_settleable_moves());
    }
}

#[test]
fn a_closed_give_bounds_later_pickups_and_settles() {
    use crate::GameDialect::Titanium;

    let cursor = InventorySlot::CURSOR;
    let at = |slot: InventorySlot, serial: u32| {
        let mut item = titanium::parse(wire(slot.0, 42, 0, false, 0, &[]).as_bytes())
            .unwrap()
            .remove(0);
        item.rules.ground_drop_serial = NonZeroU32::new(serial);
        item.details.weight_tenths = 50;
        item
    };
    let mut inventory = Inventory::default();
    inventory.apply(InventoryUpdate::Snapshot(vec![
        at(cursor, 1),
        at(InventorySlot(23), 2),
        at(InventorySlot(24), 3),
    ]));
    inventory.apply(InventoryUpdate::Prediction(vec![
        at(InventorySlot(3000), 1),
        at(InventorySlot(23), 2),
        at(InventorySlot(24), 3),
    ]));
    inventory.apply(InventoryUpdate::Settled);
    inventory.apply(InventoryUpdate::TradeEmptied);

    // A pickup after the close keeps the given item as an upper bound.
    let mut single = inventory.clone();
    single.apply(InventoryUpdate::Prediction(vec![
        at(cursor, 2),
        at(InventorySlot(24), 3),
    ]));
    assert_eq!(single.carried_weight_tenths(Titanium, 0), Ok(150));
    assert!(single.carried_weight_is_conservative());
    assert!(single.has_settleable_moves());
    single.apply(InventoryUpdate::Settled);
    assert_eq!(single.carried_weight_tenths(Titanium, 0), Ok(100));
    assert!(!single.carried_weight_is_conservative());
    assert!(!single.has_settleable_moves());

    // A second item offered while the window is open makes the return
    // unknown until the window closes and settles.
    let mut multiple = Inventory::default();
    multiple.apply(InventoryUpdate::Snapshot(vec![
        at(cursor, 1),
        at(InventorySlot(23), 2),
        at(InventorySlot(24), 3),
    ]));
    multiple.apply(InventoryUpdate::Prediction(vec![
        at(InventorySlot(3000), 1),
        at(InventorySlot(23), 2),
        at(InventorySlot(24), 3),
    ]));
    multiple.apply(InventoryUpdate::Prediction(vec![
        at(cursor, 2),
        at(InventorySlot(3000), 1),
        at(InventorySlot(24), 3),
    ]));
    multiple.apply(InventoryUpdate::Prediction(vec![
        at(InventorySlot(3000), 1),
        at(InventorySlot(3001), 2),
        at(InventorySlot(24), 3),
    ]));
    multiple.apply(InventoryUpdate::Settled);
    assert_eq!(
        multiple.carried_weight_tenths(Titanium, 0),
        Err(WeightUnavailable::Prediction)
    );
    assert!(!multiple.has_settleable_moves());
    multiple.apply(InventoryUpdate::TradeEmptied);
    assert!(multiple.has_settleable_moves());
    multiple.apply(InventoryUpdate::Settled);
    assert_eq!(multiple.carried_weight_tenths(Titanium, 0), Ok(50));
    assert!(multiple.projected_cursor_empty());
}

#[test]
fn a_received_same_instance_in_carried_inventory_resolves_cursor_trade_custody() {
    use crate::GameDialect::Titanium;

    let cursor = InventorySlot::CURSOR;
    let at = |slot: InventorySlot| {
        let mut item = titanium::parse(wire(slot.0, 42, 0, false, 0, &[]).as_bytes())
            .unwrap()
            .remove(0);
        item.rules.ground_drop_serial = Some(NonZeroU32::MIN);
        item.details.weight_tenths = 50;
        item
    };
    for received_before_close in [false, true] {
        let mut inventory = Inventory::default();
        inventory.apply(InventoryUpdate::Snapshot(vec![at(cursor)]));
        inventory.apply(InventoryUpdate::Prediction(vec![at(InventorySlot(3000))]));
        inventory.apply(InventoryUpdate::Settled);
        if !received_before_close {
            inventory.apply(InventoryUpdate::TradeEmptied);
        }
        assert!(!inventory.projected_cursor_empty());
        assert!(!inventory.custody_known(cursor));
        assert_eq!(inventory.carried_weight_tenths(Titanium, 0), Ok(50));
        assert!(inventory.carried_weight_is_conservative());

        let mut other = at(InventorySlot(24));
        other.rules.ground_drop_serial = NonZeroU32::new(2);
        inventory.apply(InventoryUpdate::Set(vec![other]));
        assert!(!inventory.projected_cursor_empty());
        let mut queued = inventory.clone();
        queued.apply(InventoryUpdate::Cursor(vec![at(cursor)]));
        assert!(!queued.custody_known(cursor));

        let returned = InventorySlot(23);
        inventory.apply(InventoryUpdate::Set(vec![at(returned)]));
        if received_before_close {
            inventory.apply(InventoryUpdate::TradeEmptied);
        }
        assert!(inventory.projected_cursor_empty());
        assert!(inventory.custody_known(cursor));
        assert!(inventory.custody_known(returned));
        assert_eq!(inventory.carried_weight_tenths(Titanium, 0), Ok(100));
        assert!(!inventory.carried_weight_is_conservative());
    }
}

#[test]
fn a_late_exact_bandage_deletion_resolves_every_possible_stock_slot() {
    let worn = InventorySlot(14);
    let carried = InventorySlot(24);
    let bandages = [worn, carried].map(|slot| {
        let mut item = titanium::parse(wire(slot.0, 42, 0, false, 0, &[]).as_bytes())
            .unwrap()
            .remove(0);
        item.rules.item_type = crate::bind_wound::BANDAGE;
        item.stack_count = Some(2);
        item
    });
    let mut inventory = Inventory::default();
    inventory.apply(InventoryUpdate::Snapshot(bandages.to_vec()));
    inventory.apply(InventoryUpdate::BandageStockUncertain(vec![worn, carried]));
    assert!(!inventory.custody_known(worn));
    assert!(!inventory.custody_known(carried));

    inventory.apply(InventoryUpdate::Consume {
        slot: worn,
        charge: false,
    });
    assert!(inventory.custody_known(worn));
    assert!(inventory.custody_known(carried));
    assert_eq!(inventory.items()[&worn].stack_count, Some(1));
    assert_eq!(inventory.items()[&carried].stack_count, Some(2));
}

fn held_wire(slot: i32, id: u32, id_file: &str, charges: &str) -> String {
    let fixture = wire(slot, id, 0, false, 0, &[]);
    let (header, rest) = fixture.split_once('"').unwrap();
    let (definition, tail) = rest.split_once('"').unwrap();
    let mut header: Vec<_> = header.split('|').collect();
    header[8] = charges;
    let mut fields: Vec<_> = definition.split('|').collect();
    fields[3] = id_file;
    fields[9] = "8192"; // Primary slot mask.
    fields[52] = "1"; // Warrior.
    fields[53] = "1"; // Human.
    format!("{}\"{}\"{tail}", header.join("|"), fields.join("|"))
}

#[test]
fn titanium_inventory_keeps_only_checked_base_held_models() {
    for (id_file, expected) in [
        ("IT0037", Some(37)),
        ("it205", Some(205)),
        ("", None),
        ("0", None),
        ("IT0", None),
        ("IT", None),
        ("IT+5", None),
        ("IT65536", None),
        ("OBJ7", None),
        ("İT7", None),
    ] {
        let packet = held_wire(13, 42, id_file, "-1");
        let Some(InventoryUpdate::Snapshot(items)) = decode(0x5394, packet.as_bytes()).unwrap()
        else {
            panic!("expected an inventory snapshot");
        };
        assert_eq!(items[0].slot, InventorySlot(13));
        assert_eq!(items[0].details.id, 42);
        assert_eq!(
            items[0]
                .details
                .base_held_model
                .map(std::num::NonZeroU16::get),
            expected,
            "{id_file}"
        );
    }
}

#[test]
fn titanium_held_model_omission_confirms_only_its_slot_without_a_correction() {
    let primary = InventorySlot(13);
    let cursor = InventorySlot::CURSOR;
    let snapshot = [
        held_wire(primary.0, 41, "IT0007", "-1"),
        held_wire(cursor.0, 42, "IT0014", "-1"),
    ]
    .concat();
    let mut state = Inventory::default();
    state.apply(decode(0x5394, snapshot.as_bytes()).unwrap().unwrap());
    let request = InventoryMove {
        revision: state.revision(),
        sequence: None,
        from: cursor,
        to: primary,
        quantity: MoveQuantity::Whole,
    };
    let actor = InventoryActor {
        bank_access: false,
        class: Some(1),
        deity: None,
        dual_wield: None,
        race: 1,
        level: 1,
        trade_slots: 0,
        trade_no_drop: false,
        world_container: false,
    };
    state.submit_move(&request, actor, |_| Ok(())).unwrap();
    let origins = |state: &Inventory| {
        state
            .prediction_origins()
            .map(|(slot, _)| slot)
            .collect::<Vec<_>>()
    };
    assert_eq!(origins(&state), [primary, cursor]);
    assert!(state.items()[&primary].details.base_held_model.is_some());

    for (id, charges, correcting) in [(42, "-1", false), (41, "-1", true), (42, "2", true)] {
        let mut packet = 0x69_u32.to_le_bytes().to_vec();
        packet.extend(held_wire(primary.0, id, "", charges).bytes());
        let mut received = state.clone();
        received.apply(decode(0x3397, &packet).unwrap().unwrap());
        let hand = &received.items()[&primary];
        assert!(hand.details.base_held_model.is_none());
        assert_ne!(hand, &state.items()[&primary]);
        assert_eq!(origins(&received), [cursor]);
        assert_eq!(received.awaiting_correction(), correcting);
        assert_eq!(received.stale(), correcting);
    }
}

#[test]
fn zero_quantity_removal_clears_cursor_but_does_not_confirm_other_predictions() {
    let mut state = Inventory::default();
    state.apply(
        decode(0x5394, wire(22, 42, 0, false, 0, &[]).as_bytes())
            .unwrap()
            .unwrap(),
    );
    let mut scroll = state.items[&InventorySlot(22)].clone();
    // The item's picture comes with its definition.
    assert_eq!(scroll.details.icon, Some(500));
    scroll.slot = InventorySlot(30);
    state.apply(InventoryUpdate::Prediction(vec![scroll]));
    let mutation = |opcode, count: u32| {
        let body = [30u32, u32::MAX, count]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        decode(opcode, &body).unwrap().unwrap()
    };
    state.apply(mutation(0x420f, 0));
    assert!(!state.items.contains_key(&InventorySlot(30)));
    // Removal alone does not prove whether this was consumption or correction.
    // Keep the existing correction guard until the other end is authoritative.
    assert!(state.awaiting_correction());
    // The source move is still unconfirmed; cursor removal confirms only the cursor.
    assert_eq!(
        state
            .prediction_origins()
            .map(|(slot, _)| slot)
            .collect::<Vec<_>>(),
        vec![InventorySlot(22)]
    );
    state.apply(InventoryUpdate::Remove(InventorySlot(22)));
    assert!(!state.stale());
    for (opcode, count) in [(0x420f, 1), (0x4d81, 0), (0x1c4a, 0)] {
        assert_eq!(
            mutation(opcode, count),
            InventoryUpdate::Unknown(InventorySlot(30))
        );
    }
}

#[test]
fn prediction_origins_survive_round_trips_until_server_confirmation() {
    let mut state = Inventory::default();
    let item = match decode(0x5394, wire(22, 42, 0, false, 0, &[]).as_bytes())
        .unwrap()
        .unwrap()
    {
        InventoryUpdate::Snapshot(items) => items[0].clone(),
        other => panic!("expected snapshot, got {other:?}"),
    };
    state.apply(InventoryUpdate::Snapshot(vec![item.clone()]));
    let mut cursor = item.clone();
    cursor.slot = InventorySlot(30);
    state.apply(InventoryUpdate::Prediction(vec![cursor]));
    state.apply(InventoryUpdate::Prediction(vec![item.clone()]));
    let origins: Vec<_> = state.prediction_origins().collect();
    assert_eq!(
        origins,
        vec![(InventorySlot(22), Some(&item)), (InventorySlot(30), None)]
    );
    state.apply(InventoryUpdate::Set(vec![item]));
    assert_eq!(
        state.prediction_origins().collect::<Vec<_>>(),
        vec![(InventorySlot(30), None)]
    );
    state.apply(InventoryUpdate::Remove(InventorySlot(30)));
    assert_eq!(state.prediction_origins().count(), 0);
}

// Synthetic fixtures only: no captured packets, names, accounts or credentials.
#[test]
fn partial_correction_blocks_moves_until_both_ends_are_authoritative() {
    let mut state = Inventory::default();
    state.apply(
        decode(0x5394, wire(22, 42, 0, false, 0, &[]).as_bytes())
            .unwrap()
            .unwrap(),
    );
    let original = state.items[&InventorySlot(22)].clone();
    let mut cursor = original.clone();
    cursor.slot = InventorySlot(30);
    state.apply(InventoryUpdate::Prediction(vec![cursor]));
    assert!(state.predicted());
    assert!(!state.stale());
    // The server restores the source before clearing the predicted cursor.
    state.apply(InventoryUpdate::Set(vec![original]));
    assert!(state.stale());
    assert!(state.predicted());
    let actor = InventoryActor {
        bank_access: false,
        class: Some(1),
        deity: None,
        dual_wield: None,
        race: 1,
        level: 1,
        trade_slots: 0,
        trade_no_drop: false,
        world_container: false,
    };
    assert!(state.auto_store_destination(actor).is_err());
    state.apply(InventoryUpdate::Remove(InventorySlot(30)));
    assert!(!state.stale());
    assert!(!state.predicted());
    assert_eq!(state.items.len(), 1);
    assert!(state.items.contains_key(&InventorySlot(22)));
    // A resolved prediction never clears a separate malformed-packet invalidation.
    let original = state.items[&InventorySlot(22)].clone();
    let mut cursor = original;
    cursor.slot = InventorySlot(30);
    state.apply(InventoryUpdate::Prediction(vec![cursor.clone()]));
    state.apply(InventoryUpdate::Invalidated);
    state.apply(InventoryUpdate::Set(vec![cursor]));
    state.apply(InventoryUpdate::Remove(InventorySlot(22)));
    assert!(state.stale());
    assert!(!state.predicted());
}

#[test]
fn matching_slot_updates_confirm_prediction_without_disabling_inventory() {
    let mut state = Inventory::default();
    state.apply(
        decode(0x5394, wire(22, 42, 0, false, 0, &[]).as_bytes())
            .unwrap()
            .unwrap(),
    );
    let mut cursor = state.items[&InventorySlot(22)].clone();
    cursor.slot = InventorySlot(30);
    state.apply(InventoryUpdate::Prediction(vec![cursor.clone()]));
    state.apply(InventoryUpdate::Set(vec![cursor]));
    assert!(state.predicted());
    assert!(!state.stale());
    state.apply(InventoryUpdate::Remove(InventorySlot(22)));
    assert!(!state.predicted());
    assert!(!state.stale());
}

#[test]
fn container_correction_resolves_children_and_snapshot_resets_all_uncertainty() {
    let mut state = Inventory::default();
    let child = wire(251, 43, 0, false, 1, &[]);
    state.apply(
        decode(0x5394, wire(22, 42, 2, false, 0, &[(0, child)]).as_bytes())
            .unwrap()
            .unwrap(),
    );
    let original: Vec<_> = state.items.values().cloned().collect();
    let predicted: Vec<_> = original
        .iter()
        .cloned()
        .map(|mut item| {
            item.slot = if item.slot == InventorySlot(22) {
                InventorySlot(30)
            } else {
                InventorySlot(331)
            };
            item
        })
        .collect();
    state.apply(InventoryUpdate::Prediction(predicted.clone()));
    state.apply(InventoryUpdate::Set(original.clone()));
    assert!(state.awaiting_correction());
    state.apply(InventoryUpdate::Remove(InventorySlot(30)));
    assert!(!state.stale());
    assert!(!state.predicted());
    assert!(!state.items.contains_key(&InventorySlot(331)));
    assert!(state.items.contains_key(&InventorySlot(251)));
    state.apply(InventoryUpdate::Prediction(predicted));
    state.apply(InventoryUpdate::Set(original.clone()));
    state.apply(InventoryUpdate::Invalidated);
    state.apply(InventoryUpdate::Snapshot(original));
    assert!(!state.stale());
    assert!(!state.predicted());
}

fn move_item(state: &mut Inventory, from: i32, to: i32) {
    let request = InventoryMove {
        sequence: None,
        revision: state.revision(),
        from: InventorySlot(from),
        to: InventorySlot(to),
        quantity: MoveQuantity::Whole,
    };
    let actor = InventoryActor {
        bank_access: false,
        class: Some(1),
        deity: None,
        dual_wield: None,
        race: 1,
        level: 1,
        trade_slots: 0,
        trade_no_drop: false,
        world_container: false,
    };
    let update = state.plan_move(&request, actor).unwrap();
    state.apply(update);
}

fn trade_packet(slot: i32, id: u32) -> InventoryUpdate {
    let mut body = 0x67u32.to_le_bytes().to_vec();
    body.extend(wire(slot, id, 0, false, 0, &[]).bytes());
    decode(0x3397, &body).unwrap().unwrap()
}

#[test]
fn unrefused_moves_settle_so_later_server_changes_to_their_slots_apply() {
    let mut state = Inventory::default();
    state.apply(
        decode(0x5394, wire(22, 42, 0, false, 0, &[]).as_bytes())
            .unwrap()
            .unwrap(),
    );
    move_item(&mut state, 22, 30);
    move_item(&mut state, 30, 23);
    // The server acknowledges neither move; its silence settles them.
    state.apply(InventoryUpdate::Settled);
    assert!(!state.predicted());
    // A purchase lands in the slot the first move emptied.
    state.apply(trade_packet(22, 99));
    assert!(!state.stale());
    move_item(&mut state, 23, 24);
}

#[test]
fn selling_a_moved_item_confirms_its_move_instead_of_contradicting_it() {
    let mut state = Inventory::default();
    state.apply(
        decode(0x5394, wire(22, 42, 0, false, 0, &[]).as_bytes())
            .unwrap()
            .unwrap(),
    );
    move_item(&mut state, 22, 30);
    move_item(&mut state, 30, 23);
    state.apply(InventoryUpdate::Deduct {
        slot: InventorySlot(23),
        quantity: 1,
    });
    assert!(state.items.is_empty());
    assert!(!state.stale());
    assert_eq!(
        state
            .prediction_origins()
            .map(|(slot, _)| slot)
            .collect::<Vec<_>>(),
        vec![InventorySlot(22), InventorySlot(30)]
    );
}

#[test]
fn a_refused_move_blocks_moves_only_until_the_others_settle() {
    let mut state = Inventory::default();
    let mut items = decode(0x5394, wire(22, 42, 0, false, 0, &[]).as_bytes())
        .unwrap()
        .unwrap();
    if let (InventoryUpdate::Snapshot(items), InventoryUpdate::Snapshot(shield)) = (
        &mut items,
        decode(0x5394, wire(24, 43, 0, false, 0, &[]).as_bytes())
            .unwrap()
            .unwrap(),
    ) {
        items.extend(shield);
    }
    state.apply(items);
    let sword = state.items[&InventorySlot(22)].clone();
    move_item(&mut state, 22, 25);
    move_item(&mut state, 24, 26);
    // The first move is refused: the server resends both of its slots.
    state.apply(InventoryUpdate::Set(vec![sword]));
    state.apply(InventoryUpdate::Remove(InventorySlot(25)));
    assert!(state.stale());
    // The second move was not refused, so settling it ends the correction.
    state.apply(InventoryUpdate::Settled);
    assert!(!state.stale());
    assert_eq!(
        state.items.keys().copied().collect::<Vec<_>>(),
        vec![InventorySlot(22), InventorySlot(26)]
    );
}

#[test]
fn a_world_container_shows_what_it_holds_until_the_server_empties_it() {
    let mut state = Inventory::default();
    state.apply(InventoryUpdate::Snapshot(Vec::new()));
    // Titanium numbers a world container's places 0 to 9 in what it holds.
    let mut body = 0x6bu32.to_le_bytes().to_vec();
    body.extend(wire(3, 42, 0, false, 0, &[]).bytes());
    let held = decode(0x3397, &body).unwrap().unwrap();
    let InventoryUpdate::Set(items) = &held else {
        panic!("{held:?}");
    };
    assert_eq!(items[0].slot, InventorySlot(4003));
    state.apply(held);
    assert!(state.items.contains_key(&InventorySlot(4003)));
    let mut far = 0x6bu32.to_le_bytes().to_vec();
    far.extend(wire(12, 42, 0, false, 0, &[]).bytes());
    assert!(decode(0x3397, &far).is_err());
    // `OP_ClearObject` empties it.
    let emptied = decode(0x21ed, &[1, 0, 0, 0, 0, 0, 0, 0]).unwrap().unwrap();
    assert_eq!(emptied, InventoryUpdate::WorldEmptied);
    state.apply(emptied);
    assert!(!state.items.contains_key(&InventorySlot(4003)));
    assert!(decode(0x21ed, &[1]).is_err());
    assert_eq!(
        decode(0x21ed, &[0, 0, 0, 0, 3, 0, 0, 0]).unwrap(),
        Some(InventoryUpdate::Remove(InventorySlot(4003)))
    );
    assert!(decode(0x21ed, &[0, 0, 0, 0, 10, 0, 0, 0]).is_err());
}

fn limbo_packet(id: u32, children: &[(usize, String)], bag: u8) -> InventoryUpdate {
    let mut body = 0x6au32.to_le_bytes().to_vec();
    body.extend(wire(30, id, bag, false, 0, children).bytes());
    decode(0x3397, &body).unwrap().unwrap()
}

fn cursor_id(state: &Inventory) -> Option<u32> {
    state
        .items
        .get(&InventorySlot(30))
        .map(|item| item.details.id)
}

#[test]
fn limbo_items_queue_behind_the_cursor_and_move_up_as_it_empties() {
    let mut state = Inventory::default();
    state.apply(
        decode(0x5394, wire(30, 41, 0, false, 0, &[]).as_bytes())
            .unwrap()
            .unwrap(),
    );
    assert!(matches!(
        limbo_packet(42, &[], 0),
        InventoryUpdate::Cursor(_)
    ));
    state.apply(limbo_packet(42, &[], 0));
    let child = wire(331, 44, 0, false, 1, &[]);
    state.apply(limbo_packet(43, &[(0, child)], 2));
    assert_eq!(cursor_id(&state), Some(41));
    assert_eq!(state.queued().count(), 2);
    // Placing the cursor item shows the next one at once.
    move_item(&mut state, 30, 22);
    assert_eq!(cursor_id(&state), Some(42));
    assert_eq!(state.items[&InventorySlot(22)].details.id, 41);
    // The move settles; later the server destroys the new cursor item, and
    // the bag behind it moves up with its contents.
    state.apply(InventoryUpdate::Settled);
    state.apply(InventoryUpdate::Remove(InventorySlot(30)));
    assert_eq!(cursor_id(&state), Some(43));
    assert_eq!(state.items[&InventorySlot(331)].details.id, 44);
    assert_eq!(state.queued().count(), 0);
    // A limbo item onto an empty cursor shows there at once.
    move_item(&mut state, 30, 23);
    state.apply(limbo_packet(45, &[], 0));
    assert_eq!(cursor_id(&state), Some(45));
    assert!(!state.stale());
}

#[test]
fn admission_replays_the_cursor_queue_in_order() {
    let mut state = Inventory::default();
    state.apply(
        decode(0x5394, wire(30, 41, 0, false, 0, &[]).as_bytes())
            .unwrap()
            .unwrap(),
    );
    state.apply(limbo_packet(42, &[], 0));
    state.apply(limbo_packet(43, &[], 0));
    let mut replayed = Inventory::default();
    for update in state.admission_updates() {
        replayed.apply(update);
    }
    assert_eq!(replayed.items, state.items);
    assert_eq!(replayed.queued, state.queued);
    // A snapshot starts a new queue.
    replayed.apply(
        decode(0x5394, wire(22, 41, 0, false, 0, &[]).as_bytes())
            .unwrap()
            .unwrap(),
    );
    assert_eq!(replayed.queued().count(), 0);
    assert_eq!(cursor_id(&replayed), None);
}

#[test]
fn titanium_readable_fields_preserve_book_flag_separately_from_book_type() {
    let encoded = wire(23, 123, 0, false, 0, &[]);
    let parts: Vec<_> = encoded.splitn(3, '"').collect();
    for (flag, book_type, file) in [
        ("0", "-1", "SyntheticNote"),
        ("1", "0", "SyntheticBook"),
        ("2", "1", ""),
        ("255", "-1", "0"),
    ] {
        let mut fields: Vec<_> = parts[1].split('|').collect();
        fields[0] = "2";
        fields[100] = flag;
        fields[101] = book_type;
        fields[102] = file;
        let text = format!("{}\"{}\"{}", parts[0], fields.join("|"), parts[2]);
        let InventoryUpdate::Snapshot(items) = decode(0x5394, text.as_bytes()).unwrap().unwrap()
        else {
            panic!("snapshot");
        };
        let book = items[0].book.as_ref().unwrap();
        assert_eq!(book.kind.to_string(), flag);
        assert_eq!(book.file, file);
    }
    let mut fields: Vec<_> = parts[1].split('|').collect();
    fields[0] = "2";
    fields[100] = "invalid";
    let text = format!("{}\"{}\"{}", parts[0], fields.join("|"), parts[2]);
    assert_eq!(unreadable(&snapshot(&text)).len(), 1);
}

/// The items a full inventory's text gives.
fn snapshot(text: &str) -> Vec<InventoryItem> {
    match decode(0x5394, text.as_bytes()).unwrap() {
        Some(InventoryUpdate::Snapshot(items)) => items,
        other => panic!("snapshot expected, got {other:?}"),
    }
}

/// The items an inventory holds, in slot order.
fn held(inventory: &Inventory) -> Vec<InventoryItem> {
    inventory.items().values().cloned().collect()
}

/// The slots whose items could not be read.
fn unreadable(items: &[InventoryItem]) -> Vec<i32> {
    items
        .iter()
        .filter(|item| item.is_unreadable())
        .map(|item| item.slot.0)
        .collect()
}

/// A serialized Titanium item in `slot`, with `children` in its bag.
pub(crate) fn wire(
    slot: i32,
    id: u32,
    bag: u8,
    stack: bool,
    depth: usize,
    children: &[(usize, String)],
) -> String {
    let mut fields = vec!["0".to_owned(); 159];
    fields[0] = if bag > 0 { "1" } else { "0" }.into();
    fields[1] = format!("Test item {id}");
    fields[4] = id.to_string();
    fields[5] = "25".into();
    fields[11] = "500".into();
    fields[21] = "-3".into();
    fields[97] = bag.to_string();
    fields[99] = "55".into();
    fields[131] = if stack { "100" } else { "0" }.into();
    fields[133] = u8::from(stack).to_string();
    fields[154] = if id == 301 { "73" } else { "-1" }.into();
    if id == 401 {
        for (index, value) in [
            (60, "2500"),
            (119, "15"),
            (120, "7"),
            (134, "73"),
            (135, "4"),
            (136, "20"),
            (137, "5"),
        ] {
            fields[index] = value.into();
        }
    }
    let wrapper = if depth == 0 {
        String::new()
    } else {
        format!("{}\"", "\\".repeat(depth - 1))
    };
    let quote = format!("{}\"", "\\".repeat(depth));
    let mut text = format!(
        "{wrapper}7|0|{slot}|0|1|0|123|0|-1|0|0|{quote}{}{quote}",
        fields.join("|")
    );
    for i in 0..10 {
        text.push('|');
        if let Some((_, child)) = children.iter().find(|(index, _)| *index == i) {
            text.push_str(child);
        }
    }
    text.push_str(&wrapper);
    if depth == 0 {
        text.push('\0');
    }
    text
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "Keep the ordered integration scenario and its assertions together"
)]
fn item_cast_uses_current_effect_and_titanium_item_slot_without_consuming_inventory() {
    let mut inventory = Inventory::default();
    inventory.apply(
        decode(0x5394, wire(13, 401, 0, false, 0, &[]).as_bytes())
            .unwrap()
            .unwrap(),
    );
    let before = inventory.clone();
    let packet = inventory
        .item_cast_packet(inventory.revision(), InventorySlot(13), 20, 7)
        .unwrap();
    let expected: Vec<u8> = [10u32, 73, 13, 7, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    assert_eq!(packet.as_slice(), expected);
    assert_eq!(inventory, before);
    let request = ItemUse {
        installed_class_spell: None,
        request_id: 1,
        revision: inventory.revision(),
        slot: InventorySlot(13),
        target_id: 7,
    };
    let (spell_id, cast) = inventory.prepare_item_cast(&request, 20, true).unwrap();
    assert_eq!((spell_id, cast.opcode), (73, super::CAST_OPCODE));
    assert_eq!(cast.body, packet);
    assert!(inventory.prepare_item_cast(&request, 20, false).is_err());
    assert!(inventory
        .item_cast_packet(inventory.revision(), InventorySlot(13), 19, 7)
        .is_err());
    // With nothing targeted the packet names no target (0x413605, R48b a).
    let untargeted = inventory
        .item_cast_packet(inventory.revision(), InventorySlot(13), 20, 0)
        .unwrap();
    assert_eq!(untargeted[..12], packet[..12]);
    assert_eq!(untargeted[12..], [0; 8]);
    assert!(inventory
        .item_cast_packet(inventory.revision(), InventorySlot(14), 20, 7)
        .is_err());
    assert!(inventory
        .item_cast_packet(inventory.revision() + 1, InventorySlot(13), 20, 7)
        .is_err());
    inventory.apply(InventoryUpdate::Invalidated);
    assert!(inventory
        .item_cast_packet(inventory.revision(), InventorySlot(13), 20, 7)
        .is_err());

    let mut item = before.items()[&InventorySlot(13)].clone();
    let accepts = |item: &InventoryItem| {
        let mut inventory = Inventory::default();
        inventory.apply(InventoryUpdate::Snapshot(vec![item.clone()]));
        inventory
            .item_cast_packet(inventory.revision(), item.slot, 20, 7)
            .is_ok()
    };
    item.slot = InventorySlot(22);
    assert!(!accepts(&item)); // Equipped-only effect is in a pack slot.
    item.activation.effect.as_mut().unwrap().kind = ClickKind::Click;
    assert!(accepts(&item));
    for slot in [30, 251, 2000, 2531, -1] {
        item.slot = InventorySlot(slot);
        assert!(!accepts(&item));
    }
    item.slot = InventorySlot(22);
    item.activation.maximum_charges = 5;
    item.charges = 0;
    assert!(!accepts(&item));
    item.charges = 1;
    assert!(accepts(&item));
    item.charges = -2;
    assert!(!accepts(&item));
    item.charges = -1;
    assert!(accepts(&item));
    item.activation.maximum_charges = 0;
    item.activation.effect.as_mut().unwrap().kind = ClickKind::Expendable;
    item.charges = 0;
    assert!(!accepts(&item));
    item.stack_count = Some(2);
    assert!(accepts(&item));
    item.stack_count = Some(0);
    assert!(!accepts(&item));
    item.stack_count = None;
    item.charges = 1;
    item.activation.effect.as_mut().unwrap().kind = ClickKind::Unknown(42);
    assert!(!accepts(&item));
    item.activation.effect = None;
    assert!(!accepts(&item));
}

#[test]
fn a_signed_recast_type_keeps_the_click_and_the_rest_of_the_snapshot() {
    let packet = |recast: &str| {
        let item = wire(13, 56066, 0, false, 0, &[]);
        let parts: Vec<_> = item.split('"').collect();
        let mut fields: Vec<_> = parts[1].split('|').collect();
        fields[55] = "-1";
        fields[60] = "1000";
        fields[119] = "30";
        fields[120] = recast;
        fields[134] = "7651";
        fields[135] = "1";
        format!(
            "{}\"{}\"{}{}",
            parts[0],
            fields.join("|"),
            parts[2],
            wire(22, 42, 0, false, 0, &[])
        )
    };
    for (text, group) in [
        ("-1", u32::MAX),
        ("4294967295", u32::MAX),
        ("-2147483648", 1 << 31),
        ("0", 0),
    ] {
        let mut inventory = Inventory::default();
        inventory.apply(decode(0x5394, packet(text).as_bytes()).unwrap().unwrap());
        assert_eq!(inventory.items()[&InventorySlot(22)].details.id, 42);
        let item = &inventory.items()[&InventorySlot(13)];
        assert_eq!(item.activation.maximum_charges, -1);
        let effect = item.activation.effect.as_ref().unwrap();
        assert_eq!(effect.spell_id, 7651);
        assert_eq!(effect.kind, ClickKind::Click);
        assert_eq!(effect.cast_time_ms, 1000);
        assert_eq!(effect.recast_delay_seconds, 30);
        assert_eq!(effect.recast_type, group);
    }
    // One that no server sends costs that item alone: its slot stays taken,
    // by an item nothing can be done with, and the rest is as it was.
    let good = snapshot(&packet("0"));
    for malformed in ["-2147483649", "4294967296", "invalid", ""] {
        let items = snapshot(&packet(malformed));
        assert_eq!(unreadable(&items), [13], "{malformed}");
        assert_eq!(items[0].details.id, 56066);
        assert_eq!(items[0].activation, ItemActivation::default());
        assert_eq!(items[1..], good[1..]);
    }
}

#[test]
fn click_effect_metadata_survives_inventory_updates_and_nested_slot_resolution() {
    let mut inventory = Inventory::default();
    let child = wire(0, 401, 0, false, 1, &[]);
    let packet = wire(22, 500, 2, false, 0, &[(0, child)]);
    inventory.apply(decode(0x5394, packet.as_bytes()).unwrap().unwrap());
    let item = &inventory.items()[&InventorySlot(251)];
    let effect = item.activation.effect.as_ref().unwrap();
    assert_eq!(effect.spell_id, 73);
    assert_eq!(effect.kind, ClickKind::Equipped);
    assert_eq!(effect.required_level, 20);
    assert_eq!(effect.effect_level, 5);
    assert_eq!(effect.cast_time_ms, 2500);
    assert_eq!(effect.recast_delay_seconds, 15);
    assert_eq!(effect.recast_type, 7);
    assert_eq!(item.charges, -1);
    assert!(item.scroll_spell.is_none());
    assert!(inventory.items()[&InventorySlot(22)]
        .activation
        .effect
        .is_none());
    inventory.apply(InventoryUpdate::Set(vec![{
        let mut replacement = item.clone();
        replacement.activation = ItemActivation::default();
        replacement
    }]));
    assert!(inventory.items()[&InventorySlot(251)]
        .activation
        .effect
        .is_none());
}

#[test]
fn scribing_uses_current_cursor_definition_without_consuming_it_optimistically() {
    let mut inventory = Inventory::default();
    inventory.apply(
        decode(0x5394, wire(30, 301, 0, false, 0, &[]).as_bytes())
            .unwrap()
            .unwrap(),
    );
    assert_eq!(inventory.items()[&InventorySlot(30)].scroll_spell, Some(73));
    let profile = vec![0; 19592];
    let mut book = crate::spells::SpellBook::titanium_profile(&profile).unwrap();
    let revision = inventory.revision();
    let before = inventory.clone();
    let packet = book
        .scribe_packet(&inventory, revision, 399, 73)
        .unwrap()
        .body;
    assert_eq!(&packet[..4], &399u32.to_le_bytes());
    assert_eq!(&packet[4..8], &73u32.to_le_bytes());
    assert_eq!(&packet[8..], &[0; 8]);
    assert_eq!(inventory, before);
    assert!(book.scribe_packet(&inventory, revision, 400, 73).is_err());
    assert!(book.scribe_packet(&inventory, revision, 0, 74).is_err());
    assert!(book
        .scribe_packet(&inventory, revision.wrapping_add(1), 0, 73)
        .is_err());
    book.apply(&crate::spells::SpellUpdate::Slot {
        slot: 399,
        spell_id: 73,
        mode: 0,
    });
    assert!(book.scribe_packet(&inventory, revision, 399, 73).is_err());
    assert!(book.scribe_packet(&inventory, revision, 0, 73).is_err());
    inventory.apply(InventoryUpdate::Invalidated);
    assert!(book
        .scribe_packet(&inventory, inventory.revision(), 0, 73)
        .is_err());
}

#[test]
fn snapshot_decodes_equipment_bags_stack_quantities_and_unlimited_charges() {
    let child = wire(0, 42, 0, true, 1, &[]);
    let bag = wire(22, 100, 8, false, 0, &[(2, child)]);
    let equipment = wire(13, 200, 0, false, 0, &[]);
    let update = decode(0x5394, (equipment + &bag).as_bytes())
        .unwrap()
        .unwrap();
    let mut inventory = Inventory::default();
    assert!(!inventory.received());
    inventory.apply(update);
    assert!(inventory.received() && !inventory.stale());
    assert_eq!(inventory.items.len(), 3);
    assert_eq!(inventory.items[&InventorySlot(253)].stack_count, Some(7));
    assert_eq!(inventory.items[&InventorySlot(253)].rules.stack_size, 100);
    assert_eq!(inventory.items[&InventorySlot(13)].charges, -1);
    assert_eq!(inventory.items[&InventorySlot(13)].scroll_spell, None);
    assert_eq!(inventory.items[&InventorySlot(22)].bag_slots, 8);
    assert_eq!(
        inventory.items[&InventorySlot(13)]
            .rules
            .titanium_item_class,
        Some(0)
    );
    assert_eq!(
        inventory.items[&InventorySlot(22)]
            .rules
            .titanium_item_class,
        Some(1)
    );
    assert_eq!(
        inventory.items[&InventorySlot(22)]
            .rules
            .bag_weight_reduction,
        55
    );
    assert_eq!(
        inventory.items[&InventorySlot(253)].details.name,
        "Test item 42"
    );
    assert!(inventory.items[&InventorySlot(13)]
        .details
        .stats
        .iter()
        .any(|s| s.value == -3));
}

#[test]
fn a_bag_keeps_what_its_places_past_its_size_hold() {
    // `EQEmu` sends all ten places of a bag's record; a one-place bag can
    // hold items in its tenth place after a move put them there.
    let bag = wire(
        22,
        100,
        1,
        false,
        0,
        &[
            (0, wire(0, 41, 0, false, 1, &[])),
            (9, wire(0, 42, 0, true, 1, &[])),
        ],
    );
    let mut inventory = Inventory::default();
    inventory.apply(decode(0x5394, bag.as_bytes()).unwrap().unwrap());
    assert_eq!(inventory.items.len(), 3);
    assert_eq!(inventory.items[&InventorySlot(260)].details.id, 42);
    // Its weight counts, reduced by the bag like the rest.
    assert!(inventory
        .carried_weight_tenths(crate::GameDialect::Titanium, 0)
        .is_ok());
}

#[test]
fn link_merchant_and_loot_views_never_become_inventory() {
    // A world container's contents (0x6b) are the player's to move; see
    // `a_world_container_shows_what_it_holds_until_the_server_empties_it`.
    for kind in [0u32, 0x64, 0x65, 0x66, 0xdead_beef] {
        let mut packet = kind.to_le_bytes().to_vec();
        packet.extend(wire(22, 42, 0, false, 0, &[]).bytes());
        assert!(decode(0x3397, &packet).unwrap().is_none());
    }
}

#[test]
fn replacement_and_removal_clear_old_bag_contents_without_changing_other_slots() {
    let mut state = Inventory::default();
    let bag = wire(22, 100, 8, false, 0, &[(0, wire(0, 42, 0, true, 1, &[]))]);
    state.apply(
        decode(0x5394, (bag + &wire(13, 200, 0, false, 0, &[])).as_bytes())
            .unwrap()
            .unwrap(),
    );
    let mut packet = 0x69u32.to_le_bytes().to_vec();
    packet.extend(wire(22, 101, 4, false, 0, &[]).bytes());
    state.apply(decode(0x3397, &packet).unwrap().unwrap());
    assert!(!state.items.contains_key(&InventorySlot(251)));
    assert!(state.items.contains_key(&InventorySlot(13)));
    let mut deletion = 22u32.to_le_bytes().to_vec();
    deletion.extend(u32::MAX.to_le_bytes());
    deletion.extend(u32::MAX.to_le_bytes());
    state.apply(decode(0x420f, &deletion).unwrap().unwrap());
    assert!(!state.items.contains_key(&InventorySlot(22)));
    state.apply(decode(0x4d81, &deletion).unwrap().unwrap());
    assert!(!state.stale());
    state.apply(decode(0x5394, &[]).unwrap().unwrap());
    assert!(state.items.is_empty() && state.received() && !state.stale());
}

#[test]
fn malformed_frames_duplicates_and_bad_container_addresses_are_rejected_atomically() {
    let bag = wire(22, 100, 4, false, 0, &[(0, wire(0, 42, 0, true, 1, &[]))]);
    for end in 1..bag.len() {
        assert!(decode(0x5394, &bag.as_bytes()[..end]).is_err(), "{end}");
    }
    assert!(decode(0x5394, (bag.clone() + &bag).as_bytes()).is_err());
    assert!(decode(0x5394, &vec![0; 1024 * 1024 + 1]).is_err());
    for n in 0..12 {
        assert!(decode(0x4d81, &vec![0; n]).is_err());
    }
    // A worn bag's contents have no slot of their own; the bag's is taken.
    let worn = wire(13, 100, 4, false, 0, &[(0, wire(0, 42, 0, true, 1, &[]))]);
    let items = snapshot(&(worn + &bag));
    assert_eq!(unreadable(&items), [13]);
    assert_eq!(items[1..], snapshot(&bag)[..]);
}

#[test]
fn the_slot_vocabulary_names_each_titanium_range() {
    let named = |slot: i32| {
        let slot = InventorySlot(slot);
        (
            slot.is_equipment(),
            slot.is_pack(),
            slot.is_carried(),
            slot == InventorySlot::CURSOR,
            slot.is_in_cursor_bag(),
        )
    };
    assert_eq!(named(0), (true, false, false, false, false));
    assert_eq!(named(21), (true, false, false, false, false));
    assert_eq!(named(22), (false, true, true, false, false));
    assert_eq!(named(29), (false, true, true, false, false));
    assert_eq!(named(30), (false, false, false, true, false));
    assert_eq!(named(251), (false, false, true, false, false));
    assert_eq!(named(330), (false, false, true, false, false));
    // A bag on the cursor is not carried.
    assert_eq!(named(331), (false, false, false, false, true));
    assert_eq!(named(340), (false, false, false, false, true));
    assert_eq!(named(2000), (false, false, false, false, false));
}

#[test]
fn slots_use_titanium_offsets_and_preserve_unknown_addresses() {
    for (root, first) in [
        (22, 251),
        (29, 321),
        (30, 331),
        (2000, 2031),
        (2015, 2181),
        (2501, 2541),
    ] {
        for index in 0..10 {
            let parent = InventorySlot(root);
            let slot = parent.child(index).unwrap();
            assert_eq!(slot.0, first + i32::from(index));
            assert_eq!(slot.parent(), Some((parent, index)));
        }
    }
    assert!(InventorySlot(13).child(0).is_none());
    assert_eq!(InventorySlot(9999).label(), "Slot 9999");
    assert_eq!(InventorySlot(251).label(), "Pack 1 / 1");
}

#[test]
fn eqmac_slots_take_titanium_numbers() {
    for (eqmac, titanium) in [
        (0, Some(30)),
        (1, Some(1)),
        (21, Some(21)),
        (22, Some(22)),
        (29, Some(29)),
        (250, Some(251)),
        (329, Some(330)),
        (330, Some(331)),
        (339, Some(340)),
        (2000, Some(2000)),
        (2007, Some(2007)),
        (2030, Some(2031)),
        (2109, Some(2110)),
        (3000, Some(3000)),
        (3030, Some(3031)),
        (3109, Some(3110)),
        (4000, Some(4000)),
        (4009, Some(4009)),
        (30, None),
        (249, None),
        (340, None),
        (2008, None),
        (2110, None),
        (8000, None),
        (-1, None),
    ] {
        assert_eq!(
            InventorySlot::from_eqmac(eqmac).map(|slot| slot.0),
            titanium,
            "{eqmac}"
        );
    }
    // Each bag's contents stay in their bag, as Titanium numbers both.
    for (bag, first) in [(22, 250), (29, 320), (0, 330), (2000, 2030), (2007, 2100)] {
        let bag = InventorySlot::from_eqmac(bag).unwrap();
        for index in 0..10 {
            assert_eq!(
                InventorySlot::from_eqmac(first + i32::from(index))
                    .unwrap()
                    .parent(),
                Some((bag, index))
            );
        }
    }
}

#[test]
fn every_eqmac_slot_number_comes_back_from_its_titanium_number() {
    for eqmac in (-1..5000).filter(|slot| InventorySlot::from_eqmac(*slot).is_some()) {
        let slot = InventorySlot::from_eqmac(eqmac).unwrap();
        assert_eq!(slot.to_eqmac(), Some(eqmac), "{eqmac}");
    }
    // The charm and the shared bank have no EQMac number.
    for titanium in [0, 2008, 2500, 2531] {
        assert_eq!(InventorySlot(titanium).to_eqmac(), None, "{titanium}");
    }
}

#[test]
fn only_the_players_own_slots_are_held() {
    for slot in [
        0, 21, 29, 30, 251, 340, 2000, 2015, 2031, 2190, 2500, 2501, 2531, 2550,
    ] {
        assert!(InventorySlot(slot).is_held(), "{slot}");
    }
    for slot in [31, 250, 341, 2016, 2191, 3000, 3031, 4000] {
        assert!(!InventorySlot(slot).is_held(), "{slot}");
    }
}

#[test]
fn a_used_unit_or_charge_leaves_the_item_in_place() {
    let snapshot = || {
        let mut state = Inventory::default();
        state.apply(
            decode(0x5394, wire(22, 42, 0, true, 0, &[]).as_bytes())
                .unwrap()
                .unwrap(),
        );
        state
    };
    let mut state = snapshot();
    let mut charged = state.items[&InventorySlot(22)].clone();
    charged.slot = InventorySlot(23);
    charged.stack_count = None;
    charged.charges = 2;
    let mut unlimited = charged.clone();
    unlimited.slot = InventorySlot(24);
    unlimited.charges = -1;
    state.apply(InventoryUpdate::Set(vec![charged]));
    state.apply(InventoryUpdate::Set(vec![unlimited]));
    // A stack loses a unit, anything else a charge unless its charges are
    // unlimited.
    for slot in [22, 23, 24] {
        state.apply(InventoryUpdate::Used(InventorySlot(slot)));
    }
    assert_eq!(state.items[&InventorySlot(22)].stack_count, Some(6));
    assert_eq!(state.items[&InventorySlot(23)].charges, 1);
    assert_eq!(state.items[&InventorySlot(24)].charges, -1);
    assert!(!state.stale());
    // Nothing there to use: this projection is wrong about that slot.
    state.apply(InventoryUpdate::Used(InventorySlot(25)));
    assert_eq!(unreadable(&held(&state)), [25]);
    assert!(!state.stale());
    // Nor can a stack of one stay.
    let mut state = snapshot();
    let mut last = state.items[&InventorySlot(22)].clone();
    last.stack_count = Some(1);
    state.apply(InventoryUpdate::Set(vec![last]));
    state.apply(InventoryUpdate::Used(InventorySlot(22)));
    assert_eq!(unreadable(&held(&state)), [22]);
    assert!(!state.stale());
    assert!(state.items.contains_key(&InventorySlot(22)));
}

#[test]
fn admission_replay_preserves_partial_complete_and_stale_states() {
    let mut before = Inventory::default();
    let mut packet = 0x69u32.to_le_bytes().to_vec();
    packet.extend(wire(22, 100, 4, false, 0, &[(0, wire(0, 42, 0, true, 1, &[]))]).bytes());
    before.apply(decode(0x3397, &packet).unwrap().unwrap());
    before.apply(InventoryUpdate::Invalidated);
    let mut after = Inventory::default();
    for update in before.admission_updates() {
        after.apply(update);
    }
    assert_eq!(after.items(), before.items());
    assert_eq!(after.received(), before.received());
    assert_eq!(after.stale(), before.stale());
    assert!(!after.received() && after.stale());
    before.apply(decode(0x5394, &packet[4..]).unwrap().unwrap());
    let mut after = Inventory::default();
    for update in before.admission_updates() {
        after.apply(update);
    }
    assert_eq!(after.items(), before.items());
    assert_eq!(after.received(), before.received());
    assert_eq!(after.stale(), before.stale());
    assert!(after.received() && !after.stale());
}

#[test]
fn server_resync_and_consumption_override_predicted_contents() {
    let mut state = Inventory::default();
    state.apply(
        decode(0x5394, wire(22, 42, 0, true, 0, &[]).as_bytes())
            .unwrap()
            .unwrap(),
    );
    let items = state.items.values().cloned().collect();
    state.apply(InventoryUpdate::Prediction(items));
    let mut deletion = 22u32.to_le_bytes().to_vec();
    deletion.extend(u32::MAX.to_le_bytes());
    deletion.extend(u32::MAX.to_le_bytes());
    state.apply(decode(0x4d81, &deletion).unwrap().unwrap());
    assert_eq!(state.items[&InventorySlot(22)].stack_count, Some(6));
    // Resync uses Trade packet kind even for our own inventory.
    let mut resync = 0x67u32.to_le_bytes().to_vec();
    resync.extend(wire(22, 22292, 0, false, 0, &[]).bytes());
    state.apply(decode(0x3397, &resync).unwrap().unwrap());
    state.apply(decode(0x4d81, &deletion).unwrap().unwrap());
    assert!(!state.items.contains_key(&InventorySlot(22)));
    resync = 0x67u32.to_le_bytes().to_vec();
    resync.extend(wire(22, 42, 0, true, 0, &[]).bytes());
    state.apply(decode(0x3397, &resync).unwrap().unwrap());
    assert_eq!(state.items[&InventorySlot(22)].stack_count, Some(7));
    resync = 0x67u32.to_le_bytes().to_vec();
    resync.extend(wire(3000, 42, 0, true, 0, &[]).bytes());
    assert!(decode(0x3397, &resync).unwrap().is_none());
    // Consuming a finite charge retains the item when it reaches zero.
    let mut charged = state.items[&InventorySlot(22)].clone();
    charged.stack_count = None;
    charged.charges = 1;
    state.apply(InventoryUpdate::Set(vec![charged]));
    state.apply(decode(0x1c4a, &deletion).unwrap().unwrap());
    assert_eq!(state.items[&InventorySlot(22)].charges, 0);
}

#[test]
fn deductions_shrink_stacks_and_remove_whole_items() {
    let mut state = Inventory::default();
    state.apply(
        decode(0x5394, wire(22, 42, 0, true, 0, &[]).as_bytes())
            .unwrap()
            .unwrap(),
    );
    let mut charged = state.items[&InventorySlot(22)].clone();
    charged.slot = InventorySlot(23);
    charged.stack_count = None;
    charged.charges = 3;
    state.apply(InventoryUpdate::Set(vec![charged]));
    state.apply(InventoryUpdate::Deduct {
        slot: InventorySlot(22),
        quantity: 5,
    });
    assert_eq!(state.items[&InventorySlot(22)].stack_count, Some(2));
    state.apply(InventoryUpdate::Deduct {
        slot: InventorySlot(22),
        quantity: 2,
    });
    assert!(!state.items.contains_key(&InventorySlot(22)));
    // An unstacked item leaves whole, whatever quantity the server reports.
    state.apply(InventoryUpdate::Deduct {
        slot: InventorySlot(23),
        quantity: 1,
    });
    assert!(!state.items.contains_key(&InventorySlot(23)));
    assert!(!state.stale());
    state.apply(InventoryUpdate::Deduct {
        slot: InventorySlot(24),
        quantity: 1,
    });
    assert_eq!(unreadable(&held(&state)), [24]);
    assert!(!state.stale());
}

#[test]
fn ordered_predictions_keep_independent_slots_when_later_evidence_arrives_first() {
    let mut state = Inventory::default();
    state.apply(
        decode(0x5394, wire(22, 42, 0, false, 0, &[]).as_bytes())
            .unwrap()
            .unwrap(),
    );
    move_item(&mut state, 22, 30);
    move_item(&mut state, 30, 23);
    move_item(&mut state, 23, 30);
    move_item(&mut state, 30, 24);
    let slots = |values: &[i32]| {
        values
            .iter()
            .copied()
            .map(InventorySlot)
            .collect::<BTreeSet<_>>()
    };
    assert_eq!(
        state.predictions.iter().cloned().collect::<Vec<_>>(),
        vec![
            slots(&[22, 30]),
            slots(&[30, 23]),
            slots(&[23, 30]),
            slots(&[30, 24])
        ]
    );
    let final_item = state.items[&InventorySlot(24)].clone();
    state.apply(InventoryUpdate::Set(vec![final_item.clone()]));
    state.apply(InventoryUpdate::Set(vec![final_item])); // Idempotent replacement.
    assert_eq!(state.unresolved_predictions(), 4);
    state.apply(InventoryUpdate::Remove(InventorySlot(30)));
    assert_eq!(
        state.predictions.iter().cloned().collect::<Vec<_>>(),
        vec![slots(&[22]), slots(&[23]), slots(&[23])]
    );
    state.apply(InventoryUpdate::Remove(InventorySlot(23)));
    assert_eq!(state.unresolved_predictions(), 1);
    state.apply(InventoryUpdate::Remove(InventorySlot(22)));
    assert_eq!(state.unresolved_predictions(), 0);
    assert!(!state.predicted());
}

#[test]
fn consumption_after_multiple_relocations_keeps_independent_prediction_uncertainty() {
    let mut state = Inventory::default();
    let items = [
        wire(22, 42, 0, false, 0, &[]),
        wire(23, 43, 0, false, 0, &[]),
    ]
    .concat();
    state.apply(decode(0x5394, items.as_bytes()).unwrap().unwrap());
    for (from, to) in [(22, 30), (30, 24), (23, 30)] {
        move_item(&mut state, from, to);
    }
    state.apply(InventoryUpdate::Consume {
        slot: InventorySlot(24),
        charge: false,
    });
    assert!(!state.items.contains_key(&InventorySlot(24)));
    assert!(!state
        .prediction_origins()
        .any(|(slot, _)| slot == InventorySlot(22)));
    assert!(state
        .prediction_origins()
        .any(|(slot, _)| slot == InventorySlot(23)));
    assert!(state.predicted());
    state.apply(InventoryUpdate::Snapshot(Vec::new()));
    assert_eq!(state.unresolved_predictions(), 0);
    assert!(!state.predicted());
    assert!(!state.stale());
}

#[test]
fn carried_light_reads_static_metadata_and_respects_titanium_root_slots() {
    let packet = |slot, kind: &str| {
        let fixture = wire(slot, 42, 0, false, 0, &[]);
        let (head, rest) = fixture.split_once('"').unwrap();
        let (definition, tail) = rest.split_once('"').unwrap();
        let mut fields: Vec<_> = definition.split('|').collect();
        fields[43] = kind;
        format!("{head}\"{}\"{tail}", fields.join("|"))
    };
    let mut inventory = Inventory::default();
    assert_eq!(inventory.titanium_carried_light(), None);
    for (entries, expected) in [
        (vec![(13, "7"), (14, "11"), (21, "8"), (30, "8")], Some(7)),
        (vec![(13, "8"), (22, "9"), (23, "13"), (24, "8")], Some(13)),
        (vec![(13, "unknown"), (22, "10")], None),
        (vec![(13, "99")], None),
        (vec![(30, "8")], Some(0)),
    ] {
        let snapshot: String = entries
            .into_iter()
            .map(|(slot, kind)| packet(slot, kind))
            .collect();
        inventory.apply(decode(0x5394, snapshot.as_bytes()).unwrap().unwrap());
        assert_eq!(inventory.titanium_carried_light(), expected);
    }
}

#[test]
fn titanium_items_carry_the_potion_belt_flag() {
    let encoded = wire(23, 123, 0, false, 0, &[]);
    let parts: Vec<_> = encoded.splitn(3, '"').collect();
    for (flag, held) in [("0", false), ("1", true)] {
        let mut fields: Vec<_> = parts[1].split('|').collect();
        // `PotionBelt` sits two fields before the stack size.
        fields[129] = flag;
        let text = format!("{}\"{}\"{}", parts[0], fields.join("|"), parts[2]);
        let InventoryUpdate::Snapshot(items) = decode(0x5394, text.as_bytes()).unwrap().unwrap()
        else {
            panic!("snapshot");
        };
        assert_eq!(items[0].rules.potion_belt, held);
    }
}

/// A snapshot of these records, decoded.
fn augment_snapshot(records: &[String]) -> anyhow::Result<Vec<InventoryItem>> {
    let text: String = records.concat();
    match decode(0x5394, text.as_bytes())? {
        Some(InventoryUpdate::Snapshot(items)) => Ok(items),
        other => panic!("snapshot expected, got {other:?}"),
    }
}

#[test]
fn a_common_items_children_are_its_augments_and_are_not_placed() {
    // `EQEmu`'s Titanium `SerializeItem` writes a common item's augment
    // sockets as its children (6.570); a bagged item's sit two deep.
    let worn = wire(
        13,
        500,
        0,
        false,
        0,
        &[
            (0, wire(0, 600, 0, false, 1, &[])),
            (2, wire(0, 601, 0, false, 1, &[])),
        ],
    );
    let pack = wire(22, 501, 0, false, 0, &[(4, wire(0, 602, 0, false, 1, &[]))]);
    let bagged = wire(0, 700, 0, false, 1, &[(1, wire(0, 701, 0, false, 2, &[]))]);
    let bag = wire(23, 100, 8, false, 0, &[(3, bagged)]);
    let items = augment_snapshot(&[worn, pack, bag]).unwrap();
    let by_slot: BTreeMap<_, _> = items.iter().map(|item| (item.slot.0, item)).collect();
    assert_eq!(
        by_slot.keys().copied().collect::<Vec<_>>(),
        [13, 22, 23, 264]
    );
    assert_eq!(
        by_slot[&13].augments,
        [Some(600), None, Some(601), None, None]
    );
    assert_eq!(by_slot[&22].augments, [None, None, None, None, Some(602)]);
    assert_eq!(by_slot[&264].augments, [None, Some(701), None, None, None]);
    assert!(!by_slot[&23].augmented());
    assert!(by_slot[&13].augmented());
    // An augmented record, like one with contents, carries no link hash.
    assert!(by_slot[&13].rules.titanium_link_hash.is_none());
    let plain = augment_snapshot(&[wire(13, 500, 0, false, 0, &[])]).unwrap();
    assert!(plain[0].rules.titanium_link_hash.is_some());
}

#[test]
fn an_augment_out_of_its_sockets_or_with_children_is_unreadable() {
    for (record, error) in [
        (
            wire(13, 500, 0, false, 0, &[(5, wire(0, 600, 0, false, 1, &[]))]),
            "augment outside its sockets",
        ),
        (
            wire(
                13,
                500,
                0,
                false,
                0,
                &[(
                    0,
                    wire(0, 600, 0, false, 1, &[(0, wire(0, 601, 0, false, 2, &[]))]),
                )],
            ),
            "augment with children",
        ),
        (
            // A bag in a bag still does not read.
            wire(
                23,
                100,
                8,
                false,
                0,
                &[(
                    0,
                    wire(0, 101, 8, false, 1, &[(0, wire(0, 601, 0, false, 2, &[]))]),
                )],
            ),
            "unsupported container address",
        ),
        (
            // Only a common item has sockets; a book's child does not read.
            wire(13, 500, 0, false, 0, &[(0, wire(0, 600, 0, false, 1, &[]))]).replacen(
                "\"0|Test item 500",
                "\"2|Test item 500",
                1,
            ),
            "item outside container capacity",
        ),
    ] {
        let items = augment_snapshot(&[record, wire(24, 42, 0, false, 0, &[])]).unwrap();
        let reasons: Vec<_> = items
            .iter()
            .filter_map(|item| Some(item.rules.unreadable.as_ref()?.reason.as_str()))
            .collect();
        assert_eq!(reasons, [error]);
        assert!(!items
            .iter()
            .any(|item| item.slot.0 == 24 && item.is_unreadable()));
    }
}

#[test]
fn an_inventory_with_augments_reads_but_never_reads_lighter() {
    // The Titanium program adds augments' weight and the session does not
    // sum augment records yet, so an augmented item's load and worn stats
    // read as unknown, never as less (6.570 G2).
    let mut inventory = Inventory::default();
    inventory.apply(
        decode(0x5394, wire(13, 500, 0, false, 0, &[]).as_bytes())
            .unwrap()
            .unwrap(),
    );
    assert_eq!(
        inventory.carried_weight_tenths(crate::GameDialect::Titanium, 0),
        Ok(25)
    );
    assert!(!inventory.equipment_stats_uncertain());
    for (slot, worn) in [(13, true), (22, false)] {
        let record = wire(
            slot,
            500,
            0,
            false,
            0,
            &[(0, wire(0, 600, 0, false, 1, &[]))],
        );
        let mut inventory = Inventory::default();
        inventory.apply(decode(0x5394, record.as_bytes()).unwrap().unwrap());
        assert!(inventory.received() && !inventory.stale());
        assert_eq!(
            inventory.carried_weight_tenths(crate::GameDialect::Titanium, 0),
            Err(WeightUnavailable::Augments),
            "{slot}"
        );
        assert_eq!(inventory.equipment_stats_uncertain(), worn, "{slot}");
    }
    let bagged = wire(0, 700, 0, false, 1, &[(0, wire(0, 701, 0, false, 2, &[]))]);
    let mut inventory = Inventory::default();
    inventory.apply(
        decode(
            0x5394,
            wire(23, 100, 8, false, 0, &[(0, bagged)]).as_bytes(),
        )
        .unwrap()
        .unwrap(),
    );
    assert_eq!(
        inventory.carried_weight_tenths(crate::GameDialect::Titanium, 0),
        Err(WeightUnavailable::Augments)
    );
}

#[test]
fn rof2_places_turn_into_the_one_vocabulary_and_back() {
    // (kind, slot, place) as `InventorySlot_Struct` names them.
    for (rof2, titanium) in [
        ((0, 0, -1), 0),
        ((0, 20, -1), 20),
        ((0, 22, -1), 21),
        ((0, 23, -1), 22),
        ((0, 30, -1), 29),
        ((0, 33, -1), 30),
        ((0, 23, 0), 251),
        ((0, 30, 9), 330),
        ((0, 33, 4), 335),
        ((1, 0, -1), 2000),
        ((1, 15, -1), 2015),
        ((1, 0, 0), 2031),
        ((1, 15, 9), 2190),
        ((2, 1, -1), 2501),
        ((2, 1, 9), 2550),
        ((3, 7, -1), 3007),
        ((3, 7, 9), 3110),
        ((4, 9, -1), 4009),
    ] {
        let slot = InventorySlot::from_rof2(rof2.0, rof2.1, rof2.2);
        assert_eq!(slot, Some(InventorySlot(titanium)), "{rof2:?}");
        assert_eq!(InventorySlot(titanium).to_rof2(), Some(rof2), "{titanium}");
    }
}

#[test]
fn rof2_places_titanium_has_no_address_for_are_refused() {
    for rof2 in [
        (0, 21, -1), // the power source
        (0, 31, -1), // the ninth pack
        (0, 32, 0),  // what the tenth pack holds
        (0, 34, -1), // past the cursor
        (0, 33, 10), // past a bag's last place
        (1, 16, -1), // the bank beyond its sixteenth place
        (1, 16, 0),  // what that place's bag holds
        (2, 2, -1),  // a third shared bank place
        (3, 8, -1),  // a ninth trade slot
        (4, 10, -1), // an eleventh world place
        (4, 0, 0),   // the world holds no bags
        (5, 0, -1),  // limbo is not the player's own
        (6, 0, -1),  // tribute
        (9, 0, -1),  // a merchant's stock
        (0, -1, -1),
        (0, 0, 0), // a worn slot holds no bag
    ] {
        assert_eq!(
            InventorySlot::from_rof2(rof2.0, rof2.1, rof2.2),
            None,
            "{rof2:?}"
        );
    }
    for slot in [31, 250, 341, 2016, 2030, 2191, 2502, 3008, 3111, 4010, -1] {
        assert_eq!(InventorySlot(slot).to_rof2(), None, "{slot}");
    }
}
