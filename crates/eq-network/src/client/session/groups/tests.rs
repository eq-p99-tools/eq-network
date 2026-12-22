use super::super::{feature::testing, ClientEvent};
use super::*;
use eq_network_game::group;
use eq_network_game::stamp::Stamp;
use eq_network_game::{group::GroupAnswer, stamp::Admitted};
use std::time::Instant;

/// What a command sends.
fn sent(
    groups: &mut Groups,
    world: &mut World,
    command: &ClientCommand,
) -> Vec<eq_network_game::command::EncodedCommand> {
    testing::run(|out| groups.handle(command, world, out)).sent
}

/// The server's word on groups, as the session hears it.
fn hear(groups: &mut Groups, world: &mut World, update: GroupUpdate) {
    if world.player.is_none() {
        let mut player = testing::player(7);
        player.name = "Tester".into();
        world.player.admit(player);
    }
    *world.admitted = Some(std::time::Instant::now());
    let mut message = Message::Event(WorldEvent::Group(update));
    groups.explain(&mut message, world, Instant::now());
    testing::run(|out| groups.observe(&message, world, out))
        .result
        .unwrap();
}

/// The official string a refused command names, if it was refused.
fn refused(groups: &mut Groups, world: &mut World, command: &ClientCommand) -> Option<u32> {
    let outcome = testing::run(|out| groups.handle(command, world, out));
    assert_eq!(outcome.sent, []);
    outcome.events.iter().find_map(|event| match event {
        ClientEvent::World(WorldEvent::GroupAnswer(Admitted {
            event: GroupAnswer::Refused { string_id, .. },
            ..
        })) => *string_id,
        _ => None,
    })
}

#[test]
fn an_invitation_is_answered_once_and_disband_declines_one() {
    let mut groups = Groups::new(GroupRequests::Stock);
    let mut world = World::new(5);
    let follow = ClientCommand::Group(Stamp::now(5).on(GroupCommand::Follow {
        inviter: "Leader".into(),
        invitation_id: InvitationId::new(1),
    }));
    // Nothing waits yet, so following is refused.
    let refused = testing::run(|out| groups.handle(&follow, &mut world, out));
    assert_eq!(refused.sent, []);
    assert!(refused
        .events
        .iter()
        .any(|event| matches!(event, ClientEvent::World(WorldEvent::GroupAnswer(_)))));
    let invited = || GroupUpdate::Invited {
        inviter: "Leader".into(),
        player: "Tester".into(),
        kind: InvitationKind::Initial,
        id: None,
    };
    hear(&mut groups, &mut world, invited());
    // Following sends the answer and says so.
    let followed = testing::run(|out| groups.handle(&follow, &mut world, out));
    assert_eq!(followed.sent, [group::follow("Leader", "Tester").unwrap()]);
    assert!(followed.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::Group(GroupUpdate::Following { inviter }))
            if inviter == "Leader"
    )));
    // The answer was given once.
    assert_eq!(sent(&mut groups, &mut world, &follow), []);
    assert!(groups.group.is_none(), "submission is not membership");
    // A server reset resolves the unanswered outcome before another offer.
    hear(&mut groups, &mut world, GroupUpdate::Disbanded);
    // With an invitation waiting, /disband declines it.
    hear(&mut groups, &mut world, invited());
    let disband = ClientCommand::Group(Stamp::now(5).on(GroupCommand::Disband));
    assert_eq!(
        sent(&mut groups, &mut world, &disband),
        [group::decline("Leader", "Tester").unwrap()]
    );
    // Without one, it leaves or disbands as the server decides.
    assert_eq!(
        sent(&mut groups, &mut world, &disband),
        [group::disband("Tester").unwrap()]
    );
}

#[test]
fn an_invitation_names_a_player_and_being_in_a_group_answers_any() {
    let mut groups = Groups::new(GroupRequests::Stock);
    let mut world = World::new(5);
    let invite = |name: &str| {
        ClientCommand::Group(Stamp::now(5).on(GroupCommand::Invite { name: name.into() }))
    };
    let invited = testing::run(|out| groups.handle(&invite(" Friend "), &mut world, out));
    assert_eq!(invited.sent, [group::invite("Friend", "Tester").unwrap()]);
    assert!(invited.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::Group(GroupUpdate::Inviting { player }))
            if player == "Friend"
    )));
    assert_eq!(
        refused(&mut groups, &mut world, &invite("  ")),
        Some(NO_ONE_NAMED)
    );
    // The player naming themself, as targeting themself does (12270).
    assert_eq!(
        refused(&mut groups, &mut world, &invite("tester")),
        Some(YOURSELF)
    );
    hear(
        &mut groups,
        &mut world,
        GroupUpdate::Invited {
            inviter: "Leader".into(),
            player: "Tester".into(),
            kind: InvitationKind::Initial,
            id: None,
        },
    );
    hear(
        &mut groups,
        &mut world,
        GroupUpdate::Members {
            leader: "Other".into(),
            members: vec!["Other".into()],
        },
    );
    let decline = ClientCommand::Group(Stamp::now(5).on(GroupCommand::Decline {
        inviter: "Leader".into(),
        invitation_id: InvitationId::new(1),
    }));
    assert_eq!(sent(&mut groups, &mut world, &decline), []);
}

#[test]
fn only_the_leader_of_a_group_with_room_invites() {
    let mut groups = Groups::new(GroupRequests::Stock);
    let mut world = World::new(5);
    let invite = ClientCommand::Group(Stamp::now(5).on(GroupCommand::Invite {
        name: "Friend".into(),
    }));
    // A member who is not the leader may not invite.
    hear(
        &mut groups,
        &mut world,
        GroupUpdate::Members {
            leader: "Other".into(),
            members: vec!["Other".into()],
        },
    );
    assert_eq!(
        refused(&mut groups, &mut world, &invite),
        Some(NOT_THE_LEADER)
    );
    // The leader check comes before no one named, as the program's does.
    let unnamed = ClientCommand::Group(Stamp::now(5).on(GroupCommand::Invite {
        name: String::new(),
    }));
    assert_eq!(
        refused(&mut groups, &mut world, &unnamed),
        Some(NOT_THE_LEADER)
    );
    // A list naming no leader leaves it unknown, so the server decides.
    hear(
        &mut groups,
        &mut world,
        GroupUpdate::Members {
            leader: String::new(),
            members: vec!["Other".into()],
        },
    );
    assert_eq!(sent(&mut groups, &mut world, &invite).len(), 1);
    // Made the leader, they may.
    hear(
        &mut groups,
        &mut world,
        GroupUpdate::Leader {
            name: "Tester".into(),
        },
    );
    assert_eq!(sent(&mut groups, &mut world, &invite).len(), 1);
    // Out of the group, anyone may form one.
    hear(
        &mut groups,
        &mut world,
        GroupUpdate::Left {
            member: "Tester".into(),
        },
    );
    assert_eq!(sent(&mut groups, &mut world, &invite).len(), 1);
    // A group the player formed holds five others at most.
    hear(
        &mut groups,
        &mut world,
        GroupUpdate::Formed {
            leader: "Tester".into(),
        },
    );
    for member in ["One", "Two", "Three", "Four", "Five"] {
        hear(
            &mut groups,
            &mut world,
            GroupUpdate::Joined {
                member: member.into(),
            },
        );
    }
    assert_eq!(refused(&mut groups, &mut world, &invite), Some(FULL));
    hear(
        &mut groups,
        &mut world,
        GroupUpdate::Left {
            member: "Two".into(),
        },
    );
    assert_eq!(sent(&mut groups, &mut world, &invite).len(), 1);
    // Disbanded, the player is in no group.
    hear(&mut groups, &mut world, GroupUpdate::Disbanded);
    assert!(groups.group.is_none());
}

#[test]
fn a_group_listed_before_the_admission_is_told_after_it() {
    let mut groups = Groups::new(GroupRequests::Stock);
    let mut world = World::new(5);
    let listed = GroupUpdate::Members {
        leader: String::new(),
        members: ["One", "Two", "Three", "Four", "Five"]
            .map(String::from)
            .to_vec(),
    };
    groups
        .admit(
            &Message::Event(WorldEvent::Group(listed.clone())),
            &mut world,
            Instant::now(),
        )
        .unwrap();
    let outcome = testing::run(|out| groups.admitted(&mut world, out));
    outcome.result.unwrap();
    assert!(matches!(
        &outcome.events[..],
        [ClientEvent::World(WorldEvent::Group(told))] if *told == listed
    ));
    // The session keeps it too: the group is full.
    let invite = ClientCommand::Group(Stamp::now(5).on(GroupCommand::Invite {
        name: "Friend".into(),
    }));
    assert_eq!(refused(&mut groups, &mut world, &invite), Some(FULL));
    // Told once.
    let outcome = testing::run(|out| groups.admitted(&mut world, out));
    assert!(outcome.events.is_empty());
}
fn native_offer(
    groups: &mut Groups,
    world: &mut World,
    opcode: u16,
    inviter: &str,
) -> testing::Outcome<Result<()>> {
    if world.player.is_none() {
        let mut player = testing::player(7);
        player.name = "Tester".into();
        world.player.admit(player);
    }
    *world.admitted = Some(std::time::Instant::now());
    let packet = group::invite("Tester", inviter).unwrap();
    let update = group::decode(opcode, &packet.body).unwrap().unwrap();
    let mut message = Message::Event(WorldEvent::Group(update));
    groups.explain(&mut message, world, Instant::now());
    testing::run(|out| groups.observe(&message, world, out))
}

fn consent(groups: &Groups, accept: bool) -> ClientCommand {
    let offer = groups.invitation.as_ref().unwrap();
    if accept {
        ClientCommand::Group(Stamp::now(5).on(GroupCommand::Follow {
            inviter: offer.inviter.clone(),
            invitation_id: Some(offer.id),
        }))
    } else {
        ClientCommand::Group(Stamp::now(5).on(GroupCommand::Decline {
            inviter: offer.inviter.clone(),
            invitation_id: Some(offer.id),
        }))
    }
}

#[test]
fn native_second_offers_preserve_consent_and_same_inviter_replacement_gets_a_new_id() {
    let mut groups = Groups::new(GroupRequests::Native);
    let mut world = World::new(5);
    let first = native_offer(&mut groups, &mut world, 0x1b48, "Leader");
    first.result.unwrap();
    assert!(
        first.sent.is_empty(),
        "an ordinary offer is not auto-accepted"
    );
    let old_accept = consent(&groups, true);
    let old_decline = consent(&groups, false);
    let first_id = groups.invitation.as_ref().unwrap().id;
    for inviter in ["Leader", "Other"] {
        let duplicate = native_offer(&mut groups, &mut world, 0x12d6, inviter);
        duplicate.result.unwrap();
        assert_eq!(duplicate.sent.len(), 1);
        assert_eq!(
            (duplicate.sent[0].opcode, duplicate.sent[0].body[128]),
            (0x1f27, 1)
        );
        let kept = groups.invitation.as_ref().unwrap();
        assert_eq!(
            (kept.inviter.as_str(), kept.id, kept.kind),
            ("Leader", first_id, InvitationKind::Initial)
        );
    }
    assert_eq!(sent(&mut groups, &mut world, &old_decline)[0].body[128], 3);
    native_offer(&mut groups, &mut world, 0x12d6, "Leader")
        .result
        .unwrap();
    assert!(groups.invitation.as_ref().unwrap().id.get() > first_id.get());
    for stale in [&old_accept, &old_decline] {
        let refused = testing::run(|out| groups.handle(stale, &mut world, out));
        refused.result.unwrap();
        assert_eq!(refused.sent, []);
        assert!(refused
            .events
            .iter()
            .any(|event| matches!(event, ClientEvent::World(WorldEvent::GroupAnswer(_)))));
    }
    let accept = consent(&groups, true);
    let answered = sent(&mut groups, &mut world, &accept);
    assert_eq!(answered.len(), 1);
    assert_eq!(answered[0].opcode, 0x42c9);
    assert!(groups.invitation.is_none());
    assert!(groups.group.is_none(), "submission is not membership");
    assert!(groups.joining);
    assert_eq!(sent(&mut groups, &mut world, &accept), []);
    let while_joining = native_offer(&mut groups, &mut world, 0x1b48, "Other");
    while_joining.result.unwrap();
    assert_eq!(while_joining.sent[0].body[128], 2);
    assert!(groups.group.is_none());
    hear(
        &mut groups,
        &mut world,
        GroupUpdate::Members {
            leader: "Leader".into(),
            members: vec!["Leader".into(), "Tester".into(), "leader".into()],
        },
    );
    assert!(!groups.joining);
    assert_eq!(groups.group.as_ref().unwrap().members, ["Leader"]);
    let grouped = native_offer(&mut groups, &mut world, 0x1b48, "Other");
    grouped.result.unwrap();
    assert_eq!(grouped.sent[0].body[128], 2);
    assert!(groups.invitation.is_none());
}

#[test]
fn native_invites_follow_reported_leadership_and_leave_waits_for_server_news() {
    let mut groups = Groups::new(GroupRequests::Native);
    let mut world = World::new(5);
    let invite = ClientCommand::Group(Stamp::now(5).on(GroupCommand::Invite {
        name: "Friend".into(),
    }));
    assert!(
        sent(&mut groups, &mut world, &invite).is_empty(),
        "absence is not known solo membership"
    );
    hear(&mut groups, &mut world, GroupUpdate::Disbanded);
    assert_eq!(sent(&mut groups, &mut world, &invite)[0].opcode, 0x1b48);
    hear(
        &mut groups,
        &mut world,
        GroupUpdate::Members {
            leader: "Other".into(),
            members: vec!["Other".into()],
        },
    );
    assert_eq!(
        refused(&mut groups, &mut world, &invite),
        Some(NOT_THE_LEADER)
    );
    hear(
        &mut groups,
        &mut world,
        GroupUpdate::Members {
            leader: String::new(),
            members: vec!["Other".into()],
        },
    );
    assert!(
        sent(&mut groups, &mut world, &invite).is_empty(),
        "unknown leader does not select the forming-group opcode"
    );
    hear(
        &mut groups,
        &mut world,
        GroupUpdate::Leader {
            name: "Tester".into(),
        },
    );
    assert_eq!(sent(&mut groups, &mut world, &invite)[0].opcode, 0x12d6);
    for member in ["Two", "Three", "Four", "Five"] {
        hear(
            &mut groups,
            &mut world,
            GroupUpdate::Joined {
                member: member.into(),
            },
        );
    }
    assert_eq!(refused(&mut groups, &mut world, &invite), Some(FULL));
    let leave = ClientCommand::Group(Stamp::now(5).on(GroupCommand::Disband));
    assert_eq!(sent(&mut groups, &mut world, &leave)[0].opcode, 0x0e76);
    assert!(
        groups.group.is_some(),
        "submission does not remove membership"
    );
    hear(
        &mut groups,
        &mut world,
        GroupUpdate::Left {
            member: "Tester".into(),
        },
    );
    assert!(groups.group.is_none());
    assert_eq!(sent(&mut groups, &mut world, &invite)[0].opcode, 0x1b48);
}

struct FailingSink;
impl super::super::feature::Sink for FailingSink {
    fn send(&mut self, _: &eq_network_game::command::EncodedCommand) -> Result<()> {
        anyhow::bail!("synthetic submission failure")
    }
    fn send_unreliable(&mut self, _: &eq_network_game::command::EncodedCommand) -> Result<()> {
        anyhow::bail!("unexpected unreliable group send")
    }
    fn last_received_seconds(&self) -> u64 {
        0
    }
}

#[test]
fn failed_answers_retain_consent_without_claiming_membership_or_retrying() {
    for accept in [false, true] {
        let mut groups = Groups::new(GroupRequests::Native);
        let mut world = World::new(5);
        native_offer(&mut groups, &mut world, 0x12d6, "Leader")
            .result
            .unwrap();
        let command = consent(&groups, accept);
        let before = groups.invitation.as_ref().unwrap().id;
        let failed = testing::run(|out| {
            let mut failure = FailingSink;
            let mut failing_out = Out {
                now: out.now,
                sink: &mut failure,
                log: &mut *out.log,
                wire: out.wire,
                sender: out.sender,
            };
            groups.handle(&command, &mut world, &mut failing_out)
        });
        assert!(failed.result.is_err());
        assert!(failed.events.is_empty());
        assert_eq!(groups.invitation.as_ref().unwrap().id, before);
        assert!(!groups.joining);
        assert!(groups.group.is_none());
        let idle = testing::run(|out| groups.tick(std::time::Instant::now(), &mut world, out));
        idle.result.unwrap();
        assert!(idle.sent.is_empty(), "no automatic retry");
        groups.connection_ended(&mut world);
        assert!(groups.invitation.is_none());
        assert_eq!(sent(&mut groups, &mut world, &command), []);
    }
}

#[test]
fn malformed_unaddressed_preadmission_and_exhausted_offers_send_nothing() {
    let mut groups = Groups::new(GroupRequests::Native);
    let mut world = World::new(5);
    let packet = group::invite("Tester", "Leader").unwrap();
    let mut message = Message::Event(WorldEvent::Group(
        group::decode(packet.opcode, &packet.body).unwrap().unwrap(),
    ));
    groups.explain(&mut message, &world, Instant::now());
    assert!(matches!(message, Message::Dropped(_)));
    let mut own = testing::player(7);
    own.name = "SomeoneElse".into();
    world.player.admit(own);
    let mut message = Message::Event(WorldEvent::Group(
        group::decode(packet.opcode, &packet.body).unwrap().unwrap(),
    ));
    groups.explain(&mut message, &world, Instant::now());
    assert!(matches!(message, Message::Dropped(_)));
    let result = testing::run(|out| groups.observe(&message, &mut world, out));
    result.result.unwrap();
    assert_eq!(result.sent, []);
    let mut own = testing::player(7);
    own.name = "Tester".into();
    world.player.admit(own);
    groups.next_generation = u64::MAX;
    let exhausted = native_offer(&mut groups, &mut world, 0x1b48, "Leader");
    exhausted.result.unwrap();
    assert_eq!(exhausted.sent, []);
    assert!(groups.invitation.is_none());
    let malformed = Message::Unreadable {
        part: eq_network_game::message::Part::World,
        error: "synthetic malformed invite".into(),
    };
    let outcome = testing::run(|out| groups.observe(&malformed, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(outcome.sent, []);
}
#[test]
fn native_profile_and_later_leader_news_are_staged_in_order() {
    let mut groups = Groups::new(GroupRequests::Native);
    let mut world = World::new(5);
    let mut profile = vec![0; 19592];
    profile[12940..12946].copy_from_slice(b"Tester");
    profile[13280..13286].copy_from_slice(b"Tester");
    profile[13344..13349].copy_from_slice(b"Other");
    let listed = group::titanium_profile(&profile).unwrap().unwrap();
    groups
        .admit(
            &Message::Event(WorldEvent::Group(listed)),
            &mut world,
            Instant::now(),
        )
        .unwrap();
    groups
        .admit(
            &Message::Event(WorldEvent::Group(GroupUpdate::Leader {
                name: "Tester".into(),
            })),
            &mut world,
            Instant::now(),
        )
        .unwrap();
    assert!(!groups.membership_known);
    let restored = testing::run(|out| groups.admitted(&mut world, out));
    restored.result.unwrap();
    assert_eq!(restored.sent, []);
    assert_eq!(
        groups.group.as_ref().unwrap().leader.as_deref(),
        Some("Tester")
    );
    let invite = ClientCommand::Group(Stamp::now(5).on(GroupCommand::Invite {
        name: "Friend".into(),
    }));
    assert_eq!(sent(&mut groups, &mut world, &invite)[0].opcode, 0x12d6);
    groups.connection_ended(&mut world);
    assert!(!groups.membership_known);
    assert!(groups.group.is_none());
    assert_eq!(sent(&mut groups, &mut world, &invite), []);
}
#[test]
fn formation_retains_earlier_members_and_uses_the_reported_leader() {
    let mut groups = Groups::new(GroupRequests::Native);
    let mut world = World::new(5);
    hear(
        &mut groups,
        &mut world,
        GroupUpdate::Joined {
            member: "Friend".into(),
        },
    );
    hear(
        &mut groups,
        &mut world,
        GroupUpdate::Formed {
            leader: "Other".into(),
        },
    );
    assert_eq!(groups.group.as_ref().unwrap().members, ["Friend"]);
    assert_eq!(
        groups.group.as_ref().unwrap().leader.as_deref(),
        Some("Other")
    );
    let invite = ClientCommand::Group(Stamp::now(5).on(GroupCommand::Invite {
        name: "Another".into(),
    }));
    assert_eq!(
        refused(&mut groups, &mut world, &invite),
        Some(NOT_THE_LEADER)
    );
}
