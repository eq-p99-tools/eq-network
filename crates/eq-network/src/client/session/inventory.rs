//! The player's belongings: what the server says the inventory holds, the
//! player's item moves and the merchant trades that change it. Only this
//! feature changes the inventory that every feature reads.
//!
//! Each move is sent and predicted immediately in submission order. `EQMac`
//! retains uncertainty until authoritative evidence arrives; silence is no ACK. A
//! trade holds the inventory until the merchant echoes it.
//! Items handed over in a give or trade window leave the trade slots when the
//! window closes, which servers do not say item by item.
//!
//! The coins are this feature's too. Servers answer no coin move and say what
//! the purse holds only now and then, so the ledger keeps the coins where the
//! player put them, changes the purse for loot and purchases kind by kind as
//! servers do, and takes each money update as the truth about the purse.
mod meals;
mod merchant;
#[cfg(test)]
mod merchant_outcomes;
mod poisons;
mod resync;
mod sharing;

use super::{
    actions::Resource,
    feature::{Feature, Out, World},
    ClientCommand, ClientEvent,
};
use anyhow::{Context, Result};
use eq_network_game::food::FoodAnswer;
use eq_network_game::food::FoodCommand;
use eq_network_game::inventory::InventoryAnswer;
use eq_network_game::inventory::InventoryCommand;
use eq_network_game::merchant::MerchantCommand;
use eq_network_game::money::CoinAnswer;
use eq_network_game::poisons::PoisonCommand;
use eq_network_game::poisons::PoisoningAnswer;
use eq_network_game::{bandolier::BandolierCommand, stamp::Stamped};
use eq_network_game::{
    exchange::ExchangeUpdate,
    inventory::{
        banker_in_range, Inventory, InventoryActor, InventoryItem, InventoryMove, InventorySlot,
        InventoryUpdate, MoveRules,
    },
    loot::{LootResponse, LootUpdate},
    merchant::{MerchantUpdate, Quotes},
    message::{Message, Part},
    money::{Coin, Wallet},
    request::Request,
    training::TrainingUpdate,
    world::Coins,
    world::{SpawnKind, WorldEvent},
    zoning,
};
use eq_network_game::{merchant::MerchantAnswer, stamp::Admitted};
use eq_network_game::{money::CoinCommand, stamp::Stamp};
use merchant::{MerchantTrades, OpenMerchant, Refusal};
use std::time::{Duration, Instant};

/// What lets this feature, and no other, write its part of the shared world.
pub(super) struct Owner(());

/// This feature's token for [`super::feature::Owned::write`].
const OWNER: Owner = Owner(());

/// The player's inventory as the session knows it. Every feature reads it;
/// only this module changes it, so a second writer does not compile.
#[derive(Default)]
pub(super) struct Carried(Inventory);

impl std::ops::Deref for Carried {
    type Target = Inventory;

    fn deref(&self) -> &Inventory {
        &self.0
    }
}

/// Lets another feature's tests start from an inventory of their choosing.
#[cfg(test)]
impl From<Inventory> for Carried {
    fn from(inventory: Inventory) -> Self {
        Self(inventory)
    }
}

/// The player's coins as the session keeps them. Every feature reads it;
/// only this module changes it.
#[derive(Debug, Default)]
pub(super) struct Ledger(Wallet);

impl std::ops::Deref for Ledger {
    type Target = Wallet;

    fn deref(&self) -> &Wallet {
        &self.0
    }
}

impl Ledger {
    /// The profile supplies bank and cursor balances together. Bank presence
    /// records receipt of the cursor balance, whose default alone is unknown.
    pub(super) fn carried_coin_count(&self) -> Option<u64> {
        let (purse, _) = self.purse.zip(self.bank)?;
        Some(
            Coin::ALL
                .iter()
                .map(|&coin| u64::from(purse.of(coin)) + u64::from(self.cursor.of(coin)))
                .sum(),
        )
    }
}

/// Lets another feature's tests start with coins of their choosing.
#[cfg(test)]
impl From<Wallet> for Ledger {
    fn from(wallet: Wallet) -> Self {
        Self(wallet)
    }
}

/// Tells the host where the coins are: the purse as `Coins`, the rest as
/// `CoinsElsewhere`.
fn tell_coins(world: &World, purse: bool, out: &mut Out<'_, '_>) -> Result<()> {
    let coins = &world.coins;
    if purse {
        if let Some(coins) = coins.purse {
            out.log.send(ClientEvent::World(WorldEvent::Coins(coins)))?;
        }
    }
    // The profile supplies cursor and bank together. Do not turn an absent
    // profile projection into known empty coins for movement or banking.
    let Some(bank) = coins.bank else {
        return Ok(());
    };
    out.log.send(ClientEvent::World(WorldEvent::CoinsElsewhere {
        cursor: coins.cursor,
        bank,
        given: coins.given,
        offered: coins.offered,
    }))
}

/// Tells the host the merchant refused a trade, or that the session did on
/// its behalf.
fn merchant_refused(world: &World, reason: &str, out: &mut Out<'_, '_>) -> Result<()> {
    out.log
        .send(ClientEvent::World(WorldEvent::MerchantAnswer(Admitted {
            session_id: world.session_id(),
            event: MerchantAnswer::Refused {
                reason: reason.into(),
            },
        })))?;
    out.log
        .diagnostic(format!("Merchant trade refused: {reason}"))
}

/// Drops a stale purse projection without inventing a new balance. Cursor
/// and bank money retain their separate authority.
fn purse_uncertain(world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
    if world.coins.write(&OWNER).0.purse.take().is_some() {
        out.log
            .send(ClientEvent::World(WorldEvent::CoinAnswer(Admitted {
                session_id: world.session_id(),
                event: CoinAnswer::PurseUncertain,
            })))?;
    }
    Ok(())
}

/// A practice's cost TAKP or Quarm took without a word (6.597).
fn eqmac_practice_cost(rules: MoveRules, message: &Message) -> Option<u64> {
    match message {
        Message::Event(WorldEvent::Training(TrainingUpdate::Trained { cost, .. }))
            if *cost > 0 && matches!(rules, MoveRules::Takp | MoveRules::Quarm) =>
        {
            Some(*cost)
        }
        _ => None,
    }
}

/// TAKP and Quarm take a practice's cost with `Client::TakeMoneyFromPP`,
/// copper first and without a word to the client, as for a split: the purse
/// becomes what the server keeps ([`eq_network_game::split::eqmac_take`]),
/// or uncertain when the purse the session holds could not have paid
/// (6.597, T1).
fn eqmac_practice_paid(cost: u64, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
    let Some(purse) = world.coins.0.purse else {
        return Ok(());
    };
    match eq_network_game::split::eqmac_take(purse, cost) {
        Some(kept) => {
            world.coins.write(&OWNER).0.purse = Some(kept);
            tell_coins(world, true, out)
        }
        None => purse_uncertain(world, out),
    }
}

/// A paid training request or unresolved outcome leaves potentially spent coins
/// unavailable until the server supplies a fresh balance. Free practices do not.
fn training_cost_uncertain(message: &Message) -> bool {
    matches!(
        message,
        Message::Event(WorldEvent::Training(TrainingUpdate::Practice(
            eq_network_game::training::PracticeUpdate::Requested {
                estimated_cost: 1..,
                ..
            } | eq_network_game::training::PracticeUpdate::OutcomeUnknown {
                estimated_cost: 1..,
                ..
            },
        )))
    )
}

/// A closed or silent merchant window does not establish a transaction result.
fn merchant_unanswered(world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
    purse_uncertain(world, out)?;
    let reason = "The merchant has not answered. The outcome is unknown; wait for the result before trying again.";
    out.log
        .send(ClientEvent::World(WorldEvent::MerchantAnswer(Admitted {
            session_id: world.session_id(),
            event: MerchantAnswer::Unanswered {
                reason: reason.into(),
            },
        })))?;
    out.log
        .diagnostic(format!("Merchant trade unanswered: {reason}"))
}

/// Follows what a message says about the coins; true when the purse changed
/// without the host hearing it (loot coins, a purchase, a reward's coins,
/// coins TAKP added), false when only coins elsewhere changed, None when
/// nothing did. A money update replaces the purse, and the host hears it as
/// it is.
fn coins_news(message: &Message, wallet: &mut Wallet) -> Option<bool> {
    let event = match message {
        Message::Event(event) => event,
        // What the server added to the purse, as TAKP announces it.
        Message::PurseAdded(coins) => {
            wallet.add_to_purse(*coins);
            return Some(true);
        }
        _ => return None,
    };
    match event {
        WorldEvent::Coins(coins) => {
            wallet.purse = Some(*coins);
            None
        }
        // A banker's change says how both now stand.
        WorldEvent::CoinsChanged(changed) => {
            wallet.purse = Some(changed.purse);
            wallet.bank = Some(changed.bank);
            Some(true)
        }
        WorldEvent::CoinsElsewhere { cursor, bank, .. } => {
            wallet.cursor = *cursor;
            wallet.bank = Some(*bank);
            Some(false)
        }
        WorldEvent::Loot(LootUpdate::Opened {
            response: LootResponse::Normal,
            coins,
        }) if !coins.is_empty() => {
            wallet.add_to_purse(*coins);
            Some(true)
        }
        WorldEvent::Merchant(MerchantUpdate::Bought { price, .. }) if *price > 0 => {
            wallet.pay(u64::from(*price));
            Some(true)
        }
        // What a beg or a pick brought, which the Titanium program adds to
        // the purse itself (read R16d) and `EQEmu` adds without a money
        // update.
        WorldEvent::AskAnswered(answer) if !answer.coins().is_empty() => {
            wallet.add_to_purse(answer.coins());
            Some(true)
        }
        // A reward's coins, which every server adds to the purse without a
        // money update, and which the Titanium program adds to its own purse
        // as it shows them (read R49-6g: 0x45df62, by 0x417d70, 0x417d46,
        // 0x417d1c and 0x417cf2). `EQEmu` 1d9cb5c7: `Client::QuestReward`
        // fills `QuestReward_Struct` (copper at 20, then silver, gold and
        // platinum) and calls `AddMoneyToPP` with `update_client` false.
        WorldEvent::Reward(reward) if !reward.coins.is_empty() => {
            wallet.add_to_purse(reward.coins);
            Some(true)
        }
        // A sale's price, which TAKP adds to the purse without a money
        // update; `EQEmu`'s update right after replaces the purse with the
        // same coins. TAKP's echo prices nothing, so the session has priced
        // it from the sale it sent before this hears it (inferred: the
        // official client's purse after a sale is unrecorded).
        WorldEvent::Merchant(MerchantUpdate::Sold { price, .. }) if *price > 0 => {
            wallet.add_to_purse(Coins::from_copper(*price));
            Some(true)
        }
        // The other player's coins, which the server reports as added.
        WorldEvent::Exchange(ExchangeUpdate::Coins { coin, amount }) => {
            let offered = wallet.offered.of_mut(*coin);
            *offered = offered.saturating_add(*amount);
            Some(false)
        }
        // The server takes a practice's cost without saying so.
        WorldEvent::Training(
            TrainingUpdate::Trained { cost, .. } | TrainingUpdate::Practiced { cost, .. },
        ) if *cost > 0 => {
            wallet.pay(*cost);
            Some(true)
        }
        _ => None,
    }
}

/// How long the server has to refuse a move. `EQEmu` refuses at once, by
/// resending the move's slots, and never acknowledges a success.
const REFUSAL_WINDOW: Duration = Duration::from_secs(2);

/// Settles moves the server has not refused in time.
#[derive(Default)]
struct Settlement {
    since: Option<Instant>,
    /// The wait already restarted for a closed station or trade window.
    closure_waited: bool,
}

impl Settlement {
    /// Notes a move sent at `now`; every move restarts the wait.
    fn sent(&mut self, now: Instant) {
        self.since = Some(now);
        self.closure_waited = false;
    }

    /// The settling update, once the last move has gone unrefused for the window
    /// and predictions remain. A station or trade window that closed later
    /// gets its own full window, for the products and returns `EQEmu` sends
    /// right after the clear.
    fn due(&mut self, inventory: &Inventory, now: Instant) -> Option<InventoryUpdate> {
        let since = self.since?;
        if now.saturating_duration_since(since) < REFUSAL_WINDOW {
            return None;
        }
        if inventory.handoff_returns_settleable() && !self.closure_waited {
            self.since = Some(now);
            self.closure_waited = true;
            return None;
        }
        if !inventory.station_moves_unconfirmed() && !inventory.handoff_returns_unsettled() {
            self.since = None;
        }
        inventory
            .has_settleable_moves()
            .then_some(InventoryUpdate::Settled)
    }
}

/// What the inventory's rules need to know about the player as they are now,
/// including whether a banker stands near enough to reach the bank.
fn actor(world: &World) -> Option<InventoryActor> {
    let player = world.player.as_ref()?;
    let (_, position) = world.player_at()?;
    Some(InventoryActor {
        bank_access: world
            .spawns
            .all()
            .any(|spawn| banker_in_range(position, spawn)),
        deity: player.deity,
        dual_wield: player
            .skills
            .as_ref()
            .and_then(|skills| skills.get(22))
            .copied(),
        class: player.class,
        race: player.race,
        level: player.level,
        trade_slots: world
            .exchange
            .as_ref()
            .map_or(0, super::exchange::Exchange::trade_slots),
        trade_no_drop: world
            .exchange
            .as_ref()
            .is_none_or(|exchange| exchange.partner == eq_network_game::exchange::Partner::Npc),
        world_container: world.container.is_open(),
    })
}

/// The inventory change a message reports, if any; an unreadable item update
/// leaves the inventory untrustworthy.
fn update(message: &Message) -> Option<InventoryUpdate> {
    match message {
        Message::Event(WorldEvent::Inventory(update)) => Some(update.clone()),
        Message::Unreadable {
            part: Part::Inventory,
            ..
        } => Some(InventoryUpdate::Invalidated),
        _ => None,
    }
}

/// The line telling of an inventory update the zone sent, so that a log
/// shows the server's side of every change; an emptied world container, for
/// one, leaves no other trace.
fn told(update: &InventoryUpdate) -> String {
    let slots = |items: &[InventoryItem]| {
        items
            .iter()
            .map(|item| item.slot.0.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let what = match update {
        InventoryUpdate::BandageStockPending(true) => {
            "a bandage request awaits stock confirmation".into()
        }
        InventoryUpdate::BandageStockPending(false) => {
            "received stock released the bandage hold".into()
        }
        InventoryUpdate::BandageStockUncertain(_) => {
            "the bandage hold ended with unconfirmed stock".into()
        }
        InventoryUpdate::DestroyCursor => {
            "a submitted cursor destruction (local prediction)".into()
        }
        InventoryUpdate::GroundDropProjected(_) => {
            "a submitted cursor drop (local projection)".into()
        }
        InventoryUpdate::GroundDropUncertain(_) => {
            "an uncertain cursor drop (local projection, stale)".into()
        }
        InventoryUpdate::LocalReplica(_) => {
            "an in-process inventory replica (including local state)".into()
        }
        InventoryUpdate::Prediction(items) => format!("a prediction for slots {}", slots(items)),
        InventoryUpdate::Consume { slot, charge } => format!(
            "a {} used from slot {}",
            if *charge { "charge" } else { "unit" },
            slot.0
        ),
        InventoryUpdate::Snapshot(items) => format!("the whole inventory, {} items", items.len()),
        InventoryUpdate::Set(items) => format!("slots {} set", slots(items)),
        InventoryUpdate::Cursor(items) => format!("slots {} pushed onto the cursor", slots(items)),
        InventoryUpdate::Remove(slot) => format!("slot {} emptied", slot.0),
        InventoryUpdate::Used(slot) => format!("a unit or charge used from slot {}", slot.0),
        InventoryUpdate::Deduct { slot, quantity } => {
            format!("{quantity} taken from slot {}", slot.0)
        }
        InventoryUpdate::Invalidated => "the inventory needs refreshing".to_owned(),
        InventoryUpdate::Settled => "ordinary moves passed the refusal window".to_owned(),
        InventoryUpdate::TradeEmptied => "the trade slots emptied".to_owned(),
        InventoryUpdate::WorldEmptied => "the world container emptied".to_owned(),
        InventoryUpdate::WorldDetached => "the local world container view was detached".to_owned(),
    };
    let source = if matches!(
        update,
        InventoryUpdate::GroundDropProjected(_)
            | InventoryUpdate::GroundDropUncertain(_)
            | InventoryUpdate::LocalReplica(_)
    ) {
        "Local inventory state"
    } else {
        "Zone sent an inventory update"
    };
    format!("{source}: {what}")
}

/// Changes the inventory and tells the host.
pub(super) fn change(
    update: InventoryUpdate,
    world: &mut World,
    out: &mut Out<'_, '_>,
) -> Result<()> {
    world.inventory.write(&OWNER).0.apply(update.clone());
    out.log
        .send(ClientEvent::World(WorldEvent::Inventory(update)))
}

/// Retires the closed exchange's escrow. The server supplies any returned
/// items and the new purse through ordinary inventory and coin updates.
#[expect(
    clippy::match_same_arms,
    reason = "each RoF2 arm stays its own until a read of its program replaces it (6.489)"
)]
pub(super) fn close_exchange(
    world: &mut World,
    returning: bool,
    out: &mut Out<'_, '_>,
) -> Result<()> {
    let given = std::mem::take(&mut world.coins.write(&OWNER).0.given);
    let offered = std::mem::take(&mut world.coins.write(&OWNER).0.offered);
    let returned_purse_unknown = match out.wire.dialect() {
        eq_network_game::GameDialect::Titanium => true,
        // Titanium's, inferred for RoF2 (6.489).
        eq_network_game::GameDialect::Rof2 => true,
        eq_network_game::GameDialect::EqMac => false,
    };
    if returning && !given.is_empty() && returned_purse_unknown {
        purse_uncertain(world, out)?;
    }
    if !given.is_empty() || !offered.is_empty() {
        tell_coins(world, false, out)?;
    }
    change(InventoryUpdate::TradeEmptied, world, out)
}

/// What a server type lets the player do with their belongings. With no
/// allowances, the feature only follows the server's inventory and coins.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "Independent server permissions, not mutually exclusive states"
)]
pub(super) struct Allowances {
    /// Moving items. An observer still keeps authoritative inventory state.
    pub(super) items: bool,
    /// The provider supports the ordinary Titanium cursor drop.
    pub(super) ground_drop: bool,
    /// Moving coins between the purse, the cursor, the bank and a trade.
    pub(super) coins: bool,
    /// Buying and selling at merchants.
    pub(super) merchants: bool,
    /// Eating and drinking, by hand and on the session's own.
    pub(super) meals: bool,
    /// Sharing coins with the group, at once and as they are looted.
    pub(super) splitting: bool,
    /// Asking a banker to change the purse's and the bank's coins.
    pub(super) banker_change: bool,
    /// Destroying coins from the cursor, where the server type's own live
    /// check has shown it takes them (checklist 6.512).
    pub(super) destroying_coins: bool,
}

impl Allowances {
    /// Common item moves, coin moves, merchants and meals.
    pub(super) const STANDARD: Self = Self {
        items: true,
        ground_drop: false,
        coins: true,
        merchants: true,
        meals: true,
        splitting: false,
        banker_change: false,
        destroying_coins: false,
    };
}

/// Fences local projection descendants after a failed submission.
#[derive(Default)]
struct MoveOrder {
    seen: u64,
    accepted: Option<u64>,
}

impl MoveOrder {
    fn check(&mut self, request: &InventoryMove) -> Result<()> {
        let Some(sequence) = request.sequence else {
            return Ok(());
        };
        anyhow::ensure!(sequence.id > self.seen, "Item move was already processed");
        self.seen = sequence.id;
        anyhow::ensure!(
            sequence.after.is_none() || sequence.after == self.accepted,
            "The preceding item move was not submitted; select the item again"
        );
        Ok(())
    }
}

/// The player's belongings and the changes to them in flight.
pub(super) struct Belongings {
    /// What the player may do with them.
    allows: Allowances,
    /// The server type's rules for item moves.
    rules: MoveRules,
    /// Local queue lineage, scoped to this admission's inventory owner.
    moves: MoveOrder,
    /// Moves waiting to settle.
    settlement: Settlement,
    /// A purchase or sale waiting for the merchant.
    trades: MerchantTrades,
    /// The merchant whose window is open, and what its list costs.
    merchant: OpenMerchant,
    /// How the server type's merchant packets price trades.
    quotes: Quotes,
    /// How fed and watered the player is, which decides when to eat.
    meals: meals::Meals,
    /// A split or a banker's change waiting for its answer.
    sharing: sharing::Sharing,
    /// The poison request in flight.
    poisons: poisons::Poisons,
    /// Whether the zone said anything of the inventory before admitting
    /// the player: a snapshot, an item or a packet it could not read.
    heard: bool,
}

impl Belongings {
    /// Belongings under `EQEmu`'s rules on Titanium's wire, with coins,
    /// merchants and meals.
    #[cfg(test)]
    pub(super) fn new(auto_eat: eq_network_game::food::AutoEat) -> Self {
        Self::under(
            MoveRules::EqEmu,
            Quotes::WithRate,
            Allowances::STANDARD,
            auto_eat,
        )
    }

    /// Belongings whose items the player moves under a server type's
    /// `rules`, with what else it `allows`, and merchant packets priced as
    /// `quotes` says. Without meals the session never eats; with them it
    /// eats and drinks when the server's own client would, by the rules'
    /// threshold.
    pub(super) fn under(
        rules: MoveRules,
        quotes: Quotes,
        allows: Allowances,
        auto_eat: eq_network_game::food::AutoEat,
    ) -> Self {
        let hungry = match rules {
            MoveRules::EqEmu => eq_network_game::food::HUNGRY,
            MoveRules::Takp | MoveRules::Quarm => eq_network_game::food::TAKP_HUNGRY,
        };
        Self {
            allows,
            rules,
            moves: MoveOrder::default(),
            settlement: Settlement::default(),
            trades: MerchantTrades::default(),
            merchant: OpenMerchant::default(),
            quotes,
            meals: meals::Meals::new(auto_eat, hungry),
            sharing: match rules {
                MoveRules::EqEmu => sharing::Sharing::default(),
                MoveRules::Takp | MoveRules::Quarm => sharing::Sharing::eqmac(),
            },
            poisons: poisons::Poisons::default(),
            heard: false,
        }
    }

    /// Moves an item, predicting where it lands until the server refuses the
    /// move or lets it stand.
    fn move_item(
        &mut self,
        stamp: Stamp,
        request: &InventoryMove,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let now = Instant::now();
        let station = if request.from.is_world() || request.to.is_world() {
            world
                .container
                .check_move(request, stamp.created, world, out.wire.reaches().objects)
        } else {
            Ok(())
        };
        let planned = station
            .and_then(|()| self.moves.check(request))
            .and_then(|()| {
                actor(world)
                    .context("Character equipment data is unavailable")
                    .and_then(|actor| world.inventory.0.plan_move_for(self.rules, request, actor))
                    .and_then(|update| {
                        let packet = out.encode(&Request::MoveItem {
                            from: request.from,
                            to: request.to,
                            quantity: request.quantity,
                        })?;
                        Ok((update, packet))
                    })
            });
        let result = match planned {
            Ok((update, packet)) => {
                // A failed send ends the admission; an uncertain move is
                // never retried.
                out.send(&packet)?;
                world.inventory.write(&OWNER).0.apply(update.clone());
                self.moves.accepted = request.sequence.map(|sequence| sequence.id);
                Ok(update)
            }
            Err(error) => Err(error),
        };
        let (update, error) = match result {
            Ok(update) => {
                if self.rules.settles_by_silence() {
                    self.settlement.sent(now);
                }
                (Some(update), None)
            }
            Err(error) => (None, Some(error.to_string())),
        };
        out.log
            .send(ClientEvent::World(WorldEvent::InventoryAnswer(Admitted {
                session_id: stamp.session_id,
                event: InventoryAnswer::Action {
                    revision: request.revision,
                    sequence: request.sequence,
                    update,
                    error,
                },
            })))
    }

    /// Destruction is owned here, once. Transport failure ends admission and
    /// does not commit or retry the prediction. The refusal window settles it,
    /// as it does a move: `EQEmu` never acknowledges a destroy.
    fn destroy_item(
        &mut self,
        session_id: u64,
        request: &eq_network_game::inventory::InventoryDestroy,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let planned = world
            .inventory
            .plan_destroy(self.rules, request)
            .and_then(|update| Ok((update, out.encode(&Request::DestroyCursor)?)));
        let (update, error) = match planned {
            Ok((update, packet)) => {
                out.send(&packet)?;
                world.inventory.write(&OWNER).0.apply(update.clone());
                if self.rules.settles_by_silence() {
                    self.settlement.sent(Instant::now());
                }
                (Some(update), None)
            }
            Err(error) => (None, Some(error.to_string())),
        };
        out.log
            .send(ClientEvent::World(WorldEvent::InventoryAnswer(Admitted {
                session_id,
                event: InventoryAnswer::Action {
                    revision: request.revision,
                    sequence: None,
                    update,
                    error,
                },
            })))
    }

    /// Submits once, then projects local removal without inventing a receipt.
    fn drop_item(
        session_id: u64,
        request: &eq_network_game::inventory::InventoryDrop,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let planned: Result<_> = (|| {
            anyhow::ensure!(
                world.local_eqemu()
                    && world.ready()
                    && !world.lifecycle.blocks_motion()
                    && session_id == world.session_id()
                    && world.own_spawn == Some(request.own_id)
                    && world
                        .player_at()
                        .is_some_and(|(actor, _)| actor == request.own_id),
                "That cursor drop needs a current local EQEmu admission and actor"
            );
            anyhow::ensure!(
                world.coins.carried_coin_count().is_some(),
                "A cursor drop needs current carried coin information"
            );
            world.inventory.plan_ground_drop(request)?;
            Ok((
                InventoryUpdate::GroundDropProjected(request.into()),
                out.encode(&Request::DropCursor)?,
            ))
        })();
        let (update, error) = match planned {
            Ok((update, packet)) => {
                if let Err(error) = out.send(&packet) {
                    // Transport failure cannot prove non-delivery. Preserve
                    // the projected absence, withdraw readiness, and end the
                    // session without replaying or restoring this instance.
                    let uncertain = InventoryUpdate::GroundDropUncertain(request.into());
                    world.inventory.write(&OWNER).0.apply(uncertain.clone());
                    out.log
                        .send(ClientEvent::World(WorldEvent::InventoryAnswer(Admitted {
                            session_id,
                            event: InventoryAnswer::Action {
                                revision: request.revision,
                                sequence: None,
                                update: Some(uncertain),
                                error: None,
                            },
                        })))?;
                    return Err(error);
                }
                world.inventory.write(&OWNER).0.apply(update.clone());
                (Some(update), None)
            }
            Err(error) => (None, Some(error.to_string())),
        };
        out.log
            .send(ClientEvent::World(WorldEvent::InventoryAnswer(Admitted {
                session_id,
                event: InventoryAnswer::Action {
                    revision: request.revision,
                    sequence: None,
                    update,
                    error,
                },
            })))
    }

    /// Buys or sells; the merchant's echo settles the trade. A purchase the
    /// purse may not cover is refused before it goes out, as is selling a
    /// NO DROP item, which both servers ignore without a word.
    fn trade(
        &mut self,
        command: &ClientCommand,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let ClientCommand::Merchant(Stamped {
            command:
                MerchantCommand::Buy {
                    merchant_id,
                    own_id,
                    ..
                }
                | MerchantCommand::Sell {
                    merchant_id,
                    own_id,
                    ..
                },
            ..
        }) = *command
        else {
            return Ok(());
        };
        if world.own_spawn != Some(own_id) {
            return merchant_refused(
                world,
                "That merchant action belongs to another admission",
                out,
            );
        }
        if !self.merchant.is_open(merchant_id) {
            return merchant_refused(world, "That merchant's window is no longer open", out);
        }
        if !world.spawns.visible(merchant_id).is_some_and(|spawn| {
            spawn.kind == SpawnKind::Npc
                && out.wire.reaches().merchants.is_none_or(|reach| {
                    world
                        .player_at()
                        .is_some_and(|(_, position)| reach.admits(position, spawn.position))
                })
        }) {
            return merchant_refused(world, "That merchant is unavailable or out of reach", out);
        }
        if let Err(reason) = self.trades.check(command) {
            return merchant_refused(world, reason, out);
        }
        if self.rules == MoveRules::Quarm {
            if let Some(reason) = self.quarm_trade_refusal(command, world) {
                return merchant_refused(world, reason, out);
            }
        }
        let refusal = match command {
            ClientCommand::Merchant(Stamped {
                command: MerchantCommand::Buy { .. },
                ..
            }) if self.rules == MoveRules::EqEmu
                && (!world.inventory.received()
                    || world.inventory.stale()
                    || world.inventory.items().contains_key(&InventorySlot::CURSOR)
                    || world
                        .inventory
                        .prediction_origins()
                        .any(|(slot, _)| slot == InventorySlot::CURSOR)) =>
            {
                Some("Keep a current inventory and an empty cursor for the purchase")
            }
            ClientCommand::Merchant(Stamped {
                command: MerchantCommand::Buy { slot, quantity, .. },
                ..
            }) if self.rules == MoveRules::EqEmu
                && !self.merchant.titanium_quantity_known(*slot, *quantity) =>
            {
                Some("That purchase quantity is not available")
            }
            ClientCommand::Merchant(Stamped {
                command: MerchantCommand::Buy { slot, quantity, .. },
                ..
            }) => self
                .merchant
                .check_purchase(*slot, *quantity, world.coins.purse)
                .err(),
            ClientCommand::Merchant(Stamped {
                command: MerchantCommand::Sell { slot, quantity, .. },
                ..
            }) => Self::sale_refusal(world, InventorySlot(*slot), *quantity),
            _ => None,
        };
        if let Some(reason) = refusal {
            return merchant_refused(world, reason, out);
        }
        if out.command(command)? {
            self.trades.sent(command, &world.inventory, Instant::now());
        }
        Ok(())
    }

    /// Quarm requires a known cursor, a free general slot for a purchase,
    /// and an established item, quantity and price for a sale.
    fn quarm_trade_refusal(&self, command: &ClientCommand, world: &World) -> Option<&'static str> {
        let inventory = &world.inventory;
        if !inventory.received() || inventory.stale() {
            return Some("Wait for a current inventory snapshot");
        }
        let known = |slot: InventorySlot| {
            !inventory.prediction_origins().any(|(changed, _)| {
                changed == slot || slot.parent().is_some_and(|(parent, _)| parent == changed)
            })
        };
        match command {
            ClientCommand::Merchant(Stamped {
                command: MerchantCommand::Buy { slot, quantity, .. },
                ..
            }) => {
                if !self.merchant.quarm_quantity_known(*slot, *quantity) {
                    Some("That purchase quantity is not established by the stock")
                } else if inventory.items().contains_key(&InventorySlot::CURSOR)
                    || !known(InventorySlot::CURSOR)
                    || !(22..=29)
                        .map(InventorySlot)
                        .any(|slot| !inventory.items().contains_key(&slot) && known(slot))
                {
                    Some("Keep a known empty cursor and general slot for the purchase")
                } else {
                    None
                }
            }
            ClientCommand::Merchant(Stamped {
                command: MerchantCommand::Sell { slot, quantity, .. },
                ..
            }) => {
                let slot = InventorySlot(*slot);
                let valid = known(slot)
                    && inventory.items().get(&slot).is_some_and(|item| {
                        (1..=item.stack_count.unwrap_or(1).min(20)).contains(quantity)
                            && item
                                .details
                                .price
                                .and_then(|price| {
                                    self.merchant.sale_price(self.quotes, price, *quantity)
                                })
                                .is_some()
                    });
                (!valid).then_some("The sale needs an established carried item and merchant price")
            }
            _ => None,
        }
    }

    /// A sale may only offer the current item and a known available quantity.
    fn sale_refusal(world: &World, slot: InventorySlot, quantity: u32) -> Option<&'static str> {
        if world.inventory.bandage_stock_uncertain(slot) {
            return Some("Wait for current stock in the affected bandage slot");
        }
        let inventory = world.inventory.items();
        let Some(item) = inventory.get(&slot).filter(|_| {
            world.inventory.received()
                && !world.inventory.stale()
                && (slot.is_carried() || slot.is_equipment() || slot == InventorySlot::CURSOR)
        }) else {
            return Some("Choose a current carried item to sell");
        };
        if item.details.flags.iter().any(|flag| flag == "NO DROP") {
            Some("NO DROP items cannot be sold")
        } else if !(1..=item.stack_count.unwrap_or(1)).contains(&quantity) {
            Some("That sale quantity is not available")
        } else if item.bag_slots > 0
            && (0..10)
                .filter_map(|index| slot.child(index))
                .any(|child| inventory.contains_key(&child))
        {
            Some("Empty the bag before selling it")
        } else {
            None
        }
    }

    /// Preserve the wire identity through settlement. Only the refusal of
    /// an active wait at this shop can dismiss a host action.
    fn scoped_merchant_refusal(
        &mut self,
        merchant_id: u32,
        update: &MerchantUpdate,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let Ok(merchant_id) = u16::try_from(merchant_id) else {
            return Ok(());
        };
        let scope = (merchant_id != 0).then_some(merchant_id);
        match self.trades.refused(update, scope) {
            Some(Refusal::Pending(id)) if self.merchant.is_open(id) => {
                merchant_refused(world, "The merchant did not accept that offer.", out)?;
                out.log
                    .send(ClientEvent::World(WorldEvent::Merchant(update.clone())))
            }
            Some(_) => out
                .log
                .diagnostic("A previous merchant trade was refused".into()),
            None => Ok(()),
        }
    }

    /// Applies merchant news that reached the ordinary event path.
    fn merchant_news(
        &mut self,
        update: &MerchantUpdate,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if matches!(update, MerchantUpdate::Closed) && self.trades.active() {
            merchant_unanswered(world, out)?;
        }
        match self.trades.refused(update, None) {
            Some(Refusal::Pending(id)) if self.merchant.is_open(id) => {
                merchant_refused(world, "The merchant did not accept that offer.", out)
            }
            Some(_) => out
                .log
                .diagnostic("A previous merchant trade was refused".into()),
            None => {
                if let Some(update) = self.trades.observe(update, &world.inventory) {
                    change(update, world, out)?;
                }
                Ok(())
            }
        }
    }

    /// Drops the catalog for the old spawn and releases its pending trade
    /// as unknown. A subsequent stock packet alone cannot reopen the shop.
    fn merchant_departed(
        &mut self,
        merchant_id: u16,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if self.trades.merchant_departed(merchant_id) {
            merchant_unanswered(world, out)?;
        }
        if self.merchant.is_open(merchant_id) {
            self.merchant.clear();
            out.log.send(ClientEvent::World(WorldEvent::Merchant(
                MerchantUpdate::Closed,
            )))?;
        }
        Ok(())
    }

    /// Moves coins and keeps them where they went. Servers answer no coin
    /// move, and log one that takes more than a place holds, so the ledger
    /// refuses that before anything is sent; a trade window must be open for
    /// coins to go into it, and a banker near for the bank.
    fn move_coins(command: &ClientCommand, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        use eq_network_game::money::CoinPlace;
        let ClientCommand::Coins(Stamped {
            stamp: Stamp { session_id, .. },
            command: CoinCommand::Move { transfer, .. },
        }) = command
        else {
            return Ok(());
        };
        let touches = |place| transfer.from == place || transfer.to == place;
        let refusal = if touches(CoinPlace::Trade)
            && world
                .exchange
                .is_none_or(|exchange| exchange.trade_slots() == 0)
        {
            Some("No trade window is open".to_owned())
        } else if transfer.from == CoinPlace::Trade {
            // `EQEmu` ignores such a move, which would part the ledger from
            // the server's count.
            Some("Coins in a trade stay there until it closes".to_owned())
        } else if touches(CoinPlace::Bank) && !actor(world).is_some_and(|actor| actor.bank_access) {
            Some("Stand near a banker to use the bank".to_owned())
        } else {
            let mut after = **world.coins;
            match after
                .apply(*transfer)
                .map_err(str::to_owned)
                .and_then(|()| {
                    out.encode(&Request::MoveCoins(*transfer))
                        .map_err(|error| error.to_string())
                }) {
                Ok(packet) => {
                    out.send(&packet)?;
                    world.coins.write(&OWNER).0 = after;
                    let purse = touches(CoinPlace::Purse);
                    return tell_coins(world, purse, out);
                }
                Err(reason) => Some(reason),
            }
        };
        let reason = refusal.unwrap_or_default();
        out.log
            .send(ClientEvent::World(WorldEvent::CoinAnswer(Admitted {
                session_id: *session_id,
                event: CoinAnswer::Refused {
                    reason: reason.clone(),
                    string_id: None,
                },
            })))?;
        out.log.diagnostic(format!("Coin move refused: {reason}"))
    }

    /// Destroys coins of one kind from the cursor. No answer comes and the
    /// server takes no more than it counts on the cursor, so only what the
    /// ledger already holds there goes, all of that kind at once
    /// (checklist 6.512, reviewer K2).
    fn destroy_coins(
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let ClientCommand::Coins(Stamped {
            stamp: Stamp { session_id, .. },
            command: CoinCommand::Destroy { destroy, .. },
        }) = command
        else {
            return Ok(());
        };
        let held = world.coins.cursor.of(destroy.coin);
        let refusal = if held == destroy.amount {
            let mut after = **world.coins;
            match after
                .destroy(*destroy)
                .map_err(str::to_owned)
                .and_then(|()| {
                    out.encode(&Request::DestroyCoins(*destroy))
                        .map_err(|error| error.to_string())
                }) {
                Ok(packet) => {
                    out.send(&packet)?;
                    world.coins.write(&OWNER).0 = after;
                    return tell_coins(world, false, out);
                }
                Err(reason) => reason,
            }
        } else {
            "Destroy the coins on the cursor, all of one kind".to_owned()
        };
        out.log
            .send(ClientEvent::World(WorldEvent::CoinAnswer(Admitted {
                session_id: *session_id,
                event: CoinAnswer::Refused {
                    reason: refusal.clone(),
                    string_id: None,
                },
            })))?;
        out.log
            .diagnostic(format!("Coin destroy refused: {refusal}"))
    }

    /// Opens or closes a merchant's window; only a merchant the player can
    /// see will trade, and opens only within the generation's reach where
    /// it is read (TAKP: 3-D, at most 20). Out of reach the program says
    /// nothing of its own and considers the merchant instead; this session
    /// only refuses.
    fn shop(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let ClientCommand::Merchant(Stamped {
            command:
                MerchantCommand::Shop {
                    merchant_id,
                    own_id,
                    open,
                    ..
                },
            ..
        }) = *command
        else {
            return Ok(());
        };
        if world.own_spawn != Some(own_id) {
            return merchant_refused(world, "That shop action belongs to another admission", out);
        }
        if !open {
            if self.merchant.is_open(merchant_id) && out.command(command)? {
                self.merchant.clear();
                world.saves.write(&OWNER).merchant_open = false;
                // The program saves as the merchant's window closes
                // (0x537149; which window, inferred; read R49-22g, 6.615).
                super::saves::event(world, zoning::save_reason::MERCHANT_CLOSED, out)?;
            }
            return Ok(());
        }
        let Some(merchant) = world.spawns.visible(merchant_id).filter(|spawn| {
            spawn.kind == SpawnKind::Npc && spawn.class.is_none_or(|class| class == 41)
        }) else {
            return out
                .log
                .diagnostic("Rejected an unavailable merchant".into());
        };
        let reach = out.wire.reaches().merchants;
        let within = reach.is_none_or(|reach| {
            world
                .player_at()
                .is_some_and(|(_, position)| reach.admits(position, merchant.position))
        });
        if !within {
            return out
                .log
                .diagnostic("Rejected a merchant out of reach".into());
        }
        out.command(command).map(drop)
    }
}

/// Takes a merchant item packet no browse took as the merchant's: its
/// item, or unreadable.
pub(super) fn merchant_view(message: &mut Message) {
    if let Message::MerchantView { item, .. } = message {
        *message = match item {
            Ok(item) => Message::Event(WorldEvent::Merchant(MerchantUpdate::Item(item.clone()))),
            Err(error) => Message::Unreadable {
                part: eq_network_game::message::Part::World,
                error: std::mem::take(error),
            },
        };
    }
}

impl Feature for Belongings {
    /// A bandolier swap's moves are predicted by its own feature, and
    /// `EQEmu` confirms them no more than an ordinary move's: they settle
    /// by the same silence (6.566). A swap goes only with no prediction
    /// left, so this restarts no other move's wait.
    fn notice(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        _out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if matches!(
            command,
            ClientCommand::Bandolier(Stamped {
                command: BandolierCommand::Swap { .. },
                ..
            })
        ) && self.rules.settles_by_silence()
            && !world.inventory.predicted()
        {
            self.settlement.sent(Instant::now());
        }
        Ok(())
    }

    fn capabilities(&self) -> Vec<crate::world::Capability> {
        use crate::world::Capability;
        let mut offered = Vec::new();
        if self.allows.items {
            offered.push(Capability::Inventory);
            offered.push(Capability::ApplyingPoison);
        }
        if self.allows.ground_drop {
            offered.push(Capability::GroundDropping);
        }
        if self.allows.merchants {
            offered.push(Capability::Trading);
        }
        if self.allows.meals {
            offered.push(Capability::Meals);
        }
        if self.allows.splitting {
            offered.push(Capability::Splitting);
        }
        if self.allows.banker_change {
            offered.push(Capability::BankerChange);
        }
        if self.allows.coins && self.allows.destroying_coins {
            offered.push(Capability::DestroyingCoins);
        }
        offered
    }

    /// Item updates and the profile's coins before admission build the
    /// inventory and the ledger the admission reports.
    fn admit(&mut self, message: &Message, world: &mut World) -> Result<()> {
        if let Some(update) = update(message) {
            self.heard = true;
            world.inventory.write(&OWNER).0.apply(update);
        }
        if let Message::Event(WorldEvent::Nourishment(nourishment)) = message {
            self.meals.admit(*nourishment);
        }
        coins_news(message, &mut world.coins.write(&OWNER).0);
        self.sharing.admit(message);
        Ok(())
    }

    /// Reports the inventory, replayed from empty so that the host's copy and
    /// this one count the same revisions.
    ///
    /// A zone sends its whole inventory, when it sends one, before the
    /// weather the client waits for to request the zone, on the same ordered
    /// stream; admission ends later on every generation. When a zone sent no
    /// inventory message by admission, the player holds nothing. Stock
    /// `EQEmu` sends a Titanium client none exactly when there is nothing to
    /// send: `Client::BulkSendInventoryItems` queues `OP_CharInventory` with
    /// one entry per item held (and banked, unless `Inventory:LazyLoadBank`),
    /// and the Titanium encoder drops a packet with no entries. It also sends
    /// none when the character's inventory fails to load from its database.
    /// The Titanium program doesn't wait for one either: its world-to-zone
    /// loop waits for the zone connection (or `ZoneUnavailable`), and it
    /// takes `OP_CharInventory` whenever it arrives (0x4acf33, 0x45af4e;
    /// read R49-36 a). Whether it clears the last zone's items at zone-in,
    /// so that it too then holds nothing, is unread (recording checklist
    /// 6.437). An unreadable or partial inventory is news, and stays as
    /// unknown as it was; a later snapshot replaces the empty one.
    fn admitted(&mut self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        self.moves = MoveOrder::default();
        self.trades.clear();
        self.merchant.clear();
        let mut admission = world.inventory.admission_updates();
        if !self.heard {
            out.log.diagnostic(
                "Zone sent no inventory message before admission; the player holds nothing".into(),
            )?;
            admission.insert(0, InventoryUpdate::Snapshot(Vec::new()));
        }
        *world.inventory.write(&OWNER) = Carried::default();
        for update in admission {
            change(update, world, out)?;
        }
        tell_coins(world, true, out)?;
        self.sharing.admitted(out)?;
        if let Some(nourishment) = self.meals.snapshot() {
            out.log
                .send(ClientEvent::World(WorldEvent::Nourishment(nourishment)))?;
        }
        Ok(())
    }

    /// Merchant work holds the inventory. Ordinary moves stay pipelined
    /// (`EQMac` 0x422b1c, Titanium 0x51a9a8).
    fn holds(&self, _world: &World, _now: Instant) -> Vec<(Resource, &'static str)> {
        if self.trades.active() {
            vec![(Resource::Inventory, "Wait for the merchant to answer")]
        } else {
            Vec::new()
        }
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        match command {
            ClientCommand::Inventory(Stamped {
                command: InventoryCommand::Move(_),
                ..
            })
            | ClientCommand::Poison(_) => self.allows.items,
            ClientCommand::Inventory(Stamped {
                command: InventoryCommand::Destroy(_),
                ..
            }) => self.allows.items && self.rules == MoveRules::EqEmu,
            ClientCommand::Inventory(Stamped {
                command: InventoryCommand::Drop(_),
                ..
            }) => self.allows.ground_drop,
            ClientCommand::Coins(Stamped {
                command: CoinCommand::Move { .. },
                ..
            }) => self.allows.coins,
            ClientCommand::Coins(Stamped {
                command: CoinCommand::Destroy { .. },
                ..
            }) => self.allows.coins && self.allows.destroying_coins,
            ClientCommand::Merchant(_) => self.allows.merchants,
            ClientCommand::Food(_) => self.allows.meals,
            ClientCommand::Coins(Stamped {
                command: CoinCommand::Split { .. } | CoinCommand::SetAutoSplit { .. },
                ..
            }) => self.allows.splitting,
            ClientCommand::Coins(Stamped {
                command: CoinCommand::Change,
                ..
            }) => self.allows.banker_change,
            _ => false,
        }
    }

    fn handle(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if !self.owns(command) {
            return Ok(());
        }
        match command {
            ClientCommand::Inventory(Stamped {
                stamp,
                command: InventoryCommand::Move(request),
            }) => self.move_item(*stamp, request, world, out),
            ClientCommand::Inventory(Stamped {
                stamp,
                command: InventoryCommand::Destroy(request),
            }) => self.destroy_item(stamp.session_id, request, world, out),
            ClientCommand::Inventory(Stamped {
                stamp,
                command: InventoryCommand::Drop(request),
            }) => Self::drop_item(stamp.session_id, request, world, out),
            ClientCommand::Coins(Stamped {
                command: CoinCommand::Move { .. } | CoinCommand::Destroy { .. },
                ..
            }) if self.sharing.changing() => {
                super::actions::refuse(command, "Wait for the banker's change.", out.log)
            }
            ClientCommand::Coins(Stamped {
                command: CoinCommand::Move { .. },
                ..
            }) => Self::move_coins(command, world, out),
            ClientCommand::Coins(Stamped {
                command: CoinCommand::Destroy { .. },
                ..
            }) => Self::destroy_coins(command, world, out),
            ClientCommand::Coins(Stamped {
                command: CoinCommand::Split { coins, .. },
                ..
            }) => self.sharing.split(command, *coins, world, out),
            ClientCommand::Coins(Stamped {
                command: CoinCommand::SetAutoSplit { on, .. },
                ..
            }) => sharing::Sharing::auto_split(command, *on, world, out),
            ClientCommand::Coins(Stamped {
                command: CoinCommand::Change,
                ..
            }) => self.sharing.change(command, world, out),
            ClientCommand::Merchant(Stamped {
                command: MerchantCommand::Shop { .. },
                ..
            }) => self.shop(command, world, out),
            ClientCommand::Food(Stamped {
                command: FoodCommand::AutoEat { auto_eat, .. },
                ..
            }) => {
                self.meals.choose(*auto_eat);
                Ok(())
            }
            ClientCommand::Poison(Stamped {
                command: PoisonCommand::Wait { total_ms, .. },
                ..
            }) => {
                self.poisons.told(*total_ms);
                Ok(())
            }
            ClientCommand::Food(Stamped {
                stamp: Stamp { session_id, .. },
                command: FoodCommand::Consume { slot, .. },
            }) => match self.meals.by_hand(*slot, world, out)? {
                Some((reason, string_id)) => {
                    out.log
                        .send(ClientEvent::World(WorldEvent::FoodAnswer(Admitted {
                            session_id: *session_id,
                            event: FoodAnswer::Refused {
                                reason: reason.into(),
                                string_id,
                            },
                        })))
                }
                None => Ok(()),
            },
            ClientCommand::Poison(Stamped {
                stamp: Stamp { session_id, .. },
                command: PoisonCommand::Apply { slot, .. },
            }) => match self.poisons.apply(*slot, world, out)? {
                Some((reason, string_id)) => {
                    out.log
                        .send(ClientEvent::World(WorldEvent::PoisoningAnswer(Admitted {
                            session_id: *session_id,
                            event: PoisoningAnswer::Refused {
                                reason: reason.into(),
                                string_id,
                            },
                        })))
                }
                None => Ok(()),
            },
            _ => self.trade(command, world, out),
        }
    }

    /// Retains the legacy Titanium refusal window. `EQMac` predictions await
    /// server evidence, regardless of how long or how many moves ago they arose.
    fn tick(&mut self, now: Instant, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        if self.rules.settles_by_silence() {
            if let Some(update) = self.settlement.due(&world.inventory, now) {
                change(update, world, out)?;
            }
        }
        if self.trades.expire(now) {
            merchant_unanswered(world, out)?;
        }
        self.poisons.tick(now, world, out)?;
        self.sharing.tick(now, world, out)
    }

    /// Follows the open merchant's list before anyone hears it, so a list
    /// quoted before the merchant's rate reaches the host at the price
    /// charged; and where a sale's echo prices nothing, prices it as the
    /// server added it to the purse, from the item the sale it answers
    /// offered, before the ledger and the host hear it (inferred: TAKP's
    /// echo price comes from padding). An echo answering no sale the
    /// session remembers adds nothing, so the purse never rises past what
    /// the server added.
    fn explain(&mut self, message: &mut Message, _world: &World) {
        merchant_view(message);
        if let Message::Event(event) = message {
            self.sharing.heard(event);
        }
        if let Message::MerchantScoped {
            merchant_id,
            update,
        } = message
        {
            if merchant::is_refusal(update) {
                return;
            }
            let current = if *merchant_id == 0 {
                // Some packets may leave the field empty. Apply the existing
                // slot correlation for results, but require identity to remove stock.
                !matches!(update, MerchantUpdate::Removed { .. })
            } else {
                u16::try_from(*merchant_id).is_ok_and(|id| {
                    self.trades
                        .receipt_is_current(id, update, self.merchant.is_open(id))
                })
            };
            *message = if current {
                Message::Event(WorldEvent::Merchant(update.clone()))
            } else {
                Message::Withheld
            };
        }
        let Message::Event(WorldEvent::Merchant(update)) = message else {
            return;
        };
        if let MerchantUpdate::Sold {
            slot,
            quantity,
            price,
        } = update
        {
            let base = self
                .trades
                .offered(InventorySlot(*slot), *quantity)
                .and_then(|item| item.details.price);
            if let Some(added) =
                base.and_then(|base| self.merchant.sale_price(self.quotes, base, *quantity))
            {
                *price = added;
            }
        }
        self.merchant.explain(update, self.quotes);
    }

    /// Item updates, the inventory change a sale's echo stands for, and what
    /// the news says about the coins; the host hears of item updates and
    /// money updates with the rest of the zone's news.
    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        // The merchant's window opens in `explain`, before this, and closes
        // here or on the player's command. The event saves read it.
        world.saves.write(&OWNER).merchant_open = self.merchant.any_open();
        let observed = self.observe_message(message, world, out);
        world.saves.write(&OWNER).merchant_open = self.merchant.any_open();
        observed
    }
}

impl Belongings {
    fn observe_message(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if matches!(message, Message::Event(WorldEvent::Coins(_))) {
            self.trades.coins_replaced();
        }
        if let Message::Event(WorldEvent::PoisonAnswered(answer)) = message {
            self.poisons.answered(*answer, out)?;
        }
        if training_cost_uncertain(message) {
            purse_uncertain(world, out)?;
        }
        let known_coins = match message {
            _ if let Some(cost) = eqmac_practice_cost(self.rules, message) => {
                eqmac_practice_paid(cost, world, out)?;
                false
            }
            Message::Event(WorldEvent::Merchant(update)) => {
                let known = self.trades.coins_current(update);
                let coin_bearing = matches!(
                    update,
                    MerchantUpdate::Bought { quantity, price, .. } if *quantity > 0 && *price > 0
                ) || matches!(
                    update,
                    MerchantUpdate::Sold { slot, quantity, price } if *slot >= 0 && *quantity > 0 && *price > 0
                );
                if coin_bearing && !known {
                    purse_uncertain(world, out)?;
                }
                known
            }
            _ => true,
        };
        if known_coins {
            if let Some(purse) = coins_news(message, &mut world.coins.write(&OWNER).0) {
                tell_coins(world, purse, out)?;
            }
        }
        // TAKP's and Quarm's answer to a split, once its addition is in.
        self.sharing.eqmac_answer(message, world, out)?;
        match message {
            Message::MerchantScoped {
                merchant_id,
                update,
            } if merchant::is_refusal(update) => {
                self.scoped_merchant_refusal(*merchant_id, update, world, out)?;
            }
            Message::Event(WorldEvent::Despawn(id)) => {
                self.merchant_departed(*id, world, out)?;
            }
            Message::Event(WorldEvent::Spawns(spawns)) => {
                for spawn in spawns {
                    self.merchant_departed(spawn.spawn_id, world, out)?;
                }
            }
            Message::Event(WorldEvent::Inventory(update)) => {
                let resync = !self.rules.settles_by_silence()
                    && resync::contradicts(&world.inventory, update);
                world.inventory.write(&OWNER).0.apply(update.clone());
                if resync {
                    // EQMac resyncs can send temporary items, incomplete bag
                    // roots and then disconnect ordinary clients. Only a new
                    // snapshot can restore safe action state, never a timer.
                    change(InventoryUpdate::Invalidated, world, out)?;
                }
                out.log.diagnostic(told(update))?;
            }
            // A whole list: the places gone, then each item, told as the
            // merchant news a list sent item by item would be.
            Message::MerchantList(items) => {
                let mut items = items.clone();
                // Without an open window the prices are not known.
                let Some(gone) = self.merchant.replace(&mut items, self.quotes) else {
                    return out
                        .log
                        .diagnostic("Merchant list with no merchant window open dropped".into());
                };
                for slot in gone {
                    out.log.send(ClientEvent::World(WorldEvent::Merchant(
                        MerchantUpdate::Removed { slot },
                    )))?;
                }
                for listed in items {
                    out.log.send(ClientEvent::World(WorldEvent::Merchant(
                        MerchantUpdate::Item(Box::new(listed)),
                    )))?;
                }
            }
            Message::Unreadable {
                part: Part::Inventory,
                ..
            } => change(InventoryUpdate::Invalidated, world, out)?,
            Message::Event(WorldEvent::Merchant(update)) => {
                self.merchant_news(update, world, out)?;
            }
            Message::Event(event) if world.owns_death(event) => {
                self.trades.clear();
                self.merchant.clear();
            }
            Message::Event(WorldEvent::Nourishment(nourishment)) if self.allows.meals => {
                self.meals
                    .nourished(*nourishment, !self.trades.active(), world, out)?;
            }
            Message::Event(WorldEvent::Exchange(ExchangeUpdate::Finished)) => {
                close_exchange(world, false, out)?;
            }
            _ => (),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{actions::Held, feature::testing};
    use super::*;
    use eq_network_game::exchange::TradeCommand;
    use eq_network_game::spells::CastCommand;
    use eq_network_game::stamp::Stamp;
    use eq_network_game::{
        food::Shortage,
        inventory::{InventorySlot, MoveQuantity, MOVE_OPCODE},
        merchant::MerchantUpdate,
        world::PostureState,
    };
    use testing::item;

    #[test]
    fn an_unknown_cursor_and_bank_are_not_reported_as_empty_coins() {
        let (_, mut world) = admitted();
        world.coins.0.purse = Some(Coins::default());
        let output = testing::run(|out| tell_coins(&world, true, out));
        output.result.unwrap();
        assert!(matches!(
            output.events[..],
            [ClientEvent::World(WorldEvent::Coins(_))]
        ));
        coins_news(
            &Message::Event(WorldEvent::CoinsElsewhere {
                cursor: Coins::default(),
                bank: Coins::default(),
                given: Coins::default(),
                offered: Coins::default(),
            }),
            &mut world.coins.0,
        );
        let output = testing::run(|out| tell_coins(&world, false, out));
        output.result.unwrap();
        assert!(matches!(
            output.events[..],
            [ClientEvent::World(WorldEvent::CoinsElsewhere { .. })]
        ));
    }

    #[test]
    fn an_observer_keeps_inventory_and_coins_without_sending_actions() {
        use eq_network_game::{command::EncodedCommand, food::Nourishment, world::Capability};
        let (mut belongings, mut world) = fed(6000, 6000);
        belongings.allows = Allowances::default();
        assert_eq!(belongings.capabilities(), Vec::<Capability>::new());
        let coins = Coins {
            copper: 123,
            ..Coins::default()
        };
        belongings
            .admit(&Message::Event(WorldEvent::Coins(coins)), &mut world)
            .unwrap();
        let output = testing::run_on(&super::super::wire::EqMac, |out| -> Result<()> {
            belongings.admitted(&mut world, out)?;
            belongings.observe(
                &Message::Event(WorldEvent::Nourishment(Nourishment {
                    fatigue: None,
                    food: 0,
                    water: 0,
                })),
                &mut world,
                out,
            )?;
            let consume = ClientCommand::Food(
                Stamp {
                    session_id: 5,
                    created: Instant::now(),
                }
                .on(FoodCommand::Consume {
                    slot: InventorySlot(22),
                }),
            );
            assert!(!belongings.owns(&consume));
            belongings.handle(&consume, &mut world, out)?;
            let move_item =
                ClientCommand::Inventory(Stamp::now(5).on(InventoryCommand::Move(InventoryMove {
                    sequence: None,
                    revision: world.inventory.revision(),
                    from: InventorySlot(22),
                    to: InventorySlot::CURSOR,
                    quantity: MoveQuantity::Whole,
                })));
            assert!(!belongings.owns(&move_item));
            belongings.handle(&move_item, &mut world, out)?;
            belongings.tick(Instant::now() + Duration::from_secs(60), &mut world, out)
        });
        output.result.unwrap();
        assert_eq!(output.sent, Vec::<EncodedCommand>::new());
        assert_eq!(output.unreliable, Vec::<EncodedCommand>::new());
        assert!(world.inventory.received());
        assert!(!world.inventory.stale());
        assert_eq!(world.inventory.items().len(), 4);
        assert_eq!(world.coins.purse, Some(coins));
        assert!(output.events.iter().any(|event| matches!(event,
            ClientEvent::World(WorldEvent::Inventory(InventoryUpdate::Snapshot(items))) if items.len() == 4)));
        assert!(output.events.iter().any(|event| matches!(event,
            ClientEvent::World(WorldEvent::Coins(reported)) if *reported == coins)));
        let output = testing::run(|out| -> Result<()> {
            belongings.observe(
                &Message::Event(WorldEvent::Inventory(InventoryUpdate::Remove(
                    InventorySlot(22),
                ))),
                &mut world,
                out,
            )?;
            assert_eq!(world.inventory.items().len(), 3);
            belongings.observe(
                &Message::Event(WorldEvent::Inventory(InventoryUpdate::Invalidated)),
                &mut world,
                out,
            )
        });
        output.result.unwrap();
        assert!(world.inventory.stale());
        assert_eq!(output.sent, Vec::<EncodedCommand>::new());
    }

    #[test]
    fn an_observer_distinguishes_an_empty_snapshot_from_no_inventory() {
        let mut belongings = Belongings::under(
            MoveRules::Takp,
            Quotes::of(eq_network_game::GameDialect::EqMac),
            Allowances::default(),
            eq_network_game::food::AutoEat::default(),
        );
        let mut world = World::new(5);
        assert!(!world.inventory.received());
        belongings
            .admit(
                &Message::Event(WorldEvent::Inventory(InventoryUpdate::Snapshot(vec![]))),
                &mut world,
            )
            .unwrap();
        let output = testing::run(|out| belongings.admitted(&mut world, out));
        output.result.unwrap();
        assert!(world.inventory.received());
        assert!(!world.inventory.stale());
        assert!(output.events.iter().any(|event| matches!(event,
            ClientEvent::World(WorldEvent::Inventory(InventoryUpdate::Snapshot(items))) if items.is_empty())));
    }

    #[test]
    fn an_admission_without_any_inventory_news_leaves_the_player_holding_nothing() {
        // A zone that sends no inventory message, as after a death that
        // left everything on the corpse.
        let mut belongings = Belongings::new(eq_network_game::food::AutoEat::default());
        let mut world = World::new(5);
        belongings
            .admit(
                &Message::Event(WorldEvent::Coins(Coins::default())),
                &mut world,
            )
            .unwrap();
        let output = testing::run(|out| belongings.admitted(&mut world, out));
        output.result.unwrap();
        assert!(world.inventory.received());
        assert!(!world.inventory.stale());
        assert!(world.inventory.items().is_empty());
        let snapshots: Vec<_> = output
            .events
            .iter()
            .filter_map(|event| match event {
                ClientEvent::World(WorldEvent::Inventory(update)) => Some(update),
                _ => None,
            })
            .collect();
        assert!(matches!(&snapshots[..], [InventoryUpdate::Snapshot(items)] if items.is_empty()));
        assert!(output.events.iter().any(|event| matches!(event,
            ClientEvent::Diagnostic(line) if line.contains("no inventory message"))));
    }

    #[test]
    fn a_snapshot_after_an_empty_admission_replaces_it_and_the_weight_follows() {
        let mut belongings = Belongings::new(eq_network_game::food::AutoEat::default());
        let mut world = World::new(5);
        *world.own_spawn = Some(7);
        world.player.admit(testing::player(7));
        testing::run(|out| belongings.admitted(&mut world, out))
            .result
            .unwrap();
        let weight = |world: &World| {
            world
                .inventory
                .carried_weight_tenths(eq_network_game::GameDialect::Titanium, 0)
        };
        assert_eq!(weight(&world), Ok(0));
        let revision = world.inventory.revision();
        let mut carried = item(22);
        carried.details.weight_tenths = 37;
        let output = testing::run(|out| {
            belongings.observe(
                &Message::Event(WorldEvent::Inventory(InventoryUpdate::Snapshot(vec![
                    carried.clone(),
                ]))),
                &mut world,
                out,
            )
        });
        output.result.unwrap();
        assert_ne!(world.inventory.revision(), revision);
        assert_eq!(world.inventory.items().len(), 1);
        assert_eq!(weight(&world), Ok(37));
    }

    #[test]
    fn an_unreadable_or_partial_inventory_at_admission_stays_unknown() {
        for news in [
            Message::Unreadable {
                part: Part::Inventory,
                error: "truncated".into(),
            },
            Message::Event(WorldEvent::Inventory(InventoryUpdate::Set(vec![item(30)]))),
        ] {
            let mut belongings = Belongings::new(eq_network_game::food::AutoEat::default());
            let mut world = World::new(5);
            belongings.admit(&news, &mut world).unwrap();
            let output = testing::run(|out| belongings.admitted(&mut world, out));
            output.result.unwrap();
            assert!(!world.inventory.received());
            assert!(!output.events.iter().any(|event| matches!(
                event,
                ClientEvent::World(WorldEvent::Inventory(InventoryUpdate::Snapshot(_)))
            )));
        }
    }

    #[test]
    fn a_mac_era_merchant_opens_only_within_reach() {
        let (mut belongings, mut world) = admitted();
        shopping_at(&mut belongings, &mut world);
        let mut merchant = testing::spawn(9, SpawnKind::Npc);
        merchant.position.x = 20.5;
        world.spawns.insert(merchant);
        let shop = |open| {
            ClientCommand::Merchant(
                Stamp {
                    session_id: 5,
                    created: Instant::now(),
                }
                .on(MerchantCommand::Shop {
                    merchant_id: 9,
                    own_id: 7,
                    open,
                }),
            )
        };
        let mut run = |wire, command: &ClientCommand, world: &mut World| {
            let outcome = testing::run_on(wire, |out| belongings.shop(command, world, out));
            outcome.result.unwrap();
            outcome.sent.len()
        };
        // TAKP reaches a merchant 20 away in 3-D; Titanium's reach is unread.
        assert_eq!(run(&super::super::wire::EqMac, &shop(true), &mut world), 0);
        assert_eq!(
            run(&super::super::wire::Titanium, &shop(true), &mut world),
            1
        );
        // A matching close still goes out after the merchant has walked away.
        assert_eq!(run(&super::super::wire::EqMac, &shop(false), &mut world), 1);
        assert_eq!(run(&super::super::wire::EqMac, &shop(false), &mut world), 0);
        let mut merchant = testing::spawn(9, SpawnKind::Npc);
        merchant.position.x = 20.0;
        world.spawns.insert(merchant);
        assert_eq!(run(&super::super::wire::EqMac, &shop(true), &mut world), 1);
    }

    /// The open window withholds the event saves; the player's own close
    /// sends the close, then the save (6.615; the window is inferred).
    #[test]
    fn closing_a_merchants_window_saves_after_the_close() {
        let (mut belongings, mut world) = admitted();
        world.saves.taken = true;
        let position = testing::player(7).position;
        world.body.admit(
            eq_network_game::movement::MotionSession::new(5, 7, position, Instant::now()).unwrap(),
        );
        shopping_at(&mut belongings, &mut world);
        assert!(!world.saves.merchant_open, "synced on the next observe");
        let coins = Message::Event(WorldEvent::Coins(Coins::default()));
        testing::run(|out| belongings.observe(&coins, &mut world, out))
            .result
            .unwrap();
        assert!(world.saves.merchant_open);
        let close = ClientCommand::Merchant(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(MerchantCommand::Shop {
                merchant_id: 9,
                own_id: 7,
                open: false,
            }),
        );
        let outcome = testing::run(|out| belongings.handle(&close, &mut world, out));
        outcome.result.unwrap();
        assert!(!world.saves.merchant_open);
        assert_eq!(outcome.sent.len(), 2);
        assert_eq!(
            outcome.sent[1],
            zoning::titanium_event_save(
                &zoning::Save {
                    position: world.body.position(),
                    vehicle: None,
                },
                zoning::save_reason::MERCHANT_CLOSED,
            )
        );
        // A second close names no open window: nothing goes out.
        let outcome = testing::run(|out| belongings.handle(&close, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent, []);
    }

    /// An inventory with one item moved to the cursor by an unanswered prediction.
    fn predicted() -> Inventory {
        let mut inventory = Inventory::default();
        inventory.apply(InventoryUpdate::Snapshot(vec![item(22)]));
        inventory.apply(InventoryUpdate::Prediction(vec![item(30)]));
        inventory
    }

    /// Admitted player 7, carrying one item in slot 22.
    /// Merchant 9 open at a rate of 1, listing place 3 for 25 copper, with
    /// a platinum in the purse.
    pub(super) fn shopping_at(belongings: &mut Belongings, world: &mut World) {
        world.spawns.insert(testing::spawn(9, SpawnKind::Npc));
        let purse = Message::Event(WorldEvent::Coins(Coins {
            platinum: 1,
            ..Coins::default()
        }));
        testing::run(|out| belongings.observe(&purse, world, out))
            .result
            .unwrap();
        for mut news in [
            MerchantUpdate::Opened {
                merchant_id: 9,
                accepted: true,
                rate: 1.0,
            },
            MerchantUpdate::Item(Box::new(eq_network_game::merchant::MerchantItem {
                slot: 3,
                price: 25,
                quantity: 0,
                item: item(3),
            })),
        ]
        .map(|update| Message::Event(WorldEvent::Merchant(update)))
        {
            belongings.explain(&mut news, world);
        }
    }

    pub(super) fn admitted() -> (Belongings, World) {
        let mut belongings = Belongings::new(eq_network_game::food::AutoEat::default());
        let mut world = World::new(5);
        let snapshot = Message::Event(WorldEvent::Inventory(InventoryUpdate::Snapshot(vec![
            item(22),
        ])));
        belongings.admit(&snapshot, &mut world).unwrap();
        *world.own_spawn = Some(7);
        world.player.admit(testing::player(7));
        testing::run(|out| belongings.admitted(&mut world, out))
            .result
            .unwrap();
        (belongings, world)
    }

    /// Admitted player 7, carrying a ration (22), a bag (23) holding a
    /// drink, and the profile's word on how fed and watered they are.
    fn fed(food: u32, water: u32) -> (Belongings, World) {
        use eq_network_game::food::Nourishment;
        let mut belongings = Belongings::new(eq_network_game::food::AutoEat::default());
        let mut world = World::new(5);
        let typed = |slot, item_type| {
            let mut item = item(slot);
            item.rules.item_type = item_type;
            item
        };
        let mut bag = item(23);
        bag.bag_slots = 4;
        let drink = InventorySlot(23).child(0).unwrap().0;
        let snapshot = Message::Event(WorldEvent::Inventory(InventoryUpdate::Snapshot(vec![
            typed(22, 14),
            bag,
            typed(drink, 15),
            typed(24, 11),
        ])));
        belongings.admit(&snapshot, &mut world).unwrap();
        belongings
            .admit(
                &Message::Event(WorldEvent::Nourishment(Nourishment {
                    fatigue: None,
                    food,
                    water,
                })),
                &mut world,
            )
            .unwrap();
        *world.own_spawn = Some(7);
        world.player.admit(testing::player(7));
        testing::run(|out| belongings.admitted(&mut world, out))
            .result
            .unwrap();
        (belongings, world)
    }

    /// A poison in a pack slot, another in a bag's first slot and a ration
    /// beside them, for a player with the Apply Poison skill.
    fn poisoned(
        belongings: &mut Belongings,
        wire: &'static dyn super::super::wire::Wire,
    ) -> (World, InventorySlot, InventorySlot) {
        let mut world = World::new(5);
        let mut bag = item(23);
        bag.bag_slots = 4;
        let bagged = InventorySlot(23).child(0).unwrap();
        let poison = |slot: InventorySlot| {
            let mut poison = item(slot.0);
            poison.rules.item_type = eq_network_game::poisons::POISON_ITEM_TYPE;
            poison
        };
        let mut ration = item(22);
        ration.rules.item_type = 14;
        let snapshot = Message::Event(WorldEvent::Inventory(InventoryUpdate::Snapshot(vec![
            ration,
            bag,
            poison(bagged),
            poison(InventorySlot(25)),
        ])));
        belongings.admit(&snapshot, &mut world).unwrap();
        *world.own_spawn = Some(7);
        let mut player = testing::player(7);
        let mut skills = vec![0; 100];
        skills[6] = 20;
        player.skills = Some(skills);
        world.player.admit(player);
        testing::run_on(wire, |out| belongings.admitted(&mut world, out))
            .result
            .unwrap();
        (world, InventorySlot(25), bagged)
    }

    fn no_sends() -> [eq_network_game::command::EncodedCommand; 0] {
        []
    }

    fn world_events(events: &[ClientEvent]) -> Vec<&WorldEvent> {
        events
            .iter()
            .filter_map(|event| match event {
                ClientEvent::World(event) => Some(event),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_poison_goes_on_after_a_seated_wait_and_stays_until_the_server_says() {
        use eq_network_game::poisons;
        for wire in [
            &super::super::wire::Titanium as &'static dyn super::super::wire::Wire,
            &super::super::wire::EqMac,
        ] {
            let mut belongings = Belongings::new(eq_network_game::food::AutoEat::default());
            assert!(belongings
                .capabilities()
                .contains(&crate::world::Capability::ApplyingPoison));
            let (mut world, vial, _) = poisoned(&mut belongings, wire);
            let apply = |slot| {
                ClientCommand::Poison(
                    Stamp {
                        session_id: 5,
                        created: Instant::now(),
                    }
                    .on(PoisonCommand::Apply { slot }),
                )
            };
            assert!(belongings.owns(&apply(vial)));
            assert_eq!(
                apply(vial).capability(),
                Some(crate::world::Capability::ApplyingPoison)
            );
            let request = if wire.dialect() == eq_network_game::GameDialect::EqMac {
                poisons::eqmac_request(vial)
            } else {
                poisons::titanium_request(vial)
            }
            .unwrap();
            let before = world.inventory.items().clone();
            // The click sits the standing player down and starts the wait;
            // only the sit goes out.
            let outcome =
                testing::run_on(wire, |out| belongings.handle(&apply(vial), &mut world, out));
            outcome.result.unwrap();
            assert_eq!(outcome.sent.len(), 1, "{:?}", outcome.sent);
            assert_ne!(outcome.sent[0], request);
            assert_eq!(world.posture.current(), Some(PostureState::Sitting));
            assert!(
                matches!(
                    world_events(&outcome.events).as_slice(),
                    [
                        WorldEvent::Posture {
                            posture: PostureState::Sitting,
                            ..
                        },
                        WorldEvent::PoisoningAnswer(Admitted { session_id: 5, event: PoisoningAnswer::Started { slot, string_id: 0x305e } }),
                    ] if *slot == vial
                ),
                "{:?}",
                outcome.events
            );
            // Nothing goes out before the wait is over, and another click
            // meanwhile is ignored without a word.
            let tick = |belongings: &mut Belongings, world: &mut World, now| {
                testing::run_on(wire, |out| belongings.tick(now, world, out))
            };
            let early = tick(&mut belongings, &mut world, Instant::now());
            early.result.unwrap();
            assert_eq!(early.sent, no_sends());
            let again =
                testing::run_on(wire, |out| belongings.handle(&apply(vial), &mut world, out));
            again.result.unwrap();
            assert_eq!(again.sent, no_sends());
            assert!(world_events(&again.events).is_empty(), "{:?}", again.events);
            belongings
                .poisons
                .backdate(poisons_wait().saturating_sub(std::time::Duration::from_millis(50)));
            let short = tick(&mut belongings, &mut world, Instant::now());
            short.result.unwrap();
            assert_eq!(short.sent, no_sends());
            belongings
                .poisons
                .backdate(std::time::Duration::from_millis(100));
            let sent = tick(&mut belongings, &mut world, Instant::now());
            sent.result.unwrap();
            assert_eq!(sent.sent, std::slice::from_ref(&request));
            assert!(world_events(&sent.events).is_empty(), "{:?}", sent.events);
            // The server's own record takes it out.
            assert_eq!(world.inventory.items(), &before);
            // In flight, a click is ignored too, and nothing more goes out.
            let held =
                testing::run_on(wire, |out| belongings.handle(&apply(vial), &mut world, out));
            held.result.unwrap();
            assert_eq!(held.sent, no_sends());
            assert!(world_events(&held.events).is_empty(), "{:?}", held.events);
            assert_eq!(
                tick(&mut belongings, &mut world, Instant::now()).sent,
                no_sends()
            );
            answers_end_the_hold(wire, &mut belongings, &mut world, vial);
        }
    }

    /// The server's answer ends the poison in flight; a stray one is told
    /// once, and the next click starts again, already seated.
    fn answers_end_the_hold(
        wire: &'static dyn super::super::wire::Wire,
        belongings: &mut Belongings,
        world: &mut World,
        vial: InventorySlot,
    ) {
        use eq_network_game::poisons;
        let apply = |slot| {
            ClientCommand::Poison(
                Stamp {
                    session_id: 5,
                    created: Instant::now(),
                }
                .on(PoisonCommand::Apply { slot }),
            )
        };
        let answer = |slot| {
            Message::Event(WorldEvent::PoisonAnswered(poisons::PoisonAnswer {
                slot,
                applied: true,
            }))
        };
        let heard = testing::run_on(wire, |out| belongings.observe(&answer(vial), world, out));
        heard.result.unwrap();
        assert!(heard.events.is_empty(), "{:?}", heard.events);
        // A stray answer is told once.
        for told in [1, 0] {
            let heard = testing::run_on(wire, |out| {
                belongings.observe(&answer(InventorySlot(22)), world, out)
            });
            heard.result.unwrap();
            assert_eq!(heard.events.len(), told, "{:?}", heard.events);
        }
        // Answered, the next click starts again, already seated: nothing
        // goes out at once.
        let next = testing::run_on(wire, |out| belongings.handle(&apply(vial), world, out));
        next.result.unwrap();
        assert_eq!(next.sent, no_sends());
        assert!(matches!(
            world_events(&next.events).as_slice(),
            [WorldEvent::PoisoningAnswer(Admitted {
                event: PoisoningAnswer::Started { .. },
                ..
            })]
        ));
    }

    fn poisons_wait() -> std::time::Duration {
        poisons::WAIT
    }

    #[test]
    fn leaving_the_seat_before_the_wait_ends_stops_the_poison() {
        let wire = &super::super::wire::Titanium;
        let mut belongings = Belongings::new(eq_network_game::food::AutoEat::default());
        let (mut world, vial, _) = poisoned(&mut belongings, wire);
        let apply = ClientCommand::Poison(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(PoisonCommand::Apply { slot: vial }),
        );
        testing::run_on(wire, |out| belongings.handle(&apply, &mut world, out))
            .result
            .unwrap();
        testing::run_on(wire, |out| {
            world
                .posture
                .set(7, eq_network_game::command::Posture::Standing, out)
        })
        .result
        .unwrap();
        belongings
            .poisons
            .backdate(poisons_wait() + std::time::Duration::from_secs(1));
        let tick = testing::run_on(wire, |out| belongings.tick(Instant::now(), &mut world, out));
        tick.result.unwrap();
        assert_eq!(tick.sent, no_sends());
        assert!(
            matches!(
                world_events(&tick.events).as_slice(),
                [WorldEvent::PoisoningAnswer(Admitted {
                    session_id: 5,
                    event: PoisoningAnswer::Interrupted { string_id: 0x30d1 }
                })]
            ),
            "{:?}",
            tick.events
        );
        // Nothing is left to send.
        let later = testing::run_on(wire, |out| belongings.tick(Instant::now(), &mut world, out));
        assert_eq!(later.sent, no_sends());
        assert!(later.events.is_empty(), "{:?}", later.events);
    }

    #[test]
    fn a_poison_click_sits_or_refuses_before_it_is_ignored_and_a_stand_restarts_it() {
        use eq_network_game::command::Posture;
        let wire = &super::super::wire::Titanium;
        let mut belongings = Belongings::new(eq_network_game::food::AutoEat::default());
        let (mut world, vial, _) = poisoned(&mut belongings, wire);
        let apply = ClientCommand::Poison(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(PoisonCommand::Apply { slot: vial }),
        );
        let stance = |world: &mut World, posture| {
            testing::run_on(wire, |out| world.posture.set(7, posture, out))
                .result
                .unwrap();
        };
        // (b) A stand, then a click before the next tick: the stand ended
        // the first wait, so the click sits the player and starts anew.
        testing::run_on(wire, |out| belongings.handle(&apply, &mut world, out))
            .result
            .unwrap();
        stance(&mut world, Posture::Standing);
        let restart = testing::run_on(wire, |out| belongings.handle(&apply, &mut world, out));
        restart.result.unwrap();
        assert_eq!(restart.sent.len(), 1, "{:?}", restart.sent);
        assert!(
            matches!(
                world_events(&restart.events).as_slice(),
                [
                    WorldEvent::PoisoningAnswer(Admitted {
                        event: PoisoningAnswer::Interrupted {
                            string_id: 0x30d1,
                            ..
                        },
                        ..
                    }),
                    WorldEvent::Posture {
                        posture: PostureState::Sitting,
                        ..
                    },
                    WorldEvent::PoisoningAnswer(Admitted {
                        event: PoisoningAnswer::Started { .. },
                        ..
                    }),
                ]
            ),
            "{:?}",
            restart.events
        );
        belongings
            .poisons
            .backdate(poisons_wait() + std::time::Duration::from_secs(1));
        let sent = testing::run_on(wire, |out| belongings.tick(Instant::now(), &mut world, out));
        sent.result.unwrap();
        assert_eq!(sent.sent.len(), 1, "{:?}", sent.sent);
        // (a) In flight, a standing player's click still sits them, and
        // only then is ignored: the sit goes out, nothing else.
        stance(&mut world, Posture::Standing);
        let sat = testing::run_on(wire, |out| belongings.handle(&apply, &mut world, out));
        sat.result.unwrap();
        assert_eq!(sat.sent.len(), 1, "{:?}", sat.sent);
        assert!(
            matches!(
                world_events(&sat.events).as_slice(),
                [WorldEvent::Posture {
                    posture: PostureState::Sitting,
                    ..
                }]
            ),
            "{:?}",
            sat.events
        );
        assert_eq!(world.posture.current(), Some(PostureState::Sitting));
        // In flight and ducking, the click is refused with 0x305d.
        stance(&mut world, Posture::Ducking);
        let ducked = testing::run_on(wire, |out| belongings.handle(&apply, &mut world, out));
        ducked.result.unwrap();
        assert_eq!(ducked.sent, no_sends());
        assert!(
            matches!(
                world_events(&ducked.events).as_slice(),
                [WorldEvent::PoisoningAnswer(Admitted {
                    event: PoisoningAnswer::Refused {
                        string_id: Some(0x305d),
                        ..
                    },
                    ..
                })]
            ),
            "{:?}",
            ducked.events
        );
    }

    #[test]
    fn the_poison_wait_follows_the_hosts_effect_total_on_each_tick() {
        use std::time::Duration;
        let wire = &super::super::wire::Titanium;
        let apply = ClientCommand::Poison(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(PoisonCommand::Apply {
                slot: InventorySlot(25),
            }),
        );
        let wait =
            |total_ms| ClientCommand::Poison(Stamp::now(5).on(PoisonCommand::Wait { total_ms }));
        // Starts a poison with the host's total, then reports how many
        // requests each tick sends after the wait has run this long.
        let start = |total| {
            let mut belongings = Belongings::new(eq_network_game::food::AutoEat::default());
            let (mut world, _, _) = poisoned(&mut belongings, wire);
            if let Some(total) = total {
                testing::run_on(wire, |out| belongings.handle(&wait(total), &mut world, out))
                    .result
                    .unwrap();
            }
            testing::run_on(wire, |out| belongings.handle(&apply, &mut world, out))
                .result
                .unwrap();
            (belongings, world)
        };
        let after = |belongings: &mut Belongings, world: &mut World, by: Duration| {
            belongings.poisons.backdate(by);
            let tick = testing::run_on(wire, |out| belongings.tick(Instant::now(), world, out));
            tick.result.unwrap();
            tick.sent.len()
        };
        // A total that is not 0 replaces the 10 s; 0, untold or None waits 10 s.
        for (total, delay) in [
            (Some(Some(5000)), 5000),
            (Some(Some(15_000)), 15_000),
            (Some(Some(0)), 10_000),
            (Some(None), 10_000),
            (None, 10_000),
        ] {
            let (mut belongings, mut world) = start(total);
            let ms = Duration::from_millis;
            assert_eq!(
                after(&mut belongings, &mut world, ms(delay - 50)),
                0,
                "{total:?}"
            );
            assert_eq!(after(&mut belongings, &mut world, ms(100)), 1, "{total:?}");
            assert_eq!(after(&mut belongings, &mut world, ms(100)), 0, "{total:?}");
        }
        // A total told mid-wait is read on the next tick against the same
        // start: 6 s in, a 5 s total sends at once.
        let (mut belongings, mut world) = start(None);
        assert_eq!(
            after(&mut belongings, &mut world, Duration::from_secs(6)),
            0
        );
        testing::run_on(wire, |out| {
            belongings.handle(&wait(Some(5000)), &mut world, out)
        })
        .result
        .unwrap();
        assert_eq!(after(&mut belongings, &mut world, Duration::ZERO), 1);
        // A negative total never sends; turned positive again, the send goes
        // once the elapsed time passes it.
        let (mut belongings, mut world) = start(Some(Some(-1)));
        assert_eq!(
            after(&mut belongings, &mut world, Duration::from_secs(60)),
            0
        );
        testing::run_on(wire, |out| {
            belongings.handle(&wait(Some(90_000)), &mut world, out)
        })
        .result
        .unwrap();
        assert_eq!(
            after(&mut belongings, &mut world, Duration::from_secs(29)),
            0
        );
        assert_eq!(
            after(&mut belongings, &mut world, Duration::from_secs(2)),
            1
        );
        // A negative total's wait still ends with a stand.
        let (mut belongings, mut world) = start(Some(Some(-1)));
        testing::run_on(wire, |out| {
            world
                .posture
                .set(7, eq_network_game::command::Posture::Standing, out)
        })
        .result
        .unwrap();
        let tick = testing::run_on(wire, |out| belongings.tick(Instant::now(), &mut world, out));
        tick.result.unwrap();
        assert!(matches!(
            world_events(&tick.events).as_slice(),
            [WorldEvent::PoisoningAnswer(Admitted {
                event: PoisoningAnswer::Interrupted { .. },
                ..
            })]
        ));
    }

    #[test]
    fn a_stand_and_re_sit_between_two_ticks_stops_the_poison() {
        use eq_network_game::command::Posture;
        let wire = &super::super::wire::Titanium;
        let mut belongings = Belongings::new(eq_network_game::food::AutoEat::default());
        let (mut world, vial, _) = poisoned(&mut belongings, wire);
        let apply = ClientCommand::Poison(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(PoisonCommand::Apply { slot: vial }),
        );
        testing::run_on(wire, |out| belongings.handle(&apply, &mut world, out))
            .result
            .unwrap();
        for posture in [Posture::Standing, Posture::Sitting] {
            testing::run_on(wire, |out| world.posture.set(7, posture, out))
                .result
                .unwrap();
        }
        assert_eq!(world.posture.current(), Some(PostureState::Sitting));
        belongings
            .poisons
            .backdate(poisons_wait() + std::time::Duration::from_secs(1));
        let tick = testing::run_on(wire, |out| belongings.tick(Instant::now(), &mut world, out));
        tick.result.unwrap();
        assert_eq!(tick.sent, no_sends());
        assert!(
            matches!(
                world_events(&tick.events).as_slice(),
                [WorldEvent::PoisoningAnswer(Admitted {
                    event: PoisoningAnswer::Interrupted { .. },
                    ..
                })]
            ),
            "{:?}",
            tick.events
        );
        // A server report repeating the seat does not cancel a new wait.
        let restart = testing::run_on(wire, |out| belongings.handle(&apply, &mut world, out));
        restart.result.unwrap();
        world.posture.observed(PostureState::Sitting);
        belongings
            .poisons
            .backdate(poisons_wait() + std::time::Duration::from_secs(1));
        let sent = testing::run_on(wire, |out| belongings.tick(Instant::now(), &mut world, out));
        sent.result.unwrap();
        assert_eq!(sent.sent.len(), 1, "{:?}", sent.sent);
    }

    #[test]
    fn a_poison_is_refused_without_the_skill_a_seat_or_a_top_level_slot() {
        let wire = &super::super::wire::Titanium;
        let refused = |belongings: &mut Belongings, world: &mut World, slot| {
            let outcome = testing::run_on(wire, |out| {
                belongings.handle(
                    &ClientCommand::Poison(
                        Stamp {
                            session_id: 5,
                            created: Instant::now(),
                        }
                        .on(PoisonCommand::Apply { slot }),
                    ),
                    world,
                    out,
                )
            });
            outcome.result.unwrap();
            assert_eq!(outcome.sent, no_sends());
            match world_events(&outcome.events).as_slice() {
                [WorldEvent::PoisoningAnswer(Admitted {
                    session_id: 5,
                    event: PoisoningAnswer::Refused { reason, string_id },
                })] => (reason.clone(), *string_id),
                other => panic!("{other:?}"),
            }
        };
        let mut belongings = Belongings::new(eq_network_game::food::AutoEat::default());
        let (mut world, vial, bagged) = poisoned(&mut belongings, wire);
        // In a bag, the program's item use does not reach it.
        assert_eq!(
            refused(&mut belongings, &mut world, bagged),
            ("Take the poison out of the bag to apply it".into(), None)
        );
        for (slot, reason) in [
            (InventorySlot(22), "That is not a poison"),
            (InventorySlot(24), "There is no item there"),
        ] {
            assert_eq!(
                refused(&mut belongings, &mut world, slot),
                (reason.into(), None)
            );
        }
        // Ducking, the program does not sit the player, and refuses.
        testing::run_on(wire, |out| {
            world
                .posture
                .set(7, eq_network_game::command::Posture::Ducking, out)
        })
        .result
        .unwrap();
        assert_eq!(refused(&mut belongings, &mut world, vial).1, Some(0x305d));
        // Without the skill, nothing else happens: no sit either.
        let mut belongings = Belongings::new(eq_network_game::food::AutoEat::default());
        let (mut world, vial, _) = poisoned(&mut belongings, wire);
        world.player.corrected().unwrap().skills.as_mut().unwrap()[6] = 0;
        assert_eq!(refused(&mut belongings, &mut world, vial).1, Some(0x305f));
        assert_eq!(world.posture.current(), None);
        // Skills not yet reported are not the program's 0: our words.
        world.player.corrected().unwrap().skills = None;
        assert_eq!(
            refused(&mut belongings, &mut world, vial),
            ("Wait for your skills to be known".into(), None)
        );
    }

    #[test]
    fn an_observer_applies_no_poison() {
        let mut belongings = Belongings::new(eq_network_game::food::AutoEat::default());
        belongings.allows = Allowances::default();
        assert!(!belongings.owns(&ClientCommand::Poison(
            Stamp {
                session_id: 5,
                created: Instant::now()
            }
            .on(PoisonCommand::Apply {
                slot: InventorySlot(22)
            })
        )));
    }

    #[test]
    fn a_hungry_or_thirsty_player_eats_and_drinks_what_they_carry() {
        use eq_network_game::food::{consume, Meal, Nourishment};
        let (mut belongings, mut world) = fed(6000, 6000);
        let hungry = |food, water| {
            Message::Event(WorldEvent::Nourishment(Nourishment {
                fatigue: None,
                food,
                water,
            }))
        };
        // Fed and watered: nothing happens.
        let outcome = testing::run(|out| belongings.observe(&hungry(3001, 6000), &mut world, out));
        assert!(outcome.sent.is_empty(), "sent {:?}", outcome.sent);
        // Both low: the ration, then the drink in the bag, each one taken.
        let drink = InventorySlot(23).child(0).unwrap();
        let outcome = testing::run(|out| belongings.observe(&hungry(3000, 2000), &mut world, out));
        outcome.result.unwrap();
        assert_eq!(
            outcome.sent,
            [
                consume(InventorySlot(22), Meal::Food, false),
                consume(drink, Meal::Drink, false)
            ]
        );
        assert_eq!(
            inventory_events(&outcome.events),
            [
                &InventoryUpdate::Deduct {
                    slot: InventorySlot(22),
                    quantity: 1
                },
                &InventoryUpdate::Deduct {
                    slot: drink,
                    quantity: 1
                }
            ]
        );
        // The answer to the bite of food still counts the drink short, and
        // the answer to the drink comes next: neither is eaten twice.
        for answer in [hungry(4500, 2000), hungry(4500, 3500)] {
            let outcome = testing::run(|out| belongings.observe(&answer, &mut world, out));
            outcome.result.unwrap();
            assert!(outcome.sent.is_empty(), "sent {:?}", outcome.sent);
        }
        // With the ration gone, a hungry player hears there is nothing to eat.
        let outcome = testing::run(|out| belongings.observe(&hungry(100, 6000), &mut world, out));
        assert!(outcome.sent.is_empty(), "sent {:?}", outcome.sent);
        assert!(matches!(
            outcome.events[..],
            [ClientEvent::World(WorldEvent::NothingToEat {
                food: Some(Shortage::Nothing),
                water: None
            })]
        ));
    }

    #[test]
    fn food_with_modifiers_waits_for_the_player_unless_anything_goes() {
        use eq_network_game::food::{consume, AutoEat, Meal, Nourishment};
        let (mut belongings, mut world) = fed(6000, 6000);
        let mut ration = item(22);
        ration.rules.item_type = 14;
        ration.details.stats.push(eq_network_game::items::ItemStat {
            label: "STR".into(),
            value: 1,
        });
        world.inventory.0.apply(InventoryUpdate::Set(vec![ration]));
        let hungry = Message::Event(WorldEvent::Nourishment(Nourishment {
            fatigue: None,
            food: 2000,
            water: 6000,
        }));
        let outcome = testing::run(|out| belongings.observe(&hungry, &mut world, out));
        assert!(outcome.sent.is_empty(), "sent {:?}", outcome.sent);
        assert!(matches!(
            outcome.events[..],
            [ClientEvent::World(WorldEvent::NothingToEat {
                food: Some(Shortage::OnlyModified),
                water: None
            })]
        ));
        // The host lets anything go.
        let anything = ClientCommand::Food(Stamp::now(5).on(FoodCommand::AutoEat {
            auto_eat: AutoEat::Anything,
        }));
        assert!(belongings.owns(&anything));
        testing::run(|out| belongings.handle(&anything, &mut world, out))
            .result
            .unwrap();
        let outcome = testing::run(|out| belongings.observe(&hungry, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(
            outcome.sent,
            [consume(InventorySlot(22), Meal::Food, false)]
        );
    }

    #[test]
    fn a_bite_by_hand_counts_and_a_full_player_is_told_so() {
        use eq_network_game::food::{consume, Meal};
        let eat = |slot| {
            ClientCommand::Food(
                Stamp {
                    session_id: 5,
                    created: Instant::now(),
                }
                .on(FoodCommand::Consume {
                    slot: InventorySlot(slot),
                }),
            )
        };
        let refusals = |events: &[ClientEvent]| -> Vec<String> {
            events
                .iter()
                .filter_map(|event| match event {
                    ClientEvent::World(WorldEvent::FoodAnswer(Admitted {
                        event: FoodAnswer::Refused { reason, .. },
                        ..
                    })) => Some(reason.clone()),
                    _ => None,
                })
                .collect()
        };
        let (mut belongings, mut world) = fed(6000, 4000);
        let outcome = testing::run(|out| belongings.handle(&eat(22), &mut world, out));
        assert!(outcome.sent.is_empty(), "sent {:?}", outcome.sent);
        assert_eq!(refusals(&outcome.events), ["You are too full to eat more"]);
        let outcome = testing::run(|out| belongings.handle(&eat(24), &mut world, out));
        assert_eq!(refusals(&outcome.events), ["You cannot eat or drink that"]);
        let drink = InventorySlot(23).child(0).unwrap();
        let outcome = testing::run(|out| belongings.handle(&eat(drink.0), &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent, [consume(drink, Meal::Drink, true)]);
        assert!(!world.inventory.items().contains_key(&drink));
    }

    pub(super) fn inventory_events(events: &[ClientEvent]) -> Vec<&InventoryUpdate> {
        events
            .iter()
            .filter_map(|event| match event {
                ClientEvent::World(
                    WorldEvent::Inventory(update)
                    | WorldEvent::InventoryAnswer(Admitted {
                        event:
                            InventoryAnswer::Action {
                                update: Some(update),
                                ..
                            },
                        ..
                    }),
                ) => Some(update),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn moves_settle_once_the_last_one_goes_unrefused_for_the_window() {
        let start = Instant::now();
        let mut inventory = predicted();
        let mut settlement = Settlement::default();
        assert_eq!(settlement.due(&inventory, start), None);
        settlement.sent(start);
        settlement.sent(start + Duration::from_secs(1));
        assert_eq!(settlement.due(&inventory, start + REFUSAL_WINDOW), None);
        let due = start + Duration::from_secs(1) + REFUSAL_WINDOW;
        assert_eq!(
            settlement.due(&inventory, due),
            Some(InventoryUpdate::Settled)
        );
        assert_eq!(settlement.due(&inventory, due), None);
        // Nothing left to settle: moves the server already answered stay quiet.
        settlement.sent(start);
        inventory.apply(InventoryUpdate::Settled);
        assert_eq!(settlement.due(&inventory, due), None);
    }

    #[test]
    fn each_inventory_update_the_zone_sends_is_told_in_one_line() {
        let (mut belongings, mut world) = admitted();
        let mut told = Vec::new();
        for update in [
            InventoryUpdate::Set(vec![item(22), item(23)]),
            InventoryUpdate::WorldEmptied,
        ] {
            let message = Message::Event(WorldEvent::Inventory(update));
            let outcome = testing::run(|out| belongings.observe(&message, &mut world, out));
            outcome.result.unwrap();
            told.extend(outcome.events.into_iter().filter_map(|event| match event {
                ClientEvent::Diagnostic(line) => Some(line),
                _ => None,
            }));
        }
        assert_eq!(
            told,
            [
                "Zone sent an inventory update: slots 22, 23 set",
                "Zone sent an inventory update: the world container emptied",
            ]
        );
    }

    #[test]
    fn the_admission_reports_the_inventory_staged_before_it() {
        let (_, world) = admitted();
        assert!(world.inventory.items().contains_key(&InventorySlot(22)));
        let mut belongings = Belongings::new(eq_network_game::food::AutoEat::default());
        let mut world = World::new(5);
        let snapshot = Message::Event(WorldEvent::Inventory(InventoryUpdate::Snapshot(vec![
            item(22),
        ])));
        belongings.admit(&snapshot, &mut world).unwrap();
        let outcome = testing::run(|out| belongings.admitted(&mut world, out));
        outcome.result.unwrap();
        assert!(
            !inventory_events(&outcome.events).is_empty(),
            "admission should report the inventory"
        );
        assert!(world.inventory.received());
    }

    /// Admitted player 7 on TAKP, carrying a ration (22) and another item
    /// (23).
    fn admitted_on_takp() -> (Belongings, World) {
        let mut belongings = Belongings::under(
            MoveRules::Takp,
            Quotes::BeforeRate,
            Allowances::STANDARD,
            eq_network_game::food::AutoEat::default(),
        );
        let mut world = World::new(5);
        let mut ration = item(22);
        ration.rules.item_type = 14;
        let snapshot = Message::Event(WorldEvent::Inventory(InventoryUpdate::Snapshot(vec![
            ration,
            item(23),
        ])));
        belongings.admit(&snapshot, &mut world).unwrap();
        *world.own_spawn = Some(7);
        world.player.admit(testing::player(7));
        world.spawns.insert(testing::spawn(9, SpawnKind::Npc));
        testing::run_on(&super::super::wire::EqMac, |out| {
            belongings.admitted(&mut world, out)
        })
        .result
        .unwrap();
        (belongings, world)
    }

    #[test]
    fn quarm_merchant_policy_prices_buys_without_inventing_delivery() {
        let setup =
            super::super::servers::Setup::new("Tester", eq_network_game::food::AutoEat::default());
        let mut merchant = super::super::servers::server_type(crate::client::ServerProtocol::Quarm)
            .inventory(&setup)
            .unwrap()
            .feature;
        assert!(merchant
            .capabilities()
            .contains(&crate::world::Capability::Trading));
        let (_, mut world) = admitted_on_takp();
        world.coins.0.purse = Some(Coins::from_copper(1000));
        let mut opened = Message::Event(WorldEvent::Merchant(MerchantUpdate::Opened {
            merchant_id: 9,
            accepted: true,
            rate: 1.25,
        }));
        merchant.explain(&mut opened, &world);
        let stock = Message::MerchantList(vec![eq_network_game::merchant::MerchantItem {
            slot: 3,
            price: 100,
            quantity: 0,
            item: item(3),
        }]);
        let wire = &super::super::wire::EqMac;
        let outcome = testing::run_on(wire, |out| merchant.observe(&stock, &mut world, out));
        outcome.result.unwrap();
        assert!(
            matches!(&outcome.events[..], [ClientEvent::World(WorldEvent::Merchant(MerchantUpdate::Item(item)))] if item.price == 125)
        );
        let before = world.inventory.items().clone();
        let buy = |quantity| {
            ClientCommand::Merchant(
                Stamp {
                    session_id: 5,
                    created: Instant::now(),
                }
                .on(MerchantCommand::Buy {
                    merchant_id: 9,
                    own_id: 7,
                    slot: 3,
                    quantity,
                }),
            )
        };
        let outcome = testing::run_on(wire, |out| merchant.handle(&buy(2), &mut world, out));
        outcome.result.unwrap();
        assert!(
            outcome.sent.is_empty(),
            "nonstack stock must not accept guessed quantities"
        );
        let outcome = testing::run_on(wire, |out| merchant.handle(&buy(1), &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent.len(), 1);
        assert_eq!(outcome.sent[0].opcode, 0x3540);
        assert_eq!(
            outcome.sent[0].body,
            [9, 0, 7, 0, 3, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(world.inventory.items(), &before);
        assert_eq!(world.coins.purse, Some(Coins::from_copper(1000)));
        let bought = Message::Event(WorldEvent::Merchant(MerchantUpdate::Bought {
            slot: 3,
            quantity: 1,
            price: 125,
        }));
        testing::run_on(wire, |out| merchant.observe(&bought, &mut world, out))
            .result
            .unwrap();
        assert_eq!(world.coins.purse, Some(Coins::from_copper(875)));
        assert_eq!(
            world.inventory.items(),
            &before,
            "a purchase echo is not item delivery"
        );
    }

    #[test]
    fn quarm_purchase_withholds_unknown_capacity_without_coin_or_item_changes() {
        let setup =
            super::super::servers::Setup::new("Tester", eq_network_game::food::AutoEat::default());
        let mut merchant = super::super::servers::server_type(crate::client::ServerProtocol::Quarm)
            .inventory(&setup)
            .unwrap()
            .feature;
        let (_, mut world) = admitted_on_takp();
        world.coins.0.purse = Some(Coins::from_copper(1000));
        let mut opened = Message::Event(WorldEvent::Merchant(MerchantUpdate::Opened {
            merchant_id: 9,
            accepted: true,
            rate: 1.0,
        }));
        merchant.explain(&mut opened, &world);
        let stock = Message::MerchantList(vec![eq_network_game::merchant::MerchantItem {
            slot: 3,
            price: 25,
            quantity: 0,
            item: item(3),
        }]);
        let wire = &super::super::wire::EqMac;
        testing::run_on(wire, |out| merchant.observe(&stock, &mut world, out))
            .result
            .unwrap();
        let buy = ClientCommand::Merchant(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(MerchantCommand::Buy {
                merchant_id: 9,
                own_id: 7,
                slot: 3,
                quantity: 1,
            }),
        );
        for update in [
            InventoryUpdate::Set(vec![item(30)]),
            InventoryUpdate::Snapshot((22..=29).map(item).collect()),
            InventoryUpdate::Invalidated,
        ] {
            world.inventory.0.apply(update);
            let before = world.inventory.items().clone();
            let outcome = testing::run_on(wire, |out| merchant.handle(&buy, &mut world, out));
            outcome.result.unwrap();
            assert_eq!(outcome.sent, []);
            assert_eq!(world.inventory.items(), &before);
            assert_eq!(world.coins.purse, Some(Coins::from_copper(1000)));
            assert!(outcome.events.iter().any(|event| matches!(
                event,
                ClientEvent::World(WorldEvent::MerchantAnswer(Admitted {
                    event: MerchantAnswer::Refused { .. },
                    ..
                }))
            )));
        }
    }

    #[test]
    fn quarm_sale_uses_the_server_echo_and_open_rate_for_local_ledger_changes() {
        let setup =
            super::super::servers::Setup::new("Tester", eq_network_game::food::AutoEat::default());
        let mut merchant = super::super::servers::server_type(crate::client::ServerProtocol::Quarm)
            .inventory(&setup)
            .unwrap()
            .feature;
        let (_, mut world) = admitted_on_takp();
        world.coins.0.purse = Some(Coins::from_copper(100));
        let mut item = item(23);
        item.details.price = Some(100);
        world.inventory.0.apply(InventoryUpdate::Set(vec![item]));
        let mut opened = Message::Event(WorldEvent::Merchant(MerchantUpdate::Opened {
            merchant_id: 9,
            accepted: true,
            rate: 1.25,
        }));
        merchant.explain(&mut opened, &world);
        let sell = ClientCommand::Merchant(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(MerchantCommand::Sell {
                merchant_id: 9,
                own_id: 7,
                slot: 23,
                quantity: 1,
            }),
        );
        let wire = &super::super::wire::EqMac;
        let outcome = testing::run_on(wire, |out| merchant.handle(&sell, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent.len(), 1);
        assert!(world.inventory.items().contains_key(&InventorySlot(23)));
        assert_eq!(world.coins.purse, Some(Coins::from_copper(100)));
        let mut sold = Message::Event(WorldEvent::Merchant(MerchantUpdate::Sold {
            slot: 23,
            quantity: 1,
            price: 0,
        }));
        merchant.explain(&mut sold, &world);
        testing::run_on(wire, |out| merchant.observe(&sold, &mut world, out))
            .result
            .unwrap();
        assert_eq!(world.coins.purse, Some(Coins::from_copper(180)));
        assert!(!world.inventory.items().contains_key(&InventorySlot(23)));
        assert!(
            merchant.holds(&world, Instant::now()).is_empty(),
            "the trade hold must end"
        );
    }

    #[test]
    fn quarm_zero_quantity_sale_refuses_without_removing_or_invalidating_items() {
        let setup =
            super::super::servers::Setup::new("Tester", eq_network_game::food::AutoEat::default());
        let mut merchant = super::super::servers::server_type(crate::client::ServerProtocol::Quarm)
            .inventory(&setup)
            .unwrap()
            .feature;
        let (_, mut world) = admitted_on_takp();
        world.coins.0.purse = Some(Coins::from_copper(100));
        let mut offered = item(23);
        offered.details.price = Some(100);
        world.inventory.0.apply(InventoryUpdate::Set(vec![offered]));
        let mut opened = Message::Event(WorldEvent::Merchant(MerchantUpdate::Opened {
            merchant_id: 9,
            accepted: true,
            rate: 1.25,
        }));
        merchant.explain(&mut opened, &world);
        let before = world.inventory.items().clone();
        let sell = ClientCommand::Merchant(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(MerchantCommand::Sell {
                merchant_id: 9,
                own_id: 7,
                slot: 23,
                quantity: 1,
            }),
        );
        let wire = &super::super::wire::EqMac;
        let outcome = testing::run_on(wire, |out| merchant.handle(&sell, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent.len(), 1);
        assert_eq!(outcome.sent[0].opcode, 0x2740);
        let rejected = Message::Event(WorldEvent::Merchant(MerchantUpdate::Sold {
            slot: 30,
            quantity: 0,
            price: 0,
        }));
        let outcome = testing::run_on(wire, |out| merchant.observe(&rejected, &mut world, out));
        outcome.result.unwrap();
        assert!(outcome.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::MerchantAnswer(Admitted {
                event: MerchantAnswer::Refused { .. },
                ..
            }))
        )));
        assert_eq!(world.inventory.items(), &before);
        assert!(!world.inventory.stale());
        assert_eq!(world.coins.purse, Some(Coins::from_copper(100)));
        assert!(
            merchant.holds(&world, Instant::now()).is_empty(),
            "the trade hold must end"
        );
    }

    #[test]
    fn on_takp_a_merchant_is_told_at_its_charge_and_a_purchase_waits_for_coins_to_cover_it() {
        let eqmac = &super::super::wire::EqMac;
        let (mut belongings, mut world) = admitted_on_takp();
        let purse = |copper| Message::Event(WorldEvent::Coins(Coins::from_copper(copper)));
        testing::run(|out| belongings.observe(&purse(253), &mut world, out))
            .result
            .unwrap();
        // TAKP opens at its rate and lists 100 copper before it: told as 125.
        let mut opened = Message::Event(WorldEvent::Merchant(MerchantUpdate::Opened {
            merchant_id: 9,
            accepted: true,
            rate: 1.25,
        }));
        belongings.explain(&mut opened, &world);
        let listed = |slot| eq_network_game::merchant::MerchantItem {
            slot,
            price: 100,
            quantity: 0,
            item: item(3),
        };
        let list =
            |slots: &[u32]| Message::MerchantList(slots.iter().map(|slot| listed(*slot)).collect());
        let outcome = testing::run_on(eqmac, |out| {
            belongings.observe(&list(&[3, 4]), &mut world, out)
        });
        outcome.result.unwrap();
        assert!(matches!(
            &outcome.events[..],
            [
                ClientEvent::World(WorldEvent::Merchant(MerchantUpdate::Item(first))),
                ClientEvent::World(WorldEvent::Merchant(MerchantUpdate::Item(second))),
            ] if (first.slot, first.price, second.slot, second.price) == (3, 125, 4, 125)
        ));
        // A new whole list without place 4 says it is gone.
        let outcome = testing::run_on(eqmac, |out| {
            belongings.observe(&list(&[3]), &mut world, out)
        });
        outcome.result.unwrap();
        assert!(matches!(
            &outcome.events[..],
            [
                ClientEvent::World(WorldEvent::Merchant(MerchantUpdate::Removed { slot: 4 })),
                ClientEvent::World(WorldEvent::Merchant(MerchantUpdate::Item(item))),
            ] if item.slot == 3
        ));
        // Two may cost up to 254: refused before anything goes out.
        let buy = ClientCommand::Merchant(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(MerchantCommand::Buy {
                merchant_id: 9,
                own_id: 7,
                slot: 3,
                quantity: 2,
            }),
        );
        let outcome = testing::run_on(eqmac, |out| belongings.handle(&buy, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent, []);
        assert!(matches!(
            outcome.events[..],
            [
                ClientEvent::World(WorldEvent::MerchantAnswer(Admitted {
                    event: MerchantAnswer::Refused { .. },
                    ..
                })),
                ClientEvent::Diagnostic(_)
            ]
        ));
        // With a copper more it goes out, in TAKP's packet, and holds.
        testing::run(|out| belongings.observe(&purse(254), &mut world, out))
            .result
            .unwrap();
        let outcome = testing::run_on(eqmac, |out| belongings.handle(&buy, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent.len(), 1);
        assert_eq!(outcome.sent[0].opcode, 0x3540);
        assert!(belongings.trades.active());
        // TAKP refuses it with an echo of nothing bought: refused at once.
        let nothing = Message::Event(WorldEvent::Merchant(MerchantUpdate::Bought {
            slot: 0,
            quantity: 0,
            price: 0,
        }));
        let outcome = testing::run_on(eqmac, |out| belongings.observe(&nothing, &mut world, out));
        outcome.result.unwrap();
        assert!(matches!(
            outcome.events[..],
            [
                ClientEvent::World(WorldEvent::MerchantAnswer(Admitted {
                    event: MerchantAnswer::Refused { .. },
                    ..
                })),
                ClientEvent::Diagnostic(_)
            ]
        ));
        assert!(!belongings.trades.active());
        assert_eq!(world.coins.purse, Some(Coins::from_copper(254)));
    }

    #[test]
    fn on_takp_a_sale_adds_what_takp_added_though_its_echo_prices_nothing() {
        let (mut belongings, mut world) = admitted_on_takp();
        let purse = Message::Event(WorldEvent::Coins(Coins::default()));
        testing::run(|out| belongings.observe(&purse, &mut world, out))
            .result
            .unwrap();
        let mut opened = Message::Event(WorldEvent::Merchant(MerchantUpdate::Opened {
            merchant_id: 9,
            accepted: true,
            rate: 1.25,
        }));
        belongings.explain(&mut opened, &world);
        // Item 23, worth 100 copper: TAKP adds 100 / 1.25 + 0.5, cut, for one.
        let worth = |price| {
            let mut worth = item(23);
            worth.details.price = Some(price);
            Message::Event(WorldEvent::Inventory(InventoryUpdate::Set(vec![worth])))
        };
        testing::run(|out| belongings.observe(&worth(100), &mut world, out))
            .result
            .unwrap();
        let sell = ClientCommand::Merchant(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(MerchantCommand::Sell {
                merchant_id: 9,
                own_id: 7,
                slot: 23,
                quantity: 1,
            }),
        );
        let echo = |slot| {
            Message::Event(WorldEvent::Merchant(MerchantUpdate::Sold {
                slot,
                quantity: 1,
                price: 0,
            }))
        };
        // An echo answering no sale adds nothing.
        let mut stray = echo(23);
        belongings.explain(&mut stray, &world);
        assert!(matches!(
            stray,
            Message::Event(WorldEvent::Merchant(MerchantUpdate::Sold { price: 0, .. }))
        ));
        let eqmac = &super::super::wire::EqMac;
        testing::run_on(eqmac, |out| belongings.handle(&sell, &mut world, out))
            .result
            .unwrap();
        // Released unanswered, with a pricier item put in its place: the
        // late echo is priced from the item the sale offered.
        let later = Instant::now() + Duration::from_secs(3);
        testing::run(|out| belongings.tick(later, &mut world, out))
            .result
            .unwrap();
        testing::run(|out| belongings.observe(&worth(1000), &mut world, out))
            .result
            .unwrap();
        let mut sold = echo(23);
        belongings.explain(&mut sold, &world);
        assert!(matches!(
            sold,
            Message::Event(WorldEvent::Merchant(MerchantUpdate::Sold { price: 80, .. }))
        ));
        testing::run(|out| belongings.observe(&sold, &mut world, out))
            .result
            .unwrap();
        assert_eq!(world.coins.purse, None);
        // The old coin basis expired with the unanswered operation. Only
        // authoritative money news restores a known purse.
        let coins = Message::Event(WorldEvent::Coins(Coins::from_copper(80)));
        testing::run(|out| belongings.observe(&coins, &mut world, out))
            .result
            .unwrap();
        assert_eq!(world.coins.purse, Some(Coins::from_copper(80)));
    }

    #[test]
    fn a_list_with_no_window_open_is_dropped() {
        let (mut belongings, mut world) = admitted_on_takp();
        let list = Message::MerchantList(vec![eq_network_game::merchant::MerchantItem {
            slot: 0,
            price: 100,
            quantity: 0,
            item: item(3),
        }]);
        let outcome = testing::run(|out| belongings.observe(&list, &mut world, out));
        outcome.result.unwrap();
        assert!(matches!(outcome.events[..], [ClientEvent::Diagnostic(_)]));
    }

    #[test]
    fn a_sale_adds_its_price_to_the_purse_and_no_drop_is_never_offered() {
        let (mut belongings, mut world) = admitted();
        shopping_at(&mut belongings, &mut world);
        let sale = ClientCommand::Merchant(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(MerchantCommand::Sell {
                merchant_id: 9,
                own_id: 7,
                slot: 22,
                quantity: 1,
            }),
        );
        testing::run(|out| belongings.handle(&sale, &mut world, out))
            .result
            .unwrap();
        let sold = Message::Event(WorldEvent::Merchant(MerchantUpdate::Sold {
            slot: 22,
            quantity: 1,
            price: 1234,
        }));
        let outcome = testing::run(|out| belongings.observe(&sold, &mut world, out));
        outcome.result.unwrap();
        // A platinum, and 1 platinum 2 gold 3 silver 4 copper from the sale.
        assert_eq!(
            world.coins.purse,
            Some(Coins {
                platinum: 2,
                gold: 2,
                silver: 3,
                copper: 4
            })
        );
        assert!(outcome
            .events
            .iter()
            .any(|event| matches!(event, ClientEvent::World(WorldEvent::Coins(_)))));
        // A NO DROP item is refused before anything goes out.
        let mut bound = item(23);
        bound.details.flags.push("NO DROP".into());
        let snapshot = Message::Event(WorldEvent::Inventory(InventoryUpdate::Set(vec![bound])));
        testing::run(|out| belongings.observe(&snapshot, &mut world, out))
            .result
            .unwrap();
        let sell = ClientCommand::Merchant(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(MerchantCommand::Sell {
                merchant_id: 9,
                own_id: 7,
                slot: 23,
                quantity: 1,
            }),
        );
        let outcome = testing::run(|out| belongings.handle(&sell, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent, []);
        assert!(matches!(
            outcome.events[..],
            [
                ClientEvent::World(WorldEvent::MerchantAnswer(Admitted {
                    event: MerchantAnswer::Refused { .. },
                    ..
                })),
                ClientEvent::Diagnostic(_)
            ]
        ));
        assert!(!belongings.trades.active());
    }

    #[test]
    fn on_takp_items_move_one_at_a_time_beside_meals_and_merchants() {
        use eq_network_game::food::AutoEat;
        let (mut belongings, mut world) = admitted_on_takp();
        assert_eq!(
            belongings.capabilities(),
            [
                crate::world::Capability::Inventory,
                crate::world::Capability::ApplyingPoison,
                crate::world::Capability::Trading,
                crate::world::Capability::Meals
            ]
        );
        for command in [
            ClientCommand::Food(Stamp::now(5).on(FoodCommand::AutoEat {
                auto_eat: AutoEat::Anything,
            })),
            ClientCommand::Food(
                Stamp {
                    session_id: 5,
                    created: Instant::now(),
                }
                .on(FoodCommand::Consume {
                    slot: InventorySlot(22),
                }),
            ),
            ClientCommand::Merchant(
                Stamp {
                    session_id: 5,
                    created: Instant::now(),
                }
                .on(MerchantCommand::Sell {
                    merchant_id: 9,
                    own_id: 7,
                    slot: 22,
                    quantity: 1,
                }),
            ),
        ] {
            assert!(belongings.owns(&command), "{command:?}");
        }
        let request = |world: &World, from: i32, to: i32| {
            ClientCommand::Inventory(Stamp::now(5).on(InventoryCommand::Move(InventoryMove {
                sequence: None,
                revision: world.inventory.revision(),
                from: InventorySlot(from),
                to: InventorySlot(to),
                quantity: MoveQuantity::Whole,
            })))
        };
        let pick_up = request(&world, 23, 30);
        assert!(belongings.owns(&pick_up));
        let outcome = testing::run_on(&super::super::wire::EqMac, |out| {
            belongings.handle(&pick_up, &mut world, out)
        });
        outcome.result.unwrap();
        // In EQMac's numbers, where the cursor is 0.
        assert_eq!(
            outcome.sent,
            [eq_network_game::inventory::eqmac_move(
                InventorySlot(23),
                InventorySlot::CURSOR,
                MoveQuantity::Whole
            )
            .unwrap()]
        );
        // The next move goes out immediately, while the earlier one is uncertain.
        let put_down = request(&world, 30, 24);
        let held = Held::new(belongings.holds(&world, Instant::now()));
        assert_eq!(held.conflict(&put_down), None);
        let outcome = testing::run_on(&super::super::wire::EqMac, |out| {
            belongings.handle(&put_down, &mut world, out)
        });
        outcome.result.unwrap();
        assert_eq!(outcome.sent.len(), 1);
        assert_eq!(world.inventory.unresolved_predictions(), 2);
        let later = Instant::now() + REFUSAL_WINDOW;
        assert_eq!(
            Held::new(belongings.holds(&world, later)).conflict(&put_down),
            None
        );
    }

    #[test]
    fn quarm_meals_follow_its_policy_threshold_wire_and_report_barrier() {
        use eq_network_game::food::{eqmac_consume, Meal, Nourishment};
        let setup =
            super::super::servers::Setup::new("Tester", eq_network_game::food::AutoEat::default());
        let mut meals = super::super::servers::server_type(crate::client::ServerProtocol::Quarm)
            .inventory(&setup)
            .unwrap()
            .feature;
        let (_, mut world) = fed(6000, 6000);
        let report = |food| {
            Message::Event(WorldEvent::Nourishment(Nourishment {
                fatigue: Some(0),
                food,
                water: 6000,
            }))
        };
        let wire = &super::super::wire::EqMac;
        let outcome = testing::run_on(wire, |out| meals.observe(&report(3000), &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent, []);
        let outcome = testing::run_on(wire, |out| meals.observe(&report(2999), &mut world, out));
        outcome.result.unwrap();
        assert_eq!(
            outcome.sent,
            [eqmac_consume(InventorySlot(22), Meal::Food, false).unwrap()]
        );
        assert!(!world.inventory.items().contains_key(&InventorySlot(22)));
        let outcome = testing::run_on(wire, |out| meals.observe(&report(2999), &mut world, out));
        outcome.result.unwrap();
        assert!(
            outcome.sent.is_empty(),
            "a report while a bite is pending must not duplicate it"
        );
    }

    #[test]
    fn meals_withhold_stale_moved_food_and_merchant_inventory() {
        let (mut meals, mut world) = fed(1000, 6000);
        let mut projected: Vec<_> = world.inventory.items().values().cloned().collect();
        projected
            .iter_mut()
            .find(|item| item.slot == InventorySlot(22))
            .unwrap()
            .slot = InventorySlot(25);
        world
            .inventory
            .0
            .apply(InventoryUpdate::Prediction(projected));
        let mut owner = meals::Meals::new(eq_network_game::food::AutoEat::default(), 2999);
        let report = eq_network_game::food::Nourishment {
            fatigue: Some(0),
            food: 1000,
            water: 6000,
        };
        let outcome = testing::run(|out| owner.nourished(report, true, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent, []);
        let mut refused = None;
        testing::run(|out| {
            refused = owner.by_hand(InventorySlot(25), &mut world, out)?;
            Ok::<(), anyhow::Error>(())
        })
        .result
        .unwrap();
        assert!(refused.is_some());
        let (_, mut world) = fed(1000, 6000);
        let outcome = testing::run(|out| owner.nourished(report, false, &mut world, out));
        outcome.result.unwrap();
        assert!(
            outcome.sent.is_empty(),
            "automatic food cannot bypass a merchant hold"
        );
        world.inventory.0.apply(InventoryUpdate::Invalidated);
        let outcome = testing::run(|out| owner.nourished(report, true, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent, []);
        let command = ClientCommand::Food(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(FoodCommand::Consume {
                slot: InventorySlot(22),
            }),
        );
        let outcome = testing::run(|out| meals.handle(&command, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent, []);
        assert!(outcome
            .events
            .iter()
            .any(|event| matches!(event, ClientEvent::World(WorldEvent::FoodAnswer(_)))));
    }

    #[test]
    fn on_takp_the_session_eats_below_3000_in_takps_numbers() {
        use eq_network_game::food::{eqmac_consume, Meal, Nourishment};
        let (mut belongings, mut world) = admitted_on_takp();
        let report = |food| {
            Message::Event(WorldEvent::Nourishment(Nourishment {
                fatigue: None,
                food,
                water: 6000,
            }))
        };
        // TAKP's own client waits until below 3000.
        let outcome = testing::run_on(&super::super::wire::EqMac, |out| {
            belongings.observe(&report(3000), &mut world, out)
        });
        outcome.result.unwrap();
        assert!(outcome.sent.is_empty(), "sent {:?}", outcome.sent);
        let outcome = testing::run_on(&super::super::wire::EqMac, |out| {
            belongings.observe(&report(2999), &mut world, out)
        });
        outcome.result.unwrap();
        assert_eq!(
            outcome.sent,
            [eqmac_consume(InventorySlot(22), Meal::Food, false).unwrap()]
        );
    }

    #[test]
    fn a_move_is_predicted_when_sent_and_settles_when_the_server_lets_it_stand() {
        let (mut belongings, mut world) = admitted();
        let request =
            ClientCommand::Inventory(Stamp::now(5).on(InventoryCommand::Move(InventoryMove {
                sequence: None,
                revision: world.inventory.revision(),
                from: InventorySlot(22),
                to: InventorySlot(30),
                quantity: MoveQuantity::Whole,
            })));
        let outcome = testing::run(|out| belongings.handle(&request, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent.len(), 1);
        assert_eq!(outcome.sent[0].opcode, MOVE_OPCODE);
        assert!(matches!(
            outcome.events[..],
            [ClientEvent::World(WorldEvent::InventoryAnswer(Admitted {
                event: InventoryAnswer::Action {
                    update: Some(InventoryUpdate::Prediction(_)),
                    error: None,
                    ..
                },
                ..
            }))]
        ));
        assert!(world.inventory.predicted());
        let later = Instant::now() + REFUSAL_WINDOW;
        let outcome = testing::run(|out| belongings.tick(later, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(
            inventory_events(&outcome.events),
            [&InventoryUpdate::Settled]
        );
        assert!(!world.inventory.predicted());
    }

    #[test]
    fn a_bandolier_swaps_prediction_settles_as_an_ordinary_moves_does() {
        let (mut belongings, mut world) = admitted();
        let swap = ClientCommand::Bandolier(Stamp::now(5).on(BandolierCommand::Swap { set: 0 }));
        testing::run(|out| belongings.notice(&swap, &mut world, out))
            .result
            .unwrap();
        // The swap's own feature applies its moves after the notice.
        let mut moved = item(22);
        moved.slot = InventorySlot(13);
        world
            .inventory
            .0
            .apply(InventoryUpdate::Prediction(vec![moved]));
        let later = Instant::now() + REFUSAL_WINDOW;
        let outcome = testing::run(|out| belongings.tick(later, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(
            inventory_events(&outcome.events),
            [&InventoryUpdate::Settled]
        );
        assert!(!world.inventory.predicted());
    }

    #[test]
    fn a_sale_holds_the_inventory_until_the_merchant_echoes_it() {
        let (mut belongings, mut world) = admitted();
        shopping_at(&mut belongings, &mut world);
        let sell = ClientCommand::Merchant(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(MerchantCommand::Sell {
                merchant_id: 9,
                own_id: 7,
                slot: 22,
                quantity: 1,
            }),
        );
        let outcome = testing::run(|out| belongings.handle(&sell, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent.len(), 1);
        let held = Held::new(belongings.holds(&world, Instant::now()));
        assert_eq!(
            held.conflict(&sell),
            Some("Wait for the merchant to answer")
        );
        let cast = ClientCommand::Casting(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(CastCommand::Spell {
                gem: 0,
                spell_id: 202,
                target_id: 7,
            }),
        );
        assert_eq!(held.conflict(&cast), None);
        // The echo is the only notice that the item left.
        let echo = Message::Event(WorldEvent::Merchant(MerchantUpdate::Sold {
            slot: 22,
            quantity: 1,
            price: 40,
        }));
        let outcome = testing::run(|out| belongings.observe(&echo, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(inventory_events(&outcome.events).len(), 1);
        assert!(!world.inventory.items().contains_key(&InventorySlot(22)));
        assert!(
            belongings.holds(&world, Instant::now()).is_empty(),
            "a hold remains: {:?}",
            belongings.holds(&world, Instant::now())
        );
    }

    #[test]
    fn an_unanswered_trade_reports_unknown_and_releases_the_inventory() {
        let (mut belongings, mut world) = admitted();
        shopping_at(&mut belongings, &mut world);
        let buy = ClientCommand::Merchant(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(MerchantCommand::Buy {
                merchant_id: 9,
                own_id: 7,
                slot: 3,
                quantity: 1,
            }),
        );
        testing::run(|out| belongings.handle(&buy, &mut world, out))
            .result
            .unwrap();
        let later = Instant::now() + Duration::from_secs(3);
        let outcome = testing::run(|out| belongings.tick(later, &mut world, out));
        outcome.result.unwrap();
        assert!(matches!(
            outcome.events[..],
            [
                ClientEvent::World(WorldEvent::CoinAnswer(Admitted {
                    session_id: 5,
                    event: CoinAnswer::PurseUncertain
                })),
                ClientEvent::World(WorldEvent::MerchantAnswer(Admitted {
                    session_id: 5,
                    event: MerchantAnswer::Unanswered { .. }
                })),
                ClientEvent::Diagnostic(_)
            ]
        ));
        assert!(
            belongings.holds(&world, Instant::now()).is_empty(),
            "a hold remains: {:?}",
            belongings.holds(&world, Instant::now())
        );
    }

    #[test]
    fn a_late_sale_echo_never_removes_what_took_the_items_place() {
        let (mut belongings, mut world) = admitted();
        shopping_at(&mut belongings, &mut world);
        let sell = ClientCommand::Merchant(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(MerchantCommand::Sell {
                merchant_id: 9,
                own_id: 7,
                slot: 22,
                quantity: 1,
            }),
        );
        testing::run(|out| belongings.handle(&sell, &mut world, out))
            .result
            .unwrap();
        let later = Instant::now() + Duration::from_secs(3);
        testing::run(|out| belongings.tick(later, &mut world, out))
            .result
            .unwrap();
        assert_eq!(belongings.holds(&world, later), []);
        // Released, the slot takes another item before the echo comes.
        let mut replacement = item(22);
        replacement.details.id += 1;
        let arrived = Message::Event(WorldEvent::Inventory(InventoryUpdate::Set(vec![
            replacement.clone(),
        ])));
        testing::run(|out| belongings.observe(&arrived, &mut world, out))
            .result
            .unwrap();
        let echo = Message::Event(WorldEvent::Merchant(MerchantUpdate::Sold {
            slot: 22,
            quantity: 1,
            price: 40,
        }));
        let outcome = testing::run(|out| belongings.observe(&echo, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(
            inventory_events(&outcome.events),
            [&InventoryUpdate::Invalidated]
        );
        assert!(world.inventory.stale());
        assert_eq!(world.inventory.items()[&InventorySlot(22)], replacement);
    }

    #[test]
    fn handing_over_fills_only_an_open_windows_slots_and_its_closing_empties_them() {
        use super::super::exchange::{Exchange, Exchanging, Stage};
        use eq_network_game::exchange::{ExchangeUpdate, Partner};
        let (mut belongings, mut world) = admitted();
        let pick_up = |world: &World, from, to| {
            ClientCommand::Inventory(Stamp::now(5).on(InventoryCommand::Move(InventoryMove {
                sequence: None,
                revision: world.inventory.revision(),
                from: InventorySlot(from),
                to: InventorySlot(to),
                quantity: MoveQuantity::Whole,
            })))
        };
        testing::run(|out| belongings.handle(&pick_up(&world, 22, 30), &mut world, out))
            .result
            .unwrap();
        // No window, no trade slots.
        let outcome =
            testing::run(|out| belongings.handle(&pick_up(&world, 30, 3000), &mut world, out));
        assert!(
            outcome.sent.is_empty(),
            "no trade slots without a window, sent {:?}",
            outcome.sent
        );
        *world.exchange = Exchanging::from(Exchange {
            with: 42,
            partner: Partner::Npc,
            stage: Stage::Open,
        });
        let outcome =
            testing::run(|out| belongings.handle(&pick_up(&world, 30, 3000), &mut world, out));
        assert_eq!(outcome.sent.len(), 1);
        assert!(world.inventory.items().contains_key(&InventorySlot(3000)));
        // Closing the window empties the slots; the server sends the item back.
        let close = ClientCommand::Trade(Stamp::now(5).on(TradeCommand::Cancel));
        let outcome = testing::run(|out| {
            super::super::exchange::Exchanges::default().handle(&close, &mut world, out)
        });
        outcome.result.unwrap();
        assert_eq!(outcome.sent.len(), 1);
        assert_eq!(
            inventory_events(&outcome.events),
            [&InventoryUpdate::TradeEmptied]
        );
        assert!(world.inventory.items().is_empty());
        // So does the exchange going through.
        *world.inventory.write(&OWNER) = Carried::from({
            let mut inventory = Inventory::default();
            inventory.apply(InventoryUpdate::Snapshot(vec![item(3001)]));
            inventory
        });
        let finished = Message::Event(WorldEvent::Exchange(ExchangeUpdate::Finished));
        testing::run(|out| belongings.observe(&finished, &mut world, out))
            .result
            .unwrap();
        assert!(world.inventory.items().is_empty());
    }

    /// An admitted player whose purse holds five gold, and a move of two gold.
    fn with_gold() -> (
        Belongings,
        World,
        impl Fn(eq_network_game::money::CoinPlace, eq_network_game::money::CoinPlace) -> ClientCommand,
    ) {
        use eq_network_game::money::{Coin, CoinTransfer};
        let (mut belongings, mut world) = admitted();
        belongings
            .admit(
                &Message::Event(WorldEvent::CoinsElsewhere {
                    cursor: Coins::default(),
                    bank: Coins::default(),
                    given: Coins::default(),
                    offered: Coins::default(),
                }),
                &mut world,
            )
            .unwrap();
        let purse = Message::Event(WorldEvent::Coins(Coins {
            gold: 5,
            ..Coins::default()
        }));
        testing::run(|out| belongings.observe(&purse, &mut world, out))
            .result
            .unwrap();
        let move_coins = |from, to| {
            ClientCommand::Coins(
                Stamp {
                    session_id: 5,
                    created: Instant::now(),
                }
                .on(CoinCommand::Move {
                    transfer: CoinTransfer {
                        from,
                        to,
                        coin: Coin::Gold,
                        into: Coin::Gold,
                        amount: 2,
                    },
                }),
            )
        };
        (belongings, world, move_coins)
    }

    /// The reasons the host heard for refused coin moves.
    fn coins_refused(events: &[ClientEvent]) -> Vec<String> {
        events
            .iter()
            .filter_map(|event| match event {
                ClientEvent::World(WorldEvent::CoinAnswer(Admitted {
                    event: CoinAnswer::Refused { reason, .. },
                    ..
                })) => Some(reason.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn on_takp_coins_move_in_its_own_packet_and_the_bank_waits_for_a_banker() {
        use eq_network_game::{
            money::{Coin, CoinPlace, CoinTransfer, EQMAC_MOVE_OPCODE},
            world::SpawnKind,
        };
        let eqmac = &super::super::wire::EqMac;
        let (mut belongings, mut world) = admitted_on_takp();
        let purse = Message::Event(WorldEvent::Coins(Coins {
            gold: 12,
            ..Coins::default()
        }));
        let elsewhere = Message::Event(WorldEvent::CoinsElsewhere {
            cursor: Coins::default(),
            bank: Coins::default(),
            given: Coins::default(),
            offered: Coins::default(),
        });
        for news in [purse, elsewhere] {
            testing::run(|out| belongings.observe(&news, &mut world, out))
                .result
                .unwrap();
        }
        // 11 gold from the purse into platinum on the cursor: TAKP takes 10
        // and adds 1.
        let move_coins = |from, to| {
            ClientCommand::Coins(
                Stamp {
                    session_id: 5,
                    created: Instant::now(),
                }
                .on(CoinCommand::Move {
                    transfer: CoinTransfer {
                        from,
                        to,
                        coin: Coin::Gold,
                        into: Coin::Platinum,
                        amount: 11,
                    },
                }),
            )
        };
        let outcome = testing::run_on(eqmac, |out| {
            belongings.handle(
                &move_coins(CoinPlace::Purse, CoinPlace::Cursor),
                &mut world,
                out,
            )
        });
        outcome.result.unwrap();
        assert_eq!(outcome.sent.len(), 1);
        assert_eq!(outcome.sent[0].opcode, EQMAC_MOVE_OPCODE);
        assert_eq!(
            world.coins.purse,
            Some(Coins {
                gold: 2,
                ..Coins::default()
            })
        );
        assert_eq!(world.coins.cursor.platinum, 1);
        // Into the bank only beside a banker, which TAKP's spawns now name.
        let to_bank = ClientCommand::Coins(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(CoinCommand::Move {
                transfer: CoinTransfer {
                    from: CoinPlace::Cursor,
                    to: CoinPlace::Bank,
                    coin: Coin::Platinum,
                    into: Coin::Platinum,
                    amount: 1,
                },
            }),
        );
        assert!(belongings.owns(&to_bank));
        let outcome = testing::run_on(eqmac, |out| belongings.handle(&to_bank, &mut world, out));
        assert_eq!(outcome.sent, []);
        assert_eq!(
            coins_refused(&outcome.events),
            ["Stand near a banker to use the bank"]
        );
        let mut banker = testing::spawn(9, SpawnKind::Npc);
        banker.class = Some(40);
        world.spawns.insert(banker);
        let outcome = testing::run_on(eqmac, |out| belongings.handle(&to_bank, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent.len(), 1);
        assert_eq!(world.coins.bank.map(|bank| bank.platinum), Some(1));
    }

    #[test]
    fn a_coin_move_is_sent_kept_and_told_and_goes_nowhere_a_place_is_closed() {
        use eq_network_game::money::{CoinPlace, MOVE_OPCODE as COIN_OPCODE};
        let (mut belongings, mut world, move_coins) = with_gold();
        let outcome = testing::run(|out| {
            belongings.handle(
                &move_coins(CoinPlace::Purse, CoinPlace::Cursor),
                &mut world,
                out,
            )
        });
        assert_eq!(outcome.sent.len(), 1);
        assert_eq!(outcome.sent[0].opcode, COIN_OPCODE);
        // The host hears where the coins went: the purse, then the rest.
        assert!(matches!(
            outcome.events[..],
            [
                ClientEvent::World(WorldEvent::Coins(Coins { gold: 3, .. })),
                ClientEvent::World(WorldEvent::CoinsElsewhere {
                    cursor: Coins { gold: 2, .. },
                    ..
                })
            ]
        ));
        for (place, reason) in [
            (CoinPlace::Trade, "No trade window is open"),
            (CoinPlace::Bank, "Stand near a banker to use the bank"),
        ] {
            let outcome = testing::run(|out| {
                belongings.handle(&move_coins(CoinPlace::Cursor, place), &mut world, out)
            });
            assert!(
                outcome.sent.is_empty(),
                "nothing sent to {place:?}, sent {:?}",
                outcome.sent
            );
            assert_eq!(coins_refused(&outcome.events), [reason]);
        }
    }

    #[test]
    fn two_kinds_destroyed_back_to_back_are_both_sent_with_nothing_held() {
        // A host destroys a cursor holding two kinds as two commands in one
        // frame. Nothing paces or holds a destroy (actions.rs lists it with
        // the coin moves that hold nothing back), so the second goes as the
        // first did.
        use eq_network_game::money::{Coin, CoinDestroy, MOVE_OPCODE as COIN_OPCODE};
        let (mut belongings, mut world, _) = with_gold();
        belongings.allows.destroying_coins = true;
        world.coins.0.cursor = Coins {
            platinum: 3,
            gold: 2,
            ..Coins::default()
        };
        let destroy = |coin, amount| {
            ClientCommand::Coins(
                Stamp {
                    session_id: 5,
                    created: Instant::now(),
                }
                .on(CoinCommand::Destroy {
                    destroy: CoinDestroy { coin, amount },
                }),
            )
        };
        let outcome = testing::run(|out| {
            belongings.handle(&destroy(Coin::Platinum, 3), &mut world, out)?;
            belongings.handle(&destroy(Coin::Gold, 2), &mut world, out)
        });
        outcome.result.unwrap();
        assert_eq!(outcome.sent.len(), 2);
        assert!(outcome
            .sent
            .iter()
            .all(|packet| packet.opcode == COIN_OPCODE));
        assert_eq!(&outcome.sent[0].body[8..12], &3i32.to_le_bytes());
        assert_eq!(&outcome.sent[1].body[8..12], &2i32.to_le_bytes());
        assert_eq!(coins_refused(&outcome.events), [] as [String; 0]);
        assert!(world.coins.cursor.is_empty());
        assert_eq!(world.coins.purse.map(|purse| purse.gold), Some(5));
    }

    #[test]
    fn coins_on_the_cursor_are_destroyed_all_of_one_kind_and_only_where_offered() {
        use eq_network_game::money::{
            Coin, CoinDestroy, CoinPlace, EQMAC_MOVE_OPCODE, MOVE_OPCODE as COIN_OPCODE,
        };
        let (mut belongings, mut world, move_coins) = with_gold();
        let standard = belongings.allows;
        belongings.allows.destroying_coins = true;
        let destroy = |coin, amount| {
            ClientCommand::Coins(
                Stamp {
                    session_id: 5,
                    created: Instant::now(),
                }
                .on(CoinCommand::Destroy {
                    destroy: CoinDestroy { coin, amount },
                }),
            )
        };
        // Two gold onto the cursor.
        testing::run(|out| {
            belongings.handle(
                &move_coins(CoinPlace::Purse, CoinPlace::Cursor),
                &mut world,
                out,
            )
        })
        .result
        .unwrap();
        assert!(belongings.owns(&destroy(Coin::Gold, 2)));
        assert!(belongings
            .capabilities()
            .contains(&crate::world::Capability::DestroyingCoins));
        // Not all of the kind, more than it, or a kind not there: nothing sent.
        for (coin, amount) in [(Coin::Gold, 1), (Coin::Gold, 3), (Coin::Platinum, 1)] {
            let outcome =
                testing::run(|out| belongings.handle(&destroy(coin, amount), &mut world, out));
            assert_eq!(outcome.sent, [], "{coin:?} {amount}");
            assert_eq!(
                coins_refused(&outcome.events),
                ["Destroy the coins on the cursor, all of one kind"]
            );
        }
        assert_eq!(world.coins.cursor.gold, 2);
        let outcome =
            testing::run(|out| belongings.handle(&destroy(Coin::Gold, 2), &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent.len(), 1);
        assert_eq!(outcome.sent[0].opcode, COIN_OPCODE);
        assert_eq!(&outcome.sent[0].body[4..8], &(-1i32).to_le_bytes());
        assert!(world.coins.cursor.is_empty());
        assert_eq!(world.coins.purse.map(|purse| purse.gold), Some(3));
        // The purse is unchanged, so only the rest is told.
        assert!(matches!(
            outcome.events[..],
            [ClientEvent::World(WorldEvent::CoinsElsewhere { cursor, .. })] if cursor.is_empty()
        ));
        // TAKP's packet is its own opcode, the same five words.
        world.coins.0.cursor.gold = 2;
        let outcome = testing::run_on(&super::super::wire::EqMac, |out| {
            belongings.handle(&destroy(Coin::Gold, 2), &mut world, out)
        });
        outcome.result.unwrap();
        assert_eq!(outcome.sent[0].opcode, EQMAC_MOVE_OPCODE);
        // Standard allowances neither offer nor take it.
        belongings.allows = standard;
        assert!(!belongings.owns(&destroy(Coin::Gold, 2)));
        assert!(!belongings
            .capabilities()
            .contains(&crate::world::Capability::DestroyingCoins));
    }

    #[test]
    fn coins_go_into_an_open_window_and_never_past_what_a_place_holds() {
        use super::super::exchange::{Exchange, Exchanging, Stage};
        use eq_network_game::{exchange::Partner, money::CoinPlace};
        let (mut belongings, mut world, move_coins) = with_gold();
        *world.exchange = Exchanging::from(Exchange {
            with: 42,
            partner: Partner::Npc,
            stage: Stage::Open,
        });
        for (from, to) in [
            (CoinPlace::Purse, CoinPlace::Cursor),
            (CoinPlace::Cursor, CoinPlace::Trade),
        ] {
            let outcome =
                testing::run(|out| belongings.handle(&move_coins(from, to), &mut world, out));
            assert_eq!(outcome.sent.len(), 1, "{from:?} to {to:?}");
        }
        assert_eq!(world.coins.given.gold, 2);
        // Never more than a place holds: servers log that as a hack.
        let mut greedy = move_coins(CoinPlace::Purse, CoinPlace::Cursor);
        if let ClientCommand::Coins(Stamped {
            command: CoinCommand::Move { transfer, .. },
            ..
        }) = &mut greedy
        {
            transfer.amount = 4;
        }
        let outcome = testing::run(|out| belongings.handle(&greedy, &mut world, out));
        assert!(
            outcome.sent.is_empty(),
            "nothing sent past the purse, sent {:?}",
            outcome.sent
        );
        assert_eq!(
            coins_refused(&outcome.events),
            ["You do not have that many coins there"]
        );
        // The window going through takes the given coins.
        let finished = Message::Event(WorldEvent::Exchange(
            eq_network_game::exchange::ExchangeUpdate::Finished,
        ));
        testing::run(|out| belongings.observe(&finished, &mut world, out))
            .result
            .unwrap();
        assert_eq!(world.coins.given, Coins::default());
    }

    #[test]
    fn cancellation_retires_escrow_and_only_late_server_news_returns_it() {
        use super::super::exchange::{Exchange, Exchanges, Exchanging, Stage};
        use eq_network_game::{exchange::Partner, money::CoinPlace};
        let (mut belongings, mut world, move_coins) = with_gold();
        *world.exchange = Exchanging::from(Exchange {
            with: 50,
            partner: Partner::Player,
            stage: Stage::Open,
        });
        for (from, to) in [
            (CoinPlace::Purse, CoinPlace::Cursor),
            (CoinPlace::Cursor, CoinPlace::Trade),
        ] {
            let result =
                testing::run(|out| belongings.handle(&move_coins(from, to), &mut world, out));
            result.result.unwrap();
            assert_eq!(result.sent.len(), 1);
        }
        world
            .inventory
            .0
            .apply(InventoryUpdate::Set(vec![item(3000)]));
        let cancel = ClientCommand::Trade(Stamp::now(5).on(TradeCommand::Cancel));
        let result = testing::run(|out| Exchanges::default().handle(&cancel, &mut world, out));
        result.result.unwrap();
        assert_eq!(result.sent.len(), 1);
        assert!(world.exchange.is_none());
        assert_eq!(world.coins.given, Coins::default());
        assert_eq!(world.coins.purse, None);
        assert!(!world.inventory.items().contains_key(&InventorySlot(3000)));
        assert!(!world.inventory.items().contains_key(&InventorySlot::CURSOR));
        assert!(matches!(
            result.events.first(),
            Some(ClientEvent::World(WorldEvent::CoinAnswer(Admitted {
                event: CoinAnswer::PurseUncertain,
                ..
            })))
        ));

        let returned = Coins {
            gold: 5,
            ..Coins::default()
        };
        for event in [
            WorldEvent::Inventory(InventoryUpdate::Set(vec![item(30)])),
            WorldEvent::Coins(returned),
        ] {
            testing::run(|out| belongings.observe(&Message::Event(event), &mut world, out))
                .result
                .unwrap();
        }
        assert_eq!(world.coins.purse, Some(returned));
        assert!(world.inventory.items().contains_key(&InventorySlot::CURSOR));
        assert!(!world.inventory.items().contains_key(&InventorySlot(3000)));
    }

    #[test]
    fn another_players_coins_are_told_and_coins_put_in_stay_there() {
        use super::super::exchange::{Exchange, Exchanging, Stage};
        use eq_network_game::{
            exchange::{ExchangeUpdate, Partner},
            money::{Coin, CoinPlace},
        };
        let (mut belongings, mut world, move_coins) = with_gold();
        *world.exchange = Exchanging::from(Exchange {
            with: 50,
            partner: Partner::Player,
            stage: Stage::Open,
        });
        // The server reports each addition, which the ledger sums.
        let added = Message::Event(WorldEvent::Exchange(ExchangeUpdate::Coins {
            coin: Coin::Gold,
            amount: 3,
        }));
        for _ in 0..2 {
            testing::run(|out| belongings.observe(&added, &mut world, out))
                .result
                .unwrap();
        }
        let outcome = testing::run(|out| belongings.observe(&added, &mut world, out));
        assert!(matches!(
            outcome.events[..],
            [ClientEvent::World(WorldEvent::CoinsElsewhere {
                offered: Coins { gold: 9, .. },
                ..
            })]
        ));
        // `EQEmu` ignores a move out of the trade, so none is sent.
        for (from, to) in [
            (CoinPlace::Purse, CoinPlace::Cursor),
            (CoinPlace::Cursor, CoinPlace::Trade),
        ] {
            testing::run(|out| belongings.handle(&move_coins(from, to), &mut world, out))
                .result
                .unwrap();
        }
        let outcome = testing::run(|out| {
            belongings.handle(
                &move_coins(CoinPlace::Trade, CoinPlace::Cursor),
                &mut world,
                out,
            )
        });
        assert!(
            outcome.sent.is_empty(),
            "coins stay in the trade, sent {:?}",
            outcome.sent
        );
        assert_eq!(
            coins_refused(&outcome.events),
            ["Coins in a trade stay there until it closes"]
        );
        assert_eq!(world.coins.given.gold, 2);
    }

    #[test]
    fn loot_coins_and_purchases_move_the_purse_until_a_money_update_says_otherwise() {
        use eq_network_game::{loot::LootResponse, merchant::MerchantUpdate};
        let (mut belongings, mut world) = admitted();
        shopping_at(&mut belongings, &mut world);
        let news = |event| Message::Event(event);
        testing::run(|out| {
            belongings.observe(
                &news(WorldEvent::Coins(Coins {
                    platinum: 1,
                    ..Coins::default()
                })),
                &mut world,
                out,
            )
        })
        .result
        .unwrap();
        let looted = testing::run(|out| {
            belongings.observe(
                &news(WorldEvent::Loot(LootUpdate::Opened {
                    response: LootResponse::Normal,
                    coins: Coins {
                        silver: 3,
                        ..Coins::default()
                    },
                })),
                &mut world,
                out,
            )
        });
        assert!(matches!(
            looted.events[..],
            [ClientEvent::World(WorldEvent::Coins(Coins {
                platinum: 1,
                silver: 3,
                ..
            }))]
        ));
        let purchase = ClientCommand::Merchant(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(MerchantCommand::Buy {
                merchant_id: 9,
                own_id: 7,
                slot: 3,
                quantity: 1,
            }),
        );
        let sent = testing::run(|out| belongings.handle(&purchase, &mut world, out));
        sent.result.unwrap();
        assert_eq!(sent.sent.len(), 1);
        testing::run(|out| {
            belongings.observe(
                &news(WorldEvent::Merchant(MerchantUpdate::Bought {
                    slot: 3,
                    quantity: 1,
                    price: 25,
                })),
                &mut world,
                out,
            )
        })
        .result
        .unwrap();
        // The price came from the silver, the change back in copper.
        assert_eq!(
            world.coins.purse,
            Some(Coins {
                platinum: 1,
                copper: 5,
                ..Coins::default()
            })
        );
        // The server's word replaces the estimate, and the host hears it as it is.
        let update = testing::run(|out| {
            belongings.observe(&news(WorldEvent::Coins(Coins::default())), &mut world, out)
        });
        assert!(update.events.is_empty());
        assert_eq!(world.coins.purse, Some(Coins::default()));
    }

    #[test]
    fn coins_takp_adds_to_the_purse_are_told_as_the_purse_they_make() {
        let (mut belongings, mut world) = admitted();
        let purse = Message::Event(WorldEvent::Coins(Coins {
            gold: 2,
            ..Coins::default()
        }));
        testing::run(|out| belongings.observe(&purse, &mut world, out))
            .result
            .unwrap();
        let added = Message::PurseAdded(Coins {
            gold: 5,
            ..Coins::default()
        });
        let outcome = testing::run(|out| belongings.observe(&added, &mut world, out));
        outcome.result.unwrap();
        assert!(matches!(
            outcome.events[..],
            [ClientEvent::World(WorldEvent::Coins(Coins { gold: 7, .. }))]
        ));
    }

    #[test]
    fn a_rewards_coins_go_into_the_purse_and_are_told() {
        let (mut belongings, mut world) = admitted();
        let purse = Message::Event(WorldEvent::Coins(Coins {
            gold: 2,
            ..Coins::default()
        }));
        testing::run(|out| belongings.observe(&purse, &mut world, out))
            .result
            .unwrap();
        let reward = |coins| {
            Message::Event(WorldEvent::Reward(eq_network_game::rewards::Reward {
                giver_id: Some(581),
                coins,
                experience: 100,
                items: vec![13_005],
            }))
        };
        let given = reward(Coins {
            gold: 5,
            copper: 3,
            ..Coins::default()
        });
        let outcome = testing::run(|out| belongings.observe(&given, &mut world, out));
        outcome.result.unwrap();
        assert!(matches!(
            outcome.events[..],
            [ClientEvent::World(WorldEvent::Coins(Coins {
                gold: 7,
                copper: 3,
                ..
            }))]
        ));
        // A reward with no coins leaves the purse alone.
        let outcome =
            testing::run(|out| belongings.observe(&reward(Coins::default()), &mut world, out));
        outcome.result.unwrap();
        assert!(outcome.events.is_empty());
        assert_eq!(world.coins.purse.unwrap().gold, 7);
    }

    #[test]
    fn a_begs_or_a_picks_coins_go_into_the_purse_and_are_told() {
        use eq_network_game::{
            abilities::{Ability, AskAnswer, AskOutcome},
            money::Coin,
        };
        let (mut belongings, mut world) = admitted();
        let purse = Message::Event(WorldEvent::Coins(Coins {
            silver: 2,
            ..Coins::default()
        }));
        testing::run(|out| belongings.observe(&purse, &mut world, out))
            .result
            .unwrap();
        let answered = |ability, outcome| {
            Message::Event(WorldEvent::AskAnswered(AskAnswer { ability, outcome }))
        };
        let begged = answered(
            Ability::Begging,
            AskOutcome::Coins {
                coin: Coin::Silver,
                amount: 4,
            },
        );
        let outcome = testing::run(|out| belongings.observe(&begged, &mut world, out));
        outcome.result.unwrap();
        assert!(matches!(
            outcome.events[..],
            [ClientEvent::World(WorldEvent::Coins(Coins {
                silver: 6,
                ..
            }))]
        ));
        // A failure or an item leaves the purse alone.
        for nothing in [
            answered(Ability::PickPockets, AskOutcome::Failed),
            answered(Ability::PickPockets, AskOutcome::Item("Bone Chips".into())),
        ] {
            let outcome = testing::run(|out| belongings.observe(&nothing, &mut world, out));
            outcome.result.unwrap();
            assert!(outcome.events.is_empty());
        }
        assert_eq!(world.coins.purse.unwrap().silver, 6);
    }

    #[test]
    fn an_unreadable_item_update_leaves_the_inventory_untrusted() {
        let (mut belongings, mut world) = admitted();
        let unreadable = Message::Unreadable {
            part: Part::Inventory,
            error: "truncated".into(),
        };
        let outcome = testing::run(|out| belongings.observe(&unreadable, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(
            inventory_events(&outcome.events),
            [&InventoryUpdate::Invalidated]
        );
        assert!(world.inventory.stale());
    }

    /// A grouped player on TAKP or Quarm with `purse`, splitting `asked`;
    /// what the split sent.
    fn eqmac_split(
        purse: Coins,
        asked: Coins,
    ) -> (
        Belongings,
        World,
        Vec<eq_network_game::command::EncodedCommand>,
    ) {
        let (mut belongings, mut world, _) = with_gold();
        belongings.allows.splitting = true;
        belongings.sharing = sharing::Sharing::eqmac();
        *world.grouped = true;
        world.coins.0.purse = Some(purse);
        let command = ClientCommand::Coins(Stamp::now(5).on(CoinCommand::Split { coins: asked }));
        let outcome = testing::run_on(&super::super::wire::EqMac, |out| {
            belongings.handle(&command, &mut world, out)
        });
        outcome.result.unwrap();
        (belongings, world, outcome.sent)
    }

    /// Hears what TAKP or Quarm sends back, in order.
    fn eqmac_answers(
        belongings: &mut Belongings,
        world: &mut World,
        messages: &[Message],
    ) -> Vec<ClientEvent> {
        let mut events = Vec::new();
        for message in messages {
            let outcome = testing::run_on(&super::super::wire::EqMac, |out| {
                belongings.observe(message, world, out)
            });
            outcome.result.unwrap();
            events.extend(outcome.events);
        }
        events
    }

    /// The four additions, platinum to copper, each of its own kind.
    fn additions(platinum: u32, gold: u32, silver: u32, copper: u32) -> Vec<Message> {
        [
            Coins {
                platinum,
                ..Coins::default()
            },
            Coins {
                gold,
                ..Coins::default()
            },
            Coins {
                silver,
                ..Coins::default()
            },
            Coins {
                copper,
                ..Coins::default()
            },
        ]
        .into_iter()
        .map(Message::PurseAdded)
        .collect()
    }

    const fn coins(platinum: u32, gold: u32, silver: u32, copper: u32) -> Coins {
        Coins {
            platinum,
            gold,
            silver,
            copper,
        }
    }

    #[test]
    fn an_eqmac_split_goes_on_the_mac_opcode() {
        let (_, world, sent) = eqmac_split(coins(1, 2, 3, 4), coins(1, 0, 0, 4));
        assert_eq!(
            sent,
            [eq_network_game::split::eqmac_split(coins(1, 0, 0, 4)).unwrap()]
        );
        // The program takes the coins first.
        assert_eq!(world.coins.purse, Some(coins(0, 2, 3, 0)));
    }

    #[test]
    fn an_eqmac_split_that_made_change_ends_at_the_servers_take_plus_the_share() {
        // 1 platinum from 500 copper and 2 platinum: the server takes the
        // copper and 500 more, keeping 1 platinum and 5 gold, then pays the
        // splitter's share of 1 platinum (2 in the group, the remainder).
        let (mut belongings, mut world, _) = eqmac_split(coins(2, 0, 0, 500), coins(1, 0, 0, 0));
        let answers = additions(1, 0, 0, 0);
        eqmac_answers(&mut belongings, &mut world, &answers[..3]);
        // Not settled until all four are in.
        assert_eq!(world.coins.purse, Some(coins(2, 0, 0, 500)));
        let events = eqmac_answers(&mut belongings, &mut world, &answers[3..]);
        assert_eq!(world.coins.purse, Some(coins(2, 5, 0, 0)));
        assert!(events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::Coins(told)) if *told == coins(2, 5, 0, 0)
        )));
        // Settled: the wait ends without making the purse unknown.
        belongings.sharing.backdate(sharing::SPLIT_ANSWER);
        testing::run(|out| belongings.tick(Instant::now(), &mut world, out))
            .result
            .unwrap();
        assert_eq!(world.coins.purse, Some(coins(2, 5, 0, 0)));
    }

    #[test]
    fn zero_additions_count_and_the_ones_after_them_still_apply() {
        // 6 copper from 10: taken from copper alone, then a share of 3.
        let (mut belongings, mut world, _) = eqmac_split(coins(0, 0, 0, 10), coins(0, 0, 0, 6));
        assert_eq!(world.coins.purse, Some(coins(0, 0, 0, 4)));
        eqmac_answers(&mut belongings, &mut world, &additions(0, 0, 0, 3));
        assert_eq!(world.coins.purse, Some(coins(0, 0, 0, 7)));
        // The split is settled, so a later addition is the purse's alone.
        eqmac_answers(&mut belongings, &mut world, &additions(0, 0, 0, 1)[3..]);
        assert_eq!(world.coins.purse, Some(coins(0, 0, 0, 8)));
    }

    #[test]
    fn a_refused_eqmac_split_is_known_only_when_each_kind_comes_back_as_asked() {
        let before = coins(2, 0, 0, 500);
        let asked = coins(1, 0, 0, 0);
        let mut answers = vec![Message::SplitRefused];
        answers.extend(additions(1, 0, 0, 0));
        let (mut belongings, mut world, _) = eqmac_split(before, asked);
        eqmac_answers(&mut belongings, &mut world, &answers);
        assert_eq!(world.coins.purse, Some(before));
        // The server held less platinum than we asked of it, so it gave
        // back what it held: our purse was wrong, and now is unknown.
        let mut short = vec![Message::SplitRefused];
        short.extend(additions(0, 0, 0, 0));
        let (mut belongings, mut world, _) = eqmac_split(before, asked);
        let events = eqmac_answers(&mut belongings, &mut world, &short);
        assert_eq!(world.coins.purse, None);
        assert!(events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::CoinAnswer(Admitted {
                event: CoinAnswer::PurseUncertain,
                ..
            }))
        )));
    }

    #[test]
    fn a_second_eqmac_split_waits_for_the_first_ones_answer() {
        let (mut belongings, mut world, sent) = eqmac_split(coins(0, 0, 0, 10), coins(0, 0, 0, 6));
        assert_eq!(sent.len(), 1);
        let again = ClientCommand::Coins(Stamp::now(5).on(CoinCommand::Split {
            coins: coins(0, 0, 0, 1),
        }));
        let outcome = testing::run_on(&super::super::wire::EqMac, |out| {
            belongings.handle(&again, &mut world, out)
        });
        outcome.result.unwrap();
        assert_eq!(outcome.sent, []);
        assert_eq!(
            coins_refused(&outcome.events),
            ["Wait for the last split's answer."]
        );
        assert_eq!(world.coins.purse, Some(coins(0, 0, 0, 4)));
        // Once answered, the next goes.
        eqmac_answers(&mut belongings, &mut world, &additions(0, 0, 0, 3));
        let outcome = testing::run_on(&super::super::wire::EqMac, |out| {
            belongings.handle(&again, &mut world, out)
        });
        outcome.result.unwrap();
        assert_eq!(outcome.sent.len(), 1);
    }

    #[test]
    fn coins_moved_while_an_eqmac_split_waits_leave_the_purse_unknown() {
        let (mut belongings, mut world, _) = eqmac_split(coins(2, 0, 0, 500), coins(1, 0, 0, 0));
        // A coin move to the cursor while the split waits.
        let purse = world.coins.0.purse.as_mut().unwrap();
        purse.copper -= 100;
        let events = eqmac_answers(&mut belongings, &mut world, &additions(1, 0, 0, 0));
        assert_eq!(world.coins.purse, None);
        assert!(events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::CoinAnswer(Admitted {
                event: CoinAnswer::PurseUncertain,
                ..
            }))
        )));
    }

    #[test]
    fn titanium_sharing_ignores_the_mac_answers() {
        let (mut belongings, mut world, _) = with_gold();
        belongings.allows.splitting = true;
        *world.grouped = true;
        let split = ClientCommand::Coins(Stamp::now(5).on(CoinCommand::Split {
            coins: Coins {
                gold: 1,
                ..Coins::default()
            },
        }));
        testing::run(|out| belongings.handle(&split, &mut world, out))
            .result
            .unwrap();
        let before = world.coins.purse;
        let mut answers = vec![Message::SplitRefused];
        answers.extend(additions(0, 0, 0, 0));
        eqmac_answers(&mut belongings, &mut world, &answers);
        assert_eq!(world.coins.purse, before);
    }

    #[test]
    fn an_eqmac_split_with_fewer_than_four_additions_leaves_the_purse_unknown() {
        // Quarm pays a self-found splitter nothing.
        let (mut belongings, mut world, _) = eqmac_split(coins(0, 0, 0, 10), coins(0, 0, 0, 6));
        eqmac_answers(&mut belongings, &mut world, &additions(0, 0, 0, 0)[..2]);
        belongings.sharing.backdate(sharing::SPLIT_ANSWER);
        testing::run(|out| belongings.tick(Instant::now(), &mut world, out))
            .result
            .unwrap();
        assert_eq!(world.coins.purse, None);
    }

    #[test]
    fn a_split_leaves_the_purse_at_once_until_the_money_update_or_the_wait_ends() {
        let (mut belongings, mut world, _) = with_gold();
        belongings.allows.splitting = true;
        assert!(belongings
            .capabilities()
            .contains(&crate::world::Capability::Splitting));
        let split = |gold| {
            ClientCommand::Coins(Stamp::now(5).on(CoinCommand::Split {
                coins: Coins {
                    gold,
                    ..Coins::default()
                },
            }))
        };
        let outcome = testing::run(|out| belongings.handle(&split(1), &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent, []);
        assert_eq!(coins_refused(&outcome.events), ["You are not in a group."]);
        *world.grouped = true;
        let outcome = testing::run(|out| belongings.handle(&split(6), &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent, []);
        assert_eq!(
            coins_refused(&outcome.events),
            ["You do not have that many coins."]
        );
        assert!(outcome.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::CoinAnswer(Admitted {
                event: CoinAnswer::Refused {
                    string_id: Some(0x302d),
                    ..
                },
                ..
            }))
        )));
        let outcome = testing::run(|out| belongings.handle(&split(0), &mut world, out));
        assert_eq!(coins_refused(&outcome.events), ["Name the coins to split."]);
        let outcome = testing::run(|out| belongings.handle(&split(2), &mut world, out));
        outcome.result.unwrap();
        assert_eq!(
            outcome.sent,
            [eq_network_game::split::titanium_split(Coins {
                gold: 2,
                ..Coins::default()
            })
            .unwrap()]
        );
        assert_eq!(world.coins.purse.map(|purse| purse.gold), Some(3));
        assert!(outcome.events.iter().any(
            |event| matches!(event, ClientEvent::World(WorldEvent::Coins(coins)) if coins.gold == 3)
        ));
        // The share comes back as a money update, which settles the split.
        let share = Message::Event(WorldEvent::Coins(Coins {
            gold: 4,
            ..Coins::default()
        }));
        let mut heard = Message::Event(WorldEvent::Coins(Coins {
            gold: 4,
            ..Coins::default()
        }));
        belongings.explain(&mut heard, &world);
        testing::run(|out| belongings.observe(&share, &mut world, out))
            .result
            .unwrap();
        belongings.sharing.backdate(sharing::SPLIT_ANSWER);
        let outcome = testing::run(|out| belongings.tick(Instant::now(), &mut world, out));
        outcome.result.unwrap();
        assert_eq!(world.coins.purse.map(|purse| purse.gold), Some(4));
        // A refused split sends no update, so the purse becomes unknown.
        testing::run(|out| belongings.handle(&split(1), &mut world, out))
            .result
            .unwrap();
        belongings.sharing.backdate(sharing::SPLIT_ANSWER);
        let outcome = testing::run(|out| belongings.tick(Instant::now(), &mut world, out));
        outcome.result.unwrap();
        assert_eq!(world.coins.purse, None);
        assert!(outcome.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::CoinAnswer(Admitted {
                event: CoinAnswer::PurseUncertain,
                ..
            }))
        )));
        let auto = ClientCommand::Coins(Stamp::now(5).on(CoinCommand::SetAutoSplit { on: true }));
        assert!(belongings.owns(&auto));
        let outcome = testing::run(|out| belongings.handle(&auto, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(
            outcome.sent,
            [eq_network_game::split::titanium_auto_split(7, true).unwrap()]
        );
        assert!(outcome.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::CoinAnswer(Admitted {
                event: CoinAnswer::AutoSplitSet { on: true, .. },
                ..
            }))
        )));
    }

    #[test]
    fn the_profiles_automatic_splitting_reaches_the_host_at_admission() {
        let mut belongings = Belongings::new(eq_network_game::food::AutoEat::default());
        let mut world = World::new(5);
        // It comes with the profile, before the admission publishes news.
        belongings
            .admit(&Message::Event(WorldEvent::AutoSplit(true)), &mut world)
            .unwrap();
        *world.own_spawn = Some(7);
        world.player.admit(testing::player(7));
        let outcome = testing::run(|out| belongings.admitted(&mut world, out));
        outcome.result.unwrap();
        assert!(outcome
            .events
            .iter()
            .any(|event| matches!(event, ClientEvent::World(WorldEvent::AutoSplit(true)))));
        // Only once: the next admission without a profile word says nothing.
        let again = testing::run(|out| belongings.admitted(&mut world, out));
        assert!(!again
            .events
            .iter()
            .any(|event| matches!(event, ClientEvent::World(WorldEvent::AutoSplit(_)))));
    }

    #[test]
    fn a_banker_change_holds_coin_moves_and_its_answer_sets_purse_and_bank() {
        use eq_network_game::{banker::Changed, money::CoinPlace};
        let (mut belongings, mut world, move_coins) = with_gold();
        belongings.allows.banker_change = true;
        assert!(belongings
            .capabilities()
            .contains(&crate::world::Capability::BankerChange));
        let change = ClientCommand::Coins(Stamp::now(5).on(CoinCommand::Change));
        assert!(belongings.owns(&change));
        let outcome = testing::run(|out| belongings.handle(&change, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent, []);
        assert_eq!(
            coins_refused(&outcome.events),
            ["Stand near a banker to use the bank"]
        );
        let mut banker = testing::spawn(9, SpawnKind::Npc);
        banker.class = Some(40);
        world.spawns.insert(banker);
        let outcome = testing::run(|out| belongings.handle(&change, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent, [eq_network_game::banker::titanium_request()]);
        // Coins wait for the banker, and so does a second change.
        let outcome = testing::run(|out| {
            belongings.handle(
                &move_coins(CoinPlace::Purse, CoinPlace::Cursor),
                &mut world,
                out,
            )
        });
        outcome.result.unwrap();
        assert_eq!(outcome.sent, []);
        assert_eq!(
            coins_refused(&outcome.events),
            ["Wait for the banker's change."]
        );
        let outcome = testing::run(|out| belongings.handle(&change, &mut world, out));
        assert_eq!(outcome.sent, []);
        let changed = Changed {
            purse: Coins {
                platinum: 1,
                ..Coins::default()
            },
            bank: Coins {
                gold: 2,
                ..Coins::default()
            },
        };
        let answer = Message::Event(WorldEvent::CoinsChanged(changed));
        belongings.explain(
            &mut Message::Event(WorldEvent::CoinsChanged(changed)),
            &world,
        );
        let outcome = testing::run(|out| belongings.observe(&answer, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(world.coins.purse, Some(changed.purse));
        assert_eq!(world.coins.bank, Some(changed.bank));
        assert!(outcome
            .events
            .iter()
            .any(|event| matches!(event, ClientEvent::World(WorldEvent::Coins(coins)) if *coins == changed.purse)));
        assert!(!belongings.sharing.changing());
        // Silence past the wait is a refusal, and the coins stay as they were.
        testing::run(|out| belongings.handle(&change, &mut world, out))
            .result
            .unwrap();
        belongings.sharing.backdate(sharing::CHANGE_ANSWER);
        let outcome = testing::run(|out| belongings.tick(Instant::now(), &mut world, out));
        outcome.result.unwrap();
        assert_eq!(
            coins_refused(&outcome.events),
            ["The banker did not change your coins."]
        );
        assert_eq!(world.coins.purse, Some(changed.purse));
        assert!(!belongings.sharing.changing());
    }

    #[test]
    fn a_mac_practice_takes_coins_as_the_server_does_or_leaves_the_purse_unknown() {
        let (_, mut world) = admitted();
        // 799 copper from 1 platinum, 2 gold and 5 copper: copper first, then
        // silver (none), then gold, whose rest comes back as change.
        world.coins.0.purse = Some(Coins {
            platinum: 1,
            gold: 2,
            copper: 5,
            ..Coins::default()
        });
        let paid = testing::run(|out| eqmac_practice_paid(799, &mut world, out));
        paid.result.unwrap();
        assert_eq!(
            world.coins.0.purse,
            eq_network_game::split::eqmac_take(
                Coins {
                    platinum: 1,
                    gold: 2,
                    copper: 5,
                    ..Coins::default()
                },
                799
            )
        );
        assert!(matches!(
            paid.events[..],
            [ClientEvent::World(WorldEvent::Coins(_))]
        ));
        let short = testing::run(|out| eqmac_practice_paid(100_000, &mut world, out));
        short.result.unwrap();
        assert_eq!(world.coins.0.purse, None);
        assert!(matches!(
            short.events[..],
            [ClientEvent::World(WorldEvent::CoinAnswer(Admitted {
                event: CoinAnswer::PurseUncertain,
                ..
            }))]
        ));
    }
}
