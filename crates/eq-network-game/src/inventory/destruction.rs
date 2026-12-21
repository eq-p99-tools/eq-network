//! Explicit whole-cursor destruction; never a negative ordinary move slot.
use super::{Inventory, InventoryItem, InventorySlot, InventoryUpdate, MoveRules, BAG_SLOT_COUNT};
use crate::command::EncodedCommand;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(super) struct RemovedCursor {
    pub item: InventoryItem,
    pub origin: Option<InventorySlot>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct DestroyRoute {
    pub source: InventorySlot,
    pub item: InventoryItem,
    pub weight_uncertain_before: bool,
}
use anyhow::{ensure, Context, Error, Result};

/// Explicit intent bound to the exact current cursor and inventory revision.
/// Its stamp's time is the fresh confirmation, not when the dialog opened.
#[derive(Clone, Debug, PartialEq)]
pub struct InventoryDestroy {
    /// Inventory revision shown by the confirmation.
    pub revision: u64,
    /// Whole instance, including stack quantity, charges and container capacity.
    pub item: InventoryItem,
}

/// Titanium's explicit destroy sender: `MoveItem`, cursor, invalid destination,
/// zero count. Zero destroys the whole stack, not one unit. `DeleteItem` is a
/// different operation (unit consumption).
#[must_use]
pub fn titanium_destroy() -> EncodedCommand {
    let mut body = Vec::with_capacity(12);
    for word in [30_u32, u32::MAX, 0] {
        body.extend_from_slice(&word.to_le_bytes());
    }
    EncodedCommand {
        opcode: super::MOVE_OPCODE,
        body,
    }
}

impl Inventory {
    /// Retained removals are custody evidence, not a server receipt or action lock.
    #[must_use]
    pub fn destroyed_items_pending(&self) -> bool {
        !self.destroyed.is_empty()
    }

    /// Whether the current cursor has received custody, an ordinary policy-settled
    /// view, or a bounded whole pickup. Settlement is not server confirmation.
    #[must_use]
    pub fn cursor_destruction_custody_known(&self) -> bool {
        // Keep the existing ordinary settled-view permission. The checks below
        // grant only the additional before-settlement whole-pickup path.
        if !self.predicted() {
            return true;
        }
        self.stack_weight
            .as_ref()
            .is_none_or(|bound| !bound.active())
            && !self.cursor_projection_blocked
            && !self.handoff_returns_unsettled()
            && !self.station_moves_unconfirmed()
            && !self.bandage_stock_pending()
            && !self.ground_drop_projected()
            && !self.bandage_stock_uncertain(InventorySlot::CURSOR)
            && !self.destruction_contents_unresolved(InventorySlot::CURSOR)
            && (!self.predicted()
                || self.custody_known(InventorySlot::CURSOR)
                || self.destroy_received_cursor
                || self.destroy_route.as_ref().is_some_and(|route| {
                    self.items.get(&InventorySlot::CURSOR) == Some(&route.item)
                }))
    }

    fn destruction_contents_unresolved(&self, root: InventorySlot) -> bool {
        self.unconfirmed
            .keys()
            .any(|slot| slot.parent().is_some_and(|(parent, _)| parent == root))
    }

    pub(super) fn next_destroy_route(
        &self,
        next: &BTreeMap<InventorySlot, InventoryItem>,
        changed: &BTreeSet<InventorySlot>,
    ) -> Option<DestroyRoute> {
        let cursor = InventorySlot::CURSOR;
        if !changed.contains(&cursor) {
            return self.destroy_route.clone();
        }
        if changed.len() != 2
            || self.items.contains_key(&cursor)
            || self.stale()
            || self
                .stack_weight
                .as_ref()
                .is_some_and(crate::inventory::stack_weight::StackWeightBound::active)
            || self.cursor_projection_blocked
            || self.handoff_returns_unsettled()
            || self.station_moves_unconfirmed()
            || self.ground_drop_projected()
            || self.bandage_stock_pending()
            || !self.queued.is_empty()
        {
            return None;
        }
        let source = *changed.iter().find(|slot| **slot != cursor)?;
        if !source.is_carried()
            || !self.custody_known(source)
            || self.destruction_contents_unresolved(source)
            || self
                .items
                .keys()
                .any(|slot| slot.parent().is_some_and(|(parent, _)| parent == source))
        {
            return None;
        }
        let mut item = self.items.get(&source)?.clone();
        item.slot = cursor;
        if next.contains_key(&source)
            || next.get(&cursor) != Some(&item)
            || item.bag_slots > BAG_SLOT_COUNT
            || next.keys().any(|slot| slot.is_in_cursor_bag())
        {
            return None;
        }
        Some(DestroyRoute {
            source,
            item,
            weight_uncertain_before: self.weight_history_uncertain,
        })
    }

    pub(super) fn retain_destroy_route(
        &mut self,
        mut destroy_route: Option<DestroyRoute>,
        changed: &BTreeSet<InventorySlot>,
        preserved: bool,
    ) -> Option<DestroyRoute> {
        if !changed.contains(&InventorySlot::CURSOR) && !preserved {
            destroy_route = None;
        }
        if !self.destroyed.is_empty()
            && changed.iter().any(|slot| {
                self.destroyed
                    .iter()
                    .any(|removed| removed.origin == Some(*slot))
                    && destroy_route
                        .as_ref()
                        .is_none_or(|route| route.source != *slot)
            })
        {
            self.weight_history_uncertain = true;
            destroy_route = None;
        }
        destroy_route
    }

    pub(super) fn finish_destroy_prediction(
        &mut self,
        destroy_route: Option<DestroyRoute>,
        bounded_destroy_pickup: bool,
        cursor_changed: bool,
    ) {
        if bounded_destroy_pickup {
            if let Some(route) = &destroy_route {
                self.weight_history_uncertain = route.weight_uncertain_before;
            }
        }
        if cursor_changed {
            self.destroy_received_cursor = false;
        }
        self.destroy_route = destroy_route;
    }

    /// A partial slot-only reduction cannot identify a newer cursor occurrence.
    /// Return true when it must be withheld from the successor item.
    pub(super) fn observe_destruction(&mut self, update: &InventoryUpdate) -> bool {
        let cursor = InventorySlot::CURSOR;
        let reduction = match update {
            InventoryUpdate::Remove(slot)
            | InventoryUpdate::Used(slot)
            | InventoryUpdate::Unknown(slot)
            | InventoryUpdate::Deduct { slot, .. }
            | InventoryUpdate::Consume { slot, .. } => *slot == cursor || slot.is_in_cursor_bag(),
            _ => false,
        };
        if reduction && !self.destroyed.is_empty() && self.items.contains_key(&cursor) {
            self.stale = true;
            self.destroy_route = None;
            self.destroy_received_cursor = false;
            return true;
        }
        // A receipt can add uncertainty after this pickup's weight preimage.
        // Never use the older preimage to clear the newer history.
        if !matches!(
            update,
            InventoryUpdate::Prediction(_)
                | InventoryUpdate::DestroyCursor
                | InventoryUpdate::Settled
                | InventoryUpdate::LocalReplica(_)
        ) {
            self.destroy_route = None;
        }
        match update {
            InventoryUpdate::Set(items)
                if items.first().is_some_and(|item| item.slot == cursor) =>
            {
                self.destroy_route = None;
                self.destroy_received_cursor = true;
            }
            InventoryUpdate::Cursor(_) if !self.items.contains_key(&cursor) => {
                self.destroy_route = None;
                self.destroy_received_cursor = true;
            }
            InventoryUpdate::Set(items)
                if self.destroy_route.as_ref().is_some_and(|route| {
                    items.first().is_some_and(|item| item.slot == route.source)
                }) =>
            {
                self.destroy_route = None;
            }
            InventoryUpdate::Invalidated => {
                self.destroy_route = None;
                self.destroy_received_cursor = false;
            }
            _ => (),
        }
        false
    }

    pub(super) fn destruction_rebases(&self, slot: InventorySlot) -> bool {
        (!self.destroyed.is_empty() && slot == InventorySlot::CURSOR)
            || self
                .destroyed
                .iter()
                .any(|removed| removed.origin == Some(slot))
            || (!self.destroyed.is_empty()
                && self
                    .destroy_route
                    .as_ref()
                    .is_some_and(|route| route.source == slot))
    }

    /// Projects only after successful submission; preserve mass separately.
    pub(super) fn predict_destruction(&mut self) {
        let Some(item) = self.items.get(&InventorySlot::CURSOR).cloned() else {
            self.stale = true;
            return;
        };
        let next = self
            .items
            .values()
            .filter(|item| item.slot != InventorySlot::CURSOR && !item.slot.is_in_cursor_bag())
            .cloned()
            .collect();
        let route = self.destroy_route.take();
        let uncertain = route
            .as_ref()
            .map_or(self.weight_history_uncertain, |route| {
                route.weight_uncertain_before
            });
        let origin = route.map(|route| route.source);
        self.predict(next);
        self.weight_history_uncertain = uncertain;
        self.destroyed.push(RemovedCursor { item, origin });
    }

    /// Checks one explicit whole current cursor, including a whole ordered
    /// pickup from a received carried slot. Earlier removals retain their mass.
    ///
    /// # Errors
    /// Refuses unavailable state, replacement/quantity changes, unsupported
    /// providers and populated containers. No packet or local change is made.
    pub fn plan_destroy(
        &self,
        rules: MoveRules,
        request: &InventoryDestroy,
    ) -> Result<InventoryUpdate> {
        ensure!(
            rules.supports_cursor_destruction(),
            "Item destruction is unavailable for this server"
        );
        ensure!(
            self.received() && !self.stale(),
            "Wait for a current inventory snapshot"
        );
        ensure!(
            self.cursor_destruction_custody_known(),
            "The current cursor has unresolved inventory custody"
        );
        ensure!(
            self.destroyed.len() < 1024,
            "Too many unresolved cursor removals"
        );
        ensure!(
            self.revision() == request.revision,
            "Inventory changed; select Destroy again"
        );
        let item = self
            .usable(InventorySlot::CURSOR)
            .map_err(Error::msg)?
            .context("The cursor is empty")?;
        ensure!(
            request.item.slot == InventorySlot::CURSOR && *item == request.item,
            "The cursor item changed; select Destroy again"
        );
        ensure!(
            item.stack_count
                .is_none_or(|count| count > 0 && count <= item.rules.stack_size),
            "The cursor stack quantity is unavailable"
        );
        ensure!(
            item.bag_slots <= BAG_SLOT_COUNT
                && !self.items().keys().any(|slot| slot.is_in_cursor_bag()),
            "Empty the cursor container before destroying it"
        );
        Ok(InventoryUpdate::DestroyCursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        inventory::{ItemActivation, ItemPlacement},
        items::ItemDetails,
        GameDialect,
    };

    fn item() -> InventoryItem {
        InventoryItem {
            activation: ItemActivation::default(),
            scroll_spell: None,
            book: None,
            slot: InventorySlot::CURSOR,
            stack_count: Some(7),
            charges: 7,
            bag_slots: 0,
            augments: Default::default(),
            rules: ItemPlacement {
                stack_size: 20,
                ..Default::default()
            },
            details: ItemDetails {
                base_held_model: None,
                equipment: None,
                bonuses: None,
                id: 42,
                name: "Disposable fixture".into(),
                lore: String::new(),
                weight_tenths: 15,
                slots: 0,
                classes: 0,
                races: 0,
                flags: Vec::new(),
                stats: Vec::new(),
                price: None,
                icon: None,
            },
        }
    }

    fn fixture(item: InventoryItem) -> (Inventory, InventoryDestroy) {
        let mut inventory = Inventory::default();
        inventory.apply(InventoryUpdate::Snapshot(vec![item.clone()]));
        let request = InventoryDestroy {
            revision: inventory.revision(),
            item,
        };
        (inventory, request)
    }

    fn pickup(inventory: &mut Inventory, from: i32) {
        relocate(inventory, from, 30);
    }

    fn relocate(inventory: &mut Inventory, from: i32, to: i32) {
        let request = super::super::InventoryMove {
            revision: inventory.revision(),
            sequence: None,
            from: InventorySlot(from),
            to: InventorySlot(to),
            quantity: super::super::MoveQuantity::Whole,
        };
        let actor = super::super::InventoryActor {
            bank_access: false,
            class: Some(1),
            deity: None,
            dual_wield: None,
            race: 1,
            level: 60,
            trade_slots: 0,
            trade_no_drop: false,
            world_container: false,
        };
        let update = inventory
            .plan_move_for(MoveRules::EqEmu, &request, actor)
            .unwrap();
        inventory.apply(update);
    }

    fn destroy_current(inventory: &mut Inventory) {
        let request = InventoryDestroy {
            revision: inventory.revision(),
            item: inventory.items()[&InventorySlot::CURSOR].clone(),
        };
        let update = inventory.plan_destroy(MoveRules::EqEmu, &request).unwrap();
        inventory.apply(update);
    }

    #[test]
    fn two_ordered_whole_pickups_can_be_destroyed_before_settlement_without_losing_mass() {
        for kind in 0..3 {
            let mut first = item();
            first.slot = InventorySlot(23);
            first.details.weight_tenths = 17;
            let mut second = first.clone();
            second.slot = InventorySlot(24);
            second.details.weight_tenths = 29;
            if kind == 0 {
                first.stack_count = None;
                second.stack_count = None;
            } else if kind == 2 {
                first.stack_count = None;
                second.stack_count = None;
                first.bag_slots = 4;
                second.bag_slots = 4;
            }
            let mut inventory = Inventory::default();
            inventory.apply(InventoryUpdate::Snapshot(vec![first, second]));
            for from in [23, 24] {
                pickup(&mut inventory, from);
                assert_eq!(
                    inventory.carried_weight_tenths(GameDialect::Titanium, 0),
                    Ok(46)
                );
                destroy_current(&mut inventory);
                assert!(!inventory.items().contains_key(&InventorySlot::CURSOR));
                assert!(inventory.predicted());
                assert_eq!(
                    inventory.carried_weight_tenths(GameDialect::Titanium, 0),
                    Ok(46)
                );
            }
            inventory.apply(InventoryUpdate::Settled);
            assert_eq!(
                inventory.carried_weight_tenths(GameDialect::Titanium, 0),
                Ok(0)
            );
            assert!(!inventory.predicted());
        }
    }

    #[test]
    fn an_unversioned_removal_does_not_cover_every_outstanding_destroy() {
        let mut first = item();
        first.details.weight_tenths = 17;
        let mut second = first.clone();
        second.details.weight_tenths = 29;
        let (mut inventory, _) = fixture(first);
        destroy_current(&mut inventory);
        inventory.apply(InventoryUpdate::Cursor(vec![second]));
        destroy_current(&mut inventory);
        inventory.apply(InventoryUpdate::Remove(InventorySlot::CURSOR));
        assert!(inventory.predicted());
        assert!(inventory
            .carried_weight_tenths(GameDialect::Titanium, 0)
            .is_ok_and(|mass| mass >= 29));
        inventory.apply(InventoryUpdate::Settled);
        assert_eq!(
            inventory.carried_weight_tenths(GameDialect::Titanium, 0),
            Ok(0)
        );
    }

    #[test]
    fn cursor_reductions_preserve_a_successor_and_replica_keeps_all_removal_history() {
        for update in [
            InventoryUpdate::Remove(InventorySlot::CURSOR),
            InventoryUpdate::Used(InventorySlot::CURSOR),
            InventoryUpdate::Deduct {
                slot: InventorySlot::CURSOR,
                quantity: 1,
            },
        ] {
            let (mut inventory, _) = fixture(item());
            destroy_current(&mut inventory);
            let mut successor = item();
            successor.details.id += 1;
            inventory.apply(InventoryUpdate::Cursor(vec![successor.clone()]));
            let mut replica = Inventory::default();
            for message in inventory.admission_updates() {
                replica.apply(message);
            }
            assert_eq!(replica, inventory);
            inventory.apply(update);
            assert!(inventory.stale());
            assert!(inventory.destroyed_items_pending());
            assert_eq!(inventory.items()[&InventorySlot::CURSOR], successor);
        }
    }

    #[test]
    fn a_removed_augmented_instance_never_becomes_a_lighter_known_weight() {
        let mut item = item();
        item.augments[0] = Some(99);
        let (mut inventory, _) = fixture(item);
        destroy_current(&mut inventory);
        assert_eq!(
            inventory.carried_weight_tenths(GameDialect::Titanium, 0),
            Err(super::super::WeightUnavailable::Augments)
        );
    }

    #[test]
    fn reduction_bag_pickups_retain_raw_removed_mass_and_coins_once() {
        let mut bag = item();
        bag.slot = InventorySlot(22);
        bag.stack_count = None;
        bag.bag_slots = 4;
        bag.details.weight_tenths = 0;
        bag.rules.bag_weight_reduction = 80;
        let mut first = item();
        first.slot = InventorySlot(251);
        first.details.weight_tenths = 50;
        first.rules.ground_drop_serial = None;
        let mut second = first.clone();
        second.slot = InventorySlot(252);
        second.details.weight_tenths = 70;
        let mut inventory = Inventory::default();
        inventory.apply(InventoryUpdate::Snapshot(vec![bag, first, second]));
        assert_eq!(
            inventory.carried_weight_tenths(GameDialect::Titanium, 40),
            Ok(34)
        );
        for (source, mass) in [(251, 74), (252, 130)] {
            pickup(&mut inventory, source);
            destroy_current(&mut inventory);
            assert_eq!(
                inventory.carried_weight_tenths(GameDialect::Titanium, 40),
                Ok(mass)
            );
        }
        inventory.apply(InventoryUpdate::Settled);
        assert_eq!(
            inventory.carried_weight_tenths(GameDialect::Titanium, 40),
            Ok(10)
        );
    }

    #[test]
    fn waiting_for_ordinary_settlement_does_not_strand_the_picked_up_cursor() {
        let mut item = item();
        item.slot = InventorySlot(23);
        let mut inventory = Inventory::default();
        inventory.apply(InventoryUpdate::Snapshot(vec![item]));
        pickup(&mut inventory, 23);
        inventory.apply(InventoryUpdate::Settled);
        assert!(
            !inventory.custody_known(InventorySlot::CURSOR),
            "settlement is not a receipt"
        );
        destroy_current(&mut inventory);
        assert!(!inventory.items().contains_key(&InventorySlot::CURSOR));
        assert!(inventory.destroyed_items_pending());
    }

    #[test]
    fn a_projected_empty_bag_does_not_prove_its_moved_out_contents_are_gone() {
        let mut bag = item();
        bag.slot = InventorySlot(22);
        bag.stack_count = None;
        bag.bag_slots = 4;
        let mut child = item();
        child.slot = InventorySlot(251);
        let mut inventory = Inventory::default();
        inventory.apply(InventoryUpdate::Snapshot(vec![bag, child.clone()]));
        relocate(&mut inventory, child.slot.0, 30);
        relocate(&mut inventory, 30, 24);
        pickup(&mut inventory, 22);
        let request = InventoryDestroy {
            revision: inventory.revision(),
            item: inventory.items()[&InventorySlot::CURSOR].clone(),
        };
        assert!(inventory.plan_destroy(MoveRules::EqEmu, &request).is_err());
    }

    #[test]
    fn later_receipt_cannot_erase_an_independent_stack_history_through_destroy() {
        use std::num::NonZeroU32;
        let mut stack = item();
        stack.slot = InventorySlot(22);
        stack.stack_count = Some(10);
        stack.details.equipment = Some(crate::items::EquipmentRules::default());
        stack.details.bonuses = Some(crate::items::ItemBonuses::default());
        let mut candidate = stack.clone();
        candidate.slot = InventorySlot(24);
        candidate.stack_count = None;
        candidate.details.id += 1;
        let actor = super::super::InventoryActor {
            bank_access: false,
            class: Some(1),
            deity: None,
            dual_wield: None,
            race: 1,
            level: 60,
            trade_slots: 0,
            trade_no_drop: false,
            world_container: false,
        };
        let mut inventory = Inventory::default();
        inventory.apply(InventoryUpdate::Snapshot(vec![stack, candidate]));
        for (from, to, quantity) in [
            (
                22,
                30,
                super::super::MoveQuantity::Count(NonZeroU32::new(5).unwrap()),
            ),
            (30, 23, super::super::MoveQuantity::Whole),
            (23, 30, super::super::MoveQuantity::Whole),
            (
                30,
                22,
                super::super::MoveQuantity::Count(NonZeroU32::new(5).unwrap()),
            ),
        ] {
            let request = super::super::InventoryMove {
                revision: inventory.revision(),
                sequence: None,
                from: InventorySlot(from),
                to: InventorySlot(to),
                quantity,
            };
            let update = inventory
                .plan_move_for(MoveRules::EqEmu, &request, actor)
                .unwrap();
            inventory.apply(update);
        }
        assert!(inventory
            .stack_weight
            .as_ref()
            .is_some_and(crate::inventory::stack_weight::StackWeightBound::active));
        pickup(&mut inventory, 24);
        let received = inventory.items()[&InventorySlot(22)].clone();
        inventory.apply(InventoryUpdate::Set(vec![received]));
        let request = InventoryDestroy {
            revision: inventory.revision(),
            item: inventory.items()[&InventorySlot::CURSOR].clone(),
        };
        assert!(inventory.plan_destroy(MoveRules::EqEmu, &request).is_err());
        assert_eq!(
            inventory.carried_weight_tenths(GameDialect::Titanium, 0),
            Err(super::super::WeightUnavailable::Prediction)
        );
    }

    #[test]
    fn a_late_cursor_child_reduction_preserves_the_new_containers_contents() {
        let (mut inventory, _) = fixture(item());
        destroy_current(&mut inventory);
        let mut bag = item();
        bag.stack_count = None;
        bag.bag_slots = 4;
        let mut child = item();
        child.slot = InventorySlot(331);
        inventory.apply(InventoryUpdate::Cursor(vec![bag, child.clone()]));
        inventory.apply(InventoryUpdate::Deduct {
            slot: child.slot,
            quantity: 1,
        });
        assert!(inventory.stale());
        assert_eq!(inventory.items()[&child.slot], child);
        assert!(inventory.destroyed_items_pending());
    }

    #[test]
    fn destruction_encodes_whole_cursor_without_exposing_a_negative_move_slot() {
        let packet = titanium_destroy();
        assert_eq!(packet.opcode, 0x420f);
        assert_eq!(packet.body, [30, 0, 0, 0, 255, 255, 255, 255, 0, 0, 0, 0]);
        assert!(super::super::titanium_move(
            InventorySlot::CURSOR,
            InventorySlot(-1),
            super::super::MoveQuantity::Whole
        )
        .is_err());
        let (inventory, request) = fixture(item());
        assert_eq!(
            inventory.plan_destroy(MoveRules::EqEmu, &request).unwrap(),
            InventoryUpdate::DestroyCursor
        );
        assert_eq!(
            inventory.items()[&InventorySlot::CURSOR].stack_count,
            Some(7)
        );
    }

    #[test]
    fn changed_quantity_replacement_revision_and_unsupported_rules_refuse() {
        let (mut inventory, request) = fixture(item());
        for rules in [MoveRules::Takp, MoveRules::Quarm] {
            assert!(inventory.plan_destroy(rules, &request).is_err());
        }
        let mut changed = request.clone();
        changed.item.stack_count = Some(6);
        assert!(inventory.plan_destroy(MoveRules::EqEmu, &changed).is_err());
        inventory.apply(InventoryUpdate::Set(vec![request.item.clone()]));
        assert!(inventory.plan_destroy(MoveRules::EqEmu, &request).is_err());
        changed.revision = inventory.revision();
        changed.item = request.item.clone();
        inventory.apply(InventoryUpdate::Invalidated);
        assert!(inventory.plan_destroy(MoveRules::EqEmu, &changed).is_err());
    }

    #[test]
    fn containers_need_empty_contents_and_a_plan_does_not_consume_the_queue() {
        let mut bag = item();
        bag.stack_count = None;
        bag.bag_slots = 4;
        let (mut inventory, mut request) = fixture(bag);
        assert!(inventory.plan_destroy(MoveRules::EqEmu, &request).is_ok());
        let mut content = item();
        content.slot = InventorySlot(331);
        inventory.apply(InventoryUpdate::Set(vec![content]));
        request.revision = inventory.revision();
        assert!(inventory.plan_destroy(MoveRules::EqEmu, &request).is_err());
        let (mut inventory, mut request) = fixture(item());
        inventory.apply(InventoryUpdate::Cursor(vec![item()]));
        request.revision = inventory.revision();
        assert_eq!(
            inventory.plan_destroy(MoveRules::EqEmu, &request).unwrap(),
            InventoryUpdate::DestroyCursor
        );
        assert_eq!(inventory.items()[&InventorySlot::CURSOR], request.item);
        assert_eq!(inventory.queued().count(), 1);
    }

    #[test]
    fn the_refusal_window_settles_a_destroy_as_a_received_removal_does() {
        // `EQEmu` deletes a destroyed cursor item without a record, so the
        // refusal window, like a covering removal, ends the prediction and
        // lets the next destroy through.
        let (mut inventory, request) = fixture(item());
        inventory.apply(inventory.plan_destroy(MoveRules::EqEmu, &request).unwrap());
        assert!(!inventory.items().contains_key(&InventorySlot::CURSOR));
        assert!(inventory.predicted());
        assert!(inventory.has_settleable_moves());
        assert!(inventory.carried_weight_is_conservative());
        assert_eq!(
            inventory.carried_weight_tenths(GameDialect::Titanium, 0),
            Ok(15)
        );
        assert!(inventory.plan_destroy(MoveRules::EqEmu, &request).is_err());
        inventory.apply(InventoryUpdate::Settled);
        assert!(!inventory.predicted());
        assert!(!inventory.has_settleable_moves());
        assert!(!inventory.carried_weight_is_conservative());
        assert_eq!(inventory.prediction_origins().count(), 0);
        assert_eq!(
            inventory.carried_weight_tenths(GameDialect::Titanium, 0),
            Ok(0)
        );
        // A second item on the cursor can be destroyed at once.
        inventory.apply(InventoryUpdate::Cursor(vec![item()]));
        let second = InventoryDestroy {
            revision: inventory.revision(),
            ..request.clone()
        };
        assert_eq!(
            inventory.plan_destroy(MoveRules::EqEmu, &second).unwrap(),
            InventoryUpdate::DestroyCursor
        );

        let (mut inventory, request) = fixture(item());
        inventory.apply(inventory.plan_destroy(MoveRules::EqEmu, &request).unwrap());
        inventory.apply(InventoryUpdate::Remove(InventorySlot::CURSOR));
        assert!(!inventory.predicted());
        assert_eq!(
            inventory.carried_weight_tenths(GameDialect::Titanium, 0),
            Ok(0)
        );
    }

    #[test]
    fn correction_restores_item_and_late_unversioned_removal_cannot_delete_new_arrival() {
        let (mut inventory, request) = fixture(item());
        inventory.apply(inventory.plan_destroy(MoveRules::EqEmu, &request).unwrap());
        inventory.apply(InventoryUpdate::Set(vec![item()]));
        assert!(inventory.predicted());
        assert!(inventory.destroyed_items_pending());
        assert_eq!(
            inventory.items()[&InventorySlot::CURSOR].stack_count,
            Some(7)
        );
        let (mut inventory, request) = fixture(item());
        inventory.apply(inventory.plan_destroy(MoveRules::EqEmu, &request).unwrap());
        let mut arrival = item();
        arrival.details.id = 99;
        inventory.apply(InventoryUpdate::Cursor(vec![arrival.clone()]));
        inventory.apply(InventoryUpdate::Remove(InventorySlot::CURSOR));
        assert!(inventory.stale());
        assert_eq!(inventory.items()[&InventorySlot::CURSOR], arrival);
        inventory.apply(InventoryUpdate::Snapshot(vec![arrival]));
        assert!(!inventory.stale());
        assert!(!inventory.predicted());
    }
    mod queued;
}
