//! The Bazaar on stock `EQEmu`: the player's search and welcome request,
//! and the server's answers (6.550), and the player's browse of one
//! trader's wares (6.558), read only. Nothing here buys or turns trader
//! mode on.
//!
//! `EQEmu` searches the traders of the player's own zone and instance
//! (`Bazaar::GetSearchResults`, `Local_Scope`), so a search outside the
//! Bazaar finds nothing; where the official client lets the player search
//! is not read yet (R49-42), so the session sends one only in the Bazaar.
//! One search or welcome request is in flight at a time, and the next waits
//! out a floor after the last was sent (ours, inferred), since each costs
//! the server a database search. An answer nobody asked for is withheld and
//! told as a gap, by its opcode and length alone: its rows list other
//! players' sales.
//!
//! A browse ([`Browsing`]) clicks only a player whose trader sign the
//! session saw go on, or whom a search answer named as a trader, within
//! reach, with no merchant or other browse open, one click at a time. The
//! server does not check that the player clicked is a trader, and records
//! the player as their one customer until the browse ends
//! (`Client::Handle_OP_TraderShop`, `Client::WithCustomer`), so every
//! browse the session closes itself sends its end, and an approval that
//! comes after its click stopped waiting is ended too.
//!
//! The Mac-era search (6.580) is the same feature over TAKP's and Quarm's
//! own records ([`bazaar::eqmac`]): their handler answers each result in a
//! packet of its own, then the end, so the host hears one
//! [`BazaarEvent::Results`] per row before [`BazaarEvent::SearchDone`], and
//! rows past [`bazaar::MOST_ROWS`] are withheld and told as a gap. Neither
//! server refuses a search from outside the Bazaar: its
//! `Client::Handle_OP_BazaarSearch` builds a "Bazaar Search hack" note when
//! the zone is not 151 (`Zones::BAZAAR`) and answers all the same. The
//! session sends one only in zone 151 there too, our own stricter rule,
//! taken because the servers flag it.
//!
//! Offered on TAKP and Quarm from their source, not live yet (6.580a).
//! Stock `EQEmu` stages search only on endpoint-constrained `local_only`
//! sessions for its still-owed attended row (6.550a). Ordinary sessions and
//! trader browsing remain unlisted until their live rows pass (6.558a).
#![cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "trader browsing is offered on stock EQEmu once row 6.558a passes"
    )
)]
use super::{
    actions::Resource,
    feature::{Feature, Handled, Out, Refused, World},
    ClientCommand, ClientEvent,
};
use anyhow::Result;
use eq_network_game::bazaar::BazaarCommand;
use eq_network_game::{
    bazaar::{self, BazaarEvent},
    merchant::MerchantUpdate,
    message::Message,
    reach::Reach,
    request::Request,
    world::{SpawnKind, WorldEvent},
};
use eq_network_game::{merchant::MerchantCommand, stamp::Stamped};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

/// How long a search or welcome request waits for its answer before
/// another may go (inferred: `EQEmu` always ends a search, so this only
/// frees one whose end was lost).
const WAIT: Duration = Duration::from_secs(10);

/// Why an item taken off a trader's list is dropped.
const NOT_LISTED: &str = "a trader's item gone that was not listed";

/// The least time between one search or welcome request and the next
/// (ours, inferred).
const FLOOR: Duration = Duration::from_secs(2);

/// What the session is waiting to hear.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Asked {
    Search,
    Welcome,
}

/// A generation's search and answer records, by what the session needs
/// of them: the opcode they share, and the lengths it tells gaps by.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Records {
    /// The search's and every answer's opcode.
    opcode: u16,
    /// One result row's length.
    row: usize,
    /// The end's length, which the welcome shares.
    end: usize,
}

/// Titanium's ([`bazaar::search`], [`bazaar::answer`]).
const TITANIUM: Records = Records {
    opcode: bazaar::SEARCH_OPCODE,
    row: bazaar::ROW_LENGTH,
    end: bazaar::WELCOME_LENGTH,
};

/// The Mac era's ([`bazaar::eqmac`]).
const EQMAC: Records = Records {
    opcode: bazaar::eqmac::SEARCH_OPCODE,
    row: bazaar::eqmac::ROW_LENGTH,
    end: bazaar::eqmac::DONE_LENGTH,
};

/// Why a gap the Bazaar tells was not passed on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Unpassed {
    /// An answer nobody asked for.
    Unasked,
    /// A result row past [`bazaar::MOST_ROWS`] in one search.
    PastMost,
}

/// The Bazaar's search and welcome request.
pub(super) struct Bazaar {
    /// The generation's records.
    records: Records,
    /// The request in flight, and when it went.
    asked: Option<(Asked, Instant)>,
    /// The rows the search in flight has passed on.
    rows: usize,
    /// When the last request went.
    sent: Option<Instant>,
    /// The length of each answer not passed on, and why, to tell as gaps.
    unasked: Vec<(usize, Unpassed)>,
}

impl Bazaar {
    /// Over Titanium's records, as stock `EQEmu` speaks them.
    pub(super) const fn titanium() -> Self {
        Self::over(TITANIUM)
    }

    /// Over the Mac era's records, as TAKP and Quarm speak them.
    pub(super) const fn eqmac() -> Self {
        Self::over(EQMAC)
    }

    const fn over(records: Records) -> Self {
        Self {
            records,
            asked: None,
            rows: 0,
            sent: None,
            unasked: Vec::new(),
        }
    }

    fn waiting(&self, now: Instant) -> Option<Asked> {
        self.asked
            .filter(|(_, at)| now.saturating_duration_since(*at) < WAIT)
            .map(|(asked, _)| asked)
    }
}

impl Feature for Bazaar {
    fn capabilities(&self) -> Vec<crate::world::Capability> {
        vec![crate::world::Capability::BazaarSearching]
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(
            command,
            ClientCommand::Bazaar(Stamped {
                command: BazaarCommand::Search { .. } | BazaarCommand::Welcome,
                ..
            })
        )
    }

    /// A new admission forgets any request in flight.
    fn admitted(&mut self, _world: &mut World, _out: &mut Out<'_, '_>) -> Result<()> {
        self.asked = None;
        Ok(())
    }

    fn explain(&mut self, message: &mut Message, _world: &World, now: Instant) {
        let Message::Event(WorldEvent::Bazaar(event)) = message else {
            if matches!(
                message,
                Message::ZoneOffer(_) | Message::ZoneAnswer(_) | Message::Handoff(_)
            ) {
                self.asked = None;
            }
            return;
        };
        let Some(length) = length(event, self.records) else {
            // A browse's, which [`Browsing`] keeps.
            return;
        };
        let waiting = self.waiting(now);
        match (event, waiting) {
            (BazaarEvent::Results(rows), Some(Asked::Search)) => {
                if self.rows + rows.len() > bazaar::MOST_ROWS {
                    self.unasked.push((length, Unpassed::PastMost));
                    *message = Message::Withheld;
                } else {
                    self.rows += rows.len();
                }
            }
            (BazaarEvent::SearchDone, Some(Asked::Search))
            | (BazaarEvent::Welcome { .. }, Some(Asked::Welcome)) => self.asked = None,
            _ => {
                self.unasked.push((length, Unpassed::Unasked));
                *message = Message::Withheld;
            }
        }
    }

    fn tick(&mut self, _now: Instant, _world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        for (length, why) in self.unasked.drain(..) {
            let reason = match why {
                Unpassed::Unasked => "a bazaar answer no request asked for",
                Unpassed::PastMost => "a bazaar result past the most one search lists",
            };
            out.log.gap_unsampled(
                self.records.opcode,
                Some("OP_BazaarSearch"),
                length,
                crate::client::GapKind::Unread {
                    reason: reason.to_owned(),
                },
            )?;
        }
        Ok(())
    }

    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        let now = out.now;
        let (request, asked) = match command {
            ClientCommand::Bazaar(Stamped {
                command: BazaarCommand::Search { criteria, .. },
                ..
            }) => (Request::BazaarSearch(criteria.clone()), Asked::Search),
            ClientCommand::Bazaar(Stamped {
                command: BazaarCommand::Welcome,
                ..
            }) => (Request::BazaarWelcome, Asked::Welcome),
            _ => return Ok(()),
        };
        if world.zone.0 != bazaar::ZONE_ID {
            return Err(Refused::because("You can search only in the Bazaar.").into());
        }
        if self.waiting(now).is_some() {
            return Err(Refused::because("Wait for the last search to finish.").into());
        }
        if self
            .sent
            .is_some_and(|sent| now.saturating_duration_since(sent) < FLOOR)
        {
            return Err(Refused::because("Wait a moment before searching again.").into());
        }
        send(&request, "search", out)?;
        self.asked = Some((asked, now));
        self.rows = 0;
        self.sent = Some(now);
        Ok(())
    }
}

/// Sends a request, refusing one the generation cannot carry in the
/// session's words with the whole of the codec's reason. A connection that
/// fails ends the session and is not a refusal.
fn send(request: &Request, what: &str, out: &mut Out<'_, '_>) -> Handled {
    let packet = out
        .wire
        .encode(request, out.sender)
        .map_err(|error| Refused::because(format!("Cannot {what}: {error:#}.")))?;
    Ok(out.send(&packet)?)
}

/// The length of the record a search's answer came in, in the generation's
/// `records`; `None` for a browse's event.
fn length(event: &BazaarEvent, records: Records) -> Option<usize> {
    match event {
        BazaarEvent::Results(rows) => Some(rows.len() * records.row),
        BazaarEvent::SearchDone | BazaarEvent::Welcome { .. } => Some(records.end),
        BazaarEvent::Admitted { .. }
        | BazaarEvent::TraderSign { .. }
        | BazaarEvent::ShopEnded
        | BazaarEvent::Listed(_)
        | BazaarEvent::Delisted { .. }
        | BazaarEvent::BrowseEnded { .. } => None,
    }
}

/// How long a click on a trader waits for the server's admission (ours,
/// inferred: `EQEmu` answers every click on a player in the zone at once).
const CLICK_WAIT: Duration = Duration::from_secs(10);
/// The least time between one click on a trader and the next (ours,
/// inferred), since each records the player as a customer.
const CLICK_FLOOR: Duration = Duration::from_secs(1);
/// How many clicks that stopped waiting are kept, so a late approval of
/// any of them is ended.
const MOST_LAPSED: usize = 8;
/// The reach a click on a trader takes where the generation's merchant
/// reach is unread: 20 in 3-D, as TAKP's program reaches merchants and
/// trader shops alike (inferred for Titanium, R49-42 d). `EQEmu` checks
/// no distance on the click.
const INFERRED_REACH: Reach = Reach {
    distance: 20.0,
    flat: false,
    inclusive: true,
};

/// An open browse of one trader.
#[derive(Debug)]
struct Browse {
    /// The trader.
    trader: u16,
    /// Each item on their list by serial: its price and count, which a
    /// later buy must send exactly.
    list: BTreeMap<u32, (u32, u32)>,
}

/// What the session owes the server or the host once it may send.
#[derive(Debug, PartialEq)]
enum Owed {
    /// The end of a browse the session closed, or of a late approval.
    End(u16),
    /// A browse is over: tell the host.
    Ended(u16),
    /// A gap, by its opcode, name, length and why.
    Gap(u16, &'static str, usize, &'static str),
}

/// Browsing a trader's wares in the Bazaar (6.558).
#[derive(Default)]
pub(super) struct Browsing {
    /// The players the session knows trade now: their sign went on, or a
    /// search named them. Only spawns the session knows, and cleared on
    /// despawn and zoning.
    traders: BTreeSet<u16>,
    /// The click in flight: the trader and when it went.
    click: Option<(u16, Instant)>,
    /// When the last click went.
    clicked: Option<Instant>,
    /// Clicks that stopped waiting, newest last.
    lapsed: Vec<u16>,
    /// The browse open.
    browse: Option<Browse>,
    /// The merchant whose window the server opened, as the session last
    /// heard.
    merchant: Option<u16>,
    /// When the player last asked a merchant to open, until the server
    /// answers.
    shop_asked: Option<Instant>,
    /// The run of merchant item packets after an approval no browse took,
    /// which are that trader's list: withheld, told once as a gap.
    discarding: Option<bool>,
    /// What the session owes, in order.
    owed: Vec<Owed>,
}

impl Browsing {
    fn waiting(&self, now: Instant) -> Option<u16> {
        self.click
            .filter(|(_, at)| now.saturating_duration_since(*at) < CLICK_WAIT)
            .map(|(trader, _)| trader)
    }

    /// Moves a click that stopped waiting to the lapsed.
    fn lapse(&mut self, now: Instant) {
        if self
            .click
            .is_some_and(|(_, at)| now.saturating_duration_since(at) >= CLICK_WAIT)
        {
            self.give_up_click();
        }
    }

    /// Stops waiting for the click in flight, keeping it as lapsed.
    fn give_up_click(&mut self) {
        if let Some((trader, _)) = self.click.take() {
            self.lapsed.retain(|lapsed| *lapsed != trader);
            self.lapsed.push(trader);
            if self.lapsed.len() > MOST_LAPSED {
                self.lapsed.remove(0);
            }
        }
    }

    /// Forgets everything the zone kept, at a new admission: the server
    /// forgets the customer with the zone, so nothing is sent (inferred).
    fn forget(&mut self) {
        if let Some(browse) = self.browse.take() {
            self.owed.push(Owed::Ended(browse.trader));
        }
        self.traders.clear();
        self.click = None;
        self.lapsed.clear();
        self.merchant = None;
        self.shop_asked = None;
        self.discarding = None;
    }

    /// The server offers or answers a zone change, or hands the player
    /// over: an open browse is ended while this zone's connection can still
    /// carry the end, since a refused change keeps the player here as the
    /// trader's customer, and a click in flight is kept as lapsed, so its
    /// late approval is still ended.
    fn leaving(&mut self) {
        if let Some(trader) = self.browse.as_ref().map(|browse| browse.trader) {
            self.close(trader, true);
        }
        self.give_up_click();
    }

    /// Whether the player's request to open a merchant still waits for
    /// the server (inferred: as long as a click waits for a trader).
    fn shop_waiting(&self, now: Instant) -> bool {
        self.shop_asked
            .is_some_and(|asked| now.saturating_duration_since(asked) < CLICK_WAIT)
    }

    /// Closes the open browse of `trader`: with its end when the session
    /// closes it, without when the server or the trader did.
    fn close(&mut self, trader: u16, send_end: bool) {
        if self
            .browse
            .as_ref()
            .is_some_and(|browse| browse.trader == trader)
        {
            self.browse = None;
            if send_end {
                self.owed.push(Owed::End(trader));
            }
            self.owed.push(Owed::Ended(trader));
        }
    }

    /// A trader left: their sign went off or they despawned.
    fn trader_left(&mut self, spawn: u16) {
        self.traders.remove(&spawn);
        self.close(spawn, false);
    }

    fn admitted_answer(
        &mut self,
        trader: u16,
        approved: bool,
        message: &mut Message,
        now: Instant,
    ) {
        self.lapse(now);
        if self.waiting(now) == Some(trader) {
            self.click = None;
            if approved {
                self.browse = Some(Browse {
                    trader,
                    list: BTreeMap::new(),
                });
            }
        } else if let Some(at) = self.lapsed.iter().position(|lapsed| *lapsed == trader) {
            // A late answer: an approval recorded the player as the
            // trader's customer, so it is ended at once, and the list the
            // server sends after it is withheld.
            self.lapsed.remove(at);
            if approved {
                self.owed.push(Owed::End(trader));
                self.discarding = Some(false);
            }
            *message = Message::Withheld;
        } else {
            self.owed.push(Owed::Gap(
                bazaar::BROWSE_OPCODE,
                "OP_TraderShop",
                bazaar::BROWSE_LENGTH,
                "a trader's admission no click asked for",
            ));
            if approved {
                self.discarding = Some(false);
            }
            *message = Message::Withheld;
        }
    }

    /// An item packet while browsing: an entry of the trader's list.
    fn listed(
        &mut self,
        serial: Option<u32>,
        length: usize,
        item: &Result<Box<eq_network_game::merchant::MerchantItem>, String>,
    ) -> Message {
        let Some(browse) = self.browse.as_mut() else {
            return Message::Dropped("a trader's item with no browse open");
        };
        let trader = browse.trader;
        let (Some(serial), Ok(item)) = (serial, item) else {
            // Never keep a half list a buy could use.
            self.owed.push(Owed::Gap(
                eq_network_game::merchant::ITEM_PACKET_OPCODE,
                "OP_ItemPacket",
                length,
                "a trader's item that could not be read",
            ));
            self.close(trader, true);
            return Message::Withheld;
        };
        if item.price == 0 {
            return if browse.list.remove(&serial).is_some() {
                Message::Event(WorldEvent::Bazaar(BazaarEvent::Delisted { trader, serial }))
            } else {
                Message::Dropped(NOT_LISTED)
            };
        }
        if !browse.list.contains_key(&serial) && browse.list.len() >= bazaar::MOST_LISTED {
            self.owed.push(Owed::Gap(
                eq_network_game::merchant::ITEM_PACKET_OPCODE,
                "OP_ItemPacket",
                length,
                "a trader's list past the most a trader lists",
            ));
            self.close(trader, true);
            return Message::Withheld;
        }
        browse.list.insert(serial, (item.price, item.quantity));
        Message::Event(WorldEvent::Bazaar(BazaarEvent::Listed(Box::new(
            bazaar::TraderListing {
                trader,
                serial,
                price: item.price,
                count: item.quantity,
                item: item.item.clone(),
            },
        ))))
    }

    /// Pays what the session owes.
    fn pay(&mut self, out: &mut Out<'_, '_>) -> Result<()> {
        for owed in std::mem::take(&mut self.owed) {
            match owed {
                Owed::End(trader) => out.request_or_end(&Request::EndBrowse(trader))?,
                Owed::Ended(trader) => out.log.send(ClientEvent::World(WorldEvent::Bazaar(
                    BazaarEvent::BrowseEnded { trader },
                )))?,
                Owed::Gap(opcode, name, length, reason) => out.log.gap_unsampled(
                    opcode,
                    Some(name),
                    length,
                    crate::client::GapKind::Unread {
                        reason: reason.to_owned(),
                    },
                )?,
            }
        }
        Ok(())
    }

    fn refusal(
        &self,
        trader: u16,
        world: &World,
        out: &Out<'_, '_>,
        now: Instant,
    ) -> Option<&'static str> {
        if world.zone.0 != bazaar::ZONE_ID {
            return Some("You can browse traders only in the Bazaar.");
        }
        let Some(spawn) = world
            .visible_spawn(trader)
            .filter(|spawn| spawn.kind == SpawnKind::Player && self.traders.contains(&trader))
        else {
            return Some("That player is not a trader.");
        };
        let reach = out.wire.reaches().merchants.unwrap_or(INFERRED_REACH);
        if !world
            .player_at()
            .is_some_and(|(_, position)| reach.admits(position, spawn.position))
        {
            return Some("That trader is too far away.");
        }
        if self.browse.is_some() {
            return Some("Close the trader's window first.");
        }
        if self.merchant.is_some() {
            return Some("Close the merchant's window first.");
        }
        if self.shop_waiting(now) {
            return Some("Wait for the merchant to answer.");
        }
        if self.waiting(now).is_some() {
            return Some("Wait for the trader to answer.");
        }
        if self
            .clicked
            .is_some_and(|clicked| now.saturating_duration_since(clicked) < CLICK_FLOOR)
        {
            return Some("Wait a moment before clicking again.");
        }
        None
    }
}

impl Feature for Browsing {
    fn capabilities(&self) -> Vec<crate::world::Capability> {
        vec![crate::world::Capability::BazaarBrowsing]
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(
            command,
            ClientCommand::Bazaar(Stamped {
                command: BazaarCommand::Browse { .. } | BazaarCommand::EndBrowse,
                ..
            })
        )
    }

    /// A merchant may not open over a browse or a click in flight, as the
    /// trader's list and a merchant's come in the same packets.
    fn holds(&self, _world: &World, now: Instant) -> Vec<(Resource, &'static str)> {
        if self.browse.is_some() || self.waiting(now).is_some() {
            vec![(Resource::Shopping, "Close the trader's window first")]
        } else {
            Vec::new()
        }
    }

    /// A request to open a merchant waits for its answer before a click on
    /// a trader may go, as their lists come in the same packets; a close
    /// asks for nothing.
    fn notice(
        &mut self,
        command: &ClientCommand,
        _world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if let ClientCommand::Merchant(Stamped {
            command: MerchantCommand::Shop { open, .. },
            ..
        }) = command
        {
            self.shop_asked = open.then_some(out.now);
        }
        Ok(())
    }

    /// A new admission forgets the zone's browse, traders and clicks.
    fn admitted(&mut self, _world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        self.forget();
        self.pay(out)
    }

    fn explain(&mut self, message: &mut Message, world: &World, now: Instant) {
        if let Message::MerchantView { length, .. } = message {
            if let Some(told) = self.discarding.as_mut() {
                if !*told {
                    *told = true;
                    self.owed.push(Owed::Gap(
                        eq_network_game::merchant::ITEM_PACKET_OPCODE,
                        "OP_ItemPacket",
                        *length,
                        "a trader's list after an approval no browse took",
                    ));
                }
                *message = Message::Withheld;
                return;
            }
        } else {
            // Anything else ends the run of that trader's items.
            self.discarding = None;
        }
        match message {
            Message::ZoneOffer(_) | Message::ZoneAnswer(_) | Message::Handoff(_) => self.leaving(),
            Message::Event(WorldEvent::Bazaar(event)) => match event {
                BazaarEvent::TraderSign { spawn, on: true } => {
                    if world
                        .spawns
                        .get(*spawn)
                        .is_some_and(|known| known.kind == SpawnKind::Player)
                    {
                        self.traders.insert(*spawn);
                    }
                }
                BazaarEvent::TraderSign { spawn, on: false } => self.trader_left(*spawn),
                BazaarEvent::Results(rows) => {
                    // The server's word that each trades now, in this zone
                    // (`Local_Scope`; inferred as the program's own).
                    for trader in rows.iter().filter_map(|row| row.trader) {
                        if world
                            .spawns
                            .get(trader)
                            .is_some_and(|known| known.kind == SpawnKind::Player)
                        {
                            self.traders.insert(trader);
                        }
                    }
                }
                BazaarEvent::Admitted { trader, approved } => {
                    let (trader, approved) = (*trader, *approved);
                    self.admitted_answer(trader, approved, message, now);
                }
                BazaarEvent::ShopEnded => {
                    if let Some(trader) = self.browse.as_ref().map(|browse| browse.trader) {
                        // The trader left trader mode, and the server freed
                        // them.
                        self.close(trader, false);
                    } else {
                        self.owed.push(Owed::Gap(
                            bazaar::SHOP_END_OPCODE,
                            "OP_ShopEnd",
                            0,
                            "a shop's end with no browse open",
                        ));
                    }
                    *message = Message::Withheld;
                }
                BazaarEvent::SearchDone
                | BazaarEvent::Welcome { .. }
                | BazaarEvent::Listed(_)
                | BazaarEvent::Delisted { .. }
                | BazaarEvent::BrowseEnded { .. } => {}
            },
            Message::MerchantView {
                serial,
                length,
                item,
            } if self.browse.is_some() => {
                *message = self.listed(*serial, *length, item);
            }
            Message::MerchantScoped {
                merchant_id: 0,
                update: MerchantUpdate::Removed { slot },
            } => {
                // `OP_TraderDelItem` names no merchant: while browsing, its
                // serial left the trader's list.
                if let Some(browse) = self.browse.as_mut() {
                    let (trader, serial) = (browse.trader, *slot);
                    *message = if browse.list.remove(&serial).is_some() {
                        Message::Event(WorldEvent::Bazaar(BazaarEvent::Delisted { trader, serial }))
                    } else {
                        Message::Dropped(NOT_LISTED)
                    };
                }
            }
            _ => {}
        }
    }

    fn observe(
        &mut self,
        message: &Message,
        _world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        match message {
            Message::Event(WorldEvent::Merchant(MerchantUpdate::Opened {
                merchant_id,
                accepted,
                ..
            })) => {
                self.shop_asked = None;
                if *accepted {
                    self.merchant = Some(*merchant_id);
                }
            }
            Message::Event(WorldEvent::Merchant(MerchantUpdate::Closed)) => {
                self.shop_asked = None;
                self.merchant = None;
            }
            Message::Event(WorldEvent::Despawn(id)) => {
                if self.merchant == Some(*id) {
                    self.merchant = None;
                }
                self.trader_left(*id);
            }
            Message::Event(WorldEvent::Spawns(spawns)) => {
                // A spawn sent again is someone new in that place.
                for spawn in spawns {
                    if self.merchant == Some(spawn.spawn_id) {
                        self.merchant = None;
                    }
                    self.trader_left(spawn.spawn_id);
                }
            }
            _ => {}
        }
        self.pay(out)
    }

    fn tick(&mut self, now: Instant, _world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        self.lapse(now);
        self.pay(out)
    }

    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        let now = out.now;
        self.lapse(now);
        match command {
            ClientCommand::Bazaar(Stamped {
                command: BazaarCommand::Browse { trader, .. },
                ..
            }) => {
                if let Some(reason) = self.refusal(*trader, world, out, now) {
                    return Err(Refused::because(reason).into());
                }
                send(&Request::BrowseTrader(*trader), "browse", out)?;
                self.click = Some((*trader, now));
                self.clicked = Some(now);
                self.lapsed.retain(|lapsed| lapsed != trader);
                Ok(())
            }
            ClientCommand::Bazaar(Stamped {
                command: BazaarCommand::EndBrowse,
                ..
            }) => {
                let Some(trader) = self.browse.as_ref().map(|browse| browse.trader) else {
                    return Err(Refused::because("No trader's window is open.").into());
                };
                self.close(trader, true);
                Ok(self.pay(out)?)
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests;
