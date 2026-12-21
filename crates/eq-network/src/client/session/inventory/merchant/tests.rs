use super::*;
use crate::client::session::feature::testing::{self, item};
use eq_network_game::stamp::Stamp;
use eq_network_game::targets::TargetCommand;
use std::time::Duration;

/// How long the merchant may take to answer.
const LIMIT: Duration = Duration::from_secs(3);

fn sent(trades: &mut MerchantTrades, command: &ClientCommand, inventory: &Inventory, now: Instant) {
    let outcome = testing::run(|out| {
        out.now = now;
        trades.ask(command, inventory, 1, out)
    });
    assert!(outcome.result.is_ok());
}

fn expire(trades: &mut MerchantTrades, now: Instant) -> bool {
    testing::run(|out| trades.tick(now, 1, out)).result.unwrap()
}

fn sell(slot: i32) -> ClientCommand {
    ClientCommand::Merchant(
        Stamp {
            session_id: 1,
            created: Instant::now(),
        }
        .on(MerchantCommand::Sell {
            merchant_id: 7,
            own_id: 3,
            slot,
            quantity: 2,
        }),
    )
}

fn buy(slot: u32) -> ClientCommand {
    ClientCommand::Merchant(
        Stamp {
            session_id: 1,
            created: Instant::now(),
        }
        .on(MerchantCommand::Buy {
            merchant_id: 7,
            own_id: 3,
            slot,
            quantity: 1,
        }),
    )
}

/// Two items, in slots 24 and 25.
fn inventory() -> Inventory {
    let mut inventory = Inventory::default();
    inventory.apply(InventoryUpdate::Snapshot(vec![item(24), item(25)]));
    inventory
}

fn echo(slot: i32) -> MerchantUpdate {
    MerchantUpdate::Sold {
        slot,
        quantity: 2,
        price: 40,
    }
}

fn deduct(slot: i32) -> InventoryUpdate {
    InventoryUpdate::Deduct {
        slot: InventorySlot(slot),
        quantity: 2,
    }
}

#[test]
fn a_zero_sale_does_not_answer_a_purchase_or_invalidate_its_items() {
    let mut trades = MerchantTrades::default();
    let inventory = inventory();
    sent(&mut trades, &buy(3), &inventory, Instant::now());
    let zero = MerchantUpdate::Sold {
        slot: 30,
        quantity: 0,
        price: 0,
    };
    assert_eq!(trades.refused(&zero, None), None);
    assert_eq!(trades.observe(&zero, &inventory), None);
    assert!(trades.active());
}

#[test]
fn a_sale_holds_until_its_echo_removes_the_units() {
    let start = Instant::now();
    let inventory = inventory();
    let mut trades = MerchantTrades::default();
    sent(
        &mut trades,
        &ClientCommand::Target(Stamp::now(1).on(TargetCommand::Select {
            request_id: 1,
            spawn_id: None,
            expected_pet: None,
        })),
        &inventory,
        start,
    );
    assert!(!trades.active());
    sent(&mut trades, &sell(25), &inventory, start);
    assert!(trades.active());
    assert!(!expire(&mut trades, start + Duration::from_secs(1)));
    assert_eq!(trades.observe(&echo(25), &inventory), Some(deduct(25)));
    assert!(!trades.active());
}

#[test]
fn vetoed_and_unanswered_trades_release_without_removing_anything() {
    let start = Instant::now();
    let inventory = inventory();
    let mut trades = MerchantTrades::default();
    sent(&mut trades, &sell(25), &inventory, start);
    assert_eq!(trades.refused(&echo(-1), None), Some(Refusal::Pending(7)));
    assert_eq!(trades.observe(&echo(-1), &inventory), None);
    assert!(!trades.active());
    sent(&mut trades, &buy(3), &inventory, start);
    assert!(!expire(&mut trades, start + Duration::from_secs(1)));
    assert!(trades.active());
    assert!(expire(&mut trades, start + LIMIT));
    assert!(!trades.active());
    assert!(!expire(&mut trades, start + LIMIT * 2));
}

#[test]
fn a_late_echo_removes_the_units_while_the_slot_holds_the_item_sold() {
    let start = Instant::now();
    let inventory = inventory();
    let mut trades = MerchantTrades::default();
    sent(&mut trades, &sell(25), &inventory, start);
    assert!(expire(&mut trades, start + LIMIT));
    assert!(!trades.active());
    assert_eq!(trades.observe(&echo(25), &inventory), Some(deduct(25)));
    // That sale is settled: another echo for the slot answers nothing.
    assert_eq!(
        trades.observe(&echo(25), &inventory),
        Some(InventoryUpdate::Invalidated)
    );
}

#[test]
fn a_late_echo_never_removes_what_took_the_items_place() {
    let start = Instant::now();
    let mut inventory = inventory();
    let mut trades = MerchantTrades::default();
    sent(&mut trades, &sell(25), &inventory, start);
    expire(&mut trades, start + LIMIT);
    let mut replacement = item(25);
    replacement.details.id += 1;
    inventory.apply(InventoryUpdate::Set(vec![replacement.clone()]));
    inventory.apply(trades.observe(&echo(25), &inventory).unwrap());
    assert!(inventory.stale());
    assert_eq!(inventory.items()[&InventorySlot(25)], replacement);
}

#[test]
fn late_echoes_for_two_sales_from_one_stack_each_remove_their_units() {
    let start = Instant::now();
    let mut stack = item(25);
    stack.stack_count = Some(5);
    let mut inventory = Inventory::default();
    inventory.apply(InventoryUpdate::Snapshot(vec![stack]));
    let mut trades = MerchantTrades::default();
    sent(&mut trades, &sell(25), &inventory, start);
    expire(&mut trades, start + LIMIT);
    sent(&mut trades, &sell(25), &inventory, start + LIMIT);
    for _ in 0..2 {
        let update = trades.observe(&echo(25), &inventory).unwrap();
        assert_eq!(update, deduct(25));
        inventory.apply(update);
    }
    assert!(!trades.active());
    assert!(!inventory.stale());
    assert_eq!(inventory.items()[&InventorySlot(25)].stack_count, Some(1));
    // Both sales are settled: a third echo answers nothing.
    assert_eq!(
        trades.observe(&echo(25), &inventory),
        Some(InventoryUpdate::Invalidated)
    );
}

#[test]
fn an_echo_never_removes_an_identical_item_put_where_a_sold_one_was() {
    let start = Instant::now();
    let mut inventory = inventory();
    let mut trades = MerchantTrades::default();
    sent(&mut trades, &sell(25), &inventory, start);
    expire(&mut trades, start + LIMIT);
    sent(&mut trades, &sell(25), &inventory, start + LIMIT);
    let update = trades.observe(&echo(25), &inventory).unwrap();
    assert_eq!(update, deduct(25));
    inventory.apply(update);
    // An identical item put in its place is not the one the other sale
    // offered, which has left.
    inventory.apply(InventoryUpdate::Set(vec![item(25)]));
    assert_eq!(
        trades.observe(&echo(25), &inventory),
        Some(InventoryUpdate::Invalidated)
    );
}

#[test]
fn a_late_echo_settles_its_own_sale_and_leaves_a_newer_trade_held() {
    let start = Instant::now();
    let inventory = inventory();
    let mut trades = MerchantTrades::default();
    sent(&mut trades, &sell(25), &inventory, start);
    expire(&mut trades, start + LIMIT);
    sent(&mut trades, &sell(24), &inventory, start + LIMIT);
    assert_eq!(trades.observe(&echo(25), &inventory), Some(deduct(25)));
    assert!(trades.active(), "the newer sale's hold was released");
    assert_eq!(trades.observe(&echo(24), &inventory), Some(deduct(24)));
    assert!(!trades.active());
}

#[test]
fn echoes_that_answer_no_trade_never_settle_the_pending_one() {
    let inventory = inventory();
    let mut trades = MerchantTrades::default();
    sent(&mut trades, &sell(25), &inventory, Instant::now());
    assert_eq!(
        trades.observe(&echo(24), &inventory),
        Some(InventoryUpdate::Invalidated)
    );
    assert!(trades.active());
    // A purchase's item comes in its own update; its echo changes nothing.
    let bought = MerchantUpdate::Bought {
        slot: 25,
        quantity: 2,
        price: 1,
    };
    assert_eq!(trades.observe(&bought, &inventory), None);
    assert!(trades.active());
    // More units than were offered answer nothing either.
    let more = MerchantUpdate::Sold {
        slot: 25,
        quantity: 3,
        price: 60,
    };
    assert_eq!(
        trades.observe(&more, &inventory),
        Some(InventoryUpdate::Invalidated)
    );
    assert!(trades.active());
}

#[test]
fn a_purchase_echo_releases_only_its_own_purchase() {
    let inventory = inventory();
    let mut trades = MerchantTrades::default();
    sent(&mut trades, &buy(3), &inventory, Instant::now());
    let other = MerchantUpdate::Bought {
        slot: 4,
        quantity: 1,
        price: 10,
    };
    assert_eq!(trades.observe(&other, &inventory), None);
    assert!(trades.active());
    let bought = MerchantUpdate::Bought {
        slot: 3,
        quantity: 1,
        price: 10,
    };
    assert_eq!(trades.observe(&bought, &inventory), None);
    assert!(!trades.active());
}

#[test]
fn closing_the_merchant_releases_the_hold_and_a_late_echo_still_settles() {
    let inventory = inventory();
    let mut trades = MerchantTrades::default();
    sent(&mut trades, &sell(25), &inventory, Instant::now());
    assert_eq!(trades.closed(Instant::now(), None), true);
    assert!(!trades.active());
    assert_eq!(trades.observe(&echo(25), &inventory), Some(deduct(25)));
}

#[test]
fn an_echo_of_nothing_bought_ends_a_pending_purchase_as_refused() {
    let start = Instant::now();
    let mut trades = MerchantTrades::default();
    let nothing = MerchantUpdate::Bought {
        slot: 0,
        quantity: 0,
        price: 0,
    };
    // Answering no purchase, it ends nothing.
    assert_eq!(trades.refused(&nothing, None), None);
    sent(&mut trades, &sell(25), &inventory(), start);
    assert_eq!(trades.refused(&nothing, None), None);
    assert!(trades.active());
    trades.clear();
    sent(&mut trades, &buy(4), &inventory(), start);
    assert_eq!(trades.refused(&nothing, None), Some(Refusal::Pending(7)));
    assert!(!trades.active());
    // A purchase echoed with units bought is not a refusal.
    sent(&mut trades, &buy(4), &inventory(), start);
    assert_eq!(
        trades.refused(
            &MerchantUpdate::Bought {
                slot: 4,
                quantity: 1,
                price: 25
            },
            None
        ),
        None
    );
}

/// A merchant opened at `rate`, listing an item at place 3 for `quote`,
/// and a charged one at place 4.
fn opened(quotes: Quotes, rate: f32, quote: u32) -> (OpenMerchant, MerchantUpdate) {
    let mut merchant = OpenMerchant::default();
    merchant.explain(
        &mut MerchantUpdate::Opened {
            merchant_id: 9,
            accepted: true,
            rate,
        },
        quotes,
    );
    let mut listed = MerchantUpdate::Item(Box::new(eq_network_game::merchant::MerchantItem {
        slot: 3,
        price: quote,
        quantity: 0,
        item: item(3),
    }));
    merchant.explain(&mut listed, quotes);
    let mut charged = item(4);
    charged.activation.maximum_charges = 5;
    merchant.explain(
        &mut MerchantUpdate::Item(Box::new(eq_network_game::merchant::MerchantItem {
            slot: 4,
            price: quote,
            quantity: 0,
            item: charged,
        })),
        quotes,
    );
    (merchant, listed)
}

#[test]
fn a_whole_list_replaces_the_last_and_names_the_places_gone() {
    let (mut merchant, _) = opened(Quotes::BeforeRate, 1.25, 100);
    // A new list: place 3 at 80 before the rate, and place 5; 4 is gone.
    let mut list = [3, 5].map(|slot| eq_network_game::merchant::MerchantItem {
        slot,
        price: 80,
        quantity: 0,
        item: item(i32::try_from(slot).unwrap()),
    });
    assert_eq!(
        merchant.replace(&mut list, Quotes::BeforeRate),
        Some(vec![4])
    );
    assert_eq!(list.each_ref().map(|listed| listed.price), [100, 100]);
    assert_eq!(
        merchant.check_purchase(5, 1, Some(Coins::from_copper(102))),
        Ok(())
    );
    assert!(merchant
        .check_purchase(4, 1, Some(Coins::from_copper(1000)))
        .is_err());
    // With no window open, nothing is listed.
    let mut closed = OpenMerchant::default();
    assert_eq!(closed.replace(&mut list, Quotes::BeforeRate), None);
    assert_eq!(closed.sale_price(Quotes::BeforeRate, 100, 1), None);
    // What TAKP adds for a sale, at the window's rate.
    assert_eq!(merchant.sale_price(Quotes::BeforeRate, 100, 2), Some(160));
    assert_eq!(merchant.sale_price(Quotes::WithRate, 100, 2), None);
}

#[test]
fn a_list_quoted_before_the_rate_is_told_at_the_price_charged() {
    let (_, listed) = opened(Quotes::BeforeRate, 1.25, 100);
    assert!(matches!(listed, MerchantUpdate::Item(item) if item.price == 125));
    let (_, listed) = opened(Quotes::WithRate, 1.25, 100);
    assert!(matches!(listed, MerchantUpdate::Item(item) if item.price == 100));
}

#[test]
fn a_purchase_goes_out_only_when_the_purse_covers_the_most_it_can_cost() {
    let gold = |gold| {
        Some(Coins {
            gold,
            ..Coins::default()
        })
    };
    // EQEmu charges what it lists: two at 100 copper each.
    let (merchant, _) = opened(Quotes::WithRate, 1.0, 100);
    assert_eq!(merchant.check_purchase(3, 2, gold(2)), Ok(()));
    assert!(merchant.check_purchase(3, 3, gold(2)).is_err());
    // A charged item costs one unit's price whatever the count.
    assert_eq!(merchant.check_purchase(4, 5, gold(1)), Ok(()));
    // TAKP: 100 before a rate of 1.25 costs at most 127 a unit.
    let (merchant, _) = opened(Quotes::BeforeRate, 1.25, 100);
    assert!(merchant
        .check_purchase(3, 2, Some(Coins::from_copper(253)))
        .is_err());
    assert_eq!(
        merchant.check_purchase(3, 2, Some(Coins::from_copper(254))),
        Ok(())
    );
    // An unlisted place, an unknown purse, and a closed window.
    assert!(merchant.check_purchase(5, 1, gold(10)).is_err());
    assert!(merchant.check_purchase(3, 1, None).is_err());
    let (mut merchant, _) = opened(Quotes::WithRate, 1.0, 100);
    merchant.explain(&mut MerchantUpdate::Removed { slot: 3 }, Quotes::WithRate);
    assert!(merchant.check_purchase(3, 1, gold(10)).is_err());
    merchant.explain(&mut MerchantUpdate::Closed, Quotes::WithRate);
    assert!(merchant.check_purchase(4, 1, gold(10)).is_err());
    // A refused opening opens nothing.
    let mut merchant = OpenMerchant::default();
    merchant.explain(
        &mut MerchantUpdate::Opened {
            merchant_id: 9,
            accepted: false,
            rate: 1.0,
        },
        Quotes::WithRate,
    );
    assert!(merchant.check_purchase(3, 1, gold(10)).is_err());
}

#[test]
fn the_item_a_remembered_sale_offered_is_what_its_echo_answers() {
    let start = Instant::now();
    let mut trades = MerchantTrades::default();
    sent(&mut trades, &sell(25), &inventory(), start);
    assert_eq!(trades.offered(InventorySlot(25), 2), Some(&item(25)));
    // Another slot, or more units than were offered, answer nothing.
    assert_eq!(trades.offered(InventorySlot(24), 2), None);
    assert_eq!(trades.offered(InventorySlot(25), 3), None);
    // Released unanswered, it is still remembered.
    assert!(expire(&mut trades, start + LIMIT));
    assert_eq!(trades.offered(InventorySlot(25), 2), Some(&item(25)));
}

#[test]
fn after_death_an_echo_answers_nothing() {
    let inventory = inventory();
    let start = Instant::now();
    let mut trades = MerchantTrades::default();
    sent(&mut trades, &sell(25), &inventory, start);
    expire(&mut trades, start + LIMIT);
    sent(&mut trades, &sell(24), &inventory, start + LIMIT);
    trades.clear();
    assert!(!trades.active());
    assert_eq!(
        trades.observe(&echo(25), &inventory),
        Some(InventoryUpdate::Invalidated)
    );
}
