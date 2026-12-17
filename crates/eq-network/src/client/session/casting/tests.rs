use super::super::feature::testing;
use super::*;
use eq_network_game::command::PostureCommand;
use eq_network_game::targets::TargetCommand;
use eq_network_game::{spells::SpellbookCommand, stamp::Stamp};

#[test]
fn a_received_interrupt_resolves_a_requested_song_stop() {
    let mut casting = Casting::with_song_stop();
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    let mut player = testing::player(7);
    player.class = Some(BARD_CLASS);
    player.memorized_spells[2] = Some(202);
    world.player.admit(player);
    let now = Instant::now();
    let cast = ClientCommand::Casting(
        Stamp {
            session_id: 5,
            created: now,
        }
        .on(CastCommand::Spell {
            request_id: 1,
            gem: 2,
            spell_id: 202,
            target_id: 7,
        }),
    );
    let stop = ClientCommand::Casting(
        Stamp {
            session_id: 5,
            created: now,
        }
        .on(CastCommand::StopSong),
    );
    assert!(casting.owns(&stop));
    assert!(!casting.guard.blocks(&stop));

    testing::run(|out| casting.handle(&cast, &mut world, out))
        .result
        .unwrap();
    let output = testing::run(|out| casting.handle(&stop, &mut world, out));
    output.result.unwrap();
    assert_eq!(output.sent.len(), 1);
    assert_eq!(output.sent[0].opcode, 0x4839);
    assert_eq!(output.sent[0].body, [] as [u8; 0]);
    assert!(output.events.is_empty());
    assert_eq!(casting.guard.pending(), Some(202));

    let duplicate = testing::run(|out| casting.handle(&stop, &mut world, out));
    duplicate.result.unwrap();
    assert_eq!(duplicate.sent, []);
    assert!(matches!(
        duplicate.events.as_slice(),
        [ClientEvent::Diagnostic(reason)] if reason == "No song is playing"
    ));

    let refresh = |slot| {
        Message::Event(WorldEvent::Spell(SpellUpdate::BarRefresh {
            slot,
            spell_id: 202,
            reduction_ms: 0,
        }))
    };
    testing::run(|out| casting.observe(&refresh(1), &mut world, out))
        .result
        .unwrap();
    assert_eq!(casting.guard.pending(), Some(202));

    let interrupted = Message::Event(WorldEvent::Spell(SpellUpdate::Interrupted {
        caster_id: 7,
        message_id: 1,
        caster_name: None,
    }));
    testing::run(|out| casting.observe(&interrupted, &mut world, out))
        .result
        .unwrap();
    assert!(!casting.guard.active());

    // The song stopped with the first stop; an interrupt does not bring
    // it back (read R16).
    let output = testing::run(|out| casting.handle(&stop, &mut world, out));
    output.result.unwrap();
    assert_eq!(output.sent, []);
    let output = testing::run(|out| casting.tick(Instant::now() + SONG_STOP_WAIT, &mut world, out));
    output.result.unwrap();
    assert!(output.events.is_empty());

    let unavailable = testing::run(|out| Casting::default().handle(&stop, &mut world, out));
    unavailable.result.unwrap();
    assert_eq!(unavailable.sent, []);
    assert!(matches!(
        unavailable.events.as_slice(),
        [ClientEvent::Diagnostic(reason)] if reason == "Stopping songs is unavailable on this server"
    ));

    world.player.admit(testing::player(7));
    let output = testing::run(|out| casting.handle(&stop, &mut world, out));
    output.result.unwrap();
    assert_eq!(
        output.sent,
        [] as [eq_network_game::command::EncodedCommand; 0]
    );
    assert!(matches!(
        output.events.as_slice(),
        [ClientEvent::Diagnostic(reason)] if reason == "Only Bards can stop a song"
    ));

    // The requested gem's refresh still completes the normal cast path.
    casting.guard.submitted(202, Some(Source::Gem(2)), now);
    testing::run(|out| casting.observe(&refresh(2), &mut world, out))
        .result
        .unwrap();
    assert!(!casting.guard.active());
}

#[test]
fn an_item_song_of_a_class_spell_stops_as_the_program_stops_it() {
    use eq_network_game::inventory::{
        ClickEffect, ClickKind, Inventory, InventorySlot, InventoryUpdate,
    };

    let mut casting = Casting::with_song_stop();
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    let mut player = testing::player(7);
    player.class = Some(BARD_CLASS);
    player.memorized_spells[2] = Some(202);
    world.player.admit(player);

    let slot = InventorySlot(22);
    let mut item = testing::item(slot.0);
    item.activation.effect = Some(ClickEffect {
        spell_id: 202,
        kind: ClickKind::Expendable,
        required_level: 0,
        effect_level: 1,
        cast_time_ms: 1000,
        recast_delay_seconds: 0,
        recast_type: 0,
    });
    item.charges = 1;
    let mut inventory = Inventory::default();
    inventory.apply(InventoryUpdate::Snapshot(vec![item]));
    *world.inventory = inventory.into();
    let now = Instant::now();
    let item = ClientCommand::Inventory(
        Stamp {
            session_id: 5,
            created: now,
        }
        .on(InventoryCommand::Use(ItemUse {
            installed_class_spell: None,
            request_id: 1,
            revision: world.inventory.revision(),
            slot,
            target_id: 7,
        })),
    );
    let stop = ClientCommand::Casting(
        Stamp {
            session_id: 5,
            created: now,
        }
        .on(CastCommand::StopSong),
    );

    let output = testing::run(|out| casting.handle(&item, &mut world, out));
    output.result.unwrap();
    assert_eq!(output.sent.len(), 1);
    assert_eq!(casting.guard.pending(), Some(202));

    let refresh = |slot| {
        Message::Event(WorldEvent::Spell(SpellUpdate::BarRefresh {
            slot,
            spell_id: 202,
            reduction_ms: 0,
        }))
    };
    // The gem's refresh does not end the item's cast.
    testing::run(|out| casting.observe(&refresh(2), &mut world, out))
        .result
        .unwrap();
    assert!(casting.guard.active());
    // The item casts a spell of the class, which the program stops with
    // the empty request even while the item's cast is held (read R16).
    let output = testing::run(|out| casting.handle(&stop, &mut world, out));
    output.result.unwrap();
    assert_eq!(output.sent.len(), 1);
    assert_eq!(output.sent[0].opcode, 0x4839);
    assert_eq!(output.sent[0].body, [] as [u8; 0]);

    testing::run(|out| casting.observe(&refresh(10), &mut world, out))
        .result
        .unwrap();
    assert!(!casting.guard.active());
    let output = testing::run(|out| casting.handle(&stop, &mut world, out));
    output.result.unwrap();
    assert_eq!(output.sent, []);
}

#[test]
fn a_memorized_spell_goes_out_and_holds_casting_until_answered() {
    let mut casting = Casting::default();
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    let mut player = testing::player(7);
    player.memorized_spells[0] = Some(202);
    world.player.admit(player);
    let cast = |gem, request_id| {
        ClientCommand::Casting(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(CastCommand::Spell {
                request_id,
                gem,
                spell_id: 202,
                target_id: 7,
            }),
        )
    };
    let outcome = testing::run(|out| casting.handle(&cast(0, 1), &mut world, out));
    outcome.result.unwrap();
    assert_eq!(outcome.sent.len(), 1);
    assert!(matches!(
        outcome.events[..],
        [ClientEvent::World(WorldEvent::CastAnswer(Admitted {
            event: CastAnswer::Pending {
                spell_id: Some(202),
                gem: Some(0),
                ..
            },
            ..
        }))]
    ));
    // An unanswered cast also holds the actions covered by the courtesy option.
    let holds = casting.holds(&world, Instant::now());
    assert_eq!(holds.len(), 3, "{holds:?}");
    for expected in [
        Resource::Casting,
        Resource::CastingCourtesy,
        Resource::PendingCast,
    ] {
        assert!(
            holds.iter().any(|(resource, _)| *resource == expected),
            "missing {expected:?} in {holds:?}"
        );
    }
    // A gem that does not hold the spell sends nothing and says why.
    let outcome = testing::run(|out| casting.handle(&cast(1, 2), &mut world, out));
    outcome.result.unwrap();
    assert!(
        outcome.sent.is_empty(),
        "expected nothing sent, got {:?}",
        outcome.sent
    );
    assert!(matches!(
        outcome.events.as_slice(),
        [
            ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                event: CastAnswer::Rejected { spell_id: 202, reason, .. },
                ..
            })),
            ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                session_id: 5,
                event: CastAnswer::ProducerSettled {
                    producer: CastProducerKey::Gem { request_id: 2 },
                    outcome: CastProducerOutcome::Refused { reason: detail },
                },
            })),
            ClientEvent::Diagnostic(_)
        ] if reason == detail
    ));
}

/// The Titanium program refuses a cast while the player lies, with its
/// own line, and neither stands them nor casts (read R19 d).
#[test]
fn titanium_refuses_a_cast_while_the_player_lies() {
    let mut casting = Casting::default();
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    let mut player = testing::player(7);
    player.memorized_spells[0] = Some(202);
    world.player.admit(player);
    world.posture.observed(PostureState::Lying);
    let cast = ClientCommand::Casting(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(CastCommand::Spell {
            request_id: 1,
            gem: 0,
            spell_id: 202,
            target_id: 7,
        }),
    );
    let outcome = testing::run(|out| casting.handle(&cast, &mut world, out));
    outcome.result.unwrap();
    assert!(outcome.sent.is_empty(), "sent {:?}", outcome.sent);
    assert!(matches!(
        outcome.events.as_slice(),
        [
            ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                event: CastAnswer::Rejected {
                    spell_id: 202,
                    string_id: Some(0x3099),
                    reason,
                    ..
                },
                ..
            })),
            ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                session_id: 5,
                event: CastAnswer::ProducerSettled {
                    producer: CastProducerKey::Gem { request_id: 1 },
                    outcome: CastProducerOutcome::Refused { reason: detail },
                },
            })),
            ClientEvent::Diagnostic(_)
        ] if reason == detail
    ));
    assert_eq!(world.posture.current(), Some(PostureState::Lying));
    assert_eq!(casting.holds(&world, Instant::now()).len(), 0);
    // The Mac-era client's rule is unread, so it casts as before.
    let outcome = testing::run_on(&super::super::wire::EqMac, |out| {
        casting.handle(&cast, &mut world, out)
    });
    outcome.result.unwrap();
    assert_eq!(outcome.sent.len(), 1);
}

#[test]
fn an_item_send_stamps_the_item_and_its_type_with_its_recast() {
    // Read R49-34 k: now plus the delay, in seconds, for the item and
    // its recast type; another item of the type waits too.
    let mut recasts = ItemRecasts::default();
    let mut item = testing::item(23);
    item.activation.effect = Some(eq_network_game::inventory::ClickEffect {
        spell_id: 73,
        kind: eq_network_game::inventory::ClickKind::Click,
        required_level: 0,
        effect_level: 1,
        cast_time_ms: 0,
        recast_delay_seconds: 30,
        recast_type: 4,
    });
    let slot = InventorySlot(23);
    assert_eq!(recasts.ready(slot, &item), 0);
    recasts.sent(slot, &item, 1000);
    assert_eq!(recasts.ready(slot, &item), 1030);
    let mut other = item.clone();
    other.details.id += 1;
    assert_eq!(recasts.ready(InventorySlot(24), &other), 1030);
    other.activation.effect.as_mut().unwrap().recast_type = 5;
    assert_eq!(recasts.ready(InventorySlot(24), &other), 0);
    // A type past the program's 20 keeps only the item's own stamp.
    item.activation.effect.as_mut().unwrap().recast_type = 40;
    recasts.sent(InventorySlot(25), &item, 2000);
    assert_eq!(recasts.ready(InventorySlot(25), &item), 2030);
}

#[test]
fn titanium_refuses_an_item_click_while_the_player_lies() {
    let mut casting = Casting::default();
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    world.player.admit(testing::player(7));
    world.posture.observed(PostureState::Lying);
    let item = ClientCommand::Inventory(Stamp::now(5).on(InventoryCommand::Use(ItemUse {
        installed_class_spell: None,
        request_id: 3,
        revision: 1,
        slot: eq_network_game::inventory::InventorySlot(22),
        target_id: 7,
    })));
    let outcome = testing::run(|out| casting.handle(&item, &mut world, out));
    outcome.result.unwrap();
    assert!(outcome.sent.is_empty(), "sent {:?}", outcome.sent);
    assert!(matches!(
        &outcome.events[..],
        [
            ClientEvent::World(WorldEvent::InventoryAnswer(Admitted {
                event: InventoryAnswer::ItemUse {
                    request_id: 3,
                    error: Some(_),
                    string_id: Some(0x3099),
                    ..
                },
                ..
            })),
            ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                event: CastAnswer::ProducerSettled {
                    producer: CastProducerKey::ItemUse { request_id: 3 },
                    outcome: CastProducerOutcome::Refused { .. },
                },
                ..
            }))
        ]
    ));
    assert_eq!(casting.holds(&world, Instant::now()).len(), 0);
}

#[test]
fn takps_wire_casts_a_gem_in_its_own_packet_and_the_spell_bar_ends_the_hold() {
    let eqmac = &super::super::wire::EqMac;
    let mut casting = Casting::default();
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    let mut player = testing::player(7);
    player.memorized_spells[0] = Some(202);
    world.player.admit(player);
    let cast = ClientCommand::Casting(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(CastCommand::Spell {
            request_id: 1,
            gem: 0,
            spell_id: 202,
            target_id: 7,
        }),
    );
    let outcome = testing::run_on(eqmac, |out| casting.handle(&cast, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(outcome.sent.len(), 1);
    assert_eq!(outcome.sent[0].opcode, 0x7e41);
    assert_eq!(
        outcome.sent[0].body,
        [0, 0, 202, 0, 255, 255, 7, 0, 0, 0, 0, 0]
    );
    assert!(casting.guard.active());
    // TAKP's spell bar coming back, as the EQMac wire reads it.
    for message in eq_network_game::message::eqmac(0x7f41, &[90, 0, 202, 0]) {
        testing::run_on(eqmac, |out| casting.observe(&message, &mut world, out))
            .result
            .unwrap();
    }
    assert!(!casting.guard.active());
}

#[test]
fn rejection_preserves_request_identity_without_changing_cast_exclusion() {
    let request = ClientCommand::Casting(
        Stamp {
            session_id: 12,
            created: Instant::now(),
        }
        .on(CastCommand::Spell {
            request_id: 1,
            gem: 0,
            spell_id: 73,
            target_id: 7,
        }),
    );
    let mut guard = CastGuard::default();
    guard.submitted(42, None, Instant::now());
    assert!(matches!(rejected(&request, "Target unavailable"),
        Some(crate::world::WorldEvent::CastAnswer(Admitted { session_id: 12, event: CastAnswer::Rejected { spell_id: 73, reason, .. } }))
        if reason == "Target unavailable"));
    assert!(guard.blocks(&request));
    assert!(rejected(
        &ClientCommand::Target(Stamp::now(12).on(TargetCommand::Select {
            request_id: 1,
            spawn_id: Some(7),
            expected_pet: None
        })),
        "Unavailable"
    )
    .is_none());
}

#[test]
fn item_activations_share_cast_exclusion_without_blocking_posture_interrupts() {
    let now = Instant::now();
    let request = ClientCommand::Inventory(
        Stamp {
            session_id: 12,
            created: now,
        }
        .on(InventoryCommand::Use(eq_network_game::inventory::ItemUse {
            installed_class_spell: None,
            request_id: 1,
            revision: 1,
            slot: eq_network_game::inventory::InventorySlot(22),
            target_id: 7,
        })),
    );
    let mut guard = CastGuard::default();
    assert!(!guard.blocks(&request));
    guard.submitted(73, None, now);
    assert!(guard.blocks(&request));
    assert!(!guard.blocks(&ClientCommand::Posture(
        Stamp {
            session_id: 12,
            created: now
        }
        .on(PostureCommand::Set {
            spawn_id: 7,
            posture: eq_network_game::command::Posture::Ducking
        })
    )));
    guard.observe(
        7,
        &SpellUpdate::Interrupted {
            caster_id: 7,
            message_id: 1,
            caster_name: None,
        },
    );
    assert!(!guard.blocks(&request));
}

fn begin(caster_id: u16) -> SpellUpdate {
    SpellUpdate::Began {
        caster_id,
        spell_id: 73,
        duration_ms: 0,
    }
}

#[test]
fn submission_blocks_until_acknowledged_and_only_silent_requests_expire() {
    let now = Instant::now();
    let mut guard = CastGuard::default();
    guard.submitted(73, None, now);
    assert!(guard.active());
    assert_eq!(guard.pending(), Some(73));
    assert_eq!(guard.expire(now + Duration::from_millis(4999)), None);
    assert_eq!(guard.expire(now + ACK_TIMEOUT), Some(73));
    assert!(!guard.active());
    assert_eq!(guard.expire(now + ACK_TIMEOUT), None);
    guard.submitted(73, None, now);
    guard.observe(12, &begin(13));
    assert_eq!(guard.pending(), Some(73));
    guard.observe(12, &begin(12));
    assert_eq!(guard.pending(), None);
    assert!(guard.active());
    assert_eq!(guard.expire(now + Duration::from_secs(60)), None);
    guard.observe(
        12,
        &SpellUpdate::Interrupted {
            caster_id: 12,
            message_id: 1,
            caster_name: None,
        },
    );
    assert!(!guard.active());
}

#[test]
fn instant_cast_results_release_submission_without_a_begin_packet() {
    let mut guard = CastGuard::default();
    for update in [
        SpellUpdate::Mana {
            spell_id: 73,
            keep_casting: false,
        },
        SpellUpdate::BarRefresh {
            slot: 0,
            spell_id: 73,
            reduction_ms: 0,
        },
    ] {
        guard.submitted(73, None, Instant::now());
        guard.observe(12, &update);
        assert!(!guard.active());
        assert_eq!(guard.pending(), None);
    }
}

#[test]
fn nearby_casts_and_unrelated_results_cannot_unlock_our_cast() {
    let mut guard = CastGuard::default();
    guard.observe(12, &begin(13));
    assert!(!guard.active());
    guard.observe(12, &begin(12));
    for update in [
        begin(13),
        SpellUpdate::Interrupted {
            caster_id: 13,
            message_id: 1,
            caster_name: None,
        },
        SpellUpdate::Mana {
            spell_id: 73,
            keep_casting: true,
        },
        SpellUpdate::Mana {
            spell_id: 74,
            keep_casting: false,
        },
        SpellUpdate::BarRefresh {
            slot: 0,
            spell_id: 74,
            reduction_ms: 0,
        },
        SpellUpdate::Slot {
            slot: 0,
            spell_id: 73,
            mode: 1,
        },
    ] {
        guard.observe(12, &update);
        assert!(guard.active());
    }
    guard.observe(
        12,
        &SpellUpdate::Mana {
            spell_id: 73,
            keep_casting: false,
        },
    );
    assert!(!guard.active());
}

#[test]
fn a_cast_begun_under_another_spell_ends_with_the_requested_ones_result() {
    // TAKP begins a Luclin port as spell 2935 and ends it naming the port.
    let begun_as = |spell_id| SpellUpdate::Began {
        caster_id: 12,
        spell_id,
        duration_ms: 10_000,
    };
    let ended = |spell_id| SpellUpdate::Mana {
        spell_id,
        keep_casting: false,
    };
    for end in [73, 2935] {
        let mut guard = CastGuard::default();
        guard.submitted(73, None, Instant::now());
        guard.observe(12, &begun_as(2935));
        guard.observe(12, &ended(74));
        assert!(guard.active());
        guard.observe(12, &ended(end));
        assert!(!guard.active());
    }
}

#[test]
fn interrupt_refresh_and_lifecycle_reset_release_the_guard() {
    let mut guard = CastGuard::default();
    for update in [
        SpellUpdate::Interrupted {
            caster_id: 12,
            message_id: 1,
            caster_name: None,
        },
        SpellUpdate::BarRefresh {
            slot: 0,
            spell_id: 73,
            reduction_ms: 0,
        },
    ] {
        guard.observe(12, &begin(12));
        assert!(guard.active());
        guard.observe(12, &update);
        assert!(!guard.active());
    }
    guard.observe(12, &begin(12));
    guard.clear();
    assert!(!guard.active());
}

#[test]
fn confirmed_cast_blocks_spell_commands_but_allows_ducking_and_targeting() {
    let created = std::time::Instant::now();
    let commands = [
        ClientCommand::Casting(
            Stamp {
                session_id: 1,
                created,
            }
            .on(CastCommand::Spell {
                request_id: 1,
                gem: 0,
                spell_id: 73,
                target_id: 12,
            }),
        ),
        ClientCommand::Spellbook(
            Stamp {
                session_id: 1,
                created,
            }
            .on(SpellbookCommand::Memorize {
                preparation: None,
                gem: 0,
                spell_id: 73,
            }),
        ),
        ClientCommand::Spellbook(
            Stamp {
                session_id: 1,
                created,
            }
            .on(SpellbookCommand::Scribe {
                revision: 0,
                slot: 0,
                spell_id: 73,
            }),
        ),
    ];
    let mut guard = CastGuard::default();
    assert!(commands.iter().all(|command| !guard.blocks(command)));
    guard.observe(12, &begin(12));
    assert!(commands.iter().all(|command| guard.blocks(command)));
    // A gem's forget goes mid-cast (read R49-34 d).
    assert!(!guard.blocks(&ClientCommand::Spellbook(
        Stamp {
            session_id: 1,
            created
        }
        .on(SpellbookCommand::Forget {
            gem: 0,
            spell_id: 73
        })
    )));
    assert!(!guard.blocks(&ClientCommand::Posture(
        Stamp {
            session_id: 1,
            created
        }
        .on(PostureCommand::Set {
            spawn_id: 12,
            posture: eq_network_game::command::Posture::Ducking
        })
    )));
    assert!(!guard.blocks(&ClientCommand::Target(Stamp::now(1).on(
        TargetCommand::Select {
            request_id: 1,
            spawn_id: Some(13),
            expected_pet: None
        }
    ))));
    guard.observe(
        12,
        &SpellUpdate::Interrupted {
            caster_id: 12,
            message_id: 1,
            caster_name: None,
        },
    );
    assert!(commands.iter().all(|command| !guard.blocks(command)));
}
