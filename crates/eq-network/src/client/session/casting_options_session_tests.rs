use super::super::{
    actions::{Held, Resource},
    casting::Casting,
    feature::testing,
};
use super::*;
use eq_network_game::{
    abilities::{Ability, SkillCommand},
    bandolier::BandolierCommand,
    inventory::InventoryCommand,
    items::ItemCommand,
    knights::KnightAbility,
    loot::LootCommand,
    spells::{
        CastAnswer, CastCommand, CastProducerKey, CastProducerOutcome, CastingOptions, SpellUpdate,
    },
};

fn options(session_id: u64, act_while_casting: bool) -> ClientCommand {
    ClientCommand::Casting(Stamp::now(session_id).on(CastCommand::SetOptions {
        request_id: 1,
        act_while_casting,
    }))
}

fn fixture(bard: bool) -> (Features, World) {
    let features = Features {
        provided: vec![Box::new(Casting::with_titanium_combat(
            true,
            Duration::from_secs(60),
        ))],
        choices: vec![],
        server: eq_network_game::server_rules::Server::EqEmu,
        answers_list_polls: false,
        dialect: eq_network_game::GameDialect::Titanium,
        server_filters_at_once: false,
        gameplay_departures: true,
    };
    let mut world = World::new(1);
    *world.admitted.write(&OWNER) = Some(Instant::now());
    *world.own_spawn = Some(7);
    let mut player = testing::player(7);
    player.class = Some(if bard { 8 } else { 1 });
    player.memorized_spells[0] = Some(202);
    world.player.admit(player);
    // These tests isolate non-posture restrictions; standing/unknown book actions
    // are exercised through the dispatcher in book_posture_tests.
    world
        .posture
        .observed(eq_network_game::world::PostureState::Sitting);
    (features, world)
}

fn apply(features: &mut Features, world: &mut World, command: &ClientCommand) {
    let output = testing::run(|out| {
        apply_commands_now(std::slice::from_ref(command), features, world, out, true)
    });
    output.result.unwrap();
    assert!(
        output.sent.is_empty(),
        "local setting sent packets: {:?}",
        output.sent
    );
}

fn begin(features: &mut Features, world: &mut World) {
    let cast = ClientCommand::Casting(Stamp::now(1).on(CastCommand::Spell {
        request_id: 1,
        gem: 0,
        spell_id: 202,
        target_id: 7,
    }));
    let output = testing::run(|out| apply_commands_now(&[cast], features, world, out, true));
    output.result.unwrap();
    assert_eq!(output.sent.len(), 1);
    // Observe queues the receipt. Finish the real receive turn before
    // asking about options so no cast event spills into the next request.
    let began = WorldEvent::Spell(SpellUpdate::Began {
        caster_id: 7,
        spell_id: 202,
        duration_ms: 3000,
    });
    let output = testing::run(|out| {
        hear(
            vec![Message::Event(began.clone())],
            features,
            world,
            out,
            true,
        )
    });
    assert!(output.result.unwrap().is_none());
    let receipt = WorldEvent::CastAnswer(eq_network_game::stamp::Admitted {
        session_id: 1,
        event: CastAnswer::ProducerSettled {
            producer: CastProducerKey::Gem { request_id: 1 },
            outcome: CastProducerOutcome::StatePublished,
        },
    });
    assert!(
        matches!(output.events.as_slice(),
        [.., ClientEvent::World(update), ClientEvent::World(answer)]
        if update == &began && answer == &receipt),
        "{:?}",
        output.events
    );
    assert_eq!(
        output.sent,
        [] as [eq_network_game::command::EncodedCommand; 0]
    );
}

fn courtesy_rows() -> Vec<ClientCommand> {
    let rows: Vec<_> = super::tests::zone_commands()
        .into_iter()
        .filter(|command| {
            matches!(
                command,
                ClientCommand::Spellbook(Stamped {
                    command: SpellbookCommand::Memorize { .. } | SpellbookCommand::Scribe { .. },
                    ..
                }) | ClientCommand::Bandolier(Stamped {
                    command: BandolierCommand::Save { .. } | BandolierCommand::Swap { .. },
                    ..
                }) | ClientCommand::Inventory(Stamped {
                    command: InventoryCommand::Drop(_),
                    ..
                })
            )
        })
        .collect();
    assert_eq!(rows.len(), 5, "each designated row must be covered");
    rows
}

fn independent_resources(command: &ClientCommand) -> &'static [Resource] {
    use Resource::{CursorAndStation, GroundPickup, Inventory, PendingAsk, Shopping, Spellbook};
    match command {
        ClientCommand::Spellbook(Stamped {
            command: SpellbookCommand::Memorize { .. },
            ..
        }) => &[Spellbook, PendingAsk],
        ClientCommand::Spellbook(Stamped {
            command: SpellbookCommand::Scribe { .. },
            ..
        }) => &[Spellbook, Inventory, PendingAsk, CursorAndStation],
        ClientCommand::Bandolier(Stamped {
            command: BandolierCommand::Save { .. },
            ..
        }) => &[Inventory],
        ClientCommand::Bandolier(Stamped {
            command: BandolierCommand::Swap { .. },
            ..
        }) => &[Inventory, Shopping],
        ClientCommand::Inventory(_) => &[Inventory, GroundPickup, CursorAndStation],
        _ => panic!("not a courtesy row"),
    }
}

fn held(features: &Features, world: &World) -> Held {
    Held::new(features.holds(world, Instant::now()))
}

#[test]
fn casting_options_default_off_and_only_release_the_courtesy_rows() {
    assert_eq!(
        CastingOptions::default(),
        CastingOptions {
            act_while_casting: false
        }
    );
    for active in [false, true] {
        assert_eq!(CastingOptions::default().holds_courtesy(active), active);
        assert!(!CastingOptions {
            act_while_casting: true
        }
        .holds_courtesy(active));
    }
    let rows = courtesy_rows();
    let (mut features, mut world) = fixture(false);
    assert!(rows
        .iter()
        .all(|command| held(&features, &world).conflict(command).is_none()));
    begin(&mut features, &mut world);
    for enabled in [false, true, false] {
        apply(&mut features, &mut world, &options(1, enabled));
        for command in &rows {
            assert_eq!(
                held(&features, &world).conflict(command).is_none(),
                enabled,
                "enabled={enabled}: {}",
                command.name()
            );
        }
        assert!(features
            .holds(&world, Instant::now())
            .iter()
            .any(|(r, _)| *r == Resource::Casting));
    }
}

#[test]
fn casting_options_keep_harmful_and_pointless_actions_held() {
    let (mut features, mut world) = fixture(false);
    begin(&mut features, &mut world);
    let all = super::tests::zone_commands();
    let names = [
        "CastSpell",
        "UseDiscipline",
        "UseItem",
        "UseBeltItem",
        "RangedAttack",
        "MoveInventory",
    ];
    for enabled in [false, true] {
        apply(&mut features, &mut world, &options(1, enabled));
        for name in names {
            let command = all
                .iter()
                .find(|command| command.name() == name)
                .unwrap_or_else(|| panic!("missing {name}"));
            assert!(
                held(&features, &world).conflict(command).is_some(),
                "enabled={enabled}: {name}"
            );
        }
        for gem in [0, 1] {
            let command = ClientCommand::Casting(Stamp::now(1).on(CastCommand::Spell {
                request_id: 1,
                gem,
                spell_id: 202,
                target_id: 7,
            }));
            assert!(held(&features, &world).conflict(&command).is_some());
        }
        let kick = ClientCommand::Skill(Stamp::now(1).on(SkillCommand::Use {
            ability: Ability::Kick,
            target: None,
            in_liquid: false,
        }));
        assert!(held(&features, &world).conflict(&kick).is_some());
        // A knight's special is refused by its own handler, which has the
        // program's order of refusals.
        let special = ClientCommand::Casting(Stamp::now(1).on(CastCommand::KnightAbility {
            request_id: 1,
            ability: KnightAbility::LayOnHands,
            target: world.target.state(),
        }));
        let output = testing::run(|out| {
            apply_commands_now(&[special], &mut features, &mut world, out, true)
        });
        output.result.unwrap();
        assert!(output.sent.is_empty(), "enabled={enabled}");
        assert!(output.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::CastAnswer(eq_network_game::stamp::Admitted {
                event: CastAnswer::Rejected {
                    string_id: Some(12442),
                    ..
                },
                ..
            }))
        )));
    }
}

#[test]
fn casting_options_preserve_every_independent_hold() {
    let (mut features, mut world) = fixture(false);
    begin(&mut features, &mut world);
    apply(&mut features, &mut world, &options(1, true));
    for command in courtesy_rows() {
        if matches!(
            command,
            ClientCommand::Bandolier(Stamped {
                command: BandolierCommand::Swap { .. },
                ..
            })
        ) {
            // The existing resource table retains this requirement. Its
            // cursor touch predicate is narrower; the bandolier owner also
            // validates the open station, as its existing tests require.
            assert!(actions::needs(&command).contains(&Resource::CursorAndStation));
        }
        for resource in [
            Resource::Spellbook,
            Resource::Inventory,
            Resource::CursorAndStation,
            Resource::GroundPickup,
            Resource::Shopping,
            Resource::PendingAsk,
        ] {
            let independent = Held::new(vec![(resource, "independent")]);
            let expected = independent_resources(&command).contains(&resource);
            assert_eq!(
                independent.conflict(&command).is_some(),
                expected,
                "{} {resource:?}",
                command.name()
            );
            if expected {
                let mut holds = features.holds(&world, Instant::now());
                holds.push((resource, "independent"));
                assert_eq!(
                    Held::new(holds).conflict(&command),
                    Some("independent"),
                    "{} {resource:?}",
                    command.name()
                );
            }
        }
    }
}

#[test]
fn book_slot_edits_are_cast_independent_and_gem_forget_still_waits_on_pending() {
    let commands = super::tests::zone_commands();
    let edits: Vec<_> = commands
        .iter()
        .filter(|command| {
            matches!(
                command,
                ClientCommand::Spellbook(Stamped {
                    command: SpellbookCommand::Swap { .. } | SpellbookCommand::Delete { .. },
                    ..
                })
            )
        })
        .collect();
    assert_eq!(edits.len(), 2);
    let forget = ClientCommand::Spellbook(Stamp::now(1).on(SpellbookCommand::Forget {
        gem: 0,
        spell_id: 202,
    }));
    for enabled in [false, true] {
        let (mut features, mut world) = fixture(false);
        apply(&mut features, &mut world, &options(1, enabled));
        begin(&mut features, &mut world);
        for command in &edits {
            assert!(held(&features, &world).conflict(command).is_none());
            assert!(Held::new(vec![(Resource::PendingCast, "pending")])
                .conflict(command)
                .is_none());
            assert!(Held::new(vec![(Resource::Spellbook, "book")])
                .conflict(command)
                .is_some());
        }
        assert!(held(&features, &world).conflict(&forget).is_none());
        assert_eq!(
            Held::new(vec![(Resource::PendingCast, "pending")]).conflict(&forget),
            Some("pending")
        );
    }
}

#[test]
fn casting_options_do_not_change_song_eligibility() {
    for enabled in [false, true] {
        let (mut features, mut world) = fixture(true);
        begin(&mut features, &mut world);
        apply(&mut features, &mut world, &options(1, enabled));
        assert!(features
            .holds(&world, Instant::now())
            .iter()
            .any(|(r, _)| *r == Resource::Song));
        for command in courtesy_rows() {
            let allowed = matches!(
                &command,
                ClientCommand::Spellbook(Stamped {
                    command: SpellbookCommand::Memorize { .. },
                    ..
                })
            );
            assert_eq!(
                held(&features, &world).conflict(&command).is_none(),
                allowed,
                "enabled={enabled}: {}",
                command.name()
            );
        }
    }
}

#[test]
fn casting_option_is_local_scoped_capability_gated_and_not_a_retry_queue() {
    let (mut features, mut world) = fixture(false);
    begin(&mut features, &mut world);
    let candidate = courtesy_rows().remove(0);
    assert!(held(&features, &world).conflict(&candidate).is_some());
    apply(&mut features, &mut world, &candidate);
    let old = options(2, true);
    assert!(features.refusal(&old, &world, Instant::now()).is_some());
    apply(&mut features, &mut world, &old);
    assert!(held(&features, &world).conflict(&candidate).is_some());
    features.gameplay_departures = false;
    apply(&mut features, &mut world, &options(1, true));
    assert!(held(&features, &world).conflict(&candidate).is_some());
    features.gameplay_departures = true;
    let option = options(1, true);
    assert_eq!(option.name(), "SetCastingOptions");
    assert_eq!(option.created(), None);
    assert_eq!(option.capability(), Some(Capability::GameplayDepartures));
    assert_eq!(
        features.refusal(&option, &world, Instant::now() + Duration::from_secs(60)),
        None
    );
    for dialect in [
        eq_network_game::GameDialect::Titanium,
        eq_network_game::GameDialect::EqMac,
        eq_network_game::GameDialect::Rof2,
    ] {
        assert!(eq_network_game::command::encode(dialect, &option, "Tester").is_err());
    }
    apply(&mut features, &mut world, &option);
    let output = testing::run(|out| features.tick(out.now, &mut world, out));
    output.result.unwrap();
    assert_eq!(
        output.sent,
        [] as [eq_network_game::command::EncodedCommand; 0]
    );
    assert!(held(&features, &world).conflict(&candidate).is_none());
    // A fresh admission constructs default options, rather than inheriting a choice.
    let (mut fresh, mut fresh_world) = fixture(false);
    begin(&mut fresh, &mut fresh_world);
    assert!(held(&fresh, &fresh_world).conflict(&candidate).is_some());
    *world.admitted.write(&OWNER) = None;
    assert!(features
        .refusal(&options(1, false), &world, Instant::now())
        .is_some());
}

#[test]
fn casting_option_uses_existing_gameplay_departure_offerings_on_every_dialect() {
    use crate::client::ServerProtocol;
    for protocol in [
        ServerProtocol::EqEmu,
        ServerProtocol::Project1999,
        ServerProtocol::Takp,
        ServerProtocol::Quarm,
        ServerProtocol::EqEmuRof2,
    ] {
        let mut features = Features::new(
            servers::server_type(protocol),
            "Tester",
            eq_network_game::food::AutoEat::default(),
        );
        let (_, world) = fixture(false);
        let option = options(1, true);
        let offered = features
            .capabilities()
            .contains(&Capability::GameplayDepartures);
        assert_eq!(
            features.refusal(&option, &world, Instant::now()).is_none(),
            offered
        );
        features.gameplay_departures = false;
        assert!(features.refusal(&option, &world, Instant::now()).is_some());
    }
}

#[test]
fn changing_casting_options_preserves_the_pending_cast_without_transitions_or_packets() {
    let (mut features, mut world) = fixture(false);
    let cast = ClientCommand::Casting(Stamp::now(1).on(CastCommand::Spell {
        request_id: 1,
        gem: 0,
        spell_id: 202,
        target_id: 7,
    }));
    let output =
        testing::run(|out| apply_commands_now(&[cast], &mut features, &mut world, out, true));
    output.result.unwrap();
    assert_eq!(output.sent.len(), 1);
    let forget = ClientCommand::Spellbook(Stamp::now(1).on(SpellbookCommand::Forget {
        gem: 0,
        spell_id: 202,
    }));
    for enabled in [true, false, true] {
        let output = testing::run(|out| {
            apply_commands_now(&[options(1, enabled)], &mut features, &mut world, out, true)
        });
        output.result.unwrap();
        assert_eq!(
            output.sent,
            [] as [eq_network_game::command::EncodedCommand; 0]
        );
        assert!(
            matches!(output.events.as_slice(), [ClientEvent::World(WorldEvent::CastAnswer(eq_network_game::stamp::Admitted {
            session_id: 1, event: eq_network_game::spells::CastAnswer::OptionsApplied { request_id: 1, options },
        }))] if options.act_while_casting == enabled),
            "{:?}",
            output.events
        );
        let holds = features.holds(&world, Instant::now());
        assert!(holds
            .iter()
            .any(|(resource, _)| *resource == Resource::Casting));
        assert!(holds
            .iter()
            .any(|(resource, _)| *resource == Resource::PendingCast));
        for row in courtesy_rows() {
            assert!(
                held(&features, &world).conflict(&row).is_some(),
                "{}",
                row.name()
            );
        }
        assert_eq!(
            held(&features, &world).conflict(&forget),
            Some("Wait for the server to acknowledge the cast")
        );
    }
}

#[test]
fn read_and_loot_without_click_provenance_keep_their_previous_eligibility() {
    let stamp = Stamp::now(1);
    let mut rows = vec![
        ClientCommand::Looting(stamp.on(LootCommand::Open { corpse_id: 9 })),
        ClientCommand::Looting(stamp.on(LootCommand::Take {
            corpse_id: 9,
            own_id: 7,
            place: 0,
            auto: false,
        })),
        ClientCommand::Looting(stamp.on(LootCommand::Take {
            corpse_id: 9,
            own_id: 7,
            place: 0,
            auto: true,
        })),
    ];
    rows.extend(super::tests::zone_commands().into_iter().filter(|command| {
        matches!(
            command,
            ClientCommand::Item(Stamped {
                command: ItemCommand::Read { .. },
                ..
            })
        )
    }));
    assert_eq!(rows.len(), 4);
    for bard in [false, true] {
        let (mut features, mut world) = fixture(bard);
        begin(&mut features, &mut world);
        for enabled in [false, true] {
            apply(&mut features, &mut world, &options(1, enabled));
            for row in &rows {
                assert!(held(&features, &world).conflict(row).is_none());
                assert!(Held::new(vec![(Resource::PendingCast, "pending")])
                    .conflict(row)
                    .is_none());
                assert_eq!(
                    Held::new(vec![(Resource::PendingAsk, "pending")])
                        .conflict(row)
                        .is_some(),
                    matches!(row, ClientCommand::Looting(_))
                );
            }
        }
    }
}

fn request_at(created: Instant, request_id: u64, enabled: bool) -> ClientCommand {
    ClientCommand::Casting(
        Stamp {
            session_id: 1,
            created,
        }
        .on(CastCommand::SetOptions {
            request_id,
            act_while_casting: enabled,
        }),
    )
}

fn applied(
    features: &mut Features,
    world: &mut World,
    command: &ClientCommand,
    request_id: u64,
    enabled: bool,
) {
    let output = testing::run(|out| {
        apply_commands_now(std::slice::from_ref(command), features, world, out, true)
    });
    output.result.unwrap();
    assert_eq!(
        output.sent,
        [] as [eq_network_game::command::EncodedCommand; 0]
    );
    assert!(
        matches!(output.events.as_slice(), [ClientEvent::World(WorldEvent::CastAnswer(eq_network_game::stamp::Admitted {
        session_id: 1,
        event: eq_network_game::spells::CastAnswer::OptionsApplied { request_id: actual, options },
    }))] if *actual == request_id && options.act_while_casting == enabled),
        "{:?}",
        output.events
    );
}

fn refused(
    features: &mut Features,
    world: &mut World,
    command: &ClientCommand,
    admission: u64,
    request_id: u64,
) {
    let output = testing::run(|out| {
        apply_commands_now(std::slice::from_ref(command), features, world, out, true)
    });
    output.result.unwrap();
    assert_eq!(
        output.sent,
        [] as [eq_network_game::command::EncodedCommand; 0]
    );
    assert!(
        matches!(output.events.as_slice(), [
        ClientEvent::World(WorldEvent::CastAnswer(eq_network_game::stamp::Admitted {
            session_id, event: eq_network_game::spells::CastAnswer::OptionsRefused { request_id: actual, reason },
        })), ClientEvent::Diagnostic(_)
    ] if *session_id == admission && *actual == request_id && !reason.is_empty()),
        "{:?}",
        output.events
    );
}

#[test]
fn casting_option_feedback_is_correlated_and_older_stamps_keep_the_installed_choice() {
    let (mut features, mut world) = fixture(false);
    begin(&mut features, &mut world);
    let latest = Instant::now();
    let older = latest.checked_sub(Duration::from_millis(1)).unwrap();
    applied(
        &mut features,
        &mut world,
        &request_at(latest, 11, true),
        11,
        true,
    );
    refused(
        &mut features,
        &mut world,
        &request_at(older, 12, false),
        1,
        12,
    );
    for command in courtesy_rows() {
        assert!(held(&features, &world).conflict(&command).is_none());
    }
    // Two ordered choices created in one host frame are both valid.
    applied(
        &mut features,
        &mut world,
        &request_at(latest, 13, false),
        13,
        false,
    );
    for command in courtesy_rows() {
        assert!(held(&features, &world).conflict(&command).is_some());
    }
    assert!(features
        .holds(&world, Instant::now())
        .iter()
        .any(|(r, _)| *r == Resource::Casting));
}

#[test]
fn casting_option_refusals_keep_the_prior_choice_and_the_request_admission() {
    let (mut features, mut world) = fixture(false);
    begin(&mut features, &mut world);
    applied(&mut features, &mut world, &options(1, true), 1, true);
    refused(&mut features, &mut world, &options(2, false), 2, 1);
    features.gameplay_departures = false;
    refused(&mut features, &mut world, &options(1, false), 1, 1);
    features.gameplay_departures = true;
    *world.admitted.write(&OWNER) = None;
    refused(&mut features, &mut world, &options(1, false), 1, 1);
    *world.admitted.write(&OWNER) = Some(Instant::now());
    for command in courtesy_rows() {
        assert!(held(&features, &world).conflict(&command).is_none());
    }
}

#[test]
fn common_bandage_request_keeps_inventory_checks_without_guessing_input_origin() {
    let bandage = ClientCommand::Skill(Stamp::now(1).on(SkillCommand::Use {
        ability: Ability::BindWound,
        target: None,
        in_liquid: false,
    }));
    assert_eq!(actions::needs(&bandage), [Resource::Inventory]);
    for bard in [false, true] {
        let (mut features, mut world) = fixture(bard);
        begin(&mut features, &mut world);
        for enabled in [false, true] {
            apply(&mut features, &mut world, &options(1, enabled));
            assert!(held(&features, &world).conflict(&bandage).is_none());
            assert!(Held::new(vec![(Resource::PendingCast, "pending")])
                .conflict(&bandage)
                .is_none());
            assert_eq!(
                Held::new(vec![(Resource::Inventory, "inventory")]).conflict(&bandage),
                Some("inventory")
            );
        }
    }
}
