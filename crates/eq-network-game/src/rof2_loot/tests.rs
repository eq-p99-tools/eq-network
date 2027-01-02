//! Made-up loot messages.
use super::*;

#[test]
fn opening_and_closing_a_corpse_send_its_entity_alone() {
    assert_eq!(request(0x0102).unwrap(), [2, 1, 0, 0]);
    assert_eq!(end(0x0102).unwrap(), [2, 1, 0, 0]);
    assert!(request(0).is_err());
    assert!(end(0).is_err());
}

#[test]
fn an_item_request_names_the_corpses_slot_from_23_and_is_20_bytes() {
    let body = item_request(0x0102, 0x0304, 2, true).unwrap();
    assert_eq!(
        body,
        [2, 1, 0, 0, 4, 3, 0, 0, 25, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]
    );
    assert_eq!(item_request(0x0102, 0x0304, 0, false).unwrap()[8], 23);
    // The last place is slot 56; one more is no slot of a corpse.
    assert_eq!(item_request(1, 1, 33, false).unwrap()[8], 56);
    assert!(item_request(1, 1, 34, false).is_err());
    assert!(item_request(0, 1, 0, false).is_err());
    assert!(item_request(1, 0, 0, false).is_err());
}

#[test]
fn the_servers_echo_and_acknowledgement_are_read() {
    assert_eq!(
        read(REQUEST_OPCODE, &[2, 1, 0, 0]).unwrap(),
        Some(LootUpdate::Listed { corpse_id: 0x0102 })
    );
    assert!(read(REQUEST_OPCODE, &[2, 1, 0]).is_err());
    let mut ack = item_request(0x0102, 0x0304, 2, true).unwrap();
    assert_eq!(
        read(ITEM_OPCODE, &ack).unwrap(),
        Some(LootUpdate::Taken {
            place: 2,
            accepted: true
        })
    );
    ack[12..16].copy_from_slice(&(-1_i32).to_le_bytes());
    assert_eq!(
        read(ITEM_OPCODE, &ack).unwrap(),
        Some(LootUpdate::Taken {
            place: 2,
            accepted: false
        })
    );
    // Only a negative word is a refusal: the server's own request for a
    // plain take carries none.
    ack[12..16].copy_from_slice(&0_i32.to_le_bytes());
    assert_eq!(
        read(ITEM_OPCODE, &ack).unwrap(),
        Some(LootUpdate::Taken {
            place: 2,
            accepted: true
        })
    );
    assert!(read(ITEM_OPCODE, &ack[..16]).is_err());
    // Titanium's first slot is not a place here.
    ack[8] = 22;
    assert!(read(ITEM_OPCODE, &ack).is_err());
    assert_eq!(read(0x1234, &[]).unwrap(), None);
}
