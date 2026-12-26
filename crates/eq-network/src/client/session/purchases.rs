//! Admission custody for stock Titanium's point purchases.
use eq_network_game::{purchases::PurchaseAnswer, stamp::Admitted};
use eq_network_game::{purchases::PurchaseCommand, stamp::Stamp, stamp::Stamped};
use std::time::{Duration, Instant};

use anyhow::Result;
use eq_network_game::{
    inventory::InventoryUpdate,
    message::Message,
    purchases::{
        leadership_cost, leadership_prerequisite, Action, AdventureCatalog, AdventurePoints,
        Update, ADVENTURE_MERCHANT_CLASS,
    },
    request::Request,
    waits::WaitedRequest,
    world::{Capability, SpawnKind, WorldEvent},
};

use super::feature::{Feature, Handled, Out, Refused, World};
use super::waiting::Waiting;
use crate::client::{ClientCommand, ClientEvent};

const WAIT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy)]
struct Purchase {
    action: Action,
    at: Instant,
    expected_total: Option<u32>,
    points_seen: bool,
    item_seen: bool,
}

pub(super) struct Purchases {
    staged: Vec<Update>,
    next_catalog: u64,
    /// The merchant asked for a list, which does not name its merchant: one
    /// is asked at a time.
    openings: Waiting<u16>,
    catalog: Option<AdventureCatalog>,
    leadership: Option<[u8; 32]>,
    leadership_points: Option<[u32; 2]>,
    adventure_points: Option<AdventurePoints>,
    pending: Option<Purchase>,
}

impl Default for Purchases {
    fn default() -> Self {
        Self {
            staged: Vec::new(),
            next_catalog: 0,
            openings: Waiting::new(WaitedRequest::AdventureOpening),
            catalog: None,
            leadership: None,
            leadership_points: None,
            adventure_points: None,
            pending: None,
        }
    }
}

fn publish(world: &World, update: Update, out: &mut Out<'_, '_>) -> Result<()> {
    out.log
        .send(ClientEvent::World(WorldEvent::PurchaseAnswer(Admitted {
            session_id: world.session_id(),
            event: PurchaseAnswer::Points { update },
        })))
}

fn merchant_near(world: &World, merchant: u16) -> bool {
    world.spawns.visible(merchant).is_some_and(|spawn| {
        spawn.kind == SpawnKind::Npc
            && spawn.class == Some(ADVENTURE_MERCHANT_CLASS)
            && world.player_at().is_some_and(|(_, own)| {
                let other = spawn.position;
                let range_squared = (own.x - other.x).powi(2)
                    + (own.y - other.y).powi(2)
                    + (own.z - other.z).powi(2);
                range_squared <= 40_000.0
            })
    })
}

impl Purchases {
    fn record(&mut self, update: &Update) {
        match *update {
            Update::AdventurePoints(points) => {
                self.adventure_points = points;
                if let Some(pending) = &mut self.pending {
                    pending.points_seen = pending.expected_total.is_some_and(|expected| {
                        points.is_some_and(|points| points.0[0] == expected)
                    });
                }
            }
            Update::LeadershipRanks(ranks) => self.leadership = ranks,
            Update::LeadershipPoints(points) => self.leadership_points = points,
            Update::LeadershipRank {
                ability,
                rank,
                remaining,
            } => {
                let ability = usize::from(ability);
                if let Some(ranks) = &mut self.leadership {
                    ranks[ability] = rank;
                }
                if let Some(points) = &mut self.leadership_points {
                    points[ability / 16] = remaining;
                }
                if self.pending.is_some_and(|purchase| {
                    matches!(purchase.action, Action::TrainLeadership { ability: id, rank: before, .. }
                        if usize::from(id) == ability && before.checked_add(1) == Some(rank))
                }) {
                    self.pending = None;
                }
            }
            Update::AdventureCatalog(_)
            | Update::AdventureReceived(_)
            | Update::NoAnswer(_)
            | Update::Refused(..) => {}
        }
    }

    fn buying(&self, action: Action, world: &World) -> Result<Option<u32>, &'static str> {
        match action {
            Action::OpenAdventure { .. } => Ok(None),
            Action::BuyAdventure {
                merchant,
                revision,
                item,
                cost,
            } => {
                let offer = self
                    .catalog
                    .as_ref()
                    .filter(|catalog| catalog.merchant == merchant && catalog.revision == revision)
                    .and_then(|catalog| {
                        catalog
                            .offers
                            .iter()
                            .find(|offer| offer.item == item && offer.cost == cost)
                    })
                    .ok_or("That adventure offer is no longer current.")?;
                if !merchant_near(world, merchant) {
                    return Err("That adventure merchant is unavailable or out of reach.");
                }
                if world.exchange.is_some() || world.container.is_open() {
                    return Err("Finish the open trade or container first.");
                }
                let points = self
                    .adventure_points
                    .filter(|points| points.covers(offer))
                    .ok_or("You don't have the reported adventure points for that offer.")?;
                Ok(points.0[0].checked_sub(cost))
            }
            Action::TrainLeadership {
                ability,
                rank,
                cost,
            } => {
                if self
                    .leadership
                    .and_then(|ranks| ranks.get(usize::from(ability)).copied())
                    != Some(rank)
                    || leadership_cost(ability, rank) != Some(cost)
                {
                    return Err("That leadership rank or price is no longer current.");
                }
                if self
                    .leadership
                    .as_ref()
                    .is_some_and(|ranks| !leadership_prerequisite(ability, ranks))
                {
                    return Err("Train Mark NPC in this leadership pool first.");
                }
                if self
                    .leadership_points
                    .is_none_or(|points| points[usize::from(ability / 16)] < u32::from(cost))
                {
                    return Err("You don't have the reported leadership points for that rank.");
                }
                Ok(None)
            }
        }
    }

    fn settle_adventure(&mut self, world: &World, out: &mut Out<'_, '_>) -> Result<()> {
        let Some(Purchase {
            action: Action::BuyAdventure { item, cost, .. },
            item_seen: true,
            points_seen,
            ..
        }) = self.pending
        else {
            return Ok(());
        };
        if points_seen || cost == 0 {
            self.pending = None;
            publish(world, Update::AdventureReceived(item), out)?;
        }
        Ok(())
    }
}

impl Feature for Purchases {
    fn capabilities(&self) -> Vec<Capability> {
        vec![Capability::PointPurchases]
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(command, ClientCommand::Purchase(_))
    }

    fn hears(&self, message: &Message, world: &World) -> bool {
        use eq_network_game::purchases::Message::{Catalog, Update as Received};
        match message {
            Message::PointPurchases(Received(_)) => true,
            // The list of a merchant asked for, which waits for no admission.
            Message::PointPurchases(Catalog(_)) => world.ready(),
            _ => false,
        }
    }

    fn admit(&mut self, message: &Message, _world: &mut World, _now: Instant) -> Result<()> {
        if let Message::PointPurchases(eq_network_game::purchases::Message::Update(update)) =
            message
        {
            if self.staged.len() < 32 {
                self.staged.push(update.clone());
            }
        }
        Ok(())
    }

    fn admitted(&mut self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        for update in std::mem::take(&mut self.staged) {
            self.record(&update);
            publish(world, update, out)?;
        }
        Ok(())
    }

    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        use eq_network_game::purchases::Message::{Catalog, Update as Received};
        match message {
            Message::PointPurchases(Received(update)) => {
                self.record(update);
                publish(world, update.clone(), out)?;
                self.settle_adventure(world, out)
            }
            Message::PointPurchases(Catalog(offers)) => {
                let Some(merchant) = self.openings.answered(|_| true).map(|list| list.asked) else {
                    return out
                        .log
                        .dropped("an adventure merchant's list nobody asked for");
                };
                self.catalog = offers
                    .as_ref()
                    .filter(|_| merchant_near(world, merchant))
                    .map(|offers| {
                        self.next_catalog = self.next_catalog.wrapping_add(1);
                        AdventureCatalog {
                            merchant,
                            revision: self.next_catalog,
                            offers: offers.clone(),
                        }
                    });
                publish(world, Update::AdventureCatalog(self.catalog.clone()), out)
            }
            Message::Event(WorldEvent::Inventory(
                InventoryUpdate::Set(items) | InventoryUpdate::Cursor(items),
            )) => {
                if let Some(Purchase {
                    action: Action::BuyAdventure { item, .. },
                    item_seen,
                    ..
                }) = &mut self.pending
                {
                    *item_seen |= items.iter().any(|row| row.details.id == *item);
                }
                self.settle_adventure(world, out)
            }
            _ => Ok(()),
        }
    }

    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        let ClientCommand::Purchase(Stamped {
            stamp: Stamp { session_id, .. },
            command: PurchaseCommand::Points { action },
        }) = *command
        else {
            return Ok(());
        };
        if session_id != world.session_id() {
            return Err(Refused::because("That purchase belongs to another admission.").into());
        }
        if self.pending.is_some() {
            return Err(Refused::because("Wait for the result of the previous purchase.").into());
        }
        if let Action::OpenAdventure { merchant } = action {
            self.openings.check(|_| true)?;
            if !merchant_near(world, merchant) {
                return Err(Refused::because(
                    "That adventure merchant is unavailable or out of reach.",
                )
                .into());
            }
            let request = Request::PointPurchase(action);
            self.openings.ask(merchant, &request, session_id, out)?;
            self.catalog = None;
            return Ok(publish(world, Update::AdventureCatalog(None), out)?);
        }
        let expected_total = match self.buying(action, world) {
            Ok(expected) => expected,
            Err(reason) => return Err(Refused::because(reason).into()),
        };
        out.request(&Request::PointPurchase(action))?;
        self.pending = Some(Purchase {
            action,
            at: out.now,
            expected_total,
            points_seen: false,
            item_seen: false,
        });
        Ok(())
    }

    fn tick(&mut self, now: Instant, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        if self.openings.tick(now, world.session_id(), out)? {
            for &merchant in self.openings.late() {
                let action = Action::OpenAdventure { merchant };
                publish(world, Update::NoAnswer(action), out)?;
            }
        }
        if self
            .catalog
            .as_ref()
            .is_some_and(|catalog| !merchant_near(world, catalog.merchant))
        {
            self.catalog = None;
            publish(world, Update::AdventureCatalog(None), out)?;
        }
        if let Some(purchase) = self
            .pending
            .take_if(|purchase| now.saturating_duration_since(purchase.at) >= WAIT)
        {
            if matches!(purchase.action, Action::BuyAdventure { .. }) {
                self.catalog = None;
                publish(world, Update::AdventureCatalog(None), out)?;
            }
            publish(world, Update::NoAnswer(purchase.action), out)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::feature::testing;
    use super::*;
    use eq_network_game::purchases::{AdventureOffer, Message as PointMessage};

    fn admitted() -> World {
        let mut world = World::new(9);
        world.player.admit(testing::player(7));
        let mut merchant = testing::spawn(42, SpawnKind::Npc);
        merchant.class = Some(ADVENTURE_MERCHANT_CLASS);
        world.spawns.insert(merchant);
        world
    }

    fn send(
        purchases: &mut Purchases,
        world: &mut World,
        action: Action,
    ) -> Vec<eq_network_game::command::EncodedCommand> {
        let run = testing::run(|out| {
            purchases.handle(
                &ClientCommand::Purchase(Stamp::now(9).on(PurchaseCommand::Points { action })),
                world,
                out,
            )
        });
        run.result.unwrap();
        run.sent
    }

    fn observe(
        purchases: &mut Purchases,
        world: &mut World,
        message: &Message,
    ) -> Vec<ClientEvent> {
        let run = testing::run(|out| purchases.observe(message, world, out));
        run.result.unwrap();
        run.events
    }

    fn offer(cost: u32) -> AdventureOffer {
        AdventureOffer {
            item: 42,
            name: "Offered item".to_owned(),
            cost,
            theme: 2,
        }
    }

    #[test]
    fn adventure_transactions_require_the_current_catalog_and_reported_theme_points() {
        let mut world = admitted();
        let mut purchases = Purchases::default();
        let open = Action::OpenAdventure { merchant: 42 };
        assert_eq!(send(&mut purchases, &mut world, open).len(), 1);
        assert_eq!(send(&mut purchases, &mut world, open), []);
        observe(
            &mut purchases,
            &mut world,
            &Message::PointPurchases(PointMessage::Catalog(Some(vec![offer(15)]))),
        );
        let buy = |revision, cost| Action::BuyAdventure {
            merchant: 42,
            revision,
            item: 42,
            cost,
        };
        purchases.record(&Update::AdventurePoints(Some(AdventurePoints([
            50, 10, 14, 12, 13, 14,
        ]))));
        assert_eq!(send(&mut purchases, &mut world, buy(1, 15)), []);
        purchases.record(&Update::AdventurePoints(Some(AdventurePoints([
            51, 10, 30, 12, 13, 14,
        ]))));
        assert_eq!(send(&mut purchases, &mut world, buy(2, 15)), []);
        assert_eq!(send(&mut purchases, &mut world, buy(1, 14)), []);
        assert_eq!(send(&mut purchases, &mut world, buy(1, 15)).len(), 1);
        let balance = Update::AdventurePoints(Some(AdventurePoints([36, 10, 15, 12, 13, 14])));
        observe(
            &mut purchases,
            &mut world,
            &Message::PointPurchases(PointMessage::Update(balance)),
        );
        assert!(purchases.pending.is_some());
        let events = observe(
            &mut purchases,
            &mut world,
            &Message::Event(WorldEvent::Inventory(InventoryUpdate::Set(vec![
                testing::item(22),
            ]))),
        );
        assert!(events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::PurchaseAnswer(Admitted {
                session_id: 9,
                event: PurchaseAnswer::Points {
                    update: Update::AdventureReceived(42)
                }
            }))
        )));
        assert!(purchases.pending.is_none());
    }

    #[test]
    fn a_merchant_that_sends_no_list_does_not_block_the_others_for_good() {
        let mut world = admitted();
        let mut second = testing::spawn(43, SpawnKind::Npc);
        second.class = Some(ADVENTURE_MERCHANT_CLASS);
        world.spawns.insert(second);
        let mut purchases = Purchases::default();
        let open = |merchant| Action::OpenAdventure { merchant };
        let list = Message::PointPurchases(PointMessage::Catalog(Some(vec![offer(15)])));
        let wait = |purchases: &mut Purchases, world: &mut World, seconds| {
            let later = Instant::now() + Duration::from_secs(seconds);
            let run = testing::run(|out| purchases.tick(later, world, out));
            run.result.unwrap();
            run.events
        };
        let listed = |purchases: &Purchases| purchases.catalog.as_ref().map(|list| list.merchant);
        // A closed merchant sends none, and the host hears of it.
        assert_eq!(send(&mut purchases, &mut world, open(42)).len(), 1);
        let events = wait(&mut purchases, &mut world, 6);
        assert!(events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::PurchaseAnswer(Admitted {
                session_id: 9,
                event: PurchaseAnswer::Points {
                    update: Update::NoAnswer(Action::OpenAdventure { merchant: 42 })
                }
            }))
        )));
        // The list may still come. It names no merchant, so it must not be
        // taken for another's.
        assert_eq!(send(&mut purchases, &mut world, open(43)), []);
        observe(&mut purchases, &mut world, &list);
        assert_eq!(listed(&purchases), None);
        assert_eq!(send(&mut purchases, &mut world, open(43)).len(), 1);
        observe(&mut purchases, &mut world, &list);
        assert_eq!(listed(&purchases), Some(43));
        // Where none ever comes, the others can be asked without zoning.
        assert_eq!(send(&mut purchases, &mut world, open(42)).len(), 1);
        for seconds in [6, 9, 17] {
            wait(&mut purchases, &mut world, seconds);
        }
        assert_eq!(send(&mut purchases, &mut world, open(43)).len(), 1);
        observe(&mut purchases, &mut world, &list);
        assert_eq!(listed(&purchases), Some(43));
    }

    #[test]
    fn leadership_never_spends_the_wrong_pool_and_only_the_exact_rank_answers() {
        let mut world = admitted();
        let mut purchases = Purchases::default();
        let train = Action::TrainLeadership {
            ability: 0,
            rank: 0,
            cost: 1,
        };
        assert_eq!(send(&mut purchases, &mut world, train), []);
        purchases.record(&Update::LeadershipRanks(Some([0; 32])));
        purchases.record(&Update::LeadershipPoints(Some([0, 10])));
        assert_eq!(send(&mut purchases, &mut world, train), []);
        purchases.record(&Update::LeadershipPoints(Some([5, 10])));
        assert_eq!(send(&mut purchases, &mut world, train).len(), 1);
        purchases.record(&Update::LeadershipRank {
            ability: 16,
            rank: 1,
            remaining: 5,
        });
        assert!(purchases.pending.is_some());
        purchases.record(&Update::LeadershipRank {
            ability: 0,
            rank: 1,
            remaining: 4,
        });
        assert!(purchases.pending.is_none());
        assert_eq!(purchases.leadership_points, Some([4, 5]));
        assert_eq!(send(&mut purchases, &mut world, train), []);
    }
}
