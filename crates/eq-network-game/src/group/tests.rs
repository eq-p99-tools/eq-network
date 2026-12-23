/// Quarm's handlers (SecretsOTheP/EQMacEmu fc75fcf, `zone/client_packet.cpp`)
/// drop a group request of any other size: `Handle_OP_GroupInvite2` 193
/// (`GroupInvite_Struct`), `GroupFollow` and `GroupDisband` 128
/// (`GroupGeneric_Struct`), `GroupCancelInvite` 129 (`GroupCancel_Struct`).
#[test]
fn eqmac_requests_are_the_sizes_quarms_handlers_check() {
    for (command, length) in [
        (
            crate::group::eqmac_invite("Friend", "Tester", false).unwrap(),
            193,
        ),
        (
            crate::group::eqmac_invite("Friend", "Tester", true).unwrap(),
            193,
        ),
        (crate::group::eqmac_follow("Leader", "Tester").unwrap(), 128),
        (crate::group::eqmac_disband("Tester").unwrap(), 128),
        (
            crate::group::eqmac_decline("Leader", "Tester").unwrap(),
            129,
        ),
    ] {
        assert_eq!(command.body.len(), length, "{:#06x}", command.opcode);
    }
}

use super::*;

/// A name in its field, at a place in a body.
fn put(body: &mut [u8], at: usize, text: &str) {
    body[at..at + text.len()].copy_from_slice(text.as_bytes());
}

#[test]
fn eqmac_sends_the_same_requests_with_its_own_opcodes() {
    let invited = eqmac_invite("Friend", "Tester", false).unwrap();
    assert_eq!(
        (invited.opcode, invited.body.len()),
        (EQMAC_INVITE_OPCODE, 193)
    );
    assert_eq!(
        invited.body[..128],
        invite("Friend", "Tester").unwrap().body
    );
    assert!(invited.body[128..].iter().all(|byte| *byte == 0));
    let followed = eqmac_follow("Leader", "Tester").unwrap();
    assert_eq!(
        (followed.opcode, followed.body),
        (
            EQMAC_FOLLOW_OPCODE,
            follow("Leader", "Tester").unwrap().body
        )
    );
    let declined = eqmac_decline("Leader", "Tester").unwrap();
    assert_eq!(
        (declined.opcode, declined.body.len()),
        (EQMAC_CANCEL_OPCODE, 129)
    );
    let left = eqmac_disband("Tester").unwrap();
    assert_eq!(
        (left.opcode, left.body),
        (EQMAC_DISBAND_OPCODE, disband("Tester").unwrap().body)
    );
    assert!(eqmac_invite("", "Tester", false).is_err());
    // A leader invites with the second opcode, and the same body.
    let led = eqmac_invite("Friend", "Tester", true).unwrap();
    assert_eq!(led.opcode, EQMAC_INVITE2_OPCODE);
    assert_eq!(
        led.body,
        eqmac_invite("Friend", "Tester", false).unwrap().body
    );
}

#[test]
fn eqmac_news_reads_as_titaniums() {
    // TAKP passes the inviter's 193 bytes on to the invitee.
    let mut invitation = vec![0; 193];
    put(&mut invitation, 0, "Tester");
    put(&mut invitation, 64, "Leader");
    let invited = Some(GroupUpdate::Invited {
        inviter: "Leader".into(),
        player: "Tester".into(),
        kind: InvitationKind::Initial,
        id: None,
    });
    assert_eq!(
        decode_eqmac(EQMAC_INVITE_OPCODE, &invitation).unwrap(),
        invited
    );
    assert_eq!(
        decode_eqmac(EQMAC_INVITE2_OPCODE, &invitation).unwrap(),
        invited
    );
    // The inviter hears they formed the group: GroupJoin_Struct, 388
    // bytes, action 9.
    let mut formed = vec![0; 388];
    formed[..4].copy_from_slice(&9u32.to_le_bytes());
    put(&mut formed, 4, "Leader");
    put(&mut formed, 68, "Leader");
    assert_eq!(
        decode_eqmac(EQMAC_UPDATE_OPCODE, &formed).unwrap(),
        Some(GroupUpdate::Formed {
            leader: "Leader".into()
        })
    );
    // The full list: GroupUpdate_Struct, the leader at 388.
    let mut list = vec![0; 708];
    list[..4].copy_from_slice(&7u32.to_le_bytes());
    put(&mut list, 68, "Friend");
    put(&mut list, 388, "Leader");
    assert_eq!(
        decode_eqmac(EQMAC_UPDATE_OPCODE, &list).unwrap(),
        Some(GroupUpdate::Members {
            leader: "Leader".into(),
            members: vec!["Friend".into()],
        })
    );
    // Titanium's opcodes mean nothing on this wire, nor EQMac's on
    // Titanium's.
    assert_eq!(decode_eqmac(INVITE_OPCODE, &invitation).unwrap(), None);
    assert_eq!(decode(EQMAC_INVITE_OPCODE, &invitation).unwrap(), None);
    assert!(decode_eqmac(EQMAC_UPDATE_OPCODE, &formed[..100]).is_err());
}

#[test]
fn eqmac_has_its_own_ways_out_and_its_own_list() {
    // The quiet way out (GroupGeneric_Struct2, 136 bytes, action 5)
    // naming the player removes them; naming no one says nothing.
    let mut removed = vec![0; 136];
    removed[..4].copy_from_slice(&5u32.to_le_bytes());
    put(&mut removed, 4, "Tester");
    put(&mut removed, 68, "Tester");
    removed[132..].copy_from_slice(&12001u32.to_le_bytes());
    assert_eq!(
        decode_eqmac(EQMAC_UPDATE_OPCODE, &removed).unwrap(),
        Some(GroupUpdate::Left {
            member: "Tester".into(),
        })
    );
    let mut cleared = vec![0; 136];
    cleared[..4].copy_from_slice(&5u32.to_le_bytes());
    assert_eq!(decode_eqmac(EQMAC_UPDATE_OPCODE, &cleared).unwrap(), None);
    assert!(decode_eqmac(EQMAC_UPDATE_OPCODE, &cleared[..100]).is_err());
    // EQMac's short action-5 record is not native Titanium's full form.
    assert!(decode(UPDATE_OPCODE, &removed).is_err());
    // The empty acceptance as a zone admits a player in no group.
    assert_eq!(decode_eqmac(EQMAC_FOLLOW_OPCODE, &[]).unwrap(), None);
    assert!(decode_eqmac(EQMAC_FOLLOW_OPCODE, &[0; 64]).is_err());
    // The profile's six places, the player among them.
    let mut places = vec![0; 384];
    put(&mut places, 0, "Leader");
    put(&mut places, 64, "tester");
    put(&mut places, 192, "Friend");
    assert_eq!(
        profile_members(&places, "Tester"),
        Some(GroupUpdate::Members {
            leader: String::new(),
            members: vec!["Leader".into(), "Friend".into()],
        })
    );
    let mut alone = vec![0; 384];
    put(&mut alone, 0, "Tester");
    assert_eq!(profile_members(&alone, "Tester"), None);
    assert_eq!(profile_members(&[0; 384], "Tester"), None);
}

#[test]
fn requests_name_who_they_are_for() {
    let invited = invite("Friend", "Tester").unwrap();
    assert_eq!((invited.opcode, invited.body.len()), (INVITE_OPCODE, 128));
    assert_eq!(&invited.body[..6], b"Friend");
    assert_eq!(&invited.body[64..70], b"Tester");
    let followed = follow("Leader", "Tester").unwrap();
    assert_eq!(
        (followed.opcode, &followed.body[..6]),
        (FOLLOW_OPCODE, &b"Leader"[..])
    );
    assert_eq!(&followed.body[64..70], b"Tester");
    let declined = decline("Leader", "Tester").unwrap();
    assert_eq!((declined.opcode, declined.body.len()), (CANCEL_OPCODE, 129));
    let left = disband("Tester").unwrap();
    assert_eq!(
        (left.opcode, &left.body[..6], &left.body[64..70]),
        (DISBAND_OPCODE, &b"Tester"[..], &b"Tester"[..])
    );
    assert!(invite("", "Tester").is_err());
    assert!(invite(&"x".repeat(64), "Tester").is_err());
}

#[test]
fn the_servers_word_names_the_group() {
    let mut invitation = vec![0; 128];
    put(&mut invitation, 0, "Tester");
    put(&mut invitation, 64, "Leader");
    assert_eq!(
        decode(INVITE_OPCODE, &invitation).unwrap(),
        Some(GroupUpdate::Invited {
            inviter: "Leader".into(),
            player: "Tester".into(),
            kind: InvitationKind::Initial,
            id: None,
        })
    );
    let mut accepted = vec![0; 128];
    put(&mut accepted, 0, "Tester");
    put(&mut accepted, 64, "Friend");
    assert_eq!(
        decode(FOLLOW_OPCODE, &accepted).unwrap(),
        Some(GroupUpdate::Accepted {
            member: "Friend".into()
        })
    );
    accepted.push(0);
    assert_eq!(
        decode(CANCEL_OPCODE, &accepted).unwrap(),
        Some(GroupUpdate::Declined {
            member: "Friend".into(),
            reason: 0,
        })
    );
    // A join or a leave, as long as the server's own struct.
    let change = |action: u32| {
        let mut body = vec![0; 452];
        body[..4].copy_from_slice(&action.to_le_bytes());
        put(&mut body, 4, "Tester");
        put(&mut body, MEMBER, "Friend");
        decode(UPDATE_OPCODE, &body).unwrap()
    };
    assert_eq!(
        change(JOINED),
        Some(GroupUpdate::Joined {
            member: "Friend".into()
        })
    );
    assert_eq!(
        change(LEFT),
        Some(GroupUpdate::Left {
            member: "Friend".into()
        })
    );
    assert_eq!(
        change(NEW_LEADER),
        Some(GroupUpdate::Leader {
            name: "Friend".into()
        })
    );
    assert_eq!(change(DISBANDED), Some(GroupUpdate::Disbanded));
    assert_eq!(change(OUT_QUIETLY), Some(GroupUpdate::Disbanded));
    // The first to join forms the group with the inviter: a join naming
    // the inviter twice, with their leadership ranks after the names.
    let mut formed = vec![0; 452];
    formed[..4].copy_from_slice(&FIRST_INVITE.to_le_bytes());
    put(&mut formed, 4, "Tester");
    put(&mut formed, MEMBER, "Tester");
    formed[132] = 1;
    assert_eq!(
        decode(UPDATE_OPCODE, &formed).unwrap(),
        Some(GroupUpdate::Formed {
            leader: "Tester".into()
        })
    );
    // A standalone effective leadership update does not replace the roster.
    assert_eq!(
        change(10),
        Some(GroupUpdate::TargetsTargetRank { rank: Some(0) })
    );
    // A full list: the leader and the other members.
    let mut list = vec![0; 836];
    list[..4].copy_from_slice(&UPDATED.to_le_bytes());
    put(&mut list, 4, "Tester");
    put(&mut list, MEMBER, "Leader");
    put(&mut list, MEMBER + NAME, "Friend");
    put(&mut list, LEADER, "Leader");
    assert_eq!(
        decode(UPDATE_OPCODE, &list).unwrap(),
        Some(GroupUpdate::Members {
            leader: "Leader".into(),
            members: vec!["Leader".into(), "Friend".into()],
        })
    );
    assert!(decode(UPDATE_OPCODE, &list[..300]).is_err());
    assert!(decode(INVITE_OPCODE, &invitation[..100]).is_err());
    assert_eq!(decode(0x1234, &invitation).unwrap(), None);
}
#[test]
fn native_titanium_preserves_invite_kind_and_explicit_refusal() {
    for (leading, opcode, kind, follow_opcode) in [
        (false, 0x1b48, InvitationKind::Initial, 0x7bc7),
        (true, 0x12d6, InvitationKind::Existing, 0x42c9),
    ] {
        let invite = titanium(
            &TitaniumRequest::Invite {
                player: "Invitee".into(),
                leading,
            },
            "Leader",
        )
        .unwrap();
        assert_eq!((invite.opcode, invite.body.len()), (opcode, 128));
        assert_eq!(
            decode(opcode, &invite.body).unwrap(),
            Some(GroupUpdate::Invited {
                inviter: "Leader".into(),
                player: "Invitee".into(),
                kind,
                id: None,
            })
        );
        let answer = titanium(
            &TitaniumRequest::Follow {
                inviter: "Leader".into(),
                kind,
            },
            "Invitee",
        )
        .unwrap();
        assert_eq!((answer.opcode, answer.body.len()), (follow_opcode, 128));
        assert_eq!(name(&answer.body, 0).unwrap(), "Leader");
        assert_eq!(name(&answer.body, 64).unwrap(), "Invitee");
    }
    for (request, reason) in [
        (
            TitaniumRequest::Decline {
                inviter: "Leader".into(),
            },
            3,
        ),
        (
            TitaniumRequest::Refuse {
                inviter: "Leader".into(),
                reason: InvitationRefusal::Waiting,
            },
            1,
        ),
        (
            TitaniumRequest::Refuse {
                inviter: "Leader".into(),
                reason: InvitationRefusal::Unavailable,
            },
            2,
        ),
    ] {
        let declined = titanium(&request, "Invitee").unwrap();
        assert_eq!(
            (declined.opcode, declined.body.len(), declined.body[128]),
            (0x1f27, 129, reason)
        );
        assert_eq!(name(&declined.body, 0).unwrap(), "Leader");
        assert_eq!(name(&declined.body, 64).unwrap(), "Invitee");
    }
    let left = titanium(&TitaniumRequest::Leave, "Invitee").unwrap();
    assert_eq!(left.opcode, 0x0e76);
    assert_eq!(name(&left.body, 0).unwrap(), "Invitee");
    assert_eq!(name(&left.body, 64).unwrap(), "Invitee");
    // The emulator compatibility path is deliberately unchanged.
    assert_eq!(follow("Leader", "Invitee").unwrap().opcode, 0x7bc7);
    assert_eq!(decline("Leader", "Invitee").unwrap().body[128], 0);
    assert_eq!(eqmac_follow("Leader", "Invitee").unwrap().opcode, 0x3d20);
}

#[test]
fn malformed_or_unknown_offers_cannot_acquire_consent() {
    assert_eq!(InvitationId::new(0), None);
    assert!(decode(0x1b48, &[0; 128]).is_err());
    let mut body = vec![b'x'; 128];
    assert!(decode(0x12d6, &body).is_err());
    body.fill(0);
    put(&mut body, 0, "Invitee");
    body[64] = 0xff;
    assert!(decode(0x12d6, &body).is_err());
    body[64] = b'\n';
    assert!(decode(0x12d6, &body).is_err());
    assert_eq!(decode(0xffff, &body).unwrap(), None);
    assert!(titanium(
        &TitaniumRequest::Decline {
            inviter: "bad\0name".into()
        },
        "Invitee"
    )
    .is_err());
    assert!(decode(0x1f27, &[0; 128]).is_err());
    let mut decline = vec![0; 129];
    put(&mut decline, 64, "Invitee");
    decline[128] = 251;
    assert_eq!(
        decode(0x1f27, &decline).unwrap(),
        Some(GroupUpdate::Declined {
            member: "Invitee".into(),
            reason: 251
        })
    );
}

#[test]
fn titanium_profile_restores_members_and_explicit_leader_independently() {
    let mut body = vec![0; 19592];
    put(&mut body, 12940, "Invitee");
    put(&mut body, 13280, "Invitee");
    assert_eq!(
        titanium_profile(&body).unwrap(),
        Some(GroupUpdate::Disbanded)
    );
    put(&mut body, 13344, "Leader");
    assert_eq!(
        titanium_profile(&body).unwrap(),
        Some(GroupUpdate::Members {
            leader: String::new(),
            members: vec!["Leader".into()],
        })
    );
    put(&mut body, 13664, "Leader");
    assert_eq!(
        titanium_profile(&body).unwrap(),
        Some(GroupUpdate::Members {
            leader: "Leader".into(),
            members: vec!["Leader".into()],
        })
    );
    assert!(titanium_profile(&body[..13727]).is_err());
}

#[test]
fn targets_target_rank_follows_only_group_bank_replacements() {
    use crate::{
        message::{self, Message},
        world::WorldEvent,
    };
    let rank = |messages: &[Message]| {
        messages
            .iter()
            .filter_map(|m| match m {
                Message::Event(WorldEvent::Group(GroupUpdate::TargetsTargetRank { rank })) => {
                    Some(*rank)
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    for action in [1u32, 7, 8, 9, 10] {
        let (length, slot) = if action == 7 { (772, 508) } else { (452, 188) };
        let mut body = vec![0; length];
        body[..4].copy_from_slice(&action.to_le_bytes());
        body[68..74].copy_from_slice(b"Friend");
        body[slot - 4..slot].copy_from_slice(&2u32.to_le_bytes());
        body[slot..slot + 4].copy_from_slice(&1u32.to_le_bytes());
        body[slot + 4..slot + 8].copy_from_slice(&3u32.to_le_bytes());
        let messages = message::titanium(UPDATE_OPCODE, &body);
        assert_eq!(rank(&messages), [Some(1)], "action {action}");
        assert!(matches!(
            messages.last(),
            Some(Message::Event(WorldEvent::Group(
                GroupUpdate::TargetsTargetRank { rank: Some(1) }
            )))
        ));
        assert_eq!(messages.len(), if action == 10 { 1 } else { 2 });
        for size in [
            4,
            length - 1,
            length + 1,
            if action == 7 { 768 } else { 216 },
            836,
        ] {
            let mut cut = body.clone();
            cut.resize(size, 0);
            assert_eq!(
                rank(&message::titanium(UPDATE_OPCODE, &cut)),
                [None],
                "action {action}, length {size}"
            );
        }
    }
    for action in [0u32, 3, 5, 6] {
        let mut body = vec![0; 452];
        body[..4].copy_from_slice(&action.to_le_bytes());
        body[188] = 1;
        assert!(rank(&message::titanium(UPDATE_OPCODE, &body)).is_empty());
    }
    for opcode in [0x7416, 0x07f1, 0x6a12] {
        assert!(rank(&message::titanium(opcode, &[0; 12])).is_empty());
    }
}

#[test]
fn targets_target_rank_standalone_update_is_titanium_only() {
    let mut body = [0; 452];
    body[..4].copy_from_slice(&10u32.to_le_bytes());
    body[188] = 1;
    assert_eq!(decode_eqmac(EQMAC_UPDATE_OPCODE, &body).unwrap(), None);
    assert_eq!(
        decode(UPDATE_OPCODE, &body).unwrap(),
        Some(GroupUpdate::TargetsTargetRank { rank: Some(1) })
    );
}
