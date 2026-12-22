//! Carried item weight from complete authoritative inventory definitions.
use super::{Inventory, InventoryItem, InventorySlot, TradeCursor};
use crate::GameDialect;
use std::collections::{BTreeMap, BTreeSet};

/// Compare complete item definitions and conserved units, without asserting
/// placement acceptance. An arbitrary carried insertion/removal is not a move.
fn conserved_items(
    before: &BTreeMap<InventorySlot, InventoryItem>,
    after: &BTreeMap<InventorySlot, InventoryItem>,
    changed: &BTreeSet<InventorySlot>,
) -> bool {
    let families = |items: &BTreeMap<InventorySlot, InventoryItem>| {
        let mut families: Vec<(InventoryItem, u64)> = Vec::new();
        for item in changed.iter().filter_map(|slot| items.get(slot)) {
            let units = match item.stack_count {
                Some(count) if count > 0 && count <= item.rules.stack_size => u64::from(count),
                Some(_) => return None,
                None => 1,
            };
            let mut definition = item.clone();
            definition.slot = InventorySlot(0);
            definition.stack_count = definition.stack_count.map(|_| 1);
            // Two stacks of the same item have distinct drop serials. The
            // destination keeps its own serial when quantities merge. Ignore
            // that instance field only in the display comparison copy.
            if definition.stack_count.is_some() {
                definition.rules.ground_drop_serial = None;
            }
            if let Some((_, count)) = families.iter_mut().find(|(other, _)| *other == definition) {
                *count += units;
            } else {
                families.push((definition, units));
            }
        }
        Some(families)
    };
    let (Some(before), Some(after)) = (families(before), families(after)) else {
        return false;
    };
    before.len() == after.len()
        && before
            .iter()
            .all(|family| after.iter().any(|other| other == family))
}

/// Maximum whole weight used by the native movement calculation.
pub const MAX_CARRIED_WEIGHT: u16 = 32_766;

/// Display load, kept separate from movement and custody authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayWeight {
    /// Carried load in tenths by the server's rule, which rounds each bag
    /// content up to a tenth.
    pub tenths: u64,
    /// The whole weight the program shows and compares with strength
    /// (0x41bb06): its own sum in single precision, cut once at the end.
    pub whole: u16,
    /// The value describes a pending carried-move endpoint, not acceptance.
    pub forecasted: bool,
}

/// A weight that cannot be established from this inventory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeightUnavailable {
    /// No complete snapshot, a stale/correcting one, a counted item whose
    /// weight could not be read, or an unbounded drop state.
    Inventory,
    /// Pending moves change the carried weight.
    Prediction,
    /// Orphaned contents or an invalid container reduction.
    Container,
    /// A counted item carries augments, whose weight the Titanium program
    /// adds and this sum does not yet (6.570 G2).
    Augments,
}

impl Inventory {
    /// Numeric Titanium display load through an ordinary pending carried move.
    /// `lightened` is the percentage that the player's weight-reduction
    /// effects (221) take off the whole load.
    /// A forecast uses the visible endpoint and must be presented as provisional.
    /// It never supplies movement, fall, custody or submission authority.
    ///
    /// # Errors
    /// Retains missing/stale inventory, invalid bag/augment and unbounded
    /// history failures. Bank, world, trade, destructive and cursor-queue
    /// histories do not acquire forecast permission.
    pub fn titanium_display_weight(
        &self,
        coins: u64,
        lightened: i64,
    ) -> Result<DisplayWeight, WeightUnavailable> {
        let items: BTreeMap<_, _> = self
            .items
            .iter()
            .map(|(&slot, item)| (slot, item))
            .collect();
        match self.carried_weight_tenths(GameDialect::Titanium, coins) {
            Ok(tenths) => {
                // What an unanswered drop or destruction may still weigh.
                let shown = total(&items, GameDialect::Titanium, coins)?;
                let held = tenths.saturating_sub(shown);
                Ok(DisplayWeight {
                    tenths,
                    whole: titanium_whole(&items, coins, held, lightened),
                    forecasted: false,
                })
            }
            Err(WeightUnavailable::Prediction)
                if self.display_weight_forecast
                    && self.queued.is_empty()
                    && self.station_carried.is_empty()
                    && self.trade_cursor == TradeCursor::Clear
                    && self.destroyed.is_empty()
                    && !self.bandage_stock_pending
                    && self.bandage_stock_uncertain.is_empty()
                    && !self.ground_drop_projected() =>
            {
                total(&items, GameDialect::Titanium, coins).map(|tenths| DisplayWeight {
                    tenths,
                    whole: titanium_whole(&items, coins, 0, lightened),
                    forecasted: true,
                })
            }
            Err(reason) => Err(reason),
        }
    }

    /// Permission comes from a known baseline and shrinks on every move.
    /// Endpoint equality cannot erase an earlier unsupported route.
    pub(super) fn can_forecast_carried_move(
        &self,
        changed: &BTreeSet<InventorySlot>,
        next: &BTreeMap<InventorySlot, InventoryItem>,
    ) -> bool {
        let carried = |slot: InventorySlot| {
            (0..=30).contains(&slot.0)
                || slot
                    .parent()
                    .is_some_and(|(parent, _)| (22..=30).contains(&parent.0))
        };
        !changed.is_empty()
            && changed.iter().copied().all(carried)
            && self.received()
            && !self.stale()
            && self.queued.is_empty()
            && self.station_carried.is_empty()
            && self.trade_cursor == TradeCursor::Clear
            && self.destroyed.is_empty()
            && !self.bandage_stock_pending
            && self.bandage_stock_uncertain.is_empty()
            && !self.ground_drop_projected()
            && conserved_items(&self.items, next, changed)
            && (self.display_weight_forecast
                || self.carried_weight_tenths(GameDialect::Titanium, 0).is_ok())
    }

    /// Unread inventory outlives partial coverage of the submitted instance.
    /// Keep that fact separate so core falls cannot use a lighter estimate.
    pub(super) fn finish_drop_weight(&mut self, previous: bool) {
        if !previous && !self.ground_drop_projected() {
            return;
        }
        match self.carried_weight_tenths(GameDialect::Titanium, 0) {
            Ok(weight) => {
                if self.ground_drop_projected() {
                    self.drop_fall_bound = Some(weight);
                }
            }
            // Ordinary finite move predictions retain their settlement policy.
            Err(WeightUnavailable::Prediction) => (),
            Err(
                WeightUnavailable::Inventory
                | WeightUnavailable::Container
                | WeightUnavailable::Augments,
            ) => {
                self.drop_mass_unknown = true;
            }
        }
    }

    /// Conservative current Titanium load after local drop projection. A
    /// missing/stale or unbounded current view never falls back to a lighter sum.
    #[must_use]
    pub fn ground_drop_weight_tenths(&self, coins: u64) -> Option<u64> {
        self.carried_weight_tenths(GameDialect::Titanium, coins)
            .ok()
            .or_else(|| self.drop_fall_bound.map(|weight| weight + coins / 4))
    }

    /// Coin-free weight establishes the item contribution; exactly one hundred
    /// coin-weight units distinguishes every decoded purse reduction percent.
    /// Together these prove equality for every coin count, in both dialects.
    pub(super) fn preserves_weight(&self, next: &BTreeMap<InventorySlot, InventoryItem>) -> bool {
        let before: BTreeMap<_, _> = self
            .items
            .iter()
            .map(|(&slot, item)| (slot, item))
            .collect();
        let after: BTreeMap<_, _> = next.iter().map(|(&slot, item)| (slot, item)).collect();
        [crate::GameDialect::EqMac, crate::GameDialect::Titanium]
            .into_iter()
            .all(|generation| {
                [0, 400].into_iter().all(|coins| {
                    total(&before, generation, coins)
                        .is_ok_and(|weight| total(&after, generation, coins) == Ok(weight))
                })
            })
    }

    /// Total carried weight in tenths, including this many carried coins. A stack counts
    /// once; `EQMac` reduces the sum of each bag's contents, Titanium reduces
    /// each item (the respective servers' `Client::CalcCurrentWeight`:
    /// `EQMacEmu` `zone/client_mods.cpp` at c2cd265 from line 985, `EQEmu`
    /// `zone/client_mods.cpp` at 4aceae1; see
    /// `docs/movement-input-readiness.md`). The Titanium program's own sum
    /// (0x41bb06, stored by the stat recompute 0x4212b3) agrees: slots 0
    /// through 30 only, a stack's weight once, each bag content at the
    /// bag's reduction with the bag itself in full, coins at 1/40 each less
    /// the best purse in a general slot, held to 32,766. It also takes off
    /// a weight-reduction effect (221), which this sum does not, so the
    /// client reads heavier, the slower side. It adds augments' weight,
    /// which this sum does not yet, so an augmented item counted here makes
    /// the weight unknown ([`WeightUnavailable::Augments`], 6.570 G2). The `EQMac` program's sum
    /// (0x4bbb78) is the same but for the effect and augments: a stack once,
    /// each bag content at the bag's reduction in floating point (the exact
    /// value this tenths sum reaches by reducing the bag's aggregate), coins
    /// at 1/40 less the best purse, held to 32,766. Bank/trade/queued cursor
    /// items do not count. Predictions that preserve the total remain usable.
    /// A new cursor arrival after a plain carried relocation retains placement
    /// uncertainty while using a conservative mass bound: an alternative where
    /// that arrival is still queued weighs less, never more. This does not
    /// establish the relocated item's endpoint or acknowledge a move.
    /// Known root-stack splits/merges can instead bound all conserved units by
    /// their finite touched-slot footprint, including independent refused or
    /// partial moves. Repeating the same edges adds no weight penalty.
    /// After a Titanium drop projection, retain each locally removed instance
    /// in full until it lands on the ground, and the heaviest displayed/queued cursor group. A limbo arrival
    /// may still be queued on the server. This bounds the load without claiming
    /// which item it holds, and can deliberately read heavier.
    ///
    /// # Errors
    /// Rejects missing/stale state, malformed cursor groups or bags, and
    /// unbounded affecting history.
    pub fn carried_weight_tenths(
        &self,
        generation: crate::GameDialect,
        coins: u64,
    ) -> Result<u64, WeightUnavailable> {
        if !self.received() || self.stale() || self.drop_mass_unknown {
            return Err(WeightUnavailable::Inventory);
        }
        if !self.station_carried.is_empty() {
            return Err(WeightUnavailable::Prediction);
        }
        let possibly_offered_weight = match self.trade_cursor {
            TradeCursor::Clear => 0,
            TradeCursor::Offered { weight_tenths, .. } => u64::from(weight_tenths),
            TradeCursor::Uncertain => return Err(WeightUnavailable::Prediction),
        };
        let current: BTreeMap<_, _> = self.items().iter().map(|(&s, i)| (s, i)).collect();
        let visible_weight = total(&current, generation, coins)?;
        let mut weight = visible_weight;
        if self.ground_drop_projected() {
            weight += self.projected_drop_extra(generation)?;
        }
        if self.weight_history_uncertain {
            return Err(WeightUnavailable::Prediction);
        }
        if self
            .destroyed
            .iter()
            .any(|removed| removed.item.augmented())
        {
            return Err(WeightUnavailable::Augments);
        }
        let stack_bound = self.stack_weight.as_ref().filter(|bound| bound.active());
        if let Some(bound) = stack_bound {
            return bound
                .weight(&self.items, weight)
                .map(|weight| weight + possibly_offered_weight)
                .ok_or(WeightUnavailable::Prediction);
        }
        if self.predicted() {
            let mut before = current;
            for (slot, origin) in self.prediction_origins() {
                if self.destruction_rebases(slot) || self.weight_rebased.contains(&slot) {
                    continue;
                }
                if let Some(item) = origin {
                    before.insert(slot, item);
                } else {
                    before.remove(&slot);
                }
            }
            if total(&before, generation, coins)? != visible_weight {
                return Err(WeightUnavailable::Prediction);
            }
        }
        // Unconfirmed bandaging can only reduce the recorded stock. The
        // unchanged item records keep the heavier load in this bound.
        // Keep the destroyed instance's whole mass as an upper bound until
        // received cursor/snapshot evidence arrives. No lighter load is inferred.
        Ok(weight
            + possibly_offered_weight
            + self
                .destroyed
                .iter()
                .filter(|removed| {
                    !removed.item.rules.ground_drop_serial.is_some_and(|serial| {
                        self.drop_mass
                            .contains_key(&(removed.item.details.id, serial))
                    })
                })
                .map(|removed| u64::from(removed.item.details.weight_tenths))
                .sum::<u64>())
    }

    /// Unplaced whole instances remain full-weight even after later bag moves.
    #[expect(
        clippy::match_same_arms,
        reason = "each RoF2 arm stays its own until a read of its program replaces it (6.489)"
    )]
    fn projected_drop_extra(&self, generation: GameDialect) -> Result<u64, WeightUnavailable> {
        match generation {
            GameDialect::Titanium => (),
            // Titanium's, inferred for RoF2 (6.489).
            GameDialect::Rof2 => (),
            GameDialect::EqMac => return Err(WeightUnavailable::Inventory),
        }
        // Retain every distinct submitted instance in full until the server
        // puts it on the ground, even if a later projected move could put it
        // into a reduction bag. This intentionally overestimates an
        // unreported refusal, never less.
        let retained: u64 = self
            .drop_mass
            .values()
            .map(|item| u64::from(item.details.weight_tenths))
            .sum::<u64>();
        let group_weight = |group: &[InventoryItem]| {
            let items: BTreeMap<_, _> = group.iter().map(|item| (item.slot, item)).collect();
            if items.len() != group.len() {
                return Err(WeightUnavailable::Inventory);
            }
            total(&items, generation, 0)
        };
        let shown: Vec<_> = self
            .items
            .values()
            .filter(|item| item.slot == InventorySlot::CURSOR || item.slot.is_in_cursor_bag())
            .cloned()
            .collect();
        let shown_weight = group_weight(&shown)?;
        let heaviest = self.queued.iter().try_fold(shown_weight, |weight, group| {
            group_weight(group).map(|next| weight.max(next))
        })?;
        Ok(retained + heaviest - shown_weight)
    }
}

#[expect(
    clippy::match_same_arms,
    reason = "each RoF2 arm stays its own until a read of its program replaces it (6.489)"
)]
fn total(
    items: &BTreeMap<InventorySlot, &InventoryItem>,
    generation: crate::GameDialect,
    coins: u64,
) -> Result<u64, WeightUnavailable> {
    let mut weight = 0;
    let mut contents: BTreeMap<InventorySlot, u64> = BTreeMap::new();
    for (&slot, item) in items {
        let counted = slot.is_equipment()
            || slot.is_pack()
            || slot == InventorySlot::CURSOR
            || slot.is_carried()
            || slot.is_in_cursor_bag();
        if counted && item.augmented() {
            return Err(WeightUnavailable::Augments);
        }
        if counted && !item.weight_known() {
            return Err(WeightUnavailable::Inventory);
        }
        if slot.is_equipment() || slot.is_pack() || slot == InventorySlot::CURSOR {
            if item.bag_slots > 0 && item.rules.bag_weight_reduction > 100 {
                return Err(WeightUnavailable::Container);
            }
            weight += u64::from(item.details.weight_tenths);
        } else if slot.is_carried() || slot.is_in_cursor_bag() {
            let (parent, _) = slot.parent().ok_or(WeightUnavailable::Container)?;
            let bag = items.get(&parent).ok_or(WeightUnavailable::Container)?;
            // `Client::CalcCurrentWeight` counts every place of a bag,
            // past its size too (`MoveRules::bag_places`). What a bag that
            // did not read holds weighs in full, never lighter.
            if (bag.bag_slots == 0 && !bag.is_unreadable()) || bag.rules.bag_weight_reduction > 100
            {
                return Err(WeightUnavailable::Container);
            }
            let raw = u64::from(item.details.weight_tenths);
            match generation {
                crate::GameDialect::Titanium => {
                    weight += raw - raw * u64::from(bag.rules.bag_weight_reduction) / 100;
                }
                // Titanium's, inferred for RoF2 (6.489).
                crate::GameDialect::Rof2 => {
                    weight += raw - raw * u64::from(bag.rules.bag_weight_reduction) / 100;
                }
                crate::GameDialect::EqMac => *contents.entry(parent).or_default() += raw,
            }
        }
    }
    for (parent, raw) in contents {
        let reduction = u64::from(items[&parent].rules.bag_weight_reduction);
        weight += raw - raw * reduction / 100;
    }
    let coin_weight = coins / 4;
    let reduction = match generation {
        crate::GameDialect::EqMac => items
            .iter()
            .filter(|(slot, item)| slot.is_pack() && (17201..=17230).contains(&item.details.id))
            .map(|(_, item)| u64::from(item.rules.bag_weight_reduction))
            .max()
            .unwrap_or(0),
        crate::GameDialect::Titanium => 0,
        // Titanium's, inferred for RoF2 (6.489).
        crate::GameDialect::Rof2 => 0,
    };
    if reduction > 100 {
        return Err(WeightUnavailable::Container);
    }
    Ok(weight + coin_weight - coin_weight * reduction / 100)
}

#[cfg(test)]
mod tests;

/// The Titanium program's own whole weight (0x41bb06) of items that
/// [`total`] accepts, with `held` more tenths. It adds up in single precision:
/// slots 0 through 30 in order, each bag's contents behind it at the bag's
/// reduction, then the coins at 1/40 less the best purse in a general slot
/// (17201 to 17230, by tens of percent), then takes off effect 221's share.
/// How the program rounds within one step is inferred.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "weights and coins far below 2^53, rounded and cut as the program does"
)]
fn titanium_whole(
    items: &BTreeMap<InventorySlot, &InventoryItem>,
    coins: u64,
    held: u64,
    lightened: i64,
) -> u16 {
    const TENTH: f64 = 0.1_f32 as f64;
    const HUNDREDTH: f64 = 0.01_f32 as f64;
    let mut sum = 0.0_f32;
    let mut add = |weight: f64| sum = (f64::from(sum) + weight) as f32;
    for root in (0..=30).map(InventorySlot) {
        let Some(item) = items.get(&root) else {
            continue;
        };
        add(f64::from(item.details.weight_tenths) * TENTH);
        let kept = 100.0 - f64::from(item.rules.bag_weight_reduction);
        let within = |slot: InventorySlot| slot.parent().is_some_and(|(bag, _)| bag == root);
        for (_, content) in items.iter().filter(|(slot, _)| within(**slot)) {
            add(f64::from(content.details.weight_tenths) * TENTH * kept * HUNDREDTH);
        }
    }
    add(held as f64 * TENTH);
    let purse = items
        .iter()
        .filter(|(slot, item)| slot.is_pack() && (17201..=17230).contains(&item.details.id))
        .map(|(_, item)| ((item.details.id - 17201) % 10 + 1) * 10)
        .max()
        .unwrap_or(0);
    add(coins as f64 * f64::from(0.025_f32) * f64::from(100 - purse) * HUNDREDTH);
    let left = f64::from(sum) - f64::from(sum) * lightened as f64 * HUNDREDTH;
    left.clamp(0.0, f64::from(MAX_CARRIED_WEIGHT)) as u16
}
