use super::*;

/// A player with a spawn.
const PLAYER: Sender<'static> = Sender {
    name: "Tester",
    spawn_id: Some(7),
};

#[test]
fn spellscribe_uses_the_sender_name_only_on_titanium() {
    let packet = titanium(&Request::SpellScribe, PLAYER).unwrap();
    assert_eq!(
        packet,
        crate::spell_scribe::titanium_request("Tester").unwrap()
    );
    assert!(eqmac(&Request::SpellScribe, PLAYER).is_err());
}

#[test]
fn lfg_goes_only_on_titanium() {
    assert_eq!(
        titanium(&Request::SetLooking(true), PLAYER).unwrap(),
        crate::listing::titanium_looking(true)
    );
    // TAKP's `OP_LFGCommand` is a world-stage message of its own, not
    // read (checklist 6.515).
    assert!(eqmac(&Request::SetLooking(true), PLAYER).is_err());
}

#[test]
fn eqmac_trades_in_its_own_bodies_naming_the_partner() {
    assert_eq!(
        eqmac(&Request::Trade(42), PLAYER).unwrap(),
        exchange::eqmac::request(7, 42).unwrap()
    );
    let answer = |busy: bool| Request::AnswerTrade {
        asker: 50,
        refusal: busy.then_some(exchange::Refusal::Busy),
    };
    assert_eq!(
        eqmac(&answer(false), PLAYER).unwrap(),
        exchange::eqmac::acknowledge(7, 50).unwrap()
    );
    assert_eq!(
        eqmac(&answer(true), PLAYER).unwrap(),
        exchange::eqmac::busy(7, 50).unwrap()
    );
    assert_eq!(
        eqmac(&Request::AcceptTrade { with: 42 }, PLAYER).unwrap(),
        exchange::eqmac::accept(42).unwrap()
    );
    assert_eq!(
        eqmac(&Request::CancelTrade { with: 42 }, PLAYER).unwrap(),
        exchange::eqmac::cancel(7, 42).unwrap()
    );
    // Titanium closes the exchange with this specific partner.
    assert_eq!(
        titanium(&Request::CancelTrade { with: 42 }, PLAYER).unwrap(),
        exchange::cancel(7, 42).unwrap()
    );
}

#[test]
fn titanium_accept_names_the_open_partner_not_the_sender() {
    let packet = titanium(&Request::AcceptTrade { with: 42 }, PLAYER).unwrap();
    assert_eq!(packet.opcode, exchange::ACCEPT_OPCODE);
    assert_eq!(packet.body, [42, 0, 0, 0, 1, 0, 0, 0]);
    assert!(titanium(&Request::AcceptTrade { with: 0 }, PLAYER).is_err());
}

#[test]
fn each_generation_moves_items_in_its_own_numbers() {
    let pick_up = Request::MoveItem {
        from: InventorySlot(22),
        to: InventorySlot::CURSOR,
        quantity: MoveQuantity::Whole,
    };
    assert_eq!(
        titanium(&pick_up, PLAYER).unwrap(),
        inventory::titanium_move(
            InventorySlot(22),
            InventorySlot::CURSOR,
            MoveQuantity::Whole
        )
        .unwrap()
    );
    let mac = eqmac(&pick_up, PLAYER).unwrap();
    assert_eq!(mac.opcode, 0x2c41);
    assert_eq!(&mac.body[4..8], &[0; 4]);
    let charm = Request::MoveItem {
        from: InventorySlot(0),
        to: InventorySlot::CURSOR,
        quantity: MoveQuantity::Whole,
    };
    assert!(eqmac(&charm, PLAYER).is_err());
}

#[test]
fn each_generation_departs_and_answers_a_zone_offer_its_own_way() {
    let answer = |instance_id| Request::AnswerZoneOffer {
        zone_id: 4,
        instance_id,
        position: crate::world::Position::default(),
        reason: 0,
    };
    assert_eq!(
        eqmac(&answer(0), PLAYER).unwrap(),
        crate::quarm::zone_change("Tester", 4, 0).unwrap()
    );
    // EQMac has no instances.
    assert!(eqmac(&answer(2), PLAYER).is_err());
    assert_eq!(
        titanium(&Request::SaveOnZone(zoning::Save::default()), PLAYER).unwrap(),
        crate::zoning::titanium_save_on_zone(&zoning::Save::default())
    );
    assert_eq!(
        titanium(&Request::Depart, PLAYER).unwrap(),
        crate::zoning::titanium_depart(7)
    );
    assert_eq!(
        eqmac(&Request::SaveOnZone(zoning::Save::default()), PLAYER).unwrap(),
        crate::quarm::save_on_zone()
    );
    assert_eq!(
        eqmac(&Request::Depart, PLAYER).unwrap(),
        crate::quarm::depart(7)
    );
}

#[test]
fn only_the_eqmac_client_drops_invisibility_as_its_program_does() {
    use crate::buffs::InvisibilityStep;
    let state = eqmac(
        &Request::DropInvisibility(InvisibilityStep::State(0)),
        PLAYER,
    )
    .unwrap();
    assert_eq!(state.opcode, crate::quarm::ZONE_SPAWN_APPEARANCE);
    assert_eq!(state.body, [7, 0, 3, 0, 0, 0, 0, 0]);
    let fade = InvisibilityStep::Fade {
        slot: 1,
        spell_id: 42,
    };
    let buff = eqmac(&Request::DropInvisibility(fade), PLAYER).unwrap();
    assert_eq!(buff.opcode, crate::buffs::EQMAC_BUFF_OPCODE);
    assert_eq!(buff.body, crate::buffs::eqmac_fade(7, fade).unwrap());
    assert!(titanium(&Request::DropInvisibility(fade), PLAYER).is_err());
}

#[test]
fn only_the_eqmac_client_reports_that_it_bled_out() {
    assert_eq!(
        eqmac(&Request::BledOut { level: 34 }, PLAYER).unwrap(),
        crate::quarm::bled_out(7, 34).unwrap()
    );
    // Without a spawn there is no one to report.
    let unspawned = Sender {
        spawn_id: None,
        ..PLAYER
    };
    assert!(eqmac(&Request::BledOut { level: 34 }, unspawned).is_err());
    assert!(titanium(&Request::BledOut { level: 34 }, PLAYER).is_err());
}

#[test]
fn only_titanium_sends_the_task_requests() {
    use crate::tasks::{TaskKind, TaskSlot};
    let requests = [
        Request::AcceptTask {
            kind: TaskKind::Quest,
            task_id: 9,
            giver: 77,
        },
        Request::CancelTask(TaskSlot {
            kind: TaskKind::Quest,
            slot: 3,
        }),
        Request::TaskHistory(2),
        Request::TaskTimers,
    ];
    let opcodes: Vec<_> = requests
        .iter()
        .map(|request| titanium(request, PLAYER).unwrap().opcode)
        .collect();
    assert_eq!(opcodes, [0x207f, 0x3ba8, 0x5df4, 0x6a1d]);
    for request in &requests {
        assert!(eqmac(request, PLAYER).is_err(), "{request:?}");
    }
}

#[test]
fn each_generation_sends_a_shield_in_its_own_width() {
    let packet = titanium(&Request::Shield(42), PLAYER).unwrap();
    assert_eq!((packet.opcode, packet.body), (0x3fe6, vec![42, 0, 0, 0]));
    assert!(titanium(&Request::Shield(0), PLAYER).is_err());
    // TAKP's and Quarm's 2-byte `Shielding_Struct` (6.603 G2).
    let packet = eqmac(&Request::Shield(0x0142), PLAYER).unwrap();
    assert_eq!((packet.opcode, packet.body), (0x4b42, vec![0x42, 0x01]));
    assert!(eqmac(&Request::Shield(0), PLAYER).is_err());
}

#[test]
fn each_generation_asks_for_a_surname_in_the_same_record_under_its_own_opcode() {
    let body = crate::names::surname_request(PLAYER.name, "Exemplum").unwrap();
    for (packet, opcode) in [
        (
            titanium(&Request::Surname("Exemplum".into()), PLAYER),
            0x4668,
        ),
        (eqmac(&Request::Surname("Exemplum".into()), PLAYER), 0xc441),
    ] {
        let packet = packet.unwrap();
        assert_eq!((packet.opcode, &packet.body), (opcode, &body));
    }
    assert!(titanium(&Request::Surname("Ex\tample".into()), PLAYER).is_err());
    // A quoted word's spaces go (read R49-10).
    assert!(titanium(&Request::Surname("Ex ample".into()), PLAYER).is_ok());
    assert!(eqmac(&Request::Surname(String::new()), PLAYER).is_err());
}

#[test]
fn each_generation_sends_its_own_aa_action() {
    use crate::alternate_advancement::Action;
    let train = Request::AlternateAdvancement(Action::Train { rank_id: 9 });
    let sent = titanium(&train, PLAYER).unwrap();
    assert_eq!(
        (sent.opcode, sent.body),
        (0x0681, vec![3, 0, 0, 0, 9, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])
    );
    assert!(titanium(
        &Request::AlternateAdvancement(Action::Split { percentage: 101 }),
        PLAYER
    )
    .is_err());
    // TAKP's is 256 bytes of text on its own opcode (N4).
    let text = eqmac(&train, PLAYER).unwrap();
    assert_eq!((text.opcode, text.body.len()), (0x1442, 256));
    assert_eq!(&text.body[..6], b"buy 9\0");
}

#[test]
fn titanium_and_eqmac_search_the_bazaar_and_only_titanium_browses() {
    let criteria = crate::bazaar::BazaarCriteria::default();
    let searched = titanium(&Request::BazaarSearch(criteria.clone()), PLAYER).unwrap();
    assert_eq!(
        (searched.opcode, searched.body.len()),
        (0x1ee9, crate::bazaar::SEARCH_LENGTH)
    );
    let welcomed = titanium(&Request::BazaarWelcome, PLAYER).unwrap();
    assert_eq!(
        (welcomed.opcode, welcomed.body),
        (0x1ee9, crate::bazaar::welcome())
    );
    let long = crate::bazaar::BazaarCriteria {
        name: "a".repeat(64),
        ..criteria.clone()
    };
    assert!(titanium(&Request::BazaarSearch(long), PLAYER).is_err());
    let mac = eqmac(&Request::BazaarSearch(criteria.clone()), PLAYER).unwrap();
    assert_eq!(
        (mac.opcode, mac.body),
        (0x1142, crate::bazaar::eqmac::search(&criteria).unwrap())
    );
    let mac_welcome = eqmac(&Request::BazaarWelcome, PLAYER).unwrap();
    assert_eq!(
        (mac_welcome.opcode, mac_welcome.body),
        (0x1142, crate::bazaar::eqmac::welcome())
    );
    let bounded = crate::bazaar::BazaarCriteria {
        min_level: Some(10),
        ..criteria
    };
    assert!(eqmac(&Request::BazaarSearch(bounded), PLAYER).is_err());
    let clicked = titanium(&Request::BrowseTrader(312), PLAYER).unwrap();
    assert_eq!(
        (clicked.opcode, clicked.body),
        (0x35e8, crate::bazaar::browse(312).to_vec())
    );
    let ended = titanium(&Request::EndBrowse(312), PLAYER).unwrap();
    assert_eq!(
        (ended.opcode, ended.body),
        (0x524e, crate::bazaar::end_browse(312).to_vec())
    );
    assert!(eqmac(&Request::BrowseTrader(312), PLAYER).is_err());
    assert!(eqmac(&Request::EndBrowse(312), PLAYER).is_err());
}

#[test]
fn only_titanium_saves_sets_and_sets_the_belt() {
    let saved = titanium(
        &Request::SaveBandolier {
            set: 1,
            name: "Melee".into(),
        },
        PLAYER,
    )
    .unwrap();
    assert_eq!(
        (saved.opcode, saved.body),
        (0x6f0c, crate::bandolier::save(1, "Melee").unwrap().to_vec())
    );
    let cleared = titanium(&Request::ClearBandolier(1), PLAYER).unwrap();
    assert_eq!(cleared.body, crate::bandolier::clear(1).unwrap().to_vec());
    let belt = titanium(
        &Request::SetPotionBelt {
            slot: 2,
            item_id: 13_005,
        },
        PLAYER,
    )
    .unwrap();
    assert_eq!((belt.opcode, belt.body.len()), (0x0719, 12));
    let swapped = titanium(&Request::SwapBandolier(3), PLAYER).unwrap();
    assert_eq!(
        (swapped.opcode, swapped.body),
        (0x6f0c, crate::bandolier::swap_to(3).unwrap().to_vec())
    );
    assert!(titanium(&Request::SwapBandolier(4), PLAYER).is_err());
    assert!(eqmac(&Request::SwapBandolier(0), PLAYER).is_err());
    assert!(titanium(&Request::ClearBandolier(4), PLAYER).is_err());
    assert!(eqmac(&Request::ClearBandolier(1), PLAYER).is_err());
    assert!(eqmac(
        &Request::ClearPotionBelt {
            slot: 0,
            item_id: 1
        },
        PLAYER
    )
    .is_err());
}

#[test]
fn only_titanium_asks_for_and_chooses_titles() {
    let asked = titanium(&Request::RequestTitles, PLAYER).unwrap();
    assert_eq!((asked.opcode, asked.body.len()), (0x5eba, 0));
    let chosen = titanium(
        &Request::SetTitle {
            title_id: 7,
            suffix: true,
        },
        PLAYER,
    )
    .unwrap();
    assert_eq!(
        (chosen.opcode, chosen.body),
        (0x1f22, vec![1, 0, 0, 0, 7, 0, 0, 0])
    );
    assert!(eqmac(&Request::RequestTitles, PLAYER).is_err());
    assert!(eqmac(
        &Request::SetTitle {
            title_id: 7,
            suffix: false
        },
        PLAYER
    )
    .is_err());
}

#[test]
fn titanium_requests_are_the_packets_the_codecs_build() {
    assert_eq!(
        titanium(&Request::Camp, PLAYER).unwrap(),
        command::titanium_camp()
    );
    // `/yell` and `/stopcast` send empty bodies (R45); the Mac-era
    // generation sends an empty yell at its own opcode (6.604 E2).
    for (request, opcode) in [(Request::YellForHelp, 0x61ef), (Request::StopSong, 0x4839)] {
        let packet = titanium(&request, PLAYER).unwrap();
        assert_eq!((packet.opcode, packet.body.len()), (opcode, 0));
    }
    let packet = eqmac(&Request::YellForHelp, PLAYER).unwrap();
    assert_eq!((packet.opcode, packet.body.len()), (0xda41, 0));
    // An emote's animation is the 4-byte animation record (R47).
    let packet = titanium(&Request::EmoteAnimation(0x4d), PLAYER).unwrap();
    assert_eq!(packet.opcode, 0x2acf);
    assert_eq!(&packet.body[2..], [10, 0x4d]);
    assert!(eqmac(&Request::EmoteAnimation(0x4d), PLAYER).is_err());
    assert_eq!(
        titanium(&Request::Posture(Posture::Sitting), PLAYER).unwrap(),
        command::titanium_posture(7, Posture::Sitting).unwrap()
    );
    assert_eq!(
        titanium(
            &Request::Pet {
                command: PetCommand::Attack,
                target: Some(9),
            },
            PLAYER
        )
        .unwrap(),
        pets::command(PetCommand::Attack, Some(9))
    );
    assert_eq!(
        titanium(&Request::DropCorpse { corpse: None }, PLAYER).unwrap(),
        corpses::release(None).unwrap()
    );
    // Training names the guildmaster, and opening and leaving the player.
    assert_eq!(
        titanium(&Request::OpenTraining(42), PLAYER).unwrap(),
        training::titanium_open(42, 7)
    );
    assert_eq!(
        titanium(
            &Request::Train {
                trainer: 42,
                skill: 30
            },
            PLAYER
        )
        .unwrap(),
        training::titanium_train(42, 30).unwrap()
    );
    assert_eq!(
        titanium(
            &Request::Practice {
                trainer: 42,
                subject: training::TrainingSubject::Language(5)
            },
            PLAYER
        )
        .unwrap(),
        training::titanium_practice(42, training::TrainingSubject::Language(5)).unwrap()
    );
    assert_eq!(
        titanium(&Request::EndTraining(42), PLAYER).unwrap(),
        training::titanium_end(42, 7)
    );
    // What a packet cannot carry is refused, as the codec refuses it.
    assert!(titanium(&Request::Trade(7), PLAYER).is_err());
    // A packet repeating the sender takes their name and spawn.
    for held in [None, Some(doors::HeldItem { id: 1001, skill: 0 })] {
        let door = Request::ClickDoor { door_id: 3, held };
        assert_eq!(
            titanium(&door, PLAYER).unwrap(),
            doors::titanium_click(3, 7, held)
        );
        // EQMac's program refuses a click with an item on the cursor.
        assert_eq!(eqmac(&door, PLAYER).is_ok(), held.is_none());
    }
    assert_eq!(
        titanium(&Request::SummonCorpse("Tester's corpse4".into()), PLAYER).unwrap(),
        corpses::summon("Tester's corpse4", "Tester").unwrap()
    );
    // Without a spawn, those packets are refused as their codecs refuse
    // a zero spawn.
    let unspawned = Sender {
        spawn_id: None,
        ..PLAYER
    };
    assert!(titanium(&Request::AcceptTrade { with: 42 }, unspawned).is_err());
    // Another player's request is taken, or answered as busy.
    let answer = |busy: bool| Request::AnswerTrade {
        asker: 50,
        refusal: busy.then_some(exchange::Refusal::Busy),
    };
    assert_eq!(
        titanium(&answer(false), PLAYER).unwrap(),
        exchange::acknowledge(7, 50).unwrap()
    );
    assert_eq!(
        titanium(&answer(true), PLAYER).unwrap(),
        exchange::busy(7, 50).unwrap()
    );
}

#[test]
fn mac_training_requests_name_the_player() {
    // TAKP and Quarm (6.597): the Mac program's own bytes, the player's
    // spawn in every one; the session holds languages, not the codec.
    assert_eq!(
        eqmac(&Request::OpenTraining(42), PLAYER).unwrap(),
        training::eqmac_open(42, 7)
    );
    assert_eq!(
        eqmac(
            &Request::Train {
                trainer: 42,
                skill: 30
            },
            PLAYER
        )
        .unwrap(),
        training::eqmac_practice(42, 7, training::TrainingSubject::Skill(30)).unwrap()
    );
    assert_eq!(
        eqmac(
            &Request::Practice {
                trainer: 42,
                subject: training::TrainingSubject::Language(5)
            },
            PLAYER
        )
        .unwrap(),
        training::eqmac_practice(42, 7, training::TrainingSubject::Language(5)).unwrap()
    );
    assert_eq!(
        eqmac(&Request::EndTraining(42), PLAYER).unwrap(),
        training::eqmac_end(42, 7)
    );
}
#[test]
fn each_generation_reports_the_worlds_damage_in_its_own_packet() {
    let fall = Request::EnvironmentalDamage {
        hazard: Hazard::Falling,
        amount: 160,
    };
    assert_eq!(
        titanium(&fall, PLAYER).unwrap(),
        hazards::titanium_damage(7, Hazard::Falling, 160).unwrap()
    );
    assert_eq!(
        eqmac(&fall, PLAYER).unwrap(),
        hazards::eqmac_damage(7, Hazard::Falling, 160).unwrap()
    );
    let unspawned = Sender {
        spawn_id: None,
        ..PLAYER
    };
    assert!(titanium(&fall, unspawned).is_err());
    assert!(eqmac(&fall, unspawned).is_err());
}

#[test]
fn only_automatic_meals_can_use_a_carried_bag_slot_on_both_wires() {
    for meal in [food::Meal::Food, food::Meal::Drink] {
        let request = |slot, by_hand| Request::Consume {
            slot: InventorySlot(slot),
            meal,
            by_hand,
        };
        for slot in [-1, 32, 251, 330, 331, 340, 2031, 2531, 3031, 4000] {
            assert!(titanium(&request(slot, true), PLAYER).is_err());
            assert!(eqmac(&request(slot, true), PLAYER).is_err());
        }
        for slot in [0, 31] {
            assert!(titanium(&request(slot, true), PLAYER).is_ok());
            assert!(eqmac(&request(slot, true), PLAYER).is_err());
        }
        for slot in [1, 21, 22, 29, 30] {
            assert_eq!(
                titanium(&request(slot, true), PLAYER).unwrap(),
                food::consume(InventorySlot(slot), meal, true)
            );
            assert_eq!(
                eqmac(&request(slot, true), PLAYER).unwrap(),
                food::eqmac_consume(InventorySlot(slot), meal, true).unwrap()
            );
        }
        for slot in [22, 29, 251, 260, 330] {
            assert_eq!(
                titanium(&request(slot, false), PLAYER).unwrap(),
                food::consume(InventorySlot(slot), meal, false)
            );
            assert_eq!(
                eqmac(&request(slot, false), PLAYER).unwrap(),
                food::eqmac_consume(InventorySlot(slot), meal, false).unwrap()
            );
        }
    }
}
