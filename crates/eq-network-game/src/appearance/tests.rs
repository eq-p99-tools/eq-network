use super::*;

#[test]
fn spawn_records_carry_materials_tints_and_features() {
    let mut record = [0u8; 385];
    record[6] = 3;
    record[85] = 2;
    record[139] = 1;
    record[145] = 4;
    record[146] = 5;
    record[156] = 6;
    // Chain chest, a held IT10 and a red dye on the chest.
    record[197 + 4..197 + 8].copy_from_slice(&2u32.to_le_bytes());
    record[197 + 28..197 + 32].copy_from_slice(&10u32.to_le_bytes());
    record[348 + 4..348 + 8].copy_from_slice(&[0x10, 0x20, 0xc0, 0xff]);
    record[330] = 6;
    record[333] = 1;
    record[152..156].copy_from_slice(&(64u32 | 4).to_le_bytes());
    let look = titanium_spawn(&record).unwrap();
    assert_eq!(look.material(TextureSlot::Chest), 2);
    assert_eq!(look.material(TextureSlot::Primary), 10);
    assert_eq!(look.tint(TextureSlot::Chest), Some([0xc0, 0x20, 0x10]));
    assert_eq!(look.tint(TextureSlot::Head), None);
    assert_eq!(
        (
            look.face,
            look.hair_color,
            look.hair_style,
            look.beard_color,
            look.beard
        ),
        (3, 2, 4, 5, 6)
    );
    assert!(look.show_helm);
    assert_eq!((look.light, look.fly_mode), (6, FlyMode::Flying));
    assert_eq!(
        look.states,
        SpawnStates::PRIMARY_WEAPON.with(SpawnStates::AGGRESSIVE)
    );
}

#[test]
fn player_states_come_and_go_by_the_bit() {
    let body = |spawn_id: u32, states: u32| {
        let mut body = spawn_id.to_le_bytes().to_vec();
        body.extend_from_slice(&states.to_le_bytes());
        body
    };
    let stunned = SpawnStates::STUNNED;
    for (opcode, change) in [
        (STATES_ADDED_OPCODE, AppearanceChange::StatesAdded(stunned)),
        (
            STATES_REMOVED_OPCODE,
            AppearanceChange::StatesRemoved(stunned),
        ),
    ] {
        assert_eq!(
            crate::world::titanium_update(opcode, &body(73, 32)).unwrap(),
            Some(WorldEvent::Appearance {
                spawn_id: 73,
                change
            })
        );
        assert!(titanium_states(opcode, &body(73, 32)[..7]).is_err());
        assert!(titanium_states(opcode, &body(0, 32)).is_err());
        assert!(titanium_states(opcode, &body(70_000, 32)).is_err());
    }
    let mut look = Appearance::default();
    let held = SpawnStates::from_bits(64 | 128);
    look.apply_update(&AppearanceChange::StatesAdded(held));
    look.apply_update(&AppearanceChange::StatesAdded(stunned));
    look.apply_update(&AppearanceChange::StatesRemoved(
        SpawnStates::SECONDARY_WEAPON,
    ));
    assert!(look
        .states
        .contains(SpawnStates::PRIMARY_WEAPON.with(stunned)));
    assert!(!look.states.contains(SpawnStates::SECONDARY_WEAPON));
    assert_eq!(look.states.bits(), 64 | 32);
}

#[test]
fn eqmac_records_carry_pvp_light_and_fly_mode() {
    let mut record = [0u8; 224];
    // TAKP marks every NPC link-dead, which is not read.
    record[98] = 1;
    record[92] = 1;
    record[94] = 3;
    record[100] = 2;
    assert_eq!(
        eqmac_spawn(&record).unwrap(),
        Appearance {
            pvp: true,
            light: 3,
            fly_mode: FlyMode::Levitating,
            show_helm: true,
            ..Appearance::default()
        }
    );
}

/// Writes a look where `at` says: plate on the head (3), a robe on the
/// chest (10), model 300 in the secondary hand, a red tint on the head
/// and none elsewhere, face 4, hair color 2, beard color 5, eye colors
/// 6 and 7, hair style 1 and beard 3.
fn dressed(record: &mut [u8], at: &EqMacOutfit) {
    record[at.materials..at.materials + 2].copy_from_slice(&3u16.to_le_bytes());
    record[at.materials + 2..at.materials + 4].copy_from_slice(&10u16.to_le_bytes());
    record[at.materials + 16..at.materials + 18].copy_from_slice(&300u16.to_le_bytes());
    record[at.tints..at.tints + 4].copy_from_slice(&[0, 0, 200, 0xff]);
    record[at.tints + 4..at.tints + 8].copy_from_slice(&[9, 9, 9, 0]);
    record[at.face] = 4;
    record[at.hair..at.hair + 6].copy_from_slice(&[2, 5, 6, 7, 1, 3]);
}

/// The look [`dressed`] writes.
fn dressed_look() -> Appearance {
    let mut materials = [0; 9];
    materials[0] = 3;
    materials[1] = 10;
    materials[8] = 300;
    let mut tints = [None; 9];
    tints[0] = Some([200, 0, 0]);
    Appearance {
        materials,
        tints,
        face: 4,
        hair_color: 2,
        beard_color: 5,
        hair_style: 1,
        beard: 3,
        show_helm: true,
        ..Appearance::default()
    }
}

#[test]
fn eqmac_spawn_records_carry_the_gear_tints_face_and_hair() {
    let mut record = [0u8; 224];
    dressed(
        &mut record,
        &EqMacOutfit {
            materials: 104,
            tints: 40,
            face: 103,
            hair: 21,
        },
    );
    assert_eq!(eqmac_spawn(&record).unwrap(), dressed_look());
}

#[test]
fn eqmac_own_entries_carry_the_gear_tints_face_and_hair() {
    let mut record = [0u8; 356];
    dressed(
        &mut record,
        &EqMacOutfit {
            materials: 184,
            tints: 204,
            face: 183,
            hair: 341,
        },
    );
    assert_eq!(eqmac_own_spawn(&record).unwrap(), dressed_look());
}

#[test]
fn lasting_updates_change_the_look() {
    let mut look = Appearance::default();
    for change in [
        AppearanceChange::Pvp(true),
        AppearanceChange::Light(2),
        AppearanceChange::Sneaking(true),
        AppearanceChange::Linkdead(true),
        AppearanceChange::FlyMode(FlyMode::Water),
        AppearanceChange::NpcNameColor(true),
        AppearanceChange::NpcTint(5),
        AppearanceChange::ShowHelm(true),
        AppearanceChange::DamageState(2),
    ] {
        look.apply_update(&change);
    }
    let changed = Appearance {
        show_helm: true,
        light: 2,
        fly_mode: FlyMode::Water,
        pvp: true,
        linkdead: true,
        sneaking: true,
        npc_name_color: true,
        npc_tint: 5,
        damage_state: 2,
        ..Appearance::default()
    };
    assert_eq!(look, changed);
    for change in [
        AppearanceChange::Died(115),
        AppearanceChange::Size(3.0),
        AppearanceChange::AreaRegeneration {
            pool: Pool::Mana,
            multiplier: 2.0,
        },
        AppearanceChange::Other { kind: 2, value: 9 },
    ] {
        look.apply_update(&change);
    }
    assert_eq!(look, changed);
}

#[test]
fn wear_changes_update_one_slot() {
    let body = [9, 0, 3, 0, 0x30, 0x20, 0x10, 0xff, 5];
    let change = titanium_wear_change(&body).unwrap();
    assert_eq!(
        change,
        WearChange {
            spawn_id: 9,
            slot: TextureSlot::Legs,
            material: 3,
            tint: Some([0x10, 0x20, 0x30]),
        }
    );
    let mut look = Appearance::default();
    look.apply(&change);
    assert_eq!(look.material(TextureSlot::Legs), 3);
    assert_eq!(look.tint(TextureSlot::Legs), Some([0x10, 0x20, 0x30]));
    let untinted = [9, 0, 0, 0, 1, 2, 3, 0, 7];
    let change = titanium_wear_change(&untinted).unwrap();
    assert_eq!((change.slot, change.tint), (TextureSlot::Primary, None));
    assert!(titanium_wear_change(&body[..8]).is_err());
    assert!(titanium_wear_change(&[0, 0, 3, 0, 0, 0, 0, 0, 5]).is_err());
    assert!(titanium_wear_change(&[9, 0, 3, 0, 0, 0, 0, 0, 9]).is_err());
}

#[test]
fn a_wear_change_of_the_tenth_slot_is_another_face() {
    let mut body = [9, 0, 4, 0, 0, 0, 0, 0, 9];
    let Some(WorldEvent::Appearance { spawn_id, change }) =
        titanium(WEAR_CHANGE_OPCODE, &body).unwrap()
    else {
        panic!("no face")
    };
    assert_eq!((spawn_id, change), (9, AppearanceChange::Face(4)));
    let mut look = Appearance {
        hair_style: 3,
        ..Appearance::default()
    };
    look.apply_update(&change);
    assert_eq!((look.face, look.hair_style), (4, 3));
    assert!(titanium(WEAR_CHANGE_OPCODE, &body[..8]).is_err());
    // A face past a byte, no spawn, and the slot after it.
    for (at, value) in [(3, 1), (0, 0), (8, 10)] {
        let held = std::mem::replace(&mut body[at], value);
        assert!(titanium(WEAR_CHANGE_OPCODE, &body).is_err(), "byte {at}");
        body[at] = held;
    }
}

#[test]
fn a_weapons_clips_name_the_player_the_main_hand_and_the_number() {
    let told = titanium_weapon_clips(0x0102, -1);
    assert_eq!(told.opcode, 0x6c5e);
    assert_eq!(told.body, [2, 1, 0, 0, 0, 0, 0, 0, 255, 255, 255, 255]);
    assert_eq!(titanium_weapon_clips(7, 3).body[8..], [3, 0, 0, 0]);
}

#[test]
fn a_told_wear_change_reads_back() {
    let look = WornLook {
        material: 3,
        color: 0xff10_2030,
    };
    let told = titanium_wear(9, TextureSlot::Legs, look).unwrap();
    assert_eq!(told.opcode, WEAR_CHANGE_OPCODE);
    assert_eq!(told.body, [9, 0, 3, 0, 0x30, 0x20, 0x10, 0xff, 5]);
    for slot in TextureSlot::ALL {
        for look in [look, WornLook::default()] {
            let told = titanium_wear(9, slot, look).unwrap();
            assert_eq!(titanium_wear_change(&told.body).unwrap(), look.on(9, slot));
        }
    }
    assert!(titanium_wear(0, TextureSlot::Legs, look).is_err());
}

#[test]
fn only_the_playable_races_draw_armor() {
    let drawn: Vec<_> = (1..=1000).filter(|race| draws_armor(*race)).collect();
    assert_eq!(
        drawn,
        [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 128, 130, 330]
    );
}

#[test]
fn eqmac_wear_changes_preserve_every_slot_material_and_tint_without_reading_padding() {
    for (wire_slot, slot) in (0_u8..9).zip(TextureSlot::ALL) {
        let body = [
            9, 0, wire_slot, 0x91, 0x34, 0x12, 0xa2, 0xb3, 0x30, 0x20, 0x10, 0xff,
        ];
        let change = eqmac_wear_change(&body).unwrap();
        assert_eq!(
            change,
            WearChange {
                spawn_id: 9,
                slot,
                material: 0x1234,
                tint: Some([0x10, 0x20, 0x30]),
            }
        );
        let mut look = Appearance::default();
        let mut expected = look;
        expected.materials[slot.index()] = 0x1234;
        expected.tints[slot.index()] = change.tint;
        look.apply(&change);
        assert_eq!(look, expected);
        let mut cleared = body;
        cleared[4..6].fill(0);
        cleared[11] = 0;
        look.apply(&eqmac_wear_change(&cleared).unwrap());
        assert_eq!(look, Appearance::default());
    }
}

#[test]
fn eqmac_wear_changes_validate_their_own_length_id_and_slot() {
    let body = [0xff, 0xff, 7, 0, 0xff, 0xff, 0, 0, 1, 2, 3, 0];
    let change = eqmac_wear_change(&body).unwrap();
    assert_eq!(
        (change.spawn_id, change.material, change.tint),
        (u16::MAX, 65_535, None)
    );
    for length in [0, 8, 9, 11, 13, 24] {
        assert!(eqmac_wear_change(&vec![0; length]).is_err());
    }
    for slot in [9, u8::MAX] {
        let mut invalid = body;
        invalid[2] = slot;
        assert!(eqmac_wear_change(&invalid).is_err());
    }
    let mut invalid = body;
    invalid[..2].fill(0);
    assert!(eqmac_wear_change(&invalid).is_err());
    assert!(titanium_wear_change(&body).is_err());
    assert!(eqmac_wear_change(&[9, 0, 1, 0, 0, 0, 0, 0, 7]).is_err());
}

#[test]
fn both_eqmac_message_policies_deliver_wear_changes_and_diagnose_malformed_ones() {
    use crate::message::{Message, Part};
    let body = [9, 0, 8, 0x81, 0x34, 0x12, 0x72, 0x63, 3, 2, 1, 0xff];
    let expected = eqmac_wear_change(&body).unwrap();
    for decode in [crate::message::eqmac, crate::message::quarm] {
        assert!(matches!(decode(EQMAC_WEAR_CHANGE_OPCODE, &body).as_slice(),
            [Message::Event(WorldEvent::WearChange(change))] if *change == expected));
        let mut invalid = body;
        invalid[2] = u8::MAX;
        assert!(matches!(
            decode(EQMAC_WEAR_CHANGE_OPCODE, &invalid).as_slice(),
            [Message::Unreadable {
                part: Part::World,
                ..
            }]
        ));
        assert!(matches!(
            decode(EQMAC_WEAR_CHANGE_OPCODE, &body[..9]).as_slice(),
            [Message::Unreadable {
                part: Part::World,
                ..
            }]
        ));
    }
    assert!(!crate::message::titanium(EQMAC_WEAR_CHANGE_OPCODE, &body)
        .iter()
        .any(|message| matches!(message, Message::Event(WorldEvent::WearChange(_)))));
}

fn record(spawn_id: u16, kind: u16, value: u32) -> Vec<u8> {
    let mut body = spawn_id.to_le_bytes().to_vec();
    body.extend_from_slice(&kind.to_le_bytes());
    body.extend_from_slice(&value.to_le_bytes());
    body
}

#[test]
fn appearance_updates_read_every_kind_on_a_spawn() {
    let change = |kind, value| match update(&record(73, kind, value)).unwrap() {
        Some(WorldEvent::Appearance {
            spawn_id: 73,
            change,
        }) => change,
        other => panic!("{other:?}"),
    };
    assert_eq!(change(0, 115), AppearanceChange::Died(115));
    assert_eq!(change(4, 1), AppearanceChange::Pvp(true));
    assert_eq!(change(5, 2), AppearanceChange::Light(2));
    assert_eq!(change(15, 0), AppearanceChange::Sneaking(false));
    assert_eq!(change(18, 1), AppearanceChange::Linkdead(true));
    for (value, mode) in [
        (0, FlyMode::Off),
        (1, FlyMode::Flying),
        (2, FlyMode::Levitating),
        (3, FlyMode::Water),
        (4, FlyMode::Floating),
        (5, FlyMode::LevitatingWhileRunning),
        (6, FlyMode::Other(6)),
    ] {
        assert_eq!(change(19, value), AppearanceChange::FlyMode(mode));
    }
    assert_eq!(change(29, 12), AppearanceChange::Size(12.0));
    assert_eq!(change(31, 1), AppearanceChange::NpcNameColor(true));
    for (kind, pool) in [(35, Pool::Health), (36, Pool::Mana), (37, Pool::Endurance)] {
        assert_eq!(
            change(kind, 2500),
            AppearanceChange::AreaRegeneration {
                pool,
                multiplier: 2.5
            }
        );
    }
    assert_eq!(change(39, 17), AppearanceChange::NpcTint(17));
    assert_eq!(change(43, 0), AppearanceChange::ShowHelm(false));
    assert_eq!(change(44, 3), AppearanceChange::DamageState(3));
    // What no server sends on its own is kept as a game master sent it.
    assert_eq!(
        change(17, 90),
        AppearanceChange::Other {
            kind: 17,
            value: 90
        }
    );
    assert_eq!(
        change(16, 5),
        AppearanceChange::Other { kind: 16, value: 5 }
    );
    for (kind, value) in [(5, 256), (29, 65_536), (44, 256)] {
        assert!(update(&record(73, kind, value)).is_err(), "{kind}");
    }
}

#[test]
fn records_naming_no_spawn_are_the_servers_word_to_the_client() {
    // The player's own spawn ID, Quarm's client library's handshakes and
    // any other kind: none is a spawn's look.
    for (kind, value) in [(16, 73), (256, 4 << 16 | 7), (257, 1), (4, 1), (29, 6)] {
        assert_eq!(update(&record(0, kind, value)).unwrap(), None, "{kind}");
        assert_eq!(
            crate::quarm::updates(0xf540, &record(0, kind, value)).unwrap(),
            []
        );
    }
    // The listing, visibility, posture and pet always name one.
    for kind in [1, 3, 14, 20, 21, 22, 23, 24, 25] {
        assert!(update(&record(0, kind, 1)).is_err(), "{kind}");
    }
}

#[test]
fn guild_ranks_join_the_listing() {
    use crate::listing::{GuildRank, ListingChange};
    assert_eq!(
        update(&record(73, 23, 2)).unwrap(),
        Some(WorldEvent::Listing {
            spawn_id: 73,
            change: ListingChange::GuildRank(GuildRank::Leader)
        })
    );
}

#[test]
fn titanium_illusions_change_the_look_and_race_minus_one_the_face() {
    let mut body = vec![0u8; 168];
    body[..4].copy_from_slice(&73u32.to_le_bytes());
    body[4..9].copy_from_slice(b"Synth");
    body[68..72].copy_from_slice(&60i32.to_le_bytes());
    body[72] = 1;
    body[73] = 2;
    body[74] = 0xff;
    body[76..80].copy_from_slice(&3u32.to_le_bytes());
    body[80..84].copy_from_slice(&[4, 5, 6, 7]);
    body[84..88].copy_from_slice(&5.5f32.to_le_bytes());
    let features = Features {
        face: 3,
        hair_style: 4,
        hair_color: 5,
        beard: 6,
        beard_color: 7,
    };
    assert_eq!(
        crate::world::titanium_update(ILLUSION_OPCODE, &body).unwrap(),
        Some(WorldEvent::Appearance {
            spawn_id: 73,
            change: AppearanceChange::Illusion(Illusion {
                race: 60,
                gender: 1,
                texture: Some(2),
                helm_texture: None,
                size: 5.5,
                features,
            })
        })
    );
    // `EQEmu`'s face change: race -1, the rest 0xff and size 0.
    let mut face = body.clone();
    face[4..68].fill(0);
    face[68..72].copy_from_slice(&(-1i32).to_le_bytes());
    face[72..75].fill(0xff);
    face[84..88].fill(0);
    assert_eq!(
        titanium_illusion(&face).unwrap(),
        WorldEvent::FaceChanged {
            spawn_id: Some(73),
            features,
            eye_colors: None
        }
    );
    let broken = |at: std::ops::Range<usize>, bytes: &[u8]| {
        let mut broken = body.clone();
        broken[at].copy_from_slice(bytes);
        titanium_illusion(&broken).is_err()
    };
    assert!(broken(0..4, &0u32.to_le_bytes()));
    assert!(broken(0..4, &70_000u32.to_le_bytes()));
    assert!(broken(68..72, &(-2i32).to_le_bytes()));
    assert!(broken(76..80, &256u32.to_le_bytes()));
    assert!(broken(84..88, &(-1.0f32).to_le_bytes()));
    assert!(broken(84..88, &f32::NAN.to_le_bytes()));
    assert!(titanium_illusion(&body[..167]).is_err());
}

#[test]
fn eqmac_illusions_size_by_the_race_at_minus_one_and_face_changes_name_no_one() {
    let mut body = [0u8; 20];
    body[..2].copy_from_slice(&73u16.to_le_bytes());
    body[2..4].copy_from_slice(&75i16.to_le_bytes());
    body[4] = 2;
    body[5] = 0xff;
    body[6] = 0xff;
    body[7] = 0xff;
    body[8..10].copy_from_slice(&1i16.to_le_bytes());
    body[10..14].copy_from_slice(&[2, 3, 4, 5]);
    body[16..20].copy_from_slice(&(-1i32).to_le_bytes());
    let illusion = |size| {
        vec![WorldEvent::Appearance {
            spawn_id: 73,
            change: AppearanceChange::Illusion(Illusion {
                race: 75,
                gender: 2,
                texture: None,
                helm_texture: None,
                size,
                features: Features {
                    face: 1,
                    hair_style: 2,
                    hair_color: 3,
                    beard: 4,
                    beard_color: 5,
                },
            }),
        }]
    };
    assert_eq!(
        crate::quarm::updates(EQMAC_ILLUSION_OPCODE, &body).unwrap(),
        illusion(0.0)
    );
    body[16..20].copy_from_slice(&12i32.to_le_bytes());
    assert_eq!(
        crate::quarm::updates(EQMAC_ILLUSION_OPCODE, &body).unwrap(),
        illusion(12.0)
    );
    for (at, bytes) in [
        (0, 0i16.to_le_bytes()),
        (2, (-1i16).to_le_bytes()),
        (8, 256i16.to_le_bytes()),
    ] {
        let mut broken = body;
        broken[at..at + 2].copy_from_slice(&bytes);
        assert!(eqmac_illusion(&broken).is_err(), "{at}");
    }
    let mut broken = body;
    broken[16..20].copy_from_slice(&(-2i32).to_le_bytes());
    assert!(eqmac_illusion(&broken).is_err());
    assert!(eqmac_illusion(&body[..19]).is_err());
    assert_eq!(
        crate::quarm::updates(EQMAC_FACE_CHANGE_OPCODE, &[1, 2, 3, 4, 5, 6, 7]).unwrap(),
        [WorldEvent::FaceChanged {
            spawn_id: None,
            features: Features {
                face: 7,
                hair_style: 5,
                hair_color: 1,
                beard: 6,
                beard_color: 2,
            },
            eye_colors: Some([3, 4]),
        }]
    );
    assert!(eqmac_face_change(&[0; 8]).is_err());
}

#[test]
fn slots_round_trip_their_wire_index() {
    for (index, slot) in TextureSlot::ALL.into_iter().enumerate() {
        assert_eq!(slot.index(), index);
        assert_eq!(TextureSlot::from_index(index), Some(slot));
    }
    assert!(TextureSlot::Primary.held() && !TextureSlot::Chest.held());
}
