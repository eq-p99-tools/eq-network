use super::super::feature::testing;
use super::*;
use eq_network_game::confirmations::OfferAnswer;
use eq_network_game::confirmations::{
    eqmac_translocate_answer, sacrifice, titanium_sacrifice_answer, titanium_translocate,
    titanium_translocate_answer,
};
use eq_network_game::stamp::Stamp;
use eq_network_game::{stamp::Admitted, zoning::ZoningAnswer};

#[test]
fn replay_history_saturation_never_evicts_an_issued_question() {
    let mut world = World::new(5);
    *world.admitted = Some(Instant::now());
    let mut pending = Pending::<usize>::default();
    let deadline = Instant::now() + TITANIUM_TIMEOUT;
    for id in 0..MAX_ISSUED_CONSENT {
        assert!(pending
            .open(
                &id,
                &world,
                ConsentKind::Resurrection,
                deadline,
                Some(&id.to_le_bytes())
            )
            .is_some());
    }
    let extra = MAX_ISSUED_CONSENT;
    assert!(pending
        .open(
            &extra,
            &world,
            ConsentKind::Resurrection,
            deadline,
            Some(&extra.to_le_bytes())
        )
        .is_none());
    assert!(pending
        .issued_wire
        .contains(0usize.to_le_bytes().as_slice()));
    assert_eq!(pending.current.as_ref().unwrap().offer, extra - 1);
}

#[test]
fn a_sacrifice_is_answered_once_and_only_on_the_players_word() {
    let mut feature = Sacrifice::default();
    let mut world = World::new(5);
    let answer =
        |accept| ClientCommand::Consent(Stamp::now(5).on(ConsentCommand::Sacrifice { accept }));
    let outcome = testing::run(|out| feature.handle(&answer(true), &mut world, out));
    assert!(outcome.sent.is_empty(), "sent {:?}", outcome.sent);
    assert!(outcome.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::OfferAnswer(Admitted {
            event: OfferAnswer::SacrificeRefused { .. },
            ..
        }))
    )));
    // A sacrifice from spawn 581 to the player, spawn 7.
    let body: Vec<u8> = [581u32, 7, 0]
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect();
    let offer = sacrifice(&body).unwrap();
    let outcome = testing::run(|out| {
        feature.observe(
            &Message::Event(WorldEvent::SacrificeOffer(offer.clone())),
            &mut world,
            out,
        )
    });
    outcome.result.unwrap();
    // The offer alone sends nothing.
    assert!(outcome.sent.is_empty(), "sent {:?}", outcome.sent);
    let outcome = testing::run(|out| feature.handle(&answer(false), &mut world, out));
    outcome.result.unwrap();
    assert_eq!(outcome.sent, [titanium_sacrifice_answer(&offer, false)]);
    // The offer is spent.
    let outcome = testing::run(|out| feature.handle(&answer(true), &mut world, out));
    assert!(outcome.sent.is_empty(), "sent {:?}", outcome.sent);
}

fn translocate_record(zone: u32) -> Vec<u8> {
    let mut body = vec![0; 92];
    body[..4].copy_from_slice(&zone.to_le_bytes());
    body[12..18].copy_from_slice(b"Tester");
    body
}

fn answer(offer_id: ConsentId, accept: bool) -> ClientCommand {
    ClientCommand::Consent(Stamp::now(5).on(ConsentCommand::Translocate { offer_id, accept }))
}

#[test]
fn replacement_and_duplicate_translocates_require_the_current_identity() {
    let mut feature = Translocate::new(TITANIUM_TIMEOUT);
    let mut world = World::new(5);
    *world.admitted = Some(Instant::now());
    let offer = |zone| titanium_translocate(&translocate_record(zone)).unwrap();
    let mut see = |offer: &TranslocateOffer| {
        let result = testing::run(|out| {
            feature.observe(&Message::TranslocateOffer(offer.clone()), &mut world, out)
        });
        result.result.unwrap();
        assert_eq!(
            result.sent,
            [] as [eq_network_game::command::EncodedCommand; 0]
        );
        result.events
    };
    let first = offer(4);
    let second = offer(5);
    let id = |events: Vec<ClientEvent>| match events.as_slice() {
        [ClientEvent::World(WorldEvent::TranslocateOffer(offer))] => offer.id,
        _ => panic!("expected a question"),
    };
    let older = id(see(&first));
    assert!(see(&first).is_empty());
    let current = id(see(&second));
    assert_ne!(older, current);
    let other_admission = ConsentId {
        session_id: 4,
        ..current
    };
    for stale in [older, other_admission] {
        let outcome = testing::run(|out| feature.handle(&answer(stale, true), &mut world, out));
        outcome.result.unwrap();
        assert_eq!(
            outcome.sent,
            [] as [eq_network_game::command::EncodedCommand; 0]
        );
        assert!(matches!(
            outcome.events.as_slice(),
            [
                ClientEvent::World(WorldEvent::OfferAnswer(Admitted { session_id: 5, event: OfferAnswer::TranslocateRefused { offer_id, .. } })),
                ClientEvent::Diagnostic(message),
            ] if *offer_id == stale
                && message == "Rejected AnswerTranslocate command: That translocate offer is no longer current."
        ));
    }
    let result = testing::run_on(&super::super::wire::EqMac, |out| {
        feature.handle(&answer(current, false), &mut world, out)
    });
    result.result.unwrap();
    assert_eq!(result.sent, [eqmac_translocate_answer(&second, false)]);
    assert!(matches!(
        result.events.as_slice(),
        [ClientEvent::World(WorldEvent::ConsentClosed { id, closure: ConsentClosure::AnswerSent { accept: false } })] if *id == current
    ));
    let repeated = testing::run(|out| feature.handle(&answer(current, true), &mut world, out));
    repeated.result.unwrap();
    assert_eq!(
        repeated.sent,
        [] as [eq_network_game::command::EncodedCommand; 0]
    );
}

#[test]
fn an_unanswered_titanium_translocate_declines_once_at_its_deadline() {
    let mut feature = Translocate::new(TITANIUM_TIMEOUT);
    let mut world = World::new(5);
    *world.admitted = Some(Instant::now());
    let offer = titanium_translocate(&translocate_record(4)).unwrap();
    let opened =
        testing::run(|out| feature.observe(&Message::TranslocateOffer(offer), &mut world, out));
    opened.result.unwrap();
    assert_eq!(opened.sent, []);
    let [ClientEvent::World(WorldEvent::TranslocateOffer(question))] = opened.events.as_slice()
    else {
        panic!("expected the question");
    };
    let deadline = question.expires_at;
    let before = deadline
        .checked_sub(Duration::from_nanos(1))
        .expect("the fixture deadline has a preceding nanosecond");
    let early = testing::run(|out| feature.tick(before, &mut world, out));
    early.result.unwrap();
    assert!(early.sent.is_empty() && early.events.is_empty());

    let expired = testing::run(|out| feature.tick(deadline, &mut world, out));
    expired.result.unwrap();
    assert_eq!(
        expired.sent,
        [titanium_translocate_answer(&question.offer, false)]
    );
    assert!(matches!(
        expired.events.as_slice(),
        [ClientEvent::World(WorldEvent::ConsentClosed { id, closure: ConsentClosure::Expired })]
            if *id == question.id
    ));
    let repeated = testing::run(|out| feature.tick(deadline, &mut world, out));
    repeated.result.unwrap();
    assert!(repeated.sent.is_empty() && repeated.events.is_empty());

    let late = testing::run(|out| feature.handle(&answer(question.id, true), &mut world, out));
    late.result.unwrap();
    assert_eq!(late.sent, []);
    assert!(matches!(
        late.events.first(),
        Some(ClientEvent::World(WorldEvent::OfferAnswer(Admitted { event: OfferAnswer::TranslocateRefused { offer_id, .. }, .. })))
            if *offer_id == question.id
    ));
}

#[test]
fn p99_completion_requires_a_current_exact_yes_and_is_consumed_once() {
    use eq_network_game::confirmations::TRANSLOCATE_OPCODE;

    let message = |zone, answer: u32| {
        let mut body = translocate_record(zone);
        body[4..8].copy_from_slice(&2000u32.to_le_bytes());
        body[76..80].copy_from_slice(&12.0f32.to_le_bytes());
        body[80..84].copy_from_slice(&34.0f32.to_le_bytes());
        body[88..].copy_from_slice(&answer.to_le_bytes());
        eq_network_game::message::titanium(TRANSLOCATE_OPCODE, &body).remove(0)
    };
    let mut feature = Translocate::project1999();
    let mut world = World::new(5);
    let mut player = testing::player(7);
    player.position.heading = 64.0;
    world.player.admit(player);
    *world.zone = (8, 0);
    *world.admitted = Some(Instant::now());
    let complete = message(4, 1);
    testing::run(|out| feature.observe(&complete, &mut world, out))
        .result
        .unwrap();
    assert!(world.take_news().is_empty());

    let offered = testing::run(|out| feature.observe(&message(4, 0), &mut world, out));
    let [ClientEvent::World(WorldEvent::TranslocateOffer(question))] = offered.events.as_slice()
    else {
        panic!("expected the named question");
    };
    assert_eq!(offered.sent, []);
    let selected = testing::run(|out| feature.handle(&answer(question.id, true), &mut world, out));
    assert_eq!(
        selected.sent,
        [titanium_translocate_answer(&question.offer, true)]
    );
    assert!(world.take_news().is_empty());
    assert!(world.lifecycle.pending().is_none());

    testing::run(|out| feature.observe(&message(7, 1), &mut world, out))
        .result
        .unwrap();
    assert!(world.take_news().is_empty());
    testing::run(|out| feature.observe(&complete, &mut world, out))
        .result
        .unwrap();
    assert!(matches!(
        world.take_news().as_slice(),
        [Message::ZoneOffer(move_offer)] if move_offer.zone_id == 4
            && move_offer.reason == 8
            && move_offer.position.heading.to_bits() == 64.0_f32.to_bits()
            && move_offer.position.x.to_bits() == 34.0_f32.to_bits()
            && move_offer.position.y.to_bits() == 12.0_f32.to_bits()
    ));
    testing::run(|out| feature.observe(&complete, &mut world, out))
        .result
        .unwrap();
    assert!(world.take_news().is_empty());

    let replay = testing::run(|out| feature.observe(&message(4, 0), &mut world, out));
    replay.result.unwrap();
    assert!(replay.events.is_empty());
    let offered = testing::run(|out| feature.observe(&message(7, 0), &mut world, out));
    let [ClientEvent::World(WorldEvent::TranslocateOffer(question))] = offered.events.as_slice()
    else {
        panic!("expected a distinct offer");
    };
    let selected = testing::run(|out| feature.handle(&answer(question.id, true), &mut world, out));
    selected.result.unwrap();
    let expired = testing::run(|out| feature.tick(question.expires_at, &mut world, out));
    expired.result.unwrap();
    assert_eq!(expired.sent, []);
    testing::run(|out| feature.observe(&message(7, 1), &mut world, out))
        .result
        .unwrap();
    assert!(world.take_news().is_empty());
}

#[test]
fn death_or_transfer_discards_consent_even_if_the_zone_later_resumes() {
    let offer = titanium_translocate(&translocate_record(4)).unwrap();
    let now = Instant::now();
    let transfer = eq_network_game::zoning::ZoneOffer {
        zone_id: 8,
        instance_id: 0,
        position: eq_network_game::world::Position::default(),
        reason: 0,
        to_bind: false,
        solicited: false,
    };
    for interrupt in [
        Message::Event(WorldEvent::ZoningAnswer(Admitted {
            session_id: 5,
            event: ZoningAnswer::DeathBind,
        })),
        Message::ZoneOffer(transfer),
    ] {
        let mut feature = Translocate::new(TITANIUM_TIMEOUT);
        let mut world = World::new(5);
        *world.admitted = Some(now);
        let opened = testing::run(|out| {
            feature.observe(&Message::TranslocateOffer(offer.clone()), &mut world, out)
        });
        let [ClientEvent::World(WorldEvent::TranslocateOffer(question))] = opened.events.as_slice()
        else {
            panic!("expected the question");
        };
        if let Message::ZoneOffer(offer) = &interrupt {
            world.transfer_offered(offer.clone(), now).unwrap();
        }
        let reset = testing::run(|out| feature.observe(&interrupt, &mut world, out));
        reset.result.unwrap();
        assert_eq!(
            reset.sent,
            [] as [eq_network_game::command::EncodedCommand; 0]
        );
        assert!(matches!(
            reset.events.as_slice(),
            [ClientEvent::World(WorldEvent::ConsentClosed { id, closure: ConsentClosure::Interrupted })]
                if *id == question.id
        ));
        if world.lifecycle.pending().is_some() {
            world.transfer_refused(now).unwrap();
        }
        let result =
            testing::run(|out| feature.handle(&answer(question.id, true), &mut world, out));
        result.result.unwrap();
        assert_eq!(
            result.sent,
            [] as [eq_network_game::command::EncodedCommand; 0]
        );
    }
}
