//! Made-up group messages.
use super::*;

fn record(first: &str, second: &str) -> Vec<u8> {
    pair(first, second).unwrap()
}

/// A roster body the way the layout lays it out.
fn roster_body(leader: &str, names: &[&str]) -> Vec<u8> {
    let mut body = vec![0; 4];
    body.extend(u32::try_from(names.len()).unwrap().to_le_bytes());
    body.extend(leader.as_bytes());
    body.push(0);
    for (index, name) in names.iter().enumerate() {
        body.extend(u32::try_from(index).unwrap().to_le_bytes());
        body.extend(name.as_bytes());
        body.push(0);
        body.extend([0; MEMBER_FIXED - 4]);
    }
    body
}

#[test]
fn an_invitation_names_the_invitee_then_the_inviter() {
    let sent = invite("Friend", "Tester").unwrap();
    assert_eq!((sent.opcode, sent.body.len()), (0x6110, 148));
    assert_eq!(&sent.body[..6], b"Friend");
    assert_eq!(&sent.body[64..70], b"Tester");
    assert!(invite("", "Tester").is_err());
    assert!(invite(&"a".repeat(64), "Tester").is_err());
}

#[test]
fn joining_names_the_inviter_then_the_player_and_leaving_names_the_player_twice() {
    let sent = follow("Leader", "Tester").unwrap();
    assert_eq!((sent.opcode, sent.body.len()), (0x1649, 148));
    assert_eq!(&sent.body[..6], b"Leader");
    assert_eq!(&sent.body[64..70], b"Tester");
    let left = disband("Tester").unwrap();
    assert_eq!(left.opcode, 0x4c10);
    assert_eq!(left.body[..6], left.body[64..70]);
}

#[test]
fn an_invitation_read_names_both_and_refuses_a_short_or_empty_one() {
    let body = record("Tester", "Leader");
    assert_eq!(
        read(INVITE_OPCODE, &body).unwrap(),
        Some(GroupUpdate::Invited {
            inviter: "Leader".into(),
            player: "Tester".into(),
            kind: InvitationKind::Initial,
            id: None,
        })
    );
    assert!(read(INVITE_OPCODE, &body[..147]).is_err());
    let mut nameless = body;
    nameless[64] = 0;
    assert!(read(INVITE_OPCODE, &nameless).is_err());
}

#[test]
fn a_join_a_departure_and_a_disband_read_from_their_own_records() {
    let body = record("Tester", "Friend");
    assert_eq!(
        read(JOINED_OPCODE, &body).unwrap(),
        Some(GroupUpdate::Joined {
            member: "Friend".into()
        })
    );
    assert_eq!(
        read(DISBAND_OTHER_OPCODE, &body).unwrap(),
        Some(GroupUpdate::Left {
            member: "Friend".into()
        })
    );
    assert_eq!(
        read(DISBAND_YOU_OPCODE, &body).unwrap(),
        Some(GroupUpdate::Disbanded)
    );
    assert_eq!(read(0x0001, &body).unwrap(), None);
}

#[test]
fn a_roster_lists_the_others_and_names_the_leader() {
    let body = roster_body("Leader", &["Tester", "Leader", "Friend"]);
    assert_eq!(
        read(ROSTER_OPCODE, &body).unwrap(),
        Some(GroupUpdate::Members {
            leader: "Leader".into(),
            members: vec!["Leader".into(), "Friend".into()],
        })
    );
}

#[test]
fn a_roster_that_runs_short_or_claims_too_many_is_refused() {
    let body = roster_body("Leader", &["Tester", "Leader"]);
    assert!(read(ROSTER_OPCODE, &body[..body.len() - 1]).is_err());
    // Seven full records are still too many for a group, and none is not a
    // roster.
    let seven = roster_body("Leader", &["A", "B", "C", "D", "E", "F", "G"]);
    assert!(read(ROSTER_OPCODE, &seven).is_err());
    let none = roster_body("Leader", &[]);
    assert!(read(ROSTER_OPCODE, &none).is_err());
    assert!(read(ROSTER_OPCODE, &[]).is_err());
}
