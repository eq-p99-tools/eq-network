//! Handing items to another character: the give window an NPC opens and the
//! trade window between players. One side asks, the other takes the request
//! and both windows open; items go into the trade slots from the cursor, and
//! the exchange goes through once each side has clicked Give or Trade (an NPC
//! takes it at once). Closing the window cancels it, and the server sends
//! what the trade slots held back as ordinary item updates.
//!
//! Between players, each side sees what the other puts in (an item view per
//! trade slot, and the coins added), and anything put in undoes both sides'
//! Trade clicks. What the other player hands over arrives as ordinary item
//! updates and a money update once the trade goes through.
//!
//! Layout reference: `EQEmu`'s Titanium `TradeRequest_Struct`,
//! `TradeAccept_Struct`, `CancelTrade_Struct`, `TradeBusy_Struct` and
//! `TradeCoin_Struct` (`common/patches/titanium_structs.h`), and
//! `zone/trading.cpp` and `zone/client_packet.cpp` for the exchange itself.
use crate::read::{byte, rest, word};
use crate::{
    command::EncodedCommand,
    inventory::{InventoryItem, InventorySlot},
    money::Coin,
    world::{Position, SpawnState},
};
use anyhow::{ensure, Context, Result};
use serde::Serialize;

pub mod eqmac;

/// `OP_TradeRequest`: one character asks another to trade.
pub const REQUEST_OPCODE: u16 = 0x372f;
/// `OP_TradeRequestAck`: the other side took the request, and the windows open.
pub const ACKNOWLEDGE_OPCODE: u16 = 0x4048;
/// `OP_TradeAcceptClick`: one side clicked Give or Trade.
pub const ACCEPT_OPCODE: u16 = 0x0065;
/// `OP_FinishTrade`: the exchange went through.
pub const FINISH_OPCODE: u16 = 0x6014;
/// `OP_CancelTrade`: one side closed the window.
pub const CANCEL_OPCODE: u16 = 0x2dc1;
/// `OP_TradeBusy`: the other player could not trade.
pub const BUSY_OPCODE: u16 = 0x6839;
/// `OP_TradeCoins`: the other player put coins in the trade.
pub const COINS_OPCODE: u16 = 0x34c1;
/// `OP_ItemPacket`, whose `ItemPacketTradeView` kind shows an item the other
/// player put in the trade.
const ITEM_OPCODE: u16 = 0x3397;
/// `ItemPacketTradeView`.
const TRADE_VIEW_KIND: u32 = 0x65;
/// The official client's number for the other player's first trade slot
/// (the skin's `TRDW_TradeSlot8`); their eight run on from it.
pub const THEIR_FIRST_SLOT: i32 = 3008;

/// How far away another character may stand for the player to ask them to
/// trade, in EQ units. A conservative client policy, like the banker's:
/// `EQEmu` checks no distance, and P99's limit is not measured.
pub const REACH: f32 = 20.0;

/// How a client generation's program closes an open give or trade window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowCloses {
    /// Whether closing it sends a cancel whatever the partner, including
    /// after the server's own cancel; otherwise only for another player.
    pub cancel_for_any_partner: bool,
    /// The distance past which the window closes, with a cancel, where it
    /// is read.
    pub beyond: Option<f32>,
}

/// Titanium's outgoing close request and distance rule remain unread: a
/// cancel only answers another player's, and walking away closes nothing.
/// Its received-cancel handler separately closes any active exchange.
pub const TITANIUM_CLOSES: WindowCloses = WindowCloses {
    cancel_for_any_partner: false,
    beyond: None,
};

/// The TAKP program (read N4, 1d, 2 and 3d): its close sends the cancel
/// whenever a partner is set, the server's own cancel included, and it
/// closes the window when the partner is farther than 20 plus a term
/// (+0x90) whose value is unread, so this closes it no later
/// (checklist 6.311).
pub const EQMAC_CLOSES: WindowCloses = WindowCloses {
    cancel_for_any_partner: true,
    beyond: Some(REACH),
};

/// Which incoming player trade requests this character takes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PlayerTrade {
    /// Take requests from anyone within the normal trade guards.
    #[default]
    Everyone,
    /// Take requests only from received group members.
    PartyOnly,
    /// Refuse every incoming player request.
    NoOne,
}

/// Why an incoming trade request is refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    /// The normal availability checks refused.
    Busy,
    /// The recipient takes no incoming trades. Titanium's handler at
    /// `0x454217` writes `0x62` for No one at `0x454223`.
    NoOne,
    /// The recipient takes incoming trades only from their group. The same
    /// Titanium handler writes `0x63` for Party members only at `0x454234`.
    PartyOnly,
}

impl Refusal {
    /// The reason byte at body offset 8 in Titanium's `OP_TradeBusy`.
    /// The separate `EQMac` `OP_TradeRefused` codec uses body offset 4.
    #[must_use]
    pub const fn wire(self) -> u8 {
        match self {
            Self::Busy => 1,
            Self::NoOne => 0x62,
            Self::PartyOnly => 0x63,
        }
    }
}

/// Who the player is exchanging with, which decides the window and its
/// number of trade slots.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum Partner {
    /// An NPC: the give window, with four slots. The NPC takes the items when
    /// the player clicks Give.
    Npc,
    /// Another player: the trade window, with eight slots on each side.
    Player,
}

impl Partner {
    /// How many of the player's trade slots the window has.
    #[must_use]
    pub const fn slots(self) -> u8 {
        match self {
            Self::Npc => 4,
            Self::Player => 8,
        }
    }
}

/// What the server says about an exchange.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum ExchangeUpdate {
    /// Another character asks the player to trade.
    Requested {
        /// The character asking.
        from: u32,
    },
    /// The other side took the player's request: the window opens.
    Opened {
        /// The character the player is exchanging with.
        with: u32,
    },
    /// The other side clicked Trade.
    Accepted {
        /// The side that clicked.
        by: u32,
    },
    /// Titanium's received accept flag. The first word routes the packet;
    /// it does not identify the accepting peer. The session binds this to
    /// its open player exchange before publishing an accepted/reset update.
    AcceptClick {
        /// The packet's routing target, retained without inferring a sender.
        target: u32,
        /// Whether the peer is ready; false undoes both sides' clicks.
        accepted: bool,
    },
    /// The server undid both sides' clicks, as the `EQMac` program takes an
    /// accept naming no click (TAKP program read N4).
    AcceptsReset,
    /// The exchange went through: the trade slots' items changed hands.
    Finished,
    /// A side closed the window, or the server did (at logout, the player's
    /// own ID). What the player's trade slots held comes back as item updates.
    Cancelled {
        /// The ID the server names, which can be zero or an unknown spawn.
        /// Titanium uses it for feedback, not to select the active window.
        /// `EQEmu` can rewrite it to this player's ID when forwarding a cancel.
        by: u32,
    },
    /// The other side could not, or would not, trade.
    Busy {
        /// The busy side.
        by: u32,
        /// The received refusal reason, when recognized (0x62 and 0x63
        /// from the trade setting, 1 busy).
        reason: Option<u8>,
    },
    /// The player took another player's request, as the official client
    /// does on its own: the window is open. The session says this; no
    /// server packet does.
    Taken {
        /// The other player.
        from: u32,
    },
    /// The other player put an item in their trade slot `index` (0 to 7).
    /// Its slot is the official client's number for that place,
    /// [`THEIR_FIRST_SLOT`] on; what a bag holds is not kept.
    Offered {
        /// Their trade slot.
        index: u8,
        /// The item.
        item: Box<InventoryItem>,
    },
    /// The other player took the item out of their trade slot `index` (0 to
    /// 7), as `EQMac` says it.
    Withdrawn {
        /// Their trade slot.
        index: u8,
    },
    /// The other player put coins in the trade; the server tells them
    /// nothing else about them until the trade goes through.
    Coins {
        /// Their kind.
        coin: Coin,
        /// How many more.
        amount: u32,
    },
}

/// Decodes the exchange packets; other opcodes are not this codec's.
///
/// # Errors
/// Rejects malformed lengths, coin kinds and items.
pub fn decode(opcode: u16, body: &[u8]) -> Result<Option<ExchangeUpdate>> {
    if opcode == ITEM_OPCODE {
        return offered(body);
    }
    let length = match opcode {
        REQUEST_OPCODE | ACKNOWLEDGE_OPCODE | ACCEPT_OPCODE | CANCEL_OPCODE => 8,
        FINISH_OPCODE => 0,
        BUSY_OPCODE | COINS_OPCODE => 12,
        _ => return Ok(None),
    };
    ensure!(body.len() == length, "invalid trade packet length");
    Ok(Some(match opcode {
        // The request names the player first and the asker second; the
        // acknowledgement the asker first and the side that took it second.
        REQUEST_OPCODE => ExchangeUpdate::Requested {
            from: word(body, 4)?,
        },
        ACKNOWLEDGE_OPCODE => ExchangeUpdate::Opened {
            with: word(body, 4)?,
        },
        ACCEPT_OPCODE => ExchangeUpdate::AcceptClick {
            target: word(body, 0)?,
            accepted: body.get(4).copied().context("missing trade accept flag")? != 0,
        },
        CANCEL_OPCODE => ExchangeUpdate::Cancelled { by: word(body, 0)? },
        BUSY_OPCODE => ExchangeUpdate::Busy {
            by: word(body, 4)?,
            reason: matches!(byte(body, 8)?, 1 | 0x62 | 0x63).then_some(byte(body, 8)?),
        },
        // `TradeCoin_Struct`: the trader, the kind (one byte) and the amount.
        COINS_OPCODE => ExchangeUpdate::Coins {
            coin: Coin::from_wire(u32::from(byte(body, 4)?)).context("unknown coin kind")?,
            amount: word(body, 8)?,
        },
        _ => ExchangeUpdate::Finished,
    }))
}

/// An item the other player put in the trade, from its trade view; None for
/// the other item packets. A bag arrives with its contents, which `EQEmu`
/// then also sends one by one, numbered past the eight trade slots; those
/// repeats are left alone.
fn offered(body: &[u8]) -> Result<Option<ExchangeUpdate>> {
    if body.get(..4) != Some(&TRADE_VIEW_KIND.to_le_bytes()) {
        return Ok(None);
    }
    let text = rest(body, 4)?;
    // The header's third field is the trade slot, 0 to 7.
    let slot = std::str::from_utf8(text)
        .ok()
        .and_then(|text| text.split('|').nth(2))
        .context("truncated trade view")?;
    let Some(index) = slot.parse::<u8>().ok().filter(|index| *index < 8) else {
        return Ok(None);
    };
    // Parsed where a bag's contents have addresses; only the item is kept.
    let mut items = crate::inventory::parse_at(text, InventorySlot(22))?;
    ensure!(!items.is_empty(), "empty trade view");
    let mut item = items.swap_remove(0);
    item.slot = InventorySlot(THEIR_FIRST_SLOT + i32::from(index));
    Ok(Some(ExchangeUpdate::Offered {
        index,
        item: Box::new(item),
    }))
}

fn pair(opcode: u16, first: u32, second: u32) -> EncodedCommand {
    let mut body = Vec::with_capacity(8);
    body.extend_from_slice(&first.to_le_bytes());
    body.extend_from_slice(&second.to_le_bytes());
    EncodedCommand { opcode, body }
}

/// The player asks `with` to trade.
///
/// # Errors
/// Rejects the reserved zero ID and asking oneself.
pub fn request(own_id: u16, with: u16) -> Result<EncodedCommand> {
    ensure!(
        own_id != 0 && with != 0 && own_id != with,
        "a trade needs two characters"
    );
    Ok(pair(REQUEST_OPCODE, u32::from(with), u32::from(own_id)))
}

/// The player takes another player's request: both windows open.
///
/// # Errors
/// Rejects the reserved zero ID.
pub fn acknowledge(own_id: u16, asker: u32) -> Result<EncodedCommand> {
    ensure!(own_id != 0 && asker != 0, "a trade needs two characters");
    Ok(pair(ACKNOWLEDGE_OPCODE, asker, u32::from(own_id)))
}

/// The player cannot trade now, as when another trade is open.
///
/// # Errors
/// Rejects the reserved zero ID.
pub fn busy(own_id: u16, asker: u32) -> Result<EncodedCommand> {
    refuse(own_id, asker, Refusal::Busy)
}

/// Refuse a Titanium trade request with the recipient's reason.
///
/// # Errors
/// Rejects the reserved zero ID.
pub fn refuse(own_id: u16, asker: u32, reason: Refusal) -> Result<EncodedCommand> {
    ensure!(own_id != 0 && asker != 0, "a trade needs two characters");
    let mut packet = pair(BUSY_OPCODE, asker, u32::from(own_id));
    // `TradeBusy_Struct`'s trailing bytes as `EQEmu` records them.
    packet
        .body
        .extend_from_slice(&[reason.wire(), 0xef, 0xff, 0xff]);
    Ok(packet)
}

/// The player clicks Give or Trade, naming the partner. The accepted-state byte is set before
/// sending; the remaining bytes of that word are padding, kept zero here.
///
/// # Errors
/// Rejects the reserved zero ID.
pub fn accept(with_id: u16) -> Result<EncodedCommand> {
    ensure!(with_id != 0, "the trade has no partner");
    Ok(pair(ACCEPT_OPCODE, u32::from(with_id), 1))
}

/// Send the Titanium client-to-server trade cancellation.
///
/// In Titanium `eqgame.exe`, the reset at `0x569588` stores the partner's
/// spawn ID at byte 0 (`0x5695a0`) and the player's at byte 4 (`0x5695b0`).
/// It sends those eight bytes as `OP_CancelTrade` (`0x2dc1`) at `0x5695c3`.
/// The separate sender at `0x569773` writes the same pair.
///
/// # Errors
/// Rejects the reserved zero ID.
pub fn cancel(own_id: u16, with: u16) -> Result<EncodedCommand> {
    ensure!(own_id != 0 && with != 0, "a trade needs two spawn IDs");
    Ok(pair(CANCEL_OPCODE, u32::from(with), u32::from(own_id)))
}

/// Whether a character stands close enough to the player to be asked to
/// trade, in three dimensions; see [`REACH`].
#[must_use]
pub fn in_reach(position: Position, spawn: &SpawnState) -> bool {
    let distance = (position.x - spawn.position.x)
        .hypot(position.y - spawn.position.y)
        .hypot(position.z - spawn.position.z);
    distance.is_finite() && distance <= REACH
}

/// An item in a reviewed exchange. The array position is the trade slot.
/// Containers and augmented or unreadable items cannot be reviewed.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct TradeItem {
    /// Positive item definition ID.
    pub item_id: u32,
    /// Number of units when stacked.
    pub stack_count: Option<u32>,
    /// Instance charges, including the unlimited-charge sentinel.
    pub charges: i32,
}

impl TradeItem {
    /// An exact supported item for a reviewed exchange.
    #[must_use]
    pub fn read(item: &InventoryItem) -> Option<Self> {
        if item.is_unreadable()
            || item.bag_slots != 0
            || item.augmented()
            || item.details.id == 0
            || item.stack_count == Some(0)
        {
            return None;
        }
        Some(Self {
            item_id: item.details.id,
            stack_count: item.stack_count,
            charges: item.charges,
        })
    }
}

/// The original held item or coins and intended partner. This only asks
/// for an exchange. No item or coin transfer is accepted by an offer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObservedOffer {
    /// Partner's spawn ID.
    pub with_id: u16,
    /// Expected partner type.
    pub partner: Partner,
    /// Exact received spawn name.
    pub name: String,
    /// Settled worker inventory revision.
    pub worker_revision: u64,
    /// Cursor item, if offering an item.
    pub cursor: Option<TradeItem>,
    /// Exact cursor coins, if offering coins instead.
    pub coins: crate::world::Coins,
}

/// One worker reading of both sides of the current window. The host
/// must show this exact review and get confirmation before accepting.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TradeReview {
    /// Single-use ID in this process, valid only in this admission.
    pub review_id: u64,
    /// Other character's spawn ID.
    pub with_id: u16,
    /// Type of window and partner.
    pub partner: Partner,
    /// Capacity on each side. The NPC gives nothing through this window.
    pub slots: u8,
    /// The inventory revision at review.
    pub worker_revision: u64,
    /// Items the character is giving, by zero-based trade place.
    pub mine: [Option<TradeItem>; 8],
    /// Items on offer from the other character.
    pub theirs: [Option<TradeItem>; 8],
    /// Coins offered by this character.
    pub given: crate::world::Coins,
    /// Coins offered by the other character.
    pub offered: crate::world::Coins,
    /// Whether the other character has clicked Trade.
    pub partner_accepted: bool,
}

/// What the player asks of a give or a trade. Each arrives under one
/// [`Stamp`](crate::stamp::Stamp) in a [`Stamped`](crate::stamp::Stamped)
/// envelope. An offer and an acceptance grow stale with age; the trade
/// setting and a cancel never do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TradeCommand {
    /// Offer an observed cursor to the same visible partner.
    OfferObserved(ObservedOffer),
    /// Read the current give or trade window locally. Sends no packet.
    Review {
        /// Identity of the partner whose open window is to be reviewed.
        with_id: u16,
    },
    /// One Give or Trade click, only after explicit confirmation of this review.
    AcceptReviewed {
        /// Partner named by the review.
        with_id: u16,
        /// Single-use identifier supplied in the local trade review.
        review_id: u64,
    },
    /// Keep the incoming trade setting for this character until they camp.
    SetPolicy {
        /// The new incoming player trade policy.
        policy: PlayerTrade,
    },
    /// Ask to give a held item or coins to a player or NPC.
    Offer {
        /// The character to trade with.
        with_id: u16,
    },
    /// Click Give or Trade in the open window.
    Accept,
    /// Close the give or trade window; what it held comes back.
    Cancel,
}

impl TradeCommand {
    /// Whether the command grows stale with age. Every command is named, so
    /// a new one must choose.
    #[must_use]
    pub const fn expires(&self) -> bool {
        match self {
            Self::Offer { .. }
            | Self::Accept
            | Self::OfferObserved(_)
            | Self::Review { .. }
            | Self::AcceptReviewed { .. } => true,
            Self::SetPolicy { .. } | Self::Cancel => false,
        }
    }

    /// The command's name, without any payload, for diagnostics.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::SetPolicy { .. } => "SetPlayerTrade",
            Self::Offer { .. } => "OfferTrade",
            Self::Accept => "AcceptTrade",
            Self::Review { .. } => "ReviewTrade",
            Self::AcceptReviewed { .. } => "AcceptReviewedTrade",
            Self::OfferObserved(_) => "OfferObservedTrade",
            Self::Cancel => "CancelTrade",
        }
    }
}

/// A trade request the session refused, for one admission in an
/// [`Admitted`](crate::stamp::Admitted) envelope.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum TradeAnswer {
    /// Current local terms. These remain subject to server changes.
    Reviewed(Box<TradeReview>),
    /// An unavailable or stale review never closes a live window.
    ReviewRefused {
        /// Why a local review or reviewed acceptance was refused.
        reason: String,
    },
    /// A request to trade that was not sent, or that went unanswered.
    Refused {
        /// Why no window opened.
        reason: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_exchange_packets_say_who_asked_took_clicked_and_closed() {
        let pair = |first: u32, second: u32| {
            let mut body = first.to_le_bytes().to_vec();
            body.extend_from_slice(&second.to_le_bytes());
            body
        };
        // The player is 7; the other side is 42.
        assert_eq!(
            decode(REQUEST_OPCODE, &pair(7, 42)).unwrap(),
            Some(ExchangeUpdate::Requested { from: 42 })
        );
        assert_eq!(
            decode(ACKNOWLEDGE_OPCODE, &pair(7, 42)).unwrap(),
            Some(ExchangeUpdate::Opened { with: 42 })
        );
        assert_eq!(
            decode(ACCEPT_OPCODE, &pair(42, 0xdead_beef)).unwrap(),
            Some(ExchangeUpdate::AcceptClick {
                target: 42,
                accepted: true
            })
        );
        assert_eq!(
            decode(CANCEL_OPCODE, &pair(42, 7)).unwrap(),
            Some(ExchangeUpdate::Cancelled { by: 42 })
        );
        assert_eq!(
            decode(FINISH_OPCODE, &[]).unwrap(),
            Some(ExchangeUpdate::Finished)
        );
        let mut busy = pair(7, 42);
        busy.extend_from_slice(&[1, 0xef, 0xff, 0xff]);
        assert_eq!(
            decode(BUSY_OPCODE, &busy).unwrap(),
            Some(ExchangeUpdate::Busy {
                by: 42,
                reason: Some(1)
            })
        );
        assert_eq!(decode(0x1234, &[]).unwrap(), None);
        assert!(decode(REQUEST_OPCODE, &[0; 7]).is_err());
        assert!(decode(FINISH_OPCODE, &[0]).is_err());
    }

    #[test]
    fn the_other_player_shows_what_they_put_in() {
        use crate::inventory::tests::wire;
        // `TradeCoin_Struct`: the receiver, the kind, filler and how many.
        let mut coins = 7u32.to_le_bytes().to_vec();
        coins.extend_from_slice(&[2, 0xd2, 0x4f, 0]);
        coins.extend_from_slice(&15u32.to_le_bytes());
        assert_eq!(
            decode(COINS_OPCODE, &coins).unwrap(),
            Some(ExchangeUpdate::Coins {
                coin: Coin::Gold,
                amount: 15,
            })
        );
        coins[4] = 9;
        assert!(decode(COINS_OPCODE, &coins).is_err(), "no such coin");
        assert!(decode(COINS_OPCODE, &coins[..11]).is_err());
        // A view of their third slot: a bag holding one item.
        let view = |slot: i32| {
            let mut body = TRADE_VIEW_KIND.to_le_bytes().to_vec();
            body.extend(wire(slot, 100, 4, false, 0, &[(0, wire(0, 42, 0, true, 1, &[]))]).bytes());
            body
        };
        let Some(ExchangeUpdate::Offered { index, item }) = decode(ITEM_OPCODE, &view(2)).unwrap()
        else {
            panic!("an offered item");
        };
        assert_eq!((index, item.slot), (2, InventorySlot(THEIR_FIRST_SLOT + 2)));
        assert_eq!(item.bag_slots, 4);
        // The bag's contents repeated one by one, and other item packets,
        // are not this codec's.
        assert_eq!(decode(ITEM_OPCODE, &view(2031)).unwrap(), None);
        assert_eq!(decode(ITEM_OPCODE, &view(-1)).unwrap(), None);
        let mut trade = view(2);
        trade[0] = 0x67;
        assert_eq!(decode(ITEM_OPCODE, &trade).unwrap(), None);
        assert!(decode(ITEM_OPCODE, &view(2)[..40]).is_err());
    }

    #[test]
    fn the_player_asks_clicks_and_closes_in_the_servers_layout() {
        assert_eq!(
            request(7, 42).unwrap(),
            EncodedCommand {
                opcode: REQUEST_OPCODE,
                body: vec![42, 0, 0, 0, 7, 0, 0, 0],
            }
        );
        assert_eq!(
            accept(7).unwrap(),
            EncodedCommand {
                opcode: ACCEPT_OPCODE,
                body: vec![7, 0, 0, 0, 1, 0, 0, 0],
            }
        );
        assert_eq!(
            cancel(0x123, 0x456).unwrap(),
            EncodedCommand {
                opcode: CANCEL_OPCODE,
                body: vec![0x56, 4, 0, 0, 0x23, 1, 0, 0],
            }
        );
        assert!(request(7, 7).is_err());
        assert!(request(0, 42).is_err());
        assert!(cancel(0, 42).is_err());
        assert!(cancel(7, 0).is_err());
        // Taking another player's request, or being too busy to.
        assert_eq!(
            acknowledge(7, 42).unwrap(),
            EncodedCommand {
                opcode: ACKNOWLEDGE_OPCODE,
                body: vec![42, 0, 0, 0, 7, 0, 0, 0],
            }
        );
        assert_eq!(
            busy(7, 42).unwrap(),
            EncodedCommand {
                opcode: BUSY_OPCODE,
                body: vec![42, 0, 0, 0, 7, 0, 0, 0, 1, 0xef, 0xff, 0xff],
            }
        );
        assert!(acknowledge(7, 0).is_err() && busy(0, 42).is_err());
        assert!(accept(0).is_err());
    }

    #[test]
    fn only_a_character_within_reach_can_be_asked() {
        let mut npc = SpawnState {
            class: Some(1),
            spawn_id: 42,
            name: "Synthetic NPC".into(),
            kind: crate::world::SpawnKind::Npc,
            race: 1,
            gender: 0,
            position: Position::default(),
            velocity: [0.0; 3],
            forward: 0.0,
            walk_speed: 0.0,
            run_speed: 0.0,
            size: 6.0,
            invisible: false,
            appearance: crate::appearance::Appearance::default(),
            level: 0,
            listing: crate::listing::Listing::default(),
            name_parts: crate::names::NameParts::default(),
            body_type: None,
            pet_owner: None,
            hp_percent: None,
            posture: None,
        };
        let origin = Position::default();
        npc.position.x = REACH;
        assert!(in_reach(origin, &npc));
        npc.position.z = 1.0;
        assert!(!in_reach(origin, &npc));
        npc.position.x = f32::NAN;
        assert!(!in_reach(origin, &npc));
    }
}
