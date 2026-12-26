//! Records of slots the player's moves changed before, on the servers whose
//! records, and not silence, settle a move.
use super::*;
use eq_network_game::{
    inventory::Inventory,
    loot::{LootCommand, LootResponse, LootUpdate},
    merchant::{MerchantCommand, MerchantItem, MerchantUpdate},
    money::Wallet,
    world::SpawnKind,
};

const MAC: [ServerProtocol; 2] = [ServerProtocol::Takp, ServerProtocol::Quarm];

/// The session, and a host that follows the inventory it tells of.
struct Play {
    protocol: ServerProtocol,
    features: Features,
    world: World,
    host: Inventory,
}

impl Play {
    fn new(protocol: ServerProtocol, items: Vec<InventoryItem>) -> Self {
        let mut host = Inventory::default();
        host.apply(InventoryUpdate::Snapshot(items.clone()));
        let (features, world) = setup(protocol, items);
        Self {
            protocol,
            features,
            world,
            host,
        }
    }

    fn follow(&mut self, events: Vec<ClientEvent>) {
        for event in events {
            if let ClientEvent::World(
                WorldEvent::Inventory(update)
                | WorldEvent::InventoryAnswer(Admitted {
                    event:
                        InventoryAnswer::Action {
                            update: Some(update),
                            ..
                        },
                    ..
                }),
            ) = event
            {
                self.host.apply(update);
            }
        }
    }

    /// Moves a whole item. True when the move went out.
    fn moves(&mut self, from: i32, to: i32) -> bool {
        let request = command(&self.world, from, to, MoveQuantity::Whole);
        let outcome = submit(self.protocol, &mut self.features, &mut self.world, &request);
        outcome.result.unwrap();
        self.follow(outcome.events);
        !outcome.sent.is_empty()
    }

    /// Hears a record of the server's; the host hears it after the session,
    /// unless the session keeps it from everyone.
    fn hears(&mut self, update: InventoryUpdate) {
        let mut message = Message::Event(WorldEvent::Inventory(update));
        self.features
            .explain(&mut message, &self.world, Instant::now());
        let wire = servers::server_type(self.protocol).wire();
        let outcome = testing::run_on(wire, |out| {
            self.features.observe(&message, &mut self.world, out)
        });
        outcome.result.unwrap();
        self.follow(outcome.events);
        if let Message::Event(WorldEvent::Inventory(update)) = message {
            self.host.apply(update);
        }
    }

    /// Lets the refusal window pass on a link that acknowledges everything.
    fn waits(&mut self) {
        let wire = servers::server_type(self.protocol).wire();
        let later = Instant::now() + Duration::from_secs(3);
        testing::run_on(wire, |out| self.features.tick(later, &mut self.world, out))
            .result
            .unwrap();
    }

    /// Opens a shop that sells `item`, and buys one.
    fn buys(&mut self, item: InventoryItem) {
        self.world.spawns.insert(testing::spawn(9, SpawnKind::Npc));
        *self.world.coins = Wallet {
            purse: Some(Coins::from_copper(1000)),
            ..Wallet::default()
        }
        .into();
        let mut opened = Message::Event(WorldEvent::Merchant(MerchantUpdate::Opened {
            merchant_id: 9,
            accepted: true,
            rate: 1.0,
        }));
        self.features
            .explain(&mut opened, &self.world, Instant::now());
        let stock = Message::MerchantList(vec![MerchantItem {
            slot: 3,
            price: 100,
            quantity: 0,
            item,
        }]);
        let buy = ClientCommand::Merchant(Stamp::now(5).on(MerchantCommand::Buy {
            merchant_id: 9,
            own_id: 7,
            slot: 3,
            quantity: 1,
        }));
        let wire = servers::server_type(self.protocol).wire();
        let outcome = testing::run_on(wire, |out| {
            self.features.observe(&stock, &mut self.world, out)?;
            self.features.handle(&buy, &mut self.world, out)
        });
        assert!(outcome.result.unwrap());
        assert_eq!(outcome.sent.len(), 1);
    }

    /// Sends a loot command, and hears what the server answers.
    fn loots(&mut self, command: LootCommand, answers: Vec<LootUpdate>) {
        let command = ClientCommand::Looting(Stamp::now(5).on(command));
        let wire = servers::server_type(self.protocol).wire();
        let outcome = testing::run_on(wire, |out| {
            self.features.handle(&command, &mut self.world, out)
        });
        assert!(outcome.result.unwrap());
        assert_eq!(outcome.sent.len(), 1);
        self.hears_of_loot(answers);
    }

    fn hears_of_loot(&mut self, updates: Vec<LootUpdate>) {
        let wire = servers::server_type(self.protocol).wire();
        for update in updates {
            let mut message = Message::Event(WorldEvent::Loot(update));
            self.features
                .explain(&mut message, &self.world, Instant::now());
            assert!(matches!(message, Message::Event(_)), "{message:?}");
            testing::run_on(wire, |out| {
                self.features.observe(&message, &mut self.world, out)
            })
            .result
            .unwrap();
        }
    }

    /// Opens a corpse with one item.
    fn opens_corpse(&mut self) {
        let corpse = testing::spawn(9, SpawnKind::NpcCorpse);
        self.world.spawns.insert(corpse);
        let listing = vec![
            LootUpdate::Opened {
                response: LootResponse::Normal,
                coins: Coins::default(),
            },
            LootUpdate::Item {
                place: 0,
                item: Box::new(testing::item(0)),
            },
            LootUpdate::Listed { corpse_id: 9 },
        ];
        self.loots(LootCommand::Open { corpse_id: 9 }, listing);
    }

    /// Whether session and host, which show the same, still move items.
    fn usable(&self) -> bool {
        assert_eq!(self.host.items(), self.world.inventory.items());
        assert_eq!(self.host.stale(), self.world.inventory.stale());
        !self.host.stale()
    }

    /// Each slot shown with its item's ID and count.
    fn shown(&self) -> Vec<(i32, u32, Option<u32>)> {
        self.host
            .items()
            .values()
            .map(|item| (item.slot.0, item.details.id, item.stack_count))
            .collect()
    }
}

fn other(slot: i32, id: u32) -> InventoryItem {
    let mut item = testing::item(slot);
    item.details.id = id;
    item
}

#[test]
fn another_item_in_an_emptied_slot_leaves_the_inventory_usable() {
    for protocol in MAC {
        let mut play = Play::new(protocol, vec![testing::item(22)]);
        assert!(play.moves(22, 30) && play.moves(30, 23));
        // Loot, a purchase or a trade fills the first free slot.
        play.hears(InventoryUpdate::Set(vec![other(22, 1000)]));
        assert!(play.usable(), "{protocol:?}");
        assert_eq!(play.shown(), [(22, 1000, None), (23, 42, None)]);
        assert!(play.moves(22, 30) && play.moves(30, 24));
    }
}

#[test]
fn the_item_a_move_took_away_is_back_only_once_no_older_record_can_come() {
    for protocol in MAC {
        // At once, 9 may tell of one used before the first move. 10 tells of
        // no change, so the stack came back: from a trade, for example.
        for (count, waits, usable) in [(9, false, false), (9, true, true), (10, false, true)] {
            let mut play = Play::new(protocol, vec![stack(22, 10)]);
            assert!(play.moves(22, 30) && play.moves(30, 23));
            if waits {
                play.waits();
            }
            play.hears(InventoryUpdate::Set(vec![stack(22, count)]));
            assert_eq!(play.usable(), usable, "{protocol:?} {count}");
            assert_eq!(play.moves(22, 30), usable, "{protocol:?} {count}");
        }
    }
}

#[test]
fn a_bought_item_comes_after_every_move() {
    // On Quarm nothing can be bought while the cursor's moves are unproven.
    let mut play = Play::new(ServerProtocol::Takp, vec![stack(22, 10)]);
    assert!(play.moves(22, 30) && play.moves(30, 23));
    play.buys(stack(3, 1));
    // The server puts it onto the stack just moved, or into the free slot.
    play.hears(InventoryUpdate::Set(vec![stack(23, 11)]));
    assert!(play.usable());
    play.hears(InventoryUpdate::Set(vec![stack(22, 1)]));
    assert!(play.usable());
    assert_eq!(play.shown(), [(22, 42, Some(1)), (23, 42, Some(11))]);
}

#[test]
fn a_moved_stack_grows_only_once_no_older_record_can_come() {
    for protocol in MAC {
        for waits in [false, true] {
            let mut play = Play::new(protocol, vec![stack(22, 10)]);
            assert!(play.moves(22, 30) && play.moves(30, 23));
            if waits {
                play.waits();
            }
            play.hears(InventoryUpdate::Set(vec![stack(23, 12)]));
            assert_eq!(play.usable(), waits, "{protocol:?}");
        }
    }
}

#[test]
fn the_answer_to_a_loot_request_settles_the_moves_sent_before_it() {
    for protocol in MAC {
        // Onto the cursor, the stack just moved, or the free slot. Where the
        // moves came later, the first of them took the stack with the item.
        for (moves_first, looted) in [
            (true, stack(30, 10)),
            (true, stack(23, 11)),
            (true, stack(22, 1)),
            (false, stack(30, 1)),
            (false, stack(22, 11)),
        ] {
            let take = LootCommand::Take {
                corpse_id: 9,
                own_id: 7,
                place: 0,
                auto: looted.slot != InventorySlot::CURSOR,
            };
            let mut play = Play::new(protocol, vec![stack(22, 10)]);
            play.opens_corpse();
            if moves_first {
                assert!(play.moves(22, 30) && play.moves(30, 23));
                play.loots(take, vec![LootUpdate::Acknowledged { place: 0 }]);
            } else {
                play.loots(take, Vec::new());
                assert!(play.moves(22, 30) && play.moves(30, 23));
                play.hears_of_loot(vec![LootUpdate::Acknowledged { place: 0 }]);
            }
            let slot = looted.slot;
            play.hears(InventoryUpdate::Set(vec![looted]));
            assert_eq!(play.usable(), moves_first, "{protocol:?} {slot:?}");
            assert_eq!(play.host.predicted(), !moves_first, "{protocol:?}");
        }
    }
}

#[test]
fn an_item_reaches_the_cursor_only_once_no_older_record_can_come() {
    for protocol in MAC {
        // Five bought while no other place is free. Ten may be the stack
        // just put down, if the server never did that.
        for (count, waits, usable) in [(5, false, false), (5, true, true), (10, true, false)] {
            let mut play = Play::new(protocol, vec![stack(22, 10)]);
            assert!(play.moves(22, 30) && play.moves(30, 23));
            if waits {
                play.waits();
            }
            play.hears(InventoryUpdate::Set(vec![stack(30, count)]));
            assert_eq!(play.usable(), usable, "{protocol:?} {count}");
        }
    }
}

#[test]
fn a_bag_put_onto_the_cursor_brings_what_it_holds() {
    for protocol in MAC {
        for waits in [false, true] {
            let mut bag = other(22, 1000);
            bag.bag_slots = 10;
            let mut play = Play::new(protocol, vec![bag.clone(), testing::item(251)]);
            assert!(play.moves(22, 30) && play.moves(30, 23));
            if waits {
                play.waits();
            }
            // A trade hands one over while no pack slot is free.
            bag.slot = InventorySlot::CURSOR;
            play.hears(InventoryUpdate::Cursor(vec![bag]));
            play.hears(InventoryUpdate::Set(vec![other(331, 1001)]));
            assert_eq!(play.usable(), waits, "{protocol:?}");
            assert_eq!(play.shown()[3], (331, 1001, None));
        }
    }
}

#[test]
fn a_moved_item_can_be_used_up() {
    for protocol in MAC {
        // Nothing was in the slot before, so only the moved item can have gone.
        let mut play = Play::new(protocol, vec![testing::item(22)]);
        assert!(play.moves(22, 30) && play.moves(30, 23));
        play.hears(InventoryUpdate::Remove(InventorySlot(23)));
        assert!(play.usable(), "{protocol:?}");
        assert_eq!(play.shown(), []);
        // A bag goes with what it holds.
        let mut bag = other(22, 1000);
        bag.bag_slots = 10;
        let mut play = Play::new(protocol, vec![bag, testing::item(251)]);
        assert!(play.moves(22, 30) && play.moves(30, 23));
        assert_eq!(play.shown(), [(23, 1000, None), (261, 42, None)]);
        play.hears(InventoryUpdate::Remove(InventorySlot(23)));
        assert!(play.usable(), "{protocol:?}");
        assert_eq!(play.shown(), []);
        // What was there before may have gone before it was exchanged.
        for waits in [false, true] {
            let items = vec![testing::item(22), other(23, 1000)];
            let mut play = Play::new(protocol, items);
            assert!(play.moves(22, 30) && play.moves(30, 23));
            if waits {
                play.waits();
            }
            play.hears(InventoryUpdate::Remove(InventorySlot(23)));
            assert_eq!(play.usable(), waits, "{protocol:?}");
        }
    }
}

#[test]
fn a_refusals_coin_ends_item_actions_however_late_until_a_snapshot() {
    for protocol in MAC {
        for waits in [false, true] {
            let mut play = Play::new(protocol, vec![testing::item(22)]);
            assert!(play.moves(22, 30));
            if waits {
                play.waits();
            }
            for update in [
                InventoryUpdate::Set(vec![other(22, 22292)]),
                InventoryUpdate::Set(vec![testing::item(22)]),
                InventoryUpdate::Set(vec![other(30, 22292)]),
                InventoryUpdate::Remove(InventorySlot::CURSOR),
            ] {
                play.hears(update);
                assert!(!play.usable(), "{protocol:?}");
            }
            assert!(!play.moves(22, 30), "{protocol:?}");
            play.hears(InventoryUpdate::Snapshot(vec![testing::item(22)]));
            assert!(play.usable() && play.moves(22, 30), "{protocol:?}");
        }
    }
}

#[test]
fn another_item_or_a_bag_alone_where_a_moved_one_is_shown_is_a_contradiction() {
    for protocol in MAC {
        let mut play = Play::new(protocol, vec![testing::item(22)]);
        assert!(play.moves(22, 30) && play.moves(30, 23));
        play.waits();
        play.hears(InventoryUpdate::Set(vec![other(23, 1000)]));
        assert!(!play.usable(), "{protocol:?}");
        // More may wait behind the cursor's item than is shown.
        let mut play = Play::new(protocol, vec![stack(22, 10)]);
        assert!(play.moves(22, 30));
        play.waits();
        play.hears(InventoryUpdate::Set(vec![stack(30, 9)]));
        assert!(!play.usable(), "{protocol:?}");
        // A bag's record without what the bag holds is one of a resync's.
        let mut bag = other(22, 1000);
        bag.bag_slots = 10;
        let mut play = Play::new(protocol, vec![bag.clone(), testing::item(251)]);
        assert!(play.moves(22, 30) && play.moves(30, 23));
        play.waits();
        bag.slot = InventorySlot(23);
        play.hears(InventoryUpdate::Set(vec![bag]));
        assert!(!play.usable(), "{protocol:?}");
    }
}

/// A bag of ten places in `slot`.
fn bag(slot: i32) -> InventoryItem {
    let mut bag = other(slot, 1000);
    bag.bag_slots = 10;
    bag
}

#[test]
fn what_a_bag_held_when_put_down_brings_nothing_back() {
    for protocol in MAC {
        // Its item is taken out or exchanged, or the bag itself moves on.
        for later in [
            [(261, 30), (30, 24)],
            [(26, 30), (30, 261)],
            [(23, 30), (30, 25)],
        ] {
            for lost_once in [false, true] {
                let items = vec![bag(22), testing::item(251), other(26, 1001)];
                let mut play = Play::new(protocol, items);
                assert!(play.moves(22, 30) && play.moves(30, 23));
                assert!(later.iter().all(|&(from, to)| play.moves(from, to)));
                let shown = play.shown();
                // Sent when the bag was put down, and here only now. A record
                // that got lost comes seconds later.
                if lost_once {
                    play.waits();
                }
                play.hears(InventoryUpdate::Set(vec![testing::item(261)]));
                assert!(play.usable(), "{protocol:?} {later:?} {lost_once}");
                assert_eq!(play.shown(), shown, "{protocol:?} {later:?} {lost_once}");
            }
        }
    }
}

#[test]
fn a_bag_put_down_twice_is_repeated_twice() {
    for protocol in MAC {
        let items = vec![bag(22), testing::item(251), other(26, 1001)];
        let mut play = Play::new(protocol, items);
        assert!(play.moves(22, 30) && play.moves(30, 23));
        // Its item makes room for another before the bag comes back.
        assert!(play.moves(26, 30) && play.moves(30, 261) && play.moves(30, 26));
        assert!(play.moves(23, 30) && play.moves(30, 23));
        let shown = play.shown();
        // Only the second is about what lies there now, and proves it.
        for (item, proved) in [(testing::item(261), false), (other(261, 1001), true)] {
            play.hears(InventoryUpdate::Set(vec![item]));
            assert!(play.usable(), "{protocol:?}");
            assert_eq!(play.shown(), shown, "{protocol:?}");
            let mut unproven = play.host.prediction_origins();
            assert_eq!(unproven.all(|(slot, _)| slot.0 != 261), proved);
        }
    }
}

#[test]
fn each_thing_in_a_bag_put_down_is_repeated_once() {
    for protocol in MAC {
        // Before or after the item is taken out, the first record repeats
        // and the second tells of an item like it: from a trade, for example.
        for taken_first in [false, true] {
            let mut play = Play::new(protocol, vec![bag(22), testing::item(251)]);
            assert!(play.moves(22, 30) && play.moves(30, 23));
            let record = InventoryUpdate::Set(vec![testing::item(261)]);
            if taken_first {
                assert!(play.moves(261, 30) && play.moves(30, 24));
                play.hears(record.clone());
            } else {
                play.hears(record.clone());
                assert!(play.moves(261, 30) && play.moves(30, 24));
            }
            play.hears(record);
            assert!(play.usable(), "{protocol:?} {taken_first}");
            assert_eq!(
                play.shown(),
                [(23, 1000, None), (24, 42, None), (261, 42, None)],
                "{protocol:?} {taken_first}"
            );
        }
    }
}

#[test]
fn nothing_else_is_repeated() {
    for protocol in MAC {
        // What a bag holds that was not on the cursor, and what lies beside
        // one put down.
        for (bag_moves, taken) in [(vec![(22, 23)], 261), (vec![(22, 30), (30, 23)], 25)] {
            let items = vec![bag(22), testing::item(251), testing::item(25)];
            let mut play = Play::new(protocol, items);
            assert!(bag_moves.iter().all(|&(from, to)| play.moves(from, to)));
            assert!(play.moves(taken, 30) && play.moves(30, 24));
            play.hears(InventoryUpdate::Set(vec![testing::item(taken)]));
            assert!(play.usable(), "{protocol:?} {taken}");
            assert!(play.shown().contains(&(taken, 42, None)));
        }
    }
}
