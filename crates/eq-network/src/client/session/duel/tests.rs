use super::super::{feature::testing, ClientEvent};
use super::*;
use eq_network_game::{socials, zoning::Death};
use std::time::Instant;

const OWN: u16 = 7;

fn world() -> World {
    let mut world = World::new(5);
    *world.admitted = Some(Instant::now());
    *world.own_spawn = Some(OWN);
    for id in [12, 13] {
        world.spawns.insert(testing::spawn(id, SpawnKind::Player));
    }
    world.spawns.insert(testing::spawn(30, SpawnKind::Npc));
    world
}

fn challenge(from: u16) -> Message {
    Message::Event(WorldEvent::Duel(DuelUpdate::Challenge { from }))
}

fn duel(target: u16) -> ClientCommand {
    ClientCommand::Duel(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(DuelCommand::Challenge { target }),
    )
}

fn news(outcome: &testing::Outcome<Result<()>>) -> Vec<DuelNews> {
    outcome
        .events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::World(WorldEvent::DuelNews(news)) => Some(*news),
            _ => None,
        })
        .collect()
}

fn offer(outcome: &testing::Outcome<Result<()>>) -> Option<DuelQuestion> {
    outcome.events.iter().find_map(|event| match event {
        ClientEvent::World(WorldEvent::DuelOffer(question)) => Some(*question),
        _ => None,
    })
}

#[test]
fn a_challenge_is_a_line_and_a_question_and_sends_nothing() {
    let (mut feature, mut world) = (ProgramDuel::new(GameDialect::Titanium), world());
    let heard = testing::run(|out| feature.observe(&challenge(12), &mut world, out));
    assert_eq!(heard.sent, []);
    assert_eq!(news(&heard), [DuelNews::Challenged { by: 12 }]);
    assert_eq!(offer(&heard).map(|question| question.challenger), Some(12));
    // The same challenger again: nothing.
    let again = testing::run(|out| feature.observe(&challenge(12), &mut world, out));
    assert!(again.sent.is_empty() && again.events.is_empty());
    // One not in the zone, or the player: nothing.
    for from in [99, OWN] {
        let ignored = testing::run(|out| feature.observe(&challenge(from), &mut world, out));
        assert!(ignored.sent.is_empty() && ignored.events.is_empty());
    }
}

#[test]
fn a_second_challenger_is_turned_down_by_the_program_itself() {
    let (mut feature, mut world) = (ProgramDuel::new(GameDialect::Titanium), world());
    testing::run(|out| feature.observe(&challenge(12), &mut world, out));
    let busy = testing::run(|out| feature.observe(&challenge(13), &mut world, out));
    assert_eq!(
        (busy.sent[0].opcode, &busy.sent[0].body),
        (
            0x3ea0,
            &socials::titanium_duel_auto_decline(13, OWN, DuelAutoDecline::Considering).body
        )
    );
    assert_eq!(busy.sent[0].body, [13, 0, 0, 0, 7, 0, 0, 0, 2, 0, 0, 0]);
    assert_eq!(news(&busy), []);
}

#[test]
fn duel_accepts_the_waiting_challenge_in_two_packets() {
    let (mut feature, mut world) = (ProgramDuel::new(GameDialect::Titanium), world());
    testing::run(|out| feature.observe(&challenge(12), &mut world, out));
    let accepted = testing::run(|out| feature.handle(&duel(12), &mut world, out));
    assert_eq!(
        accepted
            .sent
            .iter()
            .map(|packet| (packet.opcode, packet.body.clone()))
            .collect::<Vec<_>>(),
        [
            (0x28e1, vec![12, 0, 0, 0, 7, 0, 0, 0]),
            (0x1b09, vec![12, 0, 0, 0, 7, 0, 0, 0]),
        ]
    );
    assert_eq!(news(&accepted), [DuelNews::Accepting { challenger: 12 }]);
    assert!(feature.active);
    // During the duel, a third player's challenge is turned down as
    // dueling, and /duel says the duel is on.
    let busy = testing::run(|out| feature.observe(&challenge(13), &mut world, out));
    assert_eq!(busy.sent[0].body[8], 1);
    let on = testing::run(|out| feature.handle(&duel(12), &mut world, out));
    assert_eq!(on.sent, []);
    assert_eq!(news(&on), [DuelNews::AlreadyDueling { at_opponent: true }]);
    let elsewhere = testing::run(|out| feature.handle(&duel(13), &mut world, out));
    assert_eq!(
        news(&elsewhere),
        [DuelNews::AlreadyDueling { at_opponent: false }]
    );
}

#[test]
fn duel_challenges_and_the_answer_in_kind_begins_it_with_nothing_sent() {
    let (mut feature, mut world) = (ProgramDuel::new(GameDialect::Titanium), world());
    let sent = testing::run(|out| feature.handle(&duel(12), &mut world, out));
    assert_eq!(
        (sent.sent.len(), sent.sent[0].opcode, &sent.sent[0].body),
        (1, 0x28e1, &vec![12, 0, 0, 0, 7, 0, 0, 0])
    );
    assert_eq!(news(&sent), [DuelNews::Challenging { target: 12 }]);
    // A second /duel replaces the first, with no test.
    testing::run(|out| feature.handle(&duel(13), &mut world, out));
    assert_eq!(feature.outgoing, Some(13));
    // Another challenger while ours is out is turned down.
    let other = testing::run(|out| feature.observe(&challenge(12), &mut world, out));
    assert_eq!(other.sent[0].body[8], 2);
    let begun = testing::run(|out| feature.observe(&challenge(13), &mut world, out));
    assert_eq!(begun.sent, []);
    assert_eq!(news(&begun), [DuelNews::Begun { with: 13 }]);
    assert!(offer(&begun).is_none() && feature.active);
}

#[test]
fn duel_refuses_in_the_programs_words_and_sends_nothing() {
    let (mut feature, mut world) = (ProgramDuel::new(GameDialect::Titanium), world());
    for (target, said) in [
        (0, DuelNews::NoPlayerTarget),
        (30, DuelNews::NoPlayerTarget),
        (99, DuelNews::NoPlayerTarget),
        (OWN, DuelNews::NotYourself),
    ] {
        let refused = testing::run(|out| feature.handle(&duel(target), &mut world, out));
        assert_eq!(refused.sent, []);
        assert_eq!(news(&refused), [said], "{target}");
    }
    testing::run(|out| feature.observe(&challenge(12), &mut world, out));
    let waiting = testing::run(|out| feature.handle(&duel(13), &mut world, out));
    assert_eq!(waiting.sent, []);
    assert_eq!(news(&waiting), [DuelNews::ConsideringAnother]);
}

#[test]
fn the_hosts_yes_sends_what_duel_does_and_its_no_sends_nothing() {
    let (mut feature, mut world) = (ProgramDuel::new(GameDialect::Titanium), world());
    let question = offer(&testing::run(|out| {
        feature.observe(&challenge(12), &mut world, out)
    }))
    .unwrap();
    let answer = |accept| {
        ClientCommand::Duel(Stamp::now(5).on(DuelCommand::Answer {
            offer_id: question.id,
            accept,
        }))
    };
    let no = testing::run(|out| feature.handle(&answer(false), &mut world, out));
    assert_eq!(no.sent, []);
    assert!(feature.incoming.is_none() && feature.question.is_none());
    // Forgotten: the same challenger may challenge again, and the next
    // challenger is not turned down.
    let next = offer(&testing::run(|out| {
        feature.observe(&challenge(13), &mut world, out)
    }))
    .unwrap();
    let stale = testing::run(|out| feature.handle(&answer(true), &mut world, out));
    assert_eq!(stale.sent, []);
    let yes = ClientCommand::Duel(Stamp::now(5).on(DuelCommand::Answer {
        offer_id: next.id,
        accept: true,
    }));
    let accepted = testing::run(|out| feature.handle(&yes, &mut world, out));
    assert_eq!(
        accepted
            .sent
            .iter()
            .map(|packet| packet.opcode)
            .collect::<Vec<_>>(),
        [0x28e1, 0x1b09]
    );
    assert!(feature.active && feature.question.is_none());
}

#[test]
fn a_partners_death_ends_the_duel_and_a_challengers_changes_nothing() {
    let died = |spawn_id: u32, killer_id: u32| {
        Message::Event(WorldEvent::Death(Death {
            spawn_id,
            killer_id,
            corpse_id: 0,
            bind_zone_id: 0,
            killing_blow: None,
            corpse_name: None,
        }))
    };
    let (mut feature, mut world) = (ProgramDuel::new(GameDialect::Titanium), world());
    testing::run(|out| feature.observe(&challenge(12), &mut world, out));
    // The challenger isn't the program's side yet: their death is no
    // news (0x4a8cd5 tests [0x9238d8] alone).
    let challenger = testing::run(|out| feature.observe(&died(12, 30), &mut world, out));
    assert_eq!(challenger.sent, []);
    assert_eq!(news(&challenger), []);
    assert_eq!(feature.incoming, Some(12));
    testing::run(|out| feature.handle(&duel(12), &mut world, out));
    // Killed by the player during the duel: won, and 0x3bad goes.
    let won = testing::run(|out| feature.observe(&died(12, u32::from(OWN)), &mut world, out));
    assert_eq!(won.sent, [socials::titanium_duel_over(12, OWN)]);
    assert_eq!((won.sent[0].opcode, won.sent[0].body.len()), (0x3bad, 8));
    assert_eq!(news(&won), [DuelNews::Won { over: 12 }]);
    assert!(!feature.active && feature.incoming.is_none() && feature.outgoing.is_none());
    // A challenge never accepted ends with its target's death.
    testing::run(|out| feature.handle(&duel(13), &mut world, out));
    let ended = testing::run(|out| feature.observe(&died(13, 30), &mut world, out));
    assert_eq!(ended.sent, []);
    assert_eq!(news(&ended), [DuelNews::Ended { opponent: 13 }]);
    assert!(feature.outgoing.is_none());
    testing::run(|out| feature.observe(&challenge(12), &mut world, out));
    testing::run(|out| feature.observe(&Message::LoggedOut, &mut world, out));
    assert!(feature.incoming.is_none() && feature.question.is_none());
}

#[test]
fn a_refusal_counts_only_from_the_one_challenged_and_keeps_the_waiting_challenge() {
    let refused =
        |by, reason| Message::Event(WorldEvent::Duel(DuelUpdate::AutoDeclined { by, reason }));
    let (mut feature, mut world) = (ProgramDuel::new(GameDialect::Titanium), world());
    testing::run(|out| feature.handle(&duel(13), &mut world, out));
    // From anyone else: ignored.
    let other = testing::run(|out| {
        feature.observe(
            &refused(12, Some(DuelAutoDecline::Dueling)),
            &mut world,
            out,
        )
    });
    assert_eq!(news(&other), []);
    assert_eq!(feature.outgoing, Some(13));
    let turned = testing::run(|out| {
        feature.observe(
            &refused(13, Some(DuelAutoDecline::Considering)),
            &mut world,
            out,
        )
    });
    assert_eq!(turned.sent, []);
    assert_eq!(
        news(&turned),
        [DuelNews::TurnedDown {
            by: 13,
            reason: Some(DuelAutoDecline::Considering)
        }]
    );
    assert!(feature.outgoing.is_none() && !feature.active);
}

#[test]
fn a_partner_leaving_forfeits_the_duel_or_lapses_the_challenge() {
    let gone = |spawn| Message::Event(WorldEvent::Despawn(spawn));
    let (mut feature, mut world) = (ProgramDuel::new(GameDialect::Titanium), world());
    testing::run(|out| feature.handle(&duel(13), &mut world, out));
    // Someone else leaving changes nothing.
    assert_eq!(
        news(&testing::run(|out| feature.observe(
            &gone(12),
            &mut world,
            out
        ))),
        []
    );
    let lapsed = testing::run(|out| feature.observe(&gone(13), &mut world, out));
    assert_eq!(lapsed.sent, []);
    assert_eq!(news(&lapsed), [DuelNews::Lapsed { target: 13 }]);
    assert!(feature.outgoing.is_none());
    // During the duel the player wins, and 0x3bad goes.
    testing::run(|out| feature.observe(&challenge(12), &mut world, out));
    testing::run(|out| feature.handle(&duel(12), &mut world, out));
    let forfeited = testing::run(|out| feature.observe(&gone(12), &mut world, out));
    assert_eq!(forfeited.sent, [socials::titanium_duel_over(12, OWN)]);
    assert_eq!(news(&forfeited), [DuelNews::Forfeited { opponent: 12 }]);
    assert!(!feature.active && feature.incoming.is_none() && feature.outgoing.is_none());
}

#[test]
fn a_departed_challenger_releases_the_question_without_sending_a_refusal() {
    for next in [12, 13] {
        let (mut feature, mut world) = (ProgramDuel::new(GameDialect::Titanium), world());
        let first = testing::run(|out| feature.observe(&challenge(12), &mut world, out));
        let question = offer(&first).unwrap();
        let gone = |id| Message::Event(WorldEvent::Despawn(id));
        let other = testing::run(|out| feature.observe(&gone(13), &mut world, out));
        other.result.unwrap();
        assert!(other.events.is_empty() && other.sent.is_empty());
        let left = testing::run(|out| feature.observe(&gone(12), &mut world, out));
        left.result.unwrap();
        assert_eq!(left.sent, []);
        assert!(matches!(left.events.as_slice(), [ClientEvent::World(
            WorldEvent::ConsentClosed { id, closure: ConsentClosure::Interrupted }
        )] if *id == question.id));
        let repeat = testing::run(|out| feature.observe(&gone(12), &mut world, out));
        assert!(repeat.events.is_empty() && repeat.sent.is_empty());

        // Exercise a different player and a fresh challenge reusing the old ID.
        let later = testing::run(|out| feature.observe(&challenge(next), &mut world, out));
        assert_eq!(later.sent, []);
        assert_eq!(news(&later), [DuelNews::Challenged { by: next }]);
        let fresh = offer(&later).unwrap();
        assert_eq!(fresh.challenger, next);
        assert_ne!(fresh.id, question.id);
        let answer = |id| {
            ClientCommand::Duel(Stamp::now(5).on(DuelCommand::Answer {
                offer_id: id,
                accept: true,
            }))
        };
        let stale = testing::run(|out| feature.handle(&answer(question.id), &mut world, out));
        assert_eq!(stale.sent, []);
        let accepted = testing::run(|out| feature.handle(&answer(fresh.id), &mut world, out));
        assert_eq!(accepted.sent.len(), 2);
        assert_eq!(news(&accepted), [DuelNews::Accepting { challenger: next }]);
    }
}

#[test]
fn the_card_never_names_a_challenger_gone_from_the_zone() {
    let (mut feature, mut world) = (ProgramDuel::new(GameDialect::Titanium), world());
    let question = offer(&testing::run(|out| {
        feature.observe(&challenge(12), &mut world, out)
    }))
    .unwrap();
    // The host can still answer an old question after its closure.
    testing::run(|out| feature.observe(&Message::Event(WorldEvent::Despawn(12)), &mut world, out));
    let mut gone = World::new(5);
    gone.admitted = world.admitted;
    *gone.own_spawn = Some(OWN);
    let yes = ClientCommand::Duel(Stamp::now(5).on(DuelCommand::Answer {
        offer_id: question.id,
        accept: true,
    }));
    let refused = testing::run(|out| feature.handle(&yes, &mut gone, out));
    assert_eq!(refused.sent, []);
}

/// The `EQMac` program's duel (TAKP program reads 11g and 11h), on the
/// Mac wire.
mod eqmac {
    use super::super::super::wire::EqMac;
    use super::*;

    fn world() -> World {
        let mut world = super::world();
        world.spawns.insert(testing::spawn(OWN, SpawnKind::Player));
        world
            .spawns
            .insert(testing::spawn(40, SpawnKind::PlayerCorpse));
        world
            .spawns
            .insert(testing::spawn(41, SpawnKind::NpcCorpse));
        world
    }

    fn wire(outcome: &testing::Outcome<Result<()>>) -> Vec<(u16, Vec<u8>)> {
        outcome
            .sent
            .iter()
            .map(|packet| (packet.opcode, packet.body.clone()))
            .collect()
    }

    fn decline() -> ClientCommand {
        ClientCommand::Duel(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(DuelCommand::Decline),
        )
    }

    fn refused(from: u16, reason: socials::DuelRefusal) -> Message {
        Message::Event(WorldEvent::Duel(DuelUpdate::Refused { from, reason }))
    }

    fn died(spawn_id: u32, killer_id: u32) -> Message {
        Message::Event(WorldEvent::Death(Death {
            spawn_id,
            killer_id,
            corpse_id: 0,
            bind_zone_id: 0,
            killing_blow: None,
            corpse_name: None,
        }))
    }

    #[test]
    fn it_offers_decline_as_well() {
        assert_eq!(
            ProgramDuel::new(GameDialect::EqMac).capabilities(),
            [
                crate::world::Capability::Dueling,
                crate::world::Capability::DecliningDuels
            ]
        );
        assert_eq!(
            ProgramDuel::new(GameDialect::Titanium).capabilities(),
            [crate::world::Capability::Dueling]
        );
    }

    #[test]
    fn duel_takes_any_spawn_but_a_corpse_and_tests_for_none_first() {
        let mut world = world();
        for (target, said) in [
            (0, DuelNews::NoPlayerTarget),
            (99, DuelNews::NoPlayerTarget),
            (40, DuelNews::NoPlayerTarget),
            (41, DuelNews::NoPlayerTarget),
            (OWN, DuelNews::NotYourself),
        ] {
            let mut feature = ProgramDuel::new(GameDialect::EqMac);
            let refused =
                testing::run_on(&EqMac, |out| feature.handle(&duel(target), &mut world, out));
            assert_eq!(refused.sent, [], "{target}");
            assert_eq!(news(&refused), [said], "{target}");
        }
        // An NPC is challenged, as the program does: 0x40cf {it, you}.
        let mut feature = ProgramDuel::new(GameDialect::EqMac);
        let npc = testing::run_on(&EqMac, |out| feature.handle(&duel(30), &mut world, out));
        assert_eq!(wire(&npc), [(0xcf40, vec![30, 0, 7, 0])]);
        assert_eq!(news(&npc), [DuelNews::Challenging { target: 30 }]);
    }

    #[test]
    fn the_accept_is_the_request_then_the_accept_byte_for_byte() {
        let (mut feature, mut world) = (ProgramDuel::new(GameDialect::EqMac), world());
        let heard = testing::run_on(&EqMac, |out| {
            feature.observe(&challenge(12), &mut world, out)
        });
        assert_eq!(heard.sent, []);
        assert_eq!(news(&heard), [DuelNews::Challenged { by: 12 }]);
        let question = offer(&heard).unwrap();
        // The host's yes sends exactly what /duel sends (N5).
        let yes = testing::run_on(&EqMac, |out| {
            feature.handle(
                &ClientCommand::Duel(Stamp::now(5).on(DuelCommand::Answer {
                    offer_id: question.id,
                    accept: true,
                })),
                &mut world,
                out,
            )
        });
        assert_eq!(
            wire(&yes),
            [(0xcf40, vec![12, 0, 7, 0]), (0x5d41, vec![12, 0, 7, 0])]
        );
        assert_eq!(news(&yes), [DuelNews::Accepting { challenger: 12 }]);
        let (mut typed, mut world) = (ProgramDuel::new(GameDialect::EqMac), self::world());
        testing::run_on(&EqMac, |out| typed.observe(&challenge(12), &mut world, out));
        let by_duel = testing::run_on(&EqMac, |out| typed.handle(&duel(12), &mut world, out));
        assert_eq!(wire(&by_duel), wire(&yes));
    }

    #[test]
    fn the_programs_own_refusals_are_six_bytes_with_the_reason() {
        let (mut feature, mut world) = (ProgramDuel::new(GameDialect::EqMac), world());
        testing::run_on(&EqMac, |out| {
            feature.observe(&challenge(12), &mut world, out)
        });
        // Another challenge waits: type 2.
        let busy = testing::run_on(&EqMac, |out| {
            feature.observe(&challenge(13), &mut world, out)
        });
        assert_eq!(wire(&busy), [(0xd040, vec![13, 0, 7, 0, 2, 0])]);
        assert_eq!(news(&busy), []);
        testing::run_on(&EqMac, |out| feature.handle(&duel(12), &mut world, out));
        // During the duel: the opponent again is ignored, anyone else type 1.
        let opponent = testing::run_on(&EqMac, |out| {
            feature.observe(&challenge(12), &mut world, out)
        });
        assert!(opponent.sent.is_empty() && opponent.events.is_empty());
        let dueling = testing::run_on(&EqMac, |out| {
            feature.observe(&challenge(13), &mut world, out)
        });
        assert_eq!(wire(&dueling), [(0xd040, vec![13, 0, 7, 0, 1, 0])]);
    }

    #[test]
    fn a_refusal_from_the_one_challenged_ends_it_by_its_type() {
        use socials::DuelRefusal;
        for (reason, line) in [
            (DuelRefusal::Declined, Some(DuelAutoDecline::Ignored)),
            (DuelRefusal::Dueling, Some(DuelAutoDecline::Dueling)),
            (DuelRefusal::Considering, Some(DuelAutoDecline::Considering)),
            (DuelRefusal::Other(5), None),
        ] {
            let (mut feature, mut world) = (ProgramDuel::new(GameDialect::EqMac), world());
            testing::run_on(&EqMac, |out| feature.handle(&duel(13), &mut world, out));
            let other = testing::run_on(&EqMac, |out| {
                feature.observe(&refused(12, reason), &mut world, out)
            });
            assert!(other.events.is_empty() && feature.outgoing == Some(13));
            let turned = testing::run_on(&EqMac, |out| {
                feature.observe(&refused(13, reason), &mut world, out)
            });
            assert_eq!(turned.sent, []);
            assert_eq!(
                news(&turned),
                [DuelNews::TurnedDown {
                    by: 13,
                    reason: line
                }]
            );
            assert!(feature.outgoing.is_none() && !feature.active);
        }
    }

    #[test]
    fn decline_says_and_sends_as_the_program_does() {
        let (mut feature, mut world) = (ProgramDuel::new(GameDialect::EqMac), world());
        let none = testing::run_on(&EqMac, |out| feature.handle(&decline(), &mut world, out));
        assert_eq!(none.sent, []);
        assert_eq!(news(&none), [DuelNews::NothingToDecline]);
        let heard = testing::run_on(&EqMac, |out| {
            feature.observe(&challenge(12), &mut world, out)
        });
        let question = offer(&heard).unwrap();
        let declined = testing::run_on(&EqMac, |out| feature.handle(&decline(), &mut world, out));
        assert_eq!(wire(&declined), [(0xd040, vec![12, 0, 7, 0, 0, 0])]);
        assert!(declined.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::ConsentClosed { id, .. }) if *id == question.id
        )));
        assert_eq!(news(&declined), [DuelNews::Declining { challenger: 12 }]);
        assert!(feature.incoming.is_none() && feature.question.is_none());
        // During a duel it only says so.
        testing::run_on(&EqMac, |out| {
            feature.observe(&challenge(13), &mut world, out)
        });
        testing::run_on(&EqMac, |out| feature.handle(&duel(13), &mut world, out));
        let on = testing::run_on(&EqMac, |out| feature.handle(&decline(), &mut world, out));
        assert_eq!(on.sent, []);
        assert_eq!(news(&on), [DuelNews::DecliningWhileDueling]);
        assert!(feature.active);
    }

    #[test]
    fn the_hosts_no_stays_local_as_on_titanium() {
        let (mut feature, mut world) = (ProgramDuel::new(GameDialect::EqMac), world());
        let heard = testing::run_on(&EqMac, |out| {
            feature.observe(&challenge(12), &mut world, out)
        });
        let question = offer(&heard).unwrap();
        let no = testing::run_on(&EqMac, |out| {
            feature.handle(
                &ClientCommand::Duel(Stamp::now(5).on(DuelCommand::Answer {
                    offer_id: question.id,
                    accept: false,
                })),
                &mut world,
                out,
            )
        });
        assert_eq!(no.sent, []);
        assert!(feature.incoming.is_none());
    }

    #[test]
    fn a_kill_sends_the_won_word_and_nothing_else_ends_it_but_zoning() {
        let (mut feature, mut world) = (ProgramDuel::new(GameDialect::EqMac), world());
        testing::run_on(&EqMac, |out| {
            feature.observe(&challenge(12), &mut world, out)
        });
        testing::run_on(&EqMac, |out| feature.handle(&duel(12), &mut world, out));
        // The opponent leaving the zone, or the player dying: nothing.
        let gone = testing::run_on(&EqMac, |out| {
            feature.observe(&Message::Event(WorldEvent::Despawn(12)), &mut world, out)
        });
        assert!(gone.sent.is_empty() && gone.events.is_empty());
        let own = testing::run_on(&EqMac, |out| {
            feature.observe(&died(u32::from(OWN), 12), &mut world, out)
        });
        assert!(own.sent.is_empty() && own.events.is_empty() && feature.active);
        let won = testing::run_on(&EqMac, |out| {
            feature.observe(&died(12, u32::from(OWN)), &mut world, out)
        });
        assert_eq!(wire(&won), [(0x5e41, vec![12, 0, 7, 0])]);
        assert_eq!(news(&won), [DuelNews::Won { over: 12 }]);
        assert!(!feature.active && feature.incoming.is_none() && feature.outgoing.is_none());
        // Killed by another: the line, and nothing sent.
        testing::run_on(&EqMac, |out| feature.handle(&duel(13), &mut world, out));
        testing::run_on(&EqMac, |out| {
            feature.observe(&challenge(13), &mut world, out)
        });
        let ended = testing::run_on(&EqMac, |out| {
            feature.observe(&died(13, 30), &mut world, out)
        });
        assert_eq!(ended.sent, []);
        assert_eq!(news(&ended), [DuelNews::Ended { opponent: 13 }]);
        // Zoning clears silently.
        testing::run_on(&EqMac, |out| feature.handle(&duel(12), &mut world, out));
        let zoned = testing::run_on(&EqMac, |out| {
            feature.observe(&Message::LoggedOut, &mut world, out)
        });
        assert_eq!(zoned.sent, []);
        assert_eq!(news(&zoned), []);
        assert!(feature.outgoing.is_none());
    }

    #[test]
    fn the_won_word_goes_once_per_kill() {
        let (mut feature, mut world) = (ProgramDuel::new(GameDialect::EqMac), world());
        testing::run_on(&EqMac, |out| {
            feature.observe(&challenge(12), &mut world, out)
        });
        testing::run_on(&EqMac, |out| feature.handle(&duel(12), &mut world, out));
        let won = testing::run_on(&EqMac, |out| {
            feature.observe(&died(12, u32::from(OWN)), &mut world, out)
        });
        assert_eq!(wire(&won), [(0x5e41, vec![12, 0, 7, 0])]);
        // The same death again, or a later death of the same spawn:
        // the duel is over, so nothing goes and nothing is said.
        for _ in 0..2 {
            let again = testing::run_on(&EqMac, |out| {
                feature.observe(&died(12, u32::from(OWN)), &mut world, out)
            });
            assert!(again.sent.is_empty() && again.events.is_empty());
        }
    }

    #[test]
    fn titanium_has_no_decline() {
        let (mut feature, mut world) = (ProgramDuel::new(GameDialect::Titanium), super::world());
        let refused = testing::run(|out| feature.handle(&decline(), &mut world, out));
        assert_eq!(refused.sent, []);
        assert!(!refused.events.is_empty());
    }
}
