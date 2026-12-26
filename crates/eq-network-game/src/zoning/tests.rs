use super::*;
#[test]
fn an_unavailable_zone_is_named_when_the_world_can() {
    let mut body = [0_u8; 24];
    body[..5].copy_from_slice(b"misty");
    assert_eq!(unavailable(&body).unwrap().as_deref(), Some("misty"));
    // The name may fill its field without a terminator.
    body[..16].copy_from_slice(b"averylongzonenam");
    assert_eq!(
        unavailable(&body).unwrap().as_deref(),
        Some("averylongzonenam")
    );
    assert_eq!(unavailable(&[0; 24]).unwrap(), None);
    body[..6].copy_from_slice(b"mi\x1bsty");
    assert!(unavailable(&body).is_err());
    assert!(unavailable(&[0; 16]).is_err());
    assert!(unavailable(&[0; 25]).is_err());
}

#[test]
fn denial_preserves_signed_codes_and_validates_character_before_reporting() {
    let pending = ZoneOffer {
        zone_id: 42,
        instance_id: 0,
        position: Position::default(),
        reason: 0,
        to_bind: false,
        solicited: false,
    };
    let mut body = pending.response("Example").unwrap().body;
    let read = |body: &[u8]| ZoneAnswer::titanium(body).unwrap();
    for code in [0_i32, -1, -2, -3, -6, -7, -12345, 42, i32::MIN] {
        body[84..88].copy_from_slice(&code.to_le_bytes());
        let rejection = ZoneRejection::Server(code);
        assert_eq!(
            reply(&read(&body), "Example", &pending, (7, 0), 0.0).unwrap(),
            ZoneReply::Denied(rejection)
        );
        assert!(rejection
            .to_string()
            .contains(&format!("server code {code}")));
        assert!(reply(&read(&body), "Other", &pending, (7, 0), 0.0).is_err());
    }
    // `EQEmu`'s SendZoneError names the zone asked for, without an instance or
    // a place, and only its code refuses.
    body[84..88].copy_from_slice(&(-7_i32).to_le_bytes());
    body[68..80].fill(0);
    let named = ZoneOffer {
        instance_id: 34,
        ..pending.clone()
    };
    assert_eq!(
        reply(&read(&body), "Example", &named, (7, 5), 0.0).unwrap(),
        ZoneReply::Denied(ZoneRejection::Server(-7))
    );
    body[84..88].copy_from_slice(&1_i32.to_le_bytes());
    assert_eq!(
        reply(&read(&body), "Example", &pending, (7, 0), 0.0).unwrap(),
        ZoneReply::Approved
    );
    assert!(ZoneAnswer::titanium(&body[..87]).is_err());
}
#[test]
fn same_zone_offer_is_local_but_bind_and_instance_changes_require_transfer() {
    let position = Position {
        x: -4.0,
        y: 8.0,
        z: 2.0,
        heading: 64.0,
    };
    let mut offer = ZoneOffer {
        zone_id: 22,
        instance_id: 3,
        position,
        reason: 1,
        to_bind: false,
        solicited: true,
    };
    assert_eq!(offer.local_position((22, 3)), Some(position));
    assert!(offer.local_position((22, 0)).is_none());
    assert!(offer.local_position((21, 3)).is_none());
    offer.to_bind = true;
    assert!(offer.local_position((22, 3)).is_none());
    offer.to_bind = false;
    offer.zone_id = 0;
    assert!(offer.local_position((0, 3)).is_none());
}

/// `EQEmu` picks a public instance for a request that names none.
#[test]
fn an_approval_stands_wherever_it_leads_but_to_the_current_zone() {
    let answer = |zone_id, instance_id| ZoneAnswer {
        character: "Example".into(),
        zone_id,
        instance_id,
        position: Some((1.0, 2.0, 3.0)),
        success: 1,
    };
    let ask = |zone_id, instance_id| ZoneOffer {
        zone_id,
        instance_id,
        position: Position::default(),
        reason: 0,
        to_bind: false,
        solicited: false,
    };
    let rewind = ZoneReply::Rewind(Position {
        x: 1.0,
        y: 2.0,
        z: 3.0,
        heading: 64.0,
    });
    // What was asked for, what was answered, the zone the player is in, and
    // whether the player leaves it.
    for (asked, answered, current, leaves) in [
        ((42, 0), (42, 0), (7, 0), true),
        ((42, 0), (42, 34), (7, 0), true),
        ((42, 34), (42, 34), (7, 0), true),
        ((42, 34), (42, 35), (7, 0), true),
        ((42, 34), (42, 0), (7, 0), true),
        ((42, 0), (43, 0), (7, 0), true),
        // Out of an instance, a cancel names the zone with it or without.
        ((42, 0), (7, 5), (7, 5), false),
        ((42, 0), (7, 0), (7, 5), false),
        ((42, 0), (7, 6), (7, 5), true),
        // `EQEmu` cancels every crossing to the zone the player is in, which
        // an instance does not hide.
        ((7, 0), (7, 5), (7, 5), false),
        ((7, 0), (7, 0), (7, 5), false),
        // From one instance of a zone to another.
        ((7, 6), (7, 6), (7, 5), true),
        ((7, 6), (7, 5), (7, 5), false),
    ] {
        let (zone_id, instance_id) = answered;
        let read = reply(
            &answer(zone_id, instance_id),
            "Example",
            &ask(asked.0, asked.1),
            current,
            64.0,
        );
        let expected = if leaves {
            ZoneReply::Approved
        } else {
            rewind.clone()
        };
        assert_eq!(
            read.unwrap(),
            expected,
            "{asked:?} {answered:?} in {current:?}"
        );
    }
}

#[test]
fn current_zone_success_is_a_rewind_not_a_handoff() {
    let pending = ZoneOffer {
        zone_id: 42,
        instance_id: 0,
        position: Position::default(),
        reason: 0,
        to_bind: false,
        solicited: false,
    };
    let mut body = pending.response("Example").unwrap().body;
    body[64..66].copy_from_slice(&7u16.to_le_bytes());
    body[68..72].copy_from_slice(&12.0f32.to_le_bytes());
    body[72..76].copy_from_slice(&(-4.0f32).to_le_bytes());
    body[84..88].copy_from_slice(&1u32.to_le_bytes());
    let answer = ZoneAnswer::titanium(&body).unwrap();
    assert_eq!(
        reply(&answer, "Example", &pending, (7, 0), 64.0).unwrap(),
        ZoneReply::Rewind(Position {
            x: -4.0,
            y: 12.0,
            z: 0.0,
            heading: 64.0
        })
    );
    assert!(reply(&answer, "Other", &pending, (7, 0), 64.0).is_err());
    assert_eq!(
        reply(&answer, "Example", &pending, (8, 0), 64.0).unwrap(),
        ZoneReply::Approved
    );
    let bind = ZoneOffer {
        zone_id: 0,
        to_bind: true,
        ..pending.clone()
    };
    assert_eq!(
        reply(&answer, "Example", &bind, (7, 0), 64.0).unwrap(),
        ZoneReply::Approved
    );
    // An answer without coordinates cancels where the player stands.
    let unplaced = ZoneAnswer {
        position: None,
        ..answer.clone()
    };
    assert_eq!(
        reply(&unplaced, "Example", &pending, (7, 0), 64.0).unwrap(),
        ZoneReply::Denied(ZoneRejection::Cancelled)
    );
    body[72..76].copy_from_slice(&f32::NAN.to_le_bytes());
    let answer = ZoneAnswer::titanium(&body).unwrap();
    assert!(reply(&answer, "Example", &pending, (7, 0), 64.0).is_err());
}

#[test]
fn a_same_zone_evacuation_zones_back_in_through_world() {
    // EQEmu offers an evacuation within zone 7 as a transfer to stand-in
    // zone 1, then answers success for zone 7 without coordinates.
    let mut offer = [0; 24];
    offer[..2].copy_from_slice(&1u16.to_le_bytes());
    let pending = super::offer(0x7834, &offer).unwrap();
    assert!(pending.solicited);
    let mut body = pending.response("Example").unwrap().body;
    body[64..66].copy_from_slice(&7u16.to_le_bytes());
    body[68..80].fill(0);
    body[84..88].copy_from_slice(&1u32.to_le_bytes());
    let answer = ZoneAnswer::titanium(&body).unwrap();
    assert_eq!(
        reply(&answer, "Example", &pending, (7, 0), 64.0).unwrap(),
        ZoneReply::Approved
    );
}
#[test]
fn server_offers_preserve_axes_reason_and_instance() {
    let mut body = [0; 24];
    body[..2].copy_from_slice(&9u16.to_le_bytes());
    body[2..4].copy_from_slice(&3u16.to_le_bytes());
    for (offset, value) in [(4, -2f32), (8, 5.0), (12, 8.0), (16, 64.0)] {
        body[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    body[20..].copy_from_slice(&42u32.to_le_bytes());
    let request = offer(0x7834, &body).unwrap();
    assert_eq!(
        (request.position.x, request.position.y, request.reason),
        (5.0, -2.0, 42)
    );
    let response = request.response("Example").unwrap();
    assert_eq!(response.opcode, CHANGE_OPCODE);
    let mut response = response.body;
    assert_eq!(&response[68..72], &(-2f32).to_le_bytes());
    let read = |body: &[u8]| ZoneAnswer::titanium(body).unwrap();
    assert!(!approved(&read(&response), "Example").unwrap());
    response[84..].copy_from_slice(&1i32.to_le_bytes());
    assert!(approved(&read(&response), "Example").unwrap());
    assert!(approved(&read(&response), "Other").is_err());
    body[20..].fill(0);
    let bind = offer(0x385e, &body).unwrap();
    assert_eq!(
        (bind.position.x, bind.position.y, bind.reason),
        (-2.0, 5.0, 10)
    );
    body[4..8].copy_from_slice(&f32::NAN.to_le_bytes());
    assert!(offer(0x385e, &body).is_err());
}
#[test]
fn titanium_departs_with_a_save_and_its_own_spawn() {
    // A save with no place is still checksummed, as the program always
    // checksums it.
    let empty = titanium_save_on_zone(&Save::default());
    assert_eq!((empty.opcode, empty.body.len()), (0x1540, 192));
    assert_eq!(&empty.body[..4], &save_checksum(&[0; 0xb8]).to_le_bytes());
    assert!(empty.body[4..].iter().all(|byte| *byte == 0));
    // An ordinary save carries the place and heading, with no vehicle.
    let ordinary = titanium_save_on_zone(&Save {
        position: Some(Position {
            x: 10.0,
            y: 20.0,
            z: -3.5,
            heading: 127.5,
        }),
        vehicle: None,
    });
    assert_eq!(&ordinary.body[5..9], &20.0f32.to_le_bytes());
    assert_eq!(&ordinary.body[9..13], &10.0f32.to_le_bytes());
    assert_eq!(&ordinary.body[13..17], &(-3.5f32).to_le_bytes());
    assert_eq!(&ordinary.body[17..21], &127u32.to_le_bytes());
    assert_eq!(
        &ordinary.body[..4],
        &save_checksum(&ordinary.body[5..5 + 0xb8]).to_le_bytes()
    );
    assert!(ordinary.body[21..].iter().all(|byte| *byte == 0));
    let aboard = titanium_save_on_zone(&Save {
        position: Some(Position {
            x: 1.5,
            y: -2.0,
            z: 20.0,
            heading: 128.0,
        }),
        vehicle: Some("Sabrina00".into()),
    });
    assert_eq!(aboard.body.len(), 0xc0);
    assert_eq!(
        &aboard.body[..4],
        &save_checksum(&aboard.body[5..5 + 0xb8]).to_le_bytes()
    );
    assert_eq!(aboard.body[4], 0);
    // The save writes its position as the zone request does.
    let request = titanium_answer(
        "Tester",
        (4, 0),
        Position {
            x: 1.5,
            y: -2.0,
            z: 20.0,
            heading: 128.0,
        },
        2,
    )
    .unwrap();
    assert_eq!(&aboard.body[5..17], &request.body[68..80]);
    assert_eq!(&aboard.body[5..9], &(-2.0f32).to_le_bytes());
    assert_eq!(&aboard.body[9..13], &1.5f32.to_le_bytes());
    assert_eq!(&aboard.body[13..17], &20.0f32.to_le_bytes());
    // The heading, cut to a whole number, then the unidentified values
    // stay zero.
    assert_eq!(&aboard.body[17..21], &128u32.to_le_bytes());
    assert!(aboard.body[21..0x6d].iter().all(|byte| *byte == 0));
    assert_eq!(&aboard.body[0x6d..0x6d + 10], b"Sabrina00\0");
    assert!(aboard.body[0x6d + 9..].iter().all(|byte| *byte == 0));
    assert_eq!(
        titanium_depart(7),
        EncodedCommand {
            opcode: 0x55bc,
            body: vec![7, 0, 0, 0],
        }
    );
}

#[test]
fn the_saves_heading_is_cut_toward_zero() {
    // As recorded: 479.5 saved 479, and -1 saved 0xffffffff.
    assert_eq!(
        [479.5, 10.9, 0.0, -1.0, -1.5, f32::NAN, 1e10].map(whole),
        [479, 10, 0, -1, -1, 0, i32::MAX]
    );
    let save = titanium_save_on_zone(&Save {
        position: Some(Position {
            heading: -1.0,
            ..Position::default()
        }),
        vehicle: None,
    });
    assert_eq!(&save.body[17..21], &[0xff; 4]);
}

#[test]
fn an_event_save_is_the_zone_saves_body_with_its_reason() {
    let save = Save {
        position: Some(Position {
            x: 10.0,
            y: -20.5,
            z: 3.25,
            heading: 479.5,
        }),
        vehicle: Some("Boat".into()),
    };
    let zone = titanium_save_on_zone(&save);
    for (reason, value) in [
        (save_reason::ROLEPLAY, 0x0a),
        (save_reason::ANONYMOUS, 0x0b),
        (save_reason::MERCHANT_CLOSED, 0x14),
        (save_reason::LOOT_ENDED, 0x15),
    ] {
        let event = titanium_event_save(&save, reason);
        assert_eq!(event.opcode, 0x736b);
        assert_eq!(event.body.len(), 0xc0);
        assert_eq!(event.body[4], value);
        // The checksum covers +5 on, so the reason leaves it as is.
        let mut unreasoned = event.body.clone();
        unreasoned[4] = 0;
        assert_eq!(unreasoned, zone.body);
    }
    assert_eq!(zone.body[4], 0);
}

#[test]
fn titanium_death_keeps_the_last_hit_with_the_full_spawn_ids() {
    use crate::world::{titanium_update, WorldEvent};

    for (kind, spell_id, amount) in [
        (3u8, u16::MAX, 19i32),
        (231, 412, 56),
        (0, 0, 0),
        (255, 512, i32::MIN),
        (42, 1, i32::MAX),
    ] {
        let mut body = [0xff; 32];
        body[..4].copy_from_slice(&0x1234_0049_u32.to_le_bytes());
        body[4..8].copy_from_slice(&0x5678_0028_u32.to_le_bytes());
        body[8..12].copy_from_slice(&74u32.to_le_bytes());
        body[12..16].copy_from_slice(&9u32.to_le_bytes());
        body[16..18].copy_from_slice(&spell_id.to_le_bytes());
        body[20] = kind;
        body[24..28].copy_from_slice(&amount.to_le_bytes());
        let Some(WorldEvent::Death(read)) = titanium_update(0x6160, &body).unwrap() else {
            panic!("expected one death");
        };
        assert_eq!(read.spawn_id, 0x1234_0049);
        assert_eq!(read.killer_id, 0x5678_0028);
        assert_eq!(read.corpse_id, 74);
        let mut hit = [0; 23];
        hit[..2].copy_from_slice(&73u16.to_le_bytes());
        hit[2..4].copy_from_slice(&40u16.to_le_bytes());
        hit[4] = kind;
        hit[5..7].copy_from_slice(&spell_id.to_le_bytes());
        hit[7..11].copy_from_slice(&amount.to_le_bytes());
        assert_eq!(
            read.display_damage(),
            Some(crate::combat::damage(&hit).unwrap())
        );
        assert_eq!(read.bind_zone_id, 0xffff_ff00 | u32::from(kind));
        assert_eq!(
            read.killing_blow,
            Some(KillingBlow {
                kind,
                spell_id,
                amount,
            })
        );
    }
    assert!(titanium_update(0x6160, &[0; 33]).is_err());
}

#[test]
fn truncation_never_becomes_an_offer_or_death() {
    for len in 0..24 {
        assert!(offer(0x7834, &vec![0; len]).is_err());
    }
    for len in 0..21 {
        assert!(offer(0x385e, &vec![0; len]).is_err());
    }
    for len in 0..32 {
        assert!(death(&vec![0; len]).is_err());
    }
    let mut body = [0; 32];
    body[..4].copy_from_slice(&19u32.to_le_bytes());
    body[20..24].copy_from_slice(&9u32.to_le_bytes());
    assert_eq!(death(&body).unwrap().bind_zone_id, 9);
    assert_eq!(death(&body).unwrap().spawn_id, 19);
}

#[test]
fn the_save_checksum_is_the_inverse_of_the_ordinary_crc32() {
    // The ordinary CRC-32 check value of "123456789" is 0xcbf43926.
    assert_eq!(save_checksum(b"123456789"), !0xcbf4_3926);
    assert_eq!(save_checksum(&[]), u32::MAX);
}
