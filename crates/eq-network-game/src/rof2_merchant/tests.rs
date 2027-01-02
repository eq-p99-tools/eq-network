//! Made-up merchant messages.
use super::*;

#[test]
fn opening_and_closing_send_the_24_byte_click() {
    let open = request(0x0102, 0x0304, true).unwrap();
    assert_eq!(open.len(), 24);
    assert_eq!(&open[..12], [2, 1, 0, 0, 4, 3, 0, 0, 1, 0, 0, 0]);
    assert_eq!(&open[12..16], 1.0f32.to_le_bytes());
    assert_eq!(&open[20..], (-1_i32).to_le_bytes());
    assert_eq!(request(0x0102, 0x0304, false).unwrap()[8], 0);
    assert!(request(0, 1, true).is_err());
    assert!(request(1, 0, true).is_err());
}

#[test]
fn a_purchase_is_32_bytes_with_the_slot_and_the_count() {
    let body = buy(0x0102, 0x0304, 7, 5).unwrap();
    assert_eq!(body.len(), 32);
    assert_eq!(&body[..12], [2, 1, 0, 0, 4, 3, 0, 0, 7, 0, 0, 0]);
    assert_eq!(&body[16..20], [5, 0, 0, 0]);
    assert!(buy(0, 1, 0, 1).is_err());
    assert!(buy(1, 1, 0, 0).is_err());
}

#[test]
fn a_sale_names_the_place_as_a_typeless_slot() {
    // Carried slot 23 is RoF2's 22; a bag's item is a bag and a place.
    let body = sell(0x0102, 22, 2).unwrap();
    assert_eq!(body.len(), 20);
    assert_eq!(&body[..4], [2, 1, 0, 0]);
    assert_eq!(i16::from_le_bytes([body[4], body[5]]), 23);
    assert_eq!(i16::from_le_bytes([body[6], body[7]]), -1);
    assert_eq!(i16::from_le_bytes([body[8], body[9]]), -1);
    assert_eq!(&body[12..16], [2, 0, 0, 0]);
    let inside = sell(1, 253, 1).unwrap();
    assert_eq!(i16::from_le_bytes([inside[4], inside[5]]), 23);
    assert_eq!(i16::from_le_bytes([inside[6], inside[7]]), 2);
    // The bank is no place to sell from.
    assert!(sell(1, 2000, 1).is_err());
    assert!(sell(1, 5, 0).is_err());
    assert!(sell(0, 5, 1).is_err());
}

#[test]
fn closing_names_both_entities() {
    assert_eq!(end(0x0102, 0x0304).unwrap(), [2, 1, 0, 0, 4, 3, 0, 0]);
    assert!(end(0, 1).is_err());
}

#[test]
fn the_servers_window_answer_is_read() {
    let mut body = request(0x0102, 0x0304, true).unwrap();
    body[12..16].copy_from_slice(&1.25f32.to_le_bytes());
    assert_eq!(
        read(REQUEST_OPCODE, &body).unwrap(),
        Some(Read::Update(MerchantUpdate::Opened {
            merchant_id: 0x0102,
            accepted: true,
            rate: 1.25
        }))
    );
    body[8] = 0;
    assert!(matches!(
        read(REQUEST_OPCODE, &body).unwrap(),
        Some(Read::Update(MerchantUpdate::Opened {
            accepted: false,
            ..
        }))
    ));
    body[12..16].copy_from_slice(&f32::NAN.to_le_bytes());
    assert!(matches!(
        read(REQUEST_OPCODE, &body).unwrap(),
        Some(Read::Update(MerchantUpdate::Opened { rate, .. })) if (rate - 1.0).abs() < f32::EPSILON
    ));
    assert!(read(REQUEST_OPCODE, &body[..12]).is_err());
    assert_eq!(
        read(END_CONFIRM_OPCODE, &[]).unwrap(),
        Some(Read::Update(MerchantUpdate::Closed))
    );
}

#[test]
fn the_echoes_of_a_purchase_a_sale_and_a_removal_name_their_merchant() {
    let mut bought = buy(0x0102, 0x0304, 7, 5).unwrap();
    bought[24..28].copy_from_slice(&900_u32.to_le_bytes());
    assert_eq!(
        read(BUY_OPCODE, &bought).unwrap(),
        Some(Read::Scoped(
            0x0102,
            MerchantUpdate::Bought {
                slot: 7,
                quantity: 5,
                price: 900
            }
        ))
    );
    assert!(read(BUY_OPCODE, &bought[..31]).is_err());

    let mut sold = sell(0x0102, 22, 2).unwrap();
    sold[16..20].copy_from_slice(&40_u32.to_le_bytes());
    assert_eq!(
        read(SELL_OPCODE, &sold).unwrap(),
        Some(Read::Scoped(
            0x0102,
            MerchantUpdate::Sold {
                slot: 22,
                quantity: 2,
                price: 40
            }
        ))
    );
    assert!(read(SELL_OPCODE, &sold[..19]).is_err());
    // An echo from the bank is no sale of the player's own.
    sold[4..6].copy_from_slice(&2000_i16.to_le_bytes());
    assert!(read(SELL_OPCODE, &sold).is_err());

    let removal = [2, 1, 0, 0, 4, 3, 0, 0, 9, 0, 0, 0];
    assert_eq!(
        read(DELETE_OPCODE, &removal).unwrap(),
        Some(Read::Scoped(0x0102, MerchantUpdate::Removed { slot: 9 }))
    );
    assert!(read(DELETE_OPCODE, &removal[..8]).is_err());
    assert_eq!(read(0x1234, &removal).unwrap(), None);
}
