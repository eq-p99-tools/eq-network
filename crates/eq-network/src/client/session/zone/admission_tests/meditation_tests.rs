//! The actual command gate and two consecutive synthetic Titanium zones.
use super::*;
use crate::client::session::feature::testing;
use eq_network_game::{
    command::{Posture, PostureCommand},
    spells::SpellbookAnswer,
    world::PostureState,
};

fn meditate(stamp: Stamp, enabled: bool) -> ClientCommand {
    ClientCommand::Spellbook(stamp.on(SpellbookCommand::Meditate {
        request_id: 17,
        enabled,
    }))
}

fn change(stamp: Stamp, posture: Posture) -> ClientCommand {
    ClientCommand::Posture(stamp.on(PostureCommand::Set {
        spawn_id: 7,
        posture,
    }))
}

fn reported(events: &[ClientEvent]) -> Vec<bool> {
    events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::World(WorldEvent::SpellbookAnswer(Admitted {
                event: SpellbookAnswer::MeditationReported { enabled, .. },
                ..
            })) => Some(*enabled),
            _ => None,
        })
        .collect()
}

fn refused(events: &[ClientEvent], id: u64, requested: bool) -> bool {
    events.iter().any(|event| {
        matches!(event, ClientEvent::World(WorldEvent::SpellbookAnswer(Admitted {
        session_id, event: SpellbookAnswer::MeditationRefused { request_id: 17, enabled, reason },
    })) if *session_id == id && requested == *enabled && !reason.is_empty())
    })
}

fn features(protocol: ServerProtocol) -> Features {
    Features::new(
        servers::server_type(protocol),
        "Tester",
        eq_network_game::food::AutoEat::default(),
    )
}

fn seated() -> World {
    let mut world = World::new(1);
    *world.admitted.write(&OWNER) = Some(Instant::now());
    *world.own_spawn = Some(7);
    world.player.admit(testing::player(7));
    world.posture.observed(PostureState::Sitting);
    world
}

fn submit(
    features: &mut Features,
    world: &mut World,
    commands: &[ClientCommand],
) -> testing::Outcome<()> {
    testing::run(|out| {
        assert!(apply_commands_now(commands, features, world, out, true)
            .unwrap()
            .is_none());
    })
}

#[test]
fn only_project_1999_offers_and_takes_meditation() {
    for protocol in [
        ServerProtocol::EqEmu,
        ServerProtocol::Quarm,
        ServerProtocol::Takp,
        ServerProtocol::EqEmuRof2,
    ] {
        let mut offering = features(protocol);
        assert!(!offering.capabilities().contains(&Capability::Meditation));
        for enabled in [true, false] {
            let reply = submit(
                &mut offering,
                &mut seated(),
                &[meditate(Stamp::now(1), enabled)],
            );
            assert_eq!(reply.sent, []);
            assert!(refused(&reply.events, 1, enabled));
        }
    }
    assert!(features(ServerProtocol::Project1999)
        .capabilities()
        .contains(&Capability::Meditation));
    assert_eq!(
        meditate(Stamp::now(1), true).capability(),
        Some(Capability::Meditation)
    );
}

#[test]
fn meditation_sends_only_the_changed_bit_and_rejects_a_late_stop() {
    let mut provider = features(ServerProtocol::Project1999);
    let mut world = seated();
    let now = Stamp::now(1);
    let earlier = Stamp {
        created: now.created.checked_sub(Duration::from_millis(1)).unwrap(),
        ..now
    };
    let requests = [
        meditate(earlier, false),
        meditate(earlier, true),
        meditate(now, true),
        meditate(earlier, false),
        ClientCommand::Spellbook(earlier.on(SpellbookCommand::Close)),
    ];
    let on = submit(&mut provider, &mut world, &requests);
    assert_eq!(on.sent.len(), 1);
    assert_eq!(on.sent[0].opcode, 0x1254);
    assert_eq!(on.sent[0].body, [1]);
    assert!(on.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::SpellbookAnswer(Admitted {
            session_id: 1,
            event: SpellbookAnswer::MeditationReported {
                request_id: Some(17),
                enabled: true
            },
        }))
    )));
    assert_eq!(reported(&on.events), [true]);
    assert!(refused(&on.events, 1, false));

    let off = submit(
        &mut provider,
        &mut world,
        &[meditate(now, false), meditate(now, false)],
    );
    assert_eq!(off.sent.len(), 1);
    assert_eq!(off.sent[0].opcode, 0x1254);
    assert_eq!(off.sent[0].body, [0]);
    assert_eq!(reported(&off.events), [false]);
}

#[test]
fn meditation_requires_a_current_seated_admission() {
    let mut provider = features(ServerProtocol::Project1999);
    let mut world = seated();
    let stale = submit(&mut provider, &mut world, &[meditate(Stamp::now(2), true)]);
    assert_eq!(stale.sent, []);
    assert!(refused(&stale.events, 2, true));
    world.posture.observed(PostureState::Standing);
    for mut absent in [world, World::new(1)] {
        let answer = submit(&mut provider, &mut absent, &[meditate(Stamp::now(1), true)]);
        assert_eq!(answer.sent, []);
        assert!(refused(&answer.events, 1, true));
    }
}

#[test]
fn leaving_the_book_or_seat_ends_meditation_once() {
    for close in [true, false] {
        let mut provider = features(ServerProtocol::Project1999);
        let mut world = seated();
        let stamp = Stamp::now(1);
        let end = if close {
            ClientCommand::Spellbook(stamp.on(SpellbookCommand::Close))
        } else {
            change(stamp, Posture::Standing)
        };
        let result = testing::run(|out| {
            apply_commands_now(
                &[meditate(stamp, true), end],
                &mut provider,
                &mut world,
                out,
                true,
            )
            .unwrap();
            for _ in 0..2 {
                provider.tick(out.now, &mut world, out).unwrap();
            }
        });
        assert!(result.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::SpellbookAnswer(Admitted {
                session_id: 1,
                event: SpellbookAnswer::MeditationReported {
                    request_id: None,
                    enabled: false
                },
            }))
        )));
        assert_eq!(reported(&result.events), [true, false]);
    }
}

#[test]
fn only_own_death_stops_a_report_even_while_commands_are_held() {
    let mut provider = features(ServerProtocol::Project1999);
    let mut world = seated();
    let on = submit(&mut provider, &mut world, &[meditate(Stamp::now(1), true)]);
    assert_eq!(reported(&on.events), [true]);
    for (spawn_id, expected) in [(8, vec![]), (7, vec![false]), (7, vec![])] {
        let event = WorldEvent::Death(eq_network_game::zoning::Death {
            spawn_id,
            killer_id: 0,
            corpse_id: 9,
            bind_zone_id: 2,
            killing_blow: None,
            corpse_name: None,
        });
        let result = testing::run(|out| {
            provider
                .observe(&Message::Event(event), &mut world, out)
                .unwrap();
            provider.tick(out.now, &mut world, out).unwrap();
        });
        assert_eq!(reported(&result.events), expected);
    }
}

#[test]
fn a_new_press_after_standing_and_sitting_in_one_batch_starts_again() {
    let mut provider = features(ServerProtocol::Project1999);
    let mut world = seated();
    let stamp = Stamp::now(1);
    let commands = [
        meditate(stamp, true),
        change(stamp, Posture::Standing),
        change(stamp, Posture::Sitting),
        meditate(stamp, true),
    ];
    let result = submit(&mut provider, &mut world, &commands);
    assert_eq!(reported(&result.events), [true, false, true]);
}

fn visit(
    visiting: &CharacterSession<'_>,
    script: &mut Script,
    sender: &mpsc::Sender<ClientCommand>,
    start: bool,
) -> ZoneExit {
    let entered = std::rc::Rc::clone(&script.entered);
    let mut handler = |event| {
        if let ClientEvent::World(WorldEvent::Entered { session_id, .. }) = event {
            entered.set(true);
            if start {
                let stamp = Stamp::now(session_id);
                sender.send(change(stamp, Posture::Sitting)).unwrap();
                sender.send(meditate(stamp, true)).unwrap();
            }
        }
        Ok(())
    };
    run_script(
        visiting,
        script,
        &mut Events::new(&visiting.config, &mut handler),
    )
    .unwrap()
}

#[test]
fn only_the_next_admission_of_the_same_character_gets_one_stop() {
    let mut config = config();
    config.protocol = ServerProtocol::Project1999;
    let identity = ClientIdentity::new("example-host", "example-user");
    let credentials = credentials();
    for reconnect in [false, true] {
        let stop = CancellationToken::default();
        let (sender, queue) = mpsc::channel();
        let fresh = || context(&config, &identity, &credentials, &stop, Some(&queue));
        let mut visiting = fresh();
        let mut first = Script::titanium(1.0);
        first.transfer();
        let exit = visit(&visiting, &mut first, &sender, true);
        assert!(matches!(exit, ZoneExit::Direct(_)));
        assert_eq!(first.meditating, [(true, vec![1])]);
        visiting.on_zone_exit(&exit);
        if reconnect {
            visiting = fresh();
        }
        let mut second = Script::titanium(1.0);
        second.stop_when_drained = Some(stop.clone());
        assert!(matches!(
            visit(&visiting, &mut second, &sender, false),
            ZoneExit::Stopped
        ));
        if reconnect {
            assert_eq!(second.meditating, []);
        } else {
            assert_eq!(second.meditating, [(true, vec![0])]);
        }
    }
}
