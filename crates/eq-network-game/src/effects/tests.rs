use super::*;
use crate::world::{titanium_update, WorldEvent};

fn words(values: &[u32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

#[test]
fn nimbuses_name_the_effect_its_spawns_and_its_timing() {
    let mut body = words(&[618, 73, 73, 500, 0, 3000]);
    body.extend_from_slice(&[1, 1, 0, 0]);
    assert_eq!(
        titanium_update(SPELL_EFFECT_OPCODE, &body).unwrap(),
        Some(WorldEvent::Effect(Effect::Nimbus {
            effect: 618,
            caster_id: 73,
            target_id: 73,
            duration: Duration::from_millis(500),
            finish_delay: Duration::ZERO,
            final_duration: Duration::from_millis(3000),
            operation: 1,
        }))
    );
    // A quest's effect played from one spawn onto another.
    let mut quest = words(&[12, 7, 9, 5000, 250, 99]);
    quest.extend_from_slice(&[0; 4]);
    assert_eq!(
        titanium(SPELL_EFFECT_OPCODE, &quest).unwrap(),
        Some(Effect::Nimbus {
            effect: 12,
            caster_id: 7,
            target_id: 9,
            duration: Duration::from_secs(5),
            finish_delay: Duration::from_millis(250),
            final_duration: Duration::from_millis(99),
            operation: 0,
        })
    );
    assert!(titanium(SPELL_EFFECT_OPCODE, &body[..27]).is_err());
    for spawns in [[0, 73], [73, 0], [70_000, 73], [73, 70_000]] {
        let mut bad = words(&[618, spawns[0], spawns[1], 500, 0, 3000]);
        bad.extend_from_slice(&[1, 1, 0, 0]);
        assert!(titanium(SPELL_EFFECT_OPCODE, &bad).is_err(), "{spawns:?}");
    }
}

#[test]
fn particles_keep_each_named_effect_and_its_values_as_sent() {
    // An NPC rising in level: five effects, as EQEmu's
    // Mob::SendLevelAppearance fills them.
    let level_up = words(&[
        41, 0x4d, 1, 0, 0x4e, 2, 0, 0x4f, 1, 1, 0x50, 1, 1, 0x51, 2, 0,
    ]);
    let expected = [
        (0x4d, 1, 0),
        (0x4e, 2, 0),
        (0x4f, 1, 1),
        (0x50, 1, 1),
        (0x51, 2, 0),
    ]
    .map(|(effect, slot, ground)| Particle {
        effect,
        slot,
        ground,
    });
    assert_eq!(
        titanium_update(LEVEL_APPEARANCE_OPCODE, &level_up).unwrap(),
        Some(WorldEvent::Effect(Effect::Particles {
            spawn_id: 41,
            effects: expected.to_vec(),
        }))
    );
    // A quest's two effects, the second on the ground; the rest name
    // none.
    let quest = words(&[41, 0, 0, 0, 78, 2, 0, 0, 0, 0, 12, 9, 1, 0, 0, 0]);
    assert_eq!(
        titanium(LEVEL_APPEARANCE_OPCODE, &quest).unwrap(),
        Some(Effect::Particles {
            spawn_id: 41,
            effects: vec![
                Particle {
                    effect: 78,
                    slot: 2,
                    ground: 0,
                },
                Particle {
                    effect: 12,
                    slot: 9,
                    ground: 1,
                },
            ],
        })
    );
    assert!(titanium(LEVEL_APPEARANCE_OPCODE, &level_up[..63]).is_err());
    for spawn_id in [0, 70_000] {
        let mut bad = level_up.clone();
        bad[..4].copy_from_slice(&u32::to_le_bytes(spawn_id));
        assert!(
            titanium(LEVEL_APPEARANCE_OPCODE, &bad).is_err(),
            "{spawn_id}"
        );
    }
}

#[test]
fn camera_shakes_last_and_shake_as_sent() {
    let mut body = 3000u32.to_le_bytes().to_vec();
    body.extend_from_slice(&5.0f32.to_le_bytes());
    assert_eq!(
        titanium_update(CAMERA_EFFECT_OPCODE, &body).unwrap(),
        Some(WorldEvent::Effect(Effect::CameraShake {
            duration: Duration::from_secs(3),
            intensity: 5.0,
        }))
    );
    assert!(titanium(CAMERA_EFFECT_OPCODE, &body[..7]).is_err());
    body[4..].copy_from_slice(&f32::NAN.to_le_bytes());
    assert!(titanium(CAMERA_EFFECT_OPCODE, &body).is_err());
    assert_eq!(titanium(0x1234, &body).unwrap(), None);
}

#[test]
fn sounds_name_a_file_on_titanium_and_a_number_on_eqmac() {
    assert_eq!(
        titanium_update(PLAY_MP3_OPCODE, b"thunder.mp3\0").unwrap(),
        Some(WorldEvent::Effect(Effect::Sound(Cue::File(
            "thunder.mp3".into()
        ))))
    );
    // A quest may name no file; the record is then its NUL alone.
    assert_eq!(
        titanium(PLAY_MP3_OPCODE, &[0]).unwrap(),
        Some(Effect::Sound(Cue::File(String::new())))
    );
    assert!(titanium(PLAY_MP3_OPCODE, b"thunder.mp3").is_err());
    assert!(titanium(PLAY_MP3_OPCODE, &[]).is_err());
    // EQMac's: the player's own spawn, then the number, read as sent,
    // past the signed field's half too.
    assert_eq!(
        crate::quarm::updates(EQMAC_PLAY_SOUND_OPCODE, &[73, 0, 0x39, 0x01]).unwrap(),
        [WorldEvent::Effect(Effect::Sound(Cue::Number(313)))]
    );
    assert_eq!(
        eqmac_sound(&[73, 0, 0xff, 0xff]).unwrap(),
        Effect::Sound(Cue::Number(65_535))
    );
    assert!(eqmac_sound(&[73, 0, 0x39]).is_err());
}

/// A projectile's record: its words, floats and bytes put at offsets.
fn record(
    len: usize,
    words: &[(usize, u32)],
    floats: &[(usize, f32)],
    bytes: &[(usize, &[u8])],
) -> Vec<u8> {
    let mut body = vec![0; len];
    for &(at, value) in words {
        body[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    for &(at, value) in floats {
        body[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    for &(at, value) in bytes {
        body[at..at + value.len()].copy_from_slice(value);
    }
    body
}

#[test]
fn titanium_projectiles_fly_from_their_source_at_their_target() {
    // An arrow, as EQEmu's Mob::ProjectileAnimation fills it.
    let arrow = record(
        136,
        &[(0, 1), (76, 73), (80, 41), (84, 8005), (88, 125), (92, 16)],
        &[
            (16, 10.0),
            (20, 20.0),
            (24, 3.5),
            (40, 4.0),
            (44, 256.0),
            (48, 125.0),
            (60, 50.0),
        ],
        &[(98, &[7, 27]), (101, b"IT10")],
    );
    let expected = Projectile {
        source_id: 73,
        target_id: Some(41),
        start: [20.0, 10.0, 3.5],
        velocity: 4.0,
        launch_angle: 256.0,
        tilt: 125.0,
        arc: 50.0,
        item_id: Some(8005),
        item_type: 27,
        skill: 7,
        model: "IT10".into(),
        light: None,
        behavior: None,
    };
    assert_eq!(
        titanium_update(PROJECTILE_OPCODE, &arrow).unwrap(),
        Some(WorldEvent::Effect(Effect::Projectile(expected.clone())))
    );
    // A model's name may fill its 16 bytes.
    let mut long = arrow.clone();
    long[101..117].copy_from_slice(b"IT12345678901234");
    assert_eq!(
        titanium(PROJECTILE_OPCODE, &long).unwrap(),
        Some(Effect::Projectile(Projectile {
            model: "IT12345678901234".into(),
            ..expected
        }))
    );
    assert!(titanium(PROJECTILE_OPCODE, &arrow[..135]).is_err());
    for (at, value) in [(76, 0), (80, 0), (76, 70_000), (80, 70_000)] {
        let mut bad = arrow.clone();
        bad[at..at + 4].copy_from_slice(&u32::to_le_bytes(value));
        assert!(titanium(PROJECTILE_OPCODE, &bad).is_err(), "{at} {value}");
    }
    let mut bad = arrow;
    bad[40..44].copy_from_slice(&f32::NAN.to_le_bytes());
    assert!(titanium(PROJECTILE_OPCODE, &bad).is_err());
}

#[test]
fn eqmac_projectiles_carry_light_and_behavior_and_may_name_no_target() {
    // A thrown item, as TAKP's Mob::ProjectileAnimation fills it.
    let thrown = record(
        112,
        &[(0, 1), (72, 8005)],
        &[
            (12, 10.0),
            (16, 20.0),
            (20, 3.5),
            (24, 300.0),
            (28, 150.0),
            (32, 4.0),
            (56, 50.0),
        ],
        &[(64, &[73, 0, 41, 0]), (78, &[1, 27, 7]), (81, b"IT10")],
    );
    assert_eq!(
        crate::quarm::updates(EQMAC_PROJECTILE_OPCODE, &thrown).unwrap(),
        [WorldEvent::Effect(Effect::Projectile(Projectile {
            source_id: 73,
            target_id: Some(41),
            start: [20.0, 10.0, 3.5],
            velocity: 4.0,
            launch_angle: 300.0,
            tilt: 150.0,
            arc: 50.0,
            item_id: Some(8005),
            item_type: 27,
            skill: 7,
            model: "IT10".into(),
            light: Some(0),
            behavior: Some(1),
        }))]
    );
    // A spell's bolt a caster sends at itself: no target and no item.
    let bolt = record(
        112,
        &[(0, 1)],
        &[
            (12, 10.0),
            (16, 20.0),
            (20, 3.5),
            (24, 300.0),
            (28, 128.0),
            (32, 1.0),
        ],
        &[(64, &[73, 0]), (76, &[8, 0, 0, 28, 0]), (81, b"IT68")],
    );
    assert_eq!(
        eqmac_projectile(&bolt).unwrap(),
        Effect::Projectile(Projectile {
            source_id: 73,
            target_id: None,
            start: [20.0, 10.0, 3.5],
            velocity: 1.0,
            launch_angle: 300.0,
            tilt: 128.0,
            arc: 0.0,
            item_id: None,
            item_type: 28,
            skill: 0,
            model: "IT68".into(),
            light: Some(8),
            behavior: Some(0),
        })
    );
    assert!(eqmac_projectile(&bolt[..111]).is_err());
    let mut bad = bolt.clone();
    bad[64] = 0;
    assert!(eqmac_projectile(&bad).is_err());
    let mut bad = bolt;
    bad[56..60].copy_from_slice(&f32::INFINITY.to_le_bytes());
    assert!(eqmac_projectile(&bad).is_err());
}
