//! Bandagings under way: the kneel, and on P99 the bandage stock, that each
//! holds until the server says how it ended. The reply names neither the
//! bandager nor the one bandaged.
use super::{bind_wound, strings, BindWoundUpdate, Refusal, World};
use crate::client::session::{
    feature::Out,
    waiting::{Late, Waiting},
};
use anyhow::Result;
use eq_network_game::{
    inventory::{Inventory, InventorySlot, InventoryUpdate},
    message::Message,
    waits::WaitedRequest,
    world::{PostureState, WorldEvent},
};
use std::{collections::BTreeMap, time::Instant};

/// The player's bandagings, whoever they bandage.
pub(super) struct Bandages {
    waiting: Waiting<Attempt>,
    /// Whether the inventory waits for the bandage to leave it.
    pub(super) follows_stock: bool,
    /// Some stock was left uncertain, and no silence has settled it yet.
    stock_unsettled: bool,
}

pub(super) struct Attempt {
    pub(super) actor: u16,
    /// Where a bandage may still be taken from, and how many are there. None
    /// once one was seen to leave, or where the stock isn't followed.
    pub(super) stock: BTreeMap<InventorySlot, u32>,
    /// The server said how it ended.
    replied: bool,
}

impl Attempt {
    pub(super) const fn new(actor: u16, stock: BTreeMap<InventorySlot, u32>) -> Self {
        Self {
            actor,
            stock,
            replied: false,
        }
    }
}

/// How a bandaging ended for the player: what becomes of the kneel and of
/// the stock.
#[derive(Default)]
pub(super) struct Settled {
    /// Whose kneel ends with it.
    pub(super) stands: Option<u16>,
    pub(super) stock: Option<InventoryUpdate>,
}

fn stock(inventory: &Inventory) -> BTreeMap<InventorySlot, u32> {
    inventory
        .items()
        .iter()
        .filter(|(slot, item)| {
            (slot.is_equipment() || slot.is_carried())
                && inventory.custody_known(**slot)
                && item.rules.item_type == bind_wound::BANDAGE
                && item.stack_count != Some(0)
        })
        .map(|(slot, item)| (*slot, item.stack_count.unwrap_or(1)))
        .collect()
}

fn current(inventory: &Inventory) -> bool {
    inventory.received() && !inventory.stale() && !inventory.predicted()
}

fn terminal(message: &Message) -> bool {
    matches!(
        message,
        Message::Event(WorldEvent::BindWound(
            BindWoundUpdate::Ended(_) | BindWoundUpdate::Released
        ))
    )
}

/// Which of the player's stock a bandage may come from, or why the player
/// cannot bandage anyone now.
pub(super) fn check(world: &World, actor: u16) -> Result<BTreeMap<InventorySlot, u32>, Refusal> {
    if !world.ready() || !world.is_player(actor) || world.lifecycle.blocks_motion() {
        return Err("The bandager is unavailable".into());
    }
    if world.target.is_none() {
        return Err("Select yourself or a nearby player to bind wounds".into());
    }
    if world.body.stop_pending() == Some(true)
        || !matches!(
            world.posture.current(),
            Some(PostureState::Standing | PostureState::Sitting)
        )
    {
        return Err("Stay still while standing or sitting to bind your wounds".into());
    }
    if !current(&world.inventory) || world.inventory.bandage_placement_unconfirmed() {
        return Err("Bandage stock is not current".into());
    }
    let stock = stock(&world.inventory);
    if stock.is_empty() {
        return Err(Refusal::official(
            "You have no bandage",
            strings::NO_BANDAGES,
            Vec::new(),
        ));
    }
    Ok(stock)
}

impl Bandages {
    pub(super) const fn new(follows_stock: bool) -> Self {
        Self {
            waiting: Waiting::new(WaitedRequest::Bandage),
            follows_stock,
            stock_unsettled: false,
        }
    }

    pub(super) fn waiting(&mut self) -> &mut Waiting<Attempt> {
        &mut self.waiting
    }

    /// Refuses another while the server may yet say how one ended.
    pub(super) fn check(&self) -> Result<(), Refusal> {
        self.waiting
            .check(|attempt| !attempt.replied)
            .map_err(|refused| Refusal {
                reason: refused.reason().to_owned(),
                official: None,
            })
    }

    pub(super) fn holds_inventory(&self) -> bool {
        self.waiting
            .active()
            .any(|attempt| !attempt.stock.is_empty())
    }

    /// Forgets every bandaging, as when the zone they were in was left.
    pub(super) fn clear(&mut self) {
        self.waiting.clear();
        self.stock_unsettled = false;
    }

    /// Ends the kneel and the hold of a bandaging that got no reply in time,
    /// returned as the first of the two. The second says that the stock
    /// shown is the stock held: the server sends a record of the bandage it
    /// takes, so once a bandaging is given up without one, none was taken.
    pub(super) fn tick(
        &mut self,
        now: Instant,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Result<(Option<Settled>, Option<InventoryUpdate>)> {
        let ending = self.waiting.active().next().map(|attempt| Settled {
            stands: Some(attempt.actor),
            stock: uncertain(attempt),
        });
        let expired = self.waiting.tick(now, world.session_id(), out)?;
        let ended = ending.filter(|_| expired);
        if let Some(Settled { stock: Some(_), .. }) = &ended {
            self.stock_unsettled = true;
        }
        let kept = self.stock_unsettled && self.waiting.open().next().is_none();
        self.stock_unsettled &= !kept;
        Ok((
            ended,
            (kept && world.inventory.bandage_placement_unconfirmed())
                .then_some(InventoryUpdate::BandageStockPending(false)),
        ))
    }

    /// Follows the reply and the stock.
    pub(super) fn observe(&mut self, message: &Message, world: &World, now: Instant) -> Settled {
        if terminal(message) {
            return self.replied(world, now);
        }
        Settled {
            stands: None,
            stock: self.stock_news(message, world),
        }
    }

    fn replied(&mut self, world: &World, now: Instant) -> Settled {
        let Some(attempt) = self
            .waiting
            .remembered_mut()
            .find(|attempt| !attempt.replied && world.is_player(attempt.actor))
        else {
            return Settled::default();
        };
        attempt.replied = true;
        let ended = Settled {
            stands: Some(attempt.actor),
            stock: uncertain(attempt),
        };
        // While its stock is uncertain it stays, as one the server may yet
        // send the stock record of.
        let waited = if ended.stock.is_some() {
            self.waiting
                .release(now, Late::AppliesUntilGivenUp, |attempt| attempt.replied)
        } else {
            self.waiting
                .answered(|attempt| attempt.replied)
                .is_some_and(|answered| answered.in_time)
        };
        if !waited {
            return Settled::default();
        }
        self.stock_unsettled |= ended.stock.is_some();
        ended
    }

    fn stock_news(&mut self, message: &Message, world: &World) -> Option<InventoryUpdate> {
        let inventory = &world.inventory;
        if !inventory.received() || inventory.stale() {
            return None;
        }
        let Message::Event(WorldEvent::Inventory(update)) = message else {
            return None;
        };
        let held = self.holds_inventory();
        for attempt in self
            .waiting
            .remembered_mut()
            .filter(|attempt| world.is_player(attempt.actor))
        {
            if taken(&attempt.stock, update, inventory) {
                attempt.stock.clear();
            }
        }
        // A snapshot has cleared the inventory's own hold already.
        (held && !self.holds_inventory() && !matches!(update, InventoryUpdate::Snapshot(_)))
            .then_some(InventoryUpdate::BandageStockPending(false))
    }
}

fn uncertain(attempt: &Attempt) -> Option<InventoryUpdate> {
    (!attempt.stock.is_empty())
        .then(|| InventoryUpdate::BandageStockUncertain(attempt.stock.keys().copied().collect()))
}

/// Whether an inventory update, once applied, settles where a bandaging's
/// one bandage came from.
fn taken(
    stock: &BTreeMap<InventorySlot, u32>,
    update: &InventoryUpdate,
    inventory: &Inventory,
) -> bool {
    let root = match update {
        InventoryUpdate::Snapshot(_) => return true,
        InventoryUpdate::Set(items) => match items.first() {
            Some(item) => item.slot,
            None => return false,
        },
        InventoryUpdate::Consume {
            slot,
            charge: false,
        }
        | InventoryUpdate::Remove(slot)
        | InventoryUpdate::Unknown(slot) => *slot,
        _ => return false,
    };
    // A bandaging takes one bandage from one place, so one observed
    // decrease settles the whole stock, other stacks included.
    stock.iter().any(|(&slot, &before)| {
        (slot == root || slot.parent().is_some_and(|(parent, _)| parent == root))
            && inventory.custody_known(slot)
            && inventory
                .items()
                .get(&slot)
                .filter(|item| item.rules.item_type == bind_wound::BANDAGE)
                .map_or(0, |item| item.stack_count.unwrap_or(1))
                < before
    })
}
