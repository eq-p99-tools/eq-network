use super::super::feature::testing;
use super::*;
use eq_network_game::confirmations::{sacrifice, titanium_sacrifice_answer, OfferAnswer};
use eq_network_game::{stamp::Admitted, stamp::Stamp, zoning::ZoningAnswer};

fn ready(session_id: u64) -> World {
    let mut world = World::new(session_id);
    *world.admitted = Some(Instant::now());
    *world.own_spawn = Some(7);
    world
}

fn offer(caster: u32) -> SacrificeOffer {
    sacrifice(
        &[caster, 7, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>(),
    )
    .unwrap()
}

fn answer(session: u64, id: ConsentId, accept: bool) -> ClientCommand {
    ClientCommand::Consent(Stamp::now(session).on(ConsentCommand::Sacrifice {
        offer_id: id,
        accept,
    }))
}

fn ask(
    feature: &mut Sacrifice,
    world: &mut World,
    offer: &SacrificeOffer,
    now: Instant,
) -> ConsentOffer<SacrificeOffer> {
    let opened = testing::run(|out| {
        out.now = now;
        feature.observe(
            &Message::Event(WorldEvent::SacrificeOffer(offer.clone())),
            world,
            out,
        )
    });
    opened.result.unwrap();
    assert_eq!(
        opened.sent,
        [] as [eq_network_game::command::EncodedCommand; 0]
    );
    let [ClientEvent::World(WorldEvent::SacrificeQuestion(question))] = opened.events.as_slice()
    else {
        panic!("expected the scoped question");
    };
    assert_eq!(question.id.kind, ConsentKind::Sacrifice);
    question.clone()
}

fn refused(events: &[ClientEvent], expected: ConsentId) {
    assert!(matches!(events,
        [ClientEvent::World(WorldEvent::OfferAnswer(Admitted {
            session_id: 5, event: OfferAnswer::SacrificeRefused { offer_id, .. }
        })), ClientEvent::Diagnostic(message)] if *offer_id == expected
            && message == "Rejected AnswerSacrifice command: That sacrifice offer is no longer current."
    ));
}

#[test]
fn sacrifice_yes_and_no_require_an_exact_question_and_answer_only_once() {
    for accept in [false, true] {
        let mut feature = Sacrifice::new(TITANIUM_SACRIFICE_TIMEOUT);
        let mut world = ready(5);
        let absent = ConsentId {
            session_id: 5,
            kind: ConsentKind::Sacrifice,
            sequence: 1,
        };
        let missing =
            testing::run(|out| feature.handle(&answer(5, absent, accept), &mut world, out));
        missing.result.unwrap();
        assert_eq!(
            missing.sent,
            [] as [eq_network_game::command::EncodedCommand; 0]
        );
        refused(&missing.events, absent);

        let source = offer(581);
        let question = ask(&mut feature, &mut world, &source, Instant::now());
        let chosen =
            testing::run(|out| feature.handle(&answer(5, question.id, accept), &mut world, out));
        chosen.result.unwrap();
        assert_eq!(chosen.sent, [titanium_sacrifice_answer(&source, accept)]);
        assert_eq!(
            chosen.sent[0].body,
            [581, 7, u32::from(accept)]
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>()
        );
        assert!(matches!(chosen.events.as_slice(),
            [ClientEvent::World(WorldEvent::ConsentClosed { id, closure: ConsentClosure::AnswerSent { accept: sent } })]
                if *id == question.id && *sent == accept
        ));
        let repeated =
            testing::run(|out| feature.handle(&answer(5, question.id, !accept), &mut world, out));
        repeated.result.unwrap();
        assert_eq!(
            repeated.sent,
            [] as [eq_network_game::command::EncodedCommand; 0]
        );
        refused(&repeated.events, question.id);
    }
}

#[test]
fn sacrifice_replacement_even_identical_rejects_old_and_foreign_question_answers() {
    for caster in [581, 582] {
        let mut feature = Sacrifice::new(TITANIUM_SACRIFICE_TIMEOUT);
        let mut world = ready(5);
        let now = Instant::now();
        let old = ask(&mut feature, &mut world, &offer(581), now);
        let current = ask(
            &mut feature,
            &mut world,
            &offer(caster),
            now + Duration::from_secs(1),
        );
        assert_ne!(old.id, current.id);
        for stale in [
            old.id,
            ConsentId {
                session_id: 4,
                ..current.id
            },
            ConsentId {
                kind: ConsentKind::Translocate,
                ..current.id
            },
        ] {
            for accept in [false, true] {
                let rejected =
                    testing::run(|out| feature.handle(&answer(5, stale, accept), &mut world, out));
                rejected.result.unwrap();
                assert_eq!(
                    rejected.sent,
                    [] as [eq_network_game::command::EncodedCommand; 0]
                );
                refused(&rejected.events, stale);
            }
        }
        let chosen =
            testing::run(|out| feature.handle(&answer(5, current.id, true), &mut world, out));
        chosen.result.unwrap();
        assert_eq!(
            chosen.sent,
            [titanium_sacrifice_answer(&current.offer, true)]
        );
    }
}

#[test]
fn sacrifice_raw_offer_before_admission_never_becomes_an_answerable_question() {
    let mut feature = Sacrifice::new(TITANIUM_SACRIFICE_TIMEOUT);
    let mut world = World::new(5);
    let observed = testing::run(|out| {
        feature.observe(
            &Message::Event(WorldEvent::SacrificeOffer(offer(581))),
            &mut world,
            out,
        )
    });
    observed.result.unwrap();
    assert!(observed.sent.is_empty() && observed.events.is_empty());
    *world.admitted = Some(Instant::now());
    let id = ConsentId {
        session_id: 5,
        kind: ConsentKind::Sacrifice,
        sequence: 1,
    };
    let chosen = testing::run(|out| feature.handle(&answer(5, id, true), &mut world, out));
    chosen.result.unwrap();
    assert_eq!(
        chosen.sent,
        [] as [eq_network_game::command::EncodedCommand; 0]
    );
    refused(&chosen.events, id);
}

#[test]
fn sacrifice_admission_reset_cannot_answer_or_expire_the_previous_sessions_offer() {
    for admitted in [false, true] {
        let mut feature = Sacrifice::new(TITANIUM_SACRIFICE_TIMEOUT);
        let mut world = ready(5);
        let now = Instant::now();
        let old = ask(&mut feature, &mut world, &offer(581), now);
        let mut replacement = World::new(6);
        if admitted {
            *replacement.admitted = Some(now);
        }
        let reset = testing::run(|out| {
            feature.tick(
                old.expires_at + Duration::from_nanos(1),
                &mut replacement,
                out,
            )
        });
        reset.result.unwrap();
        assert_eq!(
            reset.sent,
            [] as [eq_network_game::command::EncodedCommand; 0]
        );
        assert!(matches!(reset.events.as_slice(),
            [ClientEvent::World(WorldEvent::ConsentClosed { id, closure: ConsentClosure::Interrupted })]
                if *id == old.id
        ));
        *replacement.admitted = Some(now);
        let current = ask(
            &mut feature,
            &mut replacement,
            &offer(581),
            now + Duration::from_secs(1),
        );
        assert_eq!(current.id.session_id, 6);
        let stale =
            testing::run(|out| feature.handle(&answer(6, old.id, true), &mut replacement, out));
        stale.result.unwrap();
        assert_eq!(
            stale.sent,
            [] as [eq_network_game::command::EncodedCommand; 0]
        );
        let no = testing::run(|out| {
            feature.handle(&answer(6, current.id, false), &mut replacement, out)
        });
        no.result.unwrap();
        assert_eq!(no.sent, [titanium_sacrifice_answer(&current.offer, false)]);
    }
}

#[test]
fn sacrifice_death_transfer_and_logout_interrupt_without_sending_an_answer() {
    let transfer = eq_network_game::zoning::ZoneOffer {
        zone_id: 8,
        instance_id: 0,
        position: eq_network_game::world::Position::default(),
        reason: 0,
        to_bind: false,
        solicited: false,
    };
    for message in [
        Message::Event(WorldEvent::ZoningAnswer(Admitted {
            session_id: 5,
            event: ZoningAnswer::DeathBind,
        })),
        Message::ZoneOffer(transfer),
        Message::LoggedOut,
    ] {
        let mut feature = Sacrifice::new(TITANIUM_SACRIFICE_TIMEOUT);
        let mut world = ready(5);
        let question = ask(&mut feature, &mut world, &offer(581), Instant::now());
        let interrupted = testing::run(|out| feature.observe(&message, &mut world, out));
        interrupted.result.unwrap();
        assert_eq!(
            interrupted.sent,
            [] as [eq_network_game::command::EncodedCommand; 0]
        );
        assert!(matches!(interrupted.events.as_slice(),
            [ClientEvent::World(WorldEvent::ConsentClosed { id, closure: ConsentClosure::Interrupted })]
                if *id == question.id
        ));
        let resumed =
            testing::run(|out| feature.handle(&answer(5, question.id, true), &mut world, out));
        resumed.result.unwrap();
        assert_eq!(
            resumed.sent,
            [] as [eq_network_game::command::EncodedCommand; 0]
        );
    }
}

#[test]
fn sacrifice_native_hour_deadline_is_strict_and_declines_once() {
    let mut feature = Sacrifice::new(TITANIUM_SACRIFICE_TIMEOUT);
    let mut world = ready(5);
    let now = Instant::now();
    let question = ask(&mut feature, &mut world, &offer(581), now);
    assert_eq!(
        question.expires_at.duration_since(now),
        Duration::from_secs(3600)
    );
    for at in [
        question
            .expires_at
            .checked_sub(Duration::from_nanos(1))
            .unwrap(),
        question.expires_at,
    ] {
        let early = testing::run(|out| feature.tick(at, &mut world, out));
        early.result.unwrap();
        assert!(early.sent.is_empty() && early.events.is_empty());
    }
    let expired = testing::run(|out| {
        feature.tick(
            question.expires_at + Duration::from_nanos(1),
            &mut world,
            out,
        )
    });
    expired.result.unwrap();
    assert_eq!(
        expired.sent,
        [titanium_sacrifice_answer(&question.offer, false)]
    );
    assert!(matches!(expired.events.as_slice(),
        [ClientEvent::World(WorldEvent::ConsentClosed { id, closure: ConsentClosure::Expired })] if *id == question.id
    ));
    let repeated = testing::run(|out| {
        feature.tick(
            question.expires_at + Duration::from_secs(1),
            &mut world,
            out,
        )
    });
    repeated.result.unwrap();
    assert!(repeated.sent.is_empty() && repeated.events.is_empty());
    let late = testing::run(|out| {
        out.now = question.expires_at + Duration::from_secs(1);
        feature.handle(&answer(5, question.id, true), &mut world, out)
    });
    late.result.unwrap();
    assert_eq!(
        late.sent,
        [] as [eq_network_game::command::EncodedCommand; 0]
    );
    refused(&late.events, question.id);
}

#[test]
fn sacrifice_replacement_does_not_decline_the_old_offer_into_the_new_question() {
    let mut feature = Sacrifice::new(TITANIUM_SACRIFICE_TIMEOUT);
    let mut world = ready(5);
    let now = Instant::now();
    let old = ask(&mut feature, &mut world, &offer(581), now);
    let current = ask(
        &mut feature,
        &mut world,
        &offer(581),
        now + Duration::from_secs(1),
    );
    let old_deadline =
        testing::run(|out| feature.tick(old.expires_at + Duration::from_nanos(1), &mut world, out));
    old_deadline.result.unwrap();
    assert!(old_deadline.sent.is_empty() && old_deadline.events.is_empty());
    let chosen = testing::run(|out| feature.handle(&answer(5, current.id, false), &mut world, out));
    chosen.result.unwrap();
    assert_eq!(
        chosen.sent,
        [titanium_sacrifice_answer(&current.offer, false)]
    );
}

#[test]
fn sacrifice_transport_end_discards_consent_before_any_later_answer_or_timeout() {
    let mut feature = Sacrifice::new(TITANIUM_SACRIFICE_TIMEOUT);
    let mut world = ready(5);
    let question = ask(&mut feature, &mut world, &offer(581), Instant::now());
    feature.connection_ended(&mut world);
    let elapsed = testing::run(|out| {
        feature.tick(
            question.expires_at + Duration::from_secs(1),
            &mut world,
            out,
        )
    });
    elapsed.result.unwrap();
    assert!(elapsed.sent.is_empty() && elapsed.events.is_empty());
    let late = testing::run(|out| feature.handle(&answer(5, question.id, true), &mut world, out));
    late.result.unwrap();
    assert_eq!(
        late.sent,
        [] as [eq_network_game::command::EncodedCommand; 0]
    );
    refused(&late.events, question.id);
}
