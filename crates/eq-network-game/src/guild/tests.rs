use super::*;
use crate::world::{titanium_update, WorldEvent};

/// A member as `EQEmu`'s Titanium encoder writes them.
fn member(name: &str, numbers: [u32; 8], note: &str, zone_id: u16) -> Vec<u8> {
    let mut entry = name.as_bytes().to_vec();
    entry.push(0);
    for number in numbers.into_iter().chain([1]) {
        entry.extend_from_slice(&number.to_be_bytes());
    }
    entry.extend_from_slice(note.as_bytes());
    entry.push(0);
    entry.extend_from_slice(&[0, 0]);
    entry.extend_from_slice(&zone_id.to_be_bytes());
    entry
}

/// A member list with the guild's name before it.
fn list(members: &[Vec<u8>]) -> Vec<u8> {
    let mut body = b"Synthetic Guild\0".to_vec();
    body.extend_from_slice(&u32::try_from(members.len()).unwrap().to_be_bytes());
    for entry in members {
        body.extend_from_slice(entry);
    }
    body
}

#[test]
fn member_lists_keep_each_member() {
    let body = list(&[
        // An online officer and banker: level 30, class 2, last on,
        // tribute on, 5,000 given, last given.
        member(
            "Firstmember",
            [30, 1, 2, 1, 1_700_000_000, 1, 5000, 1_700_000_100],
            "Main",
            202,
        ),
        // An offline member who is an alt, with no note.
        member("Secondmember", [5, 2, 11, 0, 1_600_000_000, 0, 0, 0], "", 0),
        // Both flags, and a rank this crate does not know.
        member("Third", [60, 3, 14, 9, 0, 0, 0, 0], "Alt of Firstmember", 1),
    ]);
    let Some(WorldEvent::Guild(GuildUpdate::Members(members))) =
        titanium_update(MEMBER_LIST_OPCODE, &body).unwrap()
    else {
        panic!("no member list");
    };
    assert_eq!(
        members[0],
        GuildMember {
            name: "Firstmember".into(),
            level: 30,
            class: 2,
            rank: GuildRank::Officer,
            banker: true,
            alt: false,
            last_on: 1_700_000_000,
            tribute: GuildTribute {
                on: true,
                total: 5000,
                last: 1_700_000_100,
            },
            note: "Main".into(),
            zone_id: Some(202),
        }
    );
    assert_eq!(
        (members[1].rank, members[1].banker, members[1].alt),
        (GuildRank::Member, false, true)
    );
    assert_eq!((members[1].zone_id, members[1].note.as_str()), (None, ""));
    assert_eq!(
        (members[2].rank, members[2].banker, members[2].alt),
        (GuildRank::Other(9), true, true)
    );
    assert_eq!(members[2].zone_id, Some(1));
    assert_eq!(
        titanium(MEMBER_LIST_OPCODE, &list(&[])).unwrap(),
        Some(GuildUpdate::Members(Vec::new()))
    );
    assert_eq!(titanium(0x1234, &body).unwrap(), None);
}

/// Little-endian words, as `EQEmu` builds its records.
fn le(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

/// A text field as `EQEmu` fills it: the text, then NULs.
fn text(text: &str, length: usize) -> Vec<u8> {
    let mut field = text.as_bytes().to_vec();
    field.resize(length, 0);
    field
}

#[test]
fn member_updates_say_where_a_member_is() {
    let update = |zone_id: u16| {
        let mut body = le(&[7]);
        body.extend(text("Member", NAME));
        body.extend_from_slice(&zone_id.to_le_bytes());
        body.extend_from_slice(&[0, 0]);
        body.extend(le(&[1_700_000_000]));
        body
    };
    let location = |zone_id| GuildUpdate::MemberLocation {
        guild_id: 7,
        name: "Member".into(),
        zone_id,
        last_on: 1_700_000_000,
    };
    assert_eq!(
        titanium_update(MEMBER_UPDATE_OPCODE, &update(202)).unwrap(),
        Some(WorldEvent::Guild(location(Some(202))))
    );
    assert_eq!(
        titanium(MEMBER_UPDATE_OPCODE, &update(0)).unwrap(),
        Some(location(None))
    );
    // The details record: the zone in 32 bits, and 1 while offline.
    let details = |zone_id: u32, offline: u32| {
        let mut body = le(&[7]);
        body.extend(text("Member", NAME));
        body.extend(le(&[zone_id, 1_700_000_000, offline]));
        body
    };
    assert_eq!(
        titanium(MEMBER_UPDATE_OPCODE, &details(202, 0)).unwrap(),
        Some(location(Some(202)))
    );
    assert_eq!(
        titanium(MEMBER_UPDATE_OPCODE, &details(202, 1)).unwrap(),
        Some(location(None))
    );
    assert!(titanium(MEMBER_UPDATE_OPCODE, &details(0x1_0000, 0)).is_err());
    assert!(titanium(MEMBER_UPDATE_OPCODE, &update(202)[..75]).is_err());
    let mut unended = update(202);
    unended[4..4 + NAME].fill(b'a');
    assert!(titanium(MEMBER_UPDATE_OPCODE, &unended).is_err());
}

#[test]
fn new_members_keep_their_level_class_rank_and_zone() {
    let mut body = le(&[7, 0, 30, 2, 1, 202, 1_700_000_000]);
    body.extend(text("Newmember", NAME));
    assert_eq!(
        titanium_update(MEMBER_ADD_OPCODE, &body).unwrap(),
        Some(WorldEvent::Guild(GuildUpdate::MemberAdded {
            guild_id: 7,
            name: "Newmember".into(),
            level: 30,
            class: 2,
            rank: GuildRank::Officer,
            zone_id: Some(202),
            last_on: 1_700_000_000,
        }))
    );
    assert!(titanium(MEMBER_ADD_OPCODE, &body[..91]).is_err());
    body[20..24].copy_from_slice(&0x1_0000u32.to_le_bytes());
    assert!(titanium(MEMBER_ADD_OPCODE, &body).is_err());
}

#[test]
fn ranks_read_alike_from_both_messages_of_their_number() {
    let rank = |words: [u32; 3], flags: u32| {
        let mut body = le(&words);
        body.extend(text("Member", NAME));
        body.extend(le(&[flags]));
        body
    };
    // A member's rank, as an alt and a banker.
    assert_eq!(
        titanium_update(MEMBER_RANK_OPCODE, &rank([7, 0, 2], 3)).unwrap(),
        Some(WorldEvent::Guild(GuildUpdate::MemberRank {
            guild_id: Some(7),
            name: "Member".into(),
            rank: GuildRank::Leader,
            banker: true,
            alt: true,
        }))
    );
    // The player's own, in the guild hall: no guild, a banker, and the
    // rank Titanium's encoder sends for EQEmu's rank of none.
    assert_eq!(
        titanium(MEMBER_RANK_OPCODE, &rank([0, 0, 9], 1)).unwrap(),
        Some(GuildUpdate::MemberRank {
            guild_id: None,
            name: "Member".into(),
            rank: GuildRank::Other(9),
            banker: true,
            alt: false,
        })
    );
    assert!(titanium(MEMBER_RANK_OPCODE, &rank([7, 0, 0], 2)[..79]).is_err());
}

#[test]
fn members_changes_name_the_guild_and_member() {
    let named = |names: &[&str], tail: &[u8]| {
        let mut body = le(&[7]);
        for name in names {
            body.extend(text(name, NAME));
        }
        body.extend_from_slice(tail);
        body
    };
    let cases = [
        (
            MEMBER_DELETE_OPCODE,
            named(&["Member"], &[]),
            GuildUpdate::MemberRemoved {
                guild_id: 7,
                name: "Member".into(),
            },
        ),
        (
            MEMBER_LEVEL_OPCODE,
            named(&["Member"], &le(&[31])),
            GuildUpdate::MemberLevel {
                guild_id: 7,
                name: "Member".into(),
                level: 31,
            },
        ),
        (
            MEMBER_NOTE_OPCODE,
            named(&["Member"], &text("A synthetic note", NOTE)),
            GuildUpdate::MemberNote {
                guild_id: 7,
                name: "Member".into(),
                note: "A synthetic note".into(),
            },
        ),
        (
            MEMBER_RENAME_OPCODE,
            named(&["Member", "Renamed"], &[]),
            GuildUpdate::MemberRenamed {
                guild_id: 7,
                old_name: "Member".into(),
                new_name: "Renamed".into(),
            },
        ),
        (
            RENAME_OPCODE,
            named(&["Synthetic Guild"], &[]),
            GuildUpdate::Renamed {
                guild_id: 7,
                name: "Synthetic Guild".into(),
            },
        ),
        (
            DISBAND_OPCODE,
            le(&[7]),
            GuildUpdate::Disbanded { guild_id: 7 },
        ),
    ];
    for (opcode, body, update) in cases {
        assert_eq!(
            titanium_update(opcode, &body).unwrap(),
            Some(WorldEvent::Guild(update)),
            "{opcode:#06x}"
        );
        assert!(titanium(opcode, &body[1..]).is_err(), "{opcode:#06x}");
        assert!(
            titanium(opcode, &[body.as_slice(), &[0]].concat()).is_err(),
            "{opcode:#06x}"
        );
    }
    // A name or note that fills its field.
    for (opcode, at, length) in [
        (MEMBER_DELETE_OPCODE, 4, 4 + NAME),
        (MEMBER_RENAME_OPCODE, 4 + NAME, 4 + 2 * NAME),
        (MEMBER_NOTE_OPCODE, 4 + NAME, 4 + NAME + NOTE),
    ] {
        let mut body = vec![0; length];
        body[at..].fill(b'a');
        assert!(titanium(opcode, &body).is_err(), "{opcode:#06x}");
    }
}

/// A record of two names, a 16-bit guild, two bytes and a rank, as
/// `GuildCommand_Struct` and `GuildRemove_Struct` lay them out.
fn command(first: &str, second: &str, guild_id: u16, rank: u32) -> Vec<u8> {
    let mut body = text(first, NAME);
    body.extend(text(second, NAME));
    body.extend_from_slice(&guild_id.to_le_bytes());
    body.extend_from_slice(&[0, 0]);
    body.extend(le(&[rank]));
    body
}

#[test]
fn invitations_name_the_inviter_guild_and_rank_on_both_generations() {
    let invite = |rank| GuildUpdate::Invite {
        inviter: "Inviter".into(),
        guild_id: 7,
        rank,
    };
    let body = command("Player", "Inviter", 7, 0);
    assert_eq!(
        titanium_update(INVITE_OPCODE, &body).unwrap(),
        Some(WorldEvent::Guild(invite(GuildRank::Member)))
    );
    assert_eq!(
        crate::quarm::updates(EQMAC_INVITE_OPCODE, &command("Player", "Inviter", 7, 1)).unwrap(),
        [WorldEvent::Guild(invite(GuildRank::Officer))]
    );
    let rejected = |body: &[u8]| {
        titanium(INVITE_OPCODE, body).is_err()
            && crate::quarm::updates(EQMAC_INVITE_OPCODE, body).is_err()
    };
    assert!(rejected(&body[..135]));
    assert!(rejected(&[body.as_slice(), &[0]].concat()));
    let mut unended = body;
    unended[NAME..2 * NAME].fill(b'a');
    assert!(rejected(&unended));
}

#[test]
fn eqmac_removals_name_the_member_removed() {
    // TAKP's and Quarm's record: no remover and no rank.
    let body = command("", "Member", 7, 0);
    assert_eq!(
        crate::quarm::updates(EQMAC_REMOVE_OPCODE, &body).unwrap(),
        [WorldEvent::Guild(GuildUpdate::MemberRemoved {
            guild_id: 7,
            name: "Member".into(),
        })]
    );
    assert!(crate::quarm::updates(EQMAC_REMOVE_OPCODE, &body[..135]).is_err());
    let mut unended = body;
    unended[NAME..2 * NAME].fill(b'a');
    assert!(crate::quarm::updates(EQMAC_REMOVE_OPCODE, &unended).is_err());
}

#[test]
fn member_lists_must_hold_what_they_count() {
    let entry = member("Member", [1, 0, 1, 0, 0, 0, 0, 0], "", 0);
    let body = list(&[entry.clone(), entry]);
    // One byte short ends inside the last member, and one byte more is
    // past it.
    assert!(titanium(MEMBER_LIST_OPCODE, &body[..body.len() - 1]).is_err());
    assert!(titanium(MEMBER_LIST_OPCODE, &[body.as_slice(), &[0]].concat()).is_err());
    // A count too high for the bytes left, and one too high to hold.
    let mut counted = body.clone();
    counted[16..20].copy_from_slice(&3u32.to_be_bytes());
    assert!(titanium(MEMBER_LIST_OPCODE, &counted).is_err());
    counted[16..20].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(titanium(MEMBER_LIST_OPCODE, &counted).is_err());
    // A name without its end.
    assert!(titanium(MEMBER_LIST_OPCODE, b"Synthetic Guild").is_err());
    assert!(titanium(MEMBER_LIST_OPCODE, &[]).is_err());
}

#[test]
fn guild_requests_carry_the_records_emu_reads() {
    let invite = titanium_invite("Invitee", "Player", 7, GuildRank::Member).unwrap();
    assert_eq!(invite.opcode, INVITE_OPCODE);
    assert_eq!(invite.body.len(), COMMAND_LENGTH);
    assert_eq!(&invite.body[..7], b"Invitee");
    assert_eq!(&invite.body[64..70], b"Player");
    assert_eq!(&invite.body[128..132], [7, 0, 0, 0]);
    assert_eq!(word(&invite.body, 132).unwrap(), 0);
    // What the session hears back from its own record reads the same.
    assert_eq!(
        super::invite(
            &titanium_invite("Player", "Inviter", 7, GuildRank::Officer)
                .unwrap()
                .body
        )
        .unwrap(),
        GuildUpdate::Invite {
            inviter: "Inviter".into(),
            guild_id: 7,
            rank: GuildRank::Officer
        }
    );
    let yes = titanium_answer_invite(
        "Inviter",
        "Player",
        7,
        GuildRank::Member,
        InviteAnswer::Accept,
    )
    .unwrap();
    assert_eq!(yes.opcode, INVITE_ACCEPT_OPCODE);
    assert_eq!(yes.body.len(), 136);
    assert_eq!(word(&yes.body, 128).unwrap(), 0);
    assert_eq!(word(&yes.body, 132).unwrap(), 7);
    // The program's answers (R11): the rank, 5, 3, 4, or the rank plus 10.
    for (answer, rank, wire) in [
        (InviteAnswer::Accept, GuildRank::Officer, 1),
        (InviteAnswer::Decline, GuildRank::Member, 5),
        (InviteAnswer::InAnotherGuild, GuildRank::Member, 3),
        (InviteAnswer::Busy, GuildRank::Member, 4),
        (InviteAnswer::AlreadyHeld, GuildRank::Officer, 11),
    ] {
        let sent = titanium_answer_invite("Inviter", "Player", 7, rank, answer).unwrap();
        assert_eq!(word(&sent.body, 128).unwrap(), wire, "{answer:?}");
    }
    let remove = titanium_remove("Member", "Player", 7).unwrap();
    assert_eq!(remove.opcode, REMOVE_OPCODE);
    assert_eq!(remove.body.len(), 136);
    assert!(titanium_remove("Member", "Player", 70_000).is_err());
    let motd = titanium_set_motd("Player", "Raid at eight").unwrap();
    assert_eq!(motd.opcode, SET_MOTD_OPCODE);
    assert_eq!(motd.body.len(), 648);
    assert_eq!(&motd.body[136..149], b"Raid at eight");
    assert!(titanium_set_motd("Player", &"x".repeat(512)).is_err());
    assert!(titanium_set_motd("Player", "line\nbreak").is_err());
    let leader = titanium_make_leader("Player", "Member").unwrap();
    assert_eq!((leader.opcode, leader.body.len()), (LEADER_OPCODE, 128));
    assert_eq!(&leader.body[64..70], b"Member");
    let demote = titanium_demote("Player", "Member").unwrap();
    assert_eq!((demote.opcode, demote.body.len()), (DEMOTE_OPCODE, 128));
    assert!(titanium_demote("Player", "").is_err());
    assert!(titanium_demote("Player", &"x".repeat(64)).is_err());
    let disband = titanium_delete(0x0102_0304, "Player").unwrap();
    assert_eq!((disband.opcode, disband.body.len()), (DELETE_OPCODE, 0x44));
    assert_eq!(&disband.body[..4], &[4, 3, 2, 1]);
    assert_eq!(&disband.body[4..11], b"Player\0");
    assert!(titanium_delete(7, "").is_err());
    let ask = titanium_get_motd(7, "Player").unwrap();
    assert_eq!((ask.opcode, ask.body.len()), (GET_MOTD_OPCODE, 648));
    assert_eq!(word(&ask.body, 0).unwrap(), 7);
    assert_eq!(&ask.body[4..11], b"Player\0");
}

#[test]
fn the_asked_motd_reads_as_its_own_channel() {
    let mut body = vec![0; 648];
    body[4..10].copy_from_slice(b"Player");
    body[68..74].copy_from_slice(b"Leader");
    body[136..149].copy_from_slice(b"Raid at eight");
    let asked = crate::chat::parse(MOTD_REPLY_OPCODE, &body, false)
        .unwrap()
        .unwrap();
    assert_eq!(asked.channel_name, crate::chat::ChannelName::GuildMotdReply);
    assert_eq!(
        asked.message.map(|message| message.text).as_deref(),
        Some("Raid at eight")
    );
    assert_eq!(asked.sender.as_deref(), Some("Leader"));
    let told = crate::chat::parse(0x475a, &body, false).unwrap().unwrap();
    assert_eq!(told.channel_name, crate::chat::ChannelName::GuildMotd);
}

#[test]
fn public_note_request_has_distinct_titanium_opcode_and_terminated_fixed_fields() {
    let encoded = titanium_public_note(0x1234_5678, "Scribe", "Friend", "new note").unwrap();
    let mut expected = vec![0; 388];
    expected[0..4].copy_from_slice(&0x1234_5678_u32.to_le_bytes());
    expected[4..10].copy_from_slice(b"Scribe");
    expected[68..74].copy_from_slice(b"Friend");
    expected[132..140].copy_from_slice(b"new note");
    assert_eq!((encoded.opcode, encoded.body), (0x17a2, expected));
    for note in [String::new(), "x".repeat(255)] {
        let sent = titanium_public_note(3, "Tester", "Friend", &note).unwrap();
        assert_eq!(&sent.body[132..132 + note.len()], note.as_bytes());
        assert_eq!(sent.body.last(), Some(&0));
    }
    for note in ["x".repeat(256), "A\0B".into(), "newline\n".into()] {
        assert!(titanium_public_note(3, "Tester", "Friend", &note).is_err());
    }
}

#[test]
fn war_and_peace_carry_both_names_the_guild_the_days_and_a_one() {
    let word = |body: &[u8], at: usize| u32::from_le_bytes(body[at..at + 4].try_into().unwrap());
    let war = titanium_war("Leader", "Player", 12, 3).unwrap();
    assert_eq!((war.opcode, war.body.len()), (WAR_OPCODE, 0x8c));
    assert_eq!(&war.body[..7], b"Leader\0");
    assert_eq!(&war.body[0x40..0x47], b"Player\0");
    assert!(war.body[0x47..0x80].iter().all(|byte| *byte == 0));
    assert_eq!(
        (
            word(&war.body, 0x80),
            word(&war.body, 0x84),
            word(&war.body, 0x88)
        ),
        (12, 3, 1)
    );
    // None, or anything outside 1 to 14, goes as 14 (0x49db44).
    for days in [0, 15, u32::MAX] {
        let war = titanium_war("Leader", "Player", 12, days).unwrap();
        assert_eq!(word(&war.body, 0x84), WAR_DAYS);
    }
    let peace = titanium_peace("Leader", "Player", 12).unwrap();
    assert_eq!((peace.opcode, peace.body.len()), (PEACE_OPCODE, 0x8c));
    assert_eq!(
        (
            word(&peace.body, 0x80),
            word(&peace.body, 0x84),
            word(&peace.body, 0x88)
        ),
        (12, 0, 1)
    );
    assert!(titanium_war("", "Player", 12, 3).is_err());
    assert!(titanium_peace(&"x".repeat(64), "Player", 12).is_err());
}
