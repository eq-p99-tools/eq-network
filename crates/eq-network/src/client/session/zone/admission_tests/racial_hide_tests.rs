//! Actual Titanium handshake and ordinary stamped ability dispatch, without a spawn batch.
use super::*;
use eq_network_game::abilities::{Ability, AbilityAnswer, SkillCommand};

#[derive(Clone, Copy)]
enum SendAt {
    Ready,
    ReadyTwice,
    StaleReady,
    Boundary,
}

fn script(race: u32, rank: u32, kind: u8) -> Script {
    let mut script = Script::titanium(1.0);
    let profile = &mut script.incoming[0].body;
    profile[8..12].copy_from_slice(&race.to_le_bytes());
    profile[12..16].copy_from_slice(&9_u32.to_le_bytes());
    let offset = 4460 + 29 * 4;
    profile[offset..offset + 4].copy_from_slice(&rank.to_le_bytes());
    script.incoming[1].body[83] = kind;
    script.incoming[1].body[86] = 100;
    script
}

fn spawn(id: u32, name: &str, kind: u8) -> Vec<u8> {
    let mut body = Script::titanium(1.0).incoming[1].body.clone();
    body[7..71].fill(0);
    body[7..7 + name.len()].copy_from_slice(name.as_bytes());
    body[83] = kind;
    body[340..344].copy_from_slice(&id.to_le_bytes());
    body
}

fn run_hide(
    mut script: Script,
    protocol: ServerProtocol,
    at: SendAt,
) -> (Script, Vec<ClientEvent>) {
    let mut config = config();
    config.protocol = protocol;
    let identity = ClientIdentity::new("example-host", "example-user");
    let credentials = credentials();
    let stop = CancellationToken::default();
    let (sender, commands) = mpsc::channel();
    let context = context(&config, &identity, &credentials, &stop, Some(&commands));
    script.stop_when_drained = Some(stop.clone());
    let mut session = None;
    let mut requested = false;
    let mut events = Vec::new();
    let mut handler = |event| {
        if let ClientEvent::World(WorldEvent::Entered { session_id, .. }) = &event {
            session = Some(*session_id);
        }
        let reached = match at {
            SendAt::Ready | SendAt::ReadyTwice | SendAt::StaleReady => {
                matches!(&event, ClientEvent::Progress(ConnectionStage::Ready))
            }
            SendAt::Boundary => matches!(&event, ClientEvent::World(WorldEvent::Spawns(spawns))
                if spawns.iter().any(|spawn| spawn.name == "Boundary")),
        };
        if reached && !requested {
            requested = true;
            let current = session.expect("admitted before input");
            let stamp = if matches!(at, SendAt::StaleReady) {
                current.wrapping_add(1)
            } else {
                current
            };
            let count = if matches!(at, SendAt::ReadyTwice) {
                2
            } else {
                1
            };
            for _ in 0..count {
                sender.send(ClientCommand::Skill(Stamp::now(stamp).on(
                    SkillCommand::Use {
                        ability: Ability::Hide,
                        target: None,
                        in_liquid: false,
                    },
                )))?;
            }
        }
        events.push(event);
        Ok(())
    };
    assert!(matches!(
        run_script(
            &context,
            &mut script,
            &mut Events::new(&config, &mut handler)
        )
        .unwrap(),
        ZoneExit::Stopped
    ));
    assert!(requested, "the real dispatcher was exercised");
    (script, events)
}

fn assert_hide(script: &Script, events: &[ClientEvent], sent: bool) {
    assert_eq!(
        script
            .sent
            .iter()
            .filter(|&&opcode| opcode == 0x4312)
            .count(),
        usize::from(sent)
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(
                event,
                ClientEvent::World(WorldEvent::AbilityAnswer(Admitted {
                    event: AbilityAnswer::Used {
                        ability: Ability::Hide,
                        ..
                    },
                    ..
                }))
            ))
            .count(),
        usize::from(sent)
    );
    assert!(!events.iter().any(|event| matches!(
        event,
        ClientEvent::Record(record) if matches!(&record.event,
            crate::client::RecordEvent::Chat(chat) if chat.string_id == Some(346))
    )));
    if !sent {
        assert!(
            events.iter().any(|event| matches!(
                event,
                ClientEvent::World(WorldEvent::AbilityAnswer(Admitted {
                    event: AbilityAnswer::Refused { .. },
                    ..
                }))
            )),
            "the queued request must actually be dispatched and refused"
        );
    }
}

#[test]
fn racial_hide_uses_validated_own_spawn_without_a_zone_spawn_batch() {
    for protocol in [ServerProtocol::EqEmu, ServerProtocol::Project1999] {
        for (race, rank, expected) in [
            (4, 0, true),
            (6, 0, true),
            (11, 0, true),
            (1, 0, false),
            (1, 1, true),
        ] {
            let (script, events) = run_hide(script(race, rank, 0), protocol, SendAt::Ready);
            assert_hide(&script, &events, expected);
            let player = events
                .iter()
                .find_map(|event| match event {
                    ClientEvent::World(WorldEvent::Entered { player, .. }) => Some(player),
                    _ => None,
                })
                .unwrap();
            assert_eq!(player.skills.as_ref().unwrap()[29], rank);
            assert_eq!(player.titanium_profile_type, Some(0));
        }
    }
}

#[test]
fn racial_hide_rejects_nonplayer_own_spawn_without_failing_admission() {
    for kind in [1, 2, 3, 254] {
        let (script, events) = run_hide(script(11, 0, kind), ServerProtocol::EqEmu, SendAt::Ready);
        assert_hide(&script, &events, false);
        assert!(events
            .iter()
            .any(|event| matches!(event, ClientEvent::Progress(ConnectionStage::Ready))));
    }
}

#[test]
fn racial_hide_pre_admission_replacement_cannot_restore_the_original_receipt() {
    for (id, name, expected) in [
        (7, "Tester", false),
        (7, "Replacement", false),
        (8, "Other", true),
    ] {
        let mut script = script(11, 0, 0);
        script.incoming.insert(
            2,
            Application {
                opcode: 0x2e78,
                body: spawn(id, name, 0),
            },
        );
        // A later repeated own record cannot resurrect the earlier admission candidate.
        let own = Application {
            opcode: script.incoming[1].opcode,
            body: script.incoming[1].body.clone(),
        };
        script.incoming.insert(3, own);
        let (script, events) = run_hide(script, ServerProtocol::EqEmu, SendAt::Ready);
        assert_hide(&script, &events, expected);
    }
}

#[test]
fn racial_hide_post_admission_replacement_cannot_borrow_current_map_kind() {
    for (id, expected) in [(7, false), (8, true)] {
        let mut script = script(11, 0, 0);
        script.packet(0x2e78, spawn(id, "Tester", 0));
        script.packet(0x2e78, spawn(42, "Boundary", 1));
        let (script, events) = run_hide(script, ServerProtocol::EqEmu, SendAt::Boundary);
        assert_hide(&script, &events, expected);
    }
}

#[test]
fn racial_hide_uses_the_active_profile_and_base_race_independently_of_class() {
    for profile_type in [1_u32, 3, u32::MAX] {
        let mut script = script(11, 0, 0);
        script.incoming[0].body[12852..12856].copy_from_slice(&profile_type.to_le_bytes());
        let (script, events) = run_hide(script, ServerProtocol::EqEmu, SendAt::Ready);
        assert_hide(&script, &events, false);
    }
    for race in [1, 77, 98, 112] {
        let (script, events) = run_hide(script(race, 0, 0), ServerProtocol::EqEmu, SendAt::Ready);
        assert_hide(&script, &events, false);
    }
    for class in [1_u32, 4, 9, 16] {
        let mut script = script(11, 0, 0);
        script.incoming[0].body[12..16].copy_from_slice(&class.to_le_bytes());
        let (script, events) = run_hide(script, ServerProtocol::EqEmu, SendAt::Ready);
        assert_hide(&script, &events, true);
    }
}

#[test]
fn racial_hide_removal_is_retired_before_or_after_admission() {
    for before in [true, false] {
        let mut script = script(11, 0, 0);
        let removed = Application {
            opcode: 0x55bc,
            body: 7_u32.to_le_bytes().to_vec(),
        };
        let at = if before {
            script.incoming.insert(2, removed);
            SendAt::Ready
        } else {
            script.incoming.push_back(removed);
            script.packet(0x2e78, spawn(42, "Boundary", 1));
            SendAt::Boundary
        };
        let (script, events) = run_hide(script, ServerProtocol::EqEmu, at);
        assert_hide(&script, &events, false);
    }
}

#[test]
fn racial_hide_profile_invalidation_cannot_be_repaired_by_generic_records() {
    for replace in [false, true] {
        let mut script = script(11, 0, 0);
        let mut aggregate = vec![0; 389];
        aggregate[..4].copy_from_slice(&7_u32.to_le_bytes());
        script.packet(
            eq_network_game::spell_scribe::TITANIUM_PROFILE_TRANSITION_OPCODE,
            aggregate,
        );
        if replace {
            script.packet(0x2e78, spawn(7, "Tester", 0));
        }
        script.packet(0x2e78, spawn(42, "Boundary", 1));
        let (script, events) = run_hide(script, ServerProtocol::EqEmu, SendAt::Boundary);
        assert_hide(&script, &events, false);
        assert!(events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::ProfileTypeInvalidated(Admitted {
                event: 7,
                ..
            }))
        )));
    }
}

#[test]
fn racial_hide_preserves_current_stamp_recovery_and_positive_rank_policy() {
    let (sent, events) = run_hide(script(11, 0, 0), ServerProtocol::EqEmu, SendAt::StaleReady);
    assert_hide(&sent, &events, false);
    let (sent, events) = run_hide(script(11, 0, 0), ServerProtocol::EqEmu, SendAt::ReadyTwice);
    assert_hide(&sent, &events, true);
    assert!(events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::AbilityAnswer(Admitted {
            event: AbilityAnswer::Refused { .. },
            ..
        }))
    )));
    for kind in [0, 1, 2, 3, 254] {
        let (script, events) = run_hide(script(11, 1, kind), ServerProtocol::EqEmu, SendAt::Ready);
        assert_hide(&script, &events, true);
    }
}
