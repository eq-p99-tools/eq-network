//! Ordinary socials through the assembled Project 1999 zone policy.
use super::super::feature::testing;
use super::*;
use crate::client::RecordEvent;
use eq_network_game::listing::ListingAnswer;
use eq_network_game::socials::SocialCommand;
use eq_network_game::targets::TargetCommand;
use eq_network_game::{
    corpses::CorpseCommand,
    listing::{Anonymity, ListingChange},
    socials::{self, ASSIST_OPCODE, EMOTE_OPCODE, ROLL_OPCODE},
    world::SpawnKind,
    zoning::Death,
};
use eq_network_game::{listing::ListingCommand, stamp::Stamp};
use eq_network_game::{stamp::Admitted, targets::TargetAnswer};

struct Visit {
    features: Features,
    world: World,
}

impl Visit {
    fn new() -> Self {
        Self::new_on(crate::client::ServerProtocol::Project1999)
    }

    fn new_on(protocol: crate::client::ServerProtocol) -> Self {
        let mut world = World::new(5);
        *world.own_spawn = Some(7);
        world.player.admit(testing::player(7));
        *world.admitted.write(&super::OWNER) = Some(Instant::now());
        world.spawns.insert(testing::spawn(8, SpawnKind::Player));
        world.spawns.insert(testing::spawn(9, SpawnKind::Npc));
        let server = servers::server_type(protocol);
        let features = Features::new(server, "Tester", eq_network_game::food::AutoEat::default());
        Self { features, world }
    }

    fn command(&mut self, command: ClientCommand) -> testing::Outcome<Result<Option<ZoneExit>>> {
        testing::run(|out| {
            apply_commands_now(&[command], &mut self.features, &mut self.world, out, true)
        })
    }

    fn hear(&mut self, messages: Vec<Message>) -> testing::Outcome<Result<Option<ZoneExit>>> {
        testing::run(|out| hear(messages, &mut self.features, &mut self.world, out, true))
    }

    fn packet(&mut self, opcode: u16, body: &[u8]) -> testing::Outcome<Result<Option<ZoneExit>>> {
        self.packet_on(crate::client::ServerProtocol::Project1999, opcode, body)
    }

    fn packet_on(
        &mut self,
        protocol: crate::client::ServerProtocol,
        opcode: u16,
        body: &[u8],
    ) -> testing::Outcome<Result<Option<ZoneExit>>> {
        let server = servers::server_type(protocol);
        testing::run_on(server.wire(), |out| {
            out.log.begin_stage(crate::client::GapStage::Zone)?;
            let mut unheard = Unheard::new(Stage::Zone);
            let messages = read_world_received(
                server.wire(),
                opcode,
                body,
                server.item_rules(),
                &self.world,
            )
            .sift(&mut unheard, server.wire(), (opcode, body), out.log)?;
            hear_received(messages, &mut self.features, &mut self.world, out, true)
        })
    }
}

/// The ordinary Titanium target request naming the spawn.
fn target_request(spawn_id: u16) -> eq_network_game::command::EncodedCommand {
    let select = ClientCommand::Target(Stamp::now(5).on(TargetCommand::Select {
        request_id: 0,
        spawn_id: Some(spawn_id),
        expected_pet: None,
    }));
    let packet =
        eq_network_game::command::encode(eq_network_game::GameDialect::Titanium, &select, "Tester")
            .unwrap();
    assert_eq!(packet.opcode, 0x6c47);
    packet
}

#[test]
fn p99_assist_requires_a_live_request_and_does_not_send_a_combat_action() {
    let mut visit = Visit::new();
    let assist = ClientCommand::Social(Stamp::now(5).on(SocialCommand::Assist { spawn_id: 8 }));
    let answer = 9u32.to_le_bytes();
    let unsolicited = visit.packet(ASSIST_OPCODE, &answer);
    assert!(unsolicited.result.unwrap().is_none());
    assert!(unsolicited.events.is_empty());

    let request = visit.command(assist.clone());
    assert!(request.result.unwrap().is_none());
    assert_eq!(request.sent, [socials::assist(8)]);
    assert_eq!(request.unreliable, []);
    assert!(request
        .events
        .iter()
        .all(|event| !matches!(event, ClientEvent::World(WorldEvent::Assisted(_)))));
    let malformed = visit.packet(ASSIST_OPCODE, &answer[..3]);
    assert!(malformed
        .events
        .iter()
        .all(|event| !matches!(event, ClientEvent::World(WorldEvent::Assisted(_)))));
    assert_eq!(visit.command(assist.clone()).sent, []);

    let reply = visit.packet(ASSIST_OPCODE, &answer);
    assert!(reply.result.unwrap().is_none());
    // The selection goes to the server as an ordinary target request.
    assert_eq!(reply.sent, [target_request(9)]);
    assert!(matches!(
        reply.events.as_slice(),
        [ClientEvent::World(WorldEvent::TargetAnswer(Admitted { event: TargetAnswer::Changed { state, .. }, .. }))]
            if state.spawn_id == Some(9) && state.available
    ));

    assert_eq!(visit.command(assist.clone()).sent, [socials::assist(8)]);
    let _ = visit.hear(vec![Message::Event(WorldEvent::Target(Some(7)))]);
    let obsolete = visit.packet(ASSIST_OPCODE, &answer);
    assert!(obsolete.result.unwrap().is_none());
    assert!(obsolete.events.is_empty());
    assert_eq!(visit.command(assist).sent, [socials::assist(8)]);
    let no_target = visit.packet(ASSIST_OPCODE, &[0; 4]);
    assert!(no_target.events.is_empty());
    assert_eq!(**visit.world.target, Some(7));
}

#[test]
fn p99_assist_selection_is_ordered_with_newer_target_and_spawn_updates() {
    let mut visit = Visit::new();
    let assist = ClientCommand::Social(Stamp::now(5).on(SocialCommand::Assist { spawn_id: 8 }));
    assert_eq!(visit.command(assist.clone()).sent, [socials::assist(8)]);
    let mut messages = eq_network_game::message::titanium(ASSIST_OPCODE, &9u32.to_le_bytes());
    messages.push(Message::Event(WorldEvent::Despawn(9)));
    messages.push(Message::Event(WorldEvent::Spawns(vec![testing::spawn(
        9,
        SpawnKind::Npc,
    )])));
    messages.push(Message::Event(WorldEvent::Target(Some(7))));
    let received = visit.hear(messages);
    assert!(received.result.unwrap().is_none());
    assert_eq!(received.sent, [target_request(9)]);
    let selections: Vec<_> = received
        .events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::World(WorldEvent::TargetAnswer(Admitted {
                event: TargetAnswer::Changed { state, .. },
                ..
            })) => Some((state.spawn_id, state.available)),
            ClientEvent::World(WorldEvent::Assisted(_)) => {
                panic!("P99 must not hand the host a deferred assist selection")
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        selections,
        [
            (Some(9), true),
            (Some(9), false),
            (Some(9), false),
            (Some(7), true)
        ]
    );
    assert_eq!(**visit.world.target, Some(7));
}

#[test]
fn p99_dice_uses_native_bounds_and_a_received_result() {
    let mut visit = Visit::new();
    let random =
        |low, high| ClientCommand::Social(Stamp::now(5).on(SocialCommand::Random { low, high }));
    assert_eq!(visit.command(random(0, 32_001)).sent, []);
    let request = visit.command(random(32_000, 10));
    assert!(request.result.unwrap().is_none());
    assert_eq!(request.sent, [socials::random(10, 32_000)]);
    assert!(request.events.is_empty());
    let mut reply = [0; 76];
    reply[..4].copy_from_slice(&10u32.to_le_bytes());
    reply[4..8].copy_from_slice(&32_000u32.to_le_bytes());
    reply[8..12].copy_from_slice(&15u32.to_le_bytes());
    reply[12..18].copy_from_slice(b"Helper");
    assert!(
        matches!(visit.packet(ROLL_OPCODE, &reply).events.as_slice(), [
        ClientEvent::World(WorldEvent::Roll(roll))
    ] if roll.name == "Helper" && roll.low == 10 && roll.high == 32_000 && roll.result == 15)
    );
}

#[test]
fn p99_emote_sends_a_fixed_record_and_identifies_local_display() {
    let mut visit = Visit::new();
    let request = visit.command(ClientCommand::Social(Stamp::now(5).on(
        SocialCommand::Emote {
            text: " smiles 100%. ".into(),
        },
    )));
    assert!(request.result.unwrap().is_none());
    assert_eq!(request.sent.len(), 1);
    let packet = &request.sent[0];
    assert_eq!(packet.opcode, EMOTE_OPCODE);
    assert_eq!(packet.body.len(), 1028);
    assert_eq!(&packet.body[..4], &[0; 4]);
    assert_eq!(&packet.body[4..22], b" smiles 100&PCT;.\0");
    assert!(matches!(request.events.as_slice(), [
        ClientEvent::Record(record)
    ] if matches!(&record.event, RecordEvent::Chat(chat)
        if chat.message_type == Some(314)
            && chat.message.as_ref().is_some_and(|message| message.text == "Tester smiles 100%."))));
    let oversized = visit.command(ClientCommand::Social(Stamp::now(5).on(
        SocialCommand::Emote {
            text: "%".repeat(102),
        },
    )));
    assert_eq!(oversized.sent, []);
}

#[test]
fn p99_listing_submits_without_replacing_received_listing() {
    use eq_network_game::listing::{titanium_anonymity, titanium_away};

    let mut visit = Visit::new();
    let away = ClientCommand::Listing(Stamp::now(5).on(ListingCommand::ToggleAway));
    let requested = visit.command(away.clone());
    assert_eq!(requested.sent, [titanium_away(7, true).unwrap()]);
    assert!(matches!(
        requested.events.as_slice(),
        [ClientEvent::World(WorldEvent::ListingAnswer(Admitted {
            session_id: 5,
            event: ListingAnswer::Requested {
                change: ListingChange::Away(true)
            }
        }))]
    ));
    assert!(!visit.world.player.as_ref().unwrap().listing.away);
    assert_eq!(visit.command(away).sent, []);
    let packet = titanium_away(7, true).unwrap();
    let confirmed = visit.packet(packet.opcode, &packet.body);
    assert!(confirmed.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::Listing {
            spawn_id: 7,
            change: ListingChange::Away(true)
        })
    )));

    let mut anonymous = Visit::new();
    assert_eq!(
        anonymous
            .command(ClientCommand::Listing(
                Stamp::now(5).on(ListingCommand::ToggleAnonymous)
            ))
            .sent,
        [titanium_anonymity(7, Anonymity::Anonymous).unwrap()]
    );
    let mut roleplay = Visit::new();
    assert_eq!(
        roleplay
            .command(ClientCommand::Listing(
                Stamp::now(5).on(ListingCommand::ToggleRoleplay)
            ))
            .sent,
        [titanium_anonymity(7, Anonymity::Roleplaying).unwrap()]
    );
}

fn appearance_body(spawn_id: u16, kind: u16, value: u32) -> Vec<u8> {
    spawn_id
        .to_le_bytes()
        .into_iter()
        .chain(kind.to_le_bytes())
        .chain(value.to_le_bytes())
        .collect()
}

#[test]
fn titanium_zero_anonymity_receipt_updates_only_the_current_own_listing() {
    use crate::client::ServerProtocol::{EqEmu, Project1999};
    use eq_network_game::listing::APPEARANCE_OPCODE;

    for protocol in [Project1999, EqEmu] {
        for (value, expected) in [
            (0, Anonymity::Open),
            (1, Anonymity::Anonymous),
            (2, Anonymity::Roleplaying),
        ] {
            let mut visit = Visit::new_on(protocol);
            visit
                .world
                .spawns
                .insert(testing::spawn(7, SpawnKind::Player));
            // Start from a different received value, including for Open.
            let initial_value = if value == 2 { 1 } else { 2 };
            let initial = visit.packet_on(
                protocol,
                APPEARANCE_OPCODE,
                &appearance_body(7, 21, initial_value),
            );
            initial.result.unwrap();
            let received =
                visit.packet_on(protocol, APPEARANCE_OPCODE, &appearance_body(0, 21, value));
            assert!(received.result.unwrap().is_none());
            assert_eq!(received.sent, []);
            assert_eq!(received.unreliable, []);
            assert!(matches!(received.events.as_slice(), [
                ClientEvent::World(WorldEvent::Listing {
                    spawn_id: 7,
                    change: ListingChange::Anonymity(actual),
                })
            ] if *actual == expected));
            assert_eq!(
                visit.world.player.as_ref().unwrap().listing.anonymity,
                expected
            );
            assert_eq!(
                visit.world.spawns.get(7).unwrap().listing.anonymity,
                expected
            );
            assert_eq!(
                visit.world.spawns.get(8).unwrap().listing.anonymity,
                Anonymity::Open
            );
        }
    }
}

#[test]
fn titanium_nonzero_anonymity_receipts_keep_their_named_actor() {
    use eq_network_game::listing::APPEARANCE_OPCODE;

    let mut visit = Visit::new();
    for spawn_id in [8, 42, 7] {
        let received = visit.packet(APPEARANCE_OPCODE, &appearance_body(spawn_id, 21, 1));
        assert!(received.result.unwrap().is_none());
        assert!(matches!(received.events.as_slice(), [
            ClientEvent::World(WorldEvent::Listing {
                spawn_id: actual,
                change: ListingChange::Anonymity(Anonymity::Anonymous),
            })
        ] if *actual == spawn_id));
        assert_eq!(
            visit.world.player.as_ref().unwrap().listing.anonymity,
            if spawn_id == 7 {
                Anonymity::Anonymous
            } else {
                Anonymity::Open
            }
        );
    }
    assert_eq!(
        visit.world.spawns.get(8).unwrap().listing.anonymity,
        Anonymity::Anonymous
    );
    assert!(visit.world.spawns.get(42).is_none());
}

#[test]
fn titanium_zero_anonymity_requires_a_complete_current_admission() {
    use eq_network_game::listing::APPEARANCE_OPCODE;

    for (ready, own, player) in [
        (false, None, None),
        (false, Some(7), Some(7)),
        (true, None, Some(7)),
        (true, Some(7), None),
        (true, Some(0), Some(7)),
        (true, Some(7), Some(8)),
    ] {
        let mut visit = Visit::new();
        visit.world = World::new(6);
        *visit.world.own_spawn = own;
        if let Some(player) = player {
            visit.world.player.admit(testing::player(player));
        }
        if ready {
            *visit.world.admitted.write(&super::OWNER) = Some(Instant::now());
        }
        let received = visit.packet(APPEARANCE_OPCODE, &appearance_body(0, 21, 2));
        assert!(received.result.unwrap().is_none());
        assert_eq!(received.sent, []);
        assert!(!received.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::Listing { .. } | WorldEvent::ListingAnswer(_))
        )));
        assert!(visit
            .world
            .player
            .as_ref()
            .is_none_or(|player| player.listing.anonymity == Anonymity::Open));
    }
}

#[test]
fn titanium_zero_anonymity_before_admission_is_not_replayed() {
    use eq_network_game::listing::APPEARANCE_OPCODE;

    let mut visit = Visit::new();
    *visit.world.admitted.write(&super::OWNER) = None;
    let received = visit.packet(APPEARANCE_OPCODE, &appearance_body(0, 21, 2));
    assert!(received.result.unwrap().is_none());
    *visit.world.admitted.write(&super::OWNER) = Some(Instant::now());
    let settled = visit.hear(Vec::new());
    assert!(settled.result.unwrap().is_none());
    assert!(
        settled.events.is_empty(),
        "A pre-admission listing must not be replayed after admission"
    );
    assert_eq!(
        visit.world.player.as_ref().unwrap().listing.anonymity,
        Anonymity::Open
    );
}

#[test]
fn titanium_zero_appearance_resolution_does_not_cover_other_kinds_or_lengths() {
    use eq_network_game::listing::APPEARANCE_OPCODE;

    let mut visit = Visit::new();
    for kind in [1, 3, 14, 18, 20, 22, 23, 24, 43, 0xffff] {
        let received = visit.packet(APPEARANCE_OPCODE, &appearance_body(0, kind, 1));
        assert!(received.result.unwrap().is_none());
        assert_eq!(received.sent, []);
        assert!(!received
            .events
            .iter()
            .any(|event| matches!(event, ClientEvent::World(_))));
    }
    for length in [0, 4, 7, 9] {
        let mut body = appearance_body(0, 21, 2);
        body.resize(length, 0);
        let received = visit.packet(APPEARANCE_OPCODE, &body);
        assert!(received.result.unwrap().is_none());
        assert!(!received
            .events
            .iter()
            .any(|event| matches!(event, ClientEvent::World(_))));
    }
    assert_eq!(
        visit.world.player.as_ref().unwrap().listing.anonymity,
        Anonymity::Open
    );
}

#[test]
fn other_generations_do_not_resolve_zero_anonymity() {
    use crate::client::ServerProtocol::{EqEmuRof2, Quarm, Takp};
    use eq_network_game::listing::APPEARANCE_OPCODE;

    for protocol in [Quarm, Takp, EqEmuRof2] {
        let mut visit = Visit::new_on(protocol);
        for opcode in [
            APPEARANCE_OPCODE,
            eq_network_game::quarm::ZONE_SPAWN_APPEARANCE,
        ] {
            let received = visit.packet_on(protocol, opcode, &appearance_body(0, 21, 2));
            assert!(received.result.unwrap().is_none());
            assert_eq!(received.sent, []);
            assert!(!received
                .events
                .iter()
                .any(|event| matches!(event, ClientEvent::World(_))));
        }
        assert_eq!(
            visit.world.player.as_ref().unwrap().listing.anonymity,
            Anonymity::Open
        );
    }
}

#[test]
fn p99_zero_anonymity_receipt_is_distinct_from_a_requested_change() {
    use eq_network_game::listing::{titanium_anonymity, APPEARANCE_OPCODE};

    let mut visit = Visit::new();
    let requested = visit.command(ClientCommand::Listing(
        Stamp::now(5).on(ListingCommand::ToggleAnonymous),
    ));
    assert_eq!(
        requested.sent,
        [titanium_anonymity(7, Anonymity::Anonymous).unwrap()]
    );
    assert_eq!(
        visit.world.player.as_ref().unwrap().listing.anonymity,
        Anonymity::Open
    );
    assert!(matches!(
        requested.events.as_slice(),
        [ClientEvent::World(WorldEvent::ListingAnswer(Admitted {
            session_id: 5,
            event: ListingAnswer::Requested {
                change: ListingChange::Anonymity(Anonymity::Anonymous)
            },
        }))]
    ));
    let received = visit.packet(APPEARANCE_OPCODE, &appearance_body(0, 21, 2));
    assert!(received.result.unwrap().is_none());
    assert!(matches!(
        received.events.as_slice(),
        [ClientEvent::World(WorldEvent::Listing {
            spawn_id: 7,
            change: ListingChange::Anonymity(Anonymity::Roleplaying)
        })]
    ));
    assert_eq!(
        visit.world.player.as_ref().unwrap().listing.anonymity,
        Anonymity::Roleplaying
    );
    // A receipt updates the listing but does not waive the send interval.
    let next = testing::run(|out| {
        out.now += super::super::listing::SETTLING;
        let stamp = Stamp {
            session_id: 5,
            created: out.now,
        };
        let toggle = ClientCommand::Listing(stamp.on(ListingCommand::ToggleRoleplay));
        apply_commands(&[toggle], &mut visit.features, &mut visit.world, out, true)
    });
    assert!(next.result.unwrap().is_none());
    assert_eq!(next.sent, [titanium_anonymity(7, Anonymity::Open).unwrap()]);
    assert_eq!(
        visit.world.player.as_ref().unwrap().listing.anonymity,
        Anonymity::Roleplaying
    );
}

#[test]
fn a_new_titanium_admission_resolves_zero_to_its_own_actor() {
    use eq_network_game::listing::APPEARANCE_OPCODE;

    let mut visit = Visit::new();
    visit.world = World::new(6);
    *visit.world.own_spawn = Some(19);
    visit.world.player.admit(testing::player(19));
    *visit.world.admitted.write(&super::OWNER) = Some(Instant::now());
    visit
        .world
        .spawns
        .insert(testing::spawn(19, SpawnKind::Player));
    visit
        .world
        .spawns
        .insert(testing::spawn(7, SpawnKind::Player));
    let received = visit.packet(APPEARANCE_OPCODE, &appearance_body(0, 21, 1));
    assert!(received.result.unwrap().is_none());
    assert!(matches!(
        received.events.as_slice(),
        [ClientEvent::World(WorldEvent::Listing {
            spawn_id: 19,
            change: ListingChange::Anonymity(Anonymity::Anonymous),
        })]
    ));
    assert_eq!(
        visit.world.player.as_ref().unwrap().listing.anonymity,
        Anonymity::Anonymous
    );
    assert_eq!(
        visit.world.spawns.get(19).unwrap().listing.anonymity,
        Anonymity::Anonymous
    );
    assert_eq!(
        visit.world.spawns.get(7).unwrap().listing.anonymity,
        Anonymity::Open
    );
}

fn assert_appearance_rejection_gap(events: &[ClientEvent], length: usize, reason: &str) {
    use crate::client::{GapKind, GapStage, ServerProtocol};

    let [ClientEvent::Gap(gap), ClientEvent::Diagnostic(diagnostic)] = events else {
        panic!("expected the existing immediate gap then diagnostic, got {events:?}");
    };
    let error = format!("{reason} (opcode=0x7c32, payload_len={length})");
    assert_eq!(gap.stage, GapStage::Zone);
    assert_eq!(gap.dialect, eq_network_game::GameDialect::Titanium);
    assert_eq!(gap.server, ServerProtocol::Project1999);
    assert_eq!(gap.zone, ""); // This fixture has not received a zone name.
    assert_eq!(gap.opcode, eq_network_game::listing::APPEARANCE_OPCODE);
    assert_eq!(gap.name, Some("OP_SpawnAppearance"));
    assert_eq!(gap.count, 1);
    assert_eq!(gap.min_length, length);
    assert_eq!(gap.max_length, length);
    assert!(
        matches!(&gap.kind, GapKind::Unreadable { part, error: actual }
        if part == "World update" && actual == &error)
    );
    assert_eq!(diagnostic, &format!("World update rejected: {error}"));
}

#[test]
fn titanium_rejected_zero_anonymity_reaches_the_existing_gap_stream() {
    use eq_network_game::listing::APPEARANCE_OPCODE;

    for ready in [false, true] {
        let mut visit = Visit::new();
        if ready {
            // Readiness alone cannot authorize a mismatched own identity.
            visit.world.player.admit(testing::player(8));
        } else {
            *visit.world.admitted.write(&super::OWNER) = None;
        }
        let received = visit.packet(APPEARANCE_OPCODE, &appearance_body(0, 21, 2));
        assert!(received.result.unwrap().is_none());
        assert_eq!(received.sent, []);
        assert_eq!(received.unreliable, []);
        assert_appearance_rejection_gap(&received.events, 8, "invalid appearance spawn ID");
        assert_eq!(
            visit.world.player.as_ref().unwrap().listing.anonymity,
            Anonymity::Open
        );
        assert_eq!(
            visit.world.spawns.get(8).unwrap().listing.anonymity,
            Anonymity::Open
        );
    }
}

#[test]
fn titanium_accepted_zero_anonymity_does_not_report_a_rejection_gap() {
    use eq_network_game::listing::APPEARANCE_OPCODE;

    let mut visit = Visit::new();
    let received = visit.packet(APPEARANCE_OPCODE, &appearance_body(0, 21, 2));
    assert!(received.result.unwrap().is_none());
    assert_eq!(received.sent, []);
    assert_eq!(received.unreliable, []);
    assert!(matches!(
        received.events.as_slice(),
        [ClientEvent::World(WorldEvent::Listing {
            spawn_id: 7,
            change: ListingChange::Anonymity(Anonymity::Roleplaying),
        })]
    ));
    assert_eq!(
        visit.world.player.as_ref().unwrap().listing.anonymity,
        Anonymity::Roleplaying
    );
    assert_eq!(
        visit.world.spawns.get(8).unwrap().listing.anonymity,
        Anonymity::Open
    );
}

#[test]
fn titanium_malformed_anonymity_keeps_its_existing_gap_reason() {
    use eq_network_game::listing::APPEARANCE_OPCODE;

    let mut visit = Visit::new();
    let mut body = appearance_body(0, 21, 2);
    assert_eq!(body.pop(), Some(0));
    let received = visit.packet(APPEARANCE_OPCODE, &body);
    assert!(received.result.unwrap().is_none());
    assert_eq!(received.sent, []);
    assert_eq!(received.unreliable, []);
    assert_appearance_rejection_gap(&received.events, 7, "invalid appearance length");
    assert_eq!(
        visit.world.player.as_ref().unwrap().listing.anonymity,
        Anonymity::Open
    );
    assert_eq!(
        visit.world.spawns.get(8).unwrap().listing.anonymity,
        Anonymity::Open
    );
}

/// The servers find a corpse by the name they gave it and ignore a request
/// with any other without a word (`Client::Handle_OP_CorpseDrag` and
/// `Client::OPGMSummon`).
#[test]
fn a_player_seen_dying_is_dragged_and_summoned_by_the_name_of_the_corpse() {
    use crate::client::ServerProtocol::{EqEmu, Project1999, Quarm, Takp};
    for protocol in [EqEmu, Project1999, Quarm, Takp] {
        let mut visit = Visit::new_on(protocol);
        let mut friend = testing::spawn(8, SpawnKind::Player);
        friend.name = "Friend".into();
        visit.world.spawns.insert(friend);
        let wire = servers::server_type(protocol).wire();
        let death = Message::Event(WorldEvent::Death(Death {
            spawn_id: 8,
            killer_id: 9,
            corpse_id: 8,
            bind_zone_id: 0,
            killing_blow: None,
            corpse_name: None,
        }));
        let heard = testing::run_on(wire, |out| {
            hear(
                vec![death],
                &mut visit.features,
                &mut visit.world,
                out,
                true,
            )
        });
        assert!(heard.result.unwrap().is_none());
        for command in [
            CorpseCommand::Drag { spawn_id: 8 },
            CorpseCommand::Summon { spawn_id: 8 },
        ] {
            let command = ClientCommand::Corpse(Stamp::now(5).on(command));
            let asked = testing::run_on(wire, |out| {
                apply_commands_now(
                    std::slice::from_ref(&command),
                    &mut visit.features,
                    &mut visit.world,
                    out,
                    true,
                )
            });
            assert!(asked.result.unwrap().is_none());
            let [packet] = asked.sent.as_slice() else {
                panic!("{protocol:?} sends one packet for {command:?}");
            };
            let name = packet.body.split(|byte| *byte == 0).next().unwrap();
            assert_eq!(
                std::str::from_utf8(name),
                Ok("Friend's corpse8"),
                "{protocol:?} {command:?}"
            );
        }
    }
}
