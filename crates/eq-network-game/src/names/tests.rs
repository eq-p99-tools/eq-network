use super::*;

#[test]
fn renames_carry_the_old_name_and_the_new() {
    let mut body = [0u8; 200];
    body[..15].copy_from_slice(b"a_rat's_corpse8");
    body[64..79].copy_from_slice(b"a_rat's_corpse8");
    body[128..143].copy_from_slice(b"a_rat`s_corpse8");
    body[196] = 1;
    assert_eq!(
        crate::world::titanium_update(RENAME_OPCODE, &body).unwrap(),
        Some(WorldEvent::Renamed {
            spawn_id: None,
            old_name: "a_rat's_corpse8".into(),
            new_name: "a_rat`s_corpse8".into(),
        })
    );
    assert!(titanium_rename(&body[..199]).is_err());
    let mut nameless = body;
    nameless[128..143].fill(0);
    assert!(titanium_rename(&nameless).is_err());
}

#[test]
fn eqmac_game_masters_renames_carry_the_old_name_and_the_new() {
    let mut body = [0_u8; 196];
    body[..8].copy_from_slice(b"Examplar");
    body[64..74].copy_from_slice(b"Gamemaster");
    body[128..136].copy_from_slice(b"Exemplar");
    body[192] = 1;
    body[193..196].fill(1);
    assert_eq!(
        eqmac_gm_rename(&body).unwrap(),
        WorldEvent::Renamed {
            spawn_id: None,
            old_name: "Examplar".into(),
            new_name: "Exemplar".into(),
        }
    );
    assert!(eqmac_gm_rename(&body[..195]).is_err());
    for at in [0, 128] {
        let mut nameless = body;
        nameless[at..at + 64].fill(0);
        assert!(eqmac_gm_rename(&nameless).is_err());
        let mut full = body;
        full[at..at + 64].fill(b'a');
        assert!(eqmac_gm_rename(&full).is_err());
    }
    // The game master's name is not read.
    let mut unnamed_master = body;
    unnamed_master[64..128].fill(0);
    assert!(eqmac_gm_rename(&unnamed_master).is_ok());
}

#[test]
fn spawn_records_carry_title_last_name_and_suffix() {
    let mut record = [0_u8; 385];
    record[157..168].copy_from_slice(b"of Veeshan\0");
    record[242..246].copy_from_slice(b"Lord");
    record[292..300].copy_from_slice(b"Exemplum");
    assert_eq!(
        titanium_spawn(&record).unwrap(),
        NameParts {
            title: "Lord".into(),
            last_name: "Exemplum".into(),
            suffix: "of Veeshan".into(),
        }
    );
    assert_eq!(titanium_spawn(&[0; 385]).unwrap(), NameParts::default());
}

#[test]
fn last_name_changes_name_whose_and_what() {
    let mut body = [0_u8; 200];
    body[..8].copy_from_slice(b"Examplar");
    body[64..72].copy_from_slice(b"Examplar");
    body[128..136].copy_from_slice(b"Exemplum");
    body[192..200].copy_from_slice(&[1, 0, 1, 0, 1, 0, 1, 0]);
    assert_eq!(
        last_name(&body).unwrap(),
        ("Examplar".to_owned(), "Exemplum".to_owned())
    );
    // A last name taken away is an empty one.
    body[128..136].fill(0);
    assert_eq!(last_name(&body).unwrap().1, "");
    assert!(last_name(&body[..199]).is_err());
    assert!(last_name(&[0; 200]).is_err());
}

#[test]
fn titanium_titles_say_whose_changed_and_to_what() {
    let mut body = [0_u8; 40];
    body[4..13].copy_from_slice(b"Exemplary");
    body[36..40].copy_from_slice(&7_u32.to_le_bytes());
    let title = |body: &[u8]| crate::world::titanium_update(TITLE_OPCODE, body);
    assert_eq!(
        title(&body).unwrap(),
        Some(WorldEvent::TitleChanged {
            spawn_id: 7,
            change: TitleChange::Title("Exemplary".into()),
        })
    );
    body[0] = 1;
    body[4..17].copy_from_slice(b"the Synthetic");
    assert_eq!(
        title(&body).unwrap(),
        Some(WorldEvent::TitleChanged {
            spawn_id: 7,
            change: TitleChange::Suffix("the Synthetic".into()),
        })
    );
    // A suffix cleared is an empty one.
    body[4..36].fill(0);
    assert_eq!(
        title(&body).unwrap(),
        Some(WorldEvent::TitleChanged {
            spawn_id: 7,
            change: TitleChange::Suffix(String::new()),
        })
    );
    let mut full = body;
    full[4..36].fill(b'a');
    assert!(title(&full).is_err());
    let mut other_kind = body;
    other_kind[0] = 2;
    assert!(title(&other_kind).is_err());
    for spawn in [0_u32, 0x1_0000] {
        let mut unnamed = body;
        unnamed[36..40].copy_from_slice(&spawn.to_le_bytes());
        assert!(title(&unnamed).is_err());
    }
    assert!(title(&body[..39]).is_err());
}

#[test]
fn new_titles_carry_nothing() {
    assert_eq!(
        crate::world::titanium_update(NEW_TITLES_OPCODE, &[]).unwrap(),
        Some(WorldEvent::NewTitles)
    );
    assert!(crate::world::titanium_update(NEW_TITLES_OPCODE, &[0]).is_err());
}

#[test]
fn eqmac_titles_are_new_ones_or_an_unspecified_change() {
    assert_eq!(eqmac_title(&[]).unwrap(), WorldEvent::NewTitles);
    let mut body = [0_u8; 8];
    body[4..8].copy_from_slice(&7_u32.to_le_bytes());
    assert_eq!(
        eqmac_title(&body).unwrap(),
        WorldEvent::TitleChanged {
            spawn_id: 7,
            change: TitleChange::Unspecified,
        }
    );
    assert!(eqmac_title(&body[..7]).is_err());
    assert!(eqmac_title(&[0; 8]).is_err());
}

#[test]
fn zone_updates_carry_last_name_changes() {
    let mut body = [0_u8; 200];
    body[..8].copy_from_slice(b"Examplar");
    body[128..136].copy_from_slice(b"Exemplum");
    assert_eq!(
        crate::world::titanium_update(LAST_NAME_OPCODE, &body).unwrap(),
        Some(crate::world::WorldEvent::LastName {
            name: "Examplar".into(),
            last_name: "Exemplum".into(),
        })
    );
}

#[test]
fn surname_requests_carry_the_players_name_and_the_surname_as_given() {
    let body = surname_request("Examplar", "exemplum").unwrap();
    assert_eq!(body.len(), 100);
    assert_eq!(&body[..9], b"Examplar\0");
    assert_eq!(&body[64..68], &[0; 4]);
    assert_eq!(&body[68..77], b"exemplum\0");
    assert!(body[77..].iter().all(|byte| *byte == 0));
    assert!(surname_request("Examplar", &"a".repeat(31)).is_ok());
    // Which marks a surname may have is the server's to judge.
    assert!(surname_request("Examplar", "Ex'ample").is_ok());
    assert!(surname_request("Examplar", "Ex-ample").is_ok());
    // A quoted word's spaces go as typed (read R49-10).
    let spaced = surname_request("Examplar", "Ex ample").unwrap();
    assert_eq!(&spaced[68..76], b"Ex ample");
    for refused in ["", "Ex\tample", "Exämple", "Ex\0", &"a".repeat(32)] {
        assert!(surname_request("Examplar", refused).is_err(), "{refused:?}");
    }
    assert!(surname_request("", "Exemplum").is_err());
    assert!(surname_request(&"a".repeat(64), "Exemplum").is_err());
}

#[test]
fn surname_answers_say_whether_it_was_taken() {
    let mut body = surname_request("Examplar", "Exemplum").unwrap();
    body[64] = 1;
    let answer = |body: &[u8]| crate::world::titanium_update(SURNAME_OPCODE, body);
    assert_eq!(
        answer(&body).unwrap(),
        Some(WorldEvent::SurnameAnswer {
            accepted: true,
            last_name: "Exemplum".into(),
        })
    );
    body[64] = 0;
    assert_eq!(
        surname_answer(&body).unwrap(),
        WorldEvent::SurnameAnswer {
            accepted: false,
            last_name: "Exemplum".into(),
        }
    );
    // Any other word is taken, as the program reads it (R49-10).
    let mut other = body.clone();
    other[64] = 2;
    assert!(matches!(
        surname_answer(&other).unwrap(),
        WorldEvent::SurnameAnswer { accepted: true, .. }
    ));
    let mut full = body.clone();
    full[68..100].fill(b'a');
    assert!(surname_answer(&full).is_err());
    assert!(surname_answer(&body[..99]).is_err());
}

#[test]
fn eqmac_last_names_name_whose_and_what() {
    let mut body = [0_u8; 196];
    body[..8].copy_from_slice(b"Examplar");
    body[64..72].copy_from_slice(b"Examplar");
    body[128..136].copy_from_slice(b"Exemplum");
    body[194] = 1;
    assert_eq!(
        eqmac_last_name(&body).unwrap(),
        WorldEvent::LastName {
            name: "Examplar".into(),
            last_name: "Exemplum".into(),
        }
    );
    assert_eq!(
        crate::quarm::updates(EQMAC_LAST_NAME_OPCODE, &body).unwrap(),
        [eqmac_last_name(&body).unwrap()]
    );
    let mut answer = surname_request("Examplar", "Exemplum").unwrap();
    answer[64] = 1;
    assert_eq!(
        crate::quarm::updates(EQMAC_SURNAME_OPCODE, &answer).unwrap(),
        [WorldEvent::SurnameAnswer {
            accepted: true,
            last_name: "Exemplum".into(),
        }]
    );
    assert!(eqmac_last_name(&body[..195]).is_err());
    assert!(eqmac_last_name(&[0; 196]).is_err());
    // A 200-byte record is Titanium's, not EQMac's.
    assert!(eqmac_last_name(&[0; 200]).is_err());
}

#[test]
fn title_lists_carry_each_title_and_its_parts() {
    let mut body = 3_u32.to_le_bytes().to_vec();
    for (id, prefix, suffix) in [
        (7_u32, "Lord", ""),
        (9, "", "the Synthetic"),
        (12, "Sir", "of Tests"),
    ] {
        body.extend_from_slice(&id.to_le_bytes());
        body.extend_from_slice(prefix.as_bytes());
        body.push(0);
        body.extend_from_slice(suffix.as_bytes());
        body.push(0);
    }
    let choice = |id, prefix: &str, suffix: &str| TitleChoice {
        id,
        prefix: prefix.into(),
        suffix: suffix.into(),
    };
    assert_eq!(
        crate::world::titanium_update(TITLE_LIST_OPCODE, &body).unwrap(),
        Some(WorldEvent::TitleList(vec![
            choice(7, "Lord", ""),
            choice(9, "", "the Synthetic"),
            choice(12, "Sir", "of Tests"),
        ]))
    );
    assert_eq!(
        title_list(&0_u32.to_le_bytes()).unwrap(),
        WorldEvent::TitleList(Vec::new())
    );
    // Short, cut, a count past the end, bytes after, and a title 0.
    assert!(title_list(&[0; 3]).is_err());
    assert!(title_list(&body[..body.len() - 1]).is_err());
    let mut more = body.clone();
    more[0] = 4;
    assert!(title_list(&more).is_err());
    let mut huge = body.clone();
    huge[..4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(title_list(&huge).is_err());
    let mut trailing = body.clone();
    trailing.push(0);
    assert!(title_list(&trailing).is_err());
    let mut zero = body.clone();
    zero[4..8].fill(0);
    assert!(title_list(&zero).is_err());
    let WorldEvent::TitleList(read) = title_list(&body).unwrap() else {
        unreachable!()
    };
    assert_eq!(title_list_length(&read), body.len());

    // A text past 63 bytes, and a number listed twice.
    let entry = |id: u32, prefix: &str| {
        let mut entry = id.to_le_bytes().to_vec();
        entry.extend_from_slice(prefix.as_bytes());
        entry.extend([0, 0]);
        entry
    };
    let mut long = 1_u32.to_le_bytes().to_vec();
    long.extend(entry(7, &"a".repeat(64)));
    assert!(title_list(&long).is_err());
    let mut fits = 1_u32.to_le_bytes().to_vec();
    fits.extend(entry(7, &"a".repeat(63)));
    assert!(title_list(&fits).is_ok());
    let mut twice = 2_u32.to_le_bytes().to_vec();
    twice.extend(entry(7, "First"));
    twice.extend(entry(7, "Second"));
    assert_eq!(
        title_list(&twice).unwrap(),
        WorldEvent::TitleList(vec![choice(7, "First", "")])
    );
}

#[test]
fn a_title_choice_names_its_kind_then_its_number() {
    assert_eq!(set_title(7, false), [0, 0, 0, 0, 7, 0, 0, 0]);
    assert_eq!(set_title(9, true), [1, 0, 0, 0, 9, 0, 0, 0]);
    // 0 clears it.
    assert_eq!(set_title(0, true), [1, 0, 0, 0, 0, 0, 0, 0]);
}
