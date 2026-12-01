use super::*;
use eq_network_game::{inventory::InventoryItem, items::ItemDetails};

/// A scroll for spell 73 moved from the inventory to the cursor.
pub(in crate::client::session::spellbook) fn scroll_on_cursor() -> Inventory {
    let mut scroll = InventoryItem {
        activation: eq_network_game::inventory::ItemActivation::default(),
        scroll_spell: Some(73),
        book: None,
        rules: eq_network_game::inventory::ItemPlacement::default(),
        slot: InventorySlot(22),
        stack_count: None,
        charges: 0,
        bag_slots: 0,
        augments: Default::default(),
        details: ItemDetails {
            base_held_model: None,
            equipment: None,
            bonuses: None,
            id: 42,
            name: "Synthetic scroll".into(),
            lore: String::new(),
            weight_tenths: 0,
            slots: 0,
            classes: 0,
            races: 0,
            flags: vec![],
            stats: vec![],
            price: None,
            icon: None,
        },
    };
    let mut inventory = Inventory::default();
    inventory.apply(InventoryUpdate::Snapshot(vec![scroll.clone()]));
    scroll.slot = InventorySlot(30);
    inventory.apply(InventoryUpdate::Prediction(vec![scroll]));
    inventory
}

fn tracker(inventory: &Inventory) -> ScribeConsumption {
    let mut tracker = ScribeConsumption::default();
    tracker.sent(&BookIntent::Scribe {
        revision: inventory.revision(),
        slot: 2,
        spell_id: 73,
    });
    tracker
}

fn confirmation() -> SpellUpdate {
    SpellUpdate::Slot {
        slot: 2,
        spell_id: 73,
        mode: 0,
    }
}

#[test]
fn confirmed_scribe_consumes_cursor_in_worker_and_host_without_false_correction() {
    let mut worker = scroll_on_cursor();
    let mut host = worker.clone();
    let mut tracker = tracker(&worker);
    tracker.observe(&confirmation(), true, std::time::Instant::now());
    let update = tracker.reconcile(
        &worker,
        InventoryUpdate::Remove(InventorySlot(30)),
        std::time::Instant::now(),
    );
    assert_eq!(
        update,
        InventoryUpdate::Consume {
            slot: InventorySlot(30),
            charge: false
        }
    );
    worker.apply(update.clone());
    host.apply(update);
    assert_eq!(worker, host);
    assert!(!worker.items().contains_key(&InventorySlot(30)));
    assert!(!worker.stale());
    assert!(!worker.predicted()); // Only the consumed scroll's plain pickup is resolved.
    assert_eq!(
        tracker.reconcile(
            &worker,
            InventoryUpdate::Remove(InventorySlot(30)),
            std::time::Instant::now()
        ),
        InventoryUpdate::Remove(InventorySlot(30))
    );
}

#[test]
fn unrelated_replies_intervening_changes_and_unconfirmed_scribes_cannot_authorize_consumption() {
    for case in 0..7 {
        let mut inventory = scroll_on_cursor();
        let mut tracker = tracker(&inventory);
        match case {
            0 => tracker.observe(&confirmation(), false, std::time::Instant::now()),
            1 => tracker.observe(
                &SpellUpdate::Slot {
                    slot: 3,
                    spell_id: 73,
                    mode: 0,
                },
                true,
                std::time::Instant::now(),
            ),
            2 => tracker.observe(
                &SpellUpdate::Slot {
                    slot: 2,
                    spell_id: 74,
                    mode: 0,
                },
                true,
                std::time::Instant::now(),
            ),
            3 => tracker.observe(
                &SpellUpdate::Slot {
                    slot: 2,
                    spell_id: 73,
                    mode: 1,
                },
                true,
                std::time::Instant::now(),
            ),
            4 => {
                tracker.observe(&confirmation(), true, std::time::Instant::now());
                inventory.apply(InventoryUpdate::Invalidated);
            }
            5 => {
                tracker.observe(&confirmation(), true, std::time::Instant::now());
                let unrelated = InventoryUpdate::Remove(InventorySlot(29));
                assert_eq!(
                    tracker.reconcile(&inventory, unrelated.clone(), std::time::Instant::now()),
                    unrelated
                );
            }
            6 => {
                tracker.observe(&confirmation(), true, std::time::Instant::now());
                // Even a harmless-looking local round trip invalidates the receipt.
                inventory.apply(InventoryUpdate::Prediction(
                    inventory.items().values().cloned().collect(),
                ));
            }
            _ => unreachable!(),
        }
        let removal = InventoryUpdate::Remove(InventorySlot(30));
        assert_eq!(
            tracker.reconcile(&inventory, removal.clone(), std::time::Instant::now()),
            removal,
            "case {case}"
        );
    }
}

/// A scribe that timed out, after which the player put the scroll back
/// in the bag, and the server's late confirmation; with its instant.
fn late_answer() -> (Inventory, ScribeConsumption, std::time::Instant) {
    let mut inventory = scroll_on_cursor();
    let mut tracker = tracker(&inventory);
    tracker.timed_out(2, 73);
    let mut scroll = inventory.items()[&InventorySlot(30)].clone();
    scroll.slot = InventorySlot(22);
    inventory.apply(InventoryUpdate::Remove(InventorySlot(30)));
    inventory.apply(InventoryUpdate::Set(vec![scroll]));
    tracker.observe(&confirmation(), false, std::time::Instant::now());
    let confirmed = tracker.0.as_ref().and_then(|receipt| receipt.confirmed);
    (
        inventory,
        tracker,
        confirmed.expect("the late answer confirms"),
    )
}

#[test]
fn a_late_scribe_answer_passes_updates_that_leave_the_cursor_alone() {
    let (mut inventory, mut tracker, at) = late_answer();
    let now = at + std::time::Duration::from_secs(1);
    let elsewhere = inventory.items()[&InventorySlot(22)].clone();
    for unrelated in [
        InventoryUpdate::Set(vec![elsewhere]),
        InventoryUpdate::Remove(InventorySlot(29)),
        InventoryUpdate::Consume {
            slot: InventorySlot(23),
            charge: true,
        },
        InventoryUpdate::Used(InventorySlot(24)),
        InventoryUpdate::Deduct {
            slot: InventorySlot(25),
            quantity: 1,
        },
    ] {
        assert_eq!(
            tracker.reconcile(&inventory, unrelated.clone(), now),
            unrelated
        );
        assert!(tracker.awaiting_cursor(now), "{unrelated:?}");
    }
    let removal = InventoryUpdate::Remove(InventorySlot(30));
    let received = tracker.reconcile(&inventory, removal.clone(), now);
    assert_eq!(received, InventoryUpdate::Invalidated);
    // The receipt is spent: a second cursor removal is only a removal.
    assert_eq!(tracker.reconcile(&inventory, removal.clone(), now), removal);
    assert!(!tracker.awaiting_cursor(now));
    // Nothing mid-zone refreshes it on either generation; the next
    // zone-in's inventory does.
    inventory.apply(received);
    assert!(inventory.stale());
    inventory.apply(InventoryUpdate::Snapshot(
        inventory.items().values().cloned().collect(),
    ));
    assert!(!inventory.stale());
}

#[test]
fn anything_else_naming_the_cursor_or_resetting_the_model_ends_a_late_receipt() {
    let (inventory, _, _) = late_answer();
    let mut on_cursor = inventory.items()[&InventorySlot(22)].clone();
    on_cursor.slot = InventorySlot(30);
    for ending in [
        InventoryUpdate::Snapshot(inventory.items().values().cloned().collect()),
        InventoryUpdate::Invalidated,
        InventoryUpdate::Set(vec![on_cursor.clone()]),
        InventoryUpdate::Cursor(vec![on_cursor]),
        InventoryUpdate::Consume {
            slot: InventorySlot(30),
            charge: false,
        },
        InventoryUpdate::Settled,
    ] {
        let (inventory, mut tracker, at) = late_answer();
        assert_eq!(
            tracker.reconcile(&inventory, ending.clone(), at),
            ending,
            "passed through unchanged"
        );
        let removal = InventoryUpdate::Remove(InventorySlot(30));
        assert_eq!(
            tracker.reconcile(&inventory, removal.clone(), at),
            removal,
            "{ending:?}"
        );
    }
}

#[test]
fn a_late_receipt_ends_exactly_five_seconds_after_its_confirmation() {
    let removal = InventoryUpdate::Remove(InventorySlot(30));
    let unrelated = InventoryUpdate::Remove(InventorySlot(29));
    let before = |at: std::time::Instant| {
        (at + REMOVAL_WINDOW)
            .checked_sub(std::time::Duration::from_nanos(1))
            .unwrap()
    };
    // Just inside: kept across an unrelated update, and the removal
    // that follows is the scroll's.
    let (inventory, mut tracker, at) = late_answer();
    assert_eq!(
        tracker.reconcile(&inventory, unrelated.clone(), before(at)),
        unrelated
    );
    assert!(tracker.awaiting_cursor(before(at)));
    assert_eq!(
        tracker.reconcile(&inventory, removal.clone(), before(at)),
        InventoryUpdate::Invalidated
    );
    // At the instant: the receipt ends, and the hold with it.
    let (inventory, mut tracker, at) = late_answer();
    assert!(!tracker.awaiting_cursor(at + REMOVAL_WINDOW));
    assert_eq!(
        tracker.reconcile(&inventory, unrelated.clone(), at + REMOVAL_WINDOW),
        unrelated
    );
    assert_eq!(
        tracker.reconcile(&inventory, removal.clone(), before(at)),
        removal
    );
    let (inventory, mut tracker, at) = late_answer();
    assert_eq!(
        tracker.reconcile(&inventory, removal.clone(), at + REMOVAL_WINDOW),
        removal
    );
}

#[test]
fn a_timeout_releases_only_the_unanswered_scribes_own_custody() {
    let inventory = scroll_on_cursor();
    // Another scribe's timeout leaves this one's custody alone.
    let mut tracker = tracker(&inventory);
    tracker.timed_out(3, 73);
    tracker.timed_out(2, 74);
    assert!(tracker.unconfirmed());
    tracker.timed_out(2, 73);
    assert!(!tracker.unconfirmed());
    // A confirmed scribe awaiting its removal keeps its hold.
    let mut tracker = super::tests::tracker(&inventory);
    tracker.observe(&confirmation(), true, std::time::Instant::now());
    tracker.timed_out(2, 73);
    assert!(tracker.awaiting_cursor(std::time::Instant::now()));
    // A refusal does not drop a confirmed scribe's custody either.
    tracker.refused();
    assert!(tracker.awaiting_cursor(std::time::Instant::now()));
}

#[test]
fn a_cursor_stack_decrement_does_not_resolve_unconfirmed_scribe_custody() {
    let cursor = InventorySlot(30);
    let mut inventory = scroll_on_cursor();
    let mut stack = inventory.items()[&cursor].clone();
    stack.stack_count = Some(2);
    inventory.apply(InventoryUpdate::Snapshot(vec![stack]));
    let mut tracker = tracker(&inventory);
    let decrement = InventoryUpdate::Consume {
        slot: cursor,
        charge: false,
    };
    let received = tracker.reconcile(&inventory, decrement.clone(), std::time::Instant::now());
    assert_eq!(received, decrement);
    inventory.apply(received);
    assert_eq!(inventory.items()[&cursor].stack_count, Some(1));
    assert!(tracker.unconfirmed());

    let removal = InventoryUpdate::Remove(cursor);
    let received = tracker.reconcile(&inventory, removal.clone(), std::time::Instant::now());
    assert_eq!(received, removal);
    inventory.apply(received);
    assert!(!inventory.items().contains_key(&cursor));
    assert!(!tracker.unconfirmed());
}

#[test]
fn stacked_scrolls_and_containers_are_not_treated_as_single_consumed_scrolls() {
    for stack in [true, false] {
        let mut inventory = scroll_on_cursor();
        let mut item = inventory.items()[&InventorySlot(30)].clone();
        if stack {
            item.stack_count = Some(2);
        } else {
            item.bag_slots = 2;
        }
        inventory.apply(InventoryUpdate::Set(vec![item]));
        let mut tracker = tracker(&inventory);
        tracker.observe(&confirmation(), true, std::time::Instant::now());
        let removal = InventoryUpdate::Remove(InventorySlot(30));
        assert_eq!(
            tracker.reconcile(&inventory, removal.clone(), std::time::Instant::now()),
            removal
        );
    }
}
