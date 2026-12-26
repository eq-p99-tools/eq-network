//! What a server's record of a slot says about the moves that changed the slot.
//!
//! `EQMac` rejection recovery is a resync followed by a disconnect, not a move ACK.
//! Both `EQMac` servers do it the same way: Quarm (`SecretsOTheP` c2cd265,
//! `docs/quarm-inventory-parity.md`) and TAKP (`EQMacEmu/Server` e517d0b,
//! `zone/inventory.cpp` `Client::SwapItemResync`, line 1561), so
//! `MoveRules::Takp` and `MoveRules::Quarm` share this module.
//!
//! The resync shows a coin in each slot of the refused move before it sends
//! what the slot holds. Any other record that differs from what the moves left
//! in a slot is news from after them: a purchase, loot, a trade or a combine
//! puts an item into a free slot, and a combine or a spell uses one up. It
//! proves the moves instead of refusing them, unless it left the server before
//! one of them got there.
//!
//! One kind of record tells nothing new. Once a bag from the cursor lies in a
//! slot, both servers send what it holds (`Client::SwapItem`: TAKP c905527,
//! line 1535, in the pack and the bank; Quarm 4e606e2, line 2201, in the pack).
use super::REFUSAL_WINDOW;
use eq_network_game::inventory::{
    Inventory, InventoryItem, InventoryMove, InventorySlot, InventoryUpdate,
};
use std::{collections::BTreeMap, time::Instant};

/// The item a resync puts into a slot before it sends what the slot holds: a
/// "Copper Coin" that both servers' `SwapItemResync` name by this ID. TAKP's
/// database has no loot, shop, recipe or ground spawn of it.
const RESYNC_COIN: u32 = 22292;

/// The moves so new that a record may have left the server before they got
/// there.
#[derive(Default)]
pub(super) struct InFlight(Vec<Sent>);

struct Sent {
    /// When it went, or the link last left something unacknowledged.
    since: Instant,
    /// Each slot the move changed, with what was there before.
    before: BTreeMap<InventorySlot, Option<InventoryItem>>,
}

impl Sent {
    /// Whether a record that puts `item` into `root`, or empties it, may have
    /// left the server before this move got there.
    fn unseen(
        &self,
        root: InventorySlot,
        shown: Option<&InventoryItem>,
        item: Option<&InventoryItem>,
    ) -> bool {
        let Some(before) = self.before.get(&root) else {
            return false;
        };
        match (before, item) {
            // What was there may have been used up.
            (before, None) => before.is_some(),
            // But for what a bag holds ([`Repeats`]), the servers tell of
            // changes only, so it left and came back.
            (Some(_), item) if InventoryItem::same_slot_contents(before.as_ref(), item) => false,
            // They fill the cursor only while it's empty.
            (before, Some(_)) if on_cursor(root) => before.is_none(),
            // What the move took away or added to may have changed there.
            (before, Some(item)) => {
                let before = before.as_ref();
                shown.is_some() || before.is_some_and(|before| before.details.id == item.details.id)
            }
        }
    }
}

/// What the bags put down held, which the server is still to send again.
#[derive(Default)]
pub(super) struct Repeats(Vec<InventoryItem>);

impl Repeats {
    /// Notes what lies in the bag that a move just sent puts down.
    pub(super) fn sent(&mut self, request: &InventoryMove, moved: &InventoryUpdate) {
        if let InventoryUpdate::Prediction(items) = moved {
            let put_down = |item: &&InventoryItem| {
                request.from == InventorySlot::CURSOR
                    && item.slot.parent().is_some_and(|(bag, _)| bag == request.to)
            };
            self.0.extend(items.iter().filter(put_down).cloned());
        }
    }

    /// Whether a record only repeats what a bag held when it was put down,
    /// and a later move has changed that place. The server's stream is in
    /// order, so the next record about a place is the repeated one, however
    /// late it comes.
    pub(super) fn outdated(&mut self, inventory: &Inventory, record: &InventoryUpdate) -> bool {
        let InventoryUpdate::Set(items) = record else {
            return false;
        };
        let [item] = items.as_slice() else {
            return false;
        };
        let Some(at) = self.0.iter().position(|held| held.slot == item.slot) else {
            return false;
        };
        let held = self.0.remove(at);
        let same = |held| InventoryItem::same_slot_contents(held, Some(item));
        same(Some(&held)) && !same(inventory.items().get(&item.slot))
    }
}

/// The cursor, or a place in the bag on it.
fn on_cursor(slot: InventorySlot) -> bool {
    slot == InventorySlot::CURSOR || slot.is_in_cursor_bag()
}

/// Whether an unproven move is thought to have put this item somewhere, so
/// that the cursor may still hold it.
fn put_down(inventory: &Inventory, item: &InventoryItem) -> bool {
    inventory.prediction_origins().any(|(slot, _)| {
        inventory.items().get(&slot).is_some_and(|put| {
            put.details.id == item.details.id && put.stack_count == item.stack_count
        })
    })
}

impl InFlight {
    /// Notes a move that was just sent and that `inventory` doesn't show yet.
    pub(super) fn sent(&mut self, now: Instant, inventory: &Inventory, moved: &InventoryUpdate) {
        let InventoryUpdate::Prediction(items) = moved else {
            return;
        };
        let (before, after) = (inventory.items(), by_slot(items));
        let changed = before
            .keys()
            .chain(after.keys())
            .filter(|slot| {
                !InventoryItem::same_slot_contents(before.get(slot), after.get(slot).copied())
            })
            .map(|slot| (*slot, before.get(slot).cloned()));
        self.0.push(Sent {
            since: now,
            before: changed.collect(),
        });
    }

    /// Forgets the moves the server has had for the refusal window. Its stream
    /// is ordered, so by then all it sent before them is here, but only on a
    /// link that leaves nothing we sent unacknowledged.
    pub(super) fn tick(&mut self, now: Instant, acknowledged: bool) {
        if !acknowledged {
            for sent in &mut self.0 {
                sent.since = now;
            }
        }
        self.0
            .retain(|sent| now.saturating_duration_since(sent.since) < REFUSAL_WINDOW);
    }

    /// What the moves left in the slot a contradicting record is about, where
    /// the record can only be from after them. None where it may refuse a move
    /// or may be older than one. An item in `buying` comes after every move
    /// sent, since moves wait for a purchase's answer.
    pub(super) fn left_before(
        &self,
        inventory: &Inventory,
        record: &InventoryUpdate,
        buying: impl Fn(u32) -> bool,
    ) -> Option<InventoryUpdate> {
        let (root, item) = match record {
            InventoryUpdate::Set(items) => {
                let item = items.first()?;
                (item.slot, Some(item))
            }
            InventoryUpdate::Remove(slot) => (*slot, None),
            _ => return None,
        };
        let shown = inventory.items().get(&root);
        // The servers fill only a free slot, and otherwise change an item's
        // count in place or take it away.
        let follows = match (shown, item) {
            (None, None) => false,
            (None, Some(item)) => {
                item.details.id != RESYNC_COIN && !(on_cursor(root) && put_down(inventory, item))
            }
            // More may wait behind the item shown, and a removal there may
            // refuse one taken out of a station.
            (Some(_), _) if on_cursor(root) => false,
            (Some(shown), Some(item)) => {
                shown.details.id == item.details.id && shown.bag_slots == 0
            }
            (Some(_), None) => true,
        };
        let in_bag = root.parent().is_none_or(|(bag, _)| {
            let bag = inventory.items().get(&bag);
            bag.is_some_and(|bag| bag.bag_slots > 0)
        });
        let bought = item.is_some_and(|item| buying(item.details.id));
        let older = !bought && self.0.iter().any(|sent| sent.unseen(root, shown, item));
        if !root.is_held() || !follows || !in_bag || older {
            return None;
        }
        if shown.is_none() {
            return Some(InventoryUpdate::Remove(root));
        }
        let inside = |slot: InventorySlot| slot.parent().is_some_and(|(parent, _)| parent == root);
        let left = inventory
            .items()
            .values()
            .filter(|item| item.slot == root || inside(item.slot));
        Some(InventoryUpdate::Set(left.cloned().collect()))
    }
}

fn by_slot(items: &[InventoryItem]) -> BTreeMap<InventorySlot, &InventoryItem> {
    items.iter().map(|item| (item.slot, item)).collect()
}

/// Whether a server replacement contradicts any locally predicted slot it
/// covers. A resync's root-only bag packet cannot certify its contents.
pub(super) fn contradicts(inventory: &Inventory, update: &InventoryUpdate) -> bool {
    // The reducer alone owns the narrow arrival proof. A new cursor item can
    // extend a mass bound without contradicting or confirming other slots.
    if inventory.can_rebase_cursor_arrival(update) {
        return false;
    }
    let (root, items) = match update {
        InventoryUpdate::Set(items) => {
            let Some(item) = items.first() else {
                return false;
            };
            (item.slot, items.as_slice())
        }
        InventoryUpdate::Remove(slot) => (*slot, &[][..]),
        _ => return false,
    };
    inventory.prediction_origins().any(|(slot, _)| {
        (slot == root || slot.parent().is_some_and(|(parent, _)| parent == root))
            && !InventoryItem::same_slot_contents(
                inventory.items().get(&slot),
                items.iter().find(|item| item.slot == slot),
            )
    })
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use eq_network_game::food::FoodCommand;
    use eq_network_game::money::CoinCommand;
    use eq_network_game::{
        food::AutoEat,
        inventory::MoveQuantity,
        money::{Coin, CoinPlace, CoinTransfer},
    };
    use eq_network_game::{merchant::MerchantCommand, stamp::Stamp};

    /// The item 42 at `slot`.
    fn item(slot: i32) -> InventoryItem {
        super::super::super::feature::testing::item(slot)
    }

    /// An inventory that shows a move just sent, and the moves in flight.
    fn moved(
        at: Instant,
        before: Vec<InventoryItem>,
        after: Vec<InventoryItem>,
    ) -> (Inventory, resync::InFlight) {
        let mut inventory = Inventory::default();
        inventory.apply(InventoryUpdate::Snapshot(before));
        let update = InventoryUpdate::Prediction(after);
        let mut in_flight = resync::InFlight::default();
        in_flight.sent(at, &inventory, &update);
        inventory.apply(update);
        (inventory, in_flight)
    }

    #[test]
    fn a_move_the_server_has_not_acknowledged_stays_in_flight() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let (inventory, mut in_flight) = moved(start, vec![item(22)], vec![item(23)]);
        let mut one_less = item(22);
        one_less.stack_count = Some(1);
        let back = InventoryUpdate::Set(vec![one_less]);
        for (now, acknowledged, proved) in [
            (at(1), true, false),
            (at(5), false, false),
            (at(6), true, false),
            (at(7), true, true),
        ] {
            in_flight.tick(now, acknowledged);
            let left = in_flight.left_before(&inventory, &back, |_| false);
            assert_eq!(
                left,
                proved.then_some(InventoryUpdate::Remove(InventorySlot(22)))
            );
        }
    }

    #[test]
    fn the_next_record_about_a_place_in_a_bag_put_down_is_the_repeated_one() {
        let put_down = InventoryMove {
            revision: 0,
            sequence: None,
            from: InventorySlot::CURSOR,
            to: InventorySlot(23),
            quantity: MoveQuantity::Whole,
        };
        let mut repeats = resync::Repeats::default();
        repeats.sent(&put_down, &InventoryUpdate::Prediction(vec![item(261)]));
        let elsewhere = Inventory::default();
        // It may differ: one was used up before the bag was put down.
        let mut one_less = item(261);
        one_less.stack_count = Some(1);
        for record in [item(262), one_less, item(261)] {
            assert!(!repeats.outdated(&elsewhere, &InventoryUpdate::Set(vec![record])));
        }
    }

    #[test]
    fn only_a_record_of_a_slot_of_the_players_own_proves_a_move() {
        let mut bag = item(22);
        bag.bag_slots = 10;
        for (slot, bag_at, proves) in [
            (13, None, true),
            (22, None, true),
            (30, None, true),
            (2000, None, true),
            // A place in a bag, while the bag is there.
            (251, Some(22), true),
            (331, Some(30), true),
            (2031, Some(2000), true),
            (251, Some(23), false),
            (331, None, false),
            // The trade window and a station.
            (3000, None, false),
            (4000, None, false),
        ] {
            bag.slot = InventorySlot(bag_at.unwrap_or(29));
            let (before, after) = (vec![bag.clone(), item(slot)], vec![bag.clone()]);
            let (inventory, in_flight) = moved(Instant::now(), before, after);
            let mut news = item(slot);
            news.details.id = 1000;
            let news = InventoryUpdate::Set(vec![news]);
            let left = in_flight.left_before(&inventory, &news, |_| false);
            assert_eq!(left.is_some(), proves, "{slot}");
        }
    }

    #[test]
    fn item_coin_merchant_and_meal_permissions_are_independent() {
        let commands = [
            ClientCommand::Inventory(Stamp::now(5).on(InventoryCommand::Move(InventoryMove {
                sequence: None,
                revision: 0,
                from: InventorySlot(22),
                to: InventorySlot::CURSOR,
                quantity: MoveQuantity::Whole,
            }))),
            ClientCommand::Coins(
                Stamp {
                    session_id: 5,
                    created: Instant::now(),
                }
                .on(CoinCommand::Move {
                    transfer: CoinTransfer {
                        from: CoinPlace::Purse,
                        to: CoinPlace::Cursor,
                        coin: Coin::Gold,
                        into: Coin::Gold,
                        amount: 1,
                    },
                }),
            ),
            ClientCommand::Merchant(
                Stamp {
                    session_id: 5,
                    created: Instant::now(),
                }
                .on(MerchantCommand::Shop {
                    merchant_id: 9,
                    own_id: 7,
                    open: true,
                }),
            ),
            ClientCommand::Food(
                Stamp {
                    session_id: 5,
                    created: Instant::now(),
                }
                .on(FoodCommand::Consume {
                    slot: InventorySlot(22),
                }),
            ),
        ];
        for bits in 0..16 {
            let allows = Allowances {
                items: bits & 1 != 0,
                ground_drop: false,
                coins: bits & 2 != 0,
                merchants: bits & 4 != 0,
                meals: bits & 8 != 0,
                ..Allowances::default()
            };
            let belongings = Belongings::under(
                eq_network_game::server_rules::Server::Quarm.rules(),
                Quotes::of(eq_network_game::GameDialect::EqMac),
                allows,
                AutoEat::Anything,
            )
            .unwrap();
            for (bit, command) in commands.iter().enumerate() {
                assert_eq!(belongings.owns(command), bits & (1 << bit) != 0);
            }
        }
    }
}
