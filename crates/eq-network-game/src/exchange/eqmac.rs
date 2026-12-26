//! The give and trade windows on the `EQMac` wire, as the TAKP program sends
//! and reads them (TAKP program read N4, 10-31; TAKP/EQMac program, this
//! install's own modules present, not read). The opcodes are the program's
//! logical values with their bytes swapped, as every `EQMac` opcode here is.
//!
//! The exchange is the Titanium one in other bodies: spawn IDs are 16 bits,
//! the accept and the cancel name the partner, a refusal carries a reason,
//! and the other player's coins and items have their own opcodes. The
//! program reads no packet's length, so each decoder needs only the bytes
//! the program reads.
//!
//! The player half (another player's request, their coins and items) rides
//! the same packets and is not yet checked live; the program's own tests
//! before it asks or answers (the tradeable test 0x4ef773 and the request
//! setting 0x798ad8) are unread (6.307, 6.308).
use super::ExchangeUpdate;
use crate::read::{byte, half, signed_half, word};
use crate::{command::EncodedCommand, money::Coin};
use anyhow::{ensure, Context, Result};

/// `OP_TradeRequest` (0x40d1): {target u16, own u16}, both ways.
pub const REQUEST_OPCODE: u16 = 0xd140;
/// `OP_TradeRequestAck` (0x40e6): {requester u16, own u16}; from the server,
/// the window opens on the side at +2.
pub const ACKNOWLEDGE_OPCODE: u16 = 0xe640;
/// `OP_TradeAcceptClick` (0x40da): {side u16, accepted u8, x u8}.
pub const ACCEPT_OPCODE: u16 = 0xda40;
/// `OP_CancelTrade` (0x40db): {side u16, own u16}.
pub const CANCEL_OPCODE: u16 = 0xdb40;
/// `OP_FinishTrade` (0x40dc), whose body the program doesn't read.
pub const FINISH_OPCODE: u16 = 0xdc40;
/// `OP_TradeRefused` (0x40d6): {requester u16, refuser u16, reason u8, x u8}.
pub const REFUSED_OPCODE: u16 = 0xd640;
/// `OP_TradeCoins` (0x40e4): {x u16, kind u8, x u8, amount added u32}.
pub const COINS_OPCODE: u16 = 0xe440;
/// `OP_TradeItemPacket` (0x40df): {x u16, slot u16, kind u8, record}.
pub const ITEM_OPCODE: u16 = 0xdf40;

/// The item record kinds 0x40df carries, and how much of each the program
/// copies: an item (360 bytes), a bag (276) and a book (264). TAKP sends the
/// item's class for the kind.
const RECORDS: [(u8, usize); 3] = [(0, ITEM_RECORD), (1, 276), (2, 264)];
/// A whole item record.
const ITEM_RECORD: usize = 360;
/// The kind that empties the slot.
const CLEARED: u8 = 0xff;
/// The trade slots the other player has, numbered 0 to 7; 30 and up are the
/// contents of their bags, which this codec leaves to item updates.
const THEIR_SLOTS: i16 = 8;

fn pair(opcode: u16, first: u16, second: u16) -> EncodedCommand {
    let mut body = Vec::with_capacity(4);
    body.extend_from_slice(&first.to_le_bytes());
    body.extend_from_slice(&second.to_le_bytes());
    EncodedCommand { opcode, body }
}

/// The player asks `with` to trade: {target, own}.
///
/// # Errors
/// Rejects the reserved zero ID and asking oneself.
pub fn request(own_id: u16, with: u16) -> Result<EncodedCommand> {
    ensure!(
        own_id != 0 && with != 0 && own_id != with,
        "a trade needs two characters"
    );
    Ok(pair(REQUEST_OPCODE, with, own_id))
}

/// The player takes another player's request: {requester, own}.
///
/// # Errors
/// Rejects the reserved zero ID and an ID past 16 bits.
pub fn acknowledge(own_id: u16, asker: u32) -> Result<EncodedCommand> {
    let asker = u16::try_from(asker).context("spawn ID past 16 bits")?;
    ensure!(own_id != 0 && asker != 0, "a trade needs two characters");
    Ok(pair(ACKNOWLEDGE_OPCODE, asker, own_id))
}

/// The player can't trade now: {requester, own, reason 1, 0}. The program
/// doesn't write the last byte; 0 is this client's.
///
/// # Errors
/// Rejects the reserved zero ID and an ID past 16 bits.
pub fn busy(own_id: u16, asker: u32) -> Result<EncodedCommand> {
    refuse(own_id, asker, super::Refusal::Busy)
}

/// Sends an `EQMac` trade refusal with the recipient's reason.
///
/// # Errors
/// Rejects IDs outside the `EQMac` wire range.
pub fn refuse(own_id: u16, asker: u32, reason: super::Refusal) -> Result<EncodedCommand> {
    let asker = u16::try_from(asker).context("spawn ID past 16 bits")?;
    ensure!(own_id != 0 && asker != 0, "a trade needs two characters");
    let mut packet = pair(REFUSED_OPCODE, asker, own_id);
    packet.body.extend_from_slice(&[reason.wire(), 0]);
    Ok(packet)
}

/// The player clicks Give or Trade: {partner, 1, 0}. The program sends it
/// once and has no un-accept; it doesn't write the last byte, so 0 is this
/// client's.
///
/// # Errors
/// Rejects the reserved zero ID.
pub fn accept(with: u16) -> Result<EncodedCommand> {
    ensure!(with != 0, "the trade has no partner");
    let mut body = with.to_le_bytes().to_vec();
    body.extend_from_slice(&[1, 0]);
    Ok(EncodedCommand {
        opcode: ACCEPT_OPCODE,
        body,
    })
}

/// The player closes the window, or withdraws a request: {partner, own}.
/// The program sends it whenever its window closes with a partner set.
///
/// # Errors
/// Rejects the reserved zero ID.
pub fn cancel(own_id: u16, with: u16) -> Result<EncodedCommand> {
    ensure!(own_id != 0 && with != 0, "a trade needs two characters");
    Ok(pair(CANCEL_OPCODE, with, own_id))
}

/// Decodes the exchange packets; other opcodes are not this codec's.
///
/// - A request names the asker at +2, an acknowledgement the side whose
///   window opens at +2.
/// - An accept with +2 set is that side's click; with +2 zero, both sides'
///   clicks are undone ([`ExchangeUpdate::AcceptsReset`]).
/// - A cancel names who closed it at +0.
/// - A refusal names the refuser at +2 and its reason at +4 (0x62 and 0x63
///   from the refuser's setting, 1 busy); the program says the same line
///   for each.
/// - Coins name their kind at +2 (3 platinum to 0 copper) and the amount
///   added at +4.
/// - An item names its record's kind at +4 and the record from +5, placed
///   by the slot the record names at +0xb8. One in their eight slots is
///   shown; one inside their bag is left to item updates; kind 0xff empties
///   slot +2. The program copies 276 bytes of a bag's record (kind 1) and
///   264 of a book's (kind 2), and TAKP sends no more of them (its
///   `ENCODE(OP_TradeItemPacket)`). The rest of a record holds charges, an
///   effect and who may use the item, which then read as none.
///
/// # Errors
/// Rejects a packet shorter than what the program reads, an unknown coin
/// kind or record kind.
pub fn decode(opcode: u16, body: &[u8]) -> Result<Option<ExchangeUpdate>> {
    let needs = |length: usize| {
        ensure!(body.len() >= length, "short EQMac trade packet");
        Ok(())
    };
    let update = match opcode {
        REQUEST_OPCODE => {
            needs(4)?;
            ExchangeUpdate::Requested {
                from: half(body, 2)?.into(),
            }
        }
        ACKNOWLEDGE_OPCODE => {
            needs(4)?;
            ExchangeUpdate::Opened {
                with: half(body, 2)?.into(),
            }
        }
        ACCEPT_OPCODE => {
            needs(3)?;
            if byte(body, 2)? == 0 {
                ExchangeUpdate::AcceptsReset
            } else {
                ExchangeUpdate::Accepted {
                    by: half(body, 0)?.into(),
                }
            }
        }
        CANCEL_OPCODE => {
            needs(2)?;
            ExchangeUpdate::Cancelled {
                by: half(body, 0)?.into(),
            }
        }
        FINISH_OPCODE => ExchangeUpdate::Finished,
        REFUSED_OPCODE => {
            needs(5)?;
            ExchangeUpdate::Busy {
                by: half(body, 2)?.into(),
                reason: Some(byte(body, 4)?),
            }
        }
        COINS_OPCODE => {
            needs(8)?;
            ExchangeUpdate::Coins {
                coin: Coin::from_wire(byte(body, 2)?.into()).context("unknown coin kind")?,
                amount: word(body, 4)?,
            }
        }
        ITEM_OPCODE => return item(body),
        _ => return Ok(None),
    };
    Ok(Some(update))
}

/// An item packet: {x u16, slot u16, kind u8, record}. Quarm leaves the kind
/// zero and sends every record whole.
fn item(body: &[u8]) -> Result<Option<ExchangeUpdate>> {
    ensure!(body.len() >= 5, "short EQMac trade packet");
    let kind = byte(body, 4)?;
    if kind == CLEARED {
        let slot = signed_half(body, 2)?;
        return Ok(their_slot(slot).map(|index| ExchangeUpdate::Withdrawn { index }));
    }
    let length = RECORDS
        .iter()
        .find(|(known, _)| *known == kind)
        .map(|(_, length)| *length)
        .context("unknown EQMac trade record kind")?;
    let sent = body
        .get(5..5 + length)
        .context("short EQMac trade record")?;
    let mut record = sent.to_vec();
    record.resize(ITEM_RECORD, 0);
    Ok(
        crate::inventory::eqmac_trade_view(&record, their_slot)?.map(|(index, item)| {
            ExchangeUpdate::Offered {
                index,
                item: Box::new(item),
            }
        }),
    )
}

/// One of the other player's eight trade slots; None for the contents of
/// their bags and anything else.
fn their_slot(slot: i16) -> Option<u8> {
    (0..THEIR_SLOTS)
        .contains(&slot)
        .then(|| u8::try_from(slot).ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn update(opcode: u16, body: &[u8]) -> Option<ExchangeUpdate> {
        decode(opcode, body).unwrap()
    }

    /// TAKP's and Quarm's handlers (Quarm: SecretsOTheP/EQMacEmu fc75fcf)
    /// drop a request or acknowledgement other than 4 bytes
    /// (`TradeRequest_Struct`), a cancel other than 4 (`CancelTrade_Struct`)
    /// and a refusal other than 6 (`RefuseTrade_Struct`); the accept's size
    /// is unchecked.
    #[test]
    fn the_player_asks_takes_clicks_and_closes_in_sixteen_bit_ids() {
        assert_eq!(
            request(7, 42).unwrap(),
            EncodedCommand {
                opcode: REQUEST_OPCODE,
                body: vec![42, 0, 7, 0],
            }
        );
        assert_eq!(
            acknowledge(7, 50).unwrap(),
            EncodedCommand {
                opcode: ACKNOWLEDGE_OPCODE,
                body: vec![50, 0, 7, 0],
            }
        );
        assert_eq!(
            busy(7, 50).unwrap(),
            EncodedCommand {
                opcode: REFUSED_OPCODE,
                body: vec![50, 0, 7, 0, 1, 0],
            }
        );
        assert_eq!(
            accept(42).unwrap(),
            EncodedCommand {
                opcode: ACCEPT_OPCODE,
                body: vec![42, 0, 1, 0],
            }
        );
        assert_eq!(
            cancel(7, 42).unwrap(),
            EncodedCommand {
                opcode: CANCEL_OPCODE,
                body: vec![42, 0, 7, 0],
            }
        );
        assert!(request(7, 7).is_err() && request(0, 42).is_err());
        assert!(acknowledge(7, 70_000).is_err() && busy(7, 0).is_err());
        assert!(accept(0).is_err() && cancel(7, 0).is_err());
    }

    #[test]
    fn the_server_says_who_asked_took_clicked_refused_and_closed() {
        assert_eq!(
            update(REQUEST_OPCODE, &[7, 0, 50, 0]),
            Some(ExchangeUpdate::Requested { from: 50 })
        );
        assert_eq!(
            update(ACKNOWLEDGE_OPCODE, &[7, 0, 42, 0]),
            Some(ExchangeUpdate::Opened { with: 42 })
        );
        assert_eq!(
            update(ACCEPT_OPCODE, &[50, 0, 1, 0xcc]),
            Some(ExchangeUpdate::Accepted { by: 50 })
        );
        assert_eq!(
            update(ACCEPT_OPCODE, &[50, 0, 0]),
            Some(ExchangeUpdate::AcceptsReset)
        );
        assert_eq!(
            update(CANCEL_OPCODE, &[42, 0, 7, 0]),
            Some(ExchangeUpdate::Cancelled { by: 42 })
        );
        assert_eq!(update(FINISH_OPCODE, &[]), Some(ExchangeUpdate::Finished));
        assert_eq!(
            update(REFUSED_OPCODE, &[7, 0, 50, 0, 0x62, 0]),
            Some(ExchangeUpdate::Busy {
                by: 50,
                reason: Some(0x62)
            })
        );
        // Platinum is 3, and the amount is what was added.
        assert_eq!(
            update(COINS_OPCODE, &[0, 0, 3, 0, 15, 0, 0, 0]),
            Some(ExchangeUpdate::Coins {
                coin: Coin::Platinum,
                amount: 15,
            })
        );
        assert!(decode(COINS_OPCODE, &[0, 0, 9, 0, 15, 0, 0, 0]).is_err());
        assert!(decode(REQUEST_OPCODE, &[7, 0, 50]).is_err());
        assert!(decode(COINS_OPCODE, &[0; 7]).is_err());
        assert_eq!(update(0x1234, &[]), None);
    }

    /// Quarm's `ENCODE(OP_CancelTrade)` (fc75fcf `common/patches/mac.cpp`)
    /// writes who closed at +0 and a fixed 1665 at +2, which this decoder
    /// doesn't read. `Handle_OP_CancelTrade` sends the canceller their own
    /// ID, the other player the canceller's, and an NPC giver the NPC's
    /// (checklist 6.576).
    #[test]
    fn quarms_cancel_names_who_closed_and_its_fixed_action_is_not_read() {
        let action = 1665u16.to_le_bytes();
        for by in [7u16, 42, 50] {
            let [low, high] = by.to_le_bytes();
            assert_eq!(
                update(CANCEL_OPCODE, &[low, high, action[0], action[1]]),
                Some(ExchangeUpdate::Cancelled { by: by.into() })
            );
        }
        assert_eq!(action, [0x81, 0x06]);
    }

    /// An item record as `MacItem` begins it on both servers, for their
    /// third slot.
    fn record(class: i16) -> [u8; ITEM_RECORD] {
        let mut record = [0; ITEM_RECORD];
        record[..14].copy_from_slice(b"Synthetic item");
        record[174] = 30;
        record[175] = 1;
        record[176] = 1;
        record[177] = 3;
        record[178..180].copy_from_slice(&class.to_le_bytes());
        record[180..182].copy_from_slice(&1001i16.to_le_bytes());
        record[182..184].copy_from_slice(&539u16.to_le_bytes());
        record[184..186].copy_from_slice(&2i16.to_le_bytes());
        record
    }

    /// The item an item packet of this kind shows, and in which slot. Both
    /// servers end the packet with five more bytes, which say nothing.
    fn offered(kind: u8, record: &[u8]) -> (u8, crate::inventory::InventoryItem) {
        let body = [&[0, 0, 2, 0, kind][..], record, &[0xff; 5]].concat();
        let Some(ExchangeUpdate::Offered { index, item }) = update(ITEM_OPCODE, &body) else {
            panic!("an offered item");
        };
        (index, *item)
    }

    #[test]
    fn what_they_offer_shows_in_its_slot_until_they_take_it_back() {
        let (index, item) = offered(0, &record(0));
        assert_eq!(index, 2);
        assert_eq!(item.slot.0, super::super::THEIR_FIRST_SLOT + 2);
        assert_eq!((item.details.id, item.details.icon), (1001, Some(539)));
        // Kind 0xff empties slot +2.
        assert_eq!(
            update(ITEM_OPCODE, &[0, 0, 3, 0, 0xff]),
            Some(ExchangeUpdate::Withdrawn { index: 3 })
        );
        // Inside their bag, it's not this codec's.
        assert_eq!(update(ITEM_OPCODE, &[0, 0, 31, 0, 0xff]), None);
        assert!(decode(ITEM_OPCODE, &[0, 0, 2, 0, 7]).is_err());
    }

    /// TAKP's `ENCODE(OP_TradeItemPacket)` (`EQMacEmu/Server` c905527
    /// `common/patches/mac.cpp`) sends what the program copies of a bag or a
    /// book, under its class. Quarm's (`SecretsOTheP/EQMacEmu` 4e606e2)
    /// sends the whole record and leaves the kind zero.
    #[test]
    fn a_bag_and_a_book_show_though_takp_cuts_their_records() {
        let mut bag = record(1);
        // `BagType`, `BagSlots`, `IsBagOpen`, `BagSize` and `BagWR`.
        bag[268..273].copy_from_slice(&[1, 8, 0, 3, 10]);
        let (index, cut) = offered(1, &bag[..276]);
        assert_eq!(index, 2);
        assert!(!cut.is_unreadable());
        assert_eq!(cut.details.name, "Synthetic item");
        assert_eq!(cut.details.weight_tenths, 30);
        assert_eq!((cut.bag_slots, cut.rules.bag_size), (8, 3));
        assert_eq!(cut.rules.bag_weight_reduction, 10);
        assert_eq!(offered(0, &bag), (2, cut));

        let mut book = record(2);
        // `BookType`, `Book` and `Filename`.
        book[230] = 1;
        book[231..240].copy_from_slice(b"Synthetic");
        let (_, cut) = offered(2, &book[..264]);
        assert!(cut.book.is_some());
        assert_eq!(offered(0, &book), (2, cut));

        // Less than the program copies is not a record.
        for (kind, length) in [(0, 359), (1, 275), (2, 263)] {
            let body = [&[0, 0, 2, 0, kind][..], &bag[..length]].concat();
            assert!(decode(ITEM_OPCODE, &body).is_err(), "{kind}");
        }
    }

    #[test]
    fn a_record_that_does_not_read_still_takes_its_slot() {
        let mut bag = record(1);
        // More places than a bag has.
        bag[269] = 11;
        let (index, item) = offered(1, &bag[..276]);
        assert_eq!(index, 2);
        assert!(item.is_unreadable());
        assert_eq!(item.details.name, "Synthetic item");
        assert_eq!(item.details.icon, Some(539));
    }
}
