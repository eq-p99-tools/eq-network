//! Optional local review of a single exchange, independent of server consent.
//! Nothing here moves an item or changes the ordinary trade protocol.
use super::{Exchange, ExchangeUpdate, Partner, SpawnKind, Stage, World, WorldEvent};
use eq_network_game::exchange::{self, ObservedOffer, TradeItem, TradeReview};
use eq_network_game::inventory::InventorySlot;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static NEXT: AtomicU64 = AtomicU64::new(1);
const VALID_FOR: Duration = Duration::from_secs(15);

#[derive(Default)]
pub(super) struct Reviews {
    offered: [Option<TradeItem>; 8],
    invalid: bool,
    accepted: bool,
    current: Option<Box<Current>>,
}

struct Current {
    admission: u64,
    name: String,
    at: Instant,
    terms: TradeReview,
}

fn partner(world: &World, with: u16, partner: Partner) -> Option<&str> {
    let (own, here) = world.player_at()?;
    let spawn = world.spawns.visible(with)?;
    let kind = match partner {
        Partner::Npc => SpawnKind::Npc,
        Partner::Player => SpawnKind::Player,
    };
    (with != 0
        && own != with
        && !spawn.name.is_empty()
        && spawn.kind == kind
        && exchange::in_reach(here, spawn))
    .then_some(spawn.name.as_str())
}

pub(super) fn can_offer(world: &World, offer: &ObservedOffer) -> bool {
    let inventory = &world.inventory;
    if !inventory.moves_settled()
        || inventory.bandage_stock_pending()
        || inventory.queued().next().is_some()
        || offer.worker_revision == 0
        || inventory.revision() != offer.worker_revision
        || world.coins.cursor != offer.coins
        || partner(world, offer.with_id, offer.partner) != Some(offer.name.as_str())
    {
        return false;
    }
    match inventory.usable(InventorySlot::CURSOR) {
        Ok(Some(item)) => {
            offer.coins.is_empty()
                && offer.cursor.is_some()
                && offer.cursor == TradeItem::read(item)
        }
        Ok(None) => offer.cursor.is_none() && !offer.coins.is_empty(),
        Err(_) => false,
    }
}

impl Reviews {
    pub(super) fn forget(&mut self) {
        self.current = None;
    }

    pub(super) fn hear(&mut self, event: &WorldEvent, world: &World) {
        match event {
            WorldEvent::Exchange(update) => {
                self.forget();
                match update {
                    ExchangeUpdate::Opened { .. } => *self = Self::default(),
                    ExchangeUpdate::Requested { .. } if world.exchange.is_none() => {
                        *self = Self::default();
                    }
                    ExchangeUpdate::Offered { index, item } => {
                        self.accepted = false;
                        let Some(row) = self.offered.get_mut(usize::from(*index)) else {
                            self.invalid = true;
                            return;
                        };
                        *row = TradeItem::read(item);
                        self.invalid |= row.is_none();
                    }
                    ExchangeUpdate::Withdrawn { index } => {
                        self.accepted = false;
                        if let Some(row) = self.offered.get_mut(usize::from(*index)) {
                            *row = None;
                        }
                    }
                    ExchangeUpdate::Coins { .. } | ExchangeUpdate::AcceptsReset => {
                        self.accepted = false;
                    }
                    ExchangeUpdate::Accepted { .. } => self.accepted = true,
                    _ => (),
                }
            }
            WorldEvent::Despawn(id) if world.exchange.is_some_and(|x| x.with == *id) => {
                self.invalid = true;
                self.forget();
            }
            WorldEvent::Spawns(spawns)
                if world
                    .exchange
                    .is_some_and(|x| spawns.iter().any(|s| s.spawn_id == x.with)) =>
            {
                self.invalid = true;
                self.forget();
            }
            WorldEvent::ZoneTransfer(_)
            | WorldEvent::CoinsElsewhere { .. }
            | WorldEvent::Inventory(_) => self.forget(),
            _ if world.owns_death(event) => self.forget(),
            _ => (),
        }
    }

    fn terms(&self, world: &World, with_id: u16, review_id: u64) -> Option<TradeReview> {
        let Exchange {
            with,
            partner: other,
            stage: Stage::Open,
        } = (**world.exchange)?
        else {
            return None;
        };
        if self.invalid
            || with != with_id
            || !world.inventory.moves_settled()
            || world.inventory.bandage_stock_pending()
            || world.inventory.queued().next().is_some()
            || world.inventory.items().contains_key(&InventorySlot::CURSOR)
            || !world.coins.cursor.is_empty()
            || world.ending()
        {
            return None;
        }
        partner(world, with_id, other)?;
        let mut mine = [None; 8];
        for (&slot, item) in world
            .inventory
            .items()
            .iter()
            .filter(|(slot, _)| slot.is_in_trade())
        {
            let index = usize::try_from(slot.0 - 3000).ok()?;
            if index >= usize::from(other.slots()) {
                return None;
            }
            *mine.get_mut(index)? = Some(TradeItem::read(item)?);
        }
        if other == Partner::Npc
            && (self.offered.iter().any(Option::is_some) || !world.coins.offered.is_empty())
        {
            return None;
        }
        if mine.iter().all(Option::is_none)
            && self.offered.iter().all(Option::is_none)
            && world.coins.given.is_empty()
            && world.coins.offered.is_empty()
        {
            return None;
        }
        Some(TradeReview {
            review_id,
            with_id,
            partner: other,
            slots: other.slots(),
            worker_revision: world.inventory.revision(),
            mine,
            theirs: self.offered,
            given: world.coins.given,
            offered: world.coins.offered,
            partner_accepted: self.accepted,
        })
    }

    pub(super) fn read(
        &mut self,
        world: &World,
        with_id: u16,
        now: Instant,
    ) -> Option<TradeReview> {
        self.forget();
        let id = NEXT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .ok()?;
        let terms = self.terms(world, with_id, id)?;
        let name = partner(world, with_id, terms.partner)?.to_owned();
        self.current = Some(Box::new(Current {
            admission: world.session_id(),
            name,
            at: now,
            terms: terms.clone(),
        }));
        Some(terms)
    }

    pub(super) fn take(&mut self, world: &World, with_id: u16, id: u64, now: Instant) -> bool {
        let Some(current) = self.current.take() else {
            return false;
        };
        current.admission == world.session_id()
            && current.terms.review_id == id
            && current.terms.with_id == with_id
            && now
                .checked_duration_since(current.at)
                .is_some_and(|d| d < VALID_FOR)
            && partner(world, with_id, current.terms.partner) == Some(current.name.as_str())
            && self.terms(world, with_id, id).as_ref() == Some(&current.terms)
    }
}
