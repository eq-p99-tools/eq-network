use super::super::feature::testing;
use super::*;
use eq_network_game::stamp::Stamp;
use eq_network_game::world::{Coins, Position};
use eq_network_game::{stamp::Admitted, zoning::ZoningAnswer};
use std::time::Duration;

/// Past the time a guildmaster has to answer.
const LIMIT: Duration = Duration::from_secs(6);
/// Past the time a practice may still be carried out, too.
const GIVEN_UP: Duration = Duration::from_secs(17);

/// An admitted level 10 warrior (class 1) with 3 practice points, kick
/// at 12 and 10 gold, beside their guildmaster (42, class 20); a cleric
/// guildmaster (43) stands beside them too, and their own (44) far off.
fn warrior() -> (Training, World) {
    let mut world = World::new(5);
    let mut player = testing::player(7);
    player.race = 1;
    player.class = Some(1);
    player.level = 10;
    player.practice_points = Some(3);
    let mut skills = vec![0; 100];
    skills[30] = 12;
    player.skills = Some(skills);
    world.player.admit(player);
    *world.own_spawn = Some(7);
    *world.coins = eq_network_game::money::Wallet {
        purse: Some(Coins {
            gold: 10,
            ..Coins::default()
        }),
        ..eq_network_game::money::Wallet::default()
    }
    .into();
    for (spawn_id, class, x) in [(42, 20, 5.0), (43, 21, 5.0), (44, 20, 300.0), (45, 20, 5.0)] {
        let mut guildmaster = testing::spawn(spawn_id, SpawnKind::Npc);
        guildmaster.class = Some(class);
        guildmaster.position = Position {
            x,
            ..Position::default()
        };
        world.spawns.insert(guildmaster);
    }
    let mut training = Training::new(SkillTraining::OnSkillUp);
    testing::run(|out| training.admitted(&mut world, out))
        .result
        .unwrap();
    (training, world)
}

/// A Human warrior at the native threshold for language 5.
fn language_warrior() -> (Training, World) {
    let (training, mut world) = warrior();
    world.player.corrected().unwrap().level = 20;
    (training, world)
}

fn ask(request: TrainingRequest) -> ClientCommand {
    ClientCommand::Skill(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(SkillCommand::Train { request }),
    )
}

fn refusals(events: &[ClientEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::World(WorldEvent::TrainingAnswer(Admitted {
                event: TrainingAnswer::Refused { reason, .. },
                ..
            })) => Some(reason.clone()),
            _ => None,
        })
        .collect()
}

/// The guildmaster's answer: kick trains to 200, and nothing else.
fn offer(trainer: u16) -> Message {
    let mut caps = vec![0; 100];
    caps[30] = 200;
    Message::Event(WorldEvent::Training(TrainingUpdate::Offered(
        TrainingOffer {
            trainer,
            caps,
            language_caps: Vec::new(),
            price_scale: None,
        },
    )))
}

fn handle(
    training: &mut Training,
    world: &mut World,
    request: TrainingRequest,
) -> testing::Outcome<Result<()>> {
    testing::run(|out| training.handle(&ask(request), world, out))
}

/// The practices the server may yet carry out.
fn practices(training: &Training) -> Vec<&Practice> {
    training.practices.open().collect()
}

/// One turn of the loop this long after now.
fn wait(training: &mut Training, world: &mut World, time: Duration) -> Vec<ClientEvent> {
    let outcome = testing::run(|out| training.tick(out.now + time, world, out));
    outcome.result.unwrap();
    outcome.events
}

/// The server never answers what was asked, though it is heard from.
fn never_answered(training: &mut Training, world: &mut World) {
    for time in [LIMIT, LIMIT * 3 / 2, GIVEN_UP] {
        wait(training, world, time);
    }
}

fn offered(message: &Message) -> bool {
    matches!(
        message,
        Message::Event(WorldEvent::Training(TrainingUpdate::Offered(_)))
    )
}

#[test]
fn a_guildmaster_who_never_answers_can_be_asked_again() {
    for (mut training, mut world) in [warrior(), p99()] {
        open(&mut training, &mut world, 42).result.unwrap();
        let told = wait(&mut training, &mut world, LIMIT);
        assert!(training.trainer.is_none());
        assert_eq!(
            refusals(&told),
            ["The guildmaster has not answered. You can ask again."]
        );
        assert_eq!(
            open(&mut training, &mut world, 42).sent,
            [training::titanium_open(42, 7)]
        );
        assert!(offered(
            &hear(&mut training, &mut world, reply(42, 7, true)).0
        ));
        assert!(training.trainer.as_ref().unwrap().offer.is_some());
        // The first one's own answer, later still, changes nothing.
        assert!(!offered(
            &hear(&mut training, &mut world, reply(42, 7, true)).0
        ));
    }
}

#[test]
fn a_late_offer_opens_the_window_unless_the_player_asked_elsewhere() {
    for (mut training, mut world) in [warrior(), p99()] {
        for late in [LIMIT, LIMIT * 9] {
            open(&mut training, &mut world, 42).result.unwrap();
            wait(&mut training, &mut world, LIMIT);
            wait(&mut training, &mut world, late);
            assert!(offered(
                &hear(&mut training, &mut world, reply(42, 7, true)).0
            ));
            assert_eq!(training.trainer.as_ref().unwrap().spawn_id, 42);
            handle(&mut training, &mut world, TrainingRequest::End)
                .result
                .unwrap();
        }
        open(&mut training, &mut world, 42).result.unwrap();
        wait(&mut training, &mut world, LIMIT);
        open(&mut training, &mut world, 45).result.unwrap();
        assert!(!offered(
            &hear(&mut training, &mut world, reply(42, 7, true)).0
        ));
        assert!(offered(
            &hear(&mut training, &mut world, reply(45, 7, true)).0
        ));
        assert_eq!(training.trainer.as_ref().unwrap().spawn_id, 45);
    }
}

#[test]
fn an_offer_does_not_open_a_window_the_player_closed() {
    let (mut training, mut world) = warrior();
    open(&mut training, &mut world, 42).result.unwrap();
    handle(&mut training, &mut world, TrainingRequest::End)
        .result
        .unwrap();
    assert!(!offered(
        &hear(&mut training, &mut world, reply(42, 7, true)).0
    ));
    assert!(training.trainer.is_none());
}

#[test]
fn a_replaced_guildmaster_can_be_asked_again_and_a_practice_stays_reserved() {
    for offered in [false, true] {
        for despawn_first in [false, true] {
            let (mut training, mut world) = language_warrior();
            world.player.corrected().unwrap().languages = Some(vec![20; 28]);
            open(&mut training, &mut world, 42).result.unwrap();
            if offered {
                hear(&mut training, &mut world, reply(42, 7, true));
                assert_eq!(
                    handle(
                        &mut training,
                        &mut world,
                        TrainingRequest::PracticeAt {
                            trainer: 42,
                            subject: TrainingSubject::Language(5)
                        }
                    )
                    .sent
                    .len(),
                    1
                );
            }
            if despawn_first {
                hear(
                    &mut training,
                    &mut world,
                    Message::Event(WorldEvent::Despawn(42)),
                );
            }
            let mut replacement = testing::spawn(42, SpawnKind::Npc);
            replacement.class = Some(20);
            hear(
                &mut training,
                &mut world,
                Message::Event(WorldEvent::Spawns(vec![replacement.clone()])),
            );
            world.spawns.insert(replacement);
            assert!(training.trainer.is_none());
            assert_eq!(practices(&training).len(), usize::from(offered));
            assert_eq!(training.points, Some(3));
            assert!(matches!(
                hear(&mut training, &mut world, reply(42, 7, true)).0,
                Message::TrainingReply(_)
            ));
            assert_eq!(
                handle(
                    &mut training,
                    &mut world,
                    TrainingRequest::PracticeAt {
                        trainer: 42,
                        subject: TrainingSubject::Language(5)
                    }
                )
                .sent,
                []
            );
            let reopened = open(&mut training, &mut world, 42);
            assert_eq!(reopened.sent, [training::titanium_open(42, 7)]);
            hear(&mut training, &mut world, reply(42, 7, true));
            // The same language waits for the practice the server may yet
            // carry out.
            let again = handle(
                &mut training,
                &mut world,
                TrainingRequest::PracticeAt {
                    trainer: 42,
                    subject: TrainingSubject::Language(5),
                },
            );
            assert_eq!(again.sent.len(), usize::from(!offered));
        }
    }
}

#[test]
fn an_answered_eqemu_offer_can_reopen_after_no_spend_replacement() {
    for despawn_first in [false, true] {
        let (mut training, mut world) = language_warrior();
        world.player.corrected().unwrap().languages = Some(vec![20; 28]);
        open(&mut training, &mut world, 42).result.unwrap();
        hear(&mut training, &mut world, reply(42, 7, true));
        if despawn_first {
            hear(
                &mut training,
                &mut world,
                Message::Event(WorldEvent::Despawn(42)),
            );
        }
        let mut replacement = testing::spawn(42, SpawnKind::Npc);
        replacement.class = Some(20);
        hear(
            &mut training,
            &mut world,
            Message::Event(WorldEvent::Spawns(vec![replacement.clone()])),
        );
        world.spawns.insert(replacement);
        assert!(training.trainer.is_none());
        assert_eq!(training.points, Some(3));
        let practice = TrainingRequest::PracticeAt {
            trainer: 42,
            subject: TrainingSubject::Language(5),
        };
        assert_eq!(handle(&mut training, &mut world, practice).sent, []);
        // With no pending Open, a reply cannot silently restore the old offer.
        assert!(matches!(
            hear(&mut training, &mut world, reply(42, 7, true)).0,
            Message::TrainingReply(_)
        ));
        assert_eq!(
            open(&mut training, &mut world, 42).sent,
            [training::titanium_open(42, 7)]
        );
        assert_eq!(
            handle(&mut training, &mut world, practice).sent,
            [],
            "fresh reply required"
        );
        assert!(matches!(
            hear(&mut training, &mut world, reply(42, 7, true)).0,
            Message::Event(WorldEvent::Training(TrainingUpdate::Offered(_)))
        ));
        assert_eq!(
            handle(&mut training, &mut world, practice).sent,
            [training::titanium_practice(42, TrainingSubject::Language(5)).unwrap()]
        );
    }
}

#[test]
fn an_answered_eqemu_offer_can_reopen_after_same_admission_recovery() {
    let (mut training, mut world) = language_warrior();
    world.player.corrected().unwrap().languages = Some(vec![0; 28]);
    open(&mut training, &mut world, 42).result.unwrap();
    hear(&mut training, &mut world, reply(42, 7, true));
    let session_id = world.session_id();
    world.lifecycle.mark_dead();
    hear(
        &mut training,
        &mut world,
        Message::Event(WorldEvent::ZoningAnswer(Admitted {
            session_id,
            event: ZoningAnswer::DeathBind,
        })),
    );
    assert!(training.trainer.is_none());
    assert_eq!(training.points, Some(3));
    // Model fixture for the recovered world: retain the same admission,
    // trainer and Training owner. This is not a live recovery claim.
    *world.lifecycle = super::super::lifecycle::ZoneLifecycle::default();
    assert_eq!(world.session_id(), session_id);
    assert_eq!(
        open(&mut training, &mut world, 42).sent,
        [training::titanium_open(42, 7)]
    );
    let practice = TrainingRequest::PracticeAt {
        trainer: 42,
        subject: TrainingSubject::Language(5),
    };
    assert_eq!(handle(&mut training, &mut world, practice).sent, []);
    hear(&mut training, &mut world, reply(42, 7, true));
    assert_eq!(
        handle(&mut training, &mut world, practice).sent,
        [training::titanium_practice(42, TrainingSubject::Language(5)).unwrap()]
    );
}

/// Opens a received language offer with one withheld flag, retaining the
/// exact cap projection assertion before tests issue a practice.
fn language_offer_with_one_missing_flag() -> (Training, World) {
    let (mut training, mut world) = language_warrior();
    world.player.corrected().unwrap().languages = Some(vec![20; 28]);
    open(&mut training, &mut world, 42).result.unwrap();
    let mut reply_body = training::titanium_open(42, 7).body;
    reply_body[412] = 1;
    reply_body[413..445].fill(0xc9);
    reply_body[413 + 2] = 0;
    let reply = eq_network_game::message::titanium(training::OFFER_OPCODE, &reply_body).remove(0);
    let (offered, _) = hear(&mut training, &mut world, reply);
    let Message::Event(WorldEvent::Training(TrainingUpdate::Offered(offer))) = offered else {
        panic!("no offer");
    };
    let mut expected_caps = vec![100; 26];
    for language in [2, 4, 10, 12, 21, 22, 23, 24, 25] {
        expected_caps[language] = 0;
    }
    assert_eq!(offer.language_caps, expected_caps);
    (training, world)
}

#[test]
fn eqemu_language_offers_use_native_and_server_bounds_and_correlate_the_update_bank() {
    let (mut training, mut world) = language_offer_with_one_missing_flag();
    let request = TrainingRequest::PracticeAt {
        trainer: 42,
        subject: TrainingSubject::Language(5),
    };
    assert_eq!(
        handle(&mut training, &mut world, request).sent,
        [training::titanium_practice(42, TrainingSubject::Language(5)).unwrap()]
    );
    assert_eq!(handle(&mut training, &mut world, request).sent, []);
    assert_eq!(
        handle(
            &mut training,
            &mut world,
            TrainingRequest::PracticeAt {
                trainer: 42,
                subject: TrainingSubject::Language(2)
            }
        )
        .sent,
        []
    );
    // The ordinary skill with the same index is not the language response.
    let mut ordinary = Message::Event(WorldEvent::Skill {
        skill_id: 5,
        value: 21,
    });
    training.explain(&mut ordinary, &world, Instant::now());
    assert!(matches!(
        ordinary,
        Message::Event(WorldEvent::Skill { skill_id: 5, .. })
    ));
    assert_eq!(practices(&training).len(), 1);
    let (answer, events) = hear(
        &mut training,
        &mut world,
        Message::Event(WorldEvent::Skill {
            skill_id: 105,
            value: 21,
        }),
    );
    assert!(matches!(
        answer,
        Message::Event(WorldEvent::Training(TrainingUpdate::Trained {
            skill: 105,
            value: 21,
            cost: 10
        }))
    ));
    assert!(events
        .iter()
        .any(|event| matches!(event, ClientEvent::World(WorldEvent::PracticePoints(2)))));
    assert_eq!(
        handle(
            &mut training,
            &mut world,
            TrainingRequest::PracticeAt {
                trainer: 43,
                subject: TrainingSubject::Language(5)
            }
        )
        .sent,
        []
    );
    assert_eq!(
        handle(
            &mut training,
            &mut world,
            TrainingRequest::PracticeAt {
                trainer: 42,
                subject: TrainingSubject::Language(26)
            }
        )
        .sent,
        []
    );
    world
        .player
        .corrected()
        .unwrap()
        .languages
        .as_mut()
        .unwrap()[5] = 100;
    assert_eq!(handle(&mut training, &mut world, request).sent, []);
    world.player.corrected().unwrap().languages = None;
    assert_eq!(handle(&mut training, &mut world, request).sent, []);
    handle(&mut training, &mut world, TrainingRequest::End)
        .result
        .unwrap();
    assert_eq!(handle(&mut training, &mut world, request).sent, []);
}

#[test]
fn an_unanswered_language_can_be_practiced_again_once_it_is_given_up() {
    let (mut training, mut world) = language_warrior();
    world.player.corrected().unwrap().languages = Some(vec![20; 28]);
    open(&mut training, &mut world, 42).result.unwrap();
    hear(&mut training, &mut world, reply(42, 7, true));
    let request = TrainingRequest::PracticeAt {
        trainer: 42,
        subject: TrainingSubject::Language(5),
    };
    assert_eq!(handle(&mut training, &mut world, request).sent.len(), 1);
    assert_eq!(
        refusals(&handle(&mut training, &mut world, request).events),
        ["Wait for an answer from the guildmaster"]
    );
    wait(&mut training, &mut world, LIMIT);
    assert_eq!(
        refusals(&handle(&mut training, &mut world, request).events),
        ["No answer from the guildmaster yet. Try again in a moment"]
    );
    // Its point and its cost are kept back, and the balance stays known.
    assert_eq!((training.points, training.owed()), (Some(3), (1, 10)));
    never_answered(&mut training, &mut world);
    assert_eq!((training.points, training.owed()), (Some(3), (0, 0)));
    assert_eq!(handle(&mut training, &mut world, request).sent.len(), 1);
}

#[test]
fn a_late_practice_answer_spends_its_point_and_cost_once() {
    let rise = || {
        Message::Event(WorldEvent::Skill {
            skill_id: 105,
            value: 21,
        })
    };
    for trained in [true, false] {
        let (mut training, mut world) = language_warrior();
        world.player.corrected().unwrap().languages = Some(vec![20; 28]);
        open(&mut training, &mut world, 42).result.unwrap();
        hear(&mut training, &mut world, reply(42, 7, true));
        let request = TrainingRequest::PracticeAt {
            trainer: 42,
            subject: TrainingSubject::Language(5),
        };
        handle(&mut training, &mut world, request).result.unwrap();
        wait(&mut training, &mut world, LIMIT);
        if !trained {
            never_answered(&mut training, &mut world);
        }
        let (answer, _) = hear(&mut training, &mut world, rise());
        assert_eq!(
            matches!(
                answer,
                Message::Event(WorldEvent::Training(TrainingUpdate::Trained {
                    skill: 105,
                    value: 21,
                    cost: 10
                }))
            ),
            trained
        );
        assert_eq!(training.points, Some(if trained { 2 } else { 3 }));
        let (again, _) = hear(&mut training, &mut world, rise());
        assert!(matches!(again, Message::Event(WorldEvent::Skill { .. })));
    }
}

#[test]
fn language_eligibility_and_caps_apply_to_eqemu_and_p99() {
    for project1999 in [false, true] {
        for (language, level, value, flag, cap, allowed) in [
            (0, 1, Some(0), true, 100, true),
            (0, 1, Some(100), true, 100, false),
            (1, 9, Some(0), true, 0, false),
            (1, 10, Some(0), true, 100, true),
            (5, 19, Some(20), true, 0, false),
            (5, 20, Some(20), true, 100, true),
            (5, 20, Some(100), true, 100, false),
            (1, 10, Some(0), false, 0, false),
            (1, 10, None, true, 100, false),
            (25, 100, Some(0), true, 0, false),
        ] {
            let (mut training, mut world) = if project1999 { p99() } else { warrior() };
            let player = world.player.corrected().unwrap();
            player.level = level;
            player.languages = value.map(|value| vec![value; 32]);
            open(&mut training, &mut world, 42).result.unwrap();
            let Message::TrainingReply(mut answer) = reply(42, 7, true) else {
                panic!("expected trainer reply");
            };
            answer.language_flags[usize::from(language)] = u8::from(flag);
            hear(&mut training, &mut world, Message::TrainingReply(answer));
            assert_eq!(
                training
                    .trainer
                    .as_ref()
                    .unwrap()
                    .offer
                    .as_ref()
                    .unwrap()
                    .subject_cap(TrainingSubject::Language(language)),
                cap,
                "P99 {project1999}, language {language}, level {level}, value {value:?}"
            );
            let purse = world.coins.purse;
            let outcome = handle(
                &mut training,
                &mut world,
                TrainingRequest::PracticeAt {
                    trainer: 42,
                    subject: TrainingSubject::Language(language),
                },
            );
            outcome.result.unwrap();
            if allowed {
                assert_eq!(
                    outcome.sent,
                    [
                        training::titanium_practice(42, TrainingSubject::Language(language))
                            .unwrap()
                    ]
                );
                if project1999 {
                    assert!(practices(&training).is_empty());
                    assert_eq!(training.points, Some(2));
                    assert!(matches!(world.take_news().as_slice(),
                        [Message::Event(WorldEvent::Training(TrainingUpdate::Practiced {
                            subject: TrainingSubject::Language(got), from, cost
                        })), Message::Event(WorldEvent::PracticePoints(2))]
                        if *got == language && *from == u32::from(value.unwrap())
                            && *cost == if value == Some(20) { 10 } else { 0 }));
                } else {
                    let practice = practices(&training)[0];
                    assert_eq!(practice.from, u32::from(value.unwrap()));
                    assert_eq!(practice.cost, if value == Some(20) { 10 } else { 0 });
                }
            } else {
                assert!(outcome.sent.is_empty(), "refusal must encode no command");
                assert_eq!(refusals(&outcome.events).len(), 1);
                assert!(practices(&training).is_empty());
                assert_eq!(training.points, Some(3));
            }
            assert_eq!(world.coins.purse, purse);
        }
    }
}

#[test]
fn language_practice_rechecks_native_eligibility_after_the_offer() {
    for project1999 in [false, true] {
        for (race, level) in [(1, 19), (999, 20)] {
            let (mut training, mut world) = if project1999 { p99() } else { warrior() };
            let player = world.player.corrected().unwrap();
            player.level = 20;
            player.languages = Some(vec![20; 32]);
            open_and_admit(&mut training, &mut world, 42);
            assert_eq!(
                training
                    .trainer
                    .as_ref()
                    .unwrap()
                    .offer
                    .as_ref()
                    .unwrap()
                    .subject_cap(TrainingSubject::Language(5)),
                100
            );
            let player = world.player.corrected().unwrap();
            player.race = race;
            player.level = level;
            let outcome = handle(
                &mut training,
                &mut world,
                TrainingRequest::PracticeAt {
                    trainer: 42,
                    subject: TrainingSubject::Language(5),
                },
            );
            outcome.result.unwrap();
            assert_eq!(outcome.sent, []);
            assert_eq!(
                refusals(&outcome.events),
                ["Your guildmaster cannot train you in that language yet."]
            );
            assert!(practices(&training).is_empty());
            assert_eq!(training.points, Some(3));
        }
    }
}

#[test]
fn p99_language_training_uses_native_eligibility_and_spends_on_each_press() {
    let (mut training, mut world) = p99();
    let player = world.player.corrected().unwrap();
    player.race = 1;
    player.languages = Some(vec![0; 32]);
    open_and_admit(&mut training, &mut world, 42);
    let offer = training.trainer.as_ref().unwrap().offer.as_ref().unwrap();
    assert_eq!(
        (
            offer.language_caps[1],
            offer.language_caps[5],
            offer.language_caps[25]
        ),
        (100, 0, 0)
    );
    let request = TrainingRequest::PracticeAt {
        trainer: 42,
        subject: TrainingSubject::Language(1),
    };
    assert_eq!(handle(&mut training, &mut world, request).sent.len(), 1);
    let (answer, _) = hear(
        &mut training,
        &mut world,
        Message::Event(WorldEvent::Skill {
            skill_id: 101,
            value: 1,
        }),
    );
    assert!(matches!(
        answer,
        Message::Event(WorldEvent::Skill {
            skill_id: 101,
            value: 1
        })
    ));
    assert_eq!(training.points, Some(2));
    assert_eq!(handle(&mut training, &mut world, request).sent.len(), 1);
    assert_eq!(training.points, Some(1));
}

#[test]
fn eqemu_does_not_accept_unrequested_or_wrong_player_language_offers() {
    let (mut training, mut world) = warrior();
    assert!(matches!(
        hear(&mut training, &mut world, reply(42, 7, true)).0,
        Message::TrainingReply(_)
    ));
    open(&mut training, &mut world, 42).result.unwrap();
    for message in [reply(43, 7, true), reply(42, 9, true)] {
        assert!(matches!(
            hear(&mut training, &mut world, message).0,
            Message::TrainingReply(_)
        ));
    }
    assert!(matches!(
        hear(&mut training, &mut world, reply(42, 7, true)).0,
        Message::Event(WorldEvent::Training(TrainingUpdate::Offered(_)))
    ));
}

#[test]
fn only_the_players_own_guildmaster_in_reach_opens_training() {
    let (mut training, mut world) = warrior();
    for (trainer, reason) in [
        (43, "That is not your guildmaster."),
        (44, "You are too far away from your guildmaster."),
        (99, "You must first target your guildmaster."),
    ] {
        let outcome = handle(&mut training, &mut world, TrainingRequest::Open { trainer });
        assert!(outcome.sent.is_empty(), "sent {:?}", outcome.sent);
        assert_eq!(refusals(&outcome.events), [reason]);
    }
    let outcome = handle(
        &mut training,
        &mut world,
        TrainingRequest::Open { trainer: 42 },
    );
    assert_eq!(outcome.sent, [training::titanium_open(42, 7)]);
    // Before the answer, there is nothing to practice yet.
    let outcome = handle(
        &mut training,
        &mut world,
        TrainingRequest::Train { skill: 30 },
    );
    assert_eq!(
        refusals(&outcome.events),
        ["You are not training with a guildmaster."]
    );
}

#[test]
fn a_practice_spends_a_point_and_its_cost_when_the_skill_rises() {
    let (mut training, mut world) = warrior();
    handle(
        &mut training,
        &mut world,
        TrainingRequest::Open { trainer: 42 },
    )
    .result
    .unwrap();
    testing::run(|out| training.observe(&offer(42), &mut world, out))
        .result
        .unwrap();
    // A skill the guildmaster does not teach is refused.
    let outcome = handle(
        &mut training,
        &mut world,
        TrainingRequest::Train { skill: 10 },
    );
    assert_eq!(
        refusals(&outcome.events),
        ["Your guildmaster cannot train you in that skill."]
    );
    let outcome = handle(
        &mut training,
        &mut world,
        TrainingRequest::Train { skill: 30 },
    );
    assert_eq!(outcome.sent, [training::titanium_train(42, 30).unwrap()]);
    // The server's answer is the practice, with its cost: 2 cubed over
    // a hundred is nothing yet.
    let mut answer = Message::Event(WorldEvent::Skill {
        skill_id: 30,
        value: 13,
    });
    training.explain(&mut answer, &world, Instant::now());
    assert!(matches!(
        answer,
        Message::Event(WorldEvent::Training(TrainingUpdate::Trained {
            skill: 30,
            value: 13,
            cost: 0
        }))
    ));
    let outcome = testing::run(|out| training.observe(&answer, &mut world, out));
    assert!(outcome
        .events
        .iter()
        .any(|event| matches!(event, ClientEvent::World(WorldEvent::PracticePoints(2)))));
    // A refusal at the level's cap answers with the same value and costs
    // nothing.
    handle(
        &mut training,
        &mut world,
        TrainingRequest::Train { skill: 30 },
    )
    .result
    .unwrap();
    let mut refused = Message::Event(WorldEvent::Skill {
        skill_id: 30,
        value: 12,
    });
    training.explain(&mut refused, &world, Instant::now());
    assert!(matches!(refused, Message::Event(WorldEvent::Skill { .. })));
    assert!(practices(&training).is_empty());
    // Leaving tells the server and the host.
    let outcome = handle(&mut training, &mut world, TrainingRequest::End);
    assert_eq!(outcome.sent, [training::titanium_end(42, 7)]);
    assert!(outcome.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::Training(TrainingUpdate::Ended))
    )));
}

#[test]
fn practices_stop_at_the_points_and_coins_the_player_has() {
    let (mut training, mut world) = warrior();
    handle(
        &mut training,
        &mut world,
        TrainingRequest::Open { trainer: 42 },
    )
    .result
    .unwrap();
    hear(&mut training, &mut world, reply(42, 7, true));
    // Three points: three practices go out unanswered, the fourth waits.
    for _ in 0..3 {
        let outcome = handle(
            &mut training,
            &mut world,
            TrainingRequest::Train { skill: 30 },
        );
        assert_eq!(outcome.sent.len(), 1);
    }
    let outcome = handle(
        &mut training,
        &mut world,
        TrainingRequest::Train { skill: 30 },
    );
    assert_eq!(
        refusals(&outcome.events),
        ["You do not have any practice points left."]
    );
    // Unanswered practices are forgotten after a while.
    wait(&mut training, &mut world, LIMIT);
    assert_eq!(practices(&training).len(), 3);
    never_answered(&mut training, &mut world);
    assert!(practices(&training).is_empty());
    // A skill of 110 costs a hundred platinum, more than 10 gold.
    if let Some(player) = world.player.corrected() {
        player.skills.as_mut().unwrap()[30] = 110;
    }
    let outcome = handle(
        &mut training,
        &mut world,
        TrainingRequest::Train { skill: 30 },
    );
    assert_eq!(
        refusals(&outcome.events),
        ["You cannot afford to train that skill."]
    );
}

fn p99() -> (Training, World) {
    let (_, mut world) = warrior();
    *world.admitted = Some(Instant::now());
    let mut training = Training::new(SkillTraining::AtPress);
    testing::run(|out| training.admitted(&mut world, out))
        .result
        .unwrap();
    (training, world)
}

fn hear(
    training: &mut Training,
    world: &mut World,
    mut message: Message,
) -> (Message, Vec<ClientEvent>) {
    training.explain(&mut message, world, Instant::now());
    let outcome = testing::run(|out| training.observe(&message, world, out));
    outcome.result.unwrap();
    (message, outcome.events)
}

fn reply(trainer: u16, recipient: u16, accepted: bool) -> Message {
    let mut body = training::titanium_open(trainer, recipient).body;
    body[412] = u8::from(accepted);
    body[413..445].fill(0xc9);
    body[8 + 30 * 4] = 200;
    eq_network_game::message::titanium(training::OFFER_OPCODE, &body).remove(0)
}

fn open(training: &mut Training, world: &mut World, trainer: u16) -> testing::Outcome<Result<()>> {
    handle(training, world, TrainingRequest::Open { trainer })
}

fn open_and_admit(training: &mut Training, world: &mut World, trainer: u16) {
    let opened = open(training, world, trainer);
    opened.result.unwrap();
    assert_eq!(opened.sent, [training::titanium_open(trainer, 7)]);
    assert!(matches!(
        hear(training, world, reply(trainer, 7, true)).0,
        Message::Event(WorldEvent::Training(TrainingUpdate::Offered(_)))
    ));
}

#[test]
fn p99_requires_the_requested_trainer_recipient_and_admission_flag() {
    let (mut training, mut world) = p99();
    assert!(matches!(
        hear(&mut training, &mut world, reply(42, 7, true)).0,
        Message::TrainingReply(_)
    ));
    open(&mut training, &mut world, 42).result.unwrap();
    for message in [reply(43, 7, true), reply(42, 9, true), reply(42, 9, false)] {
        let (message, events) = hear(&mut training, &mut world, message);
        assert!(matches!(message, Message::TrainingReply(_)));
        assert!(events.is_empty());
    }
    assert!(matches!(
        hear(&mut training, &mut world, reply(42, 7, true)).0,
        Message::Event(WorldEvent::Training(TrainingUpdate::Offered(_)))
    ));
}

#[test]
fn p99_answered_trainers_can_reopen_without_rezoning() {
    for accepted in [true, false] {
        let (mut training, mut world) = p99();
        open(&mut training, &mut world, 42).result.unwrap();
        hear(&mut training, &mut world, reply(42, 7, accepted));
        handle(&mut training, &mut world, TrainingRequest::End)
            .result
            .unwrap();
        assert_eq!(
            open(&mut training, &mut world, 42).sent,
            [training::titanium_open(42, 7)]
        );
        assert_eq!(training.points, Some(3));
    }
}

#[test]
fn p99_mastered_language_and_no_points_keep_the_native_refusal_context() {
    for (points, expected) in [(3, 0x327e), (0, 0x327d)] {
        let (mut training, mut world) = p99();
        world.player.corrected().unwrap().languages = Some(vec![100; 32]);
        training.points = Some(points);
        open_and_admit(&mut training, &mut world, 42);
        let refused = handle(
            &mut training,
            &mut world,
            TrainingRequest::PracticeAt {
                trainer: 42,
                subject: TrainingSubject::Language(1),
            },
        );
        assert_eq!(refused.sent, []);
        assert!(refused.events.iter().any(|event| matches!(event,
            ClientEvent::World(WorldEvent::TrainingAnswer(Admitted { event: TrainingAnswer::Refused { string_id: Some(id), .. }, .. })) if *id == expected)));
        assert_eq!(training.points, Some(points));
    }
}

#[test]
fn p99_failed_transport_commits_no_press_projection() {
    struct Broken;
    impl super::super::feature::Sink for Broken {
        fn send(&mut self, _: &eq_network_game::command::EncodedCommand) -> Result<()> {
            anyhow::bail!("synthetic send failure")
        }
        fn send_unreliable(
            &mut self,
            packet: &eq_network_game::command::EncodedCommand,
        ) -> Result<()> {
            self.send(packet)
        }
        fn last_received_seconds(&self) -> u64 {
            0
        }
    }
    let (mut training, mut world) = p99();
    open_and_admit(&mut training, &mut world, 42);
    let purse = world.coins.purse;
    let failed = testing::run(|out| {
        let mut broken = Broken;
        let mut failing = Out {
            now: out.now,
            sink: &mut broken,
            log: &mut *out.log,
            wire: out.wire,
            sender: out.sender,
        };
        training.handle(
            &ask(TrainingRequest::TrainAt {
                trainer: 42,
                skill: 30,
            }),
            &mut world,
            &mut failing,
        )
    });
    assert!(failed.result.is_err());
    assert_eq!(training.points, Some(3));
    assert_eq!(world.coins.purse, purse);
    assert_eq!(
        world.player.as_ref().unwrap().skills.as_ref().unwrap()[30],
        12
    );
    assert!(matches!(world.take_news().as_slice(), []));
    assert!(practices(&training).is_empty());
    let failed_end = testing::run(|out| {
        let mut broken = Broken;
        let mut failing = Out {
            now: out.now,
            sink: &mut broken,
            log: &mut *out.log,
            wire: out.wire,
            sender: out.sender,
        };
        training.handle(&ask(TrainingRequest::End), &mut world, &mut failing)
    });
    assert!(failed_end.result.is_err());
    assert!(training.trainer.as_ref().unwrap().offer.is_some());
    assert_eq!(training.points, Some(3));
}

#[test]
fn p99_press_spends_once_and_received_skills_do_not_spend_again() {
    for from in [0, 12] {
        let (mut training, mut world) = p99();
        world.player.corrected().unwrap().skills.as_mut().unwrap()[30] = from;
        open_and_admit(&mut training, &mut world, 42);
        let request = TrainingRequest::TrainAt {
            trainer: 42,
            skill: 30,
        };
        for left in [2, 1, 0] {
            assert_eq!(handle(&mut training, &mut world, request).sent.len(), 1);
            assert_eq!(training.points, Some(left));
            assert!(practices(&training).is_empty());
            assert!(matches!(world.take_news().as_slice(),
                [Message::Event(WorldEvent::Training(TrainingUpdate::Practiced {
                    subject: TrainingSubject::Skill(30), from: got, cost: 0
                })), Message::Event(WorldEvent::PracticePoints(got_points))]
                if *got == from && *got_points == left));
            let (_, events) = hear(
                &mut training,
                &mut world,
                Message::Event(WorldEvent::Skill {
                    skill_id: 30,
                    value: from + 1,
                }),
            );
            assert!(events.is_empty());
            assert_eq!(training.points, Some(left));
        }
        let refused = handle(&mut training, &mut world, request);
        assert_eq!(refused.sent, []);
        assert!(refused.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::TrainingAnswer(Admitted {
                event: TrainingAnswer::Refused {
                    string_id: Some(0x327d),
                    ..
                },
                ..
            }))
        )));
        hear(
            &mut training,
            &mut world,
            Message::Event(WorldEvent::PracticePoints(5)),
        );
        assert_eq!(training.points, Some(5));
        assert_eq!(handle(&mut training, &mut world, request).sent.len(), 1);
    }
}

#[test]
fn p99_cancel_and_replacement_keep_the_local_balance_without_pending_spends() {
    let (mut training, mut world) = p99();
    open_and_admit(&mut training, &mut world, 42);
    handle(
        &mut training,
        &mut world,
        TrainingRequest::TrainAt {
            trainer: 42,
            skill: 30,
        },
    )
    .result
    .unwrap();
    world.take_news();
    handle(&mut training, &mut world, TrainingRequest::End)
        .result
        .unwrap();
    assert_eq!(training.points, Some(2));
    assert!(practices(&training).is_empty());
    open_and_admit(&mut training, &mut world, 42);
    handle(
        &mut training,
        &mut world,
        TrainingRequest::TrainAt {
            trainer: 42,
            skill: 30,
        },
    )
    .result
    .unwrap();
    assert_eq!(training.points, Some(1));
    let (mut next, mut fresh) = p99();
    fresh.player.corrected().unwrap().practice_points = Some(7);
    testing::run(|out| next.admitted(&mut fresh, out))
        .result
        .unwrap();
    assert_eq!(next.points, Some(7));
}

#[test]
fn levels_beyond_the_highest_bring_five_points_each() {
    let (mut training, mut world) = warrior();
    let level = |current, previous| {
        Message::Event(WorldEvent::Level {
            current,
            previous,
            experience: 0,
        })
    };
    let outcome = testing::run(|out| training.observe(&level(12, 10), &mut world, out));
    assert!(outcome
        .events
        .iter()
        .any(|event| matches!(event, ClientEvent::World(WorldEvent::PracticePoints(13)))));
    // Losing a level and gaining it back brings nothing.
    testing::run(|out| training.observe(&level(11, 12), &mut world, out))
        .result
        .unwrap();
    let outcome = testing::run(|out| training.observe(&level(12, 11), &mut world, out));
    assert!(outcome.events.is_empty());
    assert_eq!(training.points, Some(13));
}

/// The warrior on TAKP or Quarm: kick at 50, tracking (skill 53)
/// untrained at 254.
fn mac_warrior() -> (Training, World) {
    let (_, mut world) = warrior();
    let player = world.player.corrected().unwrap();
    let skills = player.skills.as_mut().unwrap();
    skills[30] = 50;
    skills[53] = 254;
    let mut training = Training::new(SkillTraining::OnSkillUpMac);
    testing::run(|out| training.admitted(&mut world, out))
        .result
        .unwrap();
    (training, world)
}

/// TAKP's and Quarm's answer: kick to 200 and tracking to 100, at the
/// price scale `scale`, every language flagged.
fn mac_reply(trainer: u16, scale: f32) -> Message {
    let mut body = training::eqmac_open(trainer, 7).body;
    body[4 + 30 * 2..4 + 30 * 2 + 2].copy_from_slice(&200u16.to_le_bytes());
    body[4 + 53 * 2..4 + 53 * 2 + 2].copy_from_slice(&100u16.to_le_bytes());
    body[204..208].copy_from_slice(&scale.to_le_bytes());
    body[208] = 1;
    body[209..241].fill(201);
    eq_network_game::message::eqmac(training::EQMAC_OFFER_OPCODE, &body).remove(0)
}

fn mac_handle(
    training: &mut Training,
    world: &mut World,
    request: TrainingRequest,
) -> testing::Outcome<Result<()>> {
    testing::run_on(&super::super::wire::EqMac, |out| {
        training.handle(&ask(request), world, out)
    })
}

fn mac_open(training: &mut Training, world: &mut World) -> training::TrainingOffer {
    let opened = mac_handle(training, world, TrainingRequest::Open { trainer: 42 });
    opened.result.unwrap();
    assert_eq!(opened.sent, [training::eqmac_open(42, 7)]);
    let (offered, _) = hear(training, world, mac_reply(42, 1.25));
    let Message::Event(WorldEvent::Training(TrainingUpdate::Offered(offer))) = offered else {
        panic!("expected the offer, got {offered:?}");
    };
    assert_eq!(offer.cap(30), 200);
    assert_eq!(offer.price_scale.map(training::PriceScale::get), Some(1.25));
    offer
}

/// A made-up language table (no program values): language 0 at 1, 10
/// and 23 at 99, language 5 at 1 for humans, everything else at 30.
fn made_up_levels() -> training::LanguageLevels {
    let mut rows = [[30; 14]; training::EQMAC_TABLE_LANGUAGES];
    rows[0] = [1; 14];
    rows[10] = [99; 14];
    rows[23] = [99; 14];
    rows[5][0] = 1;
    training::LanguageLevels::checked(rows).unwrap()
}

/// The TAKP or Quarm warrior (a human) with the installed table, who
/// speaks languages 5 and 6 at 20 and nothing else.
fn mac_speaker() -> (Training, World) {
    let (training, mut world) = mac_warrior();
    world.set_language_levels(Some(made_up_levels()));
    let mut languages = vec![0; 28];
    languages[5] = 20;
    languages[6] = 20;
    world.player.corrected().unwrap().languages = Some(languages);
    (training, world)
}

fn practice_language(language: u8) -> TrainingRequest {
    TrainingRequest::PracticeAt {
        trainer: 42,
        subject: TrainingSubject::Language(language),
    }
}

/// Each refusal's program line and what it names.
fn refusal_lines(events: &[ClientEvent]) -> Vec<(Option<u32>, Vec<String>)> {
    events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::World(WorldEvent::TrainingAnswer(Admitted {
                event:
                    TrainingAnswer::Refused {
                        string_id,
                        arguments,
                        ..
                    },
                ..
            })) => Some((*string_id, arguments.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn a_mac_practice_is_priced_by_the_guildmaster_s_scale() {
    let (mut training, mut world) = mac_warrior();
    mac_open(&mut training, &mut world);
    let kick = TrainingRequest::PracticeAt {
        trainer: 42,
        subject: TrainingSubject::Skill(30),
    };
    let sent = mac_handle(&mut training, &mut world, kick);
    sent.result.unwrap();
    assert_eq!(
        sent.sent,
        [training::eqmac_practice(42, 7, TrainingSubject::Skill(30)).unwrap()]
    );
    // 40^3 * 1.25 * 0.0099999998, cut: 799 copper.
    let (trained, events) = hear(
        &mut training,
        &mut world,
        Message::Event(WorldEvent::Skill {
            skill_id: 30,
            value: 51,
        }),
    );
    assert!(
        matches!(
            trained,
            Message::Event(WorldEvent::Training(TrainingUpdate::Trained {
                skill: 30,
                value: 51,
                cost: 799
            }))
        ),
        "{trained:?}"
    );
    assert!(events
        .iter()
        .any(|event| matches!(event, ClientEvent::World(WorldEvent::PracticePoints(2)))));
}

#[test]
fn a_mac_untrained_skill_is_free_and_rises_from_254() {
    let (mut training, mut world) = mac_warrior();
    mac_open(&mut training, &mut world);
    let tracking = TrainingRequest::PracticeAt {
        trainer: 42,
        subject: TrainingSubject::Skill(53),
    };
    mac_handle(&mut training, &mut world, tracking)
        .result
        .unwrap();
    let (trained, _) = hear(
        &mut training,
        &mut world,
        Message::Event(WorldEvent::Skill {
            skill_id: 53,
            value: 10,
        }),
    );
    assert!(
        matches!(
            trained,
            Message::Event(WorldEvent::Training(TrainingUpdate::Trained {
                skill: 53,
                value: 10,
                cost: 0
            }))
        ),
        "{trained:?}"
    );
    // A refusal repeats the value and spends nothing.
    mac_handle(&mut training, &mut world, tracking)
        .result
        .unwrap();
    let unchanged = Message::Event(WorldEvent::Skill {
        skill_id: 53,
        value: 254,
    });
    let (heard, events) = hear(&mut training, &mut world, unchanged);
    assert!(
        matches!(
            heard,
            Message::Event(WorldEvent::Skill {
                skill_id: 53,
                value: 254
            })
        ),
        "{heard:?}"
    );
    assert!(
        practices(&training).is_empty(),
        "the refusal closed the practice"
    );
    assert!(!events
        .iter()
        .any(|event| matches!(event, ClientEvent::World(WorldEvent::PracticePoints(_)))));
}

#[test]
fn mac_languages_stay_shut_without_the_installed_table() {
    let (mut training, mut world) = mac_warrior();
    world.player.corrected().unwrap().languages = Some(vec![20; 28]);
    let offer = mac_open(&mut training, &mut world);
    assert_eq!(offer.language_caps, [0; training::LANGUAGES as usize]);
    let held = mac_handle(&mut training, &mut world, practice_language(5));
    held.result.unwrap();
    assert_eq!(held.sent, []);
    assert_eq!(
        refusals(&held.events),
        ["Language training needs the installed program's language table."]
    );
    assert_eq!(refusal_lines(&held.events), [(None, Vec::new())]);
    assert!(world.take_news().is_empty());
}

#[test]
fn the_mac_window_lists_only_the_languages_the_player_speaks() {
    let (mut training, mut world) = mac_speaker();
    let offer = mac_open(&mut training, &mut world);
    let listed: Vec<usize> = (0..offer.language_caps.len())
        .filter(|language| offer.language_caps[*language] != 0)
        .collect();
    assert_eq!(listed, [5, 6]);
    assert_eq!(offer.language_caps[5], 201);
    let unspoken = mac_handle(&mut training, &mut world, practice_language(7));
    assert_eq!(unspoken.sent, []);
    assert_eq!(refusal_lines(&unspoken.events), [(None, Vec::new())]);
}

#[test]
fn the_mac_language_gate_refuses_in_the_programs_order() {
    let (mut training, mut world) = mac_speaker();
    mac_open(&mut training, &mut world);
    training.points = Some(0);
    let refused = |training: &mut Training, world: &mut World, language| {
        let outcome = mac_handle(training, world, practice_language(language));
        outcome.result.unwrap();
        assert_eq!(outcome.sent, [], "nothing is sent on a refusal");
        assert!(world.take_news().is_empty(), "nothing is resolved");
        refusal_lines(&outcome.events)
    };
    // Language 6 at level 10 against the table's 30, before the points.
    assert_eq!(
        refused(&mut training, &mut world, 6),
        [(Some(EQMAC_LANGUAGE_TOO_YOUNG), Vec::new())]
    );
    world.player.corrected().unwrap().level = 30;
    assert_eq!(
        refused(&mut training, &mut world, 6),
        [(Some(EQMAC_NO_PRACTICES), Vec::new())]
    );
    training.points = Some(3);
    world
        .player
        .corrected()
        .unwrap()
        .languages
        .as_mut()
        .unwrap()[6] = 100;
    assert_eq!(
        refused(&mut training, &mut world, 6),
        [(Some(EQMAC_LANGUAGE_MASTERED), vec!["6".to_owned()])]
    );
    world
        .player
        .corrected()
        .unwrap()
        .languages
        .as_mut()
        .unwrap()[6] = 25;
    let offer = training.trainer.as_mut().unwrap().offer.as_mut().unwrap();
    offer.language_caps[6] = 25;
    assert_eq!(
        refused(&mut training, &mut world, 6),
        [(Some(EQMAC_TRAINER_LIMIT), Vec::new())]
    );
}

#[test]
fn a_mac_language_practice_needs_the_programs_figure_in_coins() {
    let (mut training, mut world) = mac_speaker();
    mac_open(&mut training, &mut world);
    // 50 over 10, cubed, at 1.25 and 0.01: 1,562 copper of the 1,000.
    world
        .player
        .corrected()
        .unwrap()
        .languages
        .as_mut()
        .unwrap()[5] = 60;
    let short = mac_handle(&mut training, &mut world, practice_language(5));
    short.result.unwrap();
    assert_eq!(short.sent, []);
    let name = world.spawns.visible(42).unwrap().name.clone();
    assert_eq!(
        refusal_lines(&short.events),
        [(Some(EQMAC_CANNOT_AFFORD), vec![name])]
    );
    // 40 over: 800 copper, which the purse holds.
    world
        .player
        .corrected()
        .unwrap()
        .languages
        .as_mut()
        .unwrap()[5] = 50;
    let paid = mac_handle(&mut training, &mut world, practice_language(5));
    paid.result.unwrap();
    assert_eq!(paid.sent.len(), 1);
}

#[test]
fn a_mac_language_practice_is_resolved_at_once_as_the_program_does() {
    let (mut training, mut world) = mac_speaker();
    mac_open(&mut training, &mut world);
    let sent = mac_handle(&mut training, &mut world, practice_language(5));
    sent.result.unwrap();
    assert_eq!(
        sent.sent,
        [training::eqmac_practice(42, 7, TrainingSubject::Language(5)).unwrap()]
    );
    assert_eq!(refusals(&sent.events), Vec::<String>::new());
    assert!(practices(&training).is_empty(), "no answer is awaited");
    let mut news = world.take_news();
    assert_eq!(news.len(), 1, "{news:?}");
    let resolve = news.remove(0);
    let Message::Event(WorldEvent::Training(TrainingUpdate::Trained { skill, value, cost })) =
        &resolve
    else {
        panic!("expected the resolve, got {resolve:?}");
    };
    assert_eq!(*skill, TrainingSubject::Language(5).update_id());
    assert_eq!(*value, 21);
    // The server's own figure, which it takes without a word: 10 over
    // 10, cubed, at 1.25, cut.
    assert_eq!(
        *cost,
        training::eqmac_practice_cost(20, training::PriceScale::new(1.25))
    );
    let (_, events) = hear(&mut training, &mut world, resolve);
    assert!(events
        .iter()
        .any(|event| matches!(event, ClientEvent::World(WorldEvent::PracticePoints(2)))));
}

/// The resolve is the program's prediction (G1, G5): the character
/// applies it, and the next profile the server sends replaces it,
/// raised or not, with nothing more said.
#[test]
fn the_next_profile_overwrites_a_mac_language_prediction() {
    for kept in [21u8, 20] {
        let (mut training, mut world) = mac_speaker();
        mac_open(&mut training, &mut world);
        mac_handle(&mut training, &mut world, practice_language(5))
            .result
            .unwrap();
        let news = world.take_news();
        let Message::Event(WorldEvent::Training(TrainingUpdate::Trained { skill, value, .. })) =
            &news[0]
        else {
            panic!("expected the resolve, got {news:?}");
        };
        let player = world.player.corrected().unwrap();
        player.apply_skill(*skill, *value);
        assert_eq!(player.languages.as_ref().unwrap()[5], 21);
        let mut profile = player.clone();
        profile.languages.as_mut().unwrap()[5] = kept;
        world.player.admit(profile);
        let player = world.player.as_ref().unwrap();
        assert_eq!(player.languages.as_ref().unwrap()[5], kept);
    }
}

#[test]
fn leaving_mac_training_sends_the_four_byte_goodbye() {
    let (mut training, mut world) = mac_warrior();
    mac_open(&mut training, &mut world);
    let left = mac_handle(&mut training, &mut world, TrainingRequest::End);
    left.result.unwrap();
    assert_eq!(left.sent, [training::eqmac_end(42, 7)]);
}

#[test]
fn an_unanswered_mac_practice_keeps_its_cost_back_until_it_is_given_up() {
    let (mut training, mut world) = mac_warrior();
    mac_open(&mut training, &mut world);
    let kick = TrainingRequest::PracticeAt {
        trainer: 42,
        subject: TrainingSubject::Skill(30),
    };
    mac_handle(&mut training, &mut world, kick).result.unwrap();
    wait(&mut training, &mut world, LIMIT);
    assert_eq!((training.points, training.owed()), (Some(3), (1, 799)));
    // A late answer is the practice, and spends it once.
    let (late, _) = hear(
        &mut training,
        &mut world,
        Message::Event(WorldEvent::Skill {
            skill_id: 30,
            value: 51,
        }),
    );
    assert!(matches!(
        late,
        Message::Event(WorldEvent::Training(TrainingUpdate::Trained {
            skill: 30,
            value: 51,
            cost: 799
        }))
    ));
    assert_eq!((training.points, training.owed()), (Some(2), (0, 0)));
    mac_handle(&mut training, &mut world, kick).result.unwrap();
    never_answered(&mut training, &mut world);
    assert_eq!((training.points, training.owed()), (Some(2), (0, 0)));
}
