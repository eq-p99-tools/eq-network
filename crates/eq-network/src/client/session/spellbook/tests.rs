use super::super::{actions::Held, feature::testing};
use super::*;
use eq_network_game::items::ItemCommand;
use eq_network_game::targets::TargetCommand;
use eq_network_game::{inventory::InventorySlot, world::Position, zoning};

fn native_memorizing(skill: u32) -> (Spellbook, World, Instant) {
    let (mut book, mut world) = admitted(Some(73));
    let mut player = testing::player(7);
    player.class = Some(2);
    player.level = 10;
    player.skills = Some(vec![0; 32]);
    player.skills.as_mut().unwrap()[31] = skill;
    world.player.admit(player);
    let command = ClientCommand::Spellbook(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(SpellbookCommand::Memorize {
            preparation: Some(MemorizationInputs {
                spell_level: Some(10),
                bard: None,
            }),
            gem: 2,
            spell_id: 73,
        }),
    );
    let output = testing::run(|out| book.handle(&command, &mut world, out));
    output.result.unwrap();
    assert_eq!(output.sent.len(), 1, "only the sitting packet is sent");
    assert!(output.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::CastAnswer(Admitted {
            event: CastAnswer::Memorization {
                progress: Some(MemorizationProgress {
                    remaining: 92,
                    approximate: false,
                    ..
                }),
                ..
            },
            ..
        }))
    )));
    let start = book.pending.as_ref().unwrap().started;
    (book, world, start)
}

fn gauge_poll(
    book: &mut Spellbook,
    world: &mut World,
    now: Instant,
) -> testing::Outcome<Result<()>> {
    testing::run(|out| {
        book.handle(
            &ClientCommand::Spellbook(
                Stamp {
                    session_id: 5,
                    created: now,
                }
                .on(SpellbookCommand::Poll),
            ),
            world,
            out,
        )
    })
}

#[test]
fn update_driven_memorization_sends_once_at_zero_and_still_waits_for_confirmation() {
    for hz in [30_u64, 60] {
        let (mut book, mut world, start) = native_memorizing(200);
        // An elapsed worker timer cannot submit a native countdown by itself.
        let untouched =
            testing::run(|out| book.tick(start + Duration::from_secs(20), &mut world, out));
        untouched.result.unwrap();
        assert_eq!(untouched.sent, []);
        assert_eq!(
            book.pending.as_ref().unwrap().progress().unwrap().remaining,
            92
        );
        let mut sent = Vec::new();
        let mut gauges = Vec::new();
        for frame in 0..=120 {
            let now =
                start + Duration::from_secs(20) + Duration::from_nanos(frame * 1_000_000_000 / hz);
            let result = gauge_poll(&mut book, &mut world, now);
            result.result.unwrap();
            sent.extend(result.sent);
            gauges.extend(result.events.into_iter().filter_map(|event| match event {
                ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                    event:
                        CastAnswer::Memorization {
                            progress: Some(progress),
                            ..
                        },
                    ..
                })) => Some(progress.remaining),
                _ => None,
            }));
        }
        assert_eq!(gauges, [69, 46, 23, 0]);
        assert_eq!(sent, [spells::titanium_memorize(2, 73)]);
        assert!(book.pending.is_none());
        assert!(book.answers.is_active());
        let answer = Message::Event(WorldEvent::Spell(SpellUpdate::Slot {
            slot: 2,
            spell_id: 73,
            mode: 1,
        }));
        let result = testing::run(|out| book.observe(&answer, &mut world, out));
        result.result.unwrap();
        assert_eq!(statuses(&result.events), [&BookActionStatus::Confirmed]);
        assert!(!book.answers.is_active());
    }
}

#[test]
fn update_countdown_has_strict_threshold_stalls_cancel_and_ignore_idle_polls() {
    let (mut book, mut world, start) = native_memorizing(0);
    for elapsed in [
        Duration::ZERO,
        Duration::from_millis(500),
        Duration::from_secs(30),
    ] {
        let result = gauge_poll(&mut book, &mut world, start + elapsed);
        result.result.unwrap();
        assert_eq!(result.sent, []);
    }
    assert_eq!(
        book.pending.as_ref().unwrap().progress().unwrap().remaining,
        84
    );
    let close = ClientCommand::Spellbook(
        Stamp {
            session_id: 5,
            created: start + Duration::from_secs(31),
        }
        .on(SpellbookCommand::Close),
    );
    let result = testing::run(|out| book.handle(&close, &mut world, out));
    result.result.unwrap();
    assert!(book.pending.is_none());
    assert!(matches!(
        statuses(&result.events).as_slice(),
        [BookActionStatus::Cancelled(_)]
    ));
    let idle = gauge_poll(&mut book, &mut world, start + Duration::from_secs(60));
    idle.result.unwrap();
    assert_eq!(idle.sent, []);
    assert!(idle.events.is_empty());
}

#[test]
fn titanium_stand_and_cast_keep_the_active_memorize_countdown_and_reply_custody() {
    let (mut book, mut world, start) = native_memorizing(200);
    let stamp = Stamp {
        session_id: 5,
        created: start,
    };
    let first = gauge_poll(&mut book, &mut world, start);
    first.result.unwrap();
    assert_eq!(first.sent, []);
    for command in [
        ClientCommand::Posture(stamp.on(PostureCommand::Set {
            spawn_id: 7,
            posture: Posture::Standing,
        })),
        ClientCommand::Casting(stamp.on(CastCommand::Spell {
            request_id: 1,
            gem: 0,
            spell_id: 202,
            target_id: 7,
        })),
    ] {
        let event = testing::run(|out| book.notice(&command, &mut world, out));
        event.result.unwrap();
        assert_eq!(statuses(&event.events), [] as [&BookActionStatus; 0]);
    }
    for event in [
        WorldEvent::Posture {
            spawn_id: 7,
            posture: PostureState::Standing,
        },
        WorldEvent::Spell(SpellUpdate::Began {
            caster_id: 7,
            spell_id: 202,
            duration_ms: 1200,
        }),
    ] {
        let seen = testing::run(|out| book.observe(&Message::Event(event), &mut world, out));
        seen.result.unwrap();
        assert_eq!(statuses(&seen.events), [] as [&BookActionStatus; 0]);
    }
    assert_eq!(
        book.pending.as_ref().unwrap().progress().unwrap().remaining,
        69
    );

    let mut sent = Vec::new();
    for second in 1..=4 {
        let poll = gauge_poll(&mut book, &mut world, start + Duration::from_secs(second));
        poll.result.unwrap();
        sent.extend(poll.sent);
    }
    assert_eq!(sent, [spells::titanium_memorize(2, 73)]);
    assert!(book.answers.is_active());
    let close = testing::run(|out| {
        book.handle(
            &ClientCommand::Spellbook(stamp.on(SpellbookCommand::Close)),
            &mut world,
            out,
        )
    });
    close.result.unwrap();
    assert_eq!(close.sent, []);
    assert_eq!(statuses(&close.events), [] as [&BookActionStatus; 0]);
    assert!(book.answers.is_active());
    let answer = Message::Event(WorldEvent::Spell(SpellUpdate::Slot {
        slot: 2,
        spell_id: 73,
        mode: 1,
    }));
    let confirmed = testing::run(|out| book.observe(&answer, &mut world, out));
    confirmed.result.unwrap();
    assert_eq!(statuses(&confirmed.events), [&BookActionStatus::Confirmed]);
}

#[test]
fn a_stale_close_cannot_cancel_a_newer_memorization_or_another_admission() {
    let (mut book, mut world, _) = native_memorizing(200);
    let requested = book.pending.as_ref().unwrap().requested;
    for stamp in [
        Stamp {
            session_id: 5,
            created: requested.checked_sub(Duration::from_nanos(1)).unwrap(),
        },
        Stamp {
            session_id: 6,
            created: requested,
        },
    ] {
        let outcome = testing::run(|out| {
            book.handle(
                &ClientCommand::Spellbook(stamp.on(SpellbookCommand::Close)),
                &mut world,
                out,
            )
        });
        outcome.result.unwrap();
        assert_eq!(outcome.sent, []);
        assert_eq!(statuses(&outcome.events), [] as [&BookActionStatus; 0]);
        assert!(book.pending.is_some());
    }
    let close = ClientCommand::Spellbook(
        Stamp {
            session_id: 5,
            created: requested,
        }
        .on(SpellbookCommand::Close),
    );
    let outcome = testing::run(|out| book.handle(&close, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(outcome.sent, []);
    assert_eq!(statuses(&outcome.events), [&cancelled("Spellbook closed")]);
    assert!(book.pending.is_none());
}

/// A book with spell 73 in its first slot, or an empty one.
fn book(spell: Option<u32>) -> SpellBook {
    let mut profile = vec![0; 19592];
    if let Some(spell) = spell {
        profile[2312..2316].copy_from_slice(&spell.to_le_bytes());
    }
    SpellBook::titanium_profile(&profile).unwrap()
}

/// The spellbook of admitted player 7.
fn admitted(spell: Option<u32>) -> (Spellbook, World) {
    let mut spellbook = Spellbook::new(Edits::default());
    let mut world = World::new(5);
    spellbook
        .admit(
            &Message::Event(WorldEvent::SpellBook(book(spell))),
            &mut world,
            Instant::now(),
        )
        .unwrap();
    *world.own_spawn = Some(7);
    world.player.admit(testing::player(7));
    (spellbook, world)
}

fn memorize(gem: u8) -> ClientCommand {
    ClientCommand::Spellbook(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(SpellbookCommand::Memorize {
            preparation: None,
            gem,
            spell_id: 73,
        }),
    )
}

/// Player 7 sitting to memorize spell 73 into gem 2.
fn memorizing() -> (Spellbook, World) {
    let (mut spellbook, mut world) = admitted(Some(73));
    testing::run(|out| spellbook.handle(&memorize(2), &mut world, out))
        .result
        .unwrap();
    (spellbook, world)
}

/// The spellbook statuses among the host's events.
fn statuses(events: &[ClientEvent]) -> Vec<&BookActionStatus> {
    events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::World(WorldEvent::BookAction(status)) => Some(status),
            _ => None,
        })
        .collect()
}

fn cancelled(reason: &str) -> BookActionStatus {
    BookActionStatus::Cancelled(reason.into())
}

#[test]
fn deleting_and_moving_are_taken_and_offered_only_where_the_server_type_has_them() {
    use crate::world::Capability;
    let delete = ClientCommand::Spellbook(
        Stamp {
            session_id: 1,
            created: Instant::now(),
        }
        .on(SpellbookCommand::Delete {
            slot: 0,
            spell_id: 73,
        }),
    );
    let swap = ClientCommand::Spellbook(
        Stamp {
            session_id: 1,
            created: Instant::now(),
        }
        .on(SpellbookCommand::Swap {
            from: 0,
            to: 1,
            from_spell: 73,
            to_spell: None,
        }),
    );
    let unchecked = Spellbook::new(Edits::default());
    assert!(!unchecked.owns(&delete));
    assert!(!unchecked.owns(&swap));
    assert_eq!(unchecked.capabilities(), [Capability::Spellbook]);
    let deleting = Spellbook::new(Edits {
        deleting: true,
        moving: false,
    });
    assert!(deleting.owns(&delete));
    assert!(!deleting.owns(&swap));
    assert_eq!(
        deleting.capabilities(),
        [Capability::Spellbook, Capability::DeletingSpells]
    );
    let both = Spellbook::new(Edits {
        deleting: true,
        moving: true,
    });
    assert!(both.owns(&delete) && both.owns(&swap));
    assert_eq!(
        both.capabilities(),
        [
            Capability::Spellbook,
            Capability::DeletingSpells,
            Capability::MovingSpells
        ]
    );
}

#[test]
fn memorizing_sits_the_player_and_asks_once_they_have_sat_long_enough() {
    let (mut spellbook, mut world) = admitted(Some(73));
    let outcome = testing::run(|out| spellbook.handle(&memorize(2), &mut world, out));
    outcome.result.unwrap();
    assert_eq!(
        outcome.sent,
        [eq_network_game::command::titanium_posture(7, Posture::Sitting).unwrap()]
    );
    assert_eq!(statuses(&outcome.events), [&BookActionStatus::Preparing]);
    assert_eq!(
        spellbook.holds(&world, Instant::now()),
        [(Resource::Spellbook, "Wait for the current spellbook change")]
    );
    let sat = Instant::now();
    let outcome = testing::run(|out| spellbook.tick(sat, &mut world, out));
    outcome.result.unwrap();
    assert!(
        outcome.sent.is_empty(),
        "expected nothing sent, got {:?}",
        outcome.sent
    );
    let outcome = testing::run(|out| spellbook.tick(sat + SITTING, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(outcome.sent.len(), 1);
    assert_eq!(outcome.sent[0].opcode, spells::MEMORIZE_OPCODE);
    assert_eq!(
        statuses(&outcome.events),
        [&BookActionStatus::AwaitingReply]
    );
    // The server's answer releases the book; the character feature fills
    // the gem.
    let answer = Message::Event(WorldEvent::Spell(SpellUpdate::Slot {
        slot: 2,
        spell_id: 73,
        mode: 1,
    }));
    let outcome = testing::run(|out| spellbook.observe(&answer, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(statuses(&outcome.events), [&BookActionStatus::Confirmed]);
    assert!(
        spellbook.holds(&world, Instant::now()).is_empty(),
        "a hold remains: {:?}",
        spellbook.holds(&world, Instant::now())
    );
}

#[test]
fn takps_256_slot_book_memorizes_in_takps_own_packets() {
    let eqmac = &super::super::wire::EqMac;
    // TAKP's unpacked profile, spell 73 in the book's first slot.
    let mut profile = vec![0; 8460];
    profile[1846..1848].copy_from_slice(&73i16.to_le_bytes());
    let book = SpellBook::eqmac_profile(&profile).unwrap();
    assert_eq!(book.slots().len(), 256);
    let mut spellbook = Spellbook::new(Edits::default());
    let mut world = World::new(5);
    spellbook
        .admit(
            &Message::Event(WorldEvent::SpellBook(book)),
            &mut world,
            Instant::now(),
        )
        .unwrap();
    *world.own_spawn = Some(7);
    world.player.admit(testing::player(7));
    let outcome = testing::run_on(eqmac, |out| spellbook.handle(&memorize(2), &mut world, out));
    outcome.result.unwrap();
    assert_eq!(
        outcome.sent,
        [eq_network_game::quarm::posture(7, Posture::Sitting).unwrap()]
    );
    let sat = Instant::now();
    let outcome = testing::run_on(eqmac, |out| spellbook.tick(sat + SITTING, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(outcome.sent, [spells::eqmac_memorize(2, 73)]);
    // TAKP answers with the same packet, which releases the book.
    let answers =
        eq_network_game::message::eqmac(spells::EQMAC_MEMORIZE_OPCODE, &outcome.sent[0].body);
    assert_eq!(answers.len(), 1);
    let outcome = testing::run_on(eqmac, |out| spellbook.observe(&answers[0], &mut world, out));
    outcome.result.unwrap();
    assert_eq!(statuses(&outcome.events), [&BookActionStatus::Confirmed]);
    assert_eq!(
        spellbook.holds(&world, Instant::now()),
        Vec::<(Resource, &str)>::new()
    );
}

#[test]
fn a_request_the_book_cannot_take_is_refused_without_sitting() {
    let (mut spellbook, mut world) = admitted(None);
    let outcome = testing::run(|out| spellbook.handle(&memorize(2), &mut world, out));
    outcome.result.unwrap();
    assert!(
        outcome.sent.is_empty(),
        "expected nothing sent, got {:?}",
        outcome.sent
    );
    assert!(matches!(
        statuses(&outcome.events)[..],
        [BookActionStatus::Rejected(_)]
    ));
    assert!(
        spellbook.holds(&world, Instant::now()).is_empty(),
        "a hold remains: {:?}",
        spellbook.holds(&world, Instant::now())
    );
}

#[test]
fn the_player_moving_casting_or_standing_cancels_a_waiting_request_once() {
    let created = Instant::now();
    for command in [
        ClientCommand::Posture(
            Stamp {
                session_id: 5,
                created,
            }
            .on(PostureCommand::Set {
                spawn_id: 7,
                posture: Posture::Standing,
            }),
        ),
        ClientCommand::Casting(
            Stamp {
                session_id: 5,
                created,
            }
            .on(CastCommand::Spell {
                request_id: 1,
                gem: 0,
                spell_id: 202,
                target_id: 7,
            }),
        ),
    ] {
        let (mut spellbook, mut world) = memorizing();
        for expected in [
            vec![cancelled("Movement, casting or posture changed")],
            vec![],
        ] {
            let outcome = testing::run(|out| spellbook.notice(&command, &mut world, out));
            outcome.result.unwrap();
            assert_eq!(
                statuses(&outcome.events),
                expected.iter().collect::<Vec<_>>()
            );
        }
    }
    // Commands that leave the player seated change nothing.
    let (mut spellbook, mut world) = memorizing();
    let target = ClientCommand::Target(Stamp::now(5).on(TargetCommand::Select {
        request_id: 1,
        spawn_id: Some(9),
        expected_pet: None,
    }));
    // A turn among them: Titanium's turn keys only rotate a seated player
    // (0x4a2019, 0x4a2347).
    let turn = ClientCommand::Step(Stamp::now(5).on(
        eq_network_game::movement::StepCommand::Turn {
            heading: 40.,
            update: eq_network_game::movement::HeadingUpdate::Rate,
        },
    ));
    for command in [target, turn] {
        let outcome = testing::run(|out| spellbook.notice(&command, &mut world, out));
        assert!(
            statuses(&outcome.events).is_empty(),
            "expected no status, got {:?}",
            statuses(&outcome.events)
        );
    }
}

#[test]
fn the_server_disturbing_the_player_cancels_a_waiting_request() {
    let player = |event| Message::Event(event);
    let relocation = Message::ZoneOffer(zoning::ZoneOffer {
        zone_id: 2,
        instance_id: 0,
        position: Position::default(),
        reason: 0,
        to_bind: false,
        solicited: true,
    });
    for (message, reason) in [
        (
            player(WorldEvent::Posture {
                spawn_id: 7,
                posture: PostureState::Standing,
            }),
            "Server changed character posture",
        ),
        (
            player(WorldEvent::Position {
                spawn_id: 7,
                position: Position::default(),
                velocity: [0.0; 3],
                forward: 0.0,
                turn: 0.0,
            }),
            "Server corrected character position",
        ),
        (
            player(WorldEvent::Death(zoning::Death {
                spawn_id: 7,
                killer_id: 0,
                corpse_id: 8,
                bind_zone_id: 2,
                killing_blow: None,
                corpse_name: None,
            })),
            "Character died",
        ),
        (
            player(WorldEvent::Spell(SpellUpdate::Began {
                caster_id: 7,
                spell_id: 202,
                duration_ms: 0,
            })),
            "Casting started",
        ),
        (relocation, "Server relocated character"),
    ] {
        let (mut spellbook, mut world) = memorizing();
        *world.zone = (2, 0);
        let outcome = testing::run(|out| spellbook.observe(&message, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(statuses(&outcome.events), [&cancelled(reason)], "{reason}");
        assert!(
            spellbook.holds(&world, Instant::now()).is_empty(),
            "a hold remains for {reason}: {:?}",
            spellbook.holds(&world, Instant::now())
        );
    }
    // Others standing, and the player sitting, leave the request waiting.
    let (mut spellbook, mut world) = memorizing();
    for (spawn_id, posture) in [(8, PostureState::Standing), (7, PostureState::Sitting)] {
        let message = player(WorldEvent::Posture { spawn_id, posture });
        let outcome = testing::run(|out| spellbook.observe(&message, &mut world, out));
        assert!(
            statuses(&outcome.events).is_empty(),
            "expected no status for {posture:?}, got {:?}",
            statuses(&outcome.events)
        );
    }
    assert!(
        !spellbook.holds(&world, Instant::now()).is_empty(),
        "another spawn's posture must not release the hold"
    );
}

#[test]
fn dying_or_zoning_cancels_a_waiting_request_before_it_goes_out() {
    let later = Instant::now() + SITTING;
    let (mut spellbook, mut world) = memorizing();
    world.lifecycle.mark_dead();
    let outcome = testing::run(|out| spellbook.tick(later, &mut world, out));
    outcome.result.unwrap();
    assert!(
        outcome.sent.is_empty(),
        "expected nothing sent, got {:?}",
        outcome.sent
    );
    assert_eq!(statuses(&outcome.events), [&cancelled("Character died")]);

    let (mut spellbook, mut world) = memorizing();
    world
        .lifecycle
        .offer(
            zoning::ZoneOffer {
                zone_id: 3,
                instance_id: 0,
                position: Position::default(),
                reason: 0,
                to_bind: false,
                solicited: true,
            },
            Instant::now(),
        )
        .unwrap();
    let outcome = testing::run(|out| spellbook.tick(later, &mut world, out));
    outcome.result.unwrap();
    assert!(
        outcome.sent.is_empty(),
        "expected nothing sent, got {:?}",
        outcome.sent
    );
    assert_eq!(
        statuses(&outcome.events),
        [&cancelled("Zone transfer started")]
    );
}

#[test]
fn a_scribed_scroll_holds_the_inventory_until_the_server_uses_it_up() {
    let (mut spellbook, mut world) = admitted(None);
    *world.inventory = consumption::tests::scroll_on_cursor().into();
    let scribe = ClientCommand::Spellbook(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(SpellbookCommand::Scribe {
            revision: world.inventory.revision(),
            slot: 2,
            spell_id: 73,
        }),
    );
    testing::run(|out| spellbook.handle(&scribe, &mut world, out))
        .result
        .unwrap();
    let held = Held::new(spellbook.holds(&world, Instant::now()));
    let pickup = ClientCommand::Item(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(ItemCommand::PickUp { drop_id: 71 }),
    );
    assert_eq!(held.conflict(&pickup), Some("Wait for scribing to finish"));
    assert_eq!(
        held.conflict(&memorize(0)),
        Some("Wait for the current spellbook change")
    );
    let outcome = testing::run(|out| spellbook.tick(Instant::now() + SITTING, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(outcome.sent.len(), 1);
    let answer = Message::Event(WorldEvent::Spell(SpellUpdate::Slot {
        slot: 2,
        spell_id: 73,
        mode: 0,
    }));
    testing::run(|out| spellbook.observe(&answer, &mut world, out))
        .result
        .unwrap();
    // Answered, but the scroll is still on the cursor until the server
    // takes it.
    let held = Held::new(spellbook.holds(&world, Instant::now()));
    assert_eq!(held.conflict(&pickup), Some("Wait for scribing to finish"));
    let mut removal = Message::Event(WorldEvent::Inventory(InventoryUpdate::Remove(
        InventorySlot(30),
    )));
    spellbook.explain(&mut removal, &world, Instant::now());
    assert!(matches!(
        removal,
        Message::Event(WorldEvent::Inventory(InventoryUpdate::Consume {
            slot: InventorySlot(30),
            charge: false
        }))
    ));
    assert!(
        spellbook.holds(&world, Instant::now()).is_empty(),
        "a hold remains: {:?}",
        spellbook.holds(&world, Instant::now())
    );
}

#[test]
fn an_unanswered_scribe_releases_the_book_and_the_cursor_and_a_late_answer_still_counts() {
    let (mut spellbook, mut world) = admitted(Some(42));
    *world.inventory = consumption::tests::scroll_on_cursor().into();
    let scribe = ClientCommand::Spellbook(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(SpellbookCommand::Scribe {
            revision: world.inventory.revision(),
            slot: 2,
            spell_id: 73,
        }),
    );
    testing::run(|out| spellbook.handle(&scribe, &mut world, out))
        .result
        .unwrap();
    let submitted = Instant::now() + SITTING;
    let output = testing::run(|out| spellbook.tick(submitted, &mut world, out));
    output.result.unwrap();
    assert_eq!(output.sent.len(), 1);
    let timed_out = submitted + Duration::from_secs(31);
    let output = testing::run(|out| spellbook.tick(timed_out, &mut world, out));
    output.result.unwrap();
    assert_eq!(output.sent, []);
    assert_eq!(statuses(&output.events), [&BookActionStatus::Unconfirmed]);
    // Silence frees the cursor (6.462), but the same scribe waits a little
    // longer: the server may yet carry the first one out.
    assert_eq!(spellbook.holds(&world, timed_out), []);
    let again = testing::run(|out| spellbook.handle(&scribe, &mut world, out));
    again.result.unwrap();
    assert_eq!(again.sent, []);
    assert_eq!(
        statuses(&again.events),
        [&BookActionStatus::Rejected(
            "No answer from the server about that spell yet. Try again in a moment".into()
        )]
    );

    world.book_options.memorize_without_sitting = true;
    let memorize = ClientCommand::Spellbook(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(SpellbookCommand::Memorize {
            preparation: None,
            gem: 0,
            spell_id: 42,
        }),
    );
    let output = testing::run(|out| spellbook.handle(&memorize, &mut world, out));
    output.result.unwrap();
    assert_eq!(output.sent.len(), 1);
    // The scribe's late answer settles nothing outstanding, but it is
    // the server's word that the scroll is going: the cursor is held
    // again for its removal.
    let scribed = Message::Event(WorldEvent::Spell(SpellUpdate::Slot {
        slot: 2,
        spell_id: 73,
        mode: 0,
    }));
    let output = testing::run(|out| spellbook.observe(&scribed, &mut world, out));
    output.result.unwrap();
    assert!(output.events.is_empty());
    assert!(spellbook.answers.is_active());
    assert_eq!(spellbook.book.as_ref().unwrap().slots()[2], Some(73));
    let now = Instant::now();
    assert_eq!(
        spellbook.holds(&world, now),
        [
            (Resource::Inventory, "Wait for scribing to finish"),
            (Resource::Spellbook, "Wait for the current spellbook change")
        ]
    );
    // The model still holds the scroll on the cursor, so the removal is
    // the server using it up.
    let mut removal = Message::Event(WorldEvent::Inventory(InventoryUpdate::Remove(
        InventorySlot(30),
    )));
    spellbook.explain(&mut removal, &world, Instant::now());
    let Message::Event(WorldEvent::Inventory(update)) = removal else {
        panic!("not an inventory update");
    };
    assert_eq!(
        update,
        InventoryUpdate::Consume {
            slot: InventorySlot(30),
            charge: false
        }
    );
    let mut inventory = world.inventory.clone();
    inventory.apply(update);
    assert!(!inventory.items().contains_key(&InventorySlot(30)));
    assert!(!inventory.stale());
    assert_eq!(
        spellbook.holds(&world, now),
        [(Resource::Spellbook, "Wait for the current spellbook change")]
    );
}

#[test]
fn a_late_scribe_answer_after_the_player_moved_items_marks_the_inventory_stale() {
    let (mut spellbook, mut world) = admitted(None);
    *world.inventory = consumption::tests::scroll_on_cursor().into();
    let scribe = ClientCommand::Spellbook(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(SpellbookCommand::Scribe {
            revision: world.inventory.revision(),
            slot: 2,
            spell_id: 73,
        }),
    );
    testing::run(|out| spellbook.handle(&scribe, &mut world, out))
        .result
        .unwrap();
    let submitted = Instant::now() + SITTING;
    testing::run(|out| spellbook.tick(submitted, &mut world, out))
        .result
        .unwrap();
    let timed_out = submitted + Duration::from_secs(31);
    testing::run(|out| spellbook.tick(timed_out, &mut world, out))
        .result
        .unwrap();
    assert_eq!(spellbook.holds(&world, timed_out), []);
    // The player puts the scroll back in the bag meanwhile.
    let mut inventory = world.inventory.clone();
    let mut scroll = inventory.items()[&InventorySlot(30)].clone();
    scroll.slot = InventorySlot(22);
    inventory.apply(InventoryUpdate::Remove(InventorySlot(30)));
    inventory.apply(InventoryUpdate::Set(vec![scroll]));
    *world.inventory = inventory.into();
    let scribed = Message::Event(WorldEvent::Spell(SpellUpdate::Slot {
        slot: 2,
        spell_id: 73,
        mode: 0,
    }));
    testing::run(|out| spellbook.observe(&scribed, &mut world, out))
        .result
        .unwrap();
    let mut removal = Message::Event(WorldEvent::Inventory(InventoryUpdate::Remove(
        InventorySlot(30),
    )));
    spellbook.explain(&mut removal, &world, Instant::now());
    let Message::Event(WorldEvent::Inventory(update)) = removal else {
        panic!("not an inventory update");
    };
    assert_eq!(update, InventoryUpdate::Invalidated);
    let mut inventory = world.inventory.clone();
    inventory.apply(update);
    assert!(inventory.stale());
    // Its custody is spent; a later cursor removal is just a removal.
    let mut removal = Message::Event(WorldEvent::Inventory(InventoryUpdate::Remove(
        InventorySlot(30),
    )));
    spellbook.explain(&mut removal, &world, Instant::now());
    assert!(matches!(
        removal,
        Message::Event(WorldEvent::Inventory(InventoryUpdate::Remove(
            InventorySlot(30)
        )))
    ));
}

/// Player 7 with a scroll for spell 73 on the cursor and its scribe
/// into book slot 2 sent.
fn scribe_sent() -> (Spellbook, World, ClientCommand) {
    let (mut spellbook, mut world) = admitted(None);
    *world.inventory = consumption::tests::scroll_on_cursor().into();
    let scribe = ClientCommand::Spellbook(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(SpellbookCommand::Scribe {
            revision: world.inventory.revision(),
            slot: 2,
            spell_id: 73,
        }),
    );
    testing::run(|out| spellbook.handle(&scribe, &mut world, out))
        .result
        .unwrap();
    let output = testing::run(|out| spellbook.tick(Instant::now() + SITTING, &mut world, out));
    output.result.unwrap();
    assert_eq!(output.sent.len(), 1);
    (spellbook, world, scribe)
}

fn level_refusal() -> Message {
    Message::BookLevelRefused {
        arguments: vec!["5".into(), "Synthetic spell".into()],
    }
}

fn refused(arguments: &str) -> BookActionStatus {
    BookActionStatus::Rejected(format!("server line 12048 ({arguments})"))
}

#[test]
fn the_servers_level_refusal_ends_a_scribe_and_frees_the_cursor() {
    let (mut spellbook, mut world, scribe) = scribe_sent();
    assert_eq!(
        spellbook.holds(&world, Instant::now()),
        [
            (Resource::Inventory, "Wait for scribing to finish"),
            (Resource::Spellbook, "Wait for the current spellbook change")
        ]
    );
    // EQEmu's OPMemorizeSpell answers only with SPELL_LEVEL_TO_LOW.
    let mut line = vec![0; 12];
    line[4..8].copy_from_slice(&spells::LEVEL_REFUSAL.to_le_bytes());
    line[8..12].copy_from_slice(&13u32.to_le_bytes());
    line.extend_from_slice(b"255\0Synthetic song\0\0");
    let messages = eq_network_game::message::titanium(spells::TITANIUM_FORMATTED_OPCODE, &line);
    assert!(
        matches!(&messages[..], [Message::BookLevelRefused { arguments }] if arguments == &["255", "Synthetic song"])
    );
    let output = testing::run(|out| spellbook.observe(&messages[0], &mut world, out));
    output.result.unwrap();
    assert_eq!(statuses(&output.events), [&refused("255, Synthetic song")]);
    assert!(
        spellbook.holds(&world, Instant::now()).is_empty(),
        "a hold remains: {:?}",
        spellbook.holds(&world, Instant::now())
    );
    // The scroll is still the player's: a later removal is not the
    // server using it up.
    let mut removal = Message::Event(WorldEvent::Inventory(InventoryUpdate::Remove(
        InventorySlot(30),
    )));
    spellbook.explain(&mut removal, &world, Instant::now());
    assert!(matches!(
        removal,
        Message::Event(WorldEvent::Inventory(InventoryUpdate::Remove(
            InventorySlot(30)
        )))
    ));
    // A refusal answered the request, so the same scribe can go again.
    let output = testing::run(|out| spellbook.handle(&scribe, &mut world, out));
    output.result.unwrap();
    assert_eq!(statuses(&output.events), [&BookActionStatus::Preparing]);
}

#[test]
fn the_servers_level_refusal_ends_a_memorization() {
    let (mut spellbook, mut world) = memorizing();
    let output = testing::run(|out| spellbook.tick(Instant::now() + SITTING, &mut world, out));
    output.result.unwrap();
    assert_eq!(output.sent.len(), 1);
    let output = testing::run(|out| spellbook.observe(&level_refusal(), &mut world, out));
    output.result.unwrap();
    assert_eq!(statuses(&output.events), [&refused("5, Synthetic spell")]);
    assert_eq!(spellbook.holds(&world, Instant::now()), []);
    assert_eq!(spellbook.answers.open().count(), 0);
}

#[test]
fn a_level_refusal_with_nothing_outstanding_changes_nothing() {
    // Nothing sent yet: the player is still sitting.
    let (mut spellbook, mut world) = memorizing();
    let output = testing::run(|out| spellbook.observe(&level_refusal(), &mut world, out));
    output.result.unwrap();
    assert!(output.events.is_empty());
    assert_eq!(
        spellbook.holds(&world, Instant::now()),
        [(Resource::Spellbook, "Wait for the current spellbook change")]
    );
    // A confirmed scribe awaiting its cursor removal keeps custody.
    let (mut spellbook, mut world, _) = scribe_sent();
    let answer = Message::Event(WorldEvent::Spell(SpellUpdate::Slot {
        slot: 2,
        spell_id: 73,
        mode: 0,
    }));
    testing::run(|out| spellbook.observe(&answer, &mut world, out))
        .result
        .unwrap();
    let output = testing::run(|out| spellbook.observe(&level_refusal(), &mut world, out));
    output.result.unwrap();
    assert!(output.events.is_empty());
    assert_eq!(
        spellbook.holds(&world, Instant::now()),
        [
            (Resource::Inventory, "Wait for scribing to finish"),
            (Resource::Spellbook, "Wait for the current spellbook change")
        ]
    );
}

#[test]
fn book_edits_need_an_idle_admitted_book() {
    let now = Instant::now();
    let book = book(Some(42));
    for command in [
        ClientCommand::Spellbook(
            Stamp {
                session_id: 7,
                created: now,
            }
            .on(SpellbookCommand::Swap {
                from: 0,
                to: 1,
                from_spell: 42,
                to_spell: None,
            }),
        ),
        ClientCommand::Spellbook(
            Stamp {
                session_id: 7,
                created: now,
            }
            .on(SpellbookCommand::Delete {
                slot: 0,
                spell_id: 42,
            }),
        ),
    ] {
        assert!(edit_request(&command, Some(&book), false).is_ok());
        assert!(edit_request(&command, Some(&book), true).is_err());
        assert!(edit_request(&command, None, false).is_err());
    }
}

#[test]
fn fast_memorization_skips_local_delay_but_keeps_book_and_reply_authority() {
    let (mut spellbook, mut world) = admitted(Some(73));
    let option = ClientCommand::Spellbook(Stamp::now(5).on(SpellbookCommand::SetOptions {
        request_id: 1,
        memorize_without_sitting: true,
    }));
    let output = testing::run(|out| {
        spellbook.handle(&option, &mut world, out)?;
        spellbook.handle(&memorize(2), &mut world, out)
    });
    output.result.unwrap();
    assert_eq!(output.sent, [spells::titanium_memorize(2, 73)]);
    assert!(spellbook.pending.is_none());
    assert!(
        spellbook.answers.is_active(),
        "submission is not a confirmed gem change"
    );
    assert_eq!(
        statuses(&output.events),
        [
            &BookActionStatus::Preparing,
            &BookActionStatus::AwaitingReply
        ]
    );
    let (mut spellbook, mut world) = admitted(None);
    world.book_options.memorize_without_sitting = true;
    let output = testing::run(|out| spellbook.handle(&memorize(2), &mut world, out));
    output.result.unwrap();
    assert_eq!(output.sent, []);
    assert!(!spellbook.answers.is_active());
}

#[test]
fn disabling_fast_memorization_restores_preparation_and_scribing_is_unchanged() {
    let (mut spellbook, mut world) = admitted(Some(73));
    world.book_options.memorize_without_sitting = true;
    let output = testing::run(|out| {
        spellbook.handle(
            &ClientCommand::Spellbook(Stamp::now(5).on(SpellbookCommand::SetOptions {
                request_id: 1,
                memorize_without_sitting: false,
            })),
            &mut world,
            out,
        )?;
        spellbook.handle(&memorize(2), &mut world, out)
    });
    output.result.unwrap();
    assert_eq!(
        output.sent,
        [eq_network_game::command::titanium_posture(7, Posture::Sitting).unwrap()]
    );
    assert_eq!(spellbook.pending.as_ref().unwrap().delay, SITTING);
    let output = testing::run(|out| {
        spellbook.handle(
            &ClientCommand::Spellbook(Stamp::now(5).on(SpellbookCommand::SetOptions {
                request_id: 2,
                memorize_without_sitting: true,
            })),
            &mut world,
            out,
        )
    });
    output.result.unwrap();
    assert!(spellbook.pending.is_none());
    assert_eq!(output.sent, []);
    let (mut spellbook, mut world) = admitted(None);
    world.book_options.memorize_without_sitting = true;
    *world.inventory = consumption::tests::scroll_on_cursor().into();
    let scribe = ClientCommand::Spellbook(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(SpellbookCommand::Scribe {
            revision: world.inventory.revision(),
            slot: 0,
            spell_id: 73,
        }),
    );
    let output = testing::run(|out| spellbook.handle(&scribe, &mut world, out));
    output.result.unwrap();
    assert_eq!(
        output.sent,
        [eq_network_game::command::titanium_posture(7, Posture::Sitting).unwrap()]
    );
    assert_eq!(
        spellbook.pending.as_ref().unwrap().delay,
        titanium_scribe_wait()
    );
}

#[test]
fn a_titanium_scribe_goes_out_at_the_gauges_31st_draw_at_60_a_second() {
    assert_eq!(titanium_scribe_wait(), Duration::from_secs(31) / 60);
    let (mut spellbook, mut world) = admitted(None);
    *world.inventory = consumption::tests::scroll_on_cursor().into();
    let scribe = ClientCommand::Spellbook(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(SpellbookCommand::Scribe {
            revision: world.inventory.revision(),
            slot: 2,
            spell_id: 73,
        }),
    );
    testing::run(|out| spellbook.handle(&scribe, &mut world, out))
        .result
        .unwrap();
    let started = spellbook.pending.as_ref().unwrap().started;
    // The 30th draw leaves 2 on the gauge: nothing yet.
    let early = started + Duration::from_secs(30) / 60;
    let output = testing::run(|out| spellbook.tick(early, &mut world, out));
    output.result.unwrap();
    assert_eq!(output.sent, []);
    let output =
        testing::run(|out| spellbook.tick(started + titanium_scribe_wait(), &mut world, out));
    output.result.unwrap();
    assert_eq!(output.sent.len(), 1);
    // The Mac-era program's wait isn't read: it keeps this library's.
    let (mut spellbook, mut world) = admitted(None);
    *world.inventory = consumption::tests::scroll_on_cursor().into();
    testing::run_on(&super::super::wire::EqMac, |out| {
        spellbook.handle(&scribe, &mut world, out)
    })
    .result
    .unwrap();
    assert_eq!(spellbook.pending.as_ref().unwrap().delay, SITTING);
}

#[test]
fn a_timed_out_forget_does_not_own_the_next_edit_on_the_same_gem() {
    let mut character =
        super::super::character::Character::new(eq_network_game::GameDialect::Titanium);
    let (mut spellbook, mut world) = admitted(Some(73));
    world.book_options.memorize_without_sitting = true;
    let mut player = world.player.as_ref().unwrap().clone();
    player.memorized_spells[2] = Some(73);
    world.player.admit(player);
    let forget = |spell_id| {
        ClientCommand::Spellbook(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(SpellbookCommand::Forget { gem: 2, spell_id }),
        )
    };
    let output = testing::run(|out| spellbook.handle(&forget(73), &mut world, out));
    output.result.unwrap();
    assert_eq!(output.sent.len(), 1);
    assert_eq!(statuses(&output.events), [&BookActionStatus::Submitted]);

    let late = Instant::now() + Duration::from_secs(31);
    let output = testing::run(|out| spellbook.tick(late, &mut world, out));
    output.result.unwrap();
    assert_eq!(output.sent, []);
    assert_eq!(statuses(&output.events), [&BookActionStatus::Unconfirmed]);
    assert_eq!(spellbook.holds(&world, late), []);

    let refresh = |spellbook: &mut Spellbook,
                   character: &mut super::super::character::Character,
                   world: &mut World,
                   spell_id,
                   mode| {
        let update = Message::Event(WorldEvent::Spell(SpellUpdate::Slot {
            slot: 2,
            spell_id,
            mode,
        }));
        let output = testing::run(|out| {
            character.observe(&update, world, out)?;
            spellbook.observe(&update, world, out)
        });
        output.result.unwrap();
        output.events
    };
    let _ = refresh(&mut spellbook, &mut character, &mut world, 74, 1);
    assert_eq!(world.player.as_ref().unwrap().memorized_spells[2], Some(74));
    let refused = testing::run(|out| spellbook.handle(&forget(74), &mut world, out));
    refused.result.unwrap();
    assert_eq!(refused.sent, []);
    assert!(matches!(
        statuses(&refused.events)[..],
        [BookActionStatus::Rejected(_)]
    ));

    assert!(refresh(&mut spellbook, &mut character, &mut world, 73, 2).is_empty());
    assert_eq!(world.player.as_ref().unwrap().memorized_spells[2], None);
    let output = testing::run(|out| spellbook.handle(&memorize(2), &mut world, out));
    output.result.unwrap();
    assert_eq!(output.sent.len(), 1);
    assert_eq!(
        statuses(&output.events),
        [
            &BookActionStatus::Preparing,
            &BookActionStatus::AwaitingReply
        ]
    );
    for spell_id in [73, 73, 0xffff] {
        assert!(refresh(&mut spellbook, &mut character, &mut world, spell_id, 2).is_empty());
        assert_eq!(world.player.as_ref().unwrap().memorized_spells[2], None);
        assert!(spellbook.answers.is_active());
    }
    let settled = refresh(&mut spellbook, &mut character, &mut world, 73, 1);
    assert_eq!(statuses(&settled), [&BookActionStatus::Confirmed]);
    assert_eq!(spellbook.holds(&world, late), []);
    assert_eq!(world.player.as_ref().unwrap().memorized_spells[2], Some(73));
}

#[test]
fn a_live_forget_matches_the_requested_spell_or_an_empty_sentinel() {
    for confirmation in [73, 0xffff] {
        let (mut spellbook, mut world) = admitted(Some(73));
        world.player.corrected().unwrap().memorized_spells[2] = Some(73);
        let command = ClientCommand::Spellbook(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(SpellbookCommand::Forget {
                gem: 2,
                spell_id: 73,
            }),
        );
        testing::run(|out| spellbook.handle(&command, &mut world, out))
            .result
            .unwrap();
        let update = Message::Event(WorldEvent::Spell(SpellUpdate::Slot {
            slot: 2,
            spell_id: 74,
            mode: 2,
        }));
        let output = testing::run(|out| spellbook.observe(&update, &mut world, out));
        output.result.unwrap();
        assert!(output.events.is_empty());
        assert!(spellbook.answers.is_active());
        let update = Message::Event(WorldEvent::Spell(SpellUpdate::Slot {
            slot: 2,
            spell_id: confirmation,
            mode: 2,
        }));
        let output = testing::run(|out| spellbook.observe(&update, &mut world, out));
        output.result.unwrap();
        assert_eq!(statuses(&output.events), [&BookActionStatus::Confirmed]);
    }
}

#[test]
fn both_prepared_and_fast_memorization_retain_stun_gates() {
    for fast in [false, true] {
        let (mut spellbook, mut world) = admitted(Some(73));
        world.book_options.memorize_without_sitting = fast;
        testing::run(|out| {
            super::super::control::Stuns::observe_at(
                &Message::Event(WorldEvent::Stun(None)),
                Instant::now(),
                &mut world,
                out,
            )
        })
        .result
        .unwrap();
        let output = testing::run(|out| spellbook.handle(&memorize(2), &mut world, out));
        output.result.unwrap();
        assert_eq!(output.sent, []);
        assert!(matches!(
            statuses(&output.events)[..],
            [BookActionStatus::Rejected(_)]
        ));
    }
}

#[test]
fn a_waiting_request_is_checked_against_the_book_when_it_goes_out() {
    let now = Instant::now();
    let pending = PendingBookAction {
        started: now,
        requested: now,
        requires_sitting: true,
        delay: SITTING,
        memorization: None,
        intent: BookIntent::Memorize {
            gem: 2,
            spell_id: 73,
        },
    };
    assert!(!pending.ready(now));
    assert!(!pending.ready(now + Duration::from_millis(4999)));
    assert!(pending.ready(now + SITTING));
    assert!(!pending.ready(now.checked_sub(Duration::from_secs(1)).unwrap()));
    let mut book = book(Some(73));
    let inventory = Inventory::default();
    assert_eq!(
        pending.request(&book, &inventory).unwrap(),
        Request::Memorize {
            gem: 2,
            spell_id: 73
        }
    );
    book.apply(&SpellUpdate::Slot {
        slot: 0,
        spell_id: 0xffff,
        mode: 0,
    });
    assert!(pending.request(&book, &inventory).is_err());
}

#[test]
fn an_edit_the_server_never_answered_can_go_again_without_zoning() {
    let (mut spellbook, mut world) = admitted(Some(73));
    world.player.corrected().unwrap().memorized_spells[2] = Some(73);
    let forget = || {
        ClientCommand::Spellbook(Stamp::now(5).on(SpellbookCommand::Forget {
            gem: 2,
            spell_id: 73,
        }))
    };
    let mut sent = Vec::new();
    let start = Instant::now();
    for (after, goes) in [(0, true), (31, false), (34, false), (42, true)] {
        let now = start + Duration::from_secs(after);
        testing::run(|out| spellbook.tick(now, &mut world, out))
            .result
            .unwrap();
        assert_eq!(spellbook.holds(&world, now), []);
        let output = testing::run(|out| spellbook.handle(&forget(), &mut world, out));
        output.result.unwrap();
        assert_eq!(output.sent.len(), usize::from(goes), "after {after} s");
        sent.extend(output.sent);
    }
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0], sent[1]);
}

#[cfg(feature = "rof2")]
#[test]
fn a_rof2_player_memorizes_from_a_720_slot_book_in_rof2s_packet() {
    use eq_network_game::rof2_player::samples::{profile_body, Sample};
    use eq_network_game::rof2_spellbook;
    let rof2 = &super::super::wire::Rof2;
    let book =
        eq_network_game::rof2_player::spell_book(&profile_body(&Sample::default()).bytes).unwrap();
    assert_eq!(book.slots().len(), 720);
    let mut spellbook = Spellbook::new(Edits::default());
    let mut world = World::new(5);
    spellbook
        .admit(
            &Message::Event(WorldEvent::SpellBook(book)),
            &mut world,
            Instant::now(),
        )
        .unwrap();
    *world.own_spawn = Some(7);
    world.player.admit(testing::player(7));
    // The sample book holds spell 200 in its first slot.
    let command = ClientCommand::Spellbook(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(SpellbookCommand::Memorize {
            preparation: None,
            gem: 2,
            spell_id: 200,
        }),
    );
    let outcome = testing::run_on(rof2, |out| spellbook.handle(&command, &mut world, out));
    outcome.result.unwrap();
    let sat = Instant::now();
    let outcome = testing::run_on(rof2, |out| spellbook.tick(sat + SITTING, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(outcome.sent, [rof2_spellbook::memorize(2, 200)]);
    assert_eq!(outcome.sent[0].opcode, rof2_spellbook::MEMORIZE_OPCODE);
    // A spell the book does not hold is refused before anything is sent.
    let missing = ClientCommand::Spellbook(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(SpellbookCommand::Memorize {
            preparation: None,
            gem: 3,
            spell_id: 4242,
        }),
    );
    let mut idle = Spellbook::new(Edits::default());
    let mut other = World::new(5);
    idle.admit(
        &Message::Event(WorldEvent::SpellBook(
            eq_network_game::rof2_player::spell_book(&profile_body(&Sample::default()).bytes)
                .unwrap(),
        )),
        &mut other,
        Instant::now(),
    )
    .unwrap();
    *other.own_spawn = Some(7);
    other.player.admit(testing::player(7));
    let outcome = testing::run_on(rof2, |out| idle.handle(&missing, &mut other, out));
    assert_eq!(outcome.sent.len(), 0);
}
