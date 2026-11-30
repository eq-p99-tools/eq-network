//! Handing items to another character: asking an NPC or a player to trade,
//! the window their answer opens, and clicking Give or Trade or closing it.
//! Another player's request is taken at once, as the official client does,
//! unless a trade is already under way. The trade slots are the inventory's;
//! this feature says whether a window is open and how many of them it has,
//! and only it changes that.
use super::{
    feature::{Feature, Out, World},
    inventory::close_exchange,
    ClientCommand, ClientEvent,
};
use anyhow::Result;
use eq_network_game::{exchange::TradeAnswer, stamp::Admitted};
use eq_network_game::{exchange::TradeCommand, stamp::Stamp, stamp::Stamped};
use eq_network_game::{
    exchange::{self, ExchangeUpdate, Partner, PlayerTrade, Refusal},
    inventory::InventorySlot,
    message::Message,
    request::Request,
    world::{SpawnKind, WorldEvent},
};
use std::time::{Duration, Instant};

/// What lets this feature, and no other, write its part of the shared world.
pub(super) struct Owner(());

/// This feature's token for [`super::feature::Owned::write`].
const OWNER: Owner = Owner(());

/// How long an NPC has to take a request. One that is fighting never
/// answers: `EQEmu` sends no acknowledgement while it is engaged.
const ANSWER_WINDOW: Duration = Duration::from_secs(3);

/// How long another player has: their client answers on its own, but the
/// request and the answer each pass through the server.
const PLAYER_ANSWER_WINDOW: Duration = Duration::from_secs(10);

/// How far an exchange has come.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Stage {
    /// The player asked at this time, and no answer has come.
    Asked(Instant),
    /// The window is open.
    Open,
    /// The player clicked Give or Trade.
    Accepted,
}

/// A give or trade window, asked for or open.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Exchange {
    /// The other side.
    pub(super) with: u16,
    /// Who they are, which decides the window.
    pub(super) partner: Partner,
    /// How far the exchange has come.
    pub(super) stage: Stage,
}

impl Exchange {
    /// How many trade slots the window offers: none until it opens.
    pub(super) const fn trade_slots(&self) -> u8 {
        match self.stage {
            Stage::Asked(_) => 0,
            Stage::Accepted if matches!(self.partner, Partner::Npc) => 0,
            Stage::Open | Stage::Accepted => self.partner.slots(),
        }
    }
}

/// The exchange under way, if any. Every feature reads it; only this module
/// changes it.
#[derive(Debug, Default)]
pub(super) struct Exchanging(Option<Exchange>);

impl std::ops::Deref for Exchanging {
    type Target = Option<Exchange>;

    fn deref(&self) -> &Option<Exchange> {
        &self.0
    }
}

/// Lets another feature's tests start with a window open.
#[cfg(test)]
impl From<Exchange> for Exchanging {
    fn from(exchange: Exchange) -> Self {
        Self(Some(exchange))
    }
}

/// Asks other characters to trade and carries the window through to Give or
/// its closing.
#[derive(Default)]
pub(super) struct Exchanges {
    /// Titanium's active-window cancel handler uses the sender only for
    /// its message, not to decide whether the exchange ends (0x454123).
    cancel_from_any_sender: bool,
}

/// Tells the host why no window opened or why it went away.
fn refused(session_id: u64, reason: &str, out: &mut Out<'_, '_>) -> Result<()> {
    out.log
        .send(ClientEvent::World(WorldEvent::TradeAnswer(Admitted {
            session_id,
            event: TradeAnswer::Refused {
                reason: reason.into(),
            },
        })))?;
    out.log.diagnostic(format!("Trade refused: {reason}"))
}

impl Exchanges {
    pub(super) fn titanium() -> Self {
        Self {
            cancel_from_any_sender: true,
        }
    }

    /// Asks a visible character within reach, while the player holds an item
    /// or coins on the cursor to hand over.
    fn offer(
        with_id: u16,
        session_id: u64,
        world: &mut World,
        out: &mut Out<'_, '_>,
        now: Instant,
    ) -> Result<()> {
        let check = || -> std::result::Result<Partner, &'static str> {
            if world.exchange.is_some() {
                return Err("Close the open trade first");
            }
            let (own_id, position) = world.player_at().ok_or("Not in the zone yet")?;
            if with_id == own_id {
                return Err("You cannot trade with yourself");
            }
            let spawn = world
                .spawns
                .visible(with_id)
                .ok_or("There is nobody there to trade with")?;
            let partner = match spawn.kind {
                SpawnKind::Npc => Partner::Npc,
                SpawnKind::Player => Partner::Player,
                _ => return Err("There is nobody there to trade with"),
            };
            if !exchange::in_reach(position, spawn) {
                return Err("You are too far away to trade");
            }
            if !world.inventory.items().contains_key(&InventorySlot::CURSOR)
                && world.coins.cursor.is_empty()
            {
                return Err("Hold an item or coins on the cursor to hand them over");
            }
            Ok(partner)
        };
        let partner = match check() {
            Ok(checked) => checked,
            Err(reason) => return refused(session_id, reason, out),
        };
        out.request(&Request::Trade(with_id))?;
        world.exchange.write(&OWNER).0 = Some(Exchange {
            with: with_id,
            partner,
            stage: Stage::Asked(now),
        });
        Ok(())
    }

    /// Clicks Give or Trade in the open window: again after anything put in
    /// undid the click, as servers undo both sides' clicks then.
    fn accept(session_id: u64, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        let Some(exchange) =
            (*world.exchange).filter(|exchange| !matches!(exchange.stage, Stage::Asked(_)))
        else {
            return refused(session_id, "No trade window is open", out);
        };
        let Some((_, position)) = world.player_at() else {
            return refused(session_id, "No trade window is open", out);
        };
        // An NPC acts on the first click. Keep further input out of the
        // hand-in until the server ends or resets the window.
        if exchange.partner == Partner::Npc && exchange.stage == Stage::Accepted {
            return Ok(());
        }
        if !world.spawns.visible(exchange.with).is_some_and(|spawn| {
            let kind = match exchange.partner {
                Partner::Npc => SpawnKind::Npc,
                Partner::Player => SpawnKind::Player,
            };
            spawn.kind == kind && exchange::in_reach(position, spawn)
        }) {
            Self::cancel(world, out)?;
            return refused(
                session_id,
                "Your trade partner is no longer within reach",
                out,
            );
        }
        out.request(&Request::AcceptTrade {
            with: exchange.with,
        })?;
        world.exchange.write(&OWNER).0 = Some(Exchange {
            stage: Stage::Accepted,
            ..exchange
        });
        Ok(())
    }

    /// Closes the window, or withdraws a request not yet answered; what the
    /// trade slots held comes back from the server.
    fn cancel(world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        let admitted = world.player.as_ref().is_some();
        let (Some(exchange), true) = (**world.exchange, admitted) else {
            return Ok(());
        };
        out.request(&Request::CancelTrade {
            with: exchange.with,
        })?;
        world.exchange.write(&OWNER).0 = None;
        if !matches!(exchange.stage, Stage::Asked(_)) {
            close_exchange(world, true, out)?;
        }
        Ok(())
    }

    /// Takes another player's request: both windows open, and the host hears
    /// that this side's did ([`ExchangeUpdate::Taken`]). While another exchange is under way the player is busy,
    /// and the asker hears that instead.
    fn requested(from: u32, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        let (true, Ok(with)) = (world.player.is_some(), u16::try_from(from)) else {
            return out
                .log
                .diagnostic(format!("Spawn {from} asked to trade before admission"));
        };
        let refusal = trade_refusal(world, with);
        out.request(&Request::AnswerTrade {
            asker: from,
            refusal,
        })?;
        if let Some(reason) = refusal {
            return out.log.diagnostic(format!(
                "Declined a trade request from spawn {from}: {reason:?}"
            ));
        }
        world.exchange.write(&OWNER).0 = Some(Exchange {
            with,
            partner: Partner::Player,
            stage: Stage::Open,
        });
        out.log.send(ClientEvent::World(WorldEvent::Exchange(
            ExchangeUpdate::Taken { from },
        )))
    }

    /// Ends the exchange the server cancelled. `EQEmu` returns only the
    /// canceller's trade slots, so when another player closes the window this
    /// side closes it too, to get back what it put in; a generation whose
    /// close always sends the cancel sends it for an NPC too
    /// ([`exchange::WindowCloses`]).
    fn cancelled(world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        let admitted = world.player.is_some();
        let Some(exchange) = **world.exchange else {
            return Ok(());
        };
        let answers =
            exchange.partner == Partner::Player || out.wire.window_closes().cancel_for_any_partner;
        if answers && admitted {
            out.request(&Request::CancelTrade {
                with: exchange.with,
            })?;
        }
        world.exchange.write(&OWNER).0 = None;
        close_exchange(world, true, out)
    }

    /// Closes an open window whose partner has gone out of the generation's
    /// reach, as its program does, with the cancel its close sends, and
    /// tells the host it closed.
    fn walked_away(world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        let Some(beyond) = out.wire.window_closes().beyond else {
            return Ok(());
        };
        let (Some(exchange), Some((own_id, position))) = (**world.exchange, world.player_at())
        else {
            return Ok(());
        };
        let gone = matches!(exchange.stage, Stage::Open | Stage::Accepted)
            && world.spawns.visible(exchange.with).is_some_and(|spawn| {
                let distance = (position.x - spawn.position.x)
                    .hypot(position.y - spawn.position.y)
                    .hypot(position.z - spawn.position.z);
                distance.is_finite() && distance > beyond
            });
        if !gone {
            return Ok(());
        }
        Self::cancel(world, out)?;
        out.log.send(ClientEvent::World(WorldEvent::Exchange(
            ExchangeUpdate::Cancelled {
                by: u32::from(own_id),
            },
        )))
    }
}

fn trade_refusal(world: &World, asker: u16) -> Option<Refusal> {
    let Some((own, position)) = world.player_at() else {
        return Some(Refusal::Busy);
    };
    let Some(spawn) = world
        .spawns
        .visible(asker)
        .filter(|spawn| own != asker && spawn.kind == SpawnKind::Player)
    else {
        return Some(Refusal::Busy);
    };
    match world.player_trade.get() {
        PlayerTrade::NoOne => return Some(Refusal::NoOne),
        PlayerTrade::PartyOnly
            if !world
                .trade_group
                .iter()
                .any(|name| name.eq_ignore_ascii_case(&spawn.name)) =>
        {
            return Some(Refusal::PartyOnly)
        }
        PlayerTrade::Everyone | PlayerTrade::PartyOnly => (),
    }
    (world.exchange.is_some() || !exchange::in_reach(position, spawn)).then_some(Refusal::Busy)
}

impl Feature for Exchanges {
    fn capabilities(&self) -> Vec<crate::world::Capability> {
        use crate::world::Capability;
        vec![Capability::Giving]
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(command, ClientCommand::Trade(_))
    }

    fn handle(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        match *command {
            ClientCommand::Trade(Stamped {
                stamp: Stamp { session_id, .. },
                command: TradeCommand::SetPolicy { policy },
            }) => {
                if session_id == world.session_id() {
                    world.player_trade.set(policy);
                }
                Ok(())
            }
            ClientCommand::Trade(Stamped {
                stamp: Stamp { session_id, .. },
                command: TradeCommand::Offer { with_id, .. },
            }) => Self::offer(with_id, session_id, world, out, Instant::now()),
            ClientCommand::Trade(Stamped {
                stamp: Stamp { session_id, .. },
                command: TradeCommand::Accept,
            }) => Self::accept(session_id, world, out),
            _ => Self::cancel(world, out),
        }
    }

    /// Withholds stale exchange news before any window or ledger sees it.
    fn explain(&mut self, message: &mut Message, world: &World) {
        let Message::Event(WorldEvent::Exchange(update)) = message else {
            return;
        };
        if matches!(update, ExchangeUpdate::Requested { .. }) {
            return;
        }
        let current = world.exchange.is_some_and(|exchange| {
            let asked = matches!(exchange.stage, Stage::Asked(_));
            let partner = u32::from(exchange.with);
            match update {
                ExchangeUpdate::Opened { with } => asked && *with == partner,
                ExchangeUpdate::Busy { by, .. } => asked && *by == partner,
                ExchangeUpdate::Finished => exchange.stage == Stage::Accepted,
                ExchangeUpdate::Cancelled { by } => {
                    let named = *by == partner || world.own_spawn.map(u32::from) == Some(*by);
                    // Titanium 0x454123 closes any active give/trade window.
                    // The sender chooses only its feedback; keep it intact.
                    // Received item records remain the sole return authority.
                    !asked && (named || self.cancel_from_any_sender)
                }
                ExchangeUpdate::Accepted { by } => !asked && *by == partner,
                ExchangeUpdate::Offered { .. }
                | ExchangeUpdate::Unread { .. }
                | ExchangeUpdate::Withdrawn { .. }
                | ExchangeUpdate::Coins { .. } => !asked && exchange.partner == Partner::Player,
                ExchangeUpdate::AcceptsReset => !asked,
                ExchangeUpdate::Requested { .. } | ExchangeUpdate::Taken { .. } => false,
            }
        });
        if !current {
            *message = Message::Withheld;
        }
    }

    /// Withdraws a request nobody answered, and closes a window whose
    /// partner is out of reach.
    fn tick(&mut self, now: Instant, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        Self::walked_away(world, out)?;
        let unanswered = world.exchange.is_some_and(|exchange| {
            let window = match exchange.partner {
                Partner::Npc => ANSWER_WINDOW,
                Partner::Player => PLAYER_ANSWER_WINDOW,
            };
            matches!(exchange.stage, Stage::Asked(at) if now.saturating_duration_since(at) >= window)
        });
        if unanswered {
            Self::cancel(world, out)?;
            refused(
                world.session_id(),
                "Nobody answered the request to trade",
                out,
            )?;
        }
        Ok(())
    }

    /// Follows the other side's answers, and takes another player's request.
    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let Message::Event(event) = message else {
            return Ok(());
        };
        match event {
            WorldEvent::Exchange(ExchangeUpdate::Opened { with }) => {
                if let Some(exchange) = world.exchange.write(&OWNER).0.as_mut().filter(|exchange| {
                    u32::from(exchange.with) == *with && matches!(exchange.stage, Stage::Asked(_))
                }) {
                    exchange.stage = Stage::Open;
                }
            }
            WorldEvent::Exchange(ExchangeUpdate::Finished) => world.exchange.write(&OWNER).0 = None,
            WorldEvent::Exchange(ExchangeUpdate::Cancelled { .. }) => Self::cancelled(world, out)?,
            WorldEvent::Exchange(ExchangeUpdate::Busy { by, reason }) => {
                if world
                    .exchange
                    .is_some_and(|exchange| u32::from(exchange.with) == *by)
                {
                    world.exchange.write(&OWNER).0 = None;
                    if let Some(reason) = reason {
                        out.log.diagnostic(format!(
                            "Spawn {by} refused the trade, reason {reason:#04x}"
                        ))?;
                    }
                    let text = match reason {
                        Some(0x62) => "They are not accepting incoming trade requests",
                        Some(0x63) => "They accept incoming trades only from party members",
                        _ => "They are busy",
                    };
                    refused(world.session_id(), text, out)?;
                }
            }
            WorldEvent::Exchange(ExchangeUpdate::Unread { index, kind }) => {
                out.log.diagnostic(format!(
                    "Their trade slot {index} holds a kind {kind} item record, which isn't read yet"
                ))?;
            }
            // The server undid both sides' clicks.
            WorldEvent::Exchange(ExchangeUpdate::AcceptsReset) => {
                if let Some(exchange) = world
                    .exchange
                    .write(&OWNER)
                    .0
                    .as_mut()
                    .filter(|exchange| exchange.stage == Stage::Accepted)
                {
                    exchange.stage = Stage::Open;
                }
            }
            WorldEvent::Exchange(ExchangeUpdate::Requested { from }) => {
                Self::requested(*from, world, out)?;
            }
            event
                if world.owns_death(event)
                    && world
                        .exchange
                        .write(&OWNER)
                        .0
                        .take()
                        .is_some_and(|exchange| !matches!(exchange.stage, Stage::Asked(_))) =>
            {
                close_exchange(world, true, out)?;
            }
            _ => (),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    mod anonymous;
    use super::super::feature::testing;
    use super::*;
    use eq_network_game::world::Position;

    const NPC: u16 = 42;
    const PLAYER: u16 = 50;

    /// An admitted player (7) beside an NPC (42), a corpse (43) and another
    /// player (50), holding a gold coin on the cursor.
    fn beside_npc() -> World {
        let mut world = World::new(5);
        world.player.admit(testing::player(7));
        *world.own_spawn = Some(7);
        world.spawns.insert(testing::spawn(NPC, SpawnKind::Npc));
        world
            .spawns
            .insert(testing::spawn(PLAYER, SpawnKind::Player));
        world
            .spawns
            .insert(testing::spawn(43, SpawnKind::NpcCorpse));
        let mut far = testing::spawn(44, SpawnKind::Npc);
        far.position = Position {
            x: exchange::REACH + 1.0,
            ..Position::default()
        };
        world.spawns.insert(far);
        *world.coins = super::super::inventory::Ledger::from(eq_network_game::money::Wallet {
            cursor: eq_network_game::world::Coins {
                gold: 1,
                ..eq_network_game::world::Coins::default()
            },
            ..eq_network_game::money::Wallet::default()
        });
        world
    }

    fn offer(with_id: u16) -> ClientCommand {
        ClientCommand::Trade(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(TradeCommand::Offer { with_id }),
        )
    }

    fn refusals(events: &[ClientEvent]) -> Vec<String> {
        events
            .iter()
            .filter_map(|event| match event {
                ClientEvent::World(WorldEvent::TradeAnswer(Admitted {
                    event: TradeAnswer::Refused { reason, .. },
                    ..
                })) => Some(reason.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn only_a_character_in_reach_is_asked() {
        let mut exchanges = Exchanges::default();
        for with_id in [43, 44, 45] {
            let mut world = beside_npc();
            let outcome = testing::run(|out| exchanges.handle(&offer(with_id), &mut world, out));
            outcome.result.unwrap();
            assert!(outcome.sent.is_empty(), "{with_id}");
            assert_eq!(refusals(&outcome.events).len(), 1, "{with_id}");
            assert!(world.exchange.is_none());
        }
        // Nothing on the cursor, nothing to hand over.
        let mut world = beside_npc();
        *world.coins = super::super::inventory::Ledger::default();
        let outcome = testing::run(|out| exchanges.handle(&offer(NPC), &mut world, out));
        assert_eq!(
            refusals(&outcome.events),
            ["Hold an item or coins on the cursor to hand them over"]
        );
        let mut world = beside_npc();
        let outcome = testing::run(|out| exchanges.handle(&offer(NPC), &mut world, out));
        outcome.result.unwrap();
        assert_eq!(
            outcome.sent,
            [exchange::request(7, NPC).unwrap()],
            "the request names the NPC, then the player"
        );
        let exchange = world.exchange.unwrap();
        assert_eq!((exchange.with, exchange.partner), (NPC, Partner::Npc));
        assert_eq!(exchange.trade_slots(), 0, "no slots before the answer");
        // One exchange at a time.
        let outcome = testing::run(|out| exchanges.handle(&offer(NPC), &mut world, out));
        assert_eq!(refusals(&outcome.events), ["Close the open trade first"]);
    }

    /// A world beside the NPC with its give window open.
    fn giving_to_npc() -> World {
        let mut world = beside_npc();
        world.exchange.0 = Some(Exchange {
            with: NPC,
            partner: Partner::Npc,
            stage: Stage::Open,
        });
        world
    }

    #[test]
    fn the_mac_era_close_answers_the_servers_cancel_for_an_npc_too() {
        use eq_network_game::exchange::eqmac;
        let cancelled = Message::Event(WorldEvent::Exchange(ExchangeUpdate::Cancelled {
            by: u32::from(NPC),
        }));
        let mut world = giving_to_npc();
        let outcome = testing::run_on(&super::super::wire::EqMac, |out| {
            Exchanges::default().observe(&cancelled, &mut world, out)
        });
        outcome.result.unwrap();
        assert_eq!(outcome.sent, [eqmac::cancel(7, NPC).unwrap()]);
        assert!(world.exchange.is_none());
        // Titanium answers only another player's.
        let mut world = giving_to_npc();
        let outcome = testing::run(|out| Exchanges::default().observe(&cancelled, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent, []);
        assert!(world.exchange.is_none());
    }

    #[test]
    fn the_mac_era_window_closes_once_the_partner_is_out_of_reach() {
        use eq_network_game::exchange::eqmac;
        let now = Instant::now();
        let mut world = giving_to_npc();
        // At 20 the window stays open.
        let mut npc = testing::spawn(NPC, SpawnKind::Npc);
        npc.position.x = exchange::REACH;
        world.spawns.insert(npc.clone());
        let tick = |world: &mut World, wire| {
            let outcome = testing::run_on(wire, |out| Exchanges::default().tick(now, world, out));
            assert!(outcome.result.is_ok());
            outcome
        };
        let outcome = tick(&mut world, &super::super::wire::EqMac);
        assert_eq!(outcome.sent, []);
        assert!(world.exchange.is_some());
        npc.position.x = exchange::REACH + 0.5;
        world.spawns.insert(npc);
        // Titanium's trade path is unread: nothing closes.
        let outcome = tick(&mut world, &super::super::wire::Titanium);
        assert_eq!(outcome.sent, []);
        assert!(world.exchange.is_some());
        let outcome = tick(&mut world, &super::super::wire::EqMac);
        assert_eq!(outcome.sent, [eqmac::cancel(7, NPC).unwrap()]);
        assert!(world.exchange.is_none());
        assert!(matches!(
            outcome.events[..],
            [
                ClientEvent::World(WorldEvent::Inventory(
                    eq_network_game::inventory::InventoryUpdate::TradeEmptied
                )),
                ClientEvent::World(WorldEvent::Exchange(ExchangeUpdate::Cancelled { by: 7 }))
            ]
        ));
    }

    #[test]
    fn eqmac_gives_in_its_own_packets_naming_the_npc() {
        use eq_network_game::exchange::eqmac;
        let wire = &super::super::wire::EqMac;
        let mut exchanges = Exchanges::default();
        let mut world = beside_npc();
        let outcome = testing::run_on(wire, |out| exchanges.handle(&offer(NPC), &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent, [eqmac::request(7, NPC).unwrap()]);
        let opened = Message::Event(WorldEvent::Exchange(ExchangeUpdate::Opened {
            with: u32::from(NPC),
        }));
        testing::run_on(wire, |out| exchanges.observe(&opened, &mut world, out))
            .result
            .unwrap();
        let give = ClientCommand::Trade(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(TradeCommand::Accept),
        );
        let outcome = testing::run_on(wire, |out| exchanges.handle(&give, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent, [eqmac::accept(NPC).unwrap()]);
        assert_eq!(world.exchange.unwrap().stage, Stage::Accepted);
        // A record in a layout not yet read is said, and keeps the window.
        let unread = Message::Event(WorldEvent::Exchange(ExchangeUpdate::Unread {
            index: 2,
            kind: 1,
        }));
        let outcome = testing::run_on(wire, |out| exchanges.observe(&unread, &mut world, out));
        outcome.result.unwrap();
        assert!(matches!(
            &outcome.events[..],
            [ClientEvent::Diagnostic(said)] if said.contains("trade slot 2")
        ));
        assert_eq!(world.exchange.unwrap().stage, Stage::Accepted);
        // The server undoing the clicks reopens Give.
        let reset = Message::Event(WorldEvent::Exchange(ExchangeUpdate::AcceptsReset));
        testing::run_on(wire, |out| exchanges.observe(&reset, &mut world, out))
            .result
            .unwrap();
        assert_eq!(world.exchange.unwrap().stage, Stage::Open);
        let close = ClientCommand::Trade(Stamp::now(5).on(TradeCommand::Cancel));
        let outcome = testing::run_on(wire, |out| exchanges.handle(&close, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent, [eqmac::cancel(7, NPC).unwrap()]);
        assert!(world.exchange.is_none());
    }

    #[test]
    fn a_refusal_names_its_reason_and_closes_the_request() {
        let mut exchanges = Exchanges::default();
        let mut world = beside_npc();
        testing::run(|out| exchanges.handle(&offer(PLAYER), &mut world, out))
            .result
            .unwrap();
        let refused = Message::Event(WorldEvent::Exchange(ExchangeUpdate::Busy {
            by: u32::from(PLAYER),
            reason: Some(0x62),
        }));
        let outcome = testing::run(|out| exchanges.observe(&refused, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(
            refusals(&outcome.events),
            ["They are not accepting incoming trade requests"]
        );
        assert!(world.exchange.is_none());
    }

    #[test]
    fn the_npcs_answer_opens_the_window_and_give_or_closing_ends_it() {
        let mut exchanges = Exchanges::default();
        let mut world = beside_npc();
        testing::run(|out| exchanges.handle(&offer(NPC), &mut world, out))
            .result
            .unwrap();
        // Give needs an open window.
        let give = ClientCommand::Trade(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(TradeCommand::Accept),
        );
        let outcome = testing::run(|out| exchanges.handle(&give, &mut world, out));
        assert!(
            outcome.sent.is_empty(),
            "no Give before the window opens, sent {:?}",
            outcome.sent
        );
        assert_eq!(refusals(&outcome.events), ["No trade window is open"]);
        // Someone else's answer opens nothing.
        let opened = |with| Message::Event(WorldEvent::Exchange(ExchangeUpdate::Opened { with }));
        testing::run(|out| exchanges.observe(&opened(99), &mut world, out))
            .result
            .unwrap();
        assert_eq!(world.exchange.unwrap().trade_slots(), 0);
        testing::run(|out| exchanges.observe(&opened(u32::from(NPC)), &mut world, out))
            .result
            .unwrap();
        assert_eq!(world.exchange.unwrap().trade_slots(), 4);
        let outcome = testing::run(|out| exchanges.handle(&give, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent, [exchange::accept(7).unwrap()]);
        assert_eq!(outcome.sent[0].opcode, 0x0065);
        assert_eq!(outcome.sent[0].body, [7, 0, 0, 0, 1, 0, 0, 0]);
        assert_eq!(world.exchange.unwrap().stage, Stage::Accepted);
        let finished = Message::Event(WorldEvent::Exchange(ExchangeUpdate::Finished));
        testing::run(|out| exchanges.observe(&finished, &mut world, out))
            .result
            .unwrap();
        assert!(world.exchange.is_none());
        // Closing a window sends the cancel; with none open it sends nothing.
        testing::run(|out| exchanges.handle(&offer(NPC), &mut world, out))
            .result
            .unwrap();
        let close = ClientCommand::Trade(Stamp::now(5).on(TradeCommand::Cancel));
        let outcome = testing::run(|out| exchanges.handle(&close, &mut world, out));
        assert_eq!(outcome.sent, [exchange::cancel(7).unwrap()]);
        assert!(world.exchange.is_none());
        let outcome = testing::run(|out| exchanges.handle(&close, &mut world, out));
        assert!(
            outcome.sent.is_empty(),
            "nothing to close, sent {:?}",
            outcome.sent
        );
    }

    fn news(update: ExchangeUpdate) -> Message {
        Message::Event(WorldEvent::Exchange(update))
    }

    #[test]
    fn another_players_request_opens_the_window_unless_a_trade_is_under_way() {
        let mut exchanges = Exchanges::default();
        let mut world = beside_npc();
        let asked = |from| news(ExchangeUpdate::Requested { from });
        let outcome =
            testing::run(|out| exchanges.observe(&asked(u32::from(PLAYER)), &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent, [exchange::acknowledge(7, 50).unwrap()]);
        assert!(matches!(
            outcome.events[..],
            [ClientEvent::World(WorldEvent::Exchange(
                ExchangeUpdate::Taken { from: 50 }
            ))]
        ));
        let exchange = world.exchange.unwrap();
        assert_eq!((exchange.with, exchange.partner), (PLAYER, Partner::Player));
        assert_eq!(exchange.trade_slots(), 8);
        // A second request while this one is open hears that the player is busy.
        let outcome = testing::run(|out| exchanges.observe(&asked(51), &mut world, out));
        assert_eq!(outcome.sent, [exchange::busy(7, 51).unwrap()]);
        assert_eq!(world.exchange.unwrap().with, PLAYER);
        // Trade may be clicked again once something put in undid the click.
        let trade = ClientCommand::Trade(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(TradeCommand::Accept),
        );
        for _ in 0..2 {
            let outcome = testing::run(|out| exchanges.handle(&trade, &mut world, out));
            assert_eq!(outcome.sent, [exchange::accept(7).unwrap()]);
        }
    }

    #[test]
    fn incoming_trade_selection_precedes_ack_and_preserves_normal_custody() {
        let mut world = beside_npc();
        let mut exchanges = Exchanges::titanium();
        let request = news(ExchangeUpdate::Requested {
            from: u32::from(PLAYER),
        });
        let set = |session_id, policy| {
            ClientCommand::Trade(Stamp::now(session_id).on(TradeCommand::SetPolicy { policy }))
        };
        testing::run(|out| exchanges.handle(&set(5, PlayerTrade::NoOne), &mut world, out))
            .result
            .unwrap();
        testing::run(|out| exchanges.handle(&set(4, PlayerTrade::Everyone), &mut world, out))
            .result
            .unwrap();
        let declined = testing::run(|out| exchanges.observe(&request, &mut world, out));
        assert_eq!(
            declined.sent,
            [exchange::refuse(7, u32::from(PLAYER), Refusal::NoOne).unwrap()]
        );
        assert!(world.exchange.is_none());
        assert_eq!(declined.sent[0].body[8], 0x62);

        testing::run(|out| exchanges.handle(&set(5, PlayerTrade::PartyOnly), &mut world, out))
            .result
            .unwrap();
        let declined = testing::run(|out| exchanges.observe(&request, &mut world, out));
        assert_eq!(declined.sent[0].body[8], 0x63);
        assert!(world.exchange.is_none());

        let name = world
            .spawns
            .visible(PLAYER)
            .unwrap()
            .name
            .to_ascii_lowercase();
        world.trade_group.push(name);
        let allowed = testing::run(|out| exchanges.observe(&request, &mut world, out));
        assert_eq!(
            allowed.sent,
            [exchange::acknowledge(7, u32::from(PLAYER)).unwrap()]
        );
        assert!(world.exchange.is_some());
    }

    #[test]
    fn a_player_who_closes_the_window_gets_their_items_back_and_so_does_this_side() {
        let mut exchanges = Exchanges::default();
        let mut world = beside_npc();
        testing::run(|out| {
            exchanges.observe(
                &news(ExchangeUpdate::Requested {
                    from: u32::from(PLAYER),
                }),
                &mut world,
                out,
            )
        })
        .result
        .unwrap();
        // `EQEmu` forwards the other player's cancel with this player's ID.
        let cancelled = news(ExchangeUpdate::Cancelled { by: 7 });
        let outcome = testing::run(|out| exchanges.observe(&cancelled, &mut world, out));
        assert_eq!(outcome.sent, [exchange::cancel(7).unwrap()]);
        assert!(world.exchange.is_none());
        // The cancel that comes back for that one asks nothing more.
        let outcome = testing::run(|out| exchanges.observe(&cancelled, &mut world, out));
        assert!(
            outcome.sent.is_empty(),
            "nothing to close, sent {:?}",
            outcome.sent
        );
        // An NPC's echo of the player's own cancel needs no answer either.
        testing::run(|out| exchanges.handle(&offer(NPC), &mut world, out))
            .result
            .unwrap();
        testing::run(|out| {
            exchanges.observe(
                &news(ExchangeUpdate::Opened {
                    with: u32::from(NPC),
                }),
                &mut world,
                out,
            )
        })
        .result
        .unwrap();
        let outcome = testing::run(|out| {
            exchanges.observe(
                &news(ExchangeUpdate::Cancelled { by: u32::from(NPC) }),
                &mut world,
                out,
            )
        });
        assert!(
            outcome.sent.is_empty(),
            "the NPC returned the items, sent {:?}",
            outcome.sent
        );
        assert!(world.exchange.is_none());
    }

    /// Quarm echoes the player's own cancel back to them with their own ID
    /// at +0 when the partner is a player, and with the NPC's when it is an
    /// NPC (fc75fcf `Handle_OP_CancelTrade`); a second cancel, which the
    /// `EQMac` program sends, is echoed with their own ID too. The window
    /// is already closed, so each echo is withheld: the host hears no
    /// cancel of anyone's, and no second cancel goes out (checklist 6.576).
    #[test]
    fn quarms_echo_of_the_players_own_cancel_closes_quietly() {
        use eq_network_game::exchange::eqmac;
        let wire = super::super::servers::server_type(crate::client::ServerProtocol::Quarm).wire();
        let close = ClientCommand::Trade(Stamp::now(5).on(TradeCommand::Cancel));
        for (partner, with, echoes) in [
            (Partner::Player, PLAYER, [7, 7]),
            (Partner::Npc, NPC, [u32::from(NPC), 7]),
        ] {
            let mut world = beside_npc();
            world.exchange.0 = Some(Exchange {
                with,
                partner,
                stage: Stage::Open,
            });
            let outcome = testing::run_on(wire, |out| {
                Exchanges::default().handle(&close, &mut world, out)
            });
            outcome.result.unwrap();
            assert_eq!(outcome.sent, [eqmac::cancel(7, with).unwrap()]);
            assert!(world.exchange.is_none());
            for by in echoes {
                let mut echo = news(ExchangeUpdate::Cancelled { by });
                Exchanges::default().explain(&mut echo, &world);
                assert!(
                    matches!(echo, Message::Withheld),
                    "echo {by} reached the host"
                );
                let outcome = testing::run_on(wire, |out| {
                    Exchanges::default().observe(&echo, &mut world, out)
                });
                outcome.result.unwrap();
                assert_eq!(outcome.sent, [], "answered echo {by}");
                assert!(outcome.events.is_empty(), "told {:?}", outcome.events);
            }
        }
    }

    #[test]
    fn stale_exchange_updates_are_withheld_from_belongings_and_host() {
        use eq_network_game::money::Coin;
        let mut world = giving_to_npc();
        for update in [
            ExchangeUpdate::Cancelled { by: 99 },
            ExchangeUpdate::Busy {
                by: u32::from(NPC),
                reason: None,
            },
            ExchangeUpdate::Opened {
                with: u32::from(NPC),
            },
            ExchangeUpdate::Coins {
                coin: Coin::Gold,
                amount: 3,
            },
            ExchangeUpdate::Finished,
        ] {
            let mut message = news(update);
            Exchanges::default().explain(&mut message, &world);
            assert!(matches!(message, Message::Withheld));
        }
        world.exchange.0.as_mut().unwrap().stage = Stage::Accepted;
        let mut message = news(ExchangeUpdate::Finished);
        Exchanges::default().explain(&mut message, &world);
        assert!(matches!(
            message,
            Message::Event(WorldEvent::Exchange(ExchangeUpdate::Finished))
        ));
    }

    #[test]
    fn an_npc_accept_is_sent_once_and_disables_new_trade_inputs() {
        let mut world = giving_to_npc();
        let give = ClientCommand::Trade(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(TradeCommand::Accept),
        );
        let first = testing::run(|out| Exchanges::default().handle(&give, &mut world, out));
        first.result.unwrap();
        assert_eq!(first.sent, [exchange::accept(7).unwrap()]);
        assert_eq!(world.exchange.unwrap().trade_slots(), 0);
        let repeat = testing::run(|out| Exchanges::default().handle(&give, &mut world, out));
        repeat.result.unwrap();
        assert_eq!(
            repeat.sent,
            [] as [eq_network_game::command::EncodedCommand; 0]
        );
    }

    #[test]
    fn an_unanswered_request_is_withdrawn() {
        let mut exchanges = Exchanges::default();
        let mut world = beside_npc();
        testing::run(|out| exchanges.handle(&offer(NPC), &mut world, out))
            .result
            .unwrap();
        let Some(Exchange {
            stage: Stage::Asked(at),
            ..
        }) = **world.exchange
        else {
            panic!("asked");
        };
        let outcome = testing::run(|out| exchanges.tick(at + ANSWER_WINDOW / 2, &mut world, out));
        assert!(outcome.events.is_empty());
        let outcome = testing::run(|out| exchanges.tick(at + ANSWER_WINDOW, &mut world, out));
        assert_eq!(
            refusals(&outcome.events),
            ["Nobody answered the request to trade"]
        );
        assert!(world.exchange.is_none());
        // Another player's client answers through the server, so it has longer.
        testing::run(|out| exchanges.handle(&offer(PLAYER), &mut world, out))
            .result
            .unwrap();
        let Some(Exchange {
            stage: Stage::Asked(at),
            partner: Partner::Player,
            ..
        }) = **world.exchange
        else {
            panic!("asked a player");
        };
        let outcome = testing::run(|out| exchanges.tick(at + ANSWER_WINDOW, &mut world, out));
        assert!(outcome.events.is_empty());
        testing::run(|out| exchanges.tick(at + PLAYER_ANSWER_WINDOW, &mut world, out))
            .result
            .unwrap();
        assert!(world.exchange.is_none());
    }
}
