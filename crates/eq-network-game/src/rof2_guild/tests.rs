//! Made-up guild messages.
use super::*;

fn text(buf: &mut Vec<u8>, value: &str) {
    buf.extend(value.as_bytes());
    buf.push(0);
}

fn big(buf: &mut Vec<u8>, values: &[u32]) {
    for value in values {
        buf.extend(value.to_be_bytes());
    }
}

fn little(buf: &mut Vec<u8>, values: &[u32]) {
    for value in values {
        buf.extend(value.to_le_bytes());
    }
}

fn field64(value: &str) -> Vec<u8> {
    let mut bytes = value.as_bytes().to_vec();
    bytes.resize(64, 0);
    bytes
}

/// One member as the list lays it out, `RoF2` fashion.
fn member(buf: &mut Vec<u8>, name: &str, flags: u32, note: &str, zone: u16) {
    text(buf, name);
    big(buf, &[50, flags, 3, 2, 1000, 1, 0, 7, 900, 1]);
    text(buf, note);
    buf.extend(0_u16.to_be_bytes());
    buf.extend(zone.to_be_bytes());
    big(buf, &[1, 0]);
}

fn list(members: &[(&str, u32, &str, u16)]) -> Vec<u8> {
    let mut body = Vec::new();
    text(&mut body, "Tester");
    big(&mut body, &[0, u32::try_from(members.len()).unwrap()]);
    for (name, flags, note, zone) in members {
        member(&mut body, name, *flags, note, *zone);
    }
    body
}

fn read_members(body: &[u8]) -> Result<Vec<guild::GuildMember>> {
    match read(MEMBER_LIST_OPCODE, body)? {
        Some(GuildUpdate::Members(members)) => Ok(members),
        other => bail!("not a member list: {other:?}"),
    }
}

#[test]
fn a_member_list_reads_each_record_with_its_three_extra_words() {
    let body = list(&[("Anna", 1, "hello", 45), ("Bo", 2, "", 0)]);
    let members = read_members(&body).unwrap();
    assert_eq!(members.len(), 2);
    assert_eq!(members[0].name, "Anna");
    assert_eq!(members[0].level, 50);
    assert_eq!(members[0].class, 3);
    assert_eq!(members[0].last_on, 1000);
    assert_eq!((members[0].banker, members[0].alt), (true, false));
    assert_eq!(members[0].note, "hello");
    assert_eq!(members[0].zone_id, Some(45));
    assert!(members[0].tribute.on);
    assert_eq!(
        (members[0].tribute.total, members[0].tribute.last),
        (7, 900)
    );
    assert_eq!((members[1].banker, members[1].alt), (false, true));
    assert_eq!(members[1].zone_id, None);
}

#[test]
fn a_member_list_that_does_not_fit_its_layout_is_an_error() {
    let body = list(&[("Anna", 0, "", 1)]);
    // Cut inside the last record, and a stray byte after it.
    assert!(read_members(&body[..body.len() - 1]).is_err());
    let mut longer = body.clone();
    longer.push(0);
    assert!(read_members(&longer).is_err());
    // A count past what the bytes hold.
    let mut counted = list(&[]);
    let at = counted.len() - 4;
    counted[at..].copy_from_slice(&9_u32.to_be_bytes());
    assert!(read_members(&counted).is_err());
    // The Titanium record is shorter, so it is not read as this one.
    let mut titanium = Vec::new();
    text(&mut titanium, "Tester");
    big(&mut titanium, &[1]);
    text(&mut titanium, "Anna");
    big(&mut titanium, &[50, 0, 3, 2, 1000, 1, 0, 7, 1]);
    text(&mut titanium, "");
    titanium.extend([0; 4]);
    assert!(read_members(&titanium).is_err());
}

#[test]
fn a_member_update_gives_the_zone_and_last_seen_and_an_offline_member_none() {
    let mut body = field64("Anna");
    let mut at = vec![0; 0];
    little(&mut at, &[9]);
    at.append(&mut body);
    body = at;
    body.extend(45_u16.to_le_bytes());
    body.extend(0_u16.to_le_bytes());
    little(&mut body, &[1234, 0]);
    assert_eq!(body.len(), 80);
    let update = read(MEMBER_UPDATE_OPCODE, &body).unwrap().unwrap();
    assert_eq!(
        update,
        GuildUpdate::MemberLocation {
            guild_id: 9,
            name: "Anna".into(),
            zone_id: Some(45),
            last_on: 1234,
        }
    );
    let mut offline = body.clone();
    offline[76] = 1;
    let Some(GuildUpdate::MemberLocation { zone_id, .. }) =
        read(MEMBER_UPDATE_OPCODE, &offline).unwrap()
    else {
        panic!("not a location");
    };
    assert_eq!(zone_id, None);
    assert!(read(MEMBER_UPDATE_OPCODE, &body[..76]).is_err());
}

fn with_guild(guild: u32, rest: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    little(&mut body, &[guild]);
    body.extend(rest);
    body
}

#[test]
fn a_new_member_and_a_rank_change_are_read_from_their_records() {
    let mut add = Vec::new();
    little(&mut add, &[9, 0, 0, 0, 12, 4, 3, 1, 77, 555]);
    add.extend(field64("Cleo"));
    let Some(GuildUpdate::MemberAdded {
        guild_id,
        name,
        level,
        class,
        rank,
        zone_id,
        last_on,
    }) = read(MEMBER_ADD_OPCODE, &add).unwrap()
    else {
        panic!("not an addition");
    };
    assert_eq!((guild_id, name.as_str(), level, class), (9, "Cleo", 12, 4));
    assert_eq!(rank, GuildRank::Officer);
    assert_eq!((zone_id, last_on), (Some(77), 555));
    assert!(read(MEMBER_ADD_OPCODE, &add[..103]).is_err());

    let mut rank_body = Vec::new();
    little(&mut rank_body, &[9, 1]);
    rank_body.extend(field64("Cleo"));
    little(&mut rank_body, &[3, 0]);
    let Some(GuildUpdate::MemberRank {
        name,
        rank,
        banker,
        alt,
        ..
    }) = read(MEMBER_RANK_OPCODE, &rank_body).unwrap()
    else {
        panic!("not a rank");
    };
    assert_eq!((name.as_str(), rank), ("Cleo", GuildRank::Leader));
    assert!(banker && alt);
    assert!(read(MEMBER_RANK_OPCODE, &rank_body[..79]).is_err());
}

#[test]
fn the_smaller_updates_are_read_in_their_own_records() {
    let delete = with_guild(9, &field64("Dax"));
    assert_eq!(
        read(MEMBER_DELETE_OPCODE, &delete).unwrap(),
        Some(GuildUpdate::MemberRemoved {
            guild_id: 9,
            name: "Dax".into()
        })
    );
    let mut level = delete.clone();
    little(&mut level, &[61]);
    assert_eq!(
        read(MEMBER_LEVEL_OPCODE, &level).unwrap(),
        Some(GuildUpdate::MemberLevel {
            guild_id: 9,
            name: "Dax".into(),
            level: 61
        })
    );
    let mut note = delete.clone();
    let mut words = b"be kind".to_vec();
    words.resize(256, 0);
    note.extend(words);
    assert_eq!(
        read(MEMBER_NOTE_OPCODE, &note).unwrap(),
        Some(GuildUpdate::MemberNote {
            guild_id: 9,
            name: "Dax".into(),
            note: "be kind".into()
        })
    );
    let mut rename = delete.clone();
    rename.extend(field64("Dexter"));
    assert_eq!(
        read(MEMBER_RENAME_OPCODE, &rename).unwrap(),
        Some(GuildUpdate::MemberRenamed {
            guild_id: 9,
            old_name: "Dax".into(),
            new_name: "Dexter".into()
        })
    );
    assert_eq!(
        read(RENAME_OPCODE, &with_guild(9, &field64("The Few"))).unwrap(),
        Some(GuildUpdate::Renamed {
            guild_id: 9,
            name: "The Few".into()
        })
    );
    assert_eq!(
        read(DISBAND_OPCODE, &with_guild(9, &[])).unwrap(),
        Some(GuildUpdate::Disbanded { guild_id: 9 })
    );
    assert!(read(DISBAND_OPCODE, &[]).is_err());
    assert!(read(MEMBER_LEVEL_OPCODE, &delete).is_err());
}

#[test]
fn an_invitation_is_read_at_either_length_and_another_opcode_is_not_ours() {
    // The invitee's name, then the inviter's.
    let mut body = field64("Tester");
    body.extend(field64("Boss"));
    // The guild's number (a short), two bytes, the rank (a word).
    body.extend(5_u16.to_le_bytes());
    body.extend([0; 2]);
    little(&mut body, &[2]);
    assert_eq!(body.len(), 136);
    let short = read(INVITE_OPCODE, &body).unwrap().unwrap();
    assert!(
        matches!(short, GuildUpdate::Invite { ref inviter, guild_id: 5, .. } if inviter == "Boss")
    );
    body.extend([0; 4]);
    assert_eq!(read(INVITE_OPCODE, &body).unwrap().unwrap(), short);
    assert_eq!(read(0x7777, &body).unwrap(), None);
}

#[test]
fn rof2s_rank_numbers_are_not_titaniums() {
    assert_eq!(rank(1), GuildRank::Leader);
    assert_eq!(rank(3), GuildRank::Officer);
    assert_eq!(rank(5), GuildRank::Member);
    // Senior officer, and the unranked, stay as sent.
    assert_eq!(rank(2), GuildRank::Other(2));
    assert_eq!(rank(0), GuildRank::Other(0));
    for wire in 0..10 {
        assert_eq!(rank_wire(rank(wire)), wire);
    }
}

#[test]
fn a_member_list_reads_the_rank_in_rof2s_numbers() {
    let mut body = Vec::new();
    text(&mut body, "Tester");
    big(&mut body, &[0, 1]);
    text(&mut body, "Anna");
    big(&mut body, &[50, 0, 3, 5, 1000, 1, 0, 7, 900, 1]);
    text(&mut body, "");
    body.extend([0; 4]);
    big(&mut body, &[1, 0]);
    assert_eq!(read_members(&body).unwrap()[0].rank, GuildRank::Member);
}

#[test]
fn an_invitation_offers_the_rank_in_rof2s_number_at_the_length_the_server_takes() {
    let sent = invite("Friend", "Tester", 9, GuildRank::Officer).unwrap();
    assert_eq!((sent.opcode, sent.body.len()), (0x7099, 136));
    assert_eq!(&sent.body[..6], b"Friend");
    assert_eq!(&sent.body[64..70], b"Tester");
    assert_eq!(&sent.body[128..130], &9_u16.to_le_bytes());
    assert_eq!(&sent.body[132..], &3_u32.to_le_bytes());
    assert!(invite("", "Tester", 9, GuildRank::Member).is_err());
    assert!(invite("Friend", "Tester", 70_000, GuildRank::Member).is_err());
}

#[test]
fn the_answer_to_an_invitation_is_the_rank_or_a_decline_the_server_reads_as_one() {
    let yes = answer_invite(
        "Boss",
        "Tester",
        9,
        GuildRank::Member,
        guild::InviteAnswer::Accept,
    )
    .unwrap();
    assert_eq!((yes.opcode, yes.body.len()), (0x7053, 136));
    assert_eq!(&yes.body[128..132], &5_u32.to_le_bytes());
    assert_eq!(&yes.body[132..], &9_u32.to_le_bytes());
    for answer in [
        guild::InviteAnswer::Decline,
        guild::InviteAnswer::InAnotherGuild,
        guild::InviteAnswer::Busy,
        guild::InviteAnswer::AlreadyHeld,
    ] {
        let no = answer_invite("Boss", "Tester", 9, GuildRank::Member, answer).unwrap();
        assert_eq!(&no.body[128..132], &9_u32.to_le_bytes());
    }
}

#[test]
fn a_removal_and_a_demotion_take_the_longer_records() {
    let removal = remove("Dax", "Tester", 9).unwrap();
    assert_eq!((removal.opcode, removal.body.len()), (0x1444, 140));
    assert_eq!(&removal.body[..3], b"Dax");
    assert_eq!(&removal.body[136..], &[0; 4]);
    let demotion = demote("Tester", "Dax").unwrap();
    assert_eq!((demotion.opcode, demotion.body.len()), (0x2d4e, 132));
    assert_eq!(&demotion.body[..6], b"Tester");
    assert_eq!(&demotion.body[128..], &5_u32.to_le_bytes());
}

#[test]
fn the_requests_the_server_takes_unchanged_keep_their_records_and_take_rof2s_opcodes() {
    let motd = get_motd(9, "Tester").unwrap();
    assert_eq!((motd.opcode, motd.body.len()), (0x36e0, 648));
    let note = public_note(9, "Tester", "Dax", "kind").unwrap();
    assert_eq!((note.opcode, note.body.len()), (0x5053, 388));
    let set = set_motd("Tester", "welcome").unwrap();
    assert_eq!((set.opcode, set.body.len()), (0x0b0b, 648));
    let leader = make_leader("Tester", "Dax").unwrap();
    assert_eq!((leader.opcode, leader.body.len()), (0x7e09, 128));
    let gone = delete(9, "Tester").unwrap();
    assert_eq!(gone.opcode, 0x3708);
    assert!(public_note(9, "Tester", "Dax", &"n".repeat(256)).is_err());
}

#[test]
fn the_list_of_guilds_names_each_at_its_number() {
    let mut body = vec![0; 64];
    little(&mut body, &[3, 4]);
    text(&mut body, "The Few");
    little(&mut body, &[90]);
    text(&mut body, "Other");
    little(&mut body, &[7]);
    text(&mut body, "");
    assert_eq!(
        names(&body).unwrap(),
        vec![(4, "The Few".to_owned()), (90, "Other".to_owned())]
    );
    assert!(names(&body[..body.len() - 1]).is_err());
    let mut longer = body.clone();
    longer.push(0);
    assert!(names(&longer).is_err());
    let mut counted = body.clone();
    counted[64..68].copy_from_slice(&40_u32.to_le_bytes());
    assert!(names(&counted).is_err());
    assert!(names(&body[..60]).is_err());
}
