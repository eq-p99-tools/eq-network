//! Handing items to another character: asking an NPC or a player to trade,
//! the window their answer opens, and clicking Give or Trade or closing it.
//! Another player's request is taken at once, as the official client does,
//! unless a trade is already under way. The trade slots are the inventory's;
//! this feature says whether a window is open and how many of them it has,
//! and only it changes that.
mod review;
use super::{
    feature::{Feature, Handled, Out, World},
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
    reviews: review::Reviews,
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
            ..Self::default()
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
    ) -> Handled {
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
            Err(reason) => return Ok(refused(session_id, reason, out)?),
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
        // An open player trade is the server's exchange. A later spawn or
        // visibility update must not turn Accept into Cancel. Initial offers
        // and each generation's independent walked-away rule retain their checks.
        if exchange.partner == Partner::Npc
            && !world.spawns.visible(exchange.with).is_some_and(|spawn| {
                spawn.kind == SpawnKind::Npc && exchange::in_reach(position, spawn)
            })
        {
            Self::cancel(world, out)?;
            return refused(
                session_id,
                "Your trade partner is no longer within reach",
                out,
            );
        }
        out.request_or_end(&Request::AcceptTrade {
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
        out.request_or_end(&Request::CancelTrade {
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
        out.request_or_end(&Request::AnswerTrade {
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
            out.request_or_end(&Request::CancelTrade {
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

    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        if let ClientCommand::Trade(Stamped { stamp, command }) = command {
            let session_id = stamp.session_id;
            match command {
                TradeCommand::OfferObserved(offer) => {
                    self.reviews.forget();
                    if session_id != world.session_id()
                        || world.exchange.is_some()
                        || !review::can_offer(world, offer)
                    {
                        return Ok(refused(
                            session_id,
                            "Select the current partner and cursor again",
                            out,
                        )?);
                    }
                    return Self::offer(offer.with_id, session_id, world, out, out.now);
                }
                TradeCommand::Review { with_id } => {
                    let terms = (session_id == world.session_id())
                        .then(|| self.reviews.read(world, *with_id, out.now))
                        .flatten();
                    let event = match terms {
                        Some(terms) => TradeAnswer::Reviewed(Box::new(terms)),
                        None => TradeAnswer::ReviewRefused {
                            reason: "Trade terms unavailable".into(),
                        },
                    };
                    out.log
                        .send(ClientEvent::World(WorldEvent::TradeAnswer(Admitted {
                            session_id,
                            event,
                        })))?;
                    return Ok(());
                }
                TradeCommand::AcceptReviewed { with_id, review_id } => {
                    if session_id != world.session_id()
                        || !self.reviews.take(world, *with_id, *review_id, out.now)
                    {
                        out.log
                            .send(ClientEvent::World(WorldEvent::TradeAnswer(Admitted {
                                session_id,
                                event: TradeAnswer::ReviewRefused {
                                    reason: "Review the current trade again".into(),
                                },
                            })))?;
                        return Ok(());
                    }
                    return Ok(Self::accept(session_id, world, out)?);
                }
                TradeCommand::SetPolicy { .. } => (),
                TradeCommand::Offer { .. } | TradeCommand::Accept | TradeCommand::Cancel => {
                    self.reviews.forget();
                }
            }
        }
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
            }) => Ok(Self::offer(with_id, session_id, world, out, out.now)?),
            ClientCommand::Trade(Stamped {
                stamp: Stamp { session_id, .. },
                command: TradeCommand::Accept,
            }) => Ok(Self::accept(session_id, world, out)?),
            _ => Ok(Self::cancel(world, out)?),
        }
    }

    /// Withholds stale exchange news before any window or ledger sees it.
    fn explain(&mut self, message: &mut Message, world: &World, _now: Instant) {
        let Message::Event(WorldEvent::Exchange(update)) = message else {
            return;
        };
        if let ExchangeUpdate::AcceptClick { accepted, .. } = update {
            let Some(exchange) = world.exchange.filter(|exchange| {
                exchange.partner == Partner::Player && !matches!(exchange.stage, Stage::Asked(_))
            }) else {
                *message = Message::Dropped("a trade click with no trade open");
                return;
            };
            // Titanium's handler reads the flag for the current peer; the
            // routing word is not an acceptor ID. A cleared flag resets both.
            *update = if *accepted {
                ExchangeUpdate::Accepted {
                    by: u32::from(exchange.with),
                }
            } else {
                ExchangeUpdate::AcceptsReset
            };
        }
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
                | ExchangeUpdate::Withdrawn { .. }
                | ExchangeUpdate::Coins { .. } => !asked && exchange.partner == Partner::Player,
                ExchangeUpdate::AcceptsReset => !asked,
                ExchangeUpdate::Requested { .. }
                | ExchangeUpdate::Taken { .. }
                | ExchangeUpdate::AcceptClick { .. } => false,
            }
        });
        if !current {
            // EQEmu's `SendLogoutPackets` (`zone/client.cpp`) cancels a trade
            // at every departure, open or not, and Quarm echoes the player's
            // own cancel.
            *message =
                if world.exchange.is_none() && matches!(update, ExchangeUpdate::Cancelled { .. }) {
                    Message::Skipped("a trade's cancel with no trade open")
                } else {
                    Message::Dropped("trade news that fits no trade under way")
                };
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
        self.reviews.hear(event, world);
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
mod tests;
