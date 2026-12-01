use super::*;

#[test]
fn definition_uses_the_actual_header_and_preserves_signed_values() {
    let mut body = vec![0; 112];
    for (at, value) in [
        (0, 42u32),
        (8, 1001),
        (12, 1002),
        (16, 1003),
        (20, 1004),
        (24, 28),
        (28, 5),
        (32, 900),
        (36, 3),
        (44, 6),
        (48, 2),
        (56, 9),
        (60, 4320),
        (64, 1 << 2),
        (68, 4),
        (72, 41),
        (80, 12),
        (92, 1),
        (96, 14),
        (108, 7),
    ] {
        body[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    for at in [40, 52, 76] {
        body[at..at + 4].copy_from_slice(&(-1i32).to_le_bytes());
    }
    body[100..104].copy_from_slice(&(-2i32).to_le_bytes());
    body[104..108].copy_from_slice(&(-1i32).to_le_bytes());
    let Update::Definition {
        id,
        rank: Some(rank),
    } = titanium(DEFINITION_OPCODE, &body).unwrap()
    else {
        panic!()
    };
    assert_eq!(
        (
            id,
            rank.required_level,
            rank.sequence,
            rank.rank,
            rank.classes
        ),
        (42, 28, 900, 3, 1 << 2)
    );
    assert_eq!(
        [
            rank.hotkey_sid,
            rank.hotkey_sid2,
            rank.title_sid,
            rank.desc_sid,
            rank.cost,
            rank.prereq_minpoints,
            rank.kind,
            rank.spell_type,
            rank.spell_refresh,
            rank.max_level,
            rank.cost2,
        ],
        [1001, 1002, 1003, 1004, 5, 6, 2, 9, 4320, 4, 12]
    );
    assert_eq!(
        (rank.prereq_skill, rank.spellid, rank.last_id, rank.next_id),
        (-1, -1, 41, -1)
    );
    assert_eq!(
        rank.effects,
        [Effect {
            id: 14,
            value: -2,
            limit: -1,
            slot: 7
        }]
    );
    let trailing = [body.as_slice(), &[0]].concat();
    for bad in [&body[..111], trailing.as_slice()] {
        assert!(titanium(DEFINITION_OPCODE, bad).is_err());
        assert_eq!(
            invalidated(DEFINITION_OPCODE, bad),
            Some(Update::Definition { id: 42, rank: None })
        );
    }
}

#[test]
fn profile_and_replacement_selections_retain_nonempty_and_unknown_records() {
    let mut profile = vec![0; 19_592];
    profile[304..308].copy_from_slice(&42u32.to_le_bytes());
    profile[312 + 4..312 + 8].copy_from_slice(&3u32.to_le_bytes());
    profile[6152..6156].copy_from_slice(&7u32.to_le_bytes());
    profile[6156..6160].copy_from_slice(&2u32.to_le_bytes());
    profile[19_512..19_516].copy_from_slice(&123_456u32.to_le_bytes());
    let expected = Update::Selections(Some(vec![
        Selection { id: 42, value: 0 },
        Selection { id: 0, value: 3 },
    ]));
    assert_eq!(
        titanium_profile(&profile).unwrap(),
        [
            expected.clone(),
            Update::Points(Some(Points {
                aapoints_spent: 7,
                aapoints: 2,
                exp_aa: 123_456,
            })),
        ]
    );
    assert_eq!(
        titanium(SELECTIONS_OPCODE, &profile[304..2224]).unwrap(),
        expected
    );
    assert!(titanium_profile(&profile[..19_591]).is_err());
    assert_eq!(
        invalidated(SELECTIONS_OPCODE, &[]),
        Some(Update::Selections(None))
    );
    assert_eq!(
        titanium(SELECTIONS_OPCODE, &[0; 1920]).unwrap(),
        Update::Selections(Some(Vec::new()))
    );
}

#[test]
fn malformed_definition_and_clear_withdraw_instead_of_preserving_old_effects() {
    let mut body = vec![0; 96];
    body[..4].copy_from_slice(&42u32.to_le_bytes());
    body[92..].copy_from_slice(&257u32.to_le_bytes());
    assert!(titanium(DEFINITION_OPCODE, &body).is_err());
    assert_eq!(
        invalidated(DEFINITION_OPCODE, &body),
        Some(Update::Definition { id: 42, rank: None })
    );
    assert_eq!(
        invalidated(DEFINITION_OPCODE, &[1]),
        Some(Update::DefinitionsUnknown)
    );
    assert_eq!(titanium(CLEAR_OPCODE, &[]).unwrap(), Update::Unknown);
    assert!(titanium(CLEAR_OPCODE, &[0]).is_err());
    assert_eq!(invalidated(CLEAR_OPCODE, &[0]), Some(Update::Unknown));
}

#[test]
fn timers_and_experience_read_exactly_twelve_bytes_as_sent() {
    let mut timer = [0u8; 12];
    timer[..4].copy_from_slice(&1_700_000_000u32.to_le_bytes());
    timer[4..8].copy_from_slice(&9u32.to_le_bytes());
    timer[8..].copy_from_slice(&1_700_000_060u32.to_le_bytes());
    assert_eq!(
        titanium(TIMER_OPCODE, &timer).unwrap(),
        Update::Timer(Timer {
            begin: 1_700_000_000,
            ability: 9,
            end: 1_700_000_060,
        })
    );
    let mut progress = [0xffu8; 12];
    progress[..4].copy_from_slice(&165u32.to_le_bytes());
    progress[4..6].copy_from_slice(&3u16.to_le_bytes());
    progress[8] = 75;
    // The bytes at 6 and 9 to 11 are unread, whatever they hold.
    assert_eq!(
        titanium(PROGRESS_OPCODE, &progress).unwrap(),
        Update::Progress(Some(Progress {
            experience: 165,
            unspent: 3,
            percentage: 75,
        }))
    );
    for (opcode, body) in [(TIMER_OPCODE, timer), (PROGRESS_OPCODE, progress)] {
        let long = [body.as_slice(), &[0]].concat();
        for bad in [&body[..11], long.as_slice()] {
            let error = titanium(opcode, bad).unwrap_err().to_string();
            assert!(error.ends_with(&format!("length {}", bad.len())), "{error}");
        }
    }
    // An unreadable timer withdraws nothing; unreadable experience
    // withdraws the last.
    assert_eq!(invalidated(TIMER_OPCODE, &timer[..11]), None);
    assert_eq!(
        invalidated(PROGRESS_OPCODE, &progress[..11]),
        Some(Update::Progress(None))
    );
}

#[test]
fn eqmac_ranks_experience_and_timers_read_as_takp_sends_them() {
    let mut ranks = [0u8; 227];
    ranks[0] = 7;
    ranks[1] = 2;
    ranks[211] = 3;
    ranks[226] = 1;
    assert_eq!(
        eqmac(EQMAC_RANKS_OPCODE, &ranks).unwrap(),
        Update::MacRanks(Some(MacRanks {
            spent: 7,
            ranks: vec![
                MacRank { id: 1, value: 2 },
                MacRank { id: 211, value: 3 },
                MacRank { id: 226, value: 1 },
            ],
        }))
    );
    let mut progress = [0u8; 8];
    progress[..4].copy_from_slice(&(-5i32).to_le_bytes());
    progress[4..6].copy_from_slice(&(-1i16).to_le_bytes());
    progress[6] = 0x80;
    progress[7] = 0xff;
    assert_eq!(
        eqmac(EQMAC_PROGRESS_OPCODE, &progress).unwrap(),
        Update::MacProgress(Some(MacProgress {
            experience: -5,
            unspent: -1,
            percentage: -128,
        }))
    );
    let mut timer = [0u8; 12];
    timer[..4].copy_from_slice(&100i32.to_le_bytes());
    timer[4..6].copy_from_slice(&211i16.to_le_bytes());
    // TAKP's constant at 6 is unread.
    timer[6..8].copy_from_slice(&2154i16.to_le_bytes());
    timer[8..].copy_from_slice(&160i32.to_le_bytes());
    assert_eq!(
        eqmac(EQMAC_TIMER_OPCODE, &timer).unwrap(),
        Update::MacTimer(MacTimer {
            begin: 100,
            ability: 211,
            end: 160,
        })
    );
    for (opcode, body) in [
        (EQMAC_RANKS_OPCODE, ranks.as_slice()),
        (EQMAC_PROGRESS_OPCODE, progress.as_slice()),
        (EQMAC_TIMER_OPCODE, timer.as_slice()),
    ] {
        let long = [body, &[0]].concat();
        for bad in [&body[..body.len() - 1], long.as_slice()] {
            let error = eqmac(opcode, bad).unwrap_err().to_string();
            assert!(error.ends_with(&format!("length {}", bad.len())), "{error}");
        }
    }
    assert_eq!(
        eqmac_invalidated(EQMAC_RANKS_OPCODE),
        Some(Update::MacRanks(None))
    );
    assert_eq!(
        eqmac_invalidated(EQMAC_PROGRESS_OPCODE),
        Some(Update::MacProgress(None))
    );
    assert_eq!(eqmac_invalidated(EQMAC_TIMER_OPCODE), None);
    // No Mac fact names an effect, so none moves the environmental sums.
    for update in [
        eqmac(EQMAC_RANKS_OPCODE, &ranks).unwrap(),
        eqmac(EQMAC_PROGRESS_OPCODE, &progress).unwrap(),
        eqmac(EQMAC_TIMER_OPCODE, &timer).unwrap(),
    ] {
        assert!(!update.changes_effects(), "{update:?}");
    }
}

#[test]
fn the_eqmac_profile_gives_nonzero_ids_and_points() {
    let mut profile = vec![0u8; crate::quarm::PROFILE_SIZE];
    profile[5420..5424].copy_from_slice(&4321u32.to_le_bytes());
    profile[5425] = 25;
    // An id 0 entry with a value is skipped; the value is kept raw.
    profile[5612..5618].copy_from_slice(&[12, 32, 0, 9, 211, 48]);
    profile[5902..5904].copy_from_slice(&5u16.to_le_bytes());
    assert_eq!(
        eqmac_profile(&profile).unwrap(),
        [
            Update::MacSelections(Some(vec![
                MacRank { id: 12, value: 32 },
                MacRank { id: 211, value: 48 },
            ])),
            Update::MacPoints(Some(MacPoints {
                aapoints: 5,
                exp_aa: 4321,
                per_aa: 25,
            })),
        ]
    );
    assert!(eqmac_profile(&profile[1..]).is_err());
}

#[test]
fn each_action_is_sixteen_bytes_in_place() {
    let words = |body: [u8; 16]| -> Vec<u32> {
        body.chunks(4)
            .map(|word| u32::from_le_bytes(word.try_into().unwrap()))
            .collect()
    };
    assert_eq!(
        words(titanium_action(Action::Train { rank_id: 4_201 }).unwrap()),
        [3, 4_201, 0, 0]
    );
    assert_eq!(
        words(
            titanium_action(Action::Activate {
                rank_id: 77,
                target: Some(300),
            })
            .unwrap()
        ),
        [0, 77, 300, 0]
    );
    assert_eq!(
        words(
            titanium_action(Action::Activate {
                rank_id: 77,
                target: None,
            })
            .unwrap()
        ),
        [0, 77, 0, 0]
    );
    assert_eq!(
        words(titanium_action(Action::Split { percentage: 50 }).unwrap()),
        [1, 0, 0, 50]
    );
    assert_eq!(
        words(titanium_action(Action::Split { percentage: 100 }).unwrap()),
        [1, 0, 0, 100]
    );
    assert_eq!(
        words(titanium_action(Action::Split { percentage: 0 }).unwrap()),
        [2, 0, 0, 0]
    );
    assert!(titanium_action(Action::Split { percentage: 101 }).is_err());
    assert!(titanium_action(Action::Train { rank_id: 0 }).is_err());
    assert!(titanium_action(Action::Activate {
        rank_id: 77,
        target: Some(0),
    })
    .is_err());
}

#[test]
fn each_eqmac_action_is_takps_text_from_numbers_only() {
    let text = |action| {
        let body = eqmac_action(action).unwrap();
        assert_eq!(body.len(), 256);
        let end = body.iter().position(|byte| *byte == 0).unwrap();
        // Nothing after the text but NULs, and nothing in it but the
        // fixed words, a space and digits.
        assert!(body[end..].iter().all(|byte| *byte == 0));
        assert!(body[..end]
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b' '));
        String::from_utf8(body[..end].to_vec()).unwrap()
    };
    assert_eq!(text(Action::Train { rank_id: 12 }), "buy 12");
    assert_eq!(text(Action::Train { rank_id: 226 }), "buy 226");
    assert_eq!(
        text(Action::Activate {
            rank_id: 1,
            target: None,
        }),
        "activate 1"
    );
    assert_eq!(text(Action::Split { percentage: 0 }), "off");
    assert_eq!(text(Action::Split { percentage: 50 }), "on 50");
    assert_eq!(text(Action::Split { percentage: 100 }), "on 100");
    for refused in [
        Action::Train { rank_id: 0 },
        Action::Train { rank_id: 227 },
        Action::Activate {
            rank_id: 12,
            target: Some(300),
        },
        Action::Split { percentage: 101 },
    ] {
        assert!(eqmac_action(refused).is_err(), "{refused:?}");
    }
}
