//! An explicit Titanium cursor drop, distinct from an inventory move.
use super::{Inventory, InventoryItem, InventorySlot, InventoryUpdate};
use crate::command::EncodedCommand;
use anyhow::{ensure, Context, Result};
use serde::{ser::SerializeSeq, Serialize, Serializer};
use std::{collections::BTreeMap, num::NonZeroU32};

/// A drop bound to the actor, revision and observed cursor instance. Its
/// stamp names the admission and when the request was made.
#[derive(Clone, Debug, PartialEq)]
pub struct InventoryDrop {
    /// Actor's own spawn ID in this admission.
    pub own_id: u16,
    /// Inventory revision seen by the caller.
    pub revision: u64,
    /// The whole observed item or stack, including its instance serial. A
    /// container goes with everything the revision holds in it.
    pub item: InventoryItem,
}

/// What on the cursor the server's definitions keep from being dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoDrop {
    /// The cursor item itself.
    Item,
    /// Something in the container on the cursor.
    Contents,
}

/// Explicit local projection tied to the submitted inventory and instance.
/// No elapsed refusal window acknowledges this removal. The item seen lying on
/// the ground ends only its weight ([`InventoryUpdate::GroundDropLanded`]).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct InventoryDropProjection {
    /// Inventory revision at submission.
    pub revision: u64,
    /// Exact item submitted, retaining its verified instance and whole mass.
    pub item: Box<InventoryItem>,
}

impl From<&InventoryDrop> for InventoryDropProjection {
    fn from(request: &InventoryDrop) -> Self {
        Self {
            revision: request.revision,
            item: Box::new(request.item.clone()),
        }
    }
}

/// Diagnostic records are a sequence; compound identity keys are not JSON keys.
pub(super) fn serialize_drop_mass<S: Serializer>(
    drop_mass: &BTreeMap<(u32, NonZeroU32), InventoryItem>,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    let mut records = serializer.serialize_seq(Some(drop_mass.len()))?;
    for item in drop_mass.values() {
        records.serialize_element(item)?;
    }
    records.end()
}

/// Titanium `eqgame.exe` 0x497bc0 and 0x4bd379 send `OP_GroundSpawn` with
/// an empty body. The server supplies the item, object ID and position.
#[must_use]
pub fn titanium_ground_drop() -> EncodedCommand {
    EncodedCommand {
        opcode: crate::objects::SPAWN_OPCODE,
        body: Vec::new(),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum CursorBasis {
    #[default]
    Unknown,
    Empty,
    Item(NonZeroU32),
}

/// Slot-only mutations cannot identify the instance after a projected drop.
pub(super) fn unidentified_cursor_mutation(update: &InventoryUpdate) -> bool {
    match update {
        InventoryUpdate::Remove(slot)
        | InventoryUpdate::Used(slot)
        | InventoryUpdate::Unknown(slot)
        | InventoryUpdate::Consume { slot, .. }
        | InventoryUpdate::Deduct { slot, .. } => {
            *slot == InventorySlot::CURSOR || slot.is_in_cursor_bag()
        }
        _ => false,
    }
}

impl Inventory {
    /// Locally removes only the submitted instance. A newer received cursor
    /// record wins, including a same-instance refusal, without a retry.
    pub(super) fn project_ground_drop(&mut self, projection: InventoryDropProjection) {
        if self.cursor_revision > projection.revision {
            return;
        }
        let item = *projection.item;
        let Some(serial) = item.rules.ground_drop_serial else {
            self.stale = true;
            return;
        };
        if item.slot != InventorySlot::CURSOR || item.augmented() {
            self.stale = true;
            return;
        }
        self.drop_projection_revision = Some(projection.revision);
        let matches = self
            .items
            .get(&InventorySlot::CURSOR)
            .is_some_and(|current| {
                current.rules.ground_drop_serial == Some(serial)
                    && InventoryItem::same_slot_contents(Some(current), Some(&item))
            });
        if matches {
            self.retain_cursor_group();
        } else {
            // What a container held is only known while it is on the cursor.
            self.drop_mass_unknown |= item.bag_slots != 0;
            self.retain_drop_mass(item);
        }
        if matches {
            self.remove(InventorySlot::CURSOR);
            self.projected_custody
                .entry(InventorySlot::CURSOR)
                .or_default()
                .cursor = true;
            self.drop_cursor = CursorBasis::Empty;
        }
    }

    /// An uncertain transport result retains removal and withdraws readiness.
    pub(super) fn project_uncertain_drop(&mut self, projection: InventoryDropProjection) {
        self.project_ground_drop(projection);
        self.stale = true;
    }

    /// The contents of the container on the cursor, in every place it has,
    /// past its size too (`MoveRules::bag_places`).
    fn cursor_contents(&self) -> impl Iterator<Item = &InventoryItem> {
        self.items().values().filter(|i| i.slot.is_in_cursor_bag())
    }

    /// Retains the cursor item and what it holds, each at the weight it
    /// adds there, so that removing the group leaves the bound as it was.
    fn retain_cursor_group(&mut self) {
        let Some(root) = self.items().get(&InventorySlot::CURSOR).cloned() else {
            return;
        };
        let reduction = u32::from(root.rules.bag_weight_reduction.min(100));
        let mut group: Vec<_> = self.cursor_contents().cloned().collect();
        for item in &mut group {
            item.details.weight_tenths -= item.details.weight_tenths * reduction / 100;
        }
        group.push(root);
        for item in group {
            self.retain_drop_mass(item);
        }
    }

    /// Include a whole locally removed instance once, at its heaviest known
    /// mass. Unknown identities cannot establish a reusable finite bound.
    fn retain_drop_mass(&mut self, item: InventoryItem) {
        let Some(serial) = item.rules.ground_drop_serial else {
            self.drop_mass_unknown = true;
            return;
        };
        let key = (item.details.id, serial);
        if item.augmented() || self.drop_mass.len() >= 1024 && !self.drop_mass.contains_key(&key) {
            self.drop_mass_unknown = true;
            return;
        }
        self.drop_mass
            .entry(key)
            .and_modify(|old| {
                if old.details.weight_tenths < item.details.weight_tenths {
                    *old = item.clone();
                }
            })
            .or_insert(item);
    }

    /// A later received cursor can still be queued on the server. Moving or
    /// replacing its projected copy does not prove that its mass left carried
    /// inventory. Exact received identity coverage below retires that mass.
    pub(super) fn retain_cursor_mass_before_change(&mut self, update: &InventoryUpdate) {
        if !self.ground_drop_projected() {
            return;
        }
        let Some(current) = self.items.get(&InventorySlot::CURSOR) else {
            return;
        };
        let changing = match update {
            InventoryUpdate::Set(items) => items
                .first()
                .is_some_and(|item| item.slot == InventorySlot::CURSOR),
            InventoryUpdate::Prediction(items) => {
                let next = items.iter().find(|item| item.slot == InventorySlot::CURSOR);
                next.is_none_or(|item| {
                    item.rules.ground_drop_serial != current.rules.ground_drop_serial
                }) || !InventoryItem::same_slot_contents(Some(current), next)
            }
            _ => false,
        };
        if changing {
            self.retain_cursor_group();
        }
    }

    /// A limbo arrival can still be queued on the server after a drop. A later
    /// destruction must retain its mass beyond ordinary local settlement.
    pub(super) fn destroy_with_drop_mass(&mut self) {
        if self.ground_drop_projected() {
            self.retain_cursor_group();
        }
        self.predict_destruction();
    }

    /// A received definition of the same instance replaces its shadow mass.
    /// A queued limbo arrival is not yet a counted carried slot.
    pub(super) fn cover_drop_mass_instances(&mut self, update: &InventoryUpdate) {
        if self.ground_drop_projected() {
            if let InventoryUpdate::Cursor(items) | InventoryUpdate::Set(items) = update {
                if items
                    .first()
                    .is_some_and(|item| item.slot == InventorySlot::CURSOR)
                {
                    let slots: std::collections::BTreeSet<_> =
                        items.iter().map(|item| item.slot).collect();
                    if slots.len() != items.len()
                        || items
                            .iter()
                            .skip(1)
                            .any(|item| !item.slot.is_in_cursor_bag())
                    {
                        self.drop_mass_unknown = true;
                        return;
                    }
                }
            }
        }
        let items = match update {
            InventoryUpdate::Set(items) => items,
            InventoryUpdate::Cursor(items) if !self.items.contains_key(&InventorySlot::CURSOR) => {
                items
            }
            _ => return,
        };
        for item in items {
            if let Some(serial) = item.rules.ground_drop_serial {
                self.drop_mass.remove(&(item.details.id, serial));
            }
        }
    }

    /// Whether this update establishes an explicit received or local cursor
    /// identity. Local movement does not become a received acknowledgment.
    pub(super) fn observe_drop_cursor(&mut self, update: &InventoryUpdate) -> bool {
        let cursor = InventorySlot::CURSOR;
        match update {
            InventoryUpdate::Snapshot(_) => true,
            InventoryUpdate::Prediction(items) => {
                let before = self.items().get(&cursor);
                let after = items.iter().find(|item| item.slot == cursor);
                let serial = |item: Option<&InventoryItem>| {
                    item.and_then(|item| item.rules.ground_drop_serial)
                };
                if self.cursor_revision != 0 || serial(before).is_some() || serial(after).is_some()
                {
                    return true;
                }
                // Preserve the previous conservative basis for inventories
                // without a verified drop instance, including EQMac inputs.
                if serial(before) != serial(after)
                    || !InventoryItem::same_slot_contents(before, after)
                {
                    self.drop_cursor = CursorBasis::Unknown;
                }
                false
            }
            InventoryUpdate::Set(items) => items.first().is_some_and(|item| item.slot == cursor),
            InventoryUpdate::Remove(slot) => *slot == cursor,
            InventoryUpdate::Cursor(_) => {
                self.drop_cursor == CursorBasis::Empty && !self.items().contains_key(&cursor)
            }
            // A destroy is this side's own act, as a drop is: what it leaves
            // is known. No drop goes before its refusal window ends, as it
            // is a prediction until then ([`Inventory::predicted`]), and a
            // refused one comes back as a received record.
            InventoryUpdate::DestroyCursor => {
                self.drop_cursor = CursorBasis::Unknown;
                true
            }
            InventoryUpdate::Invalidated => {
                self.drop_cursor = CursorBasis::Unknown;
                false
            }
            InventoryUpdate::Consume { slot, .. }
            | InventoryUpdate::Used(slot)
            | InventoryUpdate::Unknown(slot)
            | InventoryUpdate::Deduct { slot, .. }
                if *slot == cursor =>
            {
                self.drop_cursor = CursorBasis::Unknown;
                false
            }
            _ => false,
        }
    }

    /// Records the identified local or received cursor after queue promotion.
    pub(super) fn record_drop_cursor(&mut self) {
        self.drop_cursor = match self.items().get(&InventorySlot::CURSOR) {
            None => CursorBasis::Empty,
            Some(item) => item
                .rules
                .ground_drop_serial
                .map_or(CursorBasis::Unknown, CursorBasis::Item),
        };
    }

    /// Whether the cursor item, or something it holds, is known to be no-drop
    /// or attuned. `eqgame.exe` 0x4b1ee3 asks this of every ground drop and
    /// says string 12921 for the item and 12922 for its contents.
    #[must_use]
    pub fn cursor_no_drop(&self) -> Option<NoDrop> {
        if !self.received() || self.stale() {
            return None;
        }
        let item = self.items().get(&InventorySlot::CURSOR)?;
        if item.rules.no_drop {
            Some(NoDrop::Item)
        } else {
            self.cursor_contents()
                .any(|item| item.rules.no_drop)
                .then_some(NoDrop::Contents)
        }
    }

    /// Validates the droppable item at the current identified cursor, with
    /// everything it holds.
    ///
    /// # Errors
    /// Refuses stale, predicted or ambiguous inventory, and items
    /// lacking positively identified, droppable Titanium instance data.
    pub fn plan_ground_drop(&self, request: &InventoryDrop) -> Result<NonZeroU32> {
        let serial = self.check_ground_drop_input(request)?;
        ensure!(
            self.drop_cursor == CursorBasis::Item(serial),
            "Wait for the server to identify the current cursor item"
        );
        Ok(serial)
    }

    /// Checks the current item predicates before an excluded-type world click.
    /// This does not authorize a submission; [`Self::plan_ground_drop`] also
    /// requires its historical cursor basis. The native raw predicate remains
    /// unmapped; positive decoded instance eligibility stays conservative.
    ///
    /// # Errors
    /// Refuses stale/predicted state, changed identity/revision, unknown instance
    /// eligibility of the item or of anything it holds, quantities or
    /// carried weight. `EQEmu` deletes a whole container that holds one
    /// no-drop item (`Client::DropItem`), so unknown contents are refused.
    pub fn check_ground_drop_input(&self, request: &InventoryDrop) -> Result<NonZeroU32> {
        ensure!(
            self.received() && !self.stale() && !self.predicted(),
            "Wait for current received inventory before dropping an item"
        );
        ensure!(
            self.revision() == request.revision,
            "Inventory changed; select the cursor again"
        );
        let item = self
            .items()
            .get(&InventorySlot::CURSOR)
            .context("The cursor is empty")?;
        ensure!(
            request.item.slot == InventorySlot::CURSOR
                && request.item.rules.ground_drop_serial == item.rules.ground_drop_serial
                && InventoryItem::same_slot_contents(Some(item), Some(&request.item)),
            "The cursor item changed; select it again"
        );
        // Titanium 0x4a93aa checks the visible item and its contents.
        // The items waiting behind it belong to separate cursor groups.
        ensure!(
            item.bag_slots > 0 || self.cursor_contents().next().is_none(),
            "The cursor item cannot hold what is recorded in it"
        );
        ensure!(
            std::iter::once(item)
                .chain(self.cursor_contents())
                .all(|item| item
                    .stack_count
                    .is_none_or(|count| count > 0 && count <= item.rules.stack_size)),
            "The cursor stack quantity is unavailable"
        );
        let serial = item
            .rules
            .ground_drop_serial
            .context("The cursor item is not a verified droppable instance")?;
        ensure!(
            self.cursor_contents()
                .all(|item| item.rules.ground_drop_serial.is_some()),
            "The cursor container holds an item that is not verified droppable"
        );
        ensure!(
            self.carried_weight_tenths(crate::GameDialect::Titanium, 0)
                .is_ok(),
            "A cursor drop needs a current carried item weight"
        );
        Ok(serial)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::{parse_items, InventoryActor, InventoryMove, MoveQuantity};

    fn serialized(serial: &str, no_drop: &str, attuned: &str) -> String {
        record(serial, attuned, &[(7, no_drop)])
    }

    /// An item's own text, with these fields in its definition.
    fn record(serial: &str, attuned: &str, fields: &[(usize, &str)]) -> String {
        let mut definition = vec!["0"; 159];
        definition[1] = "Synthetic drop fixture";
        definition[4] = "42";
        for (index, value) in fields {
            definition[*index] = value;
        }
        let header = [
            "0", "0", "30", "0", "1", "0", serial, "0", "0", attuned, "0",
        ];
        format!(
            "{}|\"{}\"||||||||||\0",
            header.join("|"),
            definition.join("|")
        )
    }

    /// A record's own text with these children by place, one level deeper.
    fn with(own: &str, children: &[(usize, String)]) -> String {
        let mut record = own.to_owned();
        for place in 0..10 {
            record.push('|');
            if let Some((_, child)) = children.iter().find(|(at, _)| *at == place) {
                // Each level puts one more backslash before every quote.
                let child = child.trim_end_matches('\0').replace('"', "\\\"");
                record.extend(["\"", child.as_str(), "\""]);
            }
        }
        record.push('\0');
        record
    }

    fn augmented(augment: String) -> String {
        holds_augment(&serialized("18", "255", "0"), augment)
    }

    fn holds_augment(item: &str, augment: String) -> String {
        with(
            item.trim_end_matches("|\0").trim_end_matches('|'),
            &[(1, augment)],
        )
    }

    /// A bag of four places that takes half the weight off, with these
    /// children by place.
    fn bag(no_drop: &str, children: &[(usize, String)]) -> Vec<InventoryItem> {
        let mut definition = vec!["0"; 159];
        definition[0] = "1";
        definition[1] = "Synthetic bag";
        definition[4] = "43";
        definition[5] = "10";
        definition[7] = no_drop;
        definition[97] = "4";
        definition[99] = "50";
        let header = ["0", "0", "30", "0", "1", "0", "17", "0", "0", "0", "0"];
        parse_items(
            with(
                &format!("{}|\"{}\"", header.join("|"), definition.join("|")),
                children,
            )
            .as_bytes(),
        )
        .unwrap()
    }

    fn holding(items: Vec<InventoryItem>) -> Inventory {
        let mut inventory = Inventory::default();
        inventory.apply(InventoryUpdate::Snapshot(items));
        inventory
    }

    fn decoded(serial: &str, no_drop: &str, attuned: &str) -> InventoryItem {
        parse_items(serialized(serial, no_drop, attuned).as_bytes())
            .unwrap()
            .remove(0)
    }

    fn request(inventory: &Inventory, item: InventoryItem) -> InventoryDrop {
        InventoryDrop {
            own_id: 7,
            revision: inventory.revision(),
            item,
        }
    }

    #[test]
    fn drop_has_an_empty_body_and_requires_known_eligible_cursor_custody() {
        let packet = titanium_ground_drop();
        assert_eq!(packet.opcode, 0x0f47);
        assert_eq!(packet.body.as_slice(), b"");
        let mut inventory = Inventory::default();
        for item in [
            decoded("0", "255", "0"),
            decoded("17", "0", "0"),
            decoded("17", "255", "1"),
            decoded("17", "255", "2"),
        ] {
            inventory.apply(InventoryUpdate::Snapshot(vec![item.clone()]));
            assert!(inventory
                .check_ground_drop_input(&request(&inventory, item.clone()))
                .is_err());
            assert!(inventory
                .plan_ground_drop(&request(&inventory, item))
                .is_err());
        }
        let item = decoded("17", "255", "0");
        inventory.apply(InventoryUpdate::Snapshot(vec![item.clone()]));
        let drop = request(&inventory, item);
        assert_eq!(inventory.plan_ground_drop(&drop).unwrap().get(), 17);
        let replacement = decoded("18", "255", "0");
        assert!(InventoryItem::same_slot_contents(
            Some(&drop.item),
            Some(&replacement)
        ));
        assert!(inventory
            .plan_ground_drop(&request(&inventory, replacement.clone()))
            .is_err());
        inventory.apply(InventoryUpdate::Set(vec![replacement]));
        assert!(inventory.plan_ground_drop(&drop).is_err());
    }

    #[test]
    fn a_drop_promotes_one_waiting_item_and_requires_a_fresh_selection() {
        let first = decoded("17", "255", "0");
        let second = decoded("18", "255", "0");
        let third = decoded("19", "255", "0");
        let mut inventory = holding(vec![first.clone()]);
        for item in [&second, &third] {
            inventory.apply(InventoryUpdate::Cursor(vec![item.clone()]));
        }
        for (front, next, left) in [(first, &second, 1), (second.clone(), &third, 0)] {
            let drop = request(&inventory, front);
            inventory.plan_ground_drop(&drop).unwrap();
            let projection = InventoryUpdate::GroundDropProjected((&drop).into());
            inventory.apply(projection.clone());
            inventory.apply(projection);
            assert_eq!(inventory.items().get(&InventorySlot::CURSOR), Some(next));
            assert_eq!(inventory.queued().count(), left);
            assert!(inventory.plan_ground_drop(&drop).is_err());
        }
        assert_eq!(
            inventory
                .plan_ground_drop(&request(&inventory, third))
                .unwrap()
                .get(),
            19
        );
    }

    #[test]
    fn a_waiting_no_drop_item_is_protected_when_it_reaches_the_cursor() {
        let front = decoded("17", "255", "0");
        let protected = decoded("18", "0", "0");
        let mut inventory = holding(vec![front.clone()]);
        inventory.apply(InventoryUpdate::Cursor(vec![protected.clone()]));
        for serial in ["19", "20"] {
            inventory.apply(InventoryUpdate::Cursor(vec![decoded(serial, "255", "0")]));
        }
        let drop = request(&inventory, front);
        assert_eq!(inventory.cursor_no_drop(), None);
        inventory.plan_ground_drop(&drop).unwrap();
        inventory.apply(InventoryUpdate::GroundDropProjected((&drop).into()));
        assert_eq!(
            inventory.items().get(&InventorySlot::CURSOR),
            Some(&protected)
        );
        assert_eq!(inventory.cursor_no_drop(), Some(NoDrop::Item));
        assert!(inventory
            .plan_ground_drop(&request(&inventory, protected))
            .is_err());
        assert_eq!(inventory.queued().count(), 2);
    }

    #[test]
    fn a_container_drops_only_when_it_and_all_it_holds_are_droppable() {
        let good = || serialized("18", "255", "0");
        // The seventh place is past the bag's size, and still goes with it.
        for (items, no_drop, dropped) in [
            (bag("255", &[]), None, true),
            (bag("255", &[(0, good()), (6, good())]), None, true),
            (bag("0", &[]), Some(NoDrop::Item), false),
            (bag("0", &[(0, good())]), Some(NoDrop::Item), false),
            (
                bag("255", &[(0, good()), (6, serialized("19", "0", "0"))]),
                Some(NoDrop::Contents),
                false,
            ),
            (
                bag("255", &[(1, serialized("19", "255", "1"))]),
                Some(NoDrop::Contents),
                false,
            ),
            // No serial: not known to be no-drop, and not known droppable.
            (bag("255", &[(1, serialized("0", "255", "0"))]), None, false),
        ] {
            let root = items[0].clone();
            let inventory = holding(items);
            assert_eq!(inventory.cursor_no_drop(), no_drop);
            let planned = inventory.plan_ground_drop(&request(&inventory, root));
            assert_eq!(planned.is_ok(), dropped, "{planned:?}");
        }
        let unreadable = InventoryItem::unreadable(InventorySlot(332), "test");
        let mut items = bag("255", &[]);
        let root = items[0].clone();
        items.push(unreadable);
        let inventory = holding(items);
        assert!(inventory
            .plan_ground_drop(&request(&inventory, root))
            .is_err());
        assert_eq!(
            holding(vec![decoded("17", "0", "0")]).cursor_no_drop(),
            Some(NoDrop::Item)
        );
        assert_eq!(Inventory::default().cursor_no_drop(), None);
    }

    #[test]
    fn a_no_drop_augment_keeps_its_item_and_the_bag_around_it() {
        let droppable = "not a verified droppable instance";
        let held = "holds an item that is not verified droppable";
        // The last augment is droppable: only its weight, which is not
        // summed yet, still refuses the item.
        for (no_drop, attuned, refused) in
            [("0", "0", true), ("255", "1", true), ("255", "0", false)]
        {
            let item = augmented(serialized("19", no_drop, attuned));
            for (items, own, line) in [
                (
                    parse_items(item.as_bytes()).unwrap(),
                    NoDrop::Item,
                    droppable,
                ),
                (bag("255", &[(1, item.clone())]), NoDrop::Contents, held),
            ] {
                let holder = items.last().unwrap();
                assert!(holder.augmented() && !holder.is_unreadable(), "{holder:?}");
                let root = items[0].clone();
                let inventory = holding(items);
                assert_eq!(inventory.cursor_no_drop(), refused.then_some(own));
                let error = inventory
                    .plan_ground_drop(&request(&inventory, root))
                    .unwrap_err()
                    .to_string();
                let line = if refused { line } else { "carried item weight" };
                assert!(error.contains(line), "{error}");
            }
        }
    }

    #[test]
    fn an_item_is_attuneable_by_its_own_definition_or_an_augments() {
        let item = |attuneable| record("18", "0", &[(7, "1"), (125, attuneable)]);
        for (items, attuneable) in [
            (item("0"), false),
            (item("1"), true),
            (holds_augment(&item("0"), item("0")), false),
            (holds_augment(&item("0"), item("1")), true),
        ]
        .map(|(text, attuneable)| (parse_items(text.as_bytes()).unwrap(), attuneable))
        .into_iter()
        // What a bag holds is worn without the bag.
        .chain([(bag("1", &[(0, item("1"))]), false)])
        {
            assert!(!items[0].is_unreadable() && !items[0].rules.no_drop);
            assert_eq!(items[0].rules.attuneable, attuneable);
        }
    }

    #[test]
    fn a_worn_attuneable_item_is_neither_dropped_nor_offered_to_a_player() {
        let actor = InventoryActor {
            bank_access: false,
            class: Some(1),
            deity: None,
            dual_wield: None,
            race: 1,
            level: 1,
            trade_slots: 8,
            trade_no_drop: false,
            world_container: false,
        };
        for (attuneable, kept) in [("0", false), ("1", true)] {
            // Droppable, for the primary hand, the first class and race.
            let fields = [
                (7, "1"),
                (9, "8192"),
                (52, "1"),
                (53, "1"),
                (125, attuneable),
            ];
            let mut inventory =
                holding(parse_items(record("17", "0", &fields).as_bytes()).unwrap());
            let plan = |inventory: &Inventory, from, to| {
                let action = InventoryMove {
                    revision: inventory.revision(),
                    sequence: None,
                    from,
                    to,
                    quantity: MoveQuantity::Whole,
                };
                inventory.plan_move(&action, actor)
            };
            let cursor = InventorySlot::CURSOR;
            let refused = |inventory: &Inventory| {
                let drop = request(inventory, inventory.items()[&cursor].clone());
                [
                    inventory.plan_ground_drop(&drop).is_err(),
                    plan(inventory, cursor, InventorySlot(3000)).is_err(),
                ]
            };
            assert_eq!(refused(&inventory), [false; 2]);
            let hand = InventorySlot(13);
            for (from, to) in [(cursor, hand), (hand, cursor)] {
                let update = plan(&inventory, from, to).unwrap();
                inventory.apply(update);
            }
            inventory.apply(InventoryUpdate::Settled);
            assert_eq!(refused(&inventory), [kept; 2]);
            assert_eq!(inventory.cursor_no_drop(), kept.then_some(NoDrop::Item));
        }
    }

    #[test]
    fn a_dropped_container_takes_its_contents_and_keeps_its_weight_until_received() {
        let mut heavy = serialized("18", "255", "0");
        heavy = heavy.replacen("Synthetic drop fixture|0|0|42|0|", "Heavy|0|0|42|31|", 1);
        let items = bag("255", &[(2, heavy)]);
        let mut inventory = holding(items.clone());
        let weight = |inventory: &Inventory| {
            inventory
                .carried_weight_tenths(crate::GameDialect::Titanium, 0)
                .unwrap()
        };
        // Half of 31, rounded as the server does, and the bag's 10.
        assert_eq!(weight(&inventory), 26);
        let drop = request(&inventory, items[0].clone());
        inventory.apply(InventoryUpdate::GroundDropProjected((&drop).into()));
        assert!(inventory.items().is_empty());
        assert_eq!(weight(&inventory), 26);
        // Picked up again, it is counted once.
        inventory.apply(InventoryUpdate::Set(items));
        assert_eq!(inventory.items().len(), 2);
        assert!(!inventory.ground_drop_projected());
        assert_eq!(weight(&inventory), 26);
    }

    #[test]
    fn checked_input_does_not_authorize_submission_after_unresolved_cursor_history() {
        let first = decoded("17", "255", "0");
        let next = decoded("18", "255", "0");
        let mut inventory = holding(vec![first]);
        // A slot-only use names no instance.
        inventory.apply(InventoryUpdate::Consume {
            slot: InventorySlot::CURSOR,
            charge: false,
        });
        inventory.apply(InventoryUpdate::Settled);
        assert!(inventory.items().is_empty());
        inventory.apply(InventoryUpdate::Cursor(vec![next.clone()]));
        let request = request(&inventory, next);
        assert_eq!(
            inventory.check_ground_drop_input(&request).unwrap().get(),
            18
        );
        assert_eq!(
            inventory
                .plan_ground_drop(&request)
                .unwrap_err()
                .to_string(),
            "Wait for the server to identify the current cursor item"
        );
    }

    #[test]
    fn an_item_that_follows_a_destroyed_one_can_be_dropped_once_the_destroy_settles() {
        // A no-drop item has no drop serial, and its place is known too.
        for destroyed in [decoded("17", "255", "0"), decoded("17", "0", "0")] {
            let next = decoded("18", "255", "0");
            let plan = |inventory: &Inventory| {
                inventory
                    .plan_ground_drop(&request(inventory, next.clone()))
                    .map(NonZeroU32::get)
                    .map_err(|error| error.to_string())
            };
            let waits = Err("Wait for current received inventory before dropping an item".into());
            // The next one arrives before or after the destroy settles, or
            // waited behind the destroyed one.
            for arrives in 0..3 {
                let arrival = InventoryUpdate::Cursor(vec![next.clone()]);
                let mut updates = vec![InventoryUpdate::DestroyCursor, InventoryUpdate::Settled];
                updates.insert([2, 1, 0][arrives], arrival);
                let mut inventory = holding(vec![destroyed.clone()]);
                for update in updates {
                    let settled = update == InventoryUpdate::Settled;
                    inventory.apply(update);
                    if inventory.items().get(&InventorySlot::CURSOR) == Some(&next) {
                        let settled = settled || arrives == 0;
                        let expected = if settled { Ok(18) } else { waits.clone() };
                        assert_eq!(plan(&inventory), expected, "{arrives}");
                    }
                }
                assert_eq!(plan(&inventory), Ok(18), "{arrives}");
            }
        }
    }

    #[test]
    fn a_refused_destroy_leaves_the_resent_item_as_the_one_a_drop_takes() {
        let item = decoded("17", "255", "0");
        let mut inventory = holding(vec![item.clone()]);
        inventory.apply(InventoryUpdate::DestroyCursor);
        inventory.apply(InventoryUpdate::Set(vec![item.clone()]));
        inventory.apply(InventoryUpdate::Settled);
        let planned = inventory.plan_ground_drop(&request(&inventory, item));
        assert_eq!(planned.unwrap().get(), 17);
    }

    #[test]
    fn local_drop_projection_releases_the_cursor_without_a_received_receipt() {
        let first = decoded("17", "255", "0");
        let second = decoded("18", "255", "0");
        let mut inventory = Inventory::default();
        inventory.apply(InventoryUpdate::Snapshot(vec![first.clone()]));
        let projection = InventoryDropProjection::from(&request(&inventory, first));
        inventory.apply(InventoryUpdate::GroundDropProjected(projection));
        assert!(inventory.ground_drop_projected());
        assert!(inventory.projected_cursor_empty());
        assert!(!inventory.custody_known(InventorySlot::CURSOR));
        assert!(!inventory.predicted());
        assert_eq!(inventory.items().get(&InventorySlot::CURSOR), None);
        inventory.apply(InventoryUpdate::Settled);
        assert!(inventory.ground_drop_projected());
        inventory.apply(InventoryUpdate::Cursor(vec![second.clone()]));
        let next = request(&inventory, second.clone());
        assert_eq!(inventory.plan_ground_drop(&next).unwrap().get(), 18);
        inventory.apply(InventoryUpdate::GroundDropProjected((&next).into()));
        assert_eq!(inventory.drop_mass.len(), 2);
        assert!(inventory.projected_cursor_empty());
        let diagnostic = serde_json::to_value(&inventory).unwrap();
        assert_eq!(diagnostic["drop_mass"].as_array().unwrap().len(), 2);
        // Replica replay must retain this as local state, never a fabricated
        // received empty snapshot or a received drop acknowledgment.
        let updates = inventory.admission_updates();
        assert!(matches!(&updates[..], [InventoryUpdate::LocalReplica(_)]));
        let mut replica = Inventory::default();
        for update in updates {
            replica.apply(update);
        }
        assert_eq!(replica, inventory);
        inventory.apply(InventoryUpdate::Set(vec![second]));
        assert_eq!(inventory.drop_mass.len(), 1);
        inventory.apply(InventoryUpdate::Snapshot(Vec::new()));
        assert!(!inventory.ground_drop_projected());
    }

    #[test]
    fn delayed_projection_respects_covering_cursor_records_but_not_unrelated_slots() {
        for covering in [false, true] {
            let item = decoded("17", "255", "0");
            let mut inventory = Inventory::default();
            inventory.apply(InventoryUpdate::Snapshot(vec![item.clone()]));
            let projection = InventoryDropProjection::from(&request(&inventory, item.clone()));
            let mut update = item;
            if !covering {
                update.slot = InventorySlot(24);
            }
            inventory.apply(InventoryUpdate::Set(vec![update]));
            inventory.apply(InventoryUpdate::GroundDropProjected(projection));
            assert_eq!(
                inventory.items().contains_key(&InventorySlot::CURSOR),
                covering
            );
            assert_eq!(inventory.ground_drop_projected(), !covering);
        }
    }

    #[test]
    fn uncertain_drop_stays_removed_and_stale_across_silence_without_retry() {
        let item = decoded("17", "255", "0");
        let mut inventory = Inventory::default();
        inventory.apply(InventoryUpdate::Snapshot(vec![item.clone()]));
        let request = request(&inventory, item);
        inventory.apply(InventoryUpdate::GroundDropUncertain((&request).into()));
        inventory.apply(InventoryUpdate::Settled);
        assert!(inventory.stale() && inventory.ground_drop_projected());
        assert!(!inventory.items().contains_key(&InventorySlot::CURSOR));
        assert!(inventory.plan_ground_drop(&request).is_err());
    }

    #[test]
    fn slot_only_cursor_mutation_after_projection_withdraws_readiness() {
        let item = decoded("17", "255", "0");
        let mut inventory = Inventory::default();
        inventory.apply(InventoryUpdate::Snapshot(vec![item.clone()]));
        let request = request(&inventory, item);
        inventory.apply(InventoryUpdate::GroundDropProjected((&request).into()));
        inventory.apply(InventoryUpdate::Remove(InventorySlot::CURSOR));
        assert!(inventory.stale() && inventory.ground_drop_projected());
        assert!(inventory.ground_drop_weight_tenths(0).is_some());
        inventory.apply(InventoryUpdate::Invalidated);
        assert!(inventory.ground_drop_weight_tenths(0).is_none());
    }

    #[test]
    fn invalidation_and_partial_instance_coverage_cannot_restore_a_lighter_fall_estimate() {
        let item = decoded("17", "255", "0");
        let mut inventory = Inventory::default();
        inventory.apply(InventoryUpdate::Snapshot(vec![item.clone()]));
        let request = request(&inventory, item.clone());
        inventory.apply(InventoryUpdate::GroundDropProjected((&request).into()));
        inventory.apply(InventoryUpdate::Invalidated);
        inventory.apply(InventoryUpdate::Set(vec![item.clone()]));
        assert!(inventory.stale());
        // The partial record covers this instance, not the unread inventory.
        // Keep the drop-specific unknown marker so falls cannot use the
        // generic estimated-weight fallback after the last shadow retires.
        assert!(inventory.ground_drop_projected());
        assert_eq!(inventory.ground_drop_weight_tenths(0), None);
        inventory.apply(InventoryUpdate::Snapshot(vec![item]));
        assert!(!inventory.ground_drop_projected());
        assert!(inventory.ground_drop_weight_tenths(0).is_some());
    }

    #[test]
    fn titanium_inventory_reads_a_serialized_child_on_an_ordinary_item_as_its_augment() {
        // A common item's children are its augment sockets (6.570).
        let parent = serialized("17", "255", "0");
        let root = parent.strip_suffix("||||||||||\0").unwrap();
        let child = serialized("18", "0", "0");
        let child = child.trim_end_matches('\0').replace('"', "\\\"");
        let snapshot = format!("{root}|\"{child}\"|||||||||\0");
        let Some(InventoryUpdate::Snapshot(items)) =
            crate::inventory::decode(0x5394, snapshot.as_bytes()).unwrap()
        else {
            panic!("snapshot");
        };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].augments, [Some(42), None, None, None, None]);
    }

    #[test]
    fn a_locally_moved_received_instance_can_drop_after_ordinary_move_settlement() {
        let mut item = decoded("17", "255", "0");
        item.slot = InventorySlot(22);
        let mut inventory = Inventory::default();
        inventory.apply(InventoryUpdate::Snapshot(vec![item.clone()]));
        item.slot = InventorySlot::CURSOR;
        inventory.apply(InventoryUpdate::Prediction(vec![item.clone()]));
        assert!(inventory
            .plan_ground_drop(&request(&inventory, item.clone()))
            .is_err());
        inventory.apply(InventoryUpdate::Settled);
        assert!(!inventory.predicted());
        assert!(inventory
            .plan_ground_drop(&request(&inventory, item))
            .is_ok());
    }

    #[test]
    fn a_drop_requires_an_established_non_cursor_weight() {
        let item = decoded("17", "255", "0");
        let mut orphan = item.clone();
        orphan.slot = InventorySlot(251);
        let mut inventory = Inventory::default();
        inventory.apply(InventoryUpdate::Snapshot(vec![item.clone(), orphan]));
        assert!(inventory
            .plan_ground_drop(&request(&inventory, item))
            .unwrap_err()
            .to_string()
            .contains("carried item weight"));
    }
}
