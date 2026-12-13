use super::*;
use crate::world::Capability;
use eq_network_game::movement::MotionCommand;
use eq_network_game::{command::PostureCommand, stamp::Stamp};
use eq_network_game::{
    command::titanium_camp,
    food::AutoEat,
    request::{Request, Sender},
};

/// A player with a spawn.
const SENDER: Sender<'static> = Sender {
    name: "Tester",
    spawn_id: Some(7),
};

/// A server type that implements nothing but the wire it speaks.
struct Empty;

impl ServerType for Empty {
    fn wire(&self) -> &'static dyn Wire {
        &Titanium
    }
}

#[test]
fn aa_facts_are_read_on_every_titanium_session_and_requests_listed_only_locally() {
    let mut setup = Setup::new("Tester", AutoEat::default());
    // The air counter needs the facts on every Titanium server (6.491);
    // TAKP reads them only locally, and Quarm and RoF2 not at all.
    for local_only in [false, true] {
        setup.local_only = local_only;
        for protocol in [ServerProtocol::EqEmu, ServerProtocol::Project1999] {
            assert!(
                server_type(protocol).environmental_aa(&setup).is_some(),
                "{protocol:?} local {local_only}"
            );
        }
        assert_eq!(Takp.environmental_aa(&setup).is_some(), local_only);
        for protocol in [ServerProtocol::Quarm, ServerProtocol::EqEmuRof2] {
            assert!(server_type(protocol).environmental_aa(&setup).is_none());
        }
    }
    // The AA requests share the facts' gate (6.581): listed only on
    // local `EQEmu` and local TAKP, never on public sessions, P99,
    // Quarm or RoF2, local or not.
    for local_only in [false, true] {
        setup.local_only = local_only;
        for protocol in [
            ServerProtocol::EqEmu,
            ServerProtocol::Project1999,
            ServerProtocol::Takp,
            ServerProtocol::Quarm,
            ServerProtocol::EqEmuRof2,
        ] {
            let lists = server_type(protocol)
                .features(&setup)
                .iter()
                .flat_map(|provided| provided.feature.capabilities())
                .any(|capability| capability == Capability::AlternateAdvancement);
            let expected =
                local_only && matches!(protocol, ServerProtocol::EqEmu | ServerProtocol::Takp);
            assert_eq!(lists, expected, "{protocol:?} local {local_only}");
        }
    }
}

/// The hazards a server type's policy takes reports of, with the
/// session on the local network or not.
fn hazard_capabilities(protocol: ServerProtocol, local_only: bool) -> Vec<Capability> {
    let mut setup = Setup::new("Tester", AutoEat::default());
    setup.local_only = local_only;
    server_type(protocol)
        .hazards(&setup)
        .map(|provided| provided.feature.capabilities())
        .unwrap_or_default()
}

#[test]
fn every_titanium_server_takes_falls_drowning_and_lava_as_the_program_reports_them() {
    for local_only in [false, true] {
        for protocol in [ServerProtocol::EqEmu, ServerProtocol::Project1999] {
            assert_eq!(
                hazard_capabilities(protocol, local_only),
                [
                    Capability::EnvironmentalDamage,
                    Capability::Drowning,
                    Capability::LavaHeat,
                    Capability::ColdWater
                ],
                "{protocol:?} local {local_only}"
            );
        }
        // The Mac-era program's liquid reports are not read.
        for protocol in [ServerProtocol::Quarm, ServerProtocol::Takp] {
            assert_eq!(
                hazard_capabilities(protocol, local_only),
                [Capability::EnvironmentalDamage],
                "{protocol:?} local {local_only}"
            );
        }
    }
}

#[test]
fn only_verified_titanium_policies_enable_own_stun_interpretation() {
    let setup = Setup::new("Tester", AutoEat::default());
    for protocol in [ServerProtocol::Project1999, ServerProtocol::EqEmu] {
        assert!(server_type(protocol).control(&setup).is_some());
    }
    for protocol in [ServerProtocol::Takp, ServerProtocol::Quarm] {
        assert!(server_type(protocol).control(&setup).is_none());
    }
    assert!(Empty.control(&setup).is_none());
}

/// What a server type's features let the player do, each once: what it
/// offers, or else what it leaves to the player.
fn listed(server: &dyn ServerType, choices: bool) -> Vec<Capability> {
    let setup = Setup::new("Tester", AutoEat::default());
    let mut capabilities: Vec<_> = server
        .features(&setup)
        .iter()
        .filter(|provided| provided.choice == choices)
        .flat_map(|provided| provided.feature.capabilities())
        .collect();
    capabilities.sort_unstable();
    capabilities.dedup();
    capabilities
}

/// What a server type offers, each once.
fn offers(server: &dyn ServerType) -> Vec<Capability> {
    listed(server, false)
}

#[test]
fn only_stock_eqemu_keeps_a_task_journal() {
    use crate::client::ServerProtocol;
    let setup = Setup::new("Tester", AutoEat::default());
    for protocol in [
        ServerProtocol::Project1999,
        ServerProtocol::EqEmu,
        ServerProtocol::Quarm,
        ServerProtocol::Takp,
        ServerProtocol::EqEmuRof2,
    ] {
        let keeps = match protocol {
            ServerProtocol::EqEmu => true,
            ServerProtocol::Project1999
            | ServerProtocol::Quarm
            | ServerProtocol::Takp
            | ServerProtocol::EqEmuRof2 => false,
        };
        assert_eq!(
            server_type(protocol).journal(&setup).is_some(),
            keeps,
            "{protocol:?}"
        );
    }
}

#[test]
fn only_a_local_stock_eqemu_session_takes_task_requests() {
    use crate::client::ServerProtocol;
    use crate::world::Capability;
    let mut setup = Setup::new("Tester", AutoEat::default());
    for local in [false, true] {
        setup.local_only = local;
        for protocol in [
            ServerProtocol::Project1999,
            ServerProtocol::EqEmu,
            ServerProtocol::Quarm,
            ServerProtocol::Takp,
            ServerProtocol::EqEmuRof2,
        ] {
            let takes = match protocol {
                ServerProtocol::EqEmu => local,
                ServerProtocol::Project1999
                | ServerProtocol::Quarm
                | ServerProtocol::Takp
                | ServerProtocol::EqEmuRof2 => false,
            };
            let offered = server_type(protocol)
                .journal(&setup)
                .is_some_and(|journal| journal.feature.capabilities().contains(&Capability::Tasks));
            assert_eq!(offered, takes, "{protocol:?} local {local}");
        }
    }
}

#[test]
fn deletion_is_explicit_for_each_checked_native_generation() {
    use crate::client::ServerProtocol;
    use eq_network_game::deletion::Rules;
    for (protocol, expected) in [
        (ServerProtocol::Project1999, Rules::Titanium),
        (ServerProtocol::EqEmu, Rules::Titanium),
        (ServerProtocol::Takp, Rules::EqMac),
        (ServerProtocol::Quarm, Rules::EqMac),
    ] {
        assert_eq!(server_type(protocol).deletion(), Some(expected));
    }
}

#[test]
fn a_new_server_type_starts_with_every_feature_off() {
    let empty: &dyn ServerType = &Empty;
    let setup = Setup::new("Tester", AutoEat::default());
    assert!(empty.features(&setup).is_empty());
    assert_eq!(empty.inventory_move_rules(), None);
    assert!(!empty.consider_npcs_by_level());
    assert!(empty.protect(&[0; 464]).unwrap().is_none());
    assert!((empty.profile_turn() - 512.0).abs() < f32::EPSILON);
    assert!(!empty.start_choice());
    assert!(empty.creation().is_none());
    assert!(empty.deletion().is_none());
    assert_eq!(empty.spell_landing_flag(), None);
}

#[test]
fn the_rof2_placeholder_offers_nothing_on_the_refusing_wire() {
    let rof2 = server_type(ServerProtocol::EqEmuRof2);
    assert_eq!(rof2.wire().dialect(), eq_network_game::GameDialect::Rof2);
    let mut setup = Setup::new("Tester", AutoEat::default());
    assert!(rof2.features(&setup).is_empty());
    setup.local_only = true;
    assert!(rof2.features(&setup).is_empty());
    assert_eq!(rof2.inventory_move_rules(), None);
    assert_eq!(rof2.titanium_chat_link_expansion(), None);
    assert!(!rof2.consider_npcs_by_level());
    assert!(rof2.protect(&[0; 464]).unwrap().is_none());
    assert!(!rof2.start_choice());
    assert!(!rof2.offers_gameplay_departures());
    assert!((rof2.profile_turn() - 512.0).abs() < f32::EPSILON);
    assert!(rof2.creation().is_none());
    assert!(rof2.deletion().is_none());
    assert_eq!(rof2.spell_landing_flag(), None);
}

#[test]
fn only_eqemu_budgets_titanium_chat_link_expansion() {
    for (protocol, expected) in [
        (ServerProtocol::Project1999, None),
        (ServerProtocol::EqEmu, Some(LinkExpansion::EQEMU_TITANIUM)),
        (ServerProtocol::Quarm, None),
        (ServerProtocol::Takp, None),
    ] {
        assert_eq!(
            super::super::titanium_chat_link_expansion(protocol),
            expected
        );
    }
    assert!(LinkExpansion::EQEMU_TITANIUM.fits(4095 - 22, 2));
    assert!(!LinkExpansion::EQEMU_TITANIUM.fits(4095 - 21, 2));
}

#[test]
fn every_current_consider_policy_uses_the_received_color() {
    for protocol in [
        ServerProtocol::Project1999,
        ServerProtocol::EqEmu,
        ServerProtocol::Quarm,
        ServerProtocol::Takp,
    ] {
        assert!(!super::super::consider_npcs_by_level(protocol));
    }
}

#[test]
fn host_inventory_rules_come_from_the_policy_that_constructs_the_worker() {
    for (protocol, rules) in [
        (ServerProtocol::Project1999, MoveRules::EqEmu),
        (ServerProtocol::EqEmu, MoveRules::EqEmu),
        (ServerProtocol::Takp, MoveRules::Takp),
        (ServerProtocol::Quarm, MoveRules::Quarm),
    ] {
        assert_eq!(super::super::inventory_move_rules(protocol), Some(rules));
        assert!(
            server_type(protocol)
                .inventory(&Setup::new("Synthetic", AutoEat::default()))
                .is_some()
        );
    }
}

#[test]
fn eqmac_item_decoding_uses_the_server_policy_and_keeps_raw_restrictions() {
    use eq_network_game::{
        inventory::{EqMacStackFlag, InventoryUpdate},
        message::{Message, Part},
        world::WorldEvent,
    };

    let mut record = vec![0; 360];
    record[..14].copy_from_slice(b"Synthetic item");
    record[175] = 1;
    record[176] = 1;
    record[180..182].copy_from_slice(&42u16.to_le_bytes());
    record[184..186].copy_from_slice(&22u16.to_le_bytes());
    record[246] = 20;
    record[253] = 14;
    record[278] = 7;
    for (flag, raw_flag, quarm_stack) in [
        (0, EqMacStackFlag::Unstackable, None),
        (1, EqMacStackFlag::Stackable, Some(7)),
        (3, EqMacStackFlag::Effect, None),
        (2, EqMacStackFlag::Unknown(2), None),
    ] {
        record[276] = flag;
        for gm_flag in [0i8, -1, 42] {
            record[247] = gm_flag.to_le_bytes()[0];
            for (protocol, rules, stack) in [
                (ServerProtocol::Takp, ItemRules::Takp, Some(7)),
                (ServerProtocol::Quarm, ItemRules::Quarm, quarm_stack),
            ] {
                let server = server_type(protocol);
                assert_eq!(server.item_rules(), rules);
                assert_eq!(server.wire().dialect(), GameDialect::EqMac);
                let messages = server.wire().messages(0x3140, &record, server.item_rules());
                let [Message::Event(WorldEvent::Inventory(InventoryUpdate::Set(items)))] =
                    messages.as_slice()
                else {
                    panic!("{messages:?}")
                };
                assert_eq!(items[0].stack_count, stack);
                assert_eq!(items[0].charges, if stack.is_some() { 0 } else { 7 });
                assert_eq!(items[0].rules.stack_size, 20);
                let raw = items[0].rules.eqmac.unwrap();
                assert_eq!(raw.stack_flag, raw_flag);
                assert_eq!(raw.gm_flag, gm_flag);
                assert!(matches!(
                    server
                        .wire()
                        .messages(0x3140, &record[..359], server.item_rules())[..],
                    [Message::Unreadable {
                        part: Part::Inventory,
                        ..
                    }]
                ));
            }
        }
    }
}

#[test]
fn the_titanium_servers_offer_melody() {
    for protocol in [
        ServerProtocol::Project1999,
        ServerProtocol::EqEmu,
        ServerProtocol::Quarm,
        ServerProtocol::Takp,
    ] {
        assert_eq!(
            offers(server_type(protocol)).contains(&Capability::Melody),
            matches!(
                protocol,
                ServerProtocol::EqEmu | ServerProtocol::Project1999
            ),
            "{protocol:?}"
        );
    }
}

#[test]
fn the_titanium_song_rules_bring_the_bard_refresh_timers() {
    for protocol in [
        ServerProtocol::Project1999,
        ServerProtocol::EqEmu,
        ServerProtocol::Quarm,
        ServerProtocol::Takp,
    ] {
        assert_eq!(
            offers(server_type(protocol)).contains(&Capability::BardRefreshTimers),
            matches!(
                protocol,
                ServerProtocol::EqEmu | ServerProtocol::Project1999
            ),
            "{protocol:?}"
        );
    }
}

#[test]
fn the_titanium_servers_offer_the_bard_stop_request() {
    for protocol in [
        ServerProtocol::Project1999,
        ServerProtocol::EqEmu,
        ServerProtocol::Quarm,
        ServerProtocol::Takp,
    ] {
        assert_eq!(
            offers(server_type(protocol)).contains(&Capability::StoppingSongs),
            matches!(
                protocol,
                ServerProtocol::EqEmu | ServerProtocol::Project1999
            )
        );
    }
}

#[test]
fn each_server_says_which_spell_action_is_a_landing_once_checked() {
    assert_eq!(
        server_type(ServerProtocol::EqEmu).spell_landing_flag(),
        Some(4)
    );
    // TAKP and Quarm send flag 0 as a spell lands, to everyone near, and
    // flag 4 to the target and caster once it takes hold.
    for protocol in [ServerProtocol::Quarm, ServerProtocol::Takp] {
        assert_eq!(server_type(protocol).spell_landing_flag(), Some(0));
    }
    // P99 waits for its own evidence.
    assert_eq!(
        server_type(ServerProtocol::Project1999).spell_landing_flag(),
        None
    );
}

#[test]
fn eqmac_servers_provide_the_features_built_for_them() {
    // Quarm shares TAKP's movement, falls, jumps, zone handoff and
    // posture/camp lifecycle, abilities, casting, basic spellbook and
    // personal inventory actions, and, each from its own handlers, its
    // giving, groups, listing and translocate (6.576); both search the
    // Bazaar from source (6.580), and each answers `/who all` and friends
    // from its own handlers (6.583), and rolls, assists and splits the
    // same way (6.585), corpses (6.591), pets (6.595), and resurrection and
    // sacrifice answers (6.596), training (6.597), tradeskills and
    // world containers (6.598), `/disc` and `/shield` (6.603), and emotes,
    // yells, buff cancels, book edits, surnames, petitions and bug reports
    // (6.604), inspection answers from the program's own reply
    // (6.621), and the program's duel (6.622). Other features await
    // their own evidence.
    let setup = Setup::new("Tester", AutoEat::default());
    let quarm = server_type(ServerProtocol::Quarm);
    assert_eq!(quarm.features(&setup).len(), 37);
    assert_eq!(
        offers(quarm),
        [
            Capability::Casting,
            Capability::Spellbook,
            Capability::Inventory,
            Capability::Trading,
            Capability::Giving,
            Capability::Moving,
            Capability::Falling,
            Capability::Targeting,
            Capability::Combat,
            Capability::Looting,
            Capability::Talking,
            Capability::Camping,
            Capability::Doors,
            Capability::GroundItems,
            Capability::Zoning,
            Capability::Abilities,
            Capability::Who,
            Capability::Corpses,
            Capability::Pets,
            Capability::Training,
            Capability::Resurrection,
            Capability::Reading,
            Capability::Tradeskills,
            Capability::DeletingSpells,
            Capability::MovingSpells,
            Capability::Grouping,
            Capability::Listing,
            Capability::Rolling,
            Capability::Emoting,
            Capability::Assisting,
            Capability::EnvironmentalDamage,
            Capability::Sacrifice,
            Capability::Translocate,
            Capability::Jumping,
            Capability::Posture,
            Capability::Meals,
            Capability::WorldContainers,
            Capability::CancellingBuffs,
            Capability::UsingDisciplines,
            Capability::FriendsWho,
            Capability::Splitting,
            Capability::Yelling,
            Capability::ApplyingPoison,
            Capability::Dueling,
            Capability::Surnaming,
            Capability::Petitioning,
            Capability::ReportingBugs,
            Capability::Shielding,
            Capability::BazaarSearching,
            Capability::DisciplineReuse,
            Capability::InspectAnswer,
            Capability::DecliningDuels,
        ]
    );
    let takp = server_type(ServerProtocol::Takp);
    assert_eq!(takp.features(&setup).len(), 39);
    // TAKP offers what Quarm does, and the bleed-out report after the
    // environmental damage.
    let mut expected = offers(quarm);
    let at = expected
        .iter()
        .position(|offered| *offered == Capability::EnvironmentalDamage)
        .unwrap();
    expected.insert(at + 1, Capability::BleedingOut);
    assert_eq!(offers(takp), expected);
    for server in [quarm, takp] {
        assert_eq!(
            server.wire().encode(&Request::Camp, SENDER).unwrap(),
            eq_network_game::quarm::camp()
        );
        assert!(server.protect(&[0; 464]).unwrap().is_none());
        assert!(!server.start_choice());
    }
}

#[test]
fn each_server_type_creates_characters_in_its_generation_or_not_at_all() {
    let character = eq_network_game::creation::NewCharacter::with_points_in(
        "Testcleric",
        (1, 2, 0),
        (212, 2),
        4,
    )
    .unwrap();
    let approval = |protocol| {
        server_type(protocol)
            .creation()
            .map(|creation| creation.approval(&character).unwrap().opcode)
    };
    let titanium = Some(eq_network_game::creation::APPROVE_NAME_OPCODE);
    assert_eq!(approval(ServerProtocol::Project1999), titanium);
    assert_eq!(approval(ServerProtocol::EqEmu), titanium);
    assert_eq!(
        approval(ServerProtocol::Takp),
        Some(eq_network_game::creation::EQMAC_APPROVE_NAME_OPCODE)
    );
    assert_eq!(
        approval(ServerProtocol::Quarm),
        Some(eq_network_game::creation::EQMAC_APPROVE_NAME_OPCODE)
    );
}

#[test]
fn p99_plays_on_its_own_worlds_and_the_test_world_while_the_rest_play_on_any() {
    let p99 = server_type(ServerProtocol::Project1999);
    for world in [
        "Project 1999: Green (Velious, PvE)",
        "Project 1999: Blue (Velious, PvE)",
        "Project 1999: Red (Velious, PvP)",
        "PROJECT 1999: A new color",
        "An Interesting Hole",
        "an interesting hole II",
    ] {
        assert!(p99.plays_on(world), "{world}");
    }
    for world in [
        "Example EQEmu Server",
        "Not Project 1999",
        " Project 1999: Green",
        "A Hole",
        "",
    ] {
        assert!(!p99.plays_on(world), "{world}");
    }
    for protocol in [
        ServerProtocol::EqEmu,
        ServerProtocol::Quarm,
        ServerProtocol::Takp,
    ] {
        let server = server_type(protocol);
        for world in ["Example EQEmu Server", "Project 1999: Green", ""] {
            assert!(server.plays_on(world), "{protocol:?} {world}");
        }
    }
}

#[test]
fn p99_protects_and_halves_saved_headings_while_eqemu_takes_falls() {
    let p99 = server_type(ServerProtocol::Project1999);
    assert_eq!(
        p99.wire().encode(&Request::Camp, SENDER).unwrap(),
        titanium_camp()
    );
    assert!(p99.protect(&[0; 464]).unwrap().is_some());
    assert!(p99.protect(&[0; 10]).is_err());
    assert!((p99.profile_turn() - 256.0).abs() < f32::EPSILON);
    assert!(!p99.start_choice());
    // Falls and jumps follow the Titanium program; recorded P99 jump
    // notices use the same opcode and empty body.
    assert!(offers(p99).contains(&Capability::Falling));
    assert!(offers(p99).contains(&Capability::EnvironmentalDamage));
    assert!(offers(p99).contains(&Capability::Jumping));
    let eqemu = server_type(ServerProtocol::EqEmu);
    assert_eq!(
        eqemu.wire().encode(&Request::Camp, SENDER).unwrap(),
        titanium_camp()
    );
    assert!(eqemu.protect(&[0; 464]).unwrap().is_none());
    assert!((eqemu.profile_turn() - 512.0).abs() < f32::EPSILON);
    assert!(eqemu.start_choice());
    assert!(offers(eqemu).contains(&Capability::Falling));
}

#[test]
fn p99_jump_uses_the_recorded_notice_only_after_motion_admission() {
    use super::super::{
        ClientCommand,
        feature::{World, testing},
    };
    use std::time::Instant;
    let server = server_type(ServerProtocol::Project1999);
    let mut feature = server
        .motion(&Setup::new("Tester", AutoEat::default()))
        .unwrap()
        .feature;
    let mut world = World::new(5);
    let jump = ClientCommand::Posture(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(PostureCommand::Jump {
            posture: eq_network_game::command::JumpPosture::Keep,
        }),
    );
    let before = testing::run(|out| feature.handle(&jump, &mut world, out));
    before.result.unwrap();
    assert_eq!(
        before.sent,
        Vec::<eq_network_game::command::EncodedCommand>::new()
    );
    *world.own_spawn = Some(7);
    let mut player = testing::player(7);
    player.run_speed = 0.7;
    player.walk_speed = 0.46;
    world.player.admit(player);
    *world.admitted = Some(Instant::now());
    testing::run(|out| feature.admitted(&mut world, out))
        .result
        .unwrap();
    let report = ClientCommand::Motion(Stamp::now(5).on(MotionCommand::SpeedInputs {
        revision: 1,
        report_id: 1,
        state: eq_network_game::movement::SpeedInputState::Ready(
            eq_network_game::movement::SpeedInputs {
                eqmac_fatigue: None,
                rate: 0,
                weight: 0,
                capacity: 100,
            },
        ),
    }));
    testing::run(|out| feature.handle(&report, &mut world, out))
        .result
        .unwrap();
    let sent = testing::run(|out| feature.handle(&jump, &mut world, out));
    sent.result.unwrap();
    assert_eq!(sent.sent.len(), 1);
    // Literal capture-derived framing; no recorded payload or identity.
    assert_eq!(sent.sent[0].opcode, 0x0797);
    assert_eq!(sent.sent[0].body, Vec::<u8>::new());
    assert_eq!(
        sent.unreliable,
        Vec::<eq_network_game::command::EncodedCommand>::new()
    );
}

#[test]
fn character_looks_are_kept_only_where_the_list_is_checked_to_carry_them() {
    use eq_network_game::GameDialect;
    let listed = |protocol| server_type(protocol).character_preview();
    assert!(listed(ServerProtocol::EqEmu));
    assert!(listed(ServerProtocol::Takp));
    assert!(listed(ServerProtocol::Project1999));
    assert!(listed(ServerProtocol::Quarm));
    assert!(!Empty.character_preview());
    let mut body = vec![0; 1620];
    body[..7].copy_from_slice(b"Example");
    body[640] = 30;
    body[660..662].copy_from_slice(&330u16.to_le_bytes());
    for protocol in [ServerProtocol::Takp, ServerProtocol::Quarm] {
        let entries = super::super::world::character_list_unheard(
            server_type(protocol),
            GameDialect::EqMac,
            &body,
        )
        .unwrap();
        assert_eq!(entries[0].level, Some(30), "{protocol:?}");
        assert_eq!(
            entries[0].look.map(|look| look.race),
            Some(330),
            "{protocol:?}"
        );
    }
}

#[test]
fn public_previews_keep_equipment_and_sparse_slots_without_relaxing_validation() {
    // Independent wire offsets: Titanium's name/race arrays and Quarm's
    // common CharacterSelect_Struct. Only synthetic names and values.
    for (protocol, dialect, size, name, level, zone, race, width, gear, tint, primary) in [
        (
            ServerProtocol::Project1999,
            GameDialect::Titanium,
            1704,
            1024,
            1694,
            964,
            0,
            4,
            420,
            40,
            912,
        ),
        (
            ServerProtocol::Quarm,
            GameDialect::EqMac,
            1620,
            0,
            640,
            680,
            660,
            2,
            740,
            1100,
            1480,
        ),
    ] {
        let mut body = vec![0; size];
        let slot = 3;
        body[name + slot * 64..name + slot * 64 + 7].copy_from_slice(b"Example");
        body[level + slot] = 17;
        body[zone + slot * 4..zone + slot * 4 + 4].copy_from_slice(&22u32.to_le_bytes());
        body[race + slot * width..race + (slot + 1) * width]
            .copy_from_slice(&128u32.to_le_bytes()[..width]);
        body[gear + (slot * 9 + 1) * 4..gear + (slot * 9 + 2) * 4]
            .copy_from_slice(&2u32.to_le_bytes());
        body[tint + (slot * 9 + 1) * 4..tint + (slot * 9 + 2) * 4]
            .copy_from_slice(&[0x10, 0x20, 0xc0, 0xff]);
        body[primary + slot * 4..primary + (slot + 1) * 4].copy_from_slice(&240u32.to_le_bytes());
        let read = |body: &[u8]| {
            super::super::world::character_list_unheard(server_type(protocol), dialect, body)
        };
        let entries = read(&body).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(
            (entries[0].slot, entries[0].level, entries[0].zone_id),
            (3, Some(17), Some(22))
        );
        let look = entries[0].look.unwrap();
        assert_eq!(look.race, 128);
        assert_eq!(look.appearance.materials[1], 2);
        assert_eq!(look.appearance.materials[7], 240);
        assert_eq!(look.appearance.tints[1], Some([0xc0, 0x20, 0x10]));
        assert!(read(&body[..size - 1]).is_err());
        body[name..name + 7].copy_from_slice(b"example");
        assert!(read(&body).is_err(), "duplicate names remain invalid");
    }
}

#[test]
fn p99_and_eqemu_provide_every_feature_one_each() {
    // The map, deleting spells, merchants' offers, raids and the
    // server's tick are offered on EQEmu alone. P99 takes falls' damage by
    // the Titanium program (6.332); only EQEmu waits for the answer to the end of
    // hiding; only EQEmu answers sacrifices, read from its source and not
    // yet checked live; only EQEmu takes the show-helm option; and only
    // EQEmu lists petitions and bug reports (6.511) and titles (6.516),
    // and keeps a task journal (6.546). Both tell the profile's bandolier
    // sets and belt (6.559).
    // Both Titanium policies retain the verified own-player stun timer,
    // and both read the AA facts the air counter needs (6.491).
    for (protocol, count) in [
        (ServerProtocol::Project1999, 40),
        (ServerProtocol::EqEmu, 55),
    ] {
        let server = server_type(protocol);
        let setup = Setup::new("Tester", AutoEat::default());
        assert_eq!(server.features(&setup).len(), count, "{protocol:?}");
    }
    for capability in [
        Capability::Sacrifice,
        Capability::Map,
        Capability::DeletingSpells,
        Capability::MerchantOffers,
        Capability::Raiding,
        Capability::ServerTicks,
        Capability::ShowingHelm,
        Capability::BoatControl,
        Capability::Petitioning,
        Capability::ReportingBugs,
        Capability::SendingFeedback,
        Capability::LookingForGroup,
    ] {
        assert!(!offers(server_type(ServerProtocol::Project1999)).contains(&capability));
        assert!(offers(server_type(ServerProtocol::EqEmu)).contains(&capability));
    }
    assert!(offers(server_type(ServerProtocol::Project1999)).contains(&Capability::Grouping));
    // Both Titanium providers offer the contacts, guild, coin-sharing,
    // tracking and boat-riding requests the program sends.
    for protocol in [ServerProtocol::Project1999, ServerProtocol::EqEmu] {
        let capabilities = offers(server_type(protocol));
        for capability in [
            Capability::FriendsWho,
            Capability::GuildRoster,
            Capability::GuildManagement,
            Capability::BankerChange,
            Capability::Splitting,
            Capability::Tracking,
            Capability::BoatRiding,
        ] {
            assert!(
                capabilities.contains(&capability),
                "{protocol:?} {capability:?}"
            );
        }
    }
    // Both Titanium providers offer the ordinary social commands.
    for protocol in [ServerProtocol::Project1999, ServerProtocol::EqEmu] {
        let capabilities = offers(server_type(protocol));
        for capability in [
            Capability::Listing,
            Capability::Rolling,
            Capability::Emoting,
            Capability::Assisting,
            Capability::MovingSpells,
            Capability::Reading,
            Capability::Training,
            Capability::Resurrection,
            Capability::Translocate,
            Capability::Tradeskills,
            Capability::WorldContainers,
            Capability::ServerDialogs,
            Capability::PlayerInspection,
        ] {
            assert!(
                capabilities.contains(&capability),
                "{protocol:?} {capability:?}"
            );
        }
    }
}

#[test]
fn only_eqemu_lists_the_title_list_and_choice() {
    assert!(offers(server_type(ServerProtocol::EqEmu)).contains(&Capability::Titling));
    for protocol in [
        ServerProtocol::Project1999,
        ServerProtocol::Quarm,
        ServerProtocol::Takp,
        ServerProtocol::EqEmuRof2,
    ] {
        assert!(
            !offers(server_type(protocol)).contains(&Capability::Titling),
            "{protocol:?}"
        );
    }
}

#[test]
fn only_the_mac_era_servers_offer_the_bazaar_search_from_source() {
    // TAKP and Quarm from their source (6.580); stock EQEmu once its
    // local live row passes (6.550a); P99's era has no Bazaar.
    for (protocol, offered) in [
        (ServerProtocol::EqEmu, false),
        (ServerProtocol::Project1999, false),
        (ServerProtocol::Quarm, true),
        (ServerProtocol::Takp, true),
        (ServerProtocol::EqEmuRof2, false),
    ] {
        assert_eq!(
            offers(server_type(protocol)).contains(&Capability::BazaarSearching),
            offered,
            "{protocol:?}"
        );
    }
    for bazaar in [
        super::super::bazaar::Bazaar::titanium(),
        super::super::bazaar::Bazaar::eqmac(),
    ] {
        assert_eq!(bazaar.capabilities(), [Capability::BazaarSearching]);
    }
}

#[test]
fn only_local_titanium_eqemu_adds_the_staged_read_only_search() {
    let mut setup = Setup::new("Tester", AutoEat::default());
    for local_only in [false, true] {
        setup.local_only = local_only;
        for (protocol, expected) in [
            (ServerProtocol::EqEmu, local_only),
            (ServerProtocol::Project1999, false),
            (ServerProtocol::EqEmuRof2, false),
            (ServerProtocol::Quarm, true),
            (ServerProtocol::Takp, true),
        ] {
            let server = server_type(protocol);
            let search = server.bazaar(&setup);
            assert_eq!(
                search.is_some(),
                expected,
                "{protocol:?} local {local_only}"
            );
            if let Some(search) = search {
                assert!(!search.choice);
                assert_eq!(search.feature.capabilities(), [Capability::BazaarSearching]);
            }
            assert!(server.trader_browsing(&setup).is_none());
        }
    }
}

#[test]
fn no_server_offers_trader_browsing_before_its_live_row() {
    // Built and tested from source (6.558); stock EQEmu offers it once
    // the local live row passes.
    for protocol in [
        ServerProtocol::EqEmu,
        ServerProtocol::Project1999,
        ServerProtocol::Quarm,
        ServerProtocol::Takp,
        ServerProtocol::EqEmuRof2,
    ] {
        assert!(
            !offers(server_type(protocol)).contains(&Capability::BazaarBrowsing),
            "{protocol:?}"
        );
    }
    assert_eq!(
        super::super::bazaar::Browsing::default().capabilities(),
        [Capability::BazaarBrowsing]
    );
}

#[test]
fn no_server_offers_the_bandoliers_sets_or_belt_before_their_live_rows() {
    // Built and tested from source (6.564, 6.566, 6.568); stock EQEmu offers each once
    // its local live rows pass, and P99 never does.
    for protocol in [
        ServerProtocol::EqEmu,
        ServerProtocol::Project1999,
        ServerProtocol::Quarm,
        ServerProtocol::Takp,
        ServerProtocol::EqEmuRof2,
    ] {
        let offered = offers(server_type(protocol));
        assert!(
            !offered.contains(&Capability::Bandoliers)
                && !offered.contains(&Capability::PotionBelt)
                && !offered.contains(&Capability::BandolierSwap)
                && !offered.contains(&Capability::UsingPotionBelt),
            "{protocol:?}"
        );
    }
}

#[test]
fn eqemu_and_the_mac_servers_list_the_surname_request() {
    // A surname stays for good, or days: EQEmu after its own live check
    // (6.507), and TAKP and Quarm from their own handlers (6.604 E5,
    // source-derived). P99 needs an attended run.
    for protocol in [
        ServerProtocol::EqEmu,
        ServerProtocol::Quarm,
        ServerProtocol::Takp,
    ] {
        assert!(
            offers(server_type(protocol)).contains(&Capability::Surnaming),
            "{protocol:?}"
        );
    }
    for protocol in [ServerProtocol::Project1999, ServerProtocol::EqEmuRof2] {
        assert!(
            !offers(server_type(protocol)).contains(&Capability::Surnaming),
            "{protocol:?}"
        );
    }
}

#[test]
fn eqemu_takp_and_quarm_list_shielding_from_their_own_source() {
    // `EQEmu` from its source (6.517), TAKP and Quarm from theirs
    // (6.603 G2): P99 waits for an attended run, and RoF2 for its own
    // wire.
    for protocol in [
        ServerProtocol::EqEmu,
        ServerProtocol::Quarm,
        ServerProtocol::Takp,
    ] {
        assert!(
            offers(server_type(protocol)).contains(&Capability::Shielding),
            "{protocol:?}"
        );
    }
    for protocol in [ServerProtocol::Project1999, ServerProtocol::EqEmuRof2] {
        assert!(
            !offers(server_type(protocol)).contains(&Capability::Shielding),
            "{protocol:?}"
        );
    }
}

#[test]
fn only_eqemu_lists_destroying_coins() {
    // `EQEmu`'s `Client::OPMoveCoin` takes slot -1 as destroyed, read
    // from its source (6.512). P99's server source isn't open, so it
    // waits for an attended check; TAKP's encoder is built but its server
    // type waits for its own live check, Quarm's source wasn't read, and
    // RoF2's send is inferred (6.489).
    assert!(offers(server_type(ServerProtocol::EqEmu)).contains(&Capability::DestroyingCoins));
    for protocol in [
        ServerProtocol::Project1999,
        ServerProtocol::Quarm,
        ServerProtocol::Takp,
        ServerProtocol::EqEmuRof2,
    ] {
        assert!(
            !offers(server_type(protocol)).contains(&Capability::DestroyingCoins),
            "{protocol:?}"
        );
    }
}

#[test]
fn only_eqemu_answers_the_end_of_hiding() {
    // EQEmu keeps the player hidden until the client answers; P99's
    // answer waits for a live check there, and TAKP and Quarm end the
    // hiding themselves.
    let setup = Setup::new("Tester", AutoEat::default());
    for protocol in [
        ServerProtocol::Project1999,
        ServerProtocol::Quarm,
        ServerProtocol::Takp,
    ] {
        assert!(
            server_type(protocol).hide_answer(&setup).is_none(),
            "{protocol:?}"
        );
    }
    assert!(
        server_type(ServerProtocol::EqEmu)
            .hide_answer(&setup)
            .is_some()
    );
}

#[test]
fn only_p99_has_been_watched_taking_the_machines_weekly_account() {
    // The report was read off the wire on P99 (2026-10-30), record and
    // stamp together; the same gatherer sits in the program `EQEmu`
    // worlds take, but no report has been watched leaving for them, so
    // they keep the silent default until one is. Neither EQMac type
    // ever showed it under wine either.
    assert!(server_type(ServerProtocol::Project1999).sends_system_info());
    for protocol in [
        ServerProtocol::EqEmu,
        ServerProtocol::Quarm,
        ServerProtocol::Takp,
    ] {
        assert!(
            !server_type(protocol).sends_system_info(),
            "{protocol:?} lists a send nobody has watched"
        );
    }
}

#[test]
fn only_p99_offers_the_opt_in_list_presence_reply() {
    assert!(server_type(ServerProtocol::Project1999).answers_list_polls());
    for protocol in [
        ServerProtocol::EqEmu,
        ServerProtocol::Quarm,
        ServerProtocol::Takp,
    ] {
        assert!(
            !server_type(protocol).answers_list_polls(),
            "{protocol:?} offers a P99-only list reply"
        );
    }
}

#[test]
fn every_checked_server_type_offers_the_explicit_gameplay_departures_for_testing() {
    for protocol in [
        ServerProtocol::EqEmu,
        ServerProtocol::Project1999,
        ServerProtocol::Quarm,
        ServerProtocol::Takp,
    ] {
        assert!(
            server_type(protocol).offers_gameplay_departures(),
            "{protocol:?} withholds the gameplay departures the owner is testing"
        );
    }
}

#[test]
fn only_takp_takes_the_clients_report_of_a_bleed_out() {
    // Titanium's servers announce the player's death themselves, and
    // Quarm's is not checked yet.
    for protocol in [
        ServerProtocol::Project1999,
        ServerProtocol::EqEmu,
        ServerProtocol::Quarm,
    ] {
        assert!(!offers(server_type(protocol)).contains(&Capability::BleedingOut));
    }
    assert!(offers(server_type(ServerProtocol::Takp)).contains(&Capability::BleedingOut));
}

#[test]
fn p99_leaves_the_map_to_the_player_where_eqemu_offers_it() {
    let p99 = server_type(ServerProtocol::Project1999);
    assert_eq!(listed(p99, true), [Capability::Map]);
    assert!(!offers(p99).contains(&Capability::Map));
    let eqemu = server_type(ServerProtocol::EqEmu);
    assert!(offers(eqemu).contains(&Capability::Map));
    // Every other server type leaves nothing to the player.
    for server in [
        eqemu,
        server_type(ServerProtocol::Quarm),
        server_type(ServerProtocol::Takp),
        &Empty,
    ] {
        assert_eq!(listed(server, true), Vec::<Capability>::new());
    }
}

#[test]
fn only_spawn_packets_are_decrypted_with_the_session_key() {
    let shield = WorldCodec::new(&[0; 464]).unwrap();
    let plain = vec![1, 2, 3, 4];
    let mut other = plain.clone();
    shield.spawns(0x14cb, &mut other, b"0123456789").unwrap();
    assert_eq!(other, plain);
    for opcode in [0x2e78, 0x1860] {
        let mut spawns = plain.clone();
        shield.spawns(opcode, &mut spawns, b"0123456789").unwrap();
        assert_ne!(spawns, plain);
        p99::session_xor(&mut spawns, b"0123456789").unwrap();
        assert_eq!(spawns, plain);
    }
}
