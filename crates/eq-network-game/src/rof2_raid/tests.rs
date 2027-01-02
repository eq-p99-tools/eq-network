use super::*;

/// A `RoF2` update of this action and length, naming the player, the leader
/// and a parameter, in `RoF2`'s offsets.
fn update(action: u32, length: usize, player: &str, leader: &str, parameter: u32) -> Vec<u8> {
    let mut body = vec![0; length];
    body[..4].copy_from_slice(&action.to_le_bytes());
    body[4..4 + player.len()].copy_from_slice(player.as_bytes());
    body[72..72 + leader.len()].copy_from_slice(leader.as_bytes());
    body[136..140].copy_from_slice(&parameter.to_le_bytes());
    body
}

#[test]
fn a_command_is_titaniums_with_one_word_after_the_players_name() {
    let invite = widen(raid::invite("Friend", "Tester").unwrap());
    assert_eq!((invite.opcode, invite.body.len()), (0x55ac, 140));
    assert_eq!(invite.body[..4], 3u32.to_le_bytes());
    assert_eq!(&invite.body[4..10], b"Friend");
    assert_eq!(invite.body[68..72], [0; 4]);
    assert_eq!(&invite.body[72..78], b"Tester");
    let moved = widen(raid::move_member("Tester", "Friend", Some(3)).unwrap());
    assert_eq!(moved.body[..4], 6u32.to_le_bytes());
    assert_eq!(&moved.body[72..78], b"Friend");
    assert_eq!(moved.body[136..140], 3u32.to_le_bytes());
}

#[test]
fn a_text_follows_the_longer_record() {
    let motd = widen(raid::motd("Tester", "Pull at nine").unwrap());
    assert_eq!(motd.body.len(), 140 + 1024);
    assert_eq!(&motd.body[140..152], b"Pull at nine");
    let note = widen(raid::note("Tester", "Friend", "Healer").unwrap());
    assert_eq!(note.body.len(), 140 + 64);
    assert_eq!(&note.body[72..78], b"Friend");
    assert_eq!(&note.body[140..146], b"Healer");
}

#[test]
fn an_invitation_a_removal_a_lock_and_the_lead_read_from_the_longer_record() {
    assert_eq!(
        read(UPDATE_OPCODE, &update(20, 140, "Tester", "Leader", 0)).unwrap(),
        Some(RaidUpdate::Invited {
            inviter: "Leader".into()
        })
    );
    assert_eq!(
        read(UPDATE_OPCODE, &update(1, 140, "Friend", "Leader", 0)).unwrap(),
        Some(RaidUpdate::Removed {
            member: "Friend".into()
        })
    );
    assert_eq!(
        read(UPDATE_OPCODE, &update(5, 140, "Tester", "Leader", 0)).unwrap(),
        Some(RaidUpdate::Disbanded)
    );
    assert_eq!(
        read(UPDATE_OPCODE, &update(30, 140, "Friend", "Friend", 0)).unwrap(),
        Some(RaidUpdate::Leader {
            name: "Friend".into()
        })
    );
    assert_eq!(
        read(UPDATE_OPCODE, &update(17, 140, "Leader", "Leader", 0)).unwrap(),
        Some(RaidUpdate::Locked {
            locked: true,
            by: "Leader".into()
        })
    );
}

#[test]
fn a_member_reads_with_its_group_and_the_bytes_after_the_longer_record() {
    let mut body = update(0, 143, "Friend", "Leader", 2);
    body[140..143].copy_from_slice(&[11, 60, 1]);
    assert_eq!(
        read(UPDATE_OPCODE, &body).unwrap(),
        Some(RaidUpdate::Added(raid::RaidMember {
            name: "Friend".into(),
            group: Some(2),
            class: 11,
            level: 60,
            group_leader: true,
        }))
    );
    // A short record cannot hold the member's bytes.
    assert!(read(UPDATE_OPCODE, &update(0, 140, "Friend", "Leader", 2)).is_err());
}

#[test]
fn a_creation_a_motd_and_a_note_read_and_the_titanium_only_actions_do_not() {
    assert_eq!(
        read(UPDATE_OPCODE, &update(8, 140, "Leader", "", 0)).unwrap(),
        Some(RaidUpdate::Created {
            leader: "Leader".into()
        })
    );
    let mut motd = update(35, 140 + 1024, "Tester", "Tester", 0);
    motd[140..149].copy_from_slice(b"Pull soon");
    assert_eq!(
        read(UPDATE_OPCODE, &motd).unwrap(),
        Some(RaidUpdate::Motd {
            text: "Pull soon".into()
        })
    );
    let mut note = update(36, 140 + 64, "Tester", "Friend", 0);
    note[140..144].copy_from_slice(b"Tank");
    assert_eq!(
        read(UPDATE_OPCODE, &note).unwrap(),
        Some(RaidUpdate::Note {
            name: "Friend".into(),
            text: "Tank".into()
        })
    );
    // The loot rules and the leadership banks are Titanium's, and a bare
    // zone-in notice is no news.
    for action in [14, 15, 32, 33, 34, 10] {
        assert_eq!(
            read(UPDATE_OPCODE, &update(action, 140, "Tester", "Tester", 1)).unwrap(),
            None,
            "{action}"
        );
    }
    assert_eq!(
        read(0x1f21, &update(5, 140, "Tester", "", 0)).unwrap(),
        None
    );
}
