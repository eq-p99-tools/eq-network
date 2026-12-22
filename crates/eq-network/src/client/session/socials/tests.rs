use super::super::{feature::testing, ClientEvent};
use super::*;
use eq_network_game::stamp::Stamp;
use eq_network_game::{server_rules::Server, socials::SocialAnswer, stamp::Admitted};

fn socials(server: Server) -> Socials {
    Socials::new(server.dialect(), server.rules())
}

fn surnames(server: Server) -> Surnames {
    Surnames::new(server.rules().surname_limits.value)
}

#[test]
fn titles_are_asked_for_once_and_chosen_only_from_the_latest_list() {
    use eq_network_game::names::{set_title, TitleChoice};
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    let mut feature = Titles::default();
    let refused = |outcome: &testing::Outcome<Result<()>>| {
        outcome.sent.is_empty()
            && outcome.events.iter().any(|event| {
                matches!(
                    event,
                    ClientEvent::World(WorldEvent::SocialAnswer(Admitted { session_id: 5, .. }))
                )
            })
    };
    let choose = |feature: &mut Titles, world: &mut World, title_id, suffix| {
        let command =
            ClientCommand::Name(Stamp::now(5).on(NameCommand::SetTitle { title_id, suffix }));
        testing::run(|out| feature.handle(&command, world, out))
    };
    // Nothing listed yet: only clearing goes, of either kind.
    assert!(refused(&choose(&mut feature, &mut world, 7, false)));
    for suffix in [false, true] {
        let cleared = choose(&mut feature, &mut world, 0, suffix);
        assert_eq!(cleared.sent[0].body, set_title(0, suffix));
        // The next choice, a clear too, waits out the settling.
        assert!(refused(&choose(&mut feature, &mut world, 0, suffix)));
        feature.chosen = Instant::now().checked_sub(TITLES_SETTLING);
    }

    // A list nobody asked for is withheld, names nothing, and is a gap.
    let list = || {
        Message::Event(WorldEvent::TitleList(vec![TitleChoice {
            id: 7,
            prefix: "Lord".into(),
            suffix: String::new(),
        }]))
    };
    let mut unasked = list();
    feature.explain(&mut unasked, &world, Instant::now());
    assert!(matches!(unasked, Message::Withheld));
    let told = testing::run(|out| feature.tick(Instant::now(), &mut world, out));
    assert!(told
        .events
        .iter()
        .any(|event| matches!(event, ClientEvent::Gap(_))));
    assert!(refused(&choose(&mut feature, &mut world, 7, false)));

    let ask = ClientCommand::Name(Stamp::now(5).on(NameCommand::RequestTitles));
    let asked = testing::run(|out| feature.handle(&ask, &mut world, out));
    assert_eq!(
        (asked.sent[0].opcode, asked.sent[0].body.len()),
        (eq_network_game::names::REQUEST_TITLES_OPCODE, 0)
    );
    // A second waits for the answer.
    assert!(refused(&testing::run(
        |out| feature.handle(&ask, &mut world, out)
    )));
    let mut answer = list();
    feature.explain(&mut answer, &world, Instant::now());
    assert!(matches!(answer, Message::Event(_)));
    // Answered, the next still waits out the settling.
    assert!(refused(&testing::run(
        |out| feature.handle(&ask, &mut world, out)
    )));
    let chosen = choose(&mut feature, &mut world, 7, false);
    assert_eq!(
        (chosen.sent[0].opcode, &chosen.sent[0].body),
        (
            eq_network_game::names::SET_TITLE_OPCODE,
            &set_title(7, false)
        )
    );
    feature.chosen = None;
    // Not listed, or a kind the title has no text for.
    assert!(refused(&choose(&mut feature, &mut world, 9, false)));
    assert!(refused(&choose(&mut feature, &mut world, 7, true)));

    // Settled, a fresh request goes; one whose answer never comes lapses.
    feature.answered = Instant::now().checked_sub(TITLES_SETTLING);
    assert_eq!(
        testing::run(|out| feature.handle(&ask, &mut world, out))
            .sent
            .len(),
        1
    );
    assert!(refused(&testing::run(
        |out| feature.handle(&ask, &mut world, out)
    )));
    feature.asked = Instant::now().checked_sub(TITLES_WAIT);
    assert_eq!(
        testing::run(|out| feature.handle(&ask, &mut world, out))
            .sent
            .len(),
        1
    );
    // A new admission forgets the list and the request in flight.
    testing::run(|out| feature.admitted(&mut world, out));
    assert!(feature.listed.is_none() && feature.asked.is_none() && feature.answered.is_none());
    assert!(refused(&choose(&mut feature, &mut world, 7, false)));
}

#[test]
fn a_surname_goes_to_the_server_as_given() {
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    let mut feature = surnames(Server::EqEmu);
    let mut run = |world: &mut World, surname: &str| {
        let command = ClientCommand::Name(Stamp::now(5).on(NameCommand::SetSurname {
            surname: surname.into(),
        }));
        testing::run(|out| feature.handle(&command, world, out))
    };
    let refused = |outcome: &testing::Outcome<Result<()>>| {
        outcome.sent.is_empty()
            && outcome.events.iter().any(|event| {
                matches!(
                    event,
                    ClientEvent::World(WorldEvent::SocialAnswer(Admitted { session_id: 5, .. }))
                )
            })
    };
    for word in ["", "Ex\tample", "Exämple", &"a".repeat(32)] {
        assert!(refused(&run(&mut world, word)), "{word:?}");
    }
    let asked = run(&mut world, "ex-emplum");
    let sender = eq_network_game::request::Sender {
        name: "Tester",
        spawn_id: Some(7),
    };
    assert_eq!(
        asked.sent,
        [
            eq_network_game::request::titanium(&Request::Surname("ex-emplum".into()), sender)
                .unwrap()
        ]
    );
    // A quoted word's spaces go as given, and nothing holds a second.
    let spaced = run(&mut world, "Ex ample");
    assert_eq!(
        spaced.sent,
        [
            eq_network_game::request::titanium(&Request::Surname("Ex ample".into()), sender)
                .unwrap()
        ]
    );
}

#[test]
fn a_mac_surname_is_100_bytes_and_refused_first_only_where_the_servers_say_the_client_does() {
    let wire = &super::super::wire::EqMac;
    let refused = |outcome: &testing::Outcome<Result<()>>| {
        outcome.sent.is_empty()
            && outcome.events.iter().any(|event| {
                matches!(
                    event,
                    ClientEvent::World(WorldEvent::SocialAnswer(Admitted { session_id: 5, .. }))
                )
            })
    };
    let at_level = |level| {
        let mut world = World::new(5);
        let mut player = testing::player(7);
        player.level = level;
        world.player.admit(player);
        world
    };
    let ask = |feature: &mut Surnames, world: &mut World, surname: &str| {
        let command = ClientCommand::Name(Stamp::now(5).on(NameCommand::SetSurname {
            surname: surname.into(),
        }));
        testing::run_on(wire, |out| feature.handle(&command, world, out))
    };
    // Under level 20, and over 19 characters: refused before sending.
    assert!(refused(&ask(
        &mut surnames(Server::Takp),
        &mut at_level(19),
        "Exemplum"
    )));
    assert!(refused(&ask(
        &mut surnames(Server::Takp),
        &mut at_level(20),
        &"a".repeat(20)
    )));
    // 19 characters at level 20 go, in the 100-byte record.
    let mut feature = surnames(Server::Takp);
    let outcome = ask(&mut feature, &mut at_level(20), &"a".repeat(19));
    assert_eq!(outcome.sent.len(), 1);
    assert_eq!(outcome.sent[0].opcode, 0xc441);
    assert_eq!(outcome.sent[0].body.len(), 100);
    assert_eq!(&outcome.sent[0].body[68..87], "a".repeat(19).as_bytes());
    // Titanium keeps its own bounds.
    let outcome = testing::run(|out| {
        surnames(Server::EqEmu).handle(
            &ClientCommand::Name(Stamp::now(5).on(NameCommand::SetSurname {
                surname: "a".repeat(25),
            })),
            &mut at_level(1),
            out,
        )
    });
    assert_eq!(outcome.sent.len(), 1);
}

#[test]
fn every_surname_answer_reaches_the_host_asked_or_not() {
    let world = World::new(5);
    let mut feature = surnames(Server::EqEmu);
    let mut unasked = Message::Event(WorldEvent::SurnameAnswer {
        accepted: true,
        last_name: "Exemplum".into(),
    });
    feature.explain(&mut unasked, &world, Instant::now());
    assert!(matches!(unasked, Message::Event(_)));
}

#[test]
fn an_unanswered_assist_can_be_asked_again_and_its_late_answer_selects_nothing() {
    for mut feature in [socials(Server::Project1999), socials(Server::Takp)] {
        let mut world = World::new(5);
        *world.own_spawn = Some(7);
        world
            .spawns
            .insert(testing::spawn(8, crate::world::SpawnKind::Player));
        let command =
            ClientCommand::Social(Stamp::now(5).on(SocialCommand::Assist { spawn_id: 8 }));
        let assists = |feature: &mut Socials, world: &mut World| {
            testing::run(|out| feature.handle(&command, world, out))
                .sent
                .len()
        };
        let answer = |feature: &mut Socials, world: &World| {
            let mut answer =
                Message::Event(WorldEvent::Assisted(socials::Assisted { target: Some(7) }));
            feature.explain(&mut answer, world, Instant::now());
            !matches!(answer, Message::Dropped(_))
        };
        let wait = |feature: &mut Socials, world: &mut World, seconds| {
            testing::run(|out| {
                feature.tick(Instant::now() + Duration::from_secs(seconds), world, out)
            })
            .result
            .unwrap();
        };
        // In time, it selects, and the next may go.
        assert_eq!(assists(&mut feature, &mut world), 1);
        assert_eq!(assists(&mut feature, &mut world), 0);
        assert!(answer(&mut feature, &world));
        // Late, it selects nothing, and the next may go again.
        assert_eq!(assists(&mut feature, &mut world), 1);
        wait(&mut feature, &mut world, 6);
        assert_eq!(assists(&mut feature, &mut world), 0);
        assert!(!answer(&mut feature, &world));
        // Never answered, the next goes without zoning, and has its own answer.
        assert_eq!(assists(&mut feature, &mut world), 1);
        wait(&mut feature, &mut world, 6);
        wait(&mut feature, &mut world, 9);
        wait(&mut feature, &mut world, 17);
        assert_eq!(assists(&mut feature, &mut world), 1);
        assert!(answer(&mut feature, &world));
        assert!(!answer(&mut feature, &world));
    }
}

#[test]
fn eqmac_socials_roll_assist_emote_and_yell_in_the_mac_packets() {
    use crate::world::Capability;
    let wire = &super::super::wire::EqMac;
    let mut feature = socials(Server::Takp);
    assert_eq!(
        feature.capabilities(),
        [
            Capability::Rolling,
            Capability::Emoting,
            Capability::Assisting,
            Capability::Yelling
        ]
    );
    // An emote's animation stays Titanium's.
    assert!(!feature.owns(&ClientCommand::Social(
        Stamp {
            session_id: 5,
            created: Instant::now()
        }
        .on(SocialCommand::Animate { animation: 0x4d })
    )));
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    let roll =
        |low, high| ClientCommand::Social(Stamp::now(5).on(SocialCommand::Random { low, high }));
    let run = |feature: &mut Socials, command: &ClientCommand, world: &mut World| {
        let outcome = testing::run_on(wire, |out| feature.handle(command, world, out));
        assert!(outcome.result.is_ok());
        outcome
    };
    // Ends in order, at most 32000 (ours, 6.585b).
    assert_eq!(
        run(&mut feature, &roll(6, 1), &mut world).sent,
        [socials::eqmac_random(1, 6)]
    );
    assert_eq!(run(&mut feature, &roll(0, 32_001), &mut world).sent, []);
    let assist =
        |spawn_id| ClientCommand::Social(Stamp::now(5).on(SocialCommand::Assist { spawn_id }));
    assert_eq!(
        run(&mut feature, &assist(300), &mut world).sent,
        [socials::eqmac_assist(300)]
    );
    // One at a time until the answer.
    assert_eq!(run(&mut feature, &assist(301), &mut world).sent, []);
    // The server names the player's own spawn: it passes on as named.
    let mut answer = Message::Event(WorldEvent::Assisted(socials::Assisted { target: Some(7) }));
    feature.explain(&mut answer, &world, Instant::now());
    assert!(matches!(
        answer,
        Message::Event(WorldEvent::Assisted(socials::Assisted { target: Some(7) }))
    ));
    assert_eq!(
        run(&mut feature, &assist(301), &mut world).sent,
        [socials::eqmac_assist(301)]
    );
    // Never oneself.
    let mut feature = socials(Server::Takp);
    assert_eq!(run(&mut feature, &assist(7), &mut world).sent, []);
}

#[test]
fn a_mac_emote_is_1026_bytes_and_heard_as_the_others_hear_it() {
    let wire = &super::super::wire::EqMac;
    let mut feature = socials(Server::Takp);
    let mut world = World::new(5);
    let emote = ClientCommand::Social(Stamp::now(5).on(SocialCommand::Emote {
        text: "waves.".into(),
    }));
    let outcome = testing::run_on(wire, |out| feature.handle(&emote, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(outcome.sent.len(), 1);
    let packet = &outcome.sent[0];
    assert_eq!(packet.opcode, 0x1540);
    assert_eq!(packet.body.len(), 1026);
    assert_eq!(&packet.body[..9], b"\0\0 waves.");
    assert!(packet.body[9..].iter().all(|byte| *byte == 0));
    // The player's own line, as the Mac reader reads the others'.
    assert!(outcome.events.iter().any(|event| matches!(
        event,
        ClientEvent::Record(record) if matches!(
            &record.event,
            RecordEvent::Chat(chat)
                if chat.message.as_ref().is_some_and(|line| line.text.ends_with(" waves."))
        )
    )));
    // A social emote leads with 0xffff and goes as built, unechoed.
    let social = ClientCommand::Social(Stamp::now(5).on(SocialCommand::SocialEmote {
        text: " nudges you.".into(),
    }));
    let outcome = testing::run_on(wire, |out| feature.handle(&social, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(&outcome.sent[0].body[..14], b"\xff\xff nudges you.");
    assert_eq!(outcome.sent[0].body.len(), 1026);
    // Too long, or no words: nothing goes.
    for text in ["   ".to_owned(), "a".repeat(socials::EMOTE_LONGEST)] {
        let emote = ClientCommand::Social(Stamp::now(5).on(SocialCommand::Emote { text }));
        let outcome = testing::run_on(wire, |out| feature.handle(&emote, &mut world, out));
        assert_eq!(outcome.sent, []);
    }
    // A yell is empty on its own opcode.
    let yell = ClientCommand::Social(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(SocialCommand::YellForHelp),
    );
    let outcome = testing::run_on(wire, |out| feature.handle(&yell, &mut world, out));
    assert_eq!(outcome.sent, [socials::eqmac_yell()]);
    assert_eq!(
        (outcome.sent[0].opcode, outcome.sent[0].body.len()),
        (0xda41, 0)
    );
}

#[test]
fn sheathe_and_aggressive_flip_their_bit_in_two_opcodes_and_say_nothing() {
    use eq_network_game::appearance::titanium_player_state;
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    let mut own = testing::spawn(7, eq_network_game::world::SpawnKind::Player);
    own.appearance.states = SpawnStates::WEAPON_SHEATHED;
    world.spawns.insert(own);
    let mut feature = socials(Server::EqEmu);
    let toggle = |feature: &mut Socials, world: &mut World, stance| {
        let command = ClientCommand::Social(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(SocialCommand::ToggleStance { stance }),
        );
        testing::run(|out| feature.handle(&command, world, out))
    };
    // The spawn says the weapon is sheathed: the first /sheathe draws it.
    let drawn = toggle(&mut feature, &mut world, Stance::Sheathed);
    assert_eq!(
        drawn.sent,
        [titanium_player_state(
            7,
            SpawnStates::WEAPON_SHEATHED,
            false
        )]
    );
    assert_eq!(
        (drawn.sent[0].opcode, drawn.sent[0].body.len()),
        (0x381d, 8)
    );
    assert!(drawn.events.is_empty(), "no line: {:?}", drawn.events);
    // The server doesn't echo it, so the session's own word holds.
    let sheathed = toggle(&mut feature, &mut world, Stance::Sheathed);
    assert_eq!(
        sheathed.sent,
        [titanium_player_state(7, SpawnStates::WEAPON_SHEATHED, true)]
    );
    assert_eq!(sheathed.sent[0].opcode, 0x63da);
    let aggressive = toggle(&mut feature, &mut world, Stance::Aggressive);
    assert_eq!(
        aggressive.sent,
        [titanium_player_state(
            7,
            SpawnStates::FORCED_AGGRESSIVE,
            true
        )]
    );
    // A new zone goes back to the spawn's states.
    feature.explain(&mut Message::Handoff(Vec::new()), &world, Instant::now());
    let again = toggle(&mut feature, &mut world, Stance::Aggressive);
    assert_eq!(
        again.sent,
        [titanium_player_state(
            7,
            SpawnStates::FORCED_AGGRESSIVE,
            true
        )]
    );

    // P99 offers the same manual Titanium request; the Mac forms stay unchanged.
    let command = ClientCommand::Social(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(SocialCommand::ToggleStance {
            stance: Stance::Sheathed,
        }),
    );
    assert!(socials(Server::EqEmu).owns(&command));
    assert!(socials(Server::Project1999).owns(&command));
    assert!(!socials(Server::Takp).owns(&command));
    assert!(socials(Server::EqEmu)
        .capabilities()
        .contains(&crate::world::Capability::WeaponStances));
    assert!(socials(Server::Project1999)
        .capabilities()
        .contains(&crate::world::Capability::WeaponStances));
}

#[test]
fn rewind_sends_an_empty_message_on_eqemu_and_p99_and_says_nothing() {
    let command = ClientCommand::Social(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(SocialCommand::Rewind),
    );
    assert!(!socials(Server::Takp).owns(&command));
    assert!(!socials(Server::Takp)
        .capabilities()
        .contains(&crate::world::Capability::Rewinding));
    for mut feature in [socials(Server::EqEmu), socials(Server::Project1999)] {
        assert!(feature.owns(&command));
        assert!(feature
            .capabilities()
            .contains(&crate::world::Capability::Rewinding));
        let mut world = World::new(5);
        let outcome = testing::run(|out| feature.handle(&command, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent, [socials::titanium_rewind()]);
        assert_eq!(
            (outcome.sent[0].opcode, outcome.sent[0].body.len()),
            (0x4cfa, 0)
        );
        assert!(outcome.events.is_empty(), "no line: {:?}", outcome.events);
    }
}

#[test]
fn movelog_and_webupdate_go_on_both_titanium_policies_and_say_nothing() {
    let command = |social| {
        ClientCommand::Social(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(social),
        )
    };
    let mac = socials(Server::Takp);
    assert!(!mac.owns(&command(SocialCommand::MoveLog)));
    assert!(!mac.owns(&command(SocialCommand::WebUpdate)));
    assert!(!mac
        .capabilities()
        .contains(&crate::world::Capability::ServerReports));
    for mut feature in [socials(Server::EqEmu), socials(Server::Project1999)] {
        assert!(feature
            .capabilities()
            .contains(&crate::world::Capability::ServerReports));
        for (social, sent) in [
            (SocialCommand::MoveLog, socials::titanium_move_log()),
            (
                SocialCommand::WebUpdate,
                socials::titanium_web_update("Tester"),
            ),
        ] {
            let social = command(social);
            assert!(feature.owns(&social));
            let mut world = World::new(5);
            let outcome = testing::run(|out| feature.handle(&social, &mut world, out));
            outcome.result.unwrap();
            assert_eq!(outcome.sent, [sent]);
            assert!(outcome.events.is_empty(), "no line: {:?}", outcome.events);
        }
    }
    assert_eq!(socials::titanium_move_log().opcode, 0x7510);
    assert_eq!(socials::titanium_move_log().body, Vec::<u8>::new());
    let update = socials::titanium_web_update("Tester");
    assert_eq!(
        (update.opcode, update.body.as_slice()),
        (0x2a95, &b"Tester\0"[..])
    );
}

#[test]
fn dice_emotes_and_assists_go_to_the_server() {
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    let run = |world: &mut World, command: ClientCommand| {
        testing::run(|out| socials(Server::EqEmu).handle(&command, world, out))
    };
    let rolled = run(
        &mut world,
        ClientCommand::Social(Stamp::now(5).on(SocialCommand::Random { low: 1, high: 6 })),
    );
    assert_eq!(rolled.sent, [socials::random(1, 6)]);
    let emoted = run(
        &mut world,
        ClientCommand::Social(Stamp::now(5).on(SocialCommand::Emote {
            text: " waves. ".into(),
        })),
    );
    assert_eq!(emoted.sent, [socials::emote("waves.").unwrap()]);
    // The player hears it as the others do.
    assert!(emoted
        .events
        .iter()
        .any(|event| matches!(event, ClientEvent::Record(_))));
    let refused = run(
        &mut world,
        ClientCommand::Social(Stamp::now(5).on(SocialCommand::Emote { text: "  ".into() })),
    );
    assert_eq!(refused.sent, []);
    // A social emote goes as it was built, trailing space too, and
    // nothing is echoed: the client prints its own line.
    let social = run(
        &mut world,
        ClientCommand::Social(Stamp::now(5).on(SocialCommand::SocialEmote {
            text: " nudges ".into(),
        })),
    );
    assert_eq!(social.sent, [socials::social_emote(" nudges ").unwrap()]);
    assert!(!social
        .events
        .iter()
        .any(|event| matches!(event, ClientEvent::Record(_))));
    let silent = run(
        &mut world,
        ClientCommand::Social(Stamp::now(5).on(SocialCommand::SocialEmote { text: " ".into() })),
    );
    assert_eq!(silent.sent, []);
    let assisted = run(
        &mut world,
        ClientCommand::Social(Stamp::now(5).on(SocialCommand::Assist { spawn_id: 300 })),
    );
    assert_eq!(assisted.sent, [socials::assist(300)]);
    // Not oneself.
    let own = run(
        &mut world,
        ClientCommand::Social(Stamp::now(5).on(SocialCommand::Assist { spawn_id: 7 })),
    );
    assert_eq!(own.sent, []);
    assert!(own.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::SocialAnswer(Admitted {
            event: SocialAnswer::Refused {
                string_id: Some(ASSIST_SELF),
                ..
            },
            ..
        }))
    )));
}

#[test]
fn an_emote_animation_goes_out_only_for_a_spawned_player_not_known_to_sit() {
    let animate = ClientCommand::Social(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(SocialCommand::Animate { animation: 0x4d }),
    );
    let mut feature = socials(Server::EqEmu);
    assert!(feature.owns(&animate));
    let mut world = World::new(5);
    let report = testing::run(|out| feature.handle(&animate, &mut world, out));
    report.result.unwrap();
    assert_eq!(report.sent, []);
    *world.own_spawn = Some(7);
    world.posture.observed(PostureState::Sitting);
    let report = testing::run(|out| feature.handle(&animate, &mut world, out));
    report.result.unwrap();
    assert_eq!(report.sent, []);
    world.posture.observed(PostureState::Standing);
    let report = testing::run(|out| feature.handle(&animate, &mut world, out));
    report.result.unwrap();
    assert_eq!(
        report.sent,
        [socials::titanium_emote_animation(7, 0x4d).unwrap()]
    );
}

#[test]
fn a_yell_sends_the_empty_yell_for_help_with_no_target_or_posture_test() {
    let yell = ClientCommand::Social(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(SocialCommand::YellForHelp),
    );
    for mut feature in [socials(Server::EqEmu), socials(Server::Project1999)] {
        // No target, no own spawn, sitting or not: the handler tests none.
        let mut world = World::new(5);
        let yelled = testing::run(|out| feature.handle(&yell, &mut world, out));
        assert_eq!(yelled.sent, [socials::titanium_yell()]);
        assert!(feature.owns(&yell));
        assert!(feature
            .capabilities()
            .contains(&crate::world::Capability::Yelling));
    }
    let packet = socials::titanium_yell();
    assert_eq!((packet.opcode, packet.body.len()), (0x61ef, 0));
}

#[test]
fn a_project1999_social_emote_drops_one_leading_space_and_echoes_nothing() {
    let mut feature = socials(Server::Project1999);
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    let social = |text: &str| {
        ClientCommand::Social(Stamp::now(5).on(SocialCommand::SocialEmote { text: text.into() }))
    };
    let nudged = testing::run(|out| feature.handle(&social(" nudges "), &mut world, out));
    assert_eq!(
        nudged.sent,
        [socials::project1999_emote("nudges ").unwrap()]
    );
    assert!(!nudged
        .events
        .iter()
        .any(|event| matches!(event, ClientEvent::Record(_))));
    // Past the P99 sender's 510-byte bound, under the general one.
    let long = format!(" {}", "a".repeat(600));
    let refused = testing::run(|out| feature.handle(&social(&long), &mut world, out));
    assert_eq!(refused.sent, []);
}

#[test]
fn p99_weapon_stance_sends_the_existing_titanium_state_request() {
    let mut feature = socials(Server::Project1999);
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    world
        .spawns
        .insert(testing::spawn(7, eq_network_game::world::SpawnKind::Player));
    let command = ClientCommand::Social(Stamp::now(5).on(SocialCommand::ToggleStance {
        stance: Stance::Sheathed,
    }));
    let result = testing::run(|out| feature.handle(&command, &mut world, out));
    result.result.unwrap();
    assert_eq!(
        result.sent,
        [eq_network_game::appearance::titanium_player_state(
            7,
            SpawnStates::WEAPON_SHEATHED,
            true
        )]
    );
}
