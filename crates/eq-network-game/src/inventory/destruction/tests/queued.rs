use super::*;

fn received_queue() -> (Inventory, InventoryDestroy) {
    let mut current = item();
    current.details.id = 12056;
    current.details.weight_tenths = 17;
    current.stack_count = None;
    let mut first = current.clone();
    first.details.id = 24990;
    first.details.weight_tenths = 29;
    let mut second = current.clone();
    second.details.id = 14751;
    second.details.weight_tenths = 43;
    let (mut inventory, mut request) = fixture(current);
    inventory.apply(InventoryUpdate::Cursor(vec![first]));
    inventory.apply(InventoryUpdate::Cursor(vec![second]));
    request.revision = inventory.revision();
    (inventory, request)
}

fn current_request(inventory: &Inventory) -> InventoryDestroy {
    InventoryDestroy {
        revision: inventory.revision(),
        item: inventory.items()[&InventorySlot::CURSOR].clone(),
    }
}

#[test]
fn queued_items_need_new_current_consent_and_keep_removed_mass_once() {
    let (mut inventory, first) = received_queue();
    inventory.apply(inventory.plan_destroy(MoveRules::EqEmu, &first).unwrap());
    assert_eq!(inventory.items()[&InventorySlot::CURSOR].details.id, 24990);
    assert_eq!(inventory.queued().count(), 1);
    assert_eq!(inventory.destroyed.len(), 1);
    assert!(inventory.plan_destroy(MoveRules::EqEmu, &first).is_err());
    assert_eq!(
        inventory.carried_weight_tenths(GameDialect::Titanium, 400),
        Ok(146)
    );
    let second = current_request(&inventory);
    inventory.apply(inventory.plan_destroy(MoveRules::EqEmu, &second).unwrap());
    assert_eq!(inventory.items()[&InventorySlot::CURSOR].details.id, 14751);
    assert_eq!(inventory.queued().count(), 0);
    assert_eq!(inventory.destroyed.len(), 2);
    assert_eq!(
        inventory.carried_weight_tenths(GameDialect::Titanium, 400),
        Ok(189)
    );
    let mut replica = Inventory::default();
    for update in inventory.admission_updates() {
        replica.apply(update);
    }
    assert_eq!(replica, inventory);
    destroy_current(&mut inventory);
    assert!(!inventory.items().contains_key(&InventorySlot::CURSOR));
    assert_eq!(inventory.destroyed.len(), 3);
    assert_eq!(
        inventory.carried_weight_tenths(GameDialect::Titanium, 400),
        Ok(189)
    );
}

#[test]
fn partial_receipts_and_late_reductions_do_not_settle_or_erase_a_promoted_successor() {
    use crate::inventory::weight::WeightUnavailable;
    let (mut inventory, first) = received_queue();
    inventory.apply(inventory.plan_destroy(MoveRules::EqEmu, &first).unwrap());
    let successor = inventory.items()[&InventorySlot::CURSOR].clone();
    for _ in 0..2 {
        inventory.apply(InventoryUpdate::Set(vec![successor.clone()]));
        assert_eq!(inventory.destroyed.len(), 1);
        assert_eq!(inventory.queued().count(), 1);
        assert_eq!(
            inventory.carried_weight_tenths(GameDialect::Titanium, 0),
            Ok(46)
        );
    }
    for update in [
        InventoryUpdate::Remove(InventorySlot::CURSOR),
        InventoryUpdate::Used(InventorySlot::CURSOR),
        InventoryUpdate::Deduct {
            slot: InventorySlot::CURSOR,
            quantity: 1,
        },
        InventoryUpdate::Consume {
            slot: InventorySlot::CURSOR,
            charge: false,
        },
    ] {
        let mut late = inventory.clone();
        late.apply(update);
        assert!(late.stale());
        assert_eq!(late.items()[&InventorySlot::CURSOR], successor);
        assert_eq!(late.queued().count(), 1);
        assert_eq!(late.destroyed.len(), 1);
        assert_eq!(
            late.carried_weight_tenths(GameDialect::Titanium, 0),
            Err(WeightUnavailable::Inventory)
        );
        assert!(late
            .plan_destroy(MoveRules::EqEmu, &current_request(&late))
            .is_err());
    }
}

#[test]
fn queue_presence_does_not_relax_missing_stale_changed_or_unsupported_state() {
    let (inventory, request) = received_queue();
    for rules in [MoveRules::Takp, MoveRules::Quarm] {
        assert!(inventory.plan_destroy(rules, &request).is_err());
    }
    let mut changed = request.clone();
    changed.item.details.weight_tenths += 1;
    assert!(inventory.plan_destroy(MoveRules::EqEmu, &changed).is_err());
    let mut stale = inventory.clone();
    stale.apply(InventoryUpdate::Invalidated);
    assert!(stale
        .plan_destroy(MoveRules::EqEmu, &current_request(&stale))
        .is_err());
    let mut missing = Inventory::default();
    missing.apply(InventoryUpdate::Cursor(vec![request.item.clone()]));
    assert!(missing
        .plan_destroy(MoveRules::EqEmu, &current_request(&missing))
        .is_err());
    let mut revised = inventory;
    revised.apply(InventoryUpdate::Cursor(vec![item()]));
    assert!(revised.plan_destroy(MoveRules::EqEmu, &request).is_err());
}

#[test]
fn an_occupied_cursor_swap_with_a_queue_does_not_gain_destroy_custody() {
    let (mut inventory, _) = received_queue();
    let mut source = item();
    source.slot = InventorySlot(23);
    source.stack_count = None;
    source.details.id = 88;
    inventory.apply(InventoryUpdate::Set(vec![source]));
    relocate(&mut inventory, 30, 23);
    assert_eq!(inventory.items()[&InventorySlot::CURSOR].details.id, 88);
    assert_eq!(inventory.queued().count(), 2);
    assert!(inventory
        .plan_destroy(MoveRules::EqEmu, &current_request(&inventory))
        .is_err());
}

#[test]
fn a_promoted_bag_with_contents_is_not_new_destroy_permission() {
    let (mut inventory, _) = fixture(item());
    let mut bag = item();
    bag.stack_count = None;
    bag.bag_slots = 4;
    bag.details.id = 90;
    let mut content = item();
    content.slot = InventorySlot(331);
    inventory.apply(InventoryUpdate::Cursor(vec![bag.clone(), content.clone()]));
    destroy_current(&mut inventory);
    assert_eq!(inventory.items()[&InventorySlot::CURSOR], bag);
    assert_eq!(inventory.items()[&content.slot], content);
    assert!(inventory
        .plan_destroy(MoveRules::EqEmu, &current_request(&inventory))
        .is_err());
}
