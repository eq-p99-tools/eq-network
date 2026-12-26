//! Synthetic fixtures encoded with the server's documented zlib/word cipher.
//! No live profiles, credentials, character names, or packet captures.
use super::*;

#[test]
fn profile_zone_preserves_unknown_and_does_not_use_the_bind_point() {
    let mut data = vec![0; PROFILE_SIZE];
    data[3440..3444].copy_from_slice(&17u32.to_le_bytes());
    data[3448..3452].copy_from_slice(&19u32.to_le_bytes());
    data[3784..3788].copy_from_slice(&4u32.to_le_bytes());
    assert_eq!(decoded_profile_zone(&data).unwrap(), None);
    for zone in [321, u16::MAX] {
        data[3444..3448].copy_from_slice(&u32::from(zone).to_le_bytes());
        assert_eq!(decoded_profile_zone(&data).unwrap(), Some(zone));
    }
    for zone in [65_536u32, 70_000, u32::MAX] {
        data[3444..3448].copy_from_slice(&zone.to_le_bytes());
        assert_eq!(decoded_profile_zone(&data).unwrap(), None);
    }
    assert!(decoded_profile_zone(&data[..3448]).is_err());
    assert!(profile_zone(&[0; 4]).is_err());
    assert_eq!(profile_zone(&hex::decode(PROFILE).unwrap()).unwrap(), None);
}

#[test]
fn profile_skills_preserve_all_words_and_eligibility_sentinels() {
    use crate::abilities::{eqmac, Ability};
    let mut data = vec![0; PROFILE_SIZE];
    data[6..13].copy_from_slice(b"Example");
    data[142..144].copy_from_slice(&1u16.to_le_bytes());
    data[144..146].copy_from_slice(&7u16.to_le_bytes());
    let mut expected = vec![255u32; 100];
    for (skill, value) in [
        (0, 0x1234u16),
        (25, 254),
        (29, u16::MAX),
        (30, 57),
        (32, 0),
        (40, 0),
        (42, 12),
        (52, 253),
        (99, 0xabcd),
    ] {
        expected[skill] = u32::from(value);
    }
    for (skill, value) in expected.iter().enumerate() {
        let offset = 2988 + skill * 2;
        data[offset..offset + 2].copy_from_slice(&u16::try_from(*value).unwrap().to_le_bytes());
    }
    // Adjacent currency and innate-skill words are not part of this table.
    data[2986..2988].copy_from_slice(&0xfaceu16.to_le_bytes());
    data[3188..3190].copy_from_slice(&0xbeefu16.to_le_bytes());
    let player = decoded_profile(&data, "Example").unwrap();
    assert_eq!(player.titanium_profile_type, None);
    assert_eq!(player.titanium_profile_expansions, None);
    assert_eq!(player.titanium_aa_game_master, None);
    assert_eq!(player.skills.as_ref(), Some(&expected));
    let offered: Vec<_> = Ability::ALL
        .into_iter()
        .filter(|ability| {
            eqmac::known(
                *ability,
                player.skills.as_deref().unwrap(),
                player.race,
                player.class,
            )
        })
        .collect();
    assert_eq!(
        offered,
        [
            Ability::Kick,
            Ability::Sneak,
            Ability::Mend,
            Ability::SenseHeading
        ]
    );
    assert!(decoded_profile(&data[..3188], "Example").is_err());
    assert!(decoded_profile(&data, "Other").is_err());
    data.push(0);
    assert!(decoded_profile(&data, "Example").is_err());
}

#[test]
fn eqmac_skill_changes_reach_both_policies_without_truncating_unknown_values() {
    use crate::message::{self, Message};
    for (skill_id, value) in [
        (30u32, 58u32),
        (25, 254),
        (100, 42),
        (u32::MAX, 0x1234_5678),
    ] {
        let mut body = skill_id.to_le_bytes().to_vec();
        body.extend(value.to_le_bytes());
        for messages in [message::eqmac(0x8941, &body), message::quarm(0x8941, &body)] {
            assert!(matches!(
                &messages[..],
                [Message::Event(WorldEvent::Skill { skill_id: id, value: rank })]
                    if *id == skill_id && *rank == value
            ));
        }
    }
    for length in [0, 1, 7, 9, 12] {
        assert!(updates(0x8941, &vec![0; length]).is_err());
    }
}

#[test]
fn profile_attributes_preserve_signed_width_and_field_order() {
    let mut data = vec![0; PROFILE_SIZE];
    data[6..13].copy_from_slice(b"Example");
    data[144..146].copy_from_slice(&14u16.to_le_bytes());
    for (index, value) in [71i16, 82, 93, 104, 115, 126, -7].into_iter().enumerate() {
        let offset = 164 + index * 2;
        data[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
    }
    let player = decoded_profile(&data, "Example").unwrap();
    assert_eq!(player.class, Some(14));
    assert_eq!(
        player.base_attributes,
        Some(BaseAttributes {
            strength: 71,
            stamina: 82,
            charisma: 93,
            dexterity: 104,
            intelligence: 115,
            agility: 126,
            wisdom: -7,
        })
    );
    assert!(decoded_profile(&data[..177], "Example").is_err());
}

#[test]
fn the_profile_lists_the_languages_the_servers_fill() {
    let mut data = vec![0; PROFILE_SIZE];
    data[6..13].copy_from_slice(b"Example");
    // The Common Tongue at 100, language 25, the last the servers fill, at
    // 10, and a byte of the field's room past it, which none fills.
    data[284] = 100;
    data[284 + 25] = 10;
    data[284 + 26] = 99;
    let player = decoded_profile(&data, "Example").unwrap();
    let languages = player.languages.unwrap();
    assert_eq!(languages.len(), 26);
    assert_eq!((languages[0], languages[25]), (100, 10));
    assert_eq!(player.disciplines, None);
}

#[test]
fn the_profile_lists_the_players_group_without_its_leader() {
    let mut data = vec![0; PROFILE_SIZE];
    data[6..13].copy_from_slice(b"Example");
    assert_eq!(decoded_group(&data).unwrap(), None);
    // Six places from 5012, the player's own among them.
    data[5012..5019].copy_from_slice(b"Example");
    assert_eq!(decoded_group(&data).unwrap(), None);
    data[5076..5082].copy_from_slice(b"Friend");
    data[5332..5337].copy_from_slice(b"Other");
    assert_eq!(
        decoded_group(&data).unwrap(),
        Some(crate::group::GroupUpdate::Members {
            leader: String::new(),
            members: vec!["Friend".into(), "Other".into()],
        })
    );
    assert!(decoded_group(&data[..5396]).is_err());
    // The synthetic profile is in no group.
    assert_eq!(profile_group(&hex::decode(PROFILE).unwrap()).unwrap(), None);
    assert!(profile_group(&[0; 4]).is_err());
}

#[test]
fn the_synthetic_profile_shares_no_looted_coins() {
    assert!(!profile_auto_split(&hex::decode(PROFILE).unwrap()).unwrap());
    assert!(profile_auto_split(&[0; 4]).is_err());
}
const PROFILE: &str = "ae05f5a6083907c71a8fa0b9df18601d2fadb4d6b80a3099d83162b5c95015d3bd8bd662ad969f16538260e8249c5a9d1c78803e51a3f8d3d48f5ca3fb28b2bff7a48403366d5c880b3422059ae86574971744def74907496b270882";
const SPAWNS: &str = "28e67b5d096069468c09009a236b6b8bace06fcd5ad543cb0f2173178769ee91ddec0b81713d9ef952c724020b109b20e8bbf4f4b5b2e79e";

#[test]
fn synthetic_profile_decrypts_and_projects_only_known_fields() {
    let wire = hex::decode(PROFILE).unwrap();
    let player = profile(&wire, "Example").unwrap();
    assert_eq!(
        (player.race, player.gender, player.level, player.mana),
        (4, 1, 12, 123)
    );
    assert_eq!(
        player.position,
        Position {
            x: -11.5,
            y: 22.5,
            z: 3.25,
            heading: 384.0
        }
    );
    assert_eq!(player.memorized_spells[..2], [Some(42), None]);
    assert_eq!(player.skills, Some(vec![0; 100]));
    assert!(profile(&wire, "Other").is_err());
    assert!(spawns(&wire).is_err());
    let mut broken = wire.clone();
    broken[3] ^= 128;
    assert!(profile(&broken, "Example").is_err());
    for len in 0..8 {
        assert!(profile(&wire[..len], "Example").is_err());
    }
}
#[test]
fn synthetic_spawn_batch_preserves_units_identity_and_visibility() {
    let SpawnBatch { spawns, unreadable } = spawns(&hex::decode(SPAWNS).unwrap()).unwrap();
    assert_eq!(unreadable, Vec::<String>::new());
    assert_eq!(spawns.len(), 2);
    assert_eq!(spawns[0].spawn_id, 7);
    assert_eq!(spawns[0].kind, SpawnKind::Player);
    assert_eq!(spawns[1].kind, SpawnKind::Npc);
    assert!(!spawns[0].invisible && spawns[1].invisible);
    assert_eq!(
        spawns[0].position,
        Position {
            x: 123.0,
            y: -210.0,
            z: -32.5,
            heading: 384.0
        }
    );
}
#[test]
fn a_spawn_says_whose_pet_it_is() {
    use crate::message::{self, Message};
    // A pet of spawn 7 at +18 (petOwnerId), and a spawn with no owner, in
    // both packets that carry spawn records: the zone's list and a new spawn.
    let mut data = vec![0; SPAWN_SIZE * 2];
    for (record, (id, owner)) in data
        .as_chunks_mut::<SPAWN_SIZE>()
        .0
        .iter_mut()
        .zip([(20u16, 0x0107u16), (21, 0)])
    {
        record[76..78].copy_from_slice(&id.to_le_bytes());
        record[86] = 1;
        record[18..20].copy_from_slice(&owner.to_le_bytes());
    }
    for opcode in [0x5f41, 0x6b42] {
        let [Message::Event(WorldEvent::Spawns(spawns))] =
            &message::eqmac(opcode, &packed_spawns(&data))[..]
        else {
            panic!("no spawns from {opcode:#06x}");
        };
        assert_eq!(spawns[0].pet_owner, Some(0x0107), "{opcode:#06x}");
        assert_eq!(spawns[1].pet_owner, None, "{opcode:#06x}");
        assert_eq!(crate::pets::owned_pet(0x0107, spawns.iter()), Some(20));
    }
    // One new spawn alone.
    let [Message::Event(WorldEvent::Spawns(one))] =
        &message::eqmac(0x6b42, &packed_spawns(&data[..SPAWN_SIZE]))[..]
    else {
        panic!("no spawn");
    };
    assert_eq!(one[0].pet_owner, Some(0x0107));
}

#[test]
fn a_spawn_that_does_not_read_costs_no_other() {
    use crate::message::{self, Message, Part};
    let mut data = vec![0; SPAWN_SIZE * 3];
    for (record, id) in data
        .as_chunks_mut::<SPAWN_SIZE>()
        .0
        .iter_mut()
        .zip([20u16, 0, 22])
    {
        record[76..78].copy_from_slice(&id.to_le_bytes());
        record[86] = 1;
    }
    let messages = message::eqmac(0x5f41, &packed_spawns(&data));
    let [Message::Unreadable {
        part: Part::World,
        error,
    }, Message::Event(WorldEvent::Spawns(spawns))] = &messages[..]
    else {
        panic!("{messages:?}");
    };
    assert_eq!(
        spawns
            .iter()
            .map(|spawn| spawn.spawn_id)
            .collect::<Vec<_>>(),
        [20, 22]
    );
    assert!(error.contains("record 2 (spawn 0)"), "{error}");
}

/// Packs spawn records as the Mac servers send them: compressed, the first
/// and middle words swapped, then each whole word enciphered (the inverse
/// of `unpack` for spawns).
fn packed_spawns(data: &[u8]) -> Vec<u8> {
    const CONSTANT: u64 = 0x6593_65e7;
    let mut bytes = miniz_oxide::deflate::compress_to_vec_zlib(data, 6);
    let (words, _) = bytes.as_chunks_mut::<8>();
    words.swap(0, words.len() / 2);
    let mut key = 0u64;
    for word in words.iter_mut() {
        let plain = u64::from_le_bytes(*word);
        let cipher = plain
            .rotate_left(29)
            .wrapping_add(CONSTANT)
            .rotate_left(14)
            .wrapping_sub(key);
        key = key.wrapping_add(plain).wrapping_sub(CONSTANT);
        *word = cipher.to_le_bytes();
    }
    bytes
}

#[test]
fn a_spawn_says_its_class_and_level() {
    // As TAKP's patch sends them: a merchant (32 for the server's 41) of
    // level 30, a banker (16 for 40) of level 50, a guildmaster (20 for 23),
    // and a cleric (2), whose class passes as it is.
    let mut data = vec![0; SPAWN_SIZE * 4];
    for (record, (id, class, level)) in data.as_chunks_mut::<SPAWN_SIZE>().0.iter_mut().zip([
        (9u16, 32u8, 30u8),
        (10, 16, 50),
        (11, 20, 40),
        (12, 2, 1),
    ]) {
        record[76..78].copy_from_slice(&id.to_le_bytes());
        record[86] = 1;
        record[87] = class;
        record[89] = level;
    }
    let spawns = decoded_spawns(&data).unwrap().spawns;
    assert_eq!(
        spawns
            .iter()
            .map(|spawn| (spawn.spawn_id, spawn.class, spawn.level))
            .collect::<Vec<_>>(),
        [
            (9, Some(41), 30),
            (10, Some(40), 50),
            (11, Some(23), 40),
            (12, Some(2), 1)
        ]
    );
    assert!(decoded_spawns(&data[1..]).is_err());
    // The record's light and fly mode reach the spawn's look.
    data[94] = 2;
    data[100] = 2;
    let look = decoded_spawns(&data).unwrap().spawns[0].appearance;
    assert_eq!(
        (look.light, look.fly_mode),
        (2, crate::appearance::FlyMode::Levitating)
    );
}

#[test]
fn a_spawn_says_whether_it_can_be_targeted() {
    use crate::message::{self, Message};
    // The body type at +78 (`bodytype`), in both packets that carry spawn
    // records: a humanoid, a trap, and an unseen trigger.
    let mut data = vec![0; SPAWN_SIZE * 3];
    for (record, (id, body)) in
        data.as_chunks_mut::<SPAWN_SIZE>()
            .0
            .iter_mut()
            .zip([(20u16, 1u16), (21, 65), (22, 67)])
    {
        record[76..78].copy_from_slice(&id.to_le_bytes());
        record[78..80].copy_from_slice(&body.to_le_bytes());
        record[86] = 1;
    }
    let rules = crate::GameDialect::EqMac.targeting().unwrap();
    for opcode in [0x5f41, 0x6b42] {
        let [Message::Event(WorldEvent::Spawns(spawns))] =
            &message::eqmac(opcode, &packed_spawns(&data))[..]
        else {
            panic!("no spawns from {opcode:#06x}");
        };
        assert_eq!(
            spawns
                .iter()
                .map(|spawn| (spawn.body_type, rules.refuses(spawn.body_type)))
                .collect::<Vec<_>>(),
            [(Some(1), false), (Some(65), false), (Some(67), true)],
            "{opcode:#06x}"
        );
    }
}

#[test]
fn updates_reject_partial_batches_and_preserve_negative_positions() {
    let mut update = [0; 15];
    update[..2].copy_from_slice(&7u16.to_le_bytes());
    update[3] = 255;
    update[5..7].copy_from_slice(&(-20i16).to_le_bytes());
    update[7..9].copy_from_slice(&42i16.to_le_bytes());
    update[9..11].copy_from_slice(&(-123i16).to_le_bytes());
    let expected = WorldEvent::Position {
        spawn_id: 7,
        position: Position {
            x: 42.0,
            y: -20.0,
            z: -12.3,
            heading: 510.0,
        },
        velocity: [0.0; 3],
        forward: 0.0,
        turn: 0.0,
    };
    assert_eq!(updates(0xf340, &update).unwrap(), vec![expected.clone()]);
    let mut batch = 2u32.to_le_bytes().to_vec();
    batch.extend(update);
    batch.extend(update);
    assert_eq!(
        updates(0x9f40, &batch).unwrap(),
        vec![expected.clone(), expected]
    );
    batch.pop();
    assert!(updates(0x9f40, &batch).is_err());
    assert!(updates(0x9f40, &u32::MAX.to_le_bytes()).is_err());
    assert!(updates(0xf340, &[0; 15]).is_err());
    assert!(
        updates(0x1234, &[]).unwrap().is_empty(),
        "an unknown opcode decodes to nothing"
    );
    assert_eq!(
        updates(0x2940, &7u16.to_le_bytes()).unwrap(),
        vec![WorldEvent::Despawn(7)]
    );
}
#[test]
fn own_entry_uses_corrected_position_and_id_comes_only_from_announcement() {
    let mut entry = [0; 356];
    entry[5..12].copy_from_slice(b"Example");
    entry[80..84].copy_from_slice(&42.0f32.to_le_bytes());
    entry[88..92].copy_from_slice(&128.0f32.to_le_bytes());
    assert_eq!(
        own_spawn(&entry, "Example").unwrap().position,
        Position {
            x: 42.0,
            y: 0.0,
            z: 0.0,
            heading: 256.0
        }
    );
    assert!(own_spawn(&entry, "Other").is_err());
    entry[244..248].copy_from_slice(&f32::NAN.to_le_bytes());
    assert!(own_spawn(&entry, "Example").is_err());
    assert_eq!(assigned_id(&[0, 0, 16, 0, 7, 0, 0, 0]).unwrap(), Some(7));
    assert_eq!(assigned_id(&[0, 0, 0, 1, 7, 0, 4, 0]).unwrap(), None);
    assert!(assigned_id(&[0, 0, 16, 0, 0, 0, 0, 0]).is_err());
}
#[test]
fn health_updates_provide_absolute_and_percentage_values() {
    let mut body = 7u32.to_le_bytes().to_vec();
    body.extend(75i32.to_le_bytes());
    body.extend(150i32.to_le_bytes());
    assert_eq!(
        updates(0xb240, &body).unwrap(),
        vec![
            WorldEvent::HitPoints {
                spawn_id: 7,
                current: 75,
                maximum: 150,
                items: ItemHitPoints::LeftOutOfCurrent,
            },
            WorldEvent::HealthPercent {
                spawn_id: 7,
                percent: 50
            }
        ]
    );
    body[8..12].fill(0);
    assert!(updates(0xb240, &body).is_err());
    for (op, len) in [(0xf340, 15), (0xb240, 12), (0x9941, 4), (0x2940, 2)] {
        for n in 0..len {
            assert!(updates(op, &vec![0; n]).is_err());
        }
    }
}

#[test]
fn visibility_and_mana_use_eqmac_fields_without_inventing_endurance() {
    assert_eq!(
        updates(0xf540, &[7, 0, 3, 0, 1, 0, 0, 0]).unwrap(),
        vec![WorldEvent::Visibility {
            spawn_id: 7,
            state: crate::vision::Invisibility::EqMac(1)
        }]
    );
    assert_eq!(
        updates(0xf540, &[7, 0, 3, 0, 0, 0, 0, 0]).unwrap(),
        vec![WorldEvent::Visibility {
            spawn_id: 7,
            state: crate::vision::Invisibility::EqMac(0)
        }]
    );
    assert_eq!(
        updates(0x7f41, &[123, 0, 255, 255]).unwrap(),
        vec![
            WorldEvent::Spell(SpellUpdate::Mana {
                spell_id: 0xffff,
                keep_casting: false
            }),
            WorldEvent::Mana(123)
        ]
    );
    // The player's own mana between casts names their spawn first.
    assert_eq!(
        updates(0x1942, &[7, 0, 200, 0]).unwrap(),
        vec![WorldEvent::Mana(200)]
    );
    assert!(updates(0x1942, &[7, 0, 200]).is_err());
    assert!(profile(&hex::decode(PROFILE).unwrap(), "Example")
        .unwrap()
        .endurance
        .is_none());
}

#[test]
fn spell_notices_read_as_the_spell_news_every_wire_gives() {
    use crate::buffs::{BuffUpdate, SpellEffect, UNKNOWN_SLOT};
    assert_eq!(
        updates(0xa940, &[7, 0, 42, 0, 0xd0, 0x07, 0, 0]).unwrap(),
        vec![WorldEvent::Spell(SpellUpdate::Began {
            caster_id: 7,
            spell_id: 42,
            duration_ms: 2000
        })]
    );
    assert_eq!(
        updates(0x3542, &[173, 0, 13, 0]).unwrap(),
        vec![WorldEvent::Spell(SpellUpdate::Interrupted {
            caster_id: 0,
            message_id: 173,
            caster_name: None
        })]
    );
    let mut refresh = [0; 12];
    refresh[4..8].copy_from_slice(&42u32.to_le_bytes());
    refresh[8..].copy_from_slice(&3u32.to_le_bytes());
    assert_eq!(
        updates(0x8241, &refresh).unwrap(),
        vec![WorldEvent::Spell(SpellUpdate::BarRefresh {
            slot: 0,
            spell_id: 42,
            reduction_ms: 0
        })]
    );
    assert_eq!(
        updates(0xce41, &[1, 0, 0, 0, 2, 0, 0, 0]).unwrap(),
        vec![WorldEvent::Spell(SpellUpdate::BookSwap { from: 1, to: 2 })]
    );
    assert_eq!(
        updates(0x4a42, &[1, 0, 0, 0, 1, 0, 0, 0]).unwrap(),
        vec![WorldEvent::Spell(SpellUpdate::BookDeletion {
            slot: 1,
            success: true
        })]
    );
    // A spell taking hold on spawn 7, and an action of another kind, which
    // is no spell: the action is read beside the updates.
    let mut action = [0; 36];
    action[..2].copy_from_slice(&7u16.to_le_bytes());
    action[24] = 231;
    action[30..32].copy_from_slice(&42u16.to_le_bytes());
    action[33] = 4;
    assert!(matches!(
        &crate::message::eqmac(0x4640, &action)[..],
        [crate::message::Message::Event(WorldEvent::SpellEffect(
            SpellEffect {
                target_id: 7,
                spell_id: 42,
                effect_flag: 4,
                ..
            }
        ))]
    ));
    action[24] = 1;
    assert!(matches!(
        crate::message::eqmac(0x4640, &action)[..],
        [crate::message::Message::UnknownKind(1)]
    ));
    assert_eq!(updates(0x4640, &action).unwrap(), []);
    // A fade, by spell.
    let mut fade = [0; 20];
    fade[2] = 2;
    fade[6..8].copy_from_slice(&42u16.to_le_bytes());
    fade[16] = 1;
    assert_eq!(
        updates(0x3241, &fade).unwrap(),
        vec![WorldEvent::Buff(BuffUpdate {
            applies: crate::buffs::Applies::Received,
            record_type: 2,
            spell_id: 42,
            entity_id: 0,
            slot: UNKNOWN_SLOT,
            buff: None
        })]
    );
    for opcode in [0xa940, 0x3542, 0x8241, 0x4a42, 0xce41, 0x3241] {
        assert!(updates(opcode, &[0; 3]).is_err());
    }
    assert!(matches!(
        crate::message::eqmac(0x4640, &[0; 3])[..],
        [crate::message::Message::Unreadable { .. }]
    ));
}

#[test]
fn the_servers_hold_on_the_player_is_read_from_its_messages() {
    use std::time::Duration;
    assert_eq!(
        updates(0x5b41, &3000u32.to_le_bytes()).unwrap(),
        [WorldEvent::Stun(Some(Duration::from_secs(3)))]
    );
    assert_eq!(updates(0x5b41, &[0; 4]).unwrap(), [WorldEvent::Stun(None)]);
    let mut charm = [0u8; 6];
    charm[2..4].copy_from_slice(&7u16.to_le_bytes());
    assert_eq!(
        updates(0x4442, &charm).unwrap(),
        [WorldEvent::Charm(crate::control::Charm {
            owner_id: None,
            pet_id: 7,
            charmed: false,
        })]
    );
    // The freeze and unfreeze carry the player's name, which is not read.
    let mut name = [0u8; 65];
    name[..6].copy_from_slice(b"Tester");
    assert_eq!(
        updates(0x6a40, &name).unwrap(),
        [WorldEvent::Controlled(true)]
    );
    assert_eq!(
        updates(0x6b40, &name).unwrap(),
        [WorldEvent::Controlled(false)]
    );
    assert_eq!(
        updates(0xb040, &[]).unwrap(),
        [WorldEvent::Controlled(false)]
    );
    assert_eq!(updates(0xa941, &[]).unwrap(), [WorldEvent::Berserk(true)]);
    assert_eq!(updates(0xaa41, &[]).unwrap(), [WorldEvent::Berserk(false)]);
    for opcode in [0x5b41, 0x4442, 0x6a40, 0x6b40] {
        assert!(updates(opcode, &[0; 3]).is_err());
    }
    for opcode in [0xb040, 0xa941, 0xaa41] {
        assert!(updates(opcode, &[0]).is_err());
    }
}

#[test]
fn the_target_the_server_sets_or_echoes_is_read() {
    assert_eq!(
        updates(0xfe41, &581u16.to_le_bytes()).unwrap(),
        [WorldEvent::Target(Some(581))]
    );
    // The echo of the player's own clearing.
    assert_eq!(
        updates(0x6241, &[0; 2]).unwrap(),
        [WorldEvent::Target(None)]
    );
    for opcode in [0xfe41, 0x6241] {
        assert!(updates(opcode, &[0; 4]).is_err());
    }
}

#[test]
fn a_quest_reward_is_read() {
    let mut body = [0u8; 48];
    body[..2].copy_from_slice(&581u16.to_le_bytes());
    body[28..32].copy_from_slice(&2i32.to_le_bytes());
    assert_eq!(
        updates(0x8040, &body).unwrap(),
        [WorldEvent::Reward(crate::rewards::Reward {
            giver_id: Some(581),
            coins: crate::world::Coins {
                platinum: 2,
                ..crate::world::Coins::default()
            },
            ..crate::rewards::Reward::default()
        })]
    );
    assert!(updates(0x8040, &[0; 47]).is_err());
}

#[test]
fn a_sacrifice_offer_is_read() {
    let body: Vec<u8> = [581u32, 7, 0]
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect();
    assert!(matches!(
        &updates(0xea41, &body).unwrap()[..],
        [WorldEvent::SacrificeOffer(offer)] if offer.caster_id == 581
    ));
    assert!(updates(0xea41, &body[..11]).is_err());
}

#[test]
fn a_discipline_begins_and_ends() {
    assert_eq!(
        updates(0xf241, &[30, 0, 0, 0]).unwrap(),
        [WorldEvent::Discipline(Some(30))]
    );
    assert_eq!(
        updates(0xf241, &[0; 4]).unwrap(),
        [WorldEvent::Discipline(None)]
    );
    assert!(updates(0xf241, &[30]).is_err());
}

#[test]
fn a_skills_button_is_ready_again() {
    // Mend, skill 32, with the timer 0 the servers send.
    let body = [32, 0, 0, 0, 0, 0, 0, 0];
    assert_eq!(
        updates(0x3d42, &body).unwrap(),
        [
            WorldEvent::SkillReset(crate::abilities::eqmac::SkillReset {
                skill: 32,
                padding: 0,
                timer: 0
            }),
            WorldEvent::SkillReady(32)
        ]
    );
    assert!(updates(0x3d42, &body[..4]).is_err());
}

#[test]
fn the_end_of_hiding_is_read_and_carries_nothing() {
    assert_eq!(
        updates(0x5a41, &[]).unwrap(),
        [WorldEvent::HideAndSneakEnded]
    );
    assert!(updates(0x5a41, &[0]).is_err());
}

#[test]
fn the_profile_says_the_buffs_the_book_and_each_gems_reuse_left() {
    use crate::message::{eqmac, Message};
    let mut data = vec![0; PROFILE_SIZE];
    data[6..13].copy_from_slice(b"Example");
    // A buff in the third slot, spell 73 in the book's first and 1.5 s left
    // on the second gem.
    data[636..646].copy_from_slice(&[2, 12, 10, 0, 42, 0, 30, 0, 0, 0]);
    data[1846..1848].copy_from_slice(&73i16.to_le_bytes());
    data[4976..4980].copy_from_slice(&1500u32.to_le_bytes());
    let player = decoded_profile(&data, "Example").unwrap();
    assert_eq!(player.spell_refresh_ms, Some([0, 1500, 0, 0, 0, 0, 0, 0]));
    let events = decoded_spells(&data).unwrap();
    assert!(matches!(
        &events[..],
        [WorldEvent::BuffSnapshot(buffs), WorldEvent::SpellBook(book)]
            if buffs.len() == 15
                && buffs[2].as_ref().map(|buff| buff.spell_id) == Some(42)
                && book.slots().len() == 256
                && book.slots()[0] == Some(73)
    ));
    assert!(decoded_spells(&data[1..]).is_err());
    // Twelve gold carried, two platinum on the cursor and a copper banked.
    data[2928..2932].copy_from_slice(&12i32.to_le_bytes());
    data[2956..2960].copy_from_slice(&2i32.to_le_bytes());
    data[2952..2956].copy_from_slice(&1i32.to_le_bytes());
    assert!(matches!(
        &decoded_coins(&data).unwrap()[..],
        [
            WorldEvent::Coins(carried),
            WorldEvent::CoinsElsewhere { cursor, bank, .. },
        ] if carried.gold == 12 && cursor.platinum == 2 && bank.copper == 1
    ));
    // The synthetic profile, as the zone sends it: no buffs, an empty book,
    // no gem waiting, no coins, and its bind point.
    let wire = hex::decode(PROFILE).unwrap();
    assert!(matches!(
        &eqmac(ZONE_PLAYER_PROFILE, &wire)[..],
        [
            Message::Event(WorldEvent::BuffSnapshot(buffs)),
            Message::Event(WorldEvent::SpellBook(book)),
            Message::Event(WorldEvent::Coins(carried)),
            Message::Event(WorldEvent::CoinsElsewhere { cursor, bank, .. }),
            Message::Event(WorldEvent::Nourishment(_)),
            Message::Event(WorldEvent::AutoSplit(false)),
            Message::Bind(bind),
            Message::Event(WorldEvent::BoundIn { zone_id }),
            Message::AlternateAdvancement(crate::alternate_advancement::Update::MacSelections(
                Some(_)
            )),
            Message::AlternateAdvancement(crate::alternate_advancement::Update::MacPoints(Some(_))),
            Message::VehicleName(None),
        ] if *zone_id == bind.zone_id
            && buffs.iter().all(Option::is_none)
            && book.slots().iter().all(Option::is_none)
            && carried.is_empty()
            && cursor.is_empty()
            && bank.is_empty()
    ));
    assert_eq!(
        profile(&wire, "Example").unwrap().spell_refresh_ms,
        Some([0; 8])
    );
    // An unpacked profile naming the boat the player rode (`boat`, +3256).
    let mut aboard = vec![0; PROFILE_SIZE];
    assert_eq!(crate::boats::riders::eqmac_profile_name(&aboard), None);
    aboard[3256..3256 + 14].copy_from_slice(b"Maidens_Voyage");
    aboard[3256 + 14..3256 + 32].fill(b'x');
    aboard[3256 + 14] = 0;
    assert_eq!(
        crate::boats::riders::eqmac_profile_name(&aboard).as_deref(),
        Some("Maidens_Voyage")
    );
    assert_eq!(profile_vehicle(&[0; 7]), None);
}

#[test]
fn dll_version_ignores_other_features_responses_and_malformed_messages() {
    let request = [0, 0, 0, 1, 0, 0, 4, 0];
    for length in 0..8 {
        assert!(dll_version_reply(&request[..length]).is_none());
    }
    let mut oversized = request.to_vec();
    oversized.push(0);
    assert!(dll_version_reply(&oversized).is_none());
    for (offset, value) in [
        (0, 1),
        (2, 1),
        (3, 0),
        (6, 2),
        (6, 3),
        (6, 5),
        (6, 7),
        (6, 255),
        (7, 128),
    ] {
        let mut other = request;
        other[offset] = value;
        assert!(dll_version_reply(&other).is_none());
    }
    let mut arbitrary_value = request;
    arbitrary_value[4..6].fill(255);
    assert_eq!(
        dll_version_reply(&arbitrary_value),
        Some([0, 0, 0, 1, 7, 0, 4, 128])
    );
}

#[test]
fn merchant_packets_read_as_the_merchant_news_every_wire_gives() {
    use crate::merchant::{MerchantUpdate, EQMAC_BUY_OPCODE, EQMAC_END_CONFIRM_OPCODE};
    let mut echo = [0; 16];
    echo[4] = 3;
    echo[8] = 2;
    echo[12..].copy_from_slice(&60u32.to_le_bytes());
    assert_eq!(
        updates(EQMAC_BUY_OPCODE, &echo).unwrap(),
        vec![WorldEvent::Merchant(MerchantUpdate::Bought {
            slot: 3,
            quantity: 2,
            price: 60
        })]
    );
    assert_eq!(
        updates(EQMAC_END_CONFIRM_OPCODE, &[0x0a, 0x66]).unwrap(),
        vec![WorldEvent::Merchant(MerchantUpdate::Closed)]
    );
    assert!(updates(EQMAC_BUY_OPCODE, &echo[..15]).is_err());
}

#[test]
fn camping_logging_out_and_a_stance_are_eqmacs_own_packets() {
    use crate::command::Posture;
    assert_eq!(camp().opcode, 0x0742);
    assert_eq!(camp().body.len(), 0);
    assert_eq!((logout().opcode, logout().body.len()), (ZONE_LOGOUT, 0));
    let sitting = posture(7, Posture::Sitting).unwrap();
    assert_eq!(sitting.opcode, ZONE_SPAWN_APPEARANCE);
    assert_eq!(sitting.body, [7, 0, 14, 0, 110, 0, 0, 0]);
    assert!(posture(0, Posture::Standing).is_err());
}

#[test]
fn a_position_update_lays_out_what_takp_reads() {
    use crate::movement::PositionPacket;
    let sample = PositionPacket {
        spawn_id: 7,
        sequence: 3,
        position: Position {
            x: -12.6,
            y: 456.9,
            z: 3.75,
            heading: 300.0,
        },
        delta: [-1.5, 2.25, -0.5],
        animation: 24,
        delta_heading: -2,
    };
    let packet = client_update(&sample).unwrap();
    assert_eq!(packet.opcode, ZONE_CLIENT_UPDATE);
    let body = packet.body;
    assert_eq!(body.len(), 15);
    assert_eq!(&body[..5], &[7, 0, 24, 150, 0xfe]);
    // y and x with a half added, and z in tenths, each cut toward zero:
    // 457.4, -12.1 and 37.5.
    assert_eq!(i16::from_le_bytes([body[5], body[6]]), 457);
    assert_eq!(i16::from_le_bytes([body[7], body[8]]), -12);
    assert_eq!(i16::from_le_bytes([body[9], body[10]]), 37);
    // Below zero the half moves toward zero: -13 sends -12, and -0.7 sends 0.
    let edge = client_update(&PositionPacket {
        position: Position {
            x: -0.7,
            y: -13.0,
            ..sample.position
        },
        ..sample
    })
    .unwrap()
    .body;
    assert_eq!(i16::from_le_bytes([edge[5], edge[6]]), -12);
    assert_eq!(i16::from_le_bytes([edge[7], edge[8]]), 0);
    // TAKP unpacks the velocity: x from bits 22 to 31, z from 11 to 21 and
    // y from 0 to 10, each a signed count of sixteenths.
    let value = u32::from_le_bytes(body[11..15].try_into().unwrap());
    let signed = |bits: u32, width: u32| {
        let value = i32::try_from(bits).unwrap();
        let value = if bits & (1 << (width - 1)) == 0 {
            value
        } else {
            value - (1 << width)
        };
        f32::from(i16::try_from(value).unwrap()) / 16.0
    };
    assert!((signed(value >> 22, 10) + 1.5).abs() < f32::EPSILON);
    assert!((signed((value >> 11) & 0x7ff, 11) + 0.5).abs() < f32::EPSILON);
    assert!((signed(value & 0x7ff, 11) - 2.25).abs() < f32::EPSILON);
    // A turn and speed beyond a byte are held at its ends.
    let fast = PositionPacket {
        animation: 300,
        delta_heading: -300,
        ..sample
    };
    assert_eq!(&client_update(&fast).unwrap().body[2..5], &[127, 150, 0x80]);
    assert!(client_update(&PositionPacket {
        spawn_id: 0,
        ..sample
    })
    .is_err());
}

#[test]
fn a_position_update_carries_its_motion_in_units_per_second() {
    use crate::movement::PositionPacket;
    let sample = PositionPacket {
        spawn_id: 7,
        sequence: 0,
        position: Position {
            x: 10.0,
            y: 20.0,
            z: 3.0,
            heading: 300.0,
        },
        // Units per 50 ms tick, at the ends the program clamps them to.
        delta: [-32.0, 63.0, -64.0],
        animation: 7,
        delta_heading: 0,
    };
    let body = client_update(&sample).unwrap().body;
    let [WorldEvent::Position {
        velocity, forward, ..
    }] = &updates(0xf340, &body).unwrap()[..]
    else {
        panic!("expected one position");
    };
    // Twenty ticks a second.
    assert_eq!(*velocity, [-640.0, 1260.0, -1280.0]);
    // The speed byte is the forward input in tenths.
    assert!((forward - 0.7).abs() < 1e-6, "{forward}");
    let still = client_update(&PositionPacket {
        delta: [0.0; 3],
        ..sample
    })
    .unwrap()
    .body;
    let [WorldEvent::Position { velocity, .. }] = &updates(0xf340, &still).unwrap()[..] else {
        panic!("expected one position");
    };
    assert_eq!(*velocity, [0.0; 3]);
}

#[test]
fn the_client_answers_only_version_checks_by_itself() {
    let request = [0, 0, 0, 1, 0, 0, 4, 0];
    let reply = answer(ZONE_SPAWN_APPEARANCE, &request).unwrap();
    assert_eq!(reply.opcode, ZONE_SPAWN_APPEARANCE);
    assert_eq!(reply.body, dll_version_message(true));
    // Its own reply, another appearance or another opcode needs no answer.
    assert!(answer(ZONE_SPAWN_APPEARANCE, &dll_version_message(true)).is_none());
    assert!(answer(ZONE_SPAWN_APPEARANCE, &[7, 0, 16, 0, 7, 0, 0, 0]).is_none());
    assert!(answer(ZONE_WEATHER, &request).is_none());
}

#[test]
fn a_zone_request_names_the_zone_place_and_reason() {
    let mut body = [0; 24];
    body[..4].copy_from_slice(&2u32.to_le_bytes());
    body[4..8].copy_from_slice(&(-162.0f32).to_le_bytes());
    body[8..12].copy_from_slice(&(-259.0f32).to_le_bytes());
    body[12..16].copy_from_slice(&3.75f32.to_le_bytes());
    body[16..20].copy_from_slice(&64.0f32.to_le_bytes());
    body[20..].copy_from_slice(&11u32.to_le_bytes());
    let offer = zone_request(&body).unwrap();
    assert_eq!((offer.zone_id, offer.instance_id, offer.reason), (2, 0, 11));
    assert_eq!(
        offer.position,
        Position {
            x: -259.0,
            y: -162.0,
            z: 3.75,
            heading: 64.0
        }
    );
    assert!(offer.solicited && !offer.to_bind);
    assert!(zone_request(&body[..23]).is_err());
    body[..4].copy_from_slice(&70_000u32.to_le_bytes());
    assert!(zone_request(&body).is_err());
}

#[test]
fn quarms_move_to_bind_names_the_zone_and_place_without_a_heading() {
    let mut body = [0; 152];
    body[..7].copy_from_slice(b"Example");
    body[64..71].copy_from_slice(b"Example");
    body[132..136].copy_from_slice(&4u32.to_le_bytes());
    body[136..140].copy_from_slice(&(-162.0f32).to_le_bytes());
    body[140..144].copy_from_slice(&(-259.0f32).to_le_bytes());
    body[144..148].copy_from_slice(&3.75f32.to_le_bytes());
    let offer = to_bind(&body).unwrap();
    assert_eq!((offer.zone_id, offer.instance_id, offer.reason), (4, 0, 0));
    assert_eq!(
        offer.position,
        Position {
            x: -259.0,
            y: -162.0,
            z: 3.75,
            heading: 0.0
        }
    );
    assert!(offer.solicited && offer.to_bind);
    assert!(to_bind(&body[..151]).is_err());
    body[144..148].copy_from_slice(&f32::NAN.to_le_bytes());
    assert!(to_bind(&body).is_err());
    body[144..148].copy_from_slice(&3.75f32.to_le_bytes());
    body[132..136].copy_from_slice(&70_000u32.to_le_bytes());
    assert!(to_bind(&body).is_err());
}

#[test]
fn the_time_of_day_is_news() {
    let mut body = vec![13, 0, 1, 1];
    body.extend_from_slice(&3100u16.to_le_bytes());
    assert!(matches!(
        updates(ZONE_TIME_OF_DAY, &body).unwrap().as_slice(),
        [WorldEvent::TimeOfDay(time)] if time.hour == 12
    ));
    assert!(updates(ZONE_TIME_OF_DAY, &body[..4]).is_err());
}

#[test]
fn zoning_asks_with_the_76_byte_request_and_reads_the_answer() {
    let request = zone_change("Example", 2, 0).unwrap();
    assert_eq!((request.opcode, request.body.len()), (ZONE_CHANGE, 76));
    assert_eq!(&request.body[..8], b"Example\0");
    assert_eq!(request.body[64..68], 2u32.to_le_bytes());
    assert_eq!(request.body[68..76], [0; 8]);
    assert!(zone_change("", 2, 0).is_err());
    let mut answer = request.body;
    answer[72..76].copy_from_slice(&1i32.to_le_bytes());
    let read = zone_answer(&answer).unwrap();
    assert_eq!(
        (read.character.as_str(), read.zone_id, read.instance_id),
        ("Example", 2, 0)
    );
    assert_eq!((read.position, read.success), (None, 1));
    assert!(zone_answer(&answer[..75]).is_err());
    answer[64..68].copy_from_slice(&70_000u32.to_le_bytes());
    assert!(zone_answer(&answer).is_err());
}

#[test]
fn departing_saves_in_192_bytes_and_names_the_spawn_in_16_bits() {
    assert_eq!(
        (save_on_zone().opcode, save_on_zone().body),
        (ZONE_SAVE_ON_ZONE, vec![0; 192])
    );
    assert_eq!(
        (depart(0x0107).opcode, depart(0x0107).body),
        (ZONE_DEPART, vec![7, 1])
    );
}

#[test]
fn the_zone_points_and_answer_are_read_as_messages() {
    use crate::message::{eqmac, Message};
    // One destination, then TAKP's unused final record; the unused field
    // is no instance.
    let mut points = vec![0; 4 + 2 * 24];
    points[..4].copy_from_slice(&1u32.to_le_bytes());
    points[4..8].copy_from_slice(&3u32.to_le_bytes());
    points[24..26].copy_from_slice(&4u16.to_le_bytes());
    points[26..28].copy_from_slice(&9u16.to_le_bytes());
    let read = eqmac(ZONE_POINTS, &points);
    let [Message::ZonePoints(table)] = read.as_slice() else {
        panic!("{read:?}");
    };
    let point = table.get(3).unwrap();
    assert_eq!((point.zone_id, point.instance_id), (4, 0));
    let mut answer = zone_change("Example", 4, 0).unwrap().body;
    answer[72..76].copy_from_slice(&(-1i32).to_le_bytes());
    assert!(matches!(
        eqmac(ZONE_CHANGE, &answer).as_slice(),
        [Message::ZoneAnswer(read)] if read.success == -1
    ));
    assert!(matches!(
        eqmac(ZONE_CHANGE, &answer[..10]).as_slice(),
        [Message::Unreadable { .. }]
    ));
}

#[test]
fn a_death_names_who_died_their_killer_and_corpse() {
    let mut body = vec![0; 20];
    body[..2].copy_from_slice(&7u16.to_le_bytes());
    body[2..4].copy_from_slice(&9u16.to_le_bytes());
    body[4..6].copy_from_slice(&7u16.to_le_bytes());
    let read = death(&body).unwrap();
    assert_eq!((read.spawn_id, read.killer_id, read.corpse_id), (7, 9, 7));
    assert_eq!(read.bind_zone_id, 0);
    assert_eq!(read.killing_blow, None);
    assert_eq!(read.display_damage(), None);
    assert!(matches!(
        updates(ZONE_DEATH, &body).unwrap().as_slice(),
        [WorldEvent::Death(_)]
    ));
    assert!(death(&body[..19]).is_err());
    body[..2].fill(0);
    assert!(death(&body).is_err());
}

#[test]
fn a_bleed_out_report_carries_the_programs_fields() {
    let report = bled_out(7, 34).unwrap();
    assert_eq!(report.opcode, ZONE_DEATH);
    let mut expected = vec![0; 20];
    expected[..2].copy_from_slice(&7u16.to_le_bytes());
    expected[6] = 34;
    expected[8..10].copy_from_slice(&[0xff, 0xff]);
    expected[10] = 23;
    expected[16] = 1;
    assert_eq!(report.body, expected);
    // It reads back as the player's death, with no killer and no corpse.
    let read = death(&report.body).unwrap();
    assert_eq!((read.spawn_id, read.killer_id, read.corpse_id), (7, 0, 0));
    assert!(bled_out(0, 34).is_err());
}

#[test]
fn the_profile_names_the_first_bind_point() {
    let mut data = vec![0; PROFILE_SIZE];
    data[3784..3788].copy_from_slice(&2u32.to_le_bytes());
    // A second bind point, which is not the one the player goes home to.
    data[3788..3792].copy_from_slice(&4u32.to_le_bytes());
    for (offset, value) in [(3804, 428.0f32), (3824, -74.0), (3844, 3.75), (3864, 128.0)] {
        data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    let bind = decoded_bind(&data).unwrap();
    assert_eq!(bind.zone_id, 2);
    assert_eq!(
        (
            bind.position.x,
            bind.position.y,
            bind.position.z,
            bind.position.heading
        ),
        (-74.0, 428.0, 3.75, 128.0)
    );
    let home = bind.offer();
    assert_eq!((home.zone_id, home.reason, home.to_bind), (2, 10, true));
    data[3784..3788].copy_from_slice(&70_000u32.to_le_bytes());
    assert!(decoded_bind(&data).is_err());
    assert!(decoded_bind(&data[1..]).is_err());
}
