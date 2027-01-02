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
    feature::{Feature, Handled, NotDone, Out, Refused, World},
    ClientCommand, ClientEvent,
};
use anyhow::Result;
use eq_network_game::food::FoodAnswer;
use eq_network_game::food::FoodCommand;
use eq_network_game::inventory::InventoryAnswer;
use eq_network_game::inventory::InventoryCommand;
use eq_network_game::merchant::MerchantCommand;
use eq_network_game::money::CoinAnswer;
use eq_network_game::poisons::PoisonCommand;
use eq_network_game::poisons::PoisoningAnswer;
use eq_network_game::server_rules::ServerRules;
use eq_network_game::stamp::Stamped;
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
    objects::ObjectUpdate,
    request::Request,
    training::TrainingUpdate,
    world::Coins,
    world::{Position, SpawnKind, WorldEvent},
    zoning,
};
use eq_network_game::{merchant::MerchantAnswer, stamp::Admitted};
use eq_network_game::{money::CoinCommand, stamp::Stamp};
use merchant::{MerchantTrades, OpenMerchant, Refusal};
use std::{
    num::NonZeroU32,
    time::{Duration, Instant},
};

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
pub(super) struct Ledger {
    wallet: Wallet,
    /// What the purse holds unless a trade the merchant never answered was
    /// made. The wallet's own purse is not known meanwhile.
    set_aside: Option<Coins>,
}

impl std::ops::Deref for Ledger {
    type Target = Wallet;

    fn deref(&self) -> &Wallet {
        &self.wallet
    }
}

impl Ledger {
    /// Holds the purse back until it is known whether a trade was made.
    /// True when it was known.
    fn set_purse_aside(&mut self) -> bool {
        let Some(purse) = self.wallet.purse.take() else {
            return false;
        };
        self.set_aside = Some(purse);
        true
    }

    /// The purse set aside is known again. True when one was.
    fn return_purse(&mut self) -> bool {
        let Some(purse) = self.set_aside.take() else {
            return false;
        };
        self.wallet.purse = Some(purse);
        true
    }

    /// Leaves the purse unknown until the server says what it holds. True
    /// when it was known.
    fn forget_purse(&mut self) -> bool {
        self.set_aside = None;
        self.wallet.purse.take().is_some()
    }

    /// Follows what a message says about the coins, in a purse set aside
    /// too, as [`coins_news`] does.
    fn follow(&mut self, message: &Message) -> Option<bool> {
        let hidden = self.return_purse();
        let news = coins_news(message, &mut self.wallet);
        if hidden && !states_purse(message) {
            self.set_purse_aside();
        }
        news
    }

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
        Self {
            wallet,
            set_aside: None,
        }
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
    if world.coins.write(&OWNER).forget_purse() {
        tell_purse_uncertain(world, out)?;
    }
    Ok(())
}

fn tell_purse_uncertain(world: &World, out: &mut Out<'_, '_>) -> Result<()> {
    out.log
        .send(ClientEvent::World(WorldEvent::CoinAnswer(Admitted {
            session_id: world.session_id(),
            event: CoinAnswer::PurseUncertain,
        })))
}

/// A practice's cost TAKP or Quarm took without a word (6.597).
fn eqmac_practice_cost(rules: MoveRules, message: &Message) -> Option<u64> {
    match message {
        Message::Event(WorldEvent::Training(TrainingUpdate::Trained { cost, .. }))
            if *cost > 0 && rules.practice_paid_silently() =>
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
    let Some(purse) = world.coins.purse else {
        return purse_uncertain(world, out);
    };
    match eq_network_game::split::eqmac_take(purse, cost) {
        Some(kept) => {
            world.coins.write(&OWNER).wallet.purse = Some(kept);
            tell_coins(world, true, out)
        }
        None => purse_uncertain(world, out),
    }
}

/// A closed or silent merchant window does not establish a transaction
/// result. The purse is held back while the trade may yet turn out made.
fn merchant_unanswered(world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
    if world.coins.write(&OWNER).set_purse_aside() {
        tell_purse_uncertain(world, out)?;
    }
    let reason = "The merchant has not answered. The outcome is unknown. Wait a moment before trying that trade again.";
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

/// Whether the server says in full what the purse holds.
const fn states_purse(message: &Message) -> bool {
    matches!(
        message,
        Message::Event(WorldEvent::Coins(_) | WorldEvent::CoinsChanged(_))
    )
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
pub(super) const REFUSAL_WINDOW: Duration = Duration::from_secs(2);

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
        // Another feature's prediction (a bandolier swap's) starts the wait
        // when it is first seen, and never prolongs the player's own moves'.
        if self.since.is_none() && inventory.unresolved_predictions() > 0 {
            self.sent(now);
        }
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
            "the bandage hold ended with the stock known".into()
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
        InventoryUpdate::GroundDropLanded(landed) => format!(
            "a dropped item landed on the ground, {} items with what it held",
            landed.len()
        ),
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
        InventoryUpdate::Unknown(slot) => {
            format!("an unreadable amount used from slot {}", slot.0)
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

/// Applies what the server used up or changed, and tells of a slot that left
/// unreadable: the update alone does not show it. Before admission nothing is
/// told ([`Belongings::admit`]); the snapshot the admission reports then holds
/// the unreadable item with its reason.
fn apply(update: &InventoryUpdate, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
    let spent = match update {
        InventoryUpdate::Used(slot)
        | InventoryUpdate::Deduct { slot, .. }
        | InventoryUpdate::Consume { slot, .. } => Some(*slot),
        _ => None,
    }
    .filter(|slot| world.inventory.usable(*slot).is_ok());
    world.inventory.write(&OWNER).0.apply(update.clone());
    if let Some(slot) = spent.filter(|slot| world.inventory.usable(*slot).is_err()) {
        out.log.diagnostic(format!(
            "Slot {} is unreadable: the server used up something this session does not have there",
            slot.0
        ))?;
    }
    Ok(())
}

/// Changes the inventory and tells the host.
pub(super) fn change(
    update: InventoryUpdate,
    world: &mut World,
    out: &mut Out<'_, '_>,
) -> Result<()> {
    apply(&update, world, out)?;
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
    let given = std::mem::take(&mut world.coins.write(&OWNER).wallet.given);
    let offered = std::mem::take(&mut world.coins.write(&OWNER).wallet.offered);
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
    /// Applying a poison from the pack to a weapon.
    pub(super) poisoning: bool,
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
        poisoning: true,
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

/// A cursor drop sent and not yet seen to land. It lives only while the
/// inventory still counts something of it ([`Dropped::weighs`]).
struct Dropped {
    item: InventoryItem,
    /// The item and what it held, by item id and serial.
    instances: Vec<(u32, NonZeroU32)>,
    /// Where the player stood.
    at: Position,
}

impl Dropped {
    /// Whether a landing has anything left to release: a fresh inventory, a
    /// new admission and the item coming back all end that.
    fn weighs(&self, inventory: &Inventory) -> bool {
        self.instances
            .iter()
            .any(|&(id, serial)| inventory.drop_weighs(id, serial))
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
    /// Moves that a record may still be older than, where records and not
    /// silence settle them.
    in_flight: resync::InFlight,
    /// What records are still to repeat of the bags put down.
    repeats: resync::Repeats,
    /// Drops not yet seen to land, oldest first.
    drops: Vec<Dropped>,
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
            eq_network_game::server_rules::Server::EqEmu.rules(),
            Quotes::WithRate,
            Allowances::STANDARD,
            auto_eat,
        )
        .unwrap()
    }

    /// Belongings whose items the player moves under a server's `rules`, or
    /// none where it has none for them, with what else it `allows`, and merchant packets priced as
    /// `quotes` says. Without meals the session never eats; with them it
    /// eats and drinks when the server's own client would, by the rules'
    /// threshold.
    pub(super) fn under(
        rules: &ServerRules,
        quotes: Quotes,
        allows: Allowances,
        auto_eat: eq_network_game::food::AutoEat,
    ) -> Option<Self> {
        let sharing = sharing::Sharing::new(rules.coin_split.value);
        let hungry = rules.hungry_at.value;
        let rules = rules.inventory_moves.value?;
        Some(Self {
            allows,
            rules,
            moves: MoveOrder::default(),
            settlement: Settlement::default(),
            in_flight: resync::InFlight::default(),
            repeats: resync::Repeats::default(),
            drops: Vec::new(),
            trades: MerchantTrades::default(),
            merchant: OpenMerchant::default(),
            quotes,
            meals: meals::Meals::new(auto_eat, hungry),
            sharing,
            poisons: poisons::Poisons::default(),
            heard: false,
        })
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
        let now = out.now;
        let station = if request.from.is_world() || request.to.is_world() {
            world
                .container
                .check_move(request, stamp.created, world, out.wire.reaches().objects)
        } else {
            Ok(())
        };
        let planned = station
            .and_then(|()| self.moves.check(request).map_err(Refused::by_rule))
            .and_then(|()| {
                actor(world)
                    .ok_or_else(|| Refused::because("Character equipment data is unavailable"))
                    .and_then(|actor| {
                        world
                            .inventory
                            .0
                            .plan_move_for(self.rules, request, actor)
                            .map_err(Refused::by_rule)
                    })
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
                if !self.rules.settles_by_silence() {
                    self.in_flight.sent(now, &world.inventory, &update);
                    self.repeats.sent(request, &update);
                }
                world.inventory.write(&OWNER).0.apply(update.clone());
                self.moves.accepted = request.sequence.map(|sequence| sequence.id);
                Ok(update)
            }
            Err(refused) => Err(refused),
        };
        let (update, error) = match result {
            Ok(update) => {
                if self.rules.settles_by_silence() {
                    self.settlement.sent(now);
                }
                (Some(update), None)
            }
            Err(refused) => (None, Some(refused.reason().to_owned())),
        };
        let submitted = update.is_some();
        out.log
            .send(ClientEvent::World(WorldEvent::InventoryAnswer(Admitted {
                session_id: stamp.session_id,
                event: InventoryAnswer::Action {
                    revision: request.revision,
                    sequence: request.sequence,
                    update,
                    error,
                },
            })))?;
        if submitted && self.rules.settles_by_silence() {
            out.log.diagnostic(format!(
                "Item move sent from={} to={} revision={} quantity={:?}",
                request.from.0, request.to.0, request.revision, request.quantity
            ))?;
        }
        Ok(())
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
            .map_err(Refused::by_rule)
            .and_then(|update| Ok((update, out.encode(&Request::DestroyCursor)?)));
        let (update, error) = match planned {
            Ok((update, packet)) => {
                out.send(&packet)?;
                world.inventory.write(&OWNER).0.apply(update.clone());
                if self.rules.settles_by_silence() {
                    self.settlement.sent(out.now);
                }
                (Some(update), None)
            }
            Err(refused) => (None, Some(refused.reason().to_owned())),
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
        &mut self,
        session_id: u64,
        request: &eq_network_game::inventory::InventoryDrop,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let planned: Result<_, Refused> = (|| {
            Refused::unless(
                world.ready()
                    && !world.lifecycle.blocks_motion()
                    && session_id == world.session_id()
                    && world.own_spawn == Some(request.own_id)
                    && world
                        .player_at()
                        .is_some_and(|(actor, _)| actor == request.own_id),
                "That cursor drop needs a current admission and actor",
            )?;
            Refused::unless(
                world.coins.carried_coin_count().is_some(),
                "A cursor drop needs current carried coin information",
            )?;
            world
                .inventory
                .plan_ground_drop(request)
                .map_err(Refused::by_rule)?;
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
                self.drops.retain(|drop| drop.weighs(&world.inventory));
                if let Some((_, at)) = world.player_at() {
                    let held = world.inventory.items().values().filter(|item| {
                        item.slot == InventorySlot::CURSOR || item.slot.is_in_cursor_bag()
                    });
                    self.drops.push(Dropped {
                        item: request.item.clone(),
                        instances: held
                            .filter_map(|item| {
                                Some((item.details.id, item.rules.ground_drop_serial?))
                            })
                            .collect(),
                        at,
                    });
                }
                world.inventory.write(&OWNER).0.apply(update.clone());
                (Some(update), None)
            }
            Err(refused) => (None, Some(refused.reason().to_owned())),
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

    /// A drop's only answer is the item lying on the ground, which the server
    /// tells the whole zone, the dropper included. Without it the item may
    /// still be carried and keeps its weight, however long that takes.
    fn drop_landed(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let Message::Event(WorldEvent::Objects(ObjectUpdate::Spawn(object))) = message else {
            return Ok(());
        };
        self.drops.retain(|drop| drop.weighs(&world.inventory));
        // An older drop may have landed out of reach unseen, so the nearest
        // one is taken, and the older of two at one place.
        let away = |drop: &Dropped| {
            let (at, to) = (drop.at, object.position);
            (at.x - to.x).hypot(at.y - to.y)
        };
        let landed = self
            .drops
            .iter()
            .enumerate()
            .filter(|(_, drop)| object.is_drop_of(&drop.item.details, drop.at))
            .min_by(|(_, one), (_, other)| away(one).total_cmp(&away(other)))
            .map(|(place, _)| place);
        let Some(landed) = landed else {
            return Ok(());
        };
        let instances = self.drops.remove(landed).instances;
        change(InventoryUpdate::GroundDropLanded(instances), world, out)
    }

    fn meal(
        &mut self,
        request: &Stamped<FoodCommand>,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        let slot = match request.command {
            FoodCommand::Consume { slot } => slot,
            FoodCommand::AutoEat { auto_eat } => {
                self.meals.choose(auto_eat);
                return Ok(());
            }
            FoodCommand::ConsumeObserved {
                slot,
                item_id,
                worker_revision,
            } => {
                if !slot.is_pack()
                    || worker_revision == 0
                    || item_id == 0
                    || world.inventory.revision() != worker_revision
                    || !world.inventory.moves_settled()
                    || world.inventory.bandage_stock_pending()
                    || world.inventory.queued().next().is_some()
                    || world.inventory.items().contains_key(&InventorySlot::CURSOR)
                    || !world.coins.cursor.is_empty()
                    || !world
                        .inventory
                        .usable(slot)
                        .ok()
                        .flatten()
                        .is_some_and(|item| {
                            item.details.id == item_id && item.activation.effect.is_none()
                        })
                {
                    return Err(Refused::because("Select the current meal again.").into());
                }
                slot
            }
        };
        if let Some((reason, string_id)) = self.meals.by_hand(slot, self.rules, world, out)? {
            out.log
                .send(ClientEvent::World(WorldEvent::FoodAnswer(Admitted {
                    session_id: request.stamp.session_id,
                    event: FoodAnswer::Refused {
                        reason: reason.into(),
                        string_id,
                    },
                })))?;
        }
        Ok(())
    }

    fn observed_trade(
        &mut self,
        stamp: Stamp,
        request: eq_network_game::merchant::ObservedTrade,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let selected = self
            .merchant
            .observed(request, &world.inventory, world.coins.purse);
        if let Some(order) = selected.filter(|_| {
            self.quotes == Quotes::WithRate
                && world.coins.cursor.is_empty()
                && !self.trades.active()
                && !self.trades.unsettled()
        }) {
            self.trade(&ClientCommand::Merchant(stamp.on(order)), world, out)
        } else {
            merchant_refused(world, "Select the current goods and price again", out)
        }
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
        if let Err(refused) = self.trades.check(command) {
            return merchant_refused(world, refused.reason(), out);
        }
        if self.rules.established_items_only() {
            if let Some(reason) = self.quarm_trade_refusal(command, world) {
                return merchant_refused(world, reason, out);
            }
        }
        let refusal = match command {
            ClientCommand::Merchant(Stamped {
                command: MerchantCommand::Buy { .. },
                ..
            }) if self.rules.purchase_on_cursor()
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
            }) if self.rules.purchase_on_cursor()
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
        let asked = self
            .trades
            .ask(command, &world.inventory, world.session_id(), out);
        match asked {
            Err(NotDone::Refused(refused)) => merchant_refused(world, refused.reason(), out),
            asked => asked.map_err(NotDone::ends_session),
        }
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
        let item = match world.inventory.usable(slot) {
            Ok(item) => item,
            Err(reason) => return Some(reason),
        };
        let Some(item) = item.filter(|_| {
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
        if matches!(update, MerchantUpdate::Closed) && self.trades.closed(out.now, None) {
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

    /// Gives the player the purse back once every trade it was held back for
    /// is settled or given up. The server echoes each trade it makes, so one
    /// given up was not made.
    fn settle_purse(&self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        if !self.trades.unsettled() && world.coins.write(&OWNER).return_purse() {
            tell_coins(world, true, out)?;
        }
        Ok(())
    }

    /// Drops the catalog for the old spawn and releases its pending trade
    /// as unknown. A subsequent stock packet alone cannot reopen the shop.
    fn merchant_departed(
        &mut self,
        merchant_id: u16,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if self.trades.closed(out.now, Some(merchant_id)) {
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
                        .map_err(|refused| refused.reason().to_owned())
                }) {
                Ok(packet) => {
                    out.send(&packet)?;
                    world.coins.write(&OWNER).wallet = after;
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
                        .map_err(|refused| refused.reason().to_owned())
                }) {
                Ok(packet) => {
                    out.send(&packet)?;
                    world.coins.write(&OWNER).wallet = after;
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
    #[cfg(test)]
    fn kept_rules(&self) -> Vec<(&'static str, String)> {
        vec![("coin_split", format!("{:?}", self.sharing.split_rule()))]
    }

    fn capabilities(&self) -> Vec<crate::world::Capability> {
        use crate::world::Capability;
        let mut offered = Vec::new();
        if self.allows.items {
            offered.push(Capability::Inventory);
        }
        if self.allows.poisoning {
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

    fn hears(&self, message: &Message, _world: &World) -> bool {
        matches!(
            message,
            Message::PurseAdded(_)
                | Message::SplitRefused
                | Message::MerchantScoped { .. }
                | Message::MerchantList(_)
                | Message::Event(
                    WorldEvent::Inventory(_)
                        | WorldEvent::Nourishment(_)
                        | WorldEvent::Coins(_)
                        | WorldEvent::CoinsChanged(_)
                        | WorldEvent::CoinsElsewhere { .. }
                        | WorldEvent::AutoSplit(_)
                )
        )
    }

    /// Item updates and the profile's coins before admission build the
    /// inventory and the ledger the admission reports.
    fn admit(&mut self, message: &Message, world: &mut World, _now: Instant) -> Result<()> {
        if let Some(update) = update(message) {
            self.heard = true;
            world.inventory.write(&OWNER).0.apply(update);
        }
        if let Message::Event(WorldEvent::Nourishment(nourishment)) = message {
            self.meals.admit(*nourishment);
        }
        world.coins.write(&OWNER).follow(message);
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
        self.in_flight = resync::InFlight::default();
        self.repeats = resync::Repeats::default();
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
            }) => self.allows.items,
            ClientCommand::Poison(_) => self.allows.poisoning,
            ClientCommand::Inventory(Stamped {
                command: InventoryCommand::Destroy(_),
                ..
            }) => self.allows.items && self.rules.supports_cursor_destruction(),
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

    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        if !self.owns(command) {
            return Ok(());
        }
        match command {
            ClientCommand::Inventory(Stamped {
                stamp,
                command: InventoryCommand::Move(request),
            }) => Ok(self.move_item(*stamp, request, world, out)?),
            ClientCommand::Inventory(Stamped {
                stamp,
                command: InventoryCommand::Destroy(request),
            }) => Ok(self.destroy_item(stamp.session_id, request, world, out)?),
            ClientCommand::Inventory(Stamped {
                stamp,
                command: InventoryCommand::Drop(request),
            }) => Ok(self.drop_item(stamp.session_id, request, world, out)?),
            ClientCommand::Coins(Stamped {
                command: CoinCommand::Move { .. } | CoinCommand::Destroy { .. },
                ..
            }) if self.sharing.changing() => {
                Err(Refused::because("Wait for the banker's change.").into())
            }
            ClientCommand::Coins(Stamped {
                command: CoinCommand::Move { .. },
                ..
            }) => Ok(Self::move_coins(command, world, out)?),
            ClientCommand::Coins(Stamped {
                command: CoinCommand::Destroy { .. },
                ..
            }) => Ok(Self::destroy_coins(command, world, out)?),
            ClientCommand::Coins(Stamped {
                command: CoinCommand::Split { coins, .. },
                ..
            }) => Ok(self.sharing.split(command, *coins, world, out)?),
            ClientCommand::Coins(Stamped {
                command: CoinCommand::SetAutoSplit { on, .. },
                ..
            }) => Ok(sharing::Sharing::auto_split(command, *on, world, out)?),
            ClientCommand::Coins(Stamped {
                command: CoinCommand::Change,
                ..
            }) => Ok(self.sharing.change(world, out)?),
            ClientCommand::Merchant(Stamped {
                command: MerchantCommand::Shop { .. },
                ..
            }) => Ok(self.shop(command, world, out)?),
            ClientCommand::Poison(Stamped {
                command: PoisonCommand::Wait { total_ms, .. },
                ..
            }) => {
                self.poisons.told(*total_ms);
                Ok(())
            }
            ClientCommand::Food(request) => self.meal(request, world, out),
            ClientCommand::Poison(Stamped {
                stamp: Stamp { session_id, .. },
                command: PoisonCommand::Apply { slot, .. },
            }) => match self.poisons.apply(*slot, world, out)? {
                Some(refused) => {
                    Ok(out
                        .log
                        .send(ClientEvent::World(WorldEvent::PoisoningAnswer(Admitted {
                            session_id: *session_id,
                            event: PoisoningAnswer::Refused {
                                reason: refused.reason().into(),
                                string_id: refused.official(),
                            },
                        })))?)
                }
                None => Ok(()),
            },
            ClientCommand::Merchant(Stamped {
                stamp,
                command: MerchantCommand::Observed(request),
            }) => Ok(self.observed_trade(*stamp, *request, world, out)?),
            _ => Ok(self.trade(command, world, out)?),
        }
    }

    /// Retains the legacy Titanium refusal window. `EQMac` predictions await
    /// server evidence, regardless of how long or how many moves ago they arose.
    fn tick(&mut self, now: Instant, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        if self.rules.settles_by_silence() {
            if let Some(update) = self.settlement.due(&world.inventory, now) {
                let mut slots: Vec<_> = world
                    .inventory
                    .prediction_origins()
                    .map(|(slot, _)| slot.0)
                    .collect();
                change(update, world, out)?;
                slots.retain(|id| {
                    !world
                        .inventory
                        .prediction_origins()
                        .any(|(slot, _)| slot.0 == *id)
                });
                out.log.diagnostic(format!(
                    "Local inventory settlement after the refusal window slots={slots:?}"
                ))?;
            }
        } else {
            self.in_flight
                .tick(now, out.sink.unacknowledged_seconds() == 0);
        }
        if self.trades.tick(now, world.session_id(), out)? {
            merchant_unanswered(world, out)?;
        }
        self.settle_purse(world, out)?;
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
    /// the server added. A record of what a bag held before a later move
    /// reaches nobody.
    fn explain(&mut self, message: &mut Message, world: &World, _now: Instant) {
        if let Message::Event(WorldEvent::Inventory(update)) = message {
            if self.repeats.outdated(&world.inventory, update) {
                *message = Message::Skipped("what a bag held before a later item move");
            }
        }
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
                Message::Dropped("a merchant answer that fits no open merchant or trade")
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
        let observed = self
            .observe_message(message, world, out)
            .and_then(|()| self.drop_landed(message, world, out))
            .and_then(|()| self.settle_purse(world, out));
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
        if states_purse(message) {
            self.trades.coins_replaced();
        }
        if let Message::Event(WorldEvent::PoisonAnswered(answer)) = message {
            self.poisons.answered(*answer, out)?;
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
            if let Some(purse) = world.coins.write(&OWNER).follow(message) {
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
                self.inventory_news(update, world, out)?;
            }
            // A whole list: the places gone, then each item, told as the
            // merchant news a list sent item by item would be.
            Message::MerchantList(items) => {
                let mut items = items.clone();
                // Without an open window the prices are not known.
                let Some(gone) = self.merchant.replace(&mut items, self.quotes) else {
                    return out
                        .log
                        .dropped("a merchant's list with no merchant window open");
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
                if self.trades.unsettled() {
                    purse_uncertain(world, out)?;
                }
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

    /// Follows a change of the inventory the server tells of. On the `EQMac`
    /// servers it may refuse a move, or prove what the moves before it left.
    fn inventory_news(
        &self,
        update: &InventoryUpdate,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let evidence_only = !self.rules.settles_by_silence();
        let answered = *world.loot_answered == Some(world.inventory.revision());
        if evidence_only && answered && world.inventory.has_settleable_moves() {
            change(InventoryUpdate::Settled, world, out)?;
            out.log
                .diagnostic("The answer to a later loot request proves the item moves".into())?;
        }
        let mut resync = evidence_only && resync::contradicts(&world.inventory, update);
        if resync {
            let buying = |id| {
                let mut places = self.trades.buying();
                places.any(|place| self.merchant.item_id(place) == Some(id))
            };
            let left = self.in_flight.left_before(&world.inventory, update, buying);
            if let Some(left) = left {
                // News from after the moves proves what they left.
                change(left, world, out)?;
                resync = false;
            }
        }
        apply(update, world, out)?;
        if resync {
            // EQMac resyncs can send temporary items, incomplete bag
            // roots and then disconnect ordinary clients. Only a new
            // snapshot can restore safe action state, never a timer.
            change(InventoryUpdate::Invalidated, world, out)?;
        }
        out.log.diagnostic(told(update))
    }
}

#[cfg(test)]
mod tests;
