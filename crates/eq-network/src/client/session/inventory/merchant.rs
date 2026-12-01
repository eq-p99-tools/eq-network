//! Merchant purchases and sales in flight; the merchant's echo settles each one.
//!
//! The server deletes a sold item without sending an item update, so the sale's
//! echo is turned into that inventory change here, as the Titanium client does it.
//! Some refusals have no reply, so an unanswered trade releases its hold after a
//! timeout. Silence establishes no outcome. Echoes carry no request id, so each
//! is matched to its trade by slot, and a sale's echo
//! removes units only while the slot still holds the item that was offered,
//! less what earlier echoes removed from it: a sale released unanswered stays
//! remembered for an echo that comes late, and an echo nothing explains leaves
//! the inventory untrusted.
use crate::client::ClientCommand;
use eq_network_game::{
    inventory::{Inventory, InventoryItem, InventorySlot, InventoryUpdate},
    merchant::{MerchantItem, MerchantUpdate, Quotes},
    world::Coins,
};
use eq_network_game::{merchant::MerchantCommand, stamp::Stamped};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

/// How long an unanswered purchase or sale holds the inventory.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(3);

/// A sale offered to the merchant: the slot, how many units were offered, and
/// what the slot held then.
struct Sale {
    slot: InventorySlot,
    quantity: u32,
    item: Option<Box<InventoryItem>>,
}

impl Sale {
    /// Whether an echo of this many units sold from this slot answers it.
    fn answered_by(&self, slot: InventorySlot, sold: u32) -> bool {
        self.slot == slot && sold > 0 && sold <= self.quantity
    }

    /// The inventory change an echo answering the sale stands for: the units
    /// leave while the slot still holds the item offered. Once the slot holds
    /// something else, nothing says which item left, so the inventory can no
    /// longer be trusted.
    fn settle(&self, sold: u32, inventory: &Inventory) -> InventoryUpdate {
        let unchanged = !inventory.stale()
            && self.item.as_deref().is_some_and(|item| {
                InventoryItem::same_slot_contents(inventory.items().get(&self.slot), Some(item))
            });
        if unchanged {
            InventoryUpdate::Deduct {
                slot: self.slot,
                quantity: sold,
            }
        } else {
            InventoryUpdate::Invalidated
        }
    }

    /// Follows units an echo for another sale removed from this sale's slot,
    /// as the inventory applies the deduction: the stack shrinks, or the slot
    /// empties.
    fn removed(&mut self, slot: InventorySlot, sold: u32) {
        if self.slot != slot {
            return;
        }
        match self.item.as_deref_mut() {
            Some(item) if item.stack_count.is_some_and(|count| count > sold) => {
                item.stack_count = item.stack_count.map(|count| count - sold);
            }
            _ => self.item = None,
        }
    }
}

/// A purchase or sale waiting for the merchant's echo.
enum Trade {
    /// Buying from the merchant's slot; the item arrives in its own item update.
    Purchase { slot: u32, quantity: u32 },
    /// Selling from the player's slot.
    Sale(Sale),
}

/// One request resource on the wire; results contain no transaction id.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum TradeKey {
    Purchase(u32),
    Sale(InventorySlot),
}

impl TradeKey {
    fn of(command: &ClientCommand) -> Option<Self> {
        match command {
            ClientCommand::Merchant(Stamped {
                command: MerchantCommand::Buy { slot, .. },
                ..
            }) => Some(Self::Purchase(*slot)),
            ClientCommand::Merchant(Stamped {
                command: MerchantCommand::Sell { slot, .. },
                ..
            }) => Some(Self::Sale(InventorySlot(*slot))),
            _ => None,
        }
    }
}

/// A submitted operation and whether the purse it was sent against is current.
struct Outstanding {
    merchant_id: u16,
    trade: Trade,
    coin_basis: bool,
}

impl Trade {
    /// Whether a positive result answers this trade's kind, slot and quantity.
    fn answers(&self, update: &MerchantUpdate) -> bool {
        match (self, update) {
            (
                Self::Purchase { slot, quantity },
                MerchantUpdate::Bought {
                    slot: bought,
                    quantity: bought_quantity,
                    ..
                },
            ) => slot == bought && *bought_quantity > 0 && bought_quantity <= quantity,
            (Self::Sale(sale), MerchantUpdate::Sold { slot, quantity, .. }) => {
                *slot >= 0 && sale.answered_by(InventorySlot(*slot), *quantity)
            }
            _ => false,
        }
    }

    /// An explicit refusal identifies a kind but leaves the request slot ambiguous.
    fn refused_by(&self, update: &MerchantUpdate) -> bool {
        is_refusal(update)
            && matches!(
                (self, update),
                (Self::Purchase { .. }, MerchantUpdate::Bought { .. })
                    | (Self::Sale(_), MerchantUpdate::Sold { .. })
            )
    }

    fn key(&self) -> TradeKey {
        match self {
            Self::Purchase { slot, .. } => TradeKey::Purchase(*slot),
            Self::Sale(sale) => TradeKey::Sale(sale.slot),
        }
    }
}

/// The reply explicitly refuses a purchase or sale.
pub(super) const fn is_refusal(update: &MerchantUpdate) -> bool {
    match update {
        MerchantUpdate::Bought { quantity, .. } => *quantity == 0,
        MerchantUpdate::Sold { slot, quantity, .. } => *quantity == 0 || *slot < 0,
        _ => false,
    }
}

/// Which wait a uniquely matched refusal ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Refusal {
    Pending(u16),
    Unanswered,
}

/// The trade waiting for the merchant's echo, if any, and trades released
/// unanswered, whose echoes may still come.
#[derive(Default)]
pub(super) struct MerchantTrades {
    pending: Option<(Outstanding, Instant)>,
    // At most one actual submitted operation per kind/slot. `check` prevents
    // a retry from replacing its unanswered authority, including across shops.
    unanswered: BTreeMap<TradeKey, Outstanding>,
}

impl MerchantTrades {
    /// Whether a purchase or sale is waiting for the merchant.
    pub(super) const fn active(&self) -> bool {
        self.pending.is_some()
    }

    /// Refuses a retry that could mistake an older result for a new trade's.
    /// Other slots remain usable after an unanswered trade releases its hold.
    pub(super) fn check(&self, command: &ClientCommand) -> Result<(), &'static str> {
        if TradeKey::of(command).is_some_and(|key| self.unanswered.contains_key(&key)) {
            Err("An earlier trade from that slot is unanswered; wait for its result before trying again")
        } else {
            Ok(())
        }
    }

    fn records(&self) -> impl Iterator<Item = &Outstanding> {
        self.pending
            .iter()
            .map(|(record, _)| record)
            .chain(self.unanswered.values())
    }

    /// Checks a positive receipt against its transaction's merchant, or an
    /// unmatched receipt or stock removal against the open catalog.
    pub(super) fn receipt_is_current(
        &self,
        merchant_id: u16,
        update: &MerchantUpdate,
        open: bool,
    ) -> bool {
        self.records()
            .find(|record| record.trade.answers(update))
            .map_or(open, |record| record.merchant_id == merchant_id)
    }

    /// A coin delta needs a matching trade and its original known purse basis.
    /// A newer snapshot may already include that effect; do not count it twice.
    pub(super) fn coins_current(&self, update: &MerchantUpdate) -> bool {
        self.records()
            .find(|record| record.trade.answers(update))
            .is_some_and(|record| record.coin_basis)
    }

    /// An absolute purse update supersedes every still-outstanding coin basis.
    pub(super) fn coins_replaced(&mut self) {
        for record in self
            .pending
            .iter_mut()
            .map(|(record, _)| record)
            .chain(self.unanswered.values_mut())
        {
            record.coin_basis = false;
        }
    }

    /// Records a purchase or sale that was handed to transport, and for a sale
    /// what its slot holds.
    pub(super) fn sent(&mut self, command: &ClientCommand, inventory: &Inventory, now: Instant) {
        let (merchant_id, trade) = match command {
            ClientCommand::Merchant(Stamped {
                command:
                    MerchantCommand::Buy {
                        merchant_id,
                        slot,
                        quantity,
                        ..
                    },
                ..
            }) => (
                *merchant_id,
                Trade::Purchase {
                    slot: *slot,
                    quantity: *quantity,
                },
            ),
            ClientCommand::Merchant(Stamped {
                command:
                    MerchantCommand::Sell {
                        merchant_id,
                        slot,
                        quantity,
                        ..
                    },
                ..
            }) => {
                let slot = InventorySlot(*slot);
                (
                    *merchant_id,
                    Trade::Sale(Sale {
                        slot,
                        quantity: *quantity,
                        item: inventory.items().get(&slot).cloned().map(Box::new),
                    }),
                )
            }
            _ => return,
        };
        self.pending = Some((
            Outstanding {
                merchant_id,
                trade,
                coin_basis: true,
            },
            now,
        ));
    }

    /// Settles the trade a merchant echo answers. A sale's echo also returns
    /// the inventory change the server made without reporting it, even when it
    /// comes after the hold was released; an echo for an item the slot no
    /// longer holds, or one that answers no trade, leaves the inventory
    /// untrusted instead of removing what the slot holds now.
    pub(super) fn observe(
        &mut self,
        update: &MerchantUpdate,
        inventory: &Inventory,
    ) -> Option<InventoryUpdate> {
        match update {
            MerchantUpdate::Sold { quantity: 0, .. } => None,
            MerchantUpdate::Sold { slot, quantity, .. } => {
                // A script veto echoes slot -1 so that nothing is removed.
                // Only `refused` can attribute it to an outstanding trade.
                if *slot < 0 {
                    return None;
                }
                let slot = InventorySlot(*slot);
                let Some(Trade::Sale(sale)) = self.answered(update) else {
                    return Some(InventoryUpdate::Invalidated);
                };
                let update = sale.settle(*quantity, inventory);
                if matches!(update, InventoryUpdate::Deduct { .. }) {
                    self.removed(slot, *quantity);
                }
                Some(update)
            }
            // The purchased item arrives in its own item update, so an echo
            // that answers no purchase changes nothing here.
            MerchantUpdate::Bought { .. } => {
                let _ = self.answered(update);
                None
            }
            MerchantUpdate::Closed => {
                self.release();
                None
            }
            _ => None,
        }
    }

    /// Retires a uniquely identified refusal and records which wait ended.
    /// With no wire merchant ID, all transactions of that kind are candidates.
    pub(super) fn refused(
        &mut self,
        update: &MerchantUpdate,
        merchant_id: Option<u16>,
    ) -> Option<Refusal> {
        let (key, merchant_id) = {
            let mut candidates = self.records().filter(|record| {
                merchant_id.is_none_or(|id| record.merchant_id == id)
                    && record.trade.refused_by(update)
            });
            let record = candidates.next()?;
            if candidates.next().is_some() {
                return None;
            }
            (record.trade.key(), record.merchant_id)
        };
        if self
            .pending
            .take_if(|(record, _)| record.trade.key() == key)
            .is_some()
        {
            Some(Refusal::Pending(merchant_id))
        } else {
            self.unanswered.remove(&key).map(|_| Refusal::Unanswered)
        }
    }

    /// The item a remembered sale offered, which an echo of `sold` units
    /// from `slot` answers: the pending sale first, then the one released
    /// unanswered, as `observe` settles them. None when no remembered sale
    /// is answered, or the slot was empty when it was offered.
    pub(super) fn offered(&self, slot: InventorySlot, sold: u32) -> Option<&InventoryItem> {
        self.records()
            .find_map(|record| match &record.trade {
                Trade::Sale(sale) if sale.answered_by(slot, sold) => Some(sale),
                _ => None,
            })
            .and_then(|sale| sale.item.as_deref())
    }

    /// Releases a trade the merchant never answered; true when one was pending.
    pub(super) fn expire(&mut self, now: Instant) -> bool {
        let expired = self
            .pending
            .as_ref()
            .is_some_and(|(_, sent)| now.saturating_duration_since(*sent) >= ANSWER_TIMEOUT);
        if expired {
            self.release();
        }
        expired
    }

    /// Releases the active hold when its merchant disappears, retaining late
    /// settlement authority independently of the catalog.
    pub(super) fn merchant_departed(&mut self, merchant_id: u16) -> bool {
        let pending_here = self
            .pending
            .as_ref()
            .is_some_and(|(record, _)| record.merchant_id == merchant_id);
        if pending_here {
            self.release();
        }
        pending_here
    }

    /// Forgets the trades that can no longer be answered, such as after death.
    pub(super) fn clear(&mut self) {
        self.pending = None;
        self.unanswered.clear();
    }

    /// Stops holding the inventory for the pending trade, keeping it for
    /// an echo that may still come.
    fn release(&mut self) {
        if let Some((mut record, _)) = self.pending.take() {
            record.coin_basis = false;
            self.unanswered.insert(record.trade.key(), record);
        }
    }

    /// Takes the trade a positive result answers, including a late result.
    fn answered(&mut self, update: &MerchantUpdate) -> Option<Trade> {
        if let Some((record, _)) = self
            .pending
            .take_if(|(record, _)| record.trade.answers(update))
        {
            return Some(record.trade);
        }
        let key = self
            .unanswered
            .iter()
            .find_map(|(key, record)| record.trade.answers(update).then_some(*key))?;
        self.unanswered.remove(&key).map(|record| record.trade)
    }

    /// Carries units an echo removed into the other sales remembered from the
    /// same slot, so that their echoes still find the item they offered.
    fn removed(&mut self, slot: InventorySlot, sold: u32) {
        for record in self
            .pending
            .iter_mut()
            .map(|(record, _)| record)
            .chain(self.unanswered.values_mut())
        {
            if let Trade::Sale(sale) = &mut record.trade {
                sale.removed(slot, sold);
            }
        }
    }
}

/// The merchant whose window is open: the rate it charges at, and the most
/// each place on its list can cost, which a purchase is checked against
/// before it goes out. TAKP logs a purchase it refuses for want of coins as
/// a possible hack, so nothing the purse might not cover is sent.
#[derive(Default)]
pub(super) struct OpenMerchant(Option<Window>);

/// An open merchant window.
struct Window {
    merchant_id: u16,
    /// The rate the window opened with.
    rate: f32,
    places: BTreeMap<u32, Listed>,
}

struct Listed {
    most_per_unit: u64,
    charged: bool,
    stack_limit: u32,
    stock: u32,
}

impl Window {
    /// Lists an item at its place: a list quoted before the rate gets its
    /// price as the server charges it.
    fn list(&mut self, listed: &mut MerchantItem, quotes: Quotes) {
        let quote = listed.price;
        listed.price = quotes.unit_price(quote, self.rate);
        self.places.insert(
            listed.slot,
            Listed {
                most_per_unit: quotes.most_per_unit(quote, self.rate),
                charged: listed.item.activation.maximum_charges > 1,
                stack_limit: if listed.item.stack_count.is_some() {
                    listed.item.rules.stack_size
                } else {
                    1
                },
                stock: listed.quantity,
            },
        );
    }
}

impl OpenMerchant {
    /// Follows the merchant's news before anyone hears it: the window
    /// opening at its rate, each item listed, a place gone, the window
    /// closing. A list quoted before the rate gets each price as the server
    /// charges it.
    pub(super) fn explain(&mut self, update: &mut MerchantUpdate, quotes: Quotes) {
        match update {
            MerchantUpdate::Opened {
                merchant_id,
                accepted,
                rate,
            } => {
                self.0 = accepted.then(|| Window {
                    merchant_id: *merchant_id,
                    rate: *rate,
                    places: BTreeMap::new(),
                });
            }
            MerchantUpdate::Item(listed) => {
                if let Some(window) = self.0.as_mut() {
                    window.list(listed, quotes);
                }
            }
            MerchantUpdate::Removed { slot } => {
                if let Some(window) = self.0.as_mut() {
                    window.places.remove(slot);
                }
            }
            MerchantUpdate::Closed => self.0 = None,
            MerchantUpdate::Bought { .. } | MerchantUpdate::Sold { .. } => (),
        }
    }

    /// Replaces the list with a whole one, as `EQMac`'s comes, each price as
    /// the server charges it; the places listed before and not now are
    /// returned, to be told as gone. None while no window is open, which
    /// lists nothing: without its rate, the prices are not known.
    pub(super) fn replace(
        &mut self,
        items: &mut [MerchantItem],
        quotes: Quotes,
    ) -> Option<Vec<u32>> {
        let window = self.0.as_mut()?;
        let before = std::mem::take(&mut window.places);
        for listed in items.iter_mut() {
            window.list(listed, quotes);
        }
        Some(
            before
                .into_keys()
                .filter(|place| !window.places.contains_key(place))
                .collect(),
        )
    }

    /// What the server added to the purse for a sale of `units` of an item
    /// whose base price is `price`, where the sale's echo prices nothing and
    /// a window is open ([`Quotes::sale_price`]).
    pub(super) fn sale_price(&self, quotes: Quotes, price: u32, units: u32) -> Option<u32> {
        let window = self.0.as_ref()?;
        quotes.sale_price(price, window.rate, units)
    }

    /// Checks a purchase against the purse: the most it can cost must be in
    /// it. Both servers price a charged item once whatever the count.
    ///
    /// # Errors
    /// Refuses a place not on the open merchant's list, a purse not known
    /// yet, and a cost the purse may not cover.
    pub(super) fn check_purchase(
        &self,
        slot: u32,
        quantity: u32,
        purse: Option<Coins>,
    ) -> Result<(), &'static str> {
        let listed = self
            .listed(slot)
            .ok_or("That item is not on the merchant's list")?;
        let purse = purse.ok_or("Your coins are not known yet")?;
        let cost = if listed.charged {
            listed.most_per_unit
        } else {
            listed.most_per_unit.saturating_mul(u64::from(quantity))
        };
        if purse.total_copper() < cost {
            return Err("You may not have enough coins for that");
        }
        Ok(())
    }

    /// Whether any merchant's window is open.
    pub(super) fn any_open(&self) -> bool {
        self.0.is_some()
    }

    /// Whether the command names the shop whose stock is in use.
    pub(super) fn is_open(&self, merchant_id: u16) -> bool {
        self.0
            .as_ref()
            .is_some_and(|window| window.merchant_id == merchant_id)
    }

    fn listed(&self, slot: u32) -> Option<&Listed> {
        self.0.as_ref()?.places.get(&slot)
    }

    /// Bounds ordinary Titanium purchases by the decoded item and any finite stock.
    pub(super) fn titanium_quantity_known(&self, slot: u32, quantity: u32) -> bool {
        self.listed(slot).is_some_and(|listed| {
            (1..=listed.stack_limit.max(1)).contains(&quantity)
                && (listed.stock == 0 || quantity <= listed.stock)
        })
    }

    /// Bound ordinary Quarm purchases by decoded stock rather than guessing
    /// quantities for charged, non-stackable or unknown items.
    pub(super) fn quarm_quantity_known(&self, slot: u32, quantity: u32) -> bool {
        self.listed(slot)
            .is_some_and(|listed| (1..=listed.stack_limit.min(20)).contains(&quantity))
    }

    /// Forgets the window, as after death.
    pub(super) fn clear(&mut self) {
        self.0 = None;
    }
}

#[cfg(test)]
mod tests;
