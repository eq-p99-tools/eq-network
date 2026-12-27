#[test]
#[expect(clippy::too_many_lines, reason = "one arm per capability")]
fn every_capability_is_listed_once_in_order() {
    use super::Capability;
    // A new capability is a compile error here until it has a place.
    let place = |capability| match capability {
        Capability::Casting => 0,
        Capability::Spellbook => 1,
        Capability::Inventory => 2,
        Capability::Trading => 3,
        Capability::Giving => 4,
        Capability::Moving => 5,
        Capability::Falling => 6,
        Capability::Targeting => 7,
        Capability::Combat => 8,
        Capability::Looting => 9,
        Capability::Talking => 10,
        Capability::Camping => 11,
        Capability::Doors => 12,
        Capability::GroundItems => 13,
        Capability::Zoning => 14,
        Capability::Abilities => 15,
        Capability::Who => 16,
        Capability::Corpses => 17,
        Capability::Pets => 18,
        Capability::Training => 19,
        Capability::Resurrection => 20,
        Capability::Reading => 21,
        Capability::Tradeskills => 22,
        Capability::Map => 23,
        Capability::DeletingSpells => 24,
        Capability::MovingSpells => 25,
        Capability::MerchantOffers => 26,
        Capability::Grouping => 27,
        Capability::Listing => 28,
        Capability::Rolling => 29,
        Capability::Emoting => 30,
        Capability::Assisting => 31,
        Capability::Raiding => 32,
        Capability::RaidGroupLeaders => 33,
        Capability::EnvironmentalDamage => 34,
        Capability::BleedingOut => 35,
        Capability::Sacrifice => 36,
        Capability::Translocate => 37,
        Capability::ServerTicks => 38,
        Capability::Jumping => 39,
        Capability::ShowingHelm => 40,
        Capability::Posture => 41,
        Capability::Meals => 42,
        Capability::WorldContainers => 43,
        Capability::AnsweringListPolls => 44,
        Capability::ItemLists => 104,
        Capability::CancellingBuffs => 45,
        Capability::GameplayDepartures => 46,
        Capability::RangedCombat => 47,
        Capability::StoppingSongs => 48,
        Capability::Swimming => 49,
        Capability::Drowning => 50,
        Capability::LavaHeat => 51,
        Capability::GroundDropping => 52,
        Capability::KnightAbilities => 53,
        Capability::UsingDisciplines => 54,
        Capability::ServerDialogs => 55,
        Capability::PlayerInspection => 56,
        Capability::FriendsWho => 57,
        Capability::GuildRoster => 58,
        Capability::GuildManagement => 59,
        Capability::BankerChange => 60,
        Capability::Splitting => 61,
        Capability::Tracking => 62,
        Capability::BoatControl => 63,
        Capability::BoatRiding => 64,
        Capability::Yelling => 65,
        Capability::StoppingCasts => 66,
        Capability::ApplyingPoison => 67,
        Capability::ServerFilters => 68,
        Capability::ServerFiltersAtOnce => 69,
        Capability::Dueling => 70,
        Capability::Surnaming => 71,
        Capability::Petitioning => 72,
        Capability::ReportingBugs => 73,
        Capability::SendingFeedback => 74,
        Capability::ChatChannels => 75,
        Capability::DestroyingCoins => 76,
        Capability::LookingForGroup => 77,
        Capability::Shielding => 78,
        Capability::Titling => 79,
        Capability::BazaarSearching => 80,
        Capability::Tasks => 81,
        Capability::AlternateAdvancement => 82,
        Capability::BazaarBrowsing => 83,
        Capability::Bandoliers => 84,
        Capability::PotionBelt => 85,
        Capability::BandolierSwap => 86,
        Capability::UsingPotionBelt => 87,
        Capability::DisciplineReuse => 88,
        Capability::WeaponStances => 89,
        Capability::Melody => 90,
        Capability::ColdWater => 91,
        Capability::InspectAnswer => 92,
        Capability::DecliningDuels => 93,
        Capability::BardRefreshTimers => 94,
        Capability::CorpseAutoConsent => 95,
        Capability::PointPurchases => 96,
        Capability::Rewinding => 97,
        Capability::GuildWars => 98,
        Capability::PetitionQueue => 99,
        Capability::ServerReports => 100,
        Capability::SpellScribeUtility => 101,
        Capability::TellingGear => 102,
        Capability::Meditation => 103,
    };
    for (index, capability) in Capability::ALL.into_iter().enumerate() {
        assert_eq!(place(capability), index, "{capability:?}");
    }
}

#[test]
fn appearance_postures_preserve_known_and_unknown_states() {
    use super::PostureState;
    let mut packet = [0u8; 8];
    packet[..2].copy_from_slice(&73u16.to_le_bytes());
    packet[2..4].copy_from_slice(&14u16.to_le_bytes());
    for (value, expected) in [
        (100u32, PostureState::Standing),
        (102, PostureState::Frozen),
        (105, PostureState::Looting),
        (110, PostureState::Sitting),
        (111, PostureState::Ducking),
        (115, PostureState::Lying),
        (999, PostureState::Unknown(999)),
    ] {
        packet[4..].copy_from_slice(&value.to_le_bytes());
        assert!(matches!(super::titanium_update(0x7c32, &packet).unwrap(),
            Some(super::WorldEvent::Posture { spawn_id: 73, posture }) if posture == expected));
        assert_eq!(
            crate::quarm::updates(0xf540, &packet).unwrap(),
            vec![super::WorldEvent::Posture {
                spawn_id: 73,
                posture: expected
            }]
        );
    }
    assert!(crate::quarm::updates(0xf540, &packet[..7]).is_err());
    packet[..2].fill(0);
    assert!(crate::quarm::updates(0xf540, &packet).is_err());
}
#[test]
fn listing_news_says_how_who_lists_a_player() {
    use crate::listing::ListingChange;
    let mut packet = [0u8; 8];
    packet[..2].copy_from_slice(&73u16.to_le_bytes());
    packet[2..4].copy_from_slice(&24u16.to_le_bytes());
    packet[4..].copy_from_slice(&1u32.to_le_bytes());
    assert_eq!(
        super::titanium_update(0x7c32, &packet).unwrap(),
        Some(super::WorldEvent::Listing {
            spawn_id: 73,
            change: ListingChange::Away(true)
        })
    );
    let mut looking = 73u32.to_le_bytes().to_vec();
    looking.extend_from_slice(&[1, 0, 0, 0]);
    assert_eq!(
        super::titanium_update(crate::listing::LOOKING_OPCODE, &looking).unwrap(),
        Some(super::WorldEvent::Listing {
            spawn_id: 73,
            change: ListingChange::Looking(true)
        })
    );
    let mut guilds = vec![0; 64 * 3];
    guilds[128..132].copy_from_slice(b"Riot");
    assert_eq!(
        super::titanium_update(crate::listing::GUILDS_OPCODE, &guilds).unwrap(),
        Some(super::WorldEvent::GuildNames(vec![(1, "Riot".into())]))
    );
    let mut record = vec![0; 385];
    record[340..344].copy_from_slice(&73u32.to_le_bytes());
    record[151] = 42;
    record[237] = 1;
    let spawns = super::titanium_spawns(&record).unwrap().spawns;
    assert_eq!(spawns[0].level, 42);
    assert!(spawns[0].listing.away);
}

#[test]
fn a_titanium_spawn_carries_the_body_type_dword_the_program_copies() {
    let mut record = vec![0; 385];
    record[340..344].copy_from_slice(&73u32.to_le_bytes());
    record[335] = 11;
    assert_eq!(
        super::titanium_spawns(&record).unwrap().spawns[0].body_type,
        Some(11)
    );
    // The program copies all four bytes (0x48175d), so a set high byte
    // is not body type 11.
    record[338] = 1;
    assert_eq!(
        super::titanium_spawns(&record).unwrap().spawns[0].body_type,
        Some(0x0100_000b)
    );
    record[335..339].fill(0);
    assert_eq!(
        super::titanium_spawns(&record).unwrap().spawns[0].body_type,
        Some(0)
    );
}

#[test]
fn titanium_visibility_updates_require_complete_appearance_packets() {
    let mut packet = [0u8; 8];
    packet[..2].copy_from_slice(&73u16.to_le_bytes());
    packet[2..4].copy_from_slice(&3u16.to_le_bytes());
    for value in [0u32, 1, 2] {
        packet[4..].copy_from_slice(&value.to_le_bytes());
        assert!(matches!(super::titanium_update(0x7c32, &packet).unwrap(),
            Some(super::WorldEvent::Visibility { spawn_id: 73, state }) if state == crate::vision::Invisibility::Titanium(value)));
    }
    for length in 0..8 {
        assert!(super::titanium_update(0x7c32, &packet[..length]).is_err());
    }
    assert!(super::titanium_update(0x7c32, &[0; 9]).is_err());
    packet[2..4].copy_from_slice(&99u16.to_le_bytes());
    assert_eq!(
        super::titanium_update(0x7c32, &packet).unwrap(),
        Some(super::WorldEvent::Appearance {
            spawn_id: 73,
            change: crate::appearance::AppearanceChange::Other { kind: 99, value: 2 }
        })
    );
    packet[2..4].copy_from_slice(&3u16.to_le_bytes());
    packet[..2].fill(0);
    assert!(super::titanium_update(0x7c32, &packet).is_err());
}
#[test]
fn level_updates_support_gains_and_losses_and_reject_invalid_layouts() {
    for (current, previous) in [(2u8, 1u8), (1, 2)] {
        let body: Vec<_> = [u32::from(current), u32::from(previous), 99]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        assert_eq!(
            super::titanium_update(0x6d44, &body).unwrap(),
            Some(super::WorldEvent::Level {
                current,
                previous,
                experience: 99
            })
        );
        for length in 0..12 {
            assert!(super::titanium_update(0x6d44, &body[..length]).is_err());
        }
    }
    for levels in [[0u32, 1], [1, 0], [256, 1], [1, 256]] {
        let body: Vec<_> = levels
            .into_iter()
            .chain([0])
            .flat_map(u32::to_le_bytes)
            .collect();
        assert!(super::titanium_update(0x6d44, &body).is_err());
    }
    assert!(super::titanium_update(0x6d44, &[0; 13]).is_err());
}
use super::*;
#[test]
#[allow(clippy::float_cmp)] // Exactly representable fixed-point fixture values.
fn decodes_signed_coordinates_and_distinguishes_heading_scale() {
    let mut body = [0; 22];
    body[..2].copy_from_slice(&42u16.to_le_bytes());
    body[2..6].copy_from_slice(&((0x7ffffu32 - 7) << 10).to_le_bytes());
    body[6..10].copy_from_slice(&80u32.to_le_bytes());
    body[14..18].copy_from_slice(&(1024u32 << 13).to_le_bytes());
    let Some(WorldEvent::Position {
        spawn_id,
        position,
        velocity,
        ..
    }) = titanium_update(0x14cb, &body).unwrap()
    else {
        panic!("position");
    };
    assert_eq!(spawn_id, 42);
    assert_eq!(position.x, -1.0);
    assert_eq!(position.y, 10.0);
    assert_eq!(position.heading, 256.0);
    assert_eq!(velocity, [0.0; 3]);
    assert!(titanium_update(0x14cb, &body[..21]).is_err());
}
#[test]
fn position_updates_carry_velocity_from_deltas_and_input_from_animation() {
    let motion = |deltas: [i32; 3], animation: i32, heading: u32| {
        let bits = |value: i32, width: u32| u32::try_from(value & ((1 << width) - 1)).unwrap();
        let mut body = [0; 22];
        body[6..10].copy_from_slice(&(bits(animation, 10) << 19).to_le_bytes());
        body[10..14].copy_from_slice(&(bits(deltas[1], 13) << 19).to_le_bytes());
        body[14..18].copy_from_slice(&(bits(deltas[0], 13) | heading << 13).to_le_bytes());
        body[18..22].copy_from_slice(&bits(deltas[2], 13).to_le_bytes());
        let Some(WorldEvent::Position {
            velocity, forward, ..
        }) = titanium_update(0x14cb, &body).unwrap()
        else {
            panic!("position");
        };
        (velocity, forward)
    };
    let close = |(velocity, forward): ([f32; 3], f32), (want, input): ([f32; 3], f32)| {
        velocity.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-3)
            && (forward - input).abs() < 1e-6
    };
    // P99 sends deltas, 1/64 of a unit per 50 ms each, and the animation
    // value in fortieths of an input.
    assert!(close(
        motion([64, -32, 8], 20, 0),
        ([20.0, -10.0, 2.5], 0.5)
    ));
    // Newer EQEmu sends no deltas, only the animation value, whatever
    // the heading.
    assert!(close(motion([0; 3], 20, 512), ([0.0; 3], 0.5)));
    assert!(close(motion([0; 3], -8, 0), ([0.0; 3], -0.2)));
    // Standing still.
    assert!(close(motion([0; 3], 0, 512), ([0.0; 3], 0.0)));
}
#[test]
#[allow(clippy::float_cmp)] // Small whole numbers.
fn position_updates_carry_the_signed_heading_rate_except_in_the_paired_pattern() {
    let turn = |rate: i32, animation: i32| {
        let bits = |value: i32| u32::try_from(value & 0x3ff).unwrap();
        let mut body = [0; 22];
        // The position shares the first word, above the rate's ten bits.
        body[2..6].copy_from_slice(&(bits(rate) | 80 << 10).to_le_bytes());
        body[6..10].copy_from_slice(&(bits(animation) << 19).to_le_bytes());
        let Some(WorldEvent::Position { position, turn, .. }) =
            titanium_update(0x14cb, &body).unwrap()
        else {
            panic!("position");
        };
        assert_eq!(position.x, 10.0);
        turn
    };
    assert_eq!(turn(0, 18), 0.0);
    assert_eq!(turn(37, 18), 37.0);
    assert_eq!(turn(-512, 0), -512.0);
    assert_eq!(turn(511, 0), 511.0);
    // Either value alone at 66 is an ordinary report.
    assert_eq!(turn(66, 18), 66.0);
    assert_eq!(turn(12, 66), 12.0);
    assert_eq!(turn(66, 66), 0.0);
}
#[test]
#[allow(clippy::float_cmp)] // Exactly representable fixed-point fixture values.
fn p99_compact_positions_carry_coordinates_and_heading_without_motion() {
    // Coordinates in eighths of a unit, as 19-bit two's complement.
    let field = |eighths: i32| u128::try_from(eighths & 0x7ffff).unwrap();
    let bits = field(100) | field(-24) << 19 | field(-2002) << 38 | 512u128 << 64;
    let mut body = [0; 12];
    body[..2].copy_from_slice(&42u16.to_le_bytes());
    body[2..].copy_from_slice(&bits.to_le_bytes()[..10]);
    assert_eq!(
        titanium_update(0x3a2b, &body).unwrap(),
        Some(WorldEvent::Position {
            spawn_id: 42,
            position: Position {
                x: -250.25,
                y: 12.5,
                z: -3.0,
                heading: 128.0,
            },
            velocity: [0.0; 3],
            forward: 0.0,
            turn: 0.0,
        })
    );
    assert!(titanium_update(0x3a2b, &body[..11]).is_err());
}
#[test]
fn profile_and_spawn_keep_distinct_axes_and_allow_default_model_size() {
    // Entirely synthetic data: never embed profiles captured from a real account.
    let mut profile = vec![0; 19592];
    let mut spawn = vec![0; 385];
    for (offset, value) in [
        (13116, 11.0f32),
        (13120, 22.0),
        (13124, 33.0),
        (13128, 28.125),
    ] {
        profile[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    profile[8..12].copy_from_slice(&1u32.to_le_bytes());
    profile[20] = 3;
    for (index, value) in [71u32, 82, 93, 104, 115, 126, 137].into_iter().enumerate() {
        let offset = 2236 + index * 4;
        profile[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    profile[124..128].copy_from_slice(&215u32.to_le_bytes());
    profile[4548..4552].copy_from_slice(&75u32.to_le_bytes());
    for index in 0..8 {
        let offset = 132 + index * 4;
        profile[offset..offset + 4]
            .copy_from_slice(&(1000u32 + u32::try_from(index).unwrap()).to_le_bytes());
    }
    profile[4360..4364].copy_from_slice(&42u32.to_le_bytes());
    profile[4364..4368].copy_from_slice(&u32::MAX.to_le_bytes());
    spawn[340..344].copy_from_slice(&7u32.to_le_bytes());
    spawn[0x57] = 110;
    profile[12940..12947].copy_from_slice(b"Example");
    let mut player = titanium_player(&profile, &spawn, 256.0).unwrap();
    assert_eq!(player.name, "Example");
    assert_eq!(player.posture, Some(PostureState::Sitting));
    // Stock EQEmu saves the heading on the 512-unit scale itself.
    let stock = titanium_player(&profile, &spawn, 512.0).unwrap();
    assert!((stock.position.heading - 28.125).abs() < 0.001);
    assert_eq!(
        player.base_attributes,
        Some(BaseAttributes {
            strength: 71,
            stamina: 82,
            charisma: 93,
            dexterity: 104,
            intelligence: 115,
            agility: 126,
            wisdom: 137,
        })
    );
    assert!((player.position.x - 11.0).abs() < 0.001);
    assert!((player.position.y - 22.0).abs() < 0.001);
    assert!((player.position.heading - 56.25).abs() < 0.001);
    assert_eq!(player.memorized_spells[0], Some(42));
    assert_eq!(player.memorized_spells[1], None);
    assert_eq!(player.deity, Some(215));
    assert_eq!(player.skills.as_ref().unwrap().len(), 100);
    assert_eq!(player.skills.as_ref().unwrap()[22], 75);
    player.apply_skill(22, 1);
    assert_eq!(player.skills.as_ref().unwrap()[22], 1);
    player.apply_skill(u32::MAX, 999);
    assert_eq!(player.skills.as_ref().unwrap().len(), 100);
    player.apply_skill(22, 0);
    assert_eq!(player.skills.as_ref().unwrap()[22], 0);
    assert_eq!(
        player.spell_refresh_ms,
        Some([1000, 1001, 1002, 1003, 1004, 1005, 1006, 1007])
    );
    profile[13116..13120].copy_from_slice(&f32::NAN.to_le_bytes());
    assert!(titanium_player(&profile, &spawn, 256.0).is_err());
}

#[test]
fn titanium_profile_retains_the_character_expansion_mask_including_zero() {
    let mut profile = vec![0; 19592];
    let mut spawn = vec![0; 385];
    spawn[340..344].copy_from_slice(&7_u32.to_le_bytes());
    profile[13244..13248].copy_from_slice(&0x5566_7788_u32.to_le_bytes());
    for raw in [0_u32, 1, 2, 4, 8, 0x8000_0000, u32::MAX] {
        // The preceding word must disagree on the Luclin bit.
        profile[13236..13240].copy_from_slice(&(raw ^ 4).to_le_bytes());
        profile[13240..13244].copy_from_slice(&raw.to_le_bytes());
        let player = titanium_player(&profile, &spawn, 512.0).unwrap();
        assert_eq!(
            player.titanium_profile_expansions,
            Some(crate::rules::Expansions(raw))
        );
        assert_eq!(player.titanium_profile_type, Some(0));
    }
    for length in [13235, 13236, 13239, 13240, 13243, 19591] {
        assert!(titanium_player(&profile[..length], &spawn, 512.0).is_err());
    }
}

#[test]
fn titanium_aa_display_follows_the_profile_then_own_gm_updates() {
    use crate::listing::ListingChange;

    let mut profile = vec![0; 19592];
    let mut spawn = vec![0; 385];
    spawn[340..344].copy_from_slice(&7_u32.to_le_bytes());
    for (gm, listed) in [(0, 1), (1, 0), (255, 0)] {
        profile[13053..13056].copy_from_slice(&[listed, gm, listed]);
        spawn[1] = listed;
        let mut player = titanium_player(&profile, &spawn, 512.0).unwrap();
        assert_eq!(player.listing.game_master, listed != 0);
        assert_eq!(player.titanium_aa_game_master, Some(gm != 0));
        player.apply_own_listing(ListingChange::Away(true));
        assert!(player.listing.away);
        assert_eq!(player.titanium_aa_game_master, Some(gm != 0));
        for on in [true, false] {
            player.apply_own_listing(ListingChange::GameMaster(on));
            assert_eq!(player.titanium_aa_game_master, Some(on));
            assert_eq!(player.listing.game_master, on);
        }
        player.titanium_aa_game_master = None;
        player.apply_own_listing(ListingChange::GameMaster(true));
        assert_eq!(player.titanium_aa_game_master, None);
        assert!(player.listing.game_master);
    }
}

#[test]
fn titanium_profile_type_is_received_separately_from_belt_tail_skills_and_available_slots() {
    let mut profile = vec![0; 19592];
    let mut spawn = vec![0; 385];
    spawn[340..344].copy_from_slice(&7_u32.to_le_bytes());
    profile[12848..12852].copy_from_slice(&0x1122_3344_u32.to_le_bytes());
    profile[12856..12860].copy_from_slice(&0x5566_7788_u32.to_le_bytes());
    profile[12860..12864].copy_from_slice(&0x99aa_bbcc_u32.to_le_bytes());
    profile[4644..4648].copy_from_slice(&37_u32.to_le_bytes());
    for raw in [0_u32, 1, 2, 3, 0x8000_0000, u32::MAX] {
        profile[12852..12856].copy_from_slice(&raw.to_le_bytes());
        let player = titanium_player(&profile, &spawn, 512.0).unwrap();
        assert_eq!(player.titanium_profile_type, Some(raw));
        assert_eq!(player.skills.as_ref().unwrap()[46], 37);
    }
    for length in [0, 12851, 12852, 12855, 19591] {
        assert!(titanium_player(&profile[..length], &spawn, 512.0).is_err());
    }
    profile.push(0);
    assert!(titanium_player(&profile, &spawn, 512.0).is_err());
}

#[test]
fn the_titanium_profile_lists_languages_and_disciplines() {
    let mut profile = vec![0; 19592];
    let mut spawn = vec![0; 385];
    spawn[340..344].copy_from_slice(&7u32.to_le_bytes());
    // The Common Tongue at 100 and Vah Shir, language 24, at 25.
    profile[13084] = 100;
    profile[13084 + 24] = 25;
    // A discipline in the list's first slot.
    profile[5508..5512].copy_from_slice(&4585u32.to_le_bytes());
    let mut player = titanium_player(&profile, &spawn, 256.0).unwrap();
    let mut languages = player.languages.clone().unwrap();
    assert_eq!(languages.len(), 28);
    assert_eq!((languages[0], languages[24]), (100, 25));
    assert_eq!(player.disciplines.as_ref().unwrap()[..2], [4585, 0]);
    // A language's skill update names skill 100 plus its number.
    player.apply_skill(LANGUAGE_SKILLS + 24, 26);
    languages[24] = 26;
    assert_eq!(player.languages.as_ref(), Some(&languages));
    // Beyond the list, or beyond a byte, it changes nothing.
    player.apply_skill(LANGUAGE_SKILLS + 28, 5);
    player.apply_skill(LANGUAGE_SKILLS + 24, 256);
    assert_eq!(player.languages.as_ref(), Some(&languages));
    // The skills stay apart.
    assert_eq!(player.skills.as_ref().unwrap()[24], 0);
}

#[test]
fn the_far_clip_comes_from_the_zone_header() {
    // Synthetic header shaped like Titanium's 700-byte OP_NewZone.
    let mut header = vec![0; 700];
    header[516..520].copy_from_slice(&450.0f32.to_le_bytes());
    assert_eq!(titanium_far_clip(&header), Some(450.0));
    assert_eq!(titanium_far_clip(&header[..519]), None);
    header[516..520].copy_from_slice(&0.0f32.to_le_bytes());
    assert_eq!(titanium_far_clip(&header), None);
    // EQMac's 572-byte header keeps it 4 bytes sooner.
    let mut header = vec![0; 572];
    header[512..516].copy_from_slice(&300.0f32.to_le_bytes());
    assert_eq!(eqmac_far_clip(&header), Some(300.0));
    assert_eq!(eqmac_far_clip(&header[..571]), None);
    header[512..516].copy_from_slice(&f32::INFINITY.to_le_bytes());
    assert_eq!(eqmac_far_clip(&header), None);
}

#[test]
fn world_short_names_come_from_log_server_settings() {
    // Synthetic body shaped like a captured Titanium OP_LogServer (266 bytes).
    let mut body = vec![0; 266];
    body[32..44].copy_from_slice(b"ExampleWorld");
    assert_eq!(titanium_world_name(&body).unwrap(), "ExampleWorld");
    assert!(titanium_world_name(&body[..63]).is_err());
    body[32..44].fill(0);
    assert!(titanium_world_name(&body).is_err());
    body[32..36].copy_from_slice(b"a b\x01");
    assert!(titanium_world_name(&body).is_err());
}

#[test]
fn skill_updates_preserve_unknown_ids_and_reject_partial_packets() {
    let body = [22, 0, 0, 0, 75, 0, 0, 0];
    assert_eq!(
        titanium_update(0x6a93, &body).unwrap(),
        Some(WorldEvent::Skill {
            skill_id: 22,
            value: 75
        })
    );
    for length in 0..8 {
        assert!(titanium_update(0x6a93, &body[..length]).is_err());
    }
    let mut unknown = body;
    unknown[..4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(
        titanium_update(0x6a93, &unknown).unwrap(),
        Some(WorldEvent::Skill {
            skill_id: u32::MAX,
            value: 75
        })
    );
}

#[test]
fn target_health_preserves_id_and_rejects_invalid_percentages() {
    assert_eq!(
        titanium_update(0x0695, &[0x34, 0x12, 75]).unwrap(),
        Some(WorldEvent::HealthPercent {
            spawn_id: 0x1234,
            percent: 75
        })
    );
    for body in [&[][..], &[1], &[1, 2], &[1, 2, 101], &[1, 2, 100, 0]] {
        assert!(titanium_update(0x0695, body).is_err());
    }
}

#[test]
fn resource_updates_reject_truncation_and_preserve_values() {
    let mut hp = [0; 10];
    hp[..4].copy_from_slice(&27u32.to_le_bytes());
    hp[4..8].copy_from_slice(&40u32.to_le_bytes());
    hp[8..].copy_from_slice(&7u16.to_le_bytes());
    assert_eq!(
        titanium_update(0x3bcf, &hp).unwrap(),
        Some(WorldEvent::HitPoints {
            spawn_id: 7,
            current: 27,
            maximum: 40,
            items: ItemHitPoints::LeftOut,
        })
    );
    // Negative HP, dying or below the equipped item bonus, stays negative.
    hp[..4].copy_from_slice(&(-2i32).to_le_bytes());
    assert_eq!(
        titanium_update(0x3bcf, &hp).unwrap(),
        Some(WorldEvent::HitPoints {
            spawn_id: 7,
            current: -2,
            maximum: 40,
            items: ItemHitPoints::LeftOut,
        })
    );
    hp[4..8].copy_from_slice(&(-1i32).to_le_bytes());
    assert!(titanium_update(0x3bcf, &hp).is_err());
    for (opcode, minimum) in [(0x3bcf, 10), (0x4839, 16), (0x5ecd, 8)] {
        for length in 0..minimum {
            assert!(titanium_update(opcode, &vec![0; length]).is_err());
        }
    }
    // The program reads no payload, so one doesn't matter.
    for (opcode, berserk) in [(0x02fe, true), (0x5225, false)] {
        for body in [&[][..], &[0; 4]] {
            assert_eq!(
                titanium_update(opcode, body).unwrap(),
                Some(WorldEvent::Berserk(berserk))
            );
        }
    }
    let mut experience = [0; 8];
    experience[..4].copy_from_slice(&165u32.to_le_bytes());
    assert_eq!(
        titanium_update(0x5ecd, &experience).unwrap(),
        Some(WorldEvent::Experience(165))
    );
}

#[test]
fn batched_spawn_decode_preserves_ids_kinds_and_negative_coordinates() {
    use crate::message::{Message, Part};
    let mut body = vec![0; 385 * 2];
    for (index, record) in body.as_chunks_mut::<385>().0.iter_mut().enumerate() {
        record[7..14].copy_from_slice(b"Fixture");
        record[83] = if index == 0 { 1 } else { 3 };
        record[86] = if index == 0 { 64 } else { 200 };
        // The posture byte: standing, and a corpse's 120.
        record[87] = if index == 0 { 100 } else { 120 };
        record[331] = if index == 0 { 40 } else { 255 };
        record[75..79].copy_from_slice(&6f32.to_le_bytes());
        record[284..288].copy_from_slice(&42u32.to_le_bytes());
        record[340..344].copy_from_slice(&u32::try_from(index + 10).unwrap().to_le_bytes());
        record[94..98].copy_from_slice(&((0x7ffffu32 - 7) << 10).to_le_bytes());
        record[106..110].copy_from_slice(&(1024u32 << 13).to_le_bytes());
        // An animation value of 12 on the first.
        if index == 0 {
            record[98..102].copy_from_slice(&(12u32 << 19).to_le_bytes());
        }
        // A default NPC's walk and run, and a second record's bad speeds.
        let (walk, run) = if index == 0 {
            (0.45f32, 1.25f32)
        } else {
            (f32::NAN, -1.0)
        };
        record[324..328].copy_from_slice(&walk.to_le_bytes());
        record[233..237].copy_from_slice(&run.to_le_bytes());
    }
    // Synthetic credentials only; prove the odd record length does not reset XOR phase.
    let clear = body.clone();
    crate::p99::session_xor(&mut body, b"FAKEKEY123").unwrap();
    let mut wrong_phase = body.clone();
    for record in wrong_phase.as_chunks_mut::<385>().0 {
        crate::p99::session_xor(record, b"FAKEKEY123").unwrap();
    }
    assert_ne!(wrong_phase, clear);
    crate::p99::session_xor(&mut body, b"FAKEKEY123").unwrap();
    assert_eq!(body, clear);
    let spawns = titanium_spawns(&body).unwrap().spawns;
    assert_eq!(spawns.len(), 2);
    assert_eq!(spawns[0].kind, SpawnKind::Npc);
    assert_eq!(spawns[0].class, Some(40));
    assert_eq!(spawns[1].class, Some(255));
    assert_eq!(spawns[1].kind, SpawnKind::NpcCorpse);
    assert_eq!(spawns[1].spawn_id, 11);
    // The record's speeds, and none for a bad one rather than no spawn.
    assert_eq!((spawns[0].walk_speed, spawns[0].run_speed), (0.45, 1.25));
    assert_eq!((spawns[1].walk_speed, spawns[1].run_speed), (0.0, 0.0));
    // Health out of range is no health at all.
    assert_eq!(
        (spawns[0].hp_percent, spawns[1].hp_percent),
        (Some(64), None)
    );
    // The byte after health is the program's posture (R24).
    assert_eq!(
        (spawns[0].posture, spawns[1].posture),
        (
            Some(PostureState::Standing),
            Some(PostureState::Unknown(120))
        )
    );
    assert!((spawns[0].position.x + 1.0).abs() < 0.001);
    assert!((spawns[0].position.heading - 256.0).abs() < 0.001);
    // The record's forward input, from its animation value.
    assert!((spawns[0].forward - 0.3).abs() < 1e-6);
    assert!(spawns[1].forward.abs() < 1e-6);
    assert!(titanium_spawns(&body[..769]).is_err());
    assert_eq!(
        titanium_update(0x55bc, &11u32.to_le_bytes()).unwrap(),
        Some(WorldEvent::Despawn(11))
    );
    assert!(titanium_update(0x55bc, &[0; 3]).is_err());
    // A record that does not read costs its own spawn and no other, and the
    // packet says so once.
    body[75..79].copy_from_slice(&f32::NAN.to_le_bytes());
    let batch = titanium_spawns(&body).unwrap();
    assert_eq!(batch.spawns, spawns[1..]);
    assert_eq!(batch.unreadable.len(), 1);
    for opcode in TITANIUM_SPAWN_OPCODES {
        let messages = crate::message::titanium(opcode, &body);
        let [Message::Unreadable {
            part: Part::World,
            error,
        }, Message::Event(WorldEvent::Spawns(told))] = &messages[..]
        else {
            panic!("{messages:?}");
        };
        assert_eq!(told[..], spawns[1..]);
        assert!(error.contains("record 1 (spawn "), "{error}");
        // With nothing read there is no news but the gap.
        assert!(matches!(
            crate::message::titanium(opcode, &body[..385])[..],
            [Message::Unreadable {
                part: Part::World,
                ..
            }]
        ));
    }
}

#[test]
fn a_stun_and_a_charm_are_read_from_titaniums_messages() {
    assert_eq!(
        titanium_update(0x1e51, &1500u32.to_le_bytes()).unwrap(),
        Some(WorldEvent::Stun(Some(std::time::Duration::from_millis(
            1500
        ))))
    );
    assert_eq!(
        titanium_update(0x1e51, &[0; 4]).unwrap(),
        Some(WorldEvent::Stun(None))
    );
    let mut charm = [0u8; 12];
    charm[..4].copy_from_slice(&553u32.to_le_bytes());
    charm[4..8].copy_from_slice(&581u32.to_le_bytes());
    charm[8..].copy_from_slice(&1u32.to_le_bytes());
    assert_eq!(
        titanium_update(0x12e5, &charm).unwrap(),
        Some(WorldEvent::Charm(crate::control::Charm {
            owner_id: Some(553),
            pet_id: 581,
            charmed: true,
        }))
    );
    assert!(titanium_update(0x1e51, &[0; 8]).is_err());
    assert!(titanium_update(0x12e5, &[0; 6]).is_err());
}

#[test]
fn the_target_the_server_sets_and_the_targets_target_are_read() {
    assert_eq!(
        titanium_update(0x1477, &581u32.to_le_bytes()).unwrap(),
        Some(WorldEvent::Target(Some(581)))
    );
    assert_eq!(
        titanium_update(0x1477, &[0; 4]).unwrap(),
        Some(WorldEvent::Target(None))
    );
    assert_eq!(
        titanium_update(0x6a12, &553u32.to_le_bytes()).unwrap(),
        Some(WorldEvent::TargetOfTarget(Some(553)))
    );
    assert!(titanium_update(0x1477, &[0; 2]).is_err());
    assert!(titanium_update(0x6a12, &[0; 8]).is_err());
}

#[test]
fn rewards_and_eqemus_ding_are_read() {
    let mut quest = vec![0; 68];
    quest[..4].copy_from_slice(&581u32.to_le_bytes());
    quest[32..36].copy_from_slice(&2u32.to_le_bytes());
    assert_eq!(
        titanium_update(0x541e, &quest).unwrap(),
        Some(WorldEvent::Reward(crate::rewards::Reward {
            giver_id: Some(581),
            coins: Coins {
                platinum: 2,
                ..Coins::default()
            },
            ..crate::rewards::Reward::default()
        }))
    );
    assert_eq!(
        titanium_update(0x541e, &crate::rewards::DING).unwrap(),
        Some(WorldEvent::Ding)
    );
    let mut cash = [0; 16];
    cash[..4].copy_from_slice(&7u32.to_le_bytes());
    assert_eq!(
        titanium_update(0x4c8c, &cash).unwrap(),
        Some(WorldEvent::Reward(crate::rewards::Reward {
            coins: Coins {
                copper: 7,
                ..Coins::default()
            },
            ..crate::rewards::Reward::default()
        }))
    );
    assert!(titanium_update(0x541e, &quest[..64]).is_err());
    assert!(titanium_update(0x4c8c, &[0; 12]).is_err());
}

#[test]
fn a_player_becoming_a_corpse_is_read() {
    let mut body = 7u32.to_le_bytes().to_vec();
    for value in [1748.0f32, 263.0, 27.0] {
        body.extend_from_slice(&value.to_le_bytes());
    }
    assert_eq!(
        titanium_update(0x4dbc, &body).unwrap(),
        Some(WorldEvent::BecameCorpse {
            spawn_id: 7,
            position: [263.0, 1748.0, 27.0],
        })
    );
    assert!(titanium_update(0x4dbc, &body[..12]).is_err());
}

#[test]
fn a_sacrifice_offer_is_read() {
    let sacrifice: Vec<u8> = [581u32, 7, 0]
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect();
    assert!(matches!(
        titanium_update(0x727a, &sacrifice).unwrap(),
        Some(WorldEvent::SacrificeOffer(offer)) if offer.caster_id == 581
    ));
    assert!(titanium_update(0x727a, &sacrifice[..8]).is_err());
}

#[test]
fn a_stat_increase_is_read_as_the_program_reads_it_and_eqemus_form_is_not() {
    let body: Vec<u8> = [7u32, 1, 5]
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect();
    assert_eq!(
        titanium_update(0x5b7b, &body).unwrap(),
        Some(WorldEvent::StatsChanged(crate::stats::StatIncrease {
            spawn_id: 7,
            stat: 1,
            amount: 5,
        }))
    );
    assert!(titanium_update(0x5b7b, &[0; 141]).is_err());
}

#[test]
fn disciplines_and_reuse_timers_are_read() {
    let record = |fields: &[u32]| -> Vec<u8> {
        fields
            .iter()
            .flat_map(|field| field.to_le_bytes())
            .collect()
    };
    let mut slots = [0; 100];
    slots[0] = 4585;
    assert!(matches!(
        titanium_update(0x7180, &record(&slots)).unwrap(),
        Some(WorldEvent::Disciplines(list)) if list[..2] == [4585, 0]
    ));
    assert!(matches!(
        titanium_update(0x53df, &record(&[2, 1800, 0])).unwrap(),
        Some(WorldEvent::DisciplineReuse(reuse)) if reuse.timer == 2
    ));
    assert!(matches!(
        titanium_update(0x6a00, &record(&[7, 5030, 5000])).unwrap(),
        Some(WorldEvent::LinkedReuse(reuse))
            if reuse.remaining == std::time::Duration::from_secs(30)
    ));
    assert!(titanium_update(0x7180, &record(&slots[..99])).is_err());
    assert!(titanium_update(0x53df, &record(&[2, 1800])).is_err());
    assert!(titanium_update(0x6a00, &record(&[7, 5030])).is_err());
}

#[test]
fn the_end_of_hiding_is_read_and_carries_nothing() {
    assert_eq!(
        titanium_update(0x48c2, &[]).unwrap(),
        Some(WorldEvent::HideAndSneakEnded)
    );
    assert!(titanium_update(0x48c2, &[0]).is_err());
}

#[test]
fn unknown_packet_is_not_misclassified() {
    assert!(titanium_update(0xffff, &[]).unwrap().is_none());
}

#[test]
fn deaths_turn_entities_into_matching_corpses_and_coins_total_copper() {
    assert_eq!(SpawnKind::Npc.corpse(), SpawnKind::NpcCorpse);
    assert_eq!(SpawnKind::Player.corpse(), SpawnKind::PlayerCorpse);
    assert_eq!(SpawnKind::NpcCorpse.corpse(), SpawnKind::NpcCorpse);
    assert_eq!(SpawnKind::Unknown(9).corpse(), SpawnKind::Unknown(9));
    let mut money = [0u8; 16];
    money[..4].copy_from_slice(&1i32.to_le_bytes());
    money[12..].copy_from_slice(&5i32.to_le_bytes());
    let Some(WorldEvent::Coins(coins)) = titanium_update(0x267c, &money).unwrap() else {
        panic!("money update");
    };
    assert_eq!(coins.total_copper(), 1005);
    money[4..8].copy_from_slice(&(-1i32).to_le_bytes());
    assert!(titanium_update(0x267c, &money).is_err());
    let mut profile = vec![0; 19592];
    profile[4432..4436].copy_from_slice(&3u32.to_le_bytes());
    assert_eq!(titanium_coins(&profile).unwrap().gold, 3);
    assert!(titanium_coins(&profile[1..]).is_err());
}

#[test]
fn an_event_stays_small_enough_to_queue_by_the_thousand() {
    // Clients keep deep queues of these; a larger variant belongs in a box.
    let size = std::mem::size_of::<super::WorldEvent>();
    assert!(size <= 192, "{size} bytes");
}
