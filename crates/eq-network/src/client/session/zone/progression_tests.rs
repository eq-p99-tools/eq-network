//! Progression and zone changes through the real zone event and command loops.
use super::super::feature::testing;
use super::*;
use crate::client::ServerProtocol;
use eq_network_game::abilities::SkillCommand;
use eq_network_game::confirmations::AnswerCommand;
use eq_network_game::confirmations::ConsentCommand;
use eq_network_game::training::TrainingAnswer;
use eq_network_game::{confirmations::DuelCommand, stamp::Stamp};
use eq_network_game::{
    confirmations::{ConsentClosure, ConsentId, ConsentKind, TRANSLOCATE_OPCODE},
    resurrection::OFFER_OPCODE as RESURRECTION_OPCODE,
    training::{self, TrainingRequest, TrainingUpdate},
    world::{Position, SpawnKind},
    zoning::{ZoneAnswer, ZoneOffer},
};
use eq_network_game::{money::CoinAnswer, stamp::Admitted};

struct Visit {
    features: Features,
    world: World,
}

impl Visit {
    fn new() -> Self {
        Self::on(ServerProtocol::Project1999)
    }

    fn on(protocol: ServerProtocol) -> Self {
        let server = servers::server_type(protocol);
        let mut features =
            Features::new(server, "Tester", eq_network_game::food::AutoEat::default());
        let mut world = World::new(5);
        let mut player = testing::player(7);
        player.name = "Tester".into();
        player.class = Some(1);
        player.practice_points = Some(3);
        player.skills = Some(vec![0; 100]);
        player.skills.as_mut().unwrap()[30] = 12;
        world.player.admit(player);
        *world.own_spawn = Some(7);
        *world.zone = (4, 0);
        *world.admitted.write(&super::OWNER) = Some(Instant::now());
        // A P99 zone admission makes the validation exchange before the player
        // is admitted, which keeps the movement history closed (6.369).
        *world.validated = matches!(protocol, ServerProtocol::Project1999);
        let admission = testing::run(|out| {
            features.admitted(&mut world, out)?;
            settle(&mut features, &mut world, out, true)
        });
        assert!(admission.result.unwrap().is_none());
        Self { features, world }
    }

    fn news(&mut self, messages: Vec<Message>) -> testing::Outcome<Result<Option<ZoneExit>>> {
        testing::run(|out| hear(messages, &mut self.features, &mut self.world, out, true))
    }

    fn packet(&mut self, opcode: u16, body: &[u8]) -> testing::Outcome<Result<Option<ZoneExit>>> {
        self.news(eq_network_game::message::titanium(opcode, body))
    }

    fn command(&mut self, command: ClientCommand) -> testing::Outcome<Result<Option<ZoneExit>>> {
        testing::run(|out| {
            apply_commands_now(&[command], &mut self.features, &mut self.world, out, true)
        })
    }

    fn answer(
        &mut self,
        id: ConsentId,
        accept: bool,
    ) -> testing::Outcome<Result<Option<ZoneExit>>> {
        self.command(match id.kind {
            ConsentKind::Resurrection => {
                ClientCommand::Answer(Stamp::now(id.session_id).on(AnswerCommand::Resurrection {
                    offer_id: id,
                    accept,
                }))
            }
            ConsentKind::Translocate => {
                ClientCommand::Consent(Stamp::now(id.session_id).on(ConsentCommand::Translocate {
                    offer_id: id,
                    accept,
                }))
            }
            ConsentKind::Sacrifice => {
                ClientCommand::Consent(Stamp::now(id.session_id).on(ConsentCommand::Sacrifice {
                    offer_id: id,
                    accept,
                }))
            }
            ConsentKind::Duel => {
                ClientCommand::Duel(Stamp::now(id.session_id).on(DuelCommand::Answer {
                    offer_id: id,
                    accept,
                }))
            }
        })
    }
}

fn prompt(kind: ConsentKind, x: f32) -> (u16, Vec<u8>) {
    match kind {
        ConsentKind::Resurrection => {
            let mut body = vec![0; 228];
            body[4..6].copy_from_slice(&4u16.to_le_bytes());
            body[12..16].copy_from_slice(&x.to_le_bytes());
            body[24..30].copy_from_slice(b"Tester");
            body[92..98].copy_from_slice(b"Helper");
            body[156..160].copy_from_slice(&392u32.to_le_bytes());
            body[160..173].copy_from_slice(b"Tester's body");
            (RESURRECTION_OPCODE, body)
        }
        ConsentKind::Translocate => {
            let mut body = vec![0; 92];
            body[..4].copy_from_slice(&4u32.to_le_bytes());
            body[4..8].copy_from_slice(&2000u32.to_le_bytes());
            body[12..18].copy_from_slice(b"Helper");
            body[80..84].copy_from_slice(&x.to_le_bytes());
            (TRANSLOCATE_OPCODE, body)
        }
        ConsentKind::Sacrifice => (
            eq_network_game::confirmations::SACRIFICE_OPCODE,
            [581_u32, 7, 0]
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect(),
        ),
        // A challenge carries no place; the duel's own tests are in
        // `confirmations.rs`.
        ConsentKind::Duel => (
            eq_network_game::socials::REQUEST_DUEL_OPCODE,
            [4u32, 4].iter().flat_map(|id| id.to_le_bytes()).collect(),
        ),
    }
}

fn issued(visit: &mut Visit, kind: ConsentKind, x: f32) -> (ConsentId, Instant) {
    let (opcode, body) = prompt(kind, x);
    let result = visit.packet(opcode, &body);
    assert!(result.result.unwrap().is_none());
    assert_eq!(result.sent, []);
    match result.events.as_slice() {
        [ClientEvent::World(WorldEvent::Resurrection(question))] => {
            (question.id, question.expires_at)
        }
        [ClientEvent::World(WorldEvent::TranslocateOffer(question))] => {
            (question.id, question.expires_at)
        }
        _ => panic!("expected one consent prompt"),
    }
}

fn assert_replay_withheld(visit: &mut Visit, kind: ConsentKind, x: f32) {
    let (opcode, body) = prompt(kind, x);
    let replay = visit.packet(opcode, &body);
    assert!(replay.result.unwrap().is_none());
    assert!(replay.sent.is_empty() && replay.events.is_empty());
}

#[test]
fn p99_retired_consent_stays_withheld_after_replacement_answer_and_expiry() {
    for kind in [ConsentKind::Resurrection, ConsentKind::Translocate] {
        let mut visit = Visit::new();
        let (a, _) = issued(&mut visit, kind, 10.0);
        let (b, _) = issued(&mut visit, kind, 20.0);
        assert_ne!(a, b);
        assert_replay_withheld(&mut visit, kind, 10.0);
        assert_eq!(visit.answer(a, true).sent, []);
        assert_eq!(visit.answer(b, false).sent.len(), 1);
        assert_replay_withheld(&mut visit, kind, 20.0);

        let (c, expiry) = issued(&mut visit, kind, 30.0);
        let expired = testing::run(|out| visit.features.tick(expiry, &mut visit.world, out));
        expired.result.unwrap();
        assert_eq!(expired.sent.len(), 1);
        assert!(expired.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::ConsentClosed { id, closure: ConsentClosure::Expired }) if *id == c
        )));
        assert_replay_withheld(&mut visit, kind, 30.0);
        let (d, _) = issued(&mut visit, kind, 40.0);
        assert_eq!(visit.answer(d, false).sent.len(), 1);
    }
}

#[test]
fn p99_interrupted_consent_stays_retired_when_the_same_zone_resumes() {
    for kind in [ConsentKind::Resurrection, ConsentKind::Translocate] {
        let mut visit = Visit::new();
        let (a, _) = issued(&mut visit, kind, 10.0);
        let transfer = visit.news(vec![Message::ZoneOffer(ZoneOffer {
            zone_id: 8,
            instance_id: 0,
            position: Position::default(),
            reason: 0,
            to_bind: false,
            solicited: true,
        })]);
        assert!(transfer.result.unwrap().is_none());
        assert!(transfer.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::ConsentClosed { id, closure: ConsentClosure::Interrupted }) if *id == a
        )));
        let refused = visit.news(vec![Message::ZoneAnswer(ZoneAnswer {
            character: "Tester".into(),
            zone_id: 8,
            instance_id: 0,
            position: None,
            success: -2,
        })]);
        assert!(refused.result.unwrap().is_none());
        assert!(!visit.world.lifecycle.blocks_motion());
        assert_replay_withheld(&mut visit, kind, 10.0);
        assert_eq!(visit.answer(a, true).sent, []);
        let (next, _) = issued(&mut visit, kind, 20.0);
        assert_eq!(visit.answer(next, false).sent.len(), 1);
    }
}

#[test]
fn p99_completed_translocate_cannot_reopen_or_move_through_an_old_echo() {
    let mut visit = Visit::new();
    let kind = ConsentKind::Translocate;
    let complete = |visit: &mut Visit, x| {
        let (opcode, mut body) = prompt(kind, x);
        body[88..].copy_from_slice(&1u32.to_le_bytes());
        let result = visit.packet(opcode, &body);
        assert!(result.result.unwrap().is_none());
        assert_eq!(result.sent, []);
        result.events.into_iter().any(|event| {
            matches!(
                event,
                ClientEvent::World(WorldEvent::SameZoneRelocated(arrival))
                    if arrival.session_id == 5 && arrival.spawn_id == 7
            )
        })
    };
    let (first, _) = issued(&mut visit, kind, 10.0);
    assert_eq!(visit.answer(first, true).sent.len(), 1);
    assert!(complete(&mut visit, 10.0));
    assert_eq!(
        visit.world.player.as_ref().unwrap().position.x.to_bits(),
        10.0f32.to_bits()
    );
    assert_replay_withheld(&mut visit, kind, 10.0);
    assert_eq!(visit.answer(first, true).sent, []);
    assert!(!complete(&mut visit, 10.0));

    let (next, _) = issued(&mut visit, kind, 20.0);
    assert_eq!(visit.answer(next, true).sent.len(), 1);
    assert!(!complete(&mut visit, 10.0));
    assert!(complete(&mut visit, 20.0));
    assert_eq!(
        visit.world.player.as_ref().unwrap().position.x.to_bits(),
        20.0f32.to_bits()
    );
}

#[test]
fn p99_skill_updates_replace_local_values_without_another_practice_spend() {
    let mut visit = Visit::new();
    let mut trainer = testing::spawn(42, SpawnKind::Npc);
    trainer.class = Some(20);
    visit.world.spawns.insert(trainer);
    let request = |request| {
        ClientCommand::Skill(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(SkillCommand::Train { request }),
        )
    };
    let sent = visit.command(request(TrainingRequest::Open { trainer: 42 }));
    assert_eq!(sent.sent, [training::titanium_open(42, 7)]);
    let mut reply = sent.sent[0].body.clone();
    reply[412] = 1;
    reply[8 + 30 * 4] = 200;
    let received = visit.packet(training::OFFER_OPCODE, &reply);
    assert!(received.result.unwrap().is_none());
    assert!(received.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::Training(TrainingUpdate::Offered(_)))
    )));

    let train = TrainingRequest::TrainAt {
        trainer: 42,
        skill: 30,
    };
    assert_eq!(
        visit.command(request(train)).sent,
        [training::titanium_train(42, 30).unwrap()]
    );
    let body = [30u32.to_le_bytes(), 13u32.to_le_bytes()].concat();
    let received = visit.packet(0x6a93, &body);
    assert!(received.result.unwrap().is_none());
    assert!(received.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::Skill {
            skill_id: 30,
            value: 13
        })
    )));
    let player = visit.world.player.as_ref().unwrap();
    assert_eq!(player.skills.as_ref().unwrap()[30], 13);
    assert_eq!(player.practice_points, Some(2));
    assert_eq!(
        visit.command(request(train)).sent,
        [training::titanium_train(42, 30).unwrap()]
    );
    assert_eq!(
        visit.world.player.as_ref().unwrap().practice_points,
        Some(1)
    );
    assert_eq!(
        visit
            .world
            .player
            .as_ref()
            .unwrap()
            .skills
            .as_ref()
            .unwrap()[30],
        14
    );
}

#[test]
fn p99_paid_practice_projects_once_and_absolute_updates_replace_it() {
    use eq_network_game::world::Coins;
    let mut visit = Visit::new();
    visit
        .world
        .player
        .corrected()
        .unwrap()
        .skills
        .as_mut()
        .unwrap()[30] = 20;
    visit
        .news(vec![Message::Event(WorldEvent::Coins(Coins {
            copper: 20,
            ..Coins::default()
        }))])
        .result
        .unwrap();
    let mut trainer = testing::spawn(42, SpawnKind::Npc);
    trainer.class = Some(20);
    visit.world.spawns.insert(trainer);
    visit
        .command(language_training_command(TrainingRequest::Open {
            trainer: 42,
        }))
        .result
        .unwrap();
    let mut reply = training::titanium_open(42, 7).body;
    reply[412] = 1;
    reply[8 + 30 * 4] = 200;
    visit.packet(training::OFFER_OPCODE, &reply).result.unwrap();
    let press = || {
        language_training_command(TrainingRequest::TrainAt {
            trainer: 42,
            skill: 30,
        })
    };
    assert_eq!(visit.command(press()).sent.len(), 1);
    assert_eq!(visit.world.coins.purse.unwrap().total_copper(), 10);
    assert_eq!(
        visit.world.player.as_ref().unwrap().practice_points,
        Some(2)
    );
    visit
        .packet(0x6a93, &[30u32.to_le_bytes(), 21u32.to_le_bytes()].concat())
        .result
        .unwrap();
    assert_eq!(visit.world.coins.purse.unwrap().total_copper(), 10);
    assert_eq!(
        visit.world.player.as_ref().unwrap().practice_points,
        Some(2)
    );
    // Absolute server coin news replaces the projection rather than charging again.
    visit
        .news(vec![Message::Event(WorldEvent::Coins(Coins {
            copper: 17,
            ..Coins::default()
        }))])
        .result
        .unwrap();
    assert_eq!(visit.command(press()).sent.len(), 1);
    assert_eq!(visit.world.coins.purse.unwrap().total_copper(), 4);
    assert_eq!(
        visit.world.player.as_ref().unwrap().practice_points,
        Some(1)
    );
    let refused = visit.command(press());
    assert_eq!(refused.sent, []);
    assert!(refused.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::TrainingAnswer(Admitted {
            event: TrainingAnswer::Refused {
                string_id: Some(0x2f21),
                ..
            },
            ..
        }))
    )));
    assert_eq!(visit.world.coins.purse.unwrap().total_copper(), 4);
    assert_eq!(
        visit.world.player.as_ref().unwrap().practice_points,
        Some(1)
    );
}

fn language_training_command(request: TrainingRequest) -> ClientCommand {
    ClientCommand::Skill(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(SkillCommand::Train { request }),
    )
}

#[test]
fn language_eligibility_reaches_the_eqemu_and_p99_command_loops() {
    use eq_network_game::training::TrainingSubject;
    for protocol in [ServerProtocol::EqEmu, ServerProtocol::Project1999] {
        for (language, level, value, cap, allowed) in [
            (0, 1, 0, 100, true),
            (0, 1, 100, 100, false),
            (1, 9, 0, 0, false),
            (1, 10, 0, 100, true),
        ] {
            let mut visit = Visit::on(protocol);
            let player = visit.world.player.corrected().unwrap();
            player.race = 1;
            player.level = level;
            player.languages = Some(vec![value; 32]);
            let mut trainer = testing::spawn(42, SpawnKind::Npc);
            trainer.class = Some(20);
            visit.world.spawns.insert(trainer);
            let opened = visit.command(language_training_command(TrainingRequest::Open {
                trainer: 42,
            }));
            opened.result.unwrap();
            assert_eq!(opened.sent, [training::titanium_open(42, 7)]);
            let mut body = opened.sent[0].body.clone();
            body[412] = 1;
            body[413..445].fill(0xc9);
            let offered = visit.packet(training::OFFER_OPCODE, &body);
            offered.result.unwrap();
            assert!(offered.events.iter().any(|event| matches!(
                event,
                ClientEvent::World(WorldEvent::Training(TrainingUpdate::Offered(offer)))
                    if offer.subject_cap(TrainingSubject::Language(language)) == cap
            )));
            let practiced = visit.command(language_training_command(TrainingRequest::PracticeAt {
                trainer: 42,
                subject: TrainingSubject::Language(language),
            }));
            practiced.result.unwrap();
            if allowed {
                assert_eq!(
                    practiced.sent,
                    [
                        training::titanium_practice(42, TrainingSubject::Language(language))
                            .unwrap()
                    ]
                );
            } else {
                assert_eq!(practiced.sent, []);
                assert!(practiced.events.iter().any(|event| matches!(
                    event,
                    ClientEvent::World(WorldEvent::TrainingAnswer(_))
                )));
                assert_eq!(
                    visit.world.player.as_ref().unwrap().practice_points,
                    Some(3)
                );
            }
        }
    }
}

/// Establishes one pending language operation through the actual feature,
/// command, offer and purse owners, before any timeout/replacement is injected.
fn stage_eqemu_language_practice(from: u8) -> (Visit, eq_network_game::world::Coins) {
    use eq_network_game::{training::TrainingSubject, world::Coins};
    let mut visit = Visit::on(ServerProtocol::EqEmu);
    let player = visit.world.player.corrected().unwrap();
    player.race = 1;
    player.level = 20;
    player.languages = Some(vec![from; 28]);
    let coins = Coins {
        copper: 20,
        ..Coins::default()
    };
    visit
        .news(vec![Message::Event(WorldEvent::Coins(coins))])
        .result
        .unwrap();
    let mut trainer = testing::spawn(42, SpawnKind::Npc);
    trainer.class = Some(20);
    visit.world.spawns.insert(trainer);
    assert_eq!(
        visit
            .command(language_training_command(TrainingRequest::Open {
                trainer: 42
            }))
            .sent
            .len(),
        1
    );
    let mut body = training::titanium_open(42, 7).body;
    body[412] = 1;
    body[413..445].fill(0xc9);
    visit.packet(training::OFFER_OPCODE, &body).result.unwrap();
    assert_eq!(
        visit
            .command(language_training_command(TrainingRequest::PracticeAt {
                trainer: 42,
                subject: TrainingSubject::Language(5)
            }))
            .sent
            .len(),
        1
    );
    assert_eq!(
        visit.world.coins.purse,
        Some(coins),
        "projection stays known during observation"
    );
    (visit, coins)
}

#[test]
fn eqemu_late_language_rise_pays_once_from_a_balance_that_stayed_known() {
    for from in [0, 20] {
        for replaced in [false, true] {
            let (mut visit, coins) = stage_eqemu_language_practice(from);
            let outcome = if replaced {
                let trainer = visit.world.spawns.visible(42).unwrap().clone();
                visit.news(vec![Message::Event(WorldEvent::Spawns(vec![trainer]))])
            } else {
                testing::run(|out| {
                    visit.features.tick(
                        Instant::now() + Duration::from_secs(6),
                        &mut visit.world,
                        out,
                    )?;
                    settle(&mut visit.features, &mut visit.world, out, true)
                })
            };
            outcome.result.unwrap();
            assert!(!outcome.events.iter().any(|event| matches!(
                event,
                ClientEvent::World(WorldEvent::CoinAnswer(Admitted {
                    event: CoinAnswer::PurseUncertain,
                    ..
                }))
            )));
            assert_eq!(visit.world.coins.purse, Some(coins));
            let rise = [105u32.to_le_bytes(), u32::from(from + 1).to_le_bytes()].concat();
            let received = visit.packet(0x6a93, &rise);
            received.result.unwrap();
            let languages = visit.world.player.as_ref().unwrap().languages.as_ref();
            assert_eq!(languages.unwrap()[5], from + 1);
            assert!(received.events.iter().any(|event| matches!(
                event,
                ClientEvent::World(WorldEvent::Training(TrainingUpdate::Trained {
                    skill: 105,
                    ..
                }))
            )));
            let cost = if from == 0 { 0 } else { 10 };
            let left = |visit: &Visit| visit.world.coins.purse.unwrap().total_copper();
            assert_eq!(left(&visit), coins.total_copper() - cost);
            // The same news again is only news.
            visit.packet(0x6a93, &rise).result.unwrap();
            assert_eq!(left(&visit), coins.total_copper() - cost);
        }
    }
}

// Titanium temporarily listens for the zone answer while changing zones.
// Test both orders through the normal zone session, one packet at a time.
fn first_transfer(visit: &mut Visit, bind_first: bool) -> ZoneOffer {
    use eq_network_game::zoning::{self, MOVE_OPCODE, TO_BIND_OPCODE};
    let mut movement = [0u8; 24];
    movement[0] = 8;
    movement[20] = 4;
    let mut bind = [0u8; 21];
    bind[0] = 9;
    let mut death = [0u8; 32];
    death[0] = 7;
    death[8] = 7;
    death[20] = 9;
    death[24] = 31;
    let request = (MOVE_OPCODE, movement.as_slice());
    let home = (TO_BIND_OPCODE, bind.as_slice());
    let died = (0x6160, death.as_slice());
    let (first, packets) = if bind_first {
        (home, [died, home, request])
    } else {
        (request, [request, died, home])
    };
    let offer = zoning::offer(first.0, first.1).unwrap();
    let mut seen = Vec::new();
    for (opcode, body) in packets {
        let output = visit.packet(opcode, body);
        assert!(output.result.unwrap().is_none());
        assert_eq!(output.unreliable, []);
        if opcode == first.0 {
            let [packet] = output.sent.as_slice() else {
                panic!("expected exactly one zone request");
            };
            let expected = offer.response("Tester").unwrap();
            assert_eq!(packet.opcode, expected.opcode);
            assert_eq!(packet.body, expected.body);
        } else {
            assert_eq!(output.sent, []);
        }
        for event in output.events {
            match event {
                ClientEvent::World(WorldEvent::ZoneTransfer(sent)) => {
                    assert_eq!(sent, offer);
                    seen.push("transfer");
                }
                ClientEvent::World(WorldEvent::Death(event)) => {
                    let hit = event.killing_blow.unwrap();
                    assert_eq!((hit.kind, hit.amount), (9, 31));
                    seen.push("death");
                }
                ClientEvent::World(WorldEvent::Damage(_)) => panic!("unexpected extra hit"),
                ClientEvent::World(WorldEvent::SameZoneRelocated(_)) => panic!("unexpected move"),
                _ => {}
            }
        }
    }
    if bind_first {
        assert_eq!(seen, ["death", "transfer"]);
    } else {
        assert_eq!(seen, ["transfer", "death"]);
    }
    assert!(visit.world.lifecycle.blocks_motion());
    assert!(visit.world.lifecycle.is_dead());
    assert_eq!(visit.world.lifecycle.pending(), Some(&offer));
    offer
}

#[test]
fn a_zone_move_and_death_together_wait_for_one_answer_in_either_order() {
    for protocol in [ServerProtocol::EqEmu, ServerProtocol::Project1999] {
        for bind_first in [false, true] {
            let mut visit = Visit::on(protocol);
            first_transfer(&mut visit, bind_first);
            // The server can choose a destination other than either offer.
            let answer = Message::ZoneAnswer(ZoneAnswer {
                character: "Tester".into(),
                zone_id: 12,
                instance_id: 3,
                position: None,
                success: 1,
            });
            let approved = visit.news(vec![answer]);
            assert!(approved.result.unwrap().is_none());
            assert_eq!(visit.world.lifecycle.departing_to(), Some((12, 3)));
            assert!(visit.world.lifecycle.blocks_motion());
        }
    }
}

#[test]
fn a_refusal_after_overlapping_zone_offers_keeps_death_and_does_not_retry() {
    for protocol in [ServerProtocol::EqEmu, ServerProtocol::Project1999] {
        for bind_first in [false, true] {
            let mut visit = Visit::on(protocol);
            let offer = first_transfer(&mut visit, bind_first);
            let refused = visit.news(vec![Message::ZoneAnswer(ZoneAnswer {
                character: "Tester".into(),
                zone_id: offer.zone_id,
                instance_id: 0,
                position: None,
                success: -2,
            })]);
            assert!(refused.result.unwrap().is_none());
            assert_eq!(refused.sent, []);
            assert!(visit.world.lifecycle.pending().is_none());
            assert!(visit.world.lifecycle.is_dead());
            assert!(visit.world.lifecycle.blocks_motion());
        }
    }
}

#[test]
fn a_second_offer_cannot_move_the_player_locally_until_the_first_is_answered() {
    use eq_network_game::zoning::MOVE_OPCODE;
    for protocol in [ServerProtocol::EqEmu, ServerProtocol::Project1999] {
        let mut visit = Visit::on(protocol);
        let mut body = [0; 24];
        body[0] = 8;
        let first = visit.packet(MOVE_OPCODE, &body);
        assert!(first.result.unwrap().is_none());
        assert_eq!(first.sent.len(), 1);
        let pending = visit.world.lifecycle.pending().unwrap().clone();
        for zone in [8, 4] {
            body[0] = zone;
            let later = visit.packet(MOVE_OPCODE, &body);
            assert!(later.result.unwrap().is_none());
            assert_eq!(later.sent, []);
            assert!(!later.events.iter().any(|event| matches!(
                event,
                ClientEvent::World(WorldEvent::ZoneTransfer(_) | WorldEvent::SameZoneRelocated(_))
            )));
            assert_eq!(visit.world.lifecycle.pending(), Some(&pending));
        }
        let denied = visit.news(vec![Message::ZoneAnswer(ZoneAnswer {
            character: "Tester".into(),
            zone_id: 8,
            instance_id: 0,
            position: None,
            success: -2,
        })]);
        assert!(denied.result.unwrap().is_none());
        assert!(!visit.world.lifecycle.blocks_motion());
        assert!(visit.world.lifecycle.pending().is_none());
        body[0] = 9;
        let fresh = visit.packet(MOVE_OPCODE, &body);
        assert!(fresh.result.unwrap().is_none());
        assert_eq!(fresh.sent.len(), 1);
        assert_eq!(visit.world.lifecycle.pending().unwrap().zone_id, 9);
    }
}

#[test]
fn eqmac_ignores_a_local_move_until_the_zone_has_answered() {
    use eq_network_game::{message::eqmac, quarm::ZONE_CHANGE_REQUEST};
    for protocol in [ServerProtocol::Quarm, ServerProtocol::Takp] {
        let mut visit = Visit::on(protocol);
        let mut receive = |messages| {
            testing::run_on(servers::server_type(protocol).wire(), |out| {
                hear(messages, &mut visit.features, &mut visit.world, out, true)
            })
        };
        let mut body = [0; 24];
        body[0] = 8;
        let first = receive(eqmac(ZONE_CHANGE_REQUEST, &body));
        assert!(first.result.unwrap().is_none());
        assert_eq!(first.sent.len(), 1);
        body[0] = 4;
        body[8..12].copy_from_slice(&23_f32.to_le_bytes());
        let second = receive(eqmac(ZONE_CHANGE_REQUEST, &body));
        assert!(second.result.unwrap().is_none());
        assert_eq!(second.sent, []);
        assert!(!second.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::ZoneTransfer(_) | WorldEvent::SameZoneRelocated(_))
        )));
        let refused = receive(vec![Message::ZoneAnswer(ZoneAnswer {
            character: "Tester".into(),
            zone_id: 8,
            instance_id: 0,
            position: None,
            success: -2,
        })]);
        assert!(refused.result.unwrap().is_none());
        assert_eq!(refused.sent, []);
        let fresh = receive(eqmac(ZONE_CHANGE_REQUEST, &body));
        assert!(fresh.result.unwrap().is_none());
        assert!(fresh
            .events
            .iter()
            .any(|event| matches!(event, ClientEvent::World(WorldEvent::SameZoneRelocated(_)))));
        assert!(visit.world.lifecycle.pending().is_none());
    }
}

#[test]
fn another_offer_does_not_end_the_session_or_renew_the_zone_deadline() {
    for protocol in [
        ServerProtocol::EqEmu,
        ServerProtocol::Project1999,
        ServerProtocol::Quarm,
        ServerProtocol::Takp,
    ] {
        let mut visit = Visit::on(protocol);
        let mut offer = ZoneOffer {
            zone_id: 8,
            instance_id: 0,
            position: Position::default(),
            reason: 4,
            to_bind: false,
            solicited: true,
        };
        let start = Instant::now();
        let mut receive = |offer: &ZoneOffer, after| {
            testing::run_on(servers::server_type(protocol).wire(), |out| {
                out.now = start + Duration::from_secs(after);
                hear(
                    vec![Message::ZoneOffer(offer.clone())],
                    &mut visit.features,
                    &mut visit.world,
                    out,
                    true,
                )
            })
        };
        let first = receive(&offer, 0);
        assert!(first.result.unwrap().is_none());
        assert_eq!(first.sent.len(), 1);
        offer.zone_id = 9;
        let later = receive(&offer, 44);
        assert!(later.result.unwrap().is_none());
        assert_eq!(later.sent, []);
        let state = &visit.world.lifecycle;
        assert_eq!(state.pending().unwrap().zone_id, 8);
        assert!(!state.expired(start + Duration::from_secs(44)));
        assert!(state.expired(start + Duration::from_secs(45)));
    }
}

/// Select only the destinations, separate from outbound packet diagnostics.
fn destinations(events: &[ClientEvent]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::Diagnostic(text)
                if text.starts_with("Zoning: offer ") || text.starts_with("Zoning: answer ") =>
            {
                Some(text.as_str())
            }
            _ => None,
        })
        .collect()
}

#[test]
fn a_bind_offer_logs_its_destination_even_when_an_earlier_move_still_waits() {
    use eq_network_game::zoning::{MOVE_OPCODE, TO_BIND_OPCODE};

    for protocol in [ServerProtocol::EqEmu, ServerProtocol::Project1999] {
        for earlier in [true, false] {
            let mut visit = Visit::on(protocol);
            if earlier {
                let mut body = [0; 24];
                body[0] = 8;
                let moved = visit.packet(MOVE_OPCODE, &body);
                assert!(moved.result.unwrap().is_none());
                assert_eq!(moved.sent.len(), 1);
            }
            let mut bind = [0; 21];
            bind[0] = 9;
            bind[2] = 2;
            bind[4..8].copy_from_slice(&(-91.5_f32).to_le_bytes());
            bind[8..12].copy_from_slice(&23_f32.to_le_bytes());
            bind[12..16].copy_from_slice(&6.25_f32.to_le_bytes());
            let home = visit.packet(TO_BIND_OPCODE, &bind);
            assert!(home.result.unwrap().is_none());
            assert_eq!(home.sent.len(), usize::from(!earlier));
            assert_eq!(
                visit.world.lifecycle.pending().unwrap().zone_id,
                if earlier { 8 } else { 9 }
            );
            assert_eq!(destinations(&home.events), [
                format!("Zoning: offer kind=bind zone=9 instance=2 x=-91.5 y=23 z=6.25 skipped_pending={earlier}")
            ]);
        }
    }
}

#[test]
fn a_zone_answer_logs_the_returned_destination_without_the_character_name() {
    use eq_network_game::zoning::CHANGE_OPCODE;

    for protocol in [ServerProtocol::EqEmu, ServerProtocol::Project1999] {
        let mut visit = Visit::on(protocol);
        first_transfer(&mut visit, true);
        let mut body = [0; 88];
        body[..6].copy_from_slice(b"Tester");
        body[64] = 12;
        body[66] = 3;
        body[68..72].copy_from_slice(&10_f32.to_le_bytes());
        body[72..76].copy_from_slice(&(-2.5_f32).to_le_bytes());
        body[76..80].copy_from_slice(&8.25_f32.to_le_bytes());
        body[84] = 1;
        let reply = visit.packet(CHANGE_OPCODE, &body);
        assert!(reply.result.unwrap().is_none());
        assert_eq!(visit.world.lifecycle.departing_to(), Some((12, 3)));
        assert_eq!(
            destinations(&reply.events),
            ["Zoning: answer zone=12 instance=3 success=1 x=-2.5 y=10 z=8.25"]
        );
    }
}

#[test]
fn an_answer_without_coordinates_does_not_report_the_origin() {
    let mut visit = Visit::new();
    first_transfer(&mut visit, false);
    let reply = visit.news(vec![Message::ZoneAnswer(ZoneAnswer {
        character: "Tester".into(),
        zone_id: 8,
        instance_id: 0,
        position: None,
        success: -2,
    })]);
    assert!(reply.result.unwrap().is_none());
    assert_eq!(reply.sent, []);
    assert_eq!(
        destinations(&reply.events),
        ["Zoning: answer zone=8 instance=0 success=-2 position=unknown"]
    );
}

#[test]
fn a_move_logs_its_own_coordinate_order_and_a_repeat_stays_skipped() {
    use eq_network_game::zoning::MOVE_OPCODE;

    let mut visit = Visit::new();
    let mut body = [0; 24];
    body[0] = 8;
    body[4..8].copy_from_slice(&(-7.5_f32).to_le_bytes());
    body[8..12].copy_from_slice(&20_f32.to_le_bytes());
    for repeat in [false, true] {
        let moved = visit.packet(MOVE_OPCODE, &body);
        assert!(moved.result.unwrap().is_none());
        assert_eq!(moved.sent.len(), usize::from(!repeat));
        assert_eq!(destinations(&moved.events), [
            format!("Zoning: offer kind=move zone=8 instance=0 x=20 y=-7.5 z=0 skipped_pending={repeat}")
        ]);
    }
}
