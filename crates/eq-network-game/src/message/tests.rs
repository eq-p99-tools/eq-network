use super::*;

#[test]
fn a_mana_update_is_a_spell_notice_and_a_resource_change() {
    let mut body = vec![0; 16];
    body[..4].copy_from_slice(&120u32.to_le_bytes());
    body[4..8].copy_from_slice(&80u32.to_le_bytes());
    let messages = titanium(0x4839, &body);
    assert!(matches!(
        messages[..],
        [
            Message::Event(WorldEvent::Spell(_)),
            Message::Event(WorldEvent::Resources {
                mana: 120,
                endurance: 80
            })
        ]
    ));
}

#[test]
fn a_bad_bandolier_field_withdraws_only_the_sets_and_belt() {
    let has = |messages: &[Message], test: fn(&WorldEvent) -> bool| {
        messages
            .iter()
            .any(|message| matches!(message, Message::Event(event) if test(event)))
    };
    let profile = vec![0; 19592];
    let read = titanium(PROFILE_OPCODE, &profile);
    assert!(has(
        &read,
        |event| matches!(event, WorldEvent::Bandoliers(sets) if sets.iter().all(Option::is_none))
    ));
    assert!(has(&read, |event| matches!(
        event,
        WorldEvent::PotionBelt(_)
    )));
    let unreadable = |messages: &[Message]| {
        messages
            .iter()
            .filter(|message| matches!(message, Message::Unreadable { .. }))
            .count()
    };
    let before = unreadable(&read);
    // The first set's name with no end within its 32 bytes.
    let mut bad = profile;
    bad[6164..6196].fill(b'a');
    let read = titanium(PROFILE_OPCODE, &bad);
    assert_eq!(unreadable(&read), before + 1);
    assert!(!has(&read, |event| matches!(
        event,
        WorldEvent::Bandoliers(_) | WorldEvent::PotionBelt(_)
    )));
    assert!(has(&read, |event| matches!(
        event,
        WorldEvent::BandoliersUnknown
    )));
    assert!(has(&read, |event| matches!(event, WorldEvent::Coins(_))));
    assert!(has(&read, |event| matches!(
        event,
        WorldEvent::BuffSnapshot(_)
    )));
}

#[test]
fn a_merchant_item_packet_carries_its_serial() {
    let mut fields = vec!["0".to_owned(); 159];
    fields[1] = "Test ration".into();
    fields[4] = "13005".into();
    fields[5] = "25".into();
    fields[11] = "500".into();
    fields[154] = "-1".into();
    let mut text = format!("1|0|30|1250|1|0|90210|0|0|0|0|\"{}\"", fields.join("|"));
    text.push_str(&"|".repeat(10));
    text.push('\0');
    let mut body = crate::merchant::ITEM_PACKET_KIND.to_le_bytes().to_vec();
    body.extend_from_slice(text.as_bytes());
    let [Message::MerchantView {
        serial: Some(90_210),
        length,
        item: Ok(item),
    }] = &titanium(0x3397, &body)[..]
    else {
        panic!("a merchant view");
    };
    assert_eq!((item.slot, item.price, item.quantity), (30, 1250, 1));
    assert_eq!(*length, body.len());
    // A merchant item the merchant's reader refuses is still the
    // merchant's view, so a browse can end on it.
    let broken = &body[..20];
    assert!(matches!(
        titanium(0x3397, broken)[..],
        [Message::MerchantView {
            serial: None,
            length: 20,
            item: Err(_),
        }]
    ));
}

#[test]
fn a_trader_click_sign_and_shop_end_are_bazaar_events() {
    let answer: Vec<u8> = [312_u32, 0, 0, 1]
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect();
    assert!(matches!(
        titanium(crate::bazaar::BROWSE_OPCODE, &answer)[..],
        [Message::Event(WorldEvent::Bazaar(
            crate::bazaar::BazaarEvent::Admitted {
                trader: 312,
                approved: true
            }
        ))]
    ));
    assert!(matches!(
        titanium(crate::bazaar::BROWSE_OPCODE, &answer[..8])[..],
        [Message::Unreadable { .. }]
    ));
    let mut sign = vec![0; crate::bazaar::SIGN_LENGTH];
    sign[0] = 40;
    sign[4] = 1;
    assert!(matches!(
        titanium(crate::bazaar::SIGN_OPCODE, &sign)[..],
        [Message::Event(WorldEvent::Bazaar(
            crate::bazaar::BazaarEvent::TraderSign {
                spawn: 40,
                on: true
            }
        ))]
    ));
    assert!(matches!(
        titanium(crate::bazaar::SHOP_END_OPCODE, &[])[..],
        [Message::Event(WorldEvent::Bazaar(
            crate::bazaar::BazaarEvent::ShopEnded
        ))]
    ));
}

#[test]
fn a_bazaar_answer_is_an_event_skipped_a_kind_or_unreadable() {
    let mut done = vec![0; 20];
    done[0] = 12;
    assert!(matches!(
        titanium(crate::bazaar::SEARCH_OPCODE, &done)[..],
        [Message::Event(WorldEvent::Bazaar(
            crate::bazaar::BazaarEvent::SearchDone
        ))]
    ));
    let mut costs = vec![0; 14];
    costs[0] = 29;
    assert!(matches!(
        titanium(crate::bazaar::SEARCH_OPCODE, &costs)[..],
        [Message::Skipped(_)]
    ));
    assert!(matches!(
        titanium(crate::bazaar::SEARCH_OPCODE, &[22, 0, 0, 0])[..],
        [Message::UnknownKind(22)]
    ));
    let mut short_row = vec![0; crate::bazaar::ROW_LENGTH - 1];
    short_row[0] = 7;
    assert!(matches!(
        titanium(crate::bazaar::SEARCH_OPCODE, &short_row)[..],
        [Message::Unreadable {
            part: Part::World,
            ..
        }]
    ));
}

#[test]
fn an_eqmac_bazaar_answer_is_a_row_the_end_a_kind_or_unreadable() {
    let mut row = vec![0; crate::bazaar::eqmac::ROW_LENGTH];
    row[0] = 7;
    row[2] = 1;
    row[12..18].copy_from_slice(b"Rusty ");
    assert!(matches!(
        &eqmac(0x1142, &row)[..],
        [Message::Event(WorldEvent::Bazaar(
            crate::bazaar::BazaarEvent::Results(rows)
        ))] if rows.len() == 1
    ));
    let mut done = vec![0; crate::bazaar::eqmac::DONE_LENGTH];
    done[0] = 12;
    assert!(matches!(
        quarm(0x1142, &done)[..],
        [Message::Event(WorldEvent::Bazaar(
            crate::bazaar::BazaarEvent::SearchDone
        ))]
    ));
    assert!(matches!(
        eqmac(0x1142, &[22, 0, 0, 0])[..],
        [Message::UnknownKind(22)]
    ));
    assert!(matches!(
        eqmac(0x1142, &row[..crate::bazaar::eqmac::ROW_LENGTH - 1])[..],
        [Message::Unreadable {
            part: Part::World,
            ..
        }]
    ));
}

#[test]
fn an_action_is_a_spells_the_spin_or_a_kind_no_server_sends() {
    let mut spin = [0u8; 31];
    spin[..4].copy_from_slice(&[0x0b, 0x0a, 0x0b, 0x0a]);
    assert!(matches!(
        titanium(crate::buffs::TITANIUM_ACTION_OPCODE, &spin)[..],
        [Message::Event(WorldEvent::Spun)]
    ));
    let mut melee = spin;
    melee[..4].copy_from_slice(&[7, 0, 8, 0]);
    melee[22] = 1;
    assert!(matches!(
        titanium(crate::buffs::TITANIUM_ACTION_OPCODE, &melee)[..],
        [Message::UnknownKind(1)]
    ));
    melee[22] = 231;
    assert!(matches!(
        titanium(crate::buffs::TITANIUM_ACTION_OPCODE, &melee)[..],
        [Message::Event(WorldEvent::SpellEffect(_))]
    ));
    assert!(matches!(
        titanium(crate::buffs::TITANIUM_ACTION_OPCODE, &melee[..30])[..],
        [Message::Unreadable {
            part: Part::World,
            ..
        }]
    ));
}

#[test]
fn aa_timers_and_experience_are_read_and_an_unreadable_one_says_so() {
    use crate::alternate_advancement::{Update, PROGRESS_OPCODE, TIMER_OPCODE};
    assert!(matches!(
        titanium(TIMER_OPCODE, &[0; 12])[..],
        [Message::AlternateAdvancement(Update::Timer(_))]
    ));
    assert!(matches!(
        titanium(PROGRESS_OPCODE, &[0; 12])[..],
        [Message::AlternateAdvancement(Update::Progress(Some(_)))]
    ));
    // A short timer is only unreadable; short experience also withdraws
    // the last.
    assert!(matches!(
        &titanium(TIMER_OPCODE, &[0; 11])[..],
        [Message::Unreadable { part: Part::World, error }] if error.ends_with("length 11")
    ));
    assert!(matches!(
        &titanium(PROGRESS_OPCODE, &[0; 13])[..],
        [
            Message::Unreadable { part: Part::World, error },
            Message::AlternateAdvancement(Update::Progress(None)),
        ] if error.ends_with("length 13")
    ));
}

#[test]
#[allow(clippy::too_many_lines, reason = "one profile laid out field by field")]
fn the_profile_says_what_is_in_the_spellbook() {
    let mut profile = vec![0; 19592];
    profile[12940..12946].copy_from_slice(b"Tester");
    profile[2312..2316].copy_from_slice(&73u32.to_le_bytes());
    profile[13256] = 1;
    assert!(matches!(
        &titanium(PROFILE_OPCODE, &profile)[..],
        [
            Message::Event(WorldEvent::Raid(crate::raid::RaidUpdate::DelegationExpansion { enabled: Some(false) })),
            Message::AlternateAdvancement(crate::alternate_advancement::Update::Selections(Some(_))),
            Message::AlternateAdvancement(crate::alternate_advancement::Update::Points(Some(_))),
            Message::PointPurchases(crate::purchases::Message::Update(crate::purchases::Update::AdventurePoints(_))),
            Message::PointPurchases(crate::purchases::Message::Update(crate::purchases::Update::LeadershipPoints(_))),
            Message::PointPurchases(crate::purchases::Message::Update(crate::purchases::Update::LeadershipRanks(_))),
            Message::Dyes(_),
            Message::VehicleName(None),
            Message::Event(WorldEvent::Group(crate::group::GroupUpdate::Disbanded)),
            Message::Event(WorldEvent::GuildBank(
                crate::guild_bank::GuildBankUpdate::Banker(false)
            )),
            Message::Event(WorldEvent::BuffSnapshot(_)),
            Message::Event(WorldEvent::Coins(_)),
            Message::Event(WorldEvent::CorpseAutoConsent([Some(false), Some(false), Some(false)])),
            Message::Event(WorldEvent::AutoSplit(true)),
            Message::Event(WorldEvent::PlayedTime(_)),
            Message::Event(WorldEvent::Nourishment(_)),
            Message::Event(WorldEvent::Bandoliers(_)),
            Message::Event(WorldEvent::PotionBelt(_)),
            Message::Event(WorldEvent::CoinsElsewhere { .. }),
            Message::Event(WorldEvent::BoundIn { zone_id: 0 }),
            Message::Event(WorldEvent::SpellBook(book)),
        ] if book.slots()[0] == Some(73)
    ));
    assert!(matches!(
        titanium(PROFILE_OPCODE, &[0; 8])[..],
        [
            Message::Event(WorldEvent::Raid(
                crate::raid::RaidUpdate::DelegationExpansion { enabled: None }
            )),
            Message::Unreadable {
                part: Part::World,
                ..
            },
            Message::AlternateAdvancement(crate::alternate_advancement::Update::Selections(None)),
            Message::AlternateAdvancement(crate::alternate_advancement::Update::Points(None)),
            Message::PointPurchases(crate::purchases::Message::Update(
                crate::purchases::Update::AdventurePoints(_)
            )),
            Message::PointPurchases(crate::purchases::Message::Update(
                crate::purchases::Update::LeadershipPoints(_)
            )),
            Message::PointPurchases(crate::purchases::Message::Update(
                crate::purchases::Update::LeadershipRanks(_)
            )),
            Message::Unreadable {
                part: Part::World,
                ..
            },
            Message::VehicleName(None),
            Message::Unreadable {
                part: Part::World,
                ..
            },
            Message::Unreadable {
                part: Part::World,
                ..
            },
            Message::Unreadable {
                part: Part::World,
                ..
            },
            Message::Unreadable {
                part: Part::World,
                ..
            },
            Message::Event(WorldEvent::CorpseAutoConsent([None, None, None])),
            Message::Unreadable {
                part: Part::World,
                ..
            },
            Message::Unreadable {
                part: Part::World,
                ..
            },
            Message::Unreadable {
                part: Part::World,
                ..
            },
            Message::Unreadable {
                part: Part::World,
                ..
            },
            Message::Event(WorldEvent::BandoliersUnknown),
            Message::Unreadable {
                part: Part::World,
                ..
            },
            Message::Unreadable {
                part: Part::World,
                ..
            },
            Message::Unreadable {
                part: Part::Spells,
                ..
            }
        ]
    ));
    // The primary bind's zone is the first word of `binds[5]` at 24;
    // the second bind is not it (6.524).
    let mut profile = vec![0; 19592];
    profile[24..28].copy_from_slice(&29u32.to_le_bytes());
    profile[44..48].copy_from_slice(&4u32.to_le_bytes());
    assert_eq!(crate::world::titanium_bind_zone(&profile).unwrap(), 29);
    profile[24..28].copy_from_slice(&70_000u32.to_le_bytes());
    assert!(crate::world::titanium_bind_zone(&profile).is_err());
    assert!(crate::world::titanium_bind_zone(&profile[..24]).is_err());
}

#[test]
fn session_exchanges_and_unreadable_packets_say_what_they_are() {
    assert!(matches!(
        titanium(LOGOUT_REPLY_OPCODE, &[])[..],
        [Message::LoggedOut]
    ));
    assert!(matches!(
        &titanium(zoning::HANDOFF_OPCODE, &[1, 2])[..],
        [Message::Handoff(address)] if address == &[1, 2]
    ));
    assert!(matches!(
        titanium(zoning::MOVE_OPCODE, &[0; 3])[..],
        [Message::Unreadable {
            part: Part::ZoneOffer,
            ..
        }]
    ));
    assert!(matches!(
        titanium(0x5394, &[1])[..],
        [Message::Unreadable {
            part: Part::Inventory,
            ..
        }]
    ));
    assert!(titanium(0xffff, &[]).is_empty());
}

#[test]
fn a_zone_header_says_its_sky_and_the_rest_of_its_description() {
    let header = |length: usize| {
        let mut header = vec![0; length];
        header[96..103].copy_from_slice(b"Example");
        header[474] = 1;
        header
    };
    // As GM commands and quests send it again: EQEmu's 740 bytes, of
    // which Titanium takes 700, and EQMac's 572.
    for messages in [
        titanium(crate::zones::TITANIUM_HEADER_OPCODE, &header(740)),
        eqmac(crate::quarm::ZONE_NEW, &header(572)),
    ] {
        assert!(matches!(
            &messages[..],
            [
                Message::Event(WorldEvent::Sky(sky)),
                Message::Event(WorldEvent::ZoneDescription(description)),
            ] if sky.sky == 1 && description.long_name == "Example"
        ));
    }
    // A header too short for its sky says only why it is unreadable.
    assert!(matches!(
        &titanium(crate::zones::TITANIUM_HEADER_OPCODE, &header(740)[..400])[..],
        [Message::Unreadable {
            part: Part::World,
            ..
        }]
    ));
    assert!(matches!(
        &eqmac(crate::quarm::ZONE_NEW, &header(700))[..],
        [Message::Unreadable {
            part: Part::World,
            ..
        }]
    ));
}

#[test]
fn takps_merchant_list_is_one_message_for_the_session() {
    // A list that cannot be read says so; one that can is a
    // `MerchantList` (its records are read in `merchant::eqmac_list`).
    assert!(matches!(
        eqmac(crate::merchant::EQMAC_STOCK_OPCODE, &[0, 0])[..],
        [Message::Unreadable {
            part: Part::World,
            ..
        }]
    ));
}

#[test]
fn eqmac_packets_say_the_same_things_in_their_own_layouts() {
    use crate::quarm::{ZONE_CHANGE_REQUEST, ZONE_LOGOUT, ZONE_LOGOUT_REPLY, ZONE_TO_BIND};
    assert!(matches!(
        eqmac(ZONE_LOGOUT_REPLY, &[])[..],
        [Message::LoggedOut]
    ));
    // The client's own logout, which no server sends, says nothing.
    assert!(eqmac(ZONE_LOGOUT, &[]).is_empty());
    // A despawn, then a health update that says two things.
    assert!(matches!(
        eqmac(0x2940, &[9, 0])[..],
        [Message::Event(WorldEvent::Despawn(9))]
    ));
    let mut health = [0; 12];
    health[..4].copy_from_slice(&7u32.to_le_bytes());
    health[4..8].copy_from_slice(&50i32.to_le_bytes());
    health[8..].copy_from_slice(&100i32.to_le_bytes());
    assert!(matches!(
        eqmac(0xb240, &health)[..],
        [
            Message::Event(WorldEvent::HitPoints { spawn_id: 7, .. }),
            Message::Event(WorldEvent::HealthPercent {
                spawn_id: 7,
                percent: 50
            })
        ]
    ));
    let mut request = [0; 24];
    request[..4].copy_from_slice(&2u32.to_le_bytes());
    assert!(matches!(
        &eqmac(ZONE_CHANGE_REQUEST, &request)[..],
        [Message::ZoneOffer(offer)] if offer.zone_id == 2 && offer.solicited
    ));
    assert!(matches!(
        eqmac(ZONE_CHANGE_REQUEST, &[0; 3])[..],
        [Message::Unreadable {
            part: Part::ZoneOffer,
            ..
        }]
    ));
    // Quarm's move of a dead player to their bind point.
    let mut to_bind = [0; 152];
    to_bind[132..136].copy_from_slice(&4u32.to_le_bytes());
    assert!(matches!(
        &eqmac(ZONE_TO_BIND, &to_bind)[..],
        [Message::ZoneOffer(offer)] if offer.zone_id == 4 && offer.to_bind && offer.solicited
    ));
    assert!(matches!(
        eqmac(0x2940, &[9])[..],
        [Message::Unreadable {
            part: Part::World,
            ..
        }]
    ));
    // An empty inventory, and an item packet that cannot be read, which
    // leaves the inventory untrustworthy.
    assert!(matches!(
        &eqmac(0xf641, &[0, 0])[..],
        [Message::Event(WorldEvent::Inventory(
            crate::inventory::InventoryUpdate::Snapshot(items)
        ))] if items.is_empty()
    ));
    assert!(matches!(
        eqmac(0x3140, &[0; 12])[..],
        [Message::Unreadable {
            part: Part::Inventory,
            ..
        }]
    ));
    // How fed and watered TAKP says the player is.
    assert!(matches!(
        eqmac(0x5741, &[0xb8, 0x0b, 0x70, 0x17, 0])[..],
        [Message::Event(WorldEvent::Nourishment(
            crate::food::Nourishment {
                fatigue: Some(0),
                food: 3000,
                water: 6000
            }
        ))]
    ));
    // A linked item's answer describes it, and never fills a slot.
    let mut linked = [0; 360];
    linked[..14].copy_from_slice(b"Synthetic ring");
    linked[180..182].copy_from_slice(&42u16.to_le_bytes());
    assert!(matches!(
        &eqmac(crate::items::EQMAC_LINK_OPCODE, &linked)[..],
        [Message::Event(WorldEvent::ItemDetails(details))] if details.id == 42
    ));
    assert!(matches!(
        eqmac(crate::items::EQMAC_LINK_OPCODE, &linked[..300])[..],
        [Message::Unreadable {
            part: Part::World,
            ..
        }]
    ));
    assert!(eqmac(0xffff, &[]).is_empty());
}

#[test]
fn a_swing_is_news_for_the_host_on_both_client_generations() {
    use crate::combat::{Animation, ANIMATION_OPCODE, EQMAC_ANIMATION_OPCODE};
    assert!(matches!(
        titanium(ANIMATION_OPCODE, &[9, 0, 10, 5])[..],
        [Message::Event(WorldEvent::Animation(Animation {
            spawn_id: 9,
            action: 5,
            ..
        }))]
    ));
    let mut record = [0; 12];
    record[0] = 9;
    record[4] = 8;
    record[8..].copy_from_slice(&1.0f32.to_le_bytes());
    assert!(matches!(
        eqmac(EQMAC_ANIMATION_OPCODE, &record)[..],
        [Message::Event(WorldEvent::Animation(Animation {
            spawn_id: 9,
            action: 8,
            ..
        }))]
    ));
    // One that cannot be read is the usual diagnostic, and nothing more.
    record[4..8].copy_from_slice(&(-1i32).to_le_bytes());
    for messages in [
        titanium(ANIMATION_OPCODE, &[9, 0, 10]),
        eqmac(EQMAC_ANIMATION_OPCODE, &record[..11]),
        eqmac(EQMAC_ANIMATION_OPCODE, &record),
    ] {
        assert!(matches!(
            messages[..],
            [Message::Unreadable {
                part: Part::World,
                ..
            }]
        ));
    }
}

#[test]
fn takps_money_notice_adds_to_the_purse_and_names_no_one_else() {
    let mut notice = [0, 0, 2, 0, 0, 0, 0, 0];
    notice[4..].copy_from_slice(&5i32.to_le_bytes());
    assert!(matches!(
        eqmac(crate::money::EQMAC_PURSE_OPCODE, &notice)[..],
        [Message::PurseAdded(crate::world::Coins { gold: 5, .. })]
    ));
    notice[0] = 7;
    assert!(matches!(
        eqmac(crate::money::EQMAC_PURSE_OPCODE, &notice)[..],
        [Message::Unreadable {
            part: Part::World,
            ..
        }]
    ));
}

#[test]
fn an_eqmac_translocate_is_an_offer_or_takps_word_to_go() {
    let mut body = vec![0; 92];
    body[..4].copy_from_slice(&4u32.to_le_bytes());
    body[12..18].copy_from_slice(b"Tester");
    let opcode = crate::confirmations::EQMAC_TRANSLOCATE_OPCODE;
    assert!(matches!(
        &eqmac(opcode, &body)[..],
        [Message::TranslocateOffer(offer)] if offer.zone_id == 4
    ));
    body[88..].copy_from_slice(&1u32.to_le_bytes());
    assert!(matches!(
        &eqmac(opcode, &body)[..],
        [Message::ZoneOffer(offer)] if offer.zone_id == 4 && offer.solicited && !offer.to_bind
    ));
    body[88..].copy_from_slice(&(-1i32).to_le_bytes());
    assert!(matches!(
        &eqmac(opcode, &body)[..],
        [Message::Unreadable {
            part: Part::World,
            ..
        }]
    ));
}

#[test]
fn an_eqmac_cast_ending_is_a_spell_notice_and_a_change_in_mana() {
    assert!(matches!(
        eqmac(0x7f41, &[120, 0, 42, 0])[..],
        [
            Message::Event(WorldEvent::Spell(spells::SpellUpdate::Mana {
                spell_id: 42,
                keep_casting: false
            })),
            Message::Event(WorldEvent::Mana(120))
        ]
    ));
    // A profile that cannot be read leaves the spells, the coins, the
    // nourishment, the automatic splitting, the bind point, the group
    // and the AA unknown, and names no boat.
    assert!(matches!(
        eqmac(crate::quarm::ZONE_PLAYER_PROFILE, &[0; 7])[..],
        [
            Message::Unreadable {
                part: Part::Spells,
                ..
            },
            Message::Unreadable {
                part: Part::World,
                ..
            },
            Message::Unreadable {
                part: Part::World,
                ..
            },
            Message::Unreadable {
                part: Part::World,
                ..
            },
            Message::Unreadable {
                part: Part::World,
                ..
            },
            Message::Unreadable {
                part: Part::World,
                ..
            },
            Message::Unreadable {
                part: Part::World,
                ..
            },
            Message::AlternateAdvancement(crate::alternate_advancement::Update::MacSelections(
                None
            )),
            Message::AlternateAdvancement(crate::alternate_advancement::Update::MacPoints(None)),
            Message::VehicleName(None),
        ]
    ));
}

#[test]
fn eqmac_rolls_assists_and_split_refusals_are_read() {
    // A die rolled near the player, and the server's answer to an assist
    // (6.585); a malformed one is a gap, never a crash.
    let mut rolled = [0; 76];
    rolled[0..4].copy_from_slice(&1u32.to_le_bytes());
    rolled[4..8].copy_from_slice(&6u32.to_le_bytes());
    rolled[8..12].copy_from_slice(&4u32.to_le_bytes());
    rolled[12..18].copy_from_slice(b"Roller");
    assert!(matches!(
        &eqmac(crate::socials::EQMAC_ROLL_OPCODE, &rolled)[..],
        [Message::Event(WorldEvent::Roll(roll))]
            if roll.low == 1 && roll.high == 6 && roll.result == 4 && roll.name == "Roller"
    ));
    assert!(matches!(
        &eqmac(crate::socials::EQMAC_ASSIST_OPCODE, &[0x34, 0x12])[..],
        [Message::Event(WorldEvent::Assisted(
            crate::socials::Assisted {
                target: Some(0x1234)
            }
        ))]
    ));
    for (opcode, body) in [
        (crate::socials::EQMAC_ROLL_OPCODE, &rolled[..75]),
        (crate::socials::EQMAC_ASSIST_OPCODE, &[0x34, 0x12, 0, 0][..]),
    ] {
        assert!(matches!(
            eqmac(opcode, body)[..],
            [Message::Unreadable {
                part: Part::World,
                ..
            }]
        ));
    }
    // A consent given to the player, as only the one consented hears it
    // on these servers (6.591).
    let mut consent = [0; 161];
    consent[..6].copy_from_slice(b"Helper");
    consent[64..69].copy_from_slice(b"Owner");
    consent[128] = 1;
    consent[129..138].copy_from_slice(b"all zones");
    assert!(matches!(
        &eqmac(crate::corpses::EQMAC_CONSENT_RESPONSE_OPCODE, &consent)[..],
        [Message::Event(WorldEvent::Consent(given))]
            if given.granted == "Helper" && given.owner == "Owner" && given.given
                && given.zone == "all zones"
    ));
    assert!(matches!(
        eqmac(
            crate::corpses::EQMAC_CONSENT_RESPONSE_OPCODE,
            &consent[..160]
        )[..],
        [Message::Unreadable {
            part: Part::World,
            ..
        }]
    ));
    // A split refused, as the line's number says; the line itself goes
    // as chat.
    let mut refused = vec![0, 0];
    refused.extend_from_slice(&12328u16.to_le_bytes());
    refused.extend_from_slice(&[0; 8]);
    assert!(matches!(
        eqmac(crate::who::eqmac::FORMATTED_OPCODE, &refused)[..],
        [Message::SplitRefused]
    ));
}

#[test]
fn eqmac_aa_packets_are_read_and_an_unreadable_one_says_so() {
    use crate::alternate_advancement::{
        Update, EQMAC_PROGRESS_OPCODE, EQMAC_RANKS_OPCODE, EQMAC_TIMER_OPCODE,
    };
    assert!(matches!(
        eqmac(EQMAC_RANKS_OPCODE, &[0; 227])[..],
        [Message::AlternateAdvancement(Update::MacRanks(Some(_)))]
    ));
    assert!(matches!(
        eqmac(EQMAC_PROGRESS_OPCODE, &[0; 8])[..],
        [Message::AlternateAdvancement(Update::MacProgress(Some(_)))]
    ));
    assert!(matches!(
        eqmac(EQMAC_TIMER_OPCODE, &[0; 12])[..],
        [Message::AlternateAdvancement(Update::MacTimer(_))]
    ));
    assert!(matches!(
        &eqmac(EQMAC_RANKS_OPCODE, &[0; 226])[..],
        [
            Message::Unreadable { part: Part::World, error },
            Message::AlternateAdvancement(Update::MacRanks(None)),
        ] if error.ends_with("length 226")
    ));
    assert!(matches!(
        &eqmac(EQMAC_TIMER_OPCODE, &[0; 256])[..],
        [Message::Unreadable { part: Part::World, error }] if error.ends_with("length 256")
    ));
}

/// What `EQEmu` sends at every zone-in and tells nothing new is skipped; the
/// same messages of another kind, or naming no spawn otherwise, are not.
#[test]
fn titanium_zone_in_repeats_are_skipped() {
    let appearance = |spawn: u16, kind: u16| {
        let mut body = [spawn.to_le_bytes(), kind.to_le_bytes()].concat();
        body.extend(2037_u32.to_le_bytes());
        titanium(crate::listing::APPEARANCE_OPCODE, &body)
    };
    assert!(matches!(appearance(0, 16)[..], [Message::Skipped(_)]));
    assert!(appearance(0, 5).is_empty());
    assert!(matches!(appearance(9, 16)[..], [Message::Event(_)]));
}
