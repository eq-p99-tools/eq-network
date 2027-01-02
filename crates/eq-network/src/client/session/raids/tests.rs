use super::super::{feature::testing, ClientEvent};
use super::*;
use eq_network_game::{raid, stamp::Stamp};

/// A raid command made now in the tests' admission.
fn raid_command(command: RaidCommand) -> ClientCommand {
    ClientCommand::Raid(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(command),
    )
}

/// What a command sends.
fn sent(
    raids: &mut Raids,
    world: &mut World,
    command: &ClientCommand,
) -> Vec<eq_network_game::command::EncodedCommand> {
    testing::run(|out| raids.handle(command, world, out)).sent
}

/// The official string a refused command names, if any, and what it
/// names.
fn refused_naming(
    raids: &mut Raids,
    world: &mut World,
    command: &ClientCommand,
) -> (Option<u32>, Vec<String>) {
    let outcome = testing::run(|out| raids.handle(command, world, out));
    assert_eq!(outcome.sent, []);
    outcome
        .events
        .iter()
        .find_map(|event| match event {
            ClientEvent::World(WorldEvent::RaidRefused(refused)) => {
                Some((refused.event.string_id, refused.event.arguments.clone()))
            }
            _ => None,
        })
        .expect("a refusal")
}

/// The official string a refused command names, if any.
fn refused(raids: &mut Raids, world: &mut World, command: &ClientCommand) -> Option<u32> {
    refused_naming(raids, world, command).0
}

/// The server's word on raids, as the session hears it, explained first
/// as every message is; what the host hears of it.
fn hear(raids: &mut Raids, world: &mut World, update: RaidUpdate) -> Vec<RaidUpdate> {
    // This helper models ordinary post-admission delivery; admission has its own cases.
    if !world.ready() {
        *world.admitted = Some(Instant::now());
    }
    let mut message = Message::Event(WorldEvent::Raid(update));
    raids.explain(&mut message, world, Instant::now());
    let outcome = testing::run(|out| raids.observe(&message, world, out));
    outcome.result.unwrap();
    let mut heard: Vec<RaidUpdate> = outcome
        .events
        .into_iter()
        .filter_map(|event| match event {
            ClientEvent::World(WorldEvent::Raid(update)) => Some(update),
            _ => None,
        })
        .collect();
    if let Message::Event(WorldEvent::Raid(update)) = message {
        heard.push(update);
    }
    heard
}

fn member(name: &str, group: Option<u8>) -> RaidMember {
    RaidMember {
        name: name.into(),
        group,
        class: 2,
        level: 30,
        group_leader: false,
    }
}

fn added(name: &str) -> RaidUpdate {
    RaidUpdate::Added(member(name, None))
}

fn removed(name: &str) -> RaidUpdate {
    RaidUpdate::Removed {
        member: name.into(),
    }
}

/// A raid of the player, who leads it, and two others.
fn led_raid(raids: &mut Raids, world: &mut World) {
    for update in [
        RaidUpdate::Created {
            leader: "Tester".into(),
        },
        added("Tester"),
        added("Friend"),
        added("Other"),
    ] {
        hear(raids, world, update);
    }
}

#[test]
fn an_invitation_is_answered_once_by_accepting_or_declining() {
    let mut raids = Raids::default();
    let mut world = World::new(5);
    let accept = raid_command(RaidCommand::Accept);
    assert_eq!(sent(&mut raids, &mut world, &accept), []);
    let invited = || RaidUpdate::Invited {
        inviter: "Leader".into(),
    };
    hear(&mut raids, &mut world, invited());
    let accept = raid_command(RaidCommand::Accept);
    assert_eq!(
        sent(&mut raids, &mut world, &accept),
        [raid::accept("Leader", "Tester").unwrap()]
    );
    // Declining tells the server nothing, but answers the invitation.
    hear(&mut raids, &mut world, invited());
    let decline = raid_command(RaidCommand::Decline);
    let declined = testing::run(|out| raids.handle(&decline, &mut world, out));
    assert_eq!(declined.sent, []);
    assert!(declined.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::Raid(RaidUpdate::Declining { .. }))
    )));
    assert_eq!(sent(&mut raids, &mut world, &accept), []);
}

#[test]
fn raid_invitation_first_prompt_survives_overlap_and_duplicate() {
    let mut raids = Raids::default();
    let mut world = World::new(5);
    let first = RaidUpdate::Invited {
        inviter: "First".into(),
    };
    assert_eq!(
        hear(&mut raids, &mut world, first.clone()).as_slice(),
        std::slice::from_ref(&first)
    );
    assert_eq!(hear(&mut raids, &mut world, first), []);
    assert_eq!(
        hear(
            &mut raids,
            &mut world,
            RaidUpdate::Invited {
                inviter: "Second".into()
            }
        ),
        []
    );
    let accept = raid_command(RaidCommand::Accept);
    assert_eq!(
        sent(&mut raids, &mut world, &accept),
        [raid::accept("First", "Tester").unwrap()]
    );
    assert_eq!(sent(&mut raids, &mut world, &accept), []);
}

#[test]
fn raid_invitation_active_raid_never_reaches_host() {
    for leader in ["Tester", "Leader"] {
        let mut raids = Raids::default();
        let mut world = World::new(5);
        hear(
            &mut raids,
            &mut world,
            RaidUpdate::Created {
                leader: leader.into(),
            },
        );
        assert_eq!(
            hear(
                &mut raids,
                &mut world,
                RaidUpdate::Invited {
                    inviter: "Other".into()
                }
            ),
            []
        );
        assert_eq!(
            sent(&mut raids, &mut world, &raid_command(RaidCommand::Accept)),
            []
        );
    }
}

#[test]
fn raid_invitation_queued_answer_cannot_answer_a_later_prompt() {
    for command in [RaidCommand::Accept, RaidCommand::Decline] {
        let mut raids = Raids::default();
        let mut world = World::new(5);
        let old = raid_command(command.clone());
        hear(
            &mut raids,
            &mut world,
            RaidUpdate::Invited {
                inviter: "Leader".into(),
            },
        );
        let refused = testing::run(|out| raids.handle(&old, &mut world, out));
        assert_eq!(refused.sent, []);
        assert!(refused
            .events
            .iter()
            .any(|event| matches!(event, ClientEvent::World(WorldEvent::RaidRefused(_)))));
        let current = raid_command(command);
        let answered = testing::run(|out| raids.handle(&current, &mut world, out));
        assert!(answered.events.iter().any(|event| matches!(event,
            ClientEvent::World(WorldEvent::Raid(RaidUpdate::Accepting { inviter } | RaidUpdate::Declining { inviter })) if inviter == "Leader")));
    }
}

#[test]
fn raid_invitation_reset_expires_pending_before_a_new_same_name_prompt() {
    let mut raids = Raids::default();
    let mut world = World::new(5);
    let invite = || RaidUpdate::Invited {
        inviter: "Leader".into(),
    };
    hear(&mut raids, &mut world, invite());
    let old = raid_command(RaidCommand::Accept);
    assert_eq!(hear(&mut raids, &mut world, RaidUpdate::Disbanded), []);
    assert_eq!(sent(&mut raids, &mut world, &old), []);
    let heard = hear(&mut raids, &mut world, invite());
    assert_eq!(heard, [RaidUpdate::Disbanded, invite()]);
    assert_eq!(sent(&mut raids, &mut world, &old), []);
    assert_eq!(
        sent(&mut raids, &mut world, &raid_command(RaidCommand::Accept)),
        [raid::accept("Leader", "Tester").unwrap()]
    );
}

#[test]
fn raid_invitation_real_leave_releases_before_fresh_prompt_but_move_keeps_raid_busy() {
    let mut raids = Raids::default();
    let mut world = World::new(5);
    led_raid(&mut raids, &mut world);
    hear(&mut raids, &mut world, RaidUpdate::Disbanded);
    let invitation = RaidUpdate::Invited {
        inviter: "Fresh".into(),
    };
    assert_eq!(
        hear(&mut raids, &mut world, invitation.clone()),
        [RaidUpdate::Disbanded, invitation]
    );
    assert_eq!(
        sent(&mut raids, &mut world, &raid_command(RaidCommand::Accept)),
        [raid::accept("Fresh", "Tester").unwrap()]
    );

    led_raid(&mut raids, &mut world);
    hear(&mut raids, &mut world, RaidUpdate::Disbanded);
    hear(&mut raids, &mut world, removed("Tester"));
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::Created {
            leader: "Tester".into(),
        },
    );
    assert_eq!(
        hear(
            &mut raids,
            &mut world,
            RaidUpdate::Invited {
                inviter: "Other".into()
            }
        ),
        []
    );
}

#[test]
fn raid_invitation_own_removal_expires_but_other_removal_keeps_pending() {
    for name in ["Tester", "Other"] {
        let mut raids = Raids::default();
        let mut world = World::new(5);
        hear(
            &mut raids,
            &mut world,
            RaidUpdate::Invited {
                inviter: "Leader".into(),
            },
        );
        hear(&mut raids, &mut world, removed(name));
        let expected = if name == "Tester" {
            vec![]
        } else {
            vec![raid::accept("Leader", "Tester").unwrap()]
        };
        assert_eq!(
            sent(&mut raids, &mut world, &raid_command(RaidCommand::Accept)),
            expected
        );
    }
}

#[test]
fn raid_invitation_quiet_reset_and_roster_creation_clear_pending() {
    for reset in [
        RaidUpdate::Disbanded,
        RaidUpdate::Created {
            leader: "Tester".into(),
        },
    ] {
        let mut raids = Raids::default();
        let mut world = World::new(5);
        hear(
            &mut raids,
            &mut world,
            RaidUpdate::Invited {
                inviter: "Leader".into(),
            },
        );
        hear(&mut raids, &mut world, reset);
        let now = Instant::now();
        testing::run(|out| raids.tick(now, &mut world, out))
            .result
            .unwrap();
        testing::run(|out| raids.tick(now + HOLD, &mut world, out))
            .result
            .unwrap();
        assert_eq!(
            sent(&mut raids, &mut world, &raid_command(RaidCommand::Accept)),
            []
        );
    }
}

#[test]
fn raid_invitation_failed_submission_is_not_confirmation_or_retry() {
    struct Broken;
    impl crate::client::session::feature::Sink for Broken {
        fn send(&mut self, _: &eq_network_game::command::EncodedCommand) -> Result<()> {
            anyhow::bail!("synthetic raid queue failure")
        }
        fn send_unreliable(&mut self, _: &eq_network_game::command::EncodedCommand) -> Result<()> {
            anyhow::bail!("synthetic raid queue failure")
        }
        fn last_received_seconds(&self) -> u64 {
            0
        }
    }
    let mut raids = Raids::default();
    let mut world = World::new(5);
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::Invited {
            inviter: "Leader".into(),
        },
    );
    let accept = raid_command(RaidCommand::Accept);
    let outcome = testing::run(|out| {
        let mut broken = Broken;
        let mut failing = Out {
            sink: &mut broken,
            log: &mut *out.log,
            wire: out.wire,
            sender: out.sender,
            now: out.now,
        };
        raids.handle(&accept, &mut world, &mut failing)
    });
    assert!(outcome.result.is_err());
    assert_eq!(outcome.sent, []);
    assert!(!outcome.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::Raid(RaidUpdate::Accepting { .. }))
    )));
    assert_eq!(sent(&mut raids, &mut world, &accept), []);
}

#[test]
fn raid_invitation_invalid_busy_name_cannot_end_or_replace_prompt() {
    let mut raids = Raids::default();
    let mut world = World::new(5);
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::Invited {
            inviter: "First".into(),
        },
    );
    for inviter in [String::new(), "x".repeat(64), String::from("bad\0name")] {
        assert_eq!(
            hear(&mut raids, &mut world, RaidUpdate::Invited { inviter }),
            []
        );
    }
    assert_eq!(
        sent(&mut raids, &mut world, &raid_command(RaidCommand::Accept)),
        [raid::accept("First", "Tester").unwrap()]
    );
}

#[test]
fn invitations_are_refused_as_the_official_client_refuses_them() {
    let mut raids = Raids::default();
    let mut world = World::new(5);
    let invite = |name: &str| raid_command(RaidCommand::Invite { name: name.into() });
    assert_eq!(
        sent(&mut raids, &mut world, &invite(" Friend ")),
        [raid::invite("Friend", "Tester").unwrap()]
    );
    assert_eq!(
        refused(&mut raids, &mut world, &invite("")),
        Some(NO_ONE_NAMED)
    );
    assert_eq!(
        refused(&mut raids, &mut world, &invite("tester")),
        Some(ONESELF)
    );
    // In a raid someone else leads, the player may not invite.
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::Created {
            leader: "Leader".into(),
        },
    );
    hear(&mut raids, &mut world, added("Leader"));
    hear(&mut raids, &mut world, added("Tester"));
    assert_eq!(
        refused(&mut raids, &mut world, &invite("Friend")),
        Some(NOT_THE_LEADER)
    );
    assert_eq!(
        refused(&mut raids, &mut world, &invite("Leader")),
        Some(ALREADY_IN)
    );
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::Leader {
            name: "Tester".into(),
        },
    );
    assert_eq!(sent(&mut raids, &mut world, &invite("Friend")).len(), 1);
    // Nor while the raid is locked.
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::Locked {
            locked: true,
            by: "Tester".into(),
        },
    );
    assert_eq!(refused(&mut raids, &mut world, &invite("Friend")), None);
    // Leaving sends the player's own name twice; out of a raid, it is
    // refused.
    let leave = raid_command(RaidCommand::Leave);
    assert_eq!(
        sent(&mut raids, &mut world, &leave),
        [raid::remove("Tester", "Tester").unwrap()]
    );
    hear(&mut raids, &mut world, removed("Tester"));
    hear(&mut raids, &mut world, RaidUpdate::Disbanded);
    assert_eq!(sent(&mut raids, &mut world, &leave), []);
}

#[test]
fn the_leader_locks_moves_hands_on_the_lead_and_removes() {
    let mut raids = Raids::default();
    let mut world = World::new(5);
    led_raid(&mut raids, &mut world);
    let lock = |locked| raid_command(RaidCommand::Lock { locked });
    let shift = |name: &str, group| {
        raid_command(RaidCommand::Move {
            name: name.into(),
            group,
        })
    };
    // A move waits for the lock.
    assert_eq!(
        refused(&mut raids, &mut world, &shift("friend", Some(0))),
        None
    );
    let locking = testing::run(|out| raids.handle(&lock(true), &mut world, out));
    assert_eq!(locking.sent, [raid::lock("Tester", true).unwrap()]);
    assert!(locking.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::Raid(RaidUpdate::Locking { locked: true }))
    )));
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::Locked {
            locked: true,
            by: "Tester".into(),
        },
    );
    // The server finds the member by the name it gave them.
    assert_eq!(
        sent(&mut raids, &mut world, &shift("friend", Some(0))),
        [raid::move_member("Tester", "Friend", Some(0)).unwrap()]
    );
    assert_eq!(
        refused_naming(&mut raids, &mut world, &shift("Stranger", Some(0))),
        (Some(NOT_IN_RAID), vec!["Stranger".to_owned()])
    );
    // With no member chosen, a move names no one.
    assert_eq!(refused(&mut raids, &mut world, &shift("", Some(0))), None);
    // Into the group they are in, or a full one, is refused.
    assert_eq!(
        refused(&mut raids, &mut world, &shift("Friend", None)),
        None
    );
    for name in ["A", "B", "C", "D", "E", "F"] {
        hear(
            &mut raids,
            &mut world,
            RaidUpdate::Added(member(name, Some(4))),
        );
    }
    assert_eq!(
        refused(&mut raids, &mut world, &shift("Friend", Some(4))),
        None
    );
    let lead = |name: &str| raid_command(RaidCommand::MakeLeader { name: name.into() });
    assert_eq!(
        sent(&mut raids, &mut world, &lead("Other")),
        [raid::make_leader("Tester", "Other").unwrap()]
    );
    assert_eq!(refused(&mut raids, &mut world, &lead("Tester")), None);
    let remove = |name: &str| raid_command(RaidCommand::Remove { name: name.into() });
    assert_eq!(
        sent(&mut raids, &mut world, &remove("Other")),
        [raid::remove("Tester", "Other").unwrap()]
    );
    // Removing oneself leaves.
    assert_eq!(
        sent(&mut raids, &mut world, &remove("tester")),
        [raid::remove("Tester", "Tester").unwrap()]
    );
    // Once another leads, the leader's commands are refused.
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::Leader {
            name: "Other".into(),
        },
    );
    for command in [
        lock(false),
        shift("Friend", Some(1)),
        lead("Friend"),
        remove("Friend"),
    ] {
        assert_eq!(
            refused(&mut raids, &mut world, &command),
            None,
            "{command:?}"
        );
    }
}

#[test]
fn a_member_taken_out_and_added_back_moved() {
    let mut raids = Raids::default();
    let mut world = World::new(5);
    led_raid(&mut raids, &mut world);
    // The server takes the member out, adds them back in their new
    // group, and names the leader again.
    assert_eq!(hear(&mut raids, &mut world, removed("Friend")), []);
    let moved = member("Friend", Some(2));
    assert_eq!(
        hear(&mut raids, &mut world, RaidUpdate::Added(moved.clone())),
        [RaidUpdate::Moved(moved)]
    );
    // The player moved is listed again: nothing was removed.
    assert_eq!(hear(&mut raids, &mut world, removed("Tester")), []);
    let relisted = RaidUpdate::Created {
        leader: "Tester".into(),
    };
    assert_eq!(hear(&mut raids, &mut world, relisted.clone()), [relisted]);
    // A removal followed by any other update is told before it.
    hear(&mut raids, &mut world, added("Friend"));
    assert_eq!(hear(&mut raids, &mut world, removed("Friend")), []);
    let leader = RaidUpdate::Leader {
        name: "Tester".into(),
    };
    assert_eq!(
        hear(&mut raids, &mut world, leader.clone()),
        [removed("Friend"), leader]
    );
    // So does any other message.
    assert_eq!(hear(&mut raids, &mut world, removed("Other")), []);
    let mut other = Message::LoggedOut;
    raids.explain(&mut other, &world, Instant::now());
    let told = testing::run(|out| raids.observe(&other, &mut world, out)).events;
    assert!(matches!(
        told.as_slice(),
        [ClientEvent::World(WorldEvent::Raid(RaidUpdate::Removed { member }))] if member == "Other"
    ));
    hear(&mut raids, &mut world, added("Other"));
    // And on its own, once a moment has passed.
    assert_eq!(hear(&mut raids, &mut world, removed("Other")), []);
    let start = Instant::now();
    let tell = |raids: &mut Raids, world: &mut World, now| {
        testing::run(|out| raids.tick(now, world, out)).events
    };
    assert!(matches!(tell(&mut raids, &mut world, start).as_slice(), []));
    assert!(matches!(
        tell(&mut raids, &mut world, start + HOLD / 2).as_slice(),
        []
    ));
    assert!(matches!(
        tell(&mut raids, &mut world, start + HOLD).as_slice(),
        [ClientEvent::World(WorldEvent::Raid(RaidUpdate::Removed { member }))] if member == "Other"
    ));
    assert!(raids
        .raid
        .as_ref()
        .is_some_and(|raid| raid.member("Other").is_none()));
}

#[test]
fn a_list_counts_its_members_as_listed_until_it_pauses() {
    let mut raids = Raids::default();
    let mut world = World::new(5);
    let created = || RaidUpdate::Created {
        leader: "Leader".into(),
    };
    let leader = || RaidUpdate::Leader {
        name: "Leader".into(),
    };
    let listed = |name: &str| RaidUpdate::Listed(member(name, None));
    // The leader named early ends nothing: every member added in the
    // burst is listed.
    assert_eq!(hear(&mut raids, &mut world, created()), [created()]);
    assert_eq!(hear(&mut raids, &mut world, leader()), [leader()]);
    assert_eq!(
        hear(&mut raids, &mut world, added("Tester")),
        [listed("Tester")]
    );
    assert_eq!(
        hear(&mut raids, &mut world, added("Leader")),
        [listed("Leader")]
    );
    // Once the list pauses, a member added joined.
    let start = Instant::now();
    let tick = |raids: &mut Raids, world: &mut World, now| {
        testing::run(|out| raids.tick(now, world, out))
            .result
            .unwrap();
    };
    tick(&mut raids, &mut world, start);
    tick(&mut raids, &mut world, start + LIST_GAP);
    assert_eq!(
        hear(&mut raids, &mut world, added("Friend")),
        [added("Friend")]
    );
}

#[test]
fn a_list_leaves_the_same_raid_however_long_it_pauses() {
    // As EQEmu lists the raid to the last of a group whose leader left
    // it: the player taken out, the raid created, the leader, the
    // player, then the rest.
    let order = || {
        [
            removed("Tester"),
            RaidUpdate::Created {
                leader: "Leader".into(),
            },
            RaidUpdate::Leader {
                name: "Leader".into(),
            },
            RaidUpdate::Added(member("Tester", Some(0))),
            RaidUpdate::Added(member("Leader", None)),
            RaidUpdate::Added(member("Other", Some(2))),
        ]
    };
    let roster = |gap: Option<usize>| {
        let mut raids = Raids::default();
        let mut world = World::new(5);
        led_raid(&mut raids, &mut world);
        let start = Instant::now();
        for (index, update) in order().into_iter().enumerate() {
            if gap == Some(index) {
                for now in [start, start + Duration::from_secs(2)] {
                    testing::run(|out| raids.tick(now, &mut world, out))
                        .result
                        .unwrap();
                }
            }
            hear(&mut raids, &mut world, update);
        }
        raids.raid.map(|raid| raid.members).expect("in a raid")
    };
    // A pause in the middle of the list tells the rest as joins, which
    // leaves the raid as it is.
    assert_eq!(roster(None), roster(Some(4)));
}

#[test]
fn the_raid_the_player_forms_by_inviting_lists_nothing() {
    let mut raids = Raids::default();
    let mut world = World::new(5);
    let invite = raid_command(RaidCommand::Invite {
        name: "Friend".into(),
    });
    assert_eq!(sent(&mut raids, &mut world, &invite).len(), 1);
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::Created {
            leader: "Tester".into(),
        },
    );
    assert_eq!(
        hear(&mut raids, &mut world, added("Tester")),
        [added("Tester")]
    );
    assert_eq!(
        hear(&mut raids, &mut world, added("Friend")),
        [added("Friend")]
    );
}

#[test]
fn the_raid_ended_and_listed_again_ended_nothing() {
    let mut raids = Raids::default();
    let mut world = World::new(5);
    led_raid(&mut raids, &mut world);
    // A member moved in another zone: the raid's end, their removal and
    // the raid listed again.
    assert_eq!(hear(&mut raids, &mut world, RaidUpdate::Disbanded), []);
    assert_eq!(hear(&mut raids, &mut world, removed("Tester")), []);
    let relisted = RaidUpdate::Created {
        leader: "Leader".into(),
    };
    assert_eq!(hear(&mut raids, &mut world, relisted.clone()), [relisted]);
    // The player removed: their removal, then the raid's end, each told
    // as it is.
    assert_eq!(hear(&mut raids, &mut world, removed("Tester")), []);
    assert_eq!(
        hear(&mut raids, &mut world, RaidUpdate::Disbanded),
        [removed("Tester")]
    );
    let mut other = Message::LoggedOut;
    raids.explain(&mut other, &world, Instant::now());
    let told = testing::run(|out| raids.observe(&other, &mut world, out)).events;
    assert!(matches!(
        told.as_slice(),
        [ClientEvent::World(WorldEvent::Raid(RaidUpdate::Disbanded))]
    ));
    assert!(raids.raid.is_none());
}

#[test]
fn the_players_own_raid_chat_is_heard_as_the_others_hear_it() {
    let mut raids = Raids::default();
    let mut world = World::new(5);
    let chat = ClientCommand::SendChat(OutboundChat::Raid("Ready?".into()));
    let records = |raids: &mut Raids, world: &mut World| {
        testing::run(|out| raids.notice(&chat, world, out))
            .events
            .iter()
            .filter(|event| matches!(event, ClientEvent::Record(_)))
            .count()
    };
    // Out of a raid, the server drops it, and nothing is heard.
    assert_eq!(records(&mut raids, &mut world), 0);
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::Created {
            leader: "Tester".into(),
        },
    );
    assert_eq!(records(&mut raids, &mut world), 1);
}

#[test]
fn loot_requests_need_the_current_raid_leader_and_canonical_members() {
    let mut raids = Raids::default();
    let mut world = World::new(5);
    let select = raid_command(RaidCommand::SetLootType {
        choice: LootType::Selected,
    });
    assert_eq!(refused(&mut raids, &mut world, &select), Some(5094));
    led_raid(&mut raids, &mut world);
    let change = |name: &str, allowed| {
        raid_command(RaidCommand::SetLooter {
            name: name.into(),
            allowed,
        })
    };
    assert_eq!(
        refused(&mut raids, &mut world, &change("Friend", true)),
        Some(5095)
    );
    assert_eq!(
        sent(&mut raids, &mut world, &select),
        [raid::loot_type("Tester", LootType::Selected).unwrap()]
    );
    assert_eq!(
        refused(&mut raids, &mut world, &change("Missing", true)),
        Some(5095)
    );
    assert_eq!(
        sent(&mut raids, &mut world, &change("fRiEnD", true)),
        [raid::looter("Tester", "Friend", true).unwrap()]
    );
    assert_eq!(
        sent(&mut raids, &mut world, &change("friend", false)),
        [raid::looter("Tester", "Friend", false).unwrap()]
    );
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::Leader {
            name: "Other".into(),
        },
    );
    assert_eq!(refused(&mut raids, &mut world, &select), Some(5094));
    assert_eq!(
        refused(&mut raids, &mut world, &change("Friend", true)),
        Some(5095)
    );
    assert_eq!(
        refused(&mut raids, &mut world, &change("Friend", false)),
        Some(5096)
    );
}

#[test]
fn queued_loot_choices_do_not_invent_received_state_and_reset_with_the_raid() {
    let mut raids = Raids::default();
    let mut world = World::new(5);
    led_raid(&mut raids, &mut world);
    let select = raid_command(RaidCommand::SetLootType {
        choice: LootType::Selected,
    });
    let outcome = testing::run(|out| raids.handle(&select, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(
        outcome.sent,
        [raid::loot_type("Tester", LootType::Selected).unwrap()]
    );
    assert!(outcome.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::Raid(RaidUpdate::LootTypeRequested {
            choice: LootType::Selected
        }))
    )));
    let raid = raids.raid.as_ref().unwrap();
    assert_eq!(raid.loot_type, None);
    assert_eq!(raid.requested_loot_type, Some(LootType::Selected));
    assert_eq!(raid.looters, Vec::<String>::new());
    assert_eq!(sent(&mut raids, &mut world, &select), []);
    let add = raid_command(RaidCommand::SetLooter {
        name: "Friend".into(),
        allowed: true,
    });
    let outcome = testing::run(|out| raids.handle(&add, &mut world, out));
    outcome.result.unwrap();
    assert!(outcome.events.iter().any(|event| matches!(event, ClientEvent::World(WorldEvent::Raid(RaidUpdate::LooterRequested { name, allowed: true })) if name == "Friend")));
    assert_eq!(raids.raid.as_ref().unwrap().looters, Vec::<String>::new());
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::Looter {
            name: "Friend".into(),
            allowed: true,
        },
    );
    assert_eq!(raids.raid.as_ref().unwrap().looters, ["Friend"]);
    assert_eq!(sent(&mut raids, &mut world, &add), []);
    hear(&mut raids, &mut world, RaidUpdate::LootType { value: 2 });
    let raid = raids.raid.as_ref().unwrap();
    assert_eq!(raid.loot_type, Some(2));
    assert_eq!(raid.requested_loot_type, None);
    assert_eq!(raid.looters, Vec::<String>::new());
    assert_eq!(refused(&mut raids, &mut world, &add), Some(5095));
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::Created {
            leader: "Tester".into(),
        },
    );
    let raid = raids.raid.as_ref().unwrap();
    assert_eq!(raid.loot_type, None);
    assert_eq!(raid.requested_loot_type, None);
    assert_eq!(raid.looters, Vec::<String>::new());
}

#[test]
fn received_looters_are_deduplicated_removed_and_bounded_by_the_native_cache() {
    let mut raids = Raids::default();
    let mut world = World::new(5);
    led_raid(&mut raids, &mut world);
    for index in 0..raid::MAX_LOOTERS + 3 {
        hear(
            &mut raids,
            &mut world,
            RaidUpdate::Looter {
                name: format!("Member{index}"),
                allowed: true,
            },
        );
    }
    assert_eq!(
        raids.raid.as_ref().unwrap().looters.len(),
        raid::MAX_LOOTERS
    );
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::Looter {
            name: "mEmBeR0".into(),
            allowed: true,
        },
    );
    assert_eq!(
        raids.raid.as_ref().unwrap().looters.len(),
        raid::MAX_LOOTERS
    );
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::Looter {
            name: "member0".into(),
            allowed: false,
        },
    );
    assert_eq!(
        raids.raid.as_ref().unwrap().looters.len(),
        raid::MAX_LOOTERS - 1
    );
    hear(&mut raids, &mut world, RaidUpdate::LootType { value: 4 });
    assert_eq!(raids.raid.as_ref().unwrap().loot_type, Some(4));
}

#[test]
fn raid_text_requests_need_the_leader_and_do_not_fabricate_received_text() {
    let mut raids = Raids::default();
    let mut world = World::new(5);
    let motd = raid_command(RaidCommand::SetMotd {
        text: "Meet at the bank".into(),
    });
    let note = |name: &str| {
        raid_command(RaidCommand::SetNote {
            name: name.into(),
            text: "Group healer".into(),
        })
    };
    assert_eq!(sent(&mut raids, &mut world, &motd), []);
    led_raid(&mut raids, &mut world);
    assert_eq!(
        sent(&mut raids, &mut world, &motd),
        [raid::motd("Tester", "Meet at the bank").unwrap()]
    );
    assert_eq!(
        sent(&mut raids, &mut world, &note("fRiEnD")),
        [raid::note("Tester", "Friend", "Group healer").unwrap()]
    );
    assert_eq!(
        refused(&mut raids, &mut world, &note("Missing")),
        Some(NOT_IN_RAID)
    );
    let outcome = testing::run(|out| raids.handle(&motd, &mut world, out));
    outcome.result.unwrap();
    assert!(!outcome.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::Raid(
            RaidUpdate::Motd { .. } | RaidUpdate::Note { .. }
        ))
    )));
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::Leader {
            name: "Other".into(),
        },
    );
    assert_eq!(sent(&mut raids, &mut world, &motd), []);
    assert_eq!(sent(&mut raids, &mut world, &note("Friend")), []);
}

/// Arrange only server-received authority, independently of purchased ranks.
fn delegation_raid(raids: &mut Raids, world: &mut World) {
    *world.admitted = Some(Instant::now());
    led_raid(raids, world);
    for index in 0..15 {
        hear(raids, world, added(&format!("Member{index}")));
    }
    hear(
        raids,
        world,
        RaidUpdate::DelegationExpansion {
            enabled: Some(true),
        },
    );
    hear(
        raids,
        world,
        RaidUpdate::Leadership {
            ranks: Some(raid::delegation::Ranks {
                main_assist: 1,
                mark_npc: 1,
            }),
        },
    );
}

fn delegate(role: raid::delegation::Role, name: &str) -> ClientCommand {
    raid_command(RaidCommand::Delegate {
        role,
        name: name.into(),
    })
}

fn delegate_update(role: raid::delegation::Role, slot: u32, action: u32, name: &str) -> RaidUpdate {
    RaidUpdate::Delegation(raid::delegation::Update {
        ability: role.ability(),
        slot,
        action,
        entity_id: 88,
        name: name.into(),
        unknown: [0; 3],
    })
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one ordered receive and request fixture with its negative controls"
)]
fn raid_delegation_requires_received_native_authority_and_current_canonical_member() {
    use raid::delegation::{Ranks, Role};
    let mut raids = Raids::default();
    let mut world = World::new(5);
    delegation_raid(&mut raids, &mut world);
    let original = delegate(Role::MainAssist, "friend");
    let outcome = testing::run(|out| raids.handle(&original, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(
        outcome.sent,
        [raid::delegation::request(Role::MainAssist, "Friend").unwrap()]
    );
    assert!(outcome
        .events
        .iter()
        .all(|event| !matches!(event, ClientEvent::World(WorldEvent::Raid(_)))));
    assert!(raids
        .raid
        .as_ref()
        .unwrap()
        .delegation
        .roles
        .assignments()
        .next()
        .is_none());
    assert_eq!(sent(&mut raids, &mut world, &original), []);
    // Another deliberate action does not require an invented response/ACK.
    assert_eq!(
        sent(&mut raids, &mut world, &delegate(Role::MarkNpc, "Friend")).len(),
        1
    );
    hear(
        &mut raids,
        &mut world,
        delegate_update(Role::MainAssist, 0, 0, "Friend"),
    );
    assert!(raids
        .raid
        .as_ref()
        .unwrap()
        .delegation
        .roles
        .lookup(Role::MainAssist, 0)
        .is_some());
    hear(
        &mut raids,
        &mut world,
        delegate_update(Role::MarkNpc, 0, 1, "Friend"),
    );
    assert!(raids
        .raid
        .as_ref()
        .unwrap()
        .delegation
        .roles
        .lookup(Role::MarkNpc, 0)
        .is_none());
    assert_eq!(
        sent(
            &mut raids,
            &mut world,
            &delegate(Role::MainAssist, "Missing")
        ),
        []
    );
    for expansion in [None, Some(false)] {
        hear(
            &mut raids,
            &mut world,
            RaidUpdate::DelegationExpansion { enabled: expansion },
        );
        hear(
            &mut raids,
            &mut world,
            RaidUpdate::Leadership {
                ranks: Some(Ranks {
                    main_assist: 1,
                    mark_npc: 1,
                }),
            },
        );
        assert_eq!(
            sent(
                &mut raids,
                &mut world,
                &delegate(Role::MainAssist, "Friend")
            ),
            []
        );
    }
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::DelegationExpansion {
            enabled: Some(true),
        },
    );
    for ranks in [
        None,
        Some(Ranks {
            main_assist: 0,
            mark_npc: 0,
        }),
        Some(Ranks {
            main_assist: 4,
            mark_npc: 4,
        }),
    ] {
        hear(&mut raids, &mut world, RaidUpdate::Leadership { ranks });
        for role in [Role::MainAssist, Role::MarkNpc] {
            assert_eq!(sent(&mut raids, &mut world, &delegate(role, "Friend")), []);
        }
    }
    // Own purchased leadership ranks are not effective current-raid authority.
    let purchased = Message::PointPurchases(eq_network_game::purchases::Message::Update(
        eq_network_game::purchases::Update::LeadershipRanks(Some([3; 32])),
    ));
    testing::run(|out| raids.observe(&purchased, &mut world, out))
        .result
        .unwrap();
    assert_eq!(
        sent(
            &mut raids,
            &mut world,
            &delegate(Role::MainAssist, "Friend")
        ),
        []
    );
}

#[test]
fn raid_delegation_roster_revision_and_native_leader_population_gate_queued_requests() {
    use raid::delegation::{Ranks, Role};
    let mut raids = Raids::default();
    let mut world = World::new(5);
    delegation_raid(&mut raids, &mut world);
    let stale = delegate(Role::MainAssist, "Friend");
    hear(&mut raids, &mut world, added("NewMember"));
    assert_eq!(sent(&mut raids, &mut world, &stale), []);
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::Leader {
            name: "Other".into(),
        },
    );
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::Leadership {
            ranks: Some(Ranks {
                main_assist: 1,
                mark_npc: 1,
            }),
        },
    );
    assert_eq!(
        sent(
            &mut raids,
            &mut world,
            &delegate(Role::MainAssist, "Friend")
        ),
        []
    );
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::Leader {
            name: "Tester".into(),
        },
    );
    assert_eq!(
        sent(
            &mut raids,
            &mut world,
            &delegate(Role::MainAssist, "Friend")
        ),
        []
    );
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::Leadership {
            ranks: Some(Ranks {
                main_assist: 1,
                mark_npc: 1,
            }),
        },
    );
    raids.raid.as_mut().unwrap().members.truncate(17);
    assert_eq!(
        sent(
            &mut raids,
            &mut world,
            &delegate(Role::MainAssist, "Friend")
        ),
        []
    );
    assert!(Raids::default().delegation_expansion.is_none());
    assert!(Raids::default().delegation_changed.is_none());
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one ordered receive and request fixture with its negative controls"
)]
fn raid_delegation_raw_slots_unknown_actions_and_roster_replacement_do_not_invent_roles() {
    use raid::delegation::Role;
    let mut raids = Raids::default();
    let mut world = World::new(5);
    delegation_raid(&mut raids, &mut world);
    hear(
        &mut raids,
        &mut world,
        delegate_update(Role::MainAssist, 0, 0, "Friend"),
    );
    hear(
        &mut raids,
        &mut world,
        delegate_update(Role::MainAssist, 1, 0, "Friend"),
    );
    assert!(raids
        .raid
        .as_ref()
        .unwrap()
        .delegation
        .roles
        .lookup(Role::MainAssist, 0)
        .is_none());
    assert_eq!(
        raids
            .raid
            .as_ref()
            .unwrap()
            .delegation
            .roles
            .lookup(Role::MainAssist, 1)
            .as_ref()
            .unwrap()
            .slot,
        1
    );
    hear(
        &mut raids,
        &mut world,
        delegate_update(Role::MarkNpc, 0, 0, "Other"),
    );
    hear(
        &mut raids,
        &mut world,
        delegate_update(Role::MainAssist, 3, 0, "NewMember"),
    );
    assert!(raids
        .raid
        .as_ref()
        .unwrap()
        .delegation
        .roles
        .lookup(Role::MarkNpc, 0)
        .is_some());
    hear(
        &mut raids,
        &mut world,
        delegate_update(Role::MainAssist, 1, 9, "Friend"),
    );
    assert!(raids
        .raid
        .as_ref()
        .unwrap()
        .delegation
        .roles
        .lookup(Role::MainAssist, 1)
        .is_none());
    let mut unknown = raid::delegation::Update {
        ability: 5,
        slot: 0,
        action: 0,
        entity_id: 3,
        name: "Friend".into(),
        unknown: [0; 3],
    };
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::Delegation(unknown.clone()),
    );
    unknown.ability = 3;
    unknown.entity_id = 0;
    hear(&mut raids, &mut world, RaidUpdate::Delegation(unknown));
    assert!(raids
        .raid
        .as_ref()
        .unwrap()
        .delegation
        .roles
        .assignments()
        .all(|update| update.role() != Some(Role::MainAssist)));
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::Created {
            leader: "Tester".into(),
        },
    );
    assert!(raids.raid.as_ref().unwrap().delegation.ranks.is_none());
    assert!(raids
        .raid
        .as_ref()
        .unwrap()
        .delegation
        .roles
        .assignments()
        .next()
        .is_none());
    assert!(raids.delegation_submitted.is_none());
}

#[test]
fn raid_delegation_resolved_move_keeps_role_but_real_removal_and_disband_expire_it() {
    use raid::delegation::Role;
    let mut raids = Raids::default();
    let mut world = World::new(5);
    delegation_raid(&mut raids, &mut world);
    hear(
        &mut raids,
        &mut world,
        delegate_update(Role::MainAssist, 0, 0, "Friend"),
    );
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::Removed {
            member: "Friend".into(),
        },
    );
    assert_eq!(
        sent(&mut raids, &mut world, &delegate(Role::MarkNpc, "Friend")),
        []
    );
    hear(&mut raids, &mut world, added("Friend"));
    assert!(raids
        .raid
        .as_ref()
        .unwrap()
        .delegation
        .roles
        .lookup(Role::MainAssist, 0)
        .is_some());
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::Removed {
            member: "Friend".into(),
        },
    );
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::Locked {
            locked: false,
            by: "Tester".into(),
        },
    );
    assert!(raids
        .raid
        .as_ref()
        .unwrap()
        .delegation
        .roles
        .lookup(Role::MainAssist, 0)
        .is_none());
    hear(&mut raids, &mut world, RaidUpdate::Disbanded);
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::Locked {
            locked: false,
            by: "Tester".into(),
        },
    );
    assert!(raids.raid.is_none());
    assert_eq!(
        hear(
            &mut raids,
            &mut world,
            delegate_update(Role::MainAssist, 0, 0, "Friend")
        ),
        []
    );
    assert_eq!(
        hear(
            &mut raids,
            &mut world,
            RaidUpdate::Leadership {
                ranks: Some(raid::delegation::Ranks {
                    main_assist: 1,
                    mark_npc: 1
                }),
            }
        ),
        []
    );
}

#[test]
fn raid_delegation_admission_replays_setup_in_order_and_connection_end_clears_it() {
    use raid::delegation::{Ranks, Role};
    let mut raids = Raids::default();
    let mut world = World::new(5);
    let before = [
        RaidUpdate::DelegationExpansion {
            enabled: Some(true),
        },
        RaidUpdate::Created {
            leader: "Tester".into(),
        },
        added("Friend"),
        RaidUpdate::Leadership {
            ranks: Some(Ranks {
                main_assist: 2,
                mark_npc: 1,
            }),
        },
        delegate_update(Role::MainAssist, 0, 0, "Friend"),
    ];
    for update in &before {
        let mut message = Message::Event(WorldEvent::Raid(update.clone()));
        raids.explain(&mut message, &world, Instant::now());
        raids.admit(&message, &mut world, Instant::now()).unwrap();
    }
    // Consent received before admission remains discarded.
    raids
        .admit(
            &Message::Event(WorldEvent::Raid(RaidUpdate::Invited {
                inviter: "Other".into(),
            })),
            &mut world,
            Instant::now(),
        )
        .unwrap();
    assert!(raids.raid.is_none());
    assert!(raids.delegation_expansion.is_none());
    *world.admitted = Some(Instant::now());
    let outcome = testing::run(|out| raids.admitted(&mut world, out));
    outcome.result.unwrap();
    let heard: Vec<_> = outcome
        .events
        .into_iter()
        .filter_map(|event| match event {
            ClientEvent::World(WorldEvent::Raid(update)) => Some(update),
            _ => None,
        })
        .collect();
    assert!(matches!(
        heard.as_slice(),
        [
            RaidUpdate::DelegationExpansion {
                enabled: Some(true)
            },
            RaidUpdate::Created { .. },
            RaidUpdate::Listed(_),
            RaidUpdate::Leadership { .. },
            RaidUpdate::Delegation(_)
        ]
    ));
    assert_eq!(
        raids.raid.as_ref().unwrap().delegation.ranks,
        Some(Ranks {
            main_assist: 2,
            mark_npc: 1
        })
    );
    assert!(raids
        .raid
        .as_ref()
        .unwrap()
        .delegation
        .roles
        .lookup(Role::MainAssist, 0)
        .is_some());
    assert!(raids.invitation.is_none());
    raids.connection_ended(&mut world);
    assert!(raids.raid.is_none());
    assert!(raids.delegation_expansion.is_none());
    assert!(raids.delegation_submitted.is_none());
    assert_eq!(raids.delegation_staged, []);
    assert_eq!(
        sent(
            &mut raids,
            &mut world,
            &delegate(Role::MainAssist, "Friend")
        ),
        []
    );
}

#[test]
fn raid_delegation_admission_overflow_does_not_admit_partial_authority() {
    let mut raids = Raids::default();
    let mut world = World::new(5);
    let message = Message::Event(WorldEvent::Raid(RaidUpdate::DelegationExpansion {
        enabled: Some(true),
    }));
    for _ in 0..256 {
        raids.admit(&message, &mut world, Instant::now()).unwrap();
    }
    assert!(raids.admit(&message, &mut world, Instant::now()).is_err());
    assert!(raids.raid.is_none());
    assert!(raids.delegation_expansion.is_none());
    raids.connection_ended(&mut world);
    assert_eq!(raids.delegation_staged, []);
}

#[test]
fn raid_delegation_unmapped_bank_replacements_withdraw_instead_of_reusing_authority() {
    use raid::delegation::Role;
    let mut raids = Raids::default();
    let mut world = World::new(5);
    delegation_raid(&mut raids, &mut world);
    hear(
        &mut raids,
        &mut world,
        delegate_update(Role::MainAssist, 0, 0, "Friend"),
    );
    for (opcode, action, length) in [(raid::UPDATE_OPCODE, 15u32, 472), (0x0844, 0, 320)] {
        let mut body = vec![0; length];
        body[..4].copy_from_slice(&action.to_le_bytes());
        let update = raid::decode(opcode, &body).unwrap().unwrap();
        assert_eq!(update, RaidUpdate::Leadership { ranks: None });
        hear(&mut raids, &mut world, update);
        assert!(raids.raid.as_ref().unwrap().delegation.ranks.is_none());
        assert!(raids
            .raid
            .as_ref()
            .unwrap()
            .delegation
            .roles
            .assignments()
            .next()
            .is_none());
        assert_eq!(
            sent(
                &mut raids,
                &mut world,
                &delegate(Role::MainAssist, "Friend")
            ),
            []
        );
    }
}

#[test]
fn raid_delegation_owned_rank_clear_does_not_clear_effective_bank_and_duplicate_names_do_not_count()
{
    use raid::delegation::Role;
    let mut raids = Raids::default();
    let mut world = World::new(5);
    delegation_raid(&mut raids, &mut world);
    let owned_clear = Message::PointPurchases(eq_network_game::purchases::Message::Update(
        eq_network_game::purchases::Update::LeadershipRanks(Some([0; 32])),
    ));
    testing::run(|out| raids.observe(&owned_clear, &mut world, out))
        .result
        .unwrap();
    assert_eq!(
        sent(
            &mut raids,
            &mut world,
            &delegate(Role::MainAssist, "Friend")
        )
        .len(),
        1
    );
    hear(
        &mut raids,
        &mut world,
        delegate_update(Role::MainAssist, 0, 1, "Friend"),
    );
    let list = &mut raids.raid.as_mut().unwrap().members;
    list.clear();
    for index in 0..18 {
        list.push(member(
            if index % 2 == 0 { "Friend" } else { "FRIEND" },
            None,
        ));
    }
    assert_eq!(
        sent(
            &mut raids,
            &mut world,
            &delegate(Role::MainAssist, "Friend")
        ),
        []
    );
}

#[test]
fn raid_delegation_fresh_intent_recovers_after_silence_chat_or_unrelated_news_without_an_ack() {
    use raid::delegation::Role;
    for response in 0..3 {
        let mut raids = Raids::default();
        let mut world = World::new(5);
        delegation_raid(&mut raids, &mut world);
        let first = delegate(Role::MainAssist, "Friend");
        assert_eq!(sent(&mut raids, &mut world, &first).len(), 1);
        assert_eq!(sent(&mut raids, &mut world, &first), []);
        match response {
            0 => {} // No response is not a success, timeout or outstanding lock.
            1 => {
                let mut body = vec![0; 12];
                body[..4].copy_from_slice(&8782u32.to_le_bytes());
                let chat = eq_network_game::chat::parse_for(
                    eq_network_game::GameDialect::Titanium,
                    0x673c,
                    &body,
                    false,
                )
                .unwrap()
                .unwrap();
                assert_eq!(chat.string_id, Some(8782));
                for message in eq_network_game::message::titanium(0x673c, &body) {
                    testing::run(|out| raids.observe(&message, &mut world, out))
                        .result
                        .unwrap();
                }
            }
            _ => {
                hear(
                    &mut raids,
                    &mut world,
                    delegate_update(Role::MarkNpc, 0, 0, "Other"),
                );
            }
        }
        let quiet = testing::run(|out| raids.tick(Instant::now(), &mut world, out));
        quiet.result.unwrap();
        assert_eq!(quiet.sent, []);
        assert_eq!(sent(&mut raids, &mut world, &first), []);
        let fresh = delegate(Role::MainAssist, "Friend");
        assert_eq!(sent(&mut raids, &mut world, &fresh).len(), 1);
        assert_eq!(sent(&mut raids, &mut world, &fresh), []);
        let fresh_mark = delegate(Role::MarkNpc, "Friend");
        assert_eq!(sent(&mut raids, &mut world, &fresh_mark).len(), 1);
        assert_eq!(sent(&mut raids, &mut world, &fresh_mark), []);
        assert!(raids
            .raid
            .as_ref()
            .unwrap()
            .delegation
            .roles
            .assignments()
            .all(|update| update.role() != Some(Role::MainAssist)));
    }
}

#[test]
fn raid_delegation_same_stamp_distinct_actions_are_not_a_cross_role_pending_lock() {
    use raid::delegation::Role;
    let mut raids = Raids::default();
    let mut world = World::new(5);
    delegation_raid(&mut raids, &mut world);
    let stamp = Stamp::now(5);
    let assist = ClientCommand::Raid(stamp.on(RaidCommand::Delegate {
        role: Role::MainAssist,
        name: "Friend".into(),
    }));
    let mark = ClientCommand::Raid(stamp.on(RaidCommand::Delegate {
        role: Role::MarkNpc,
        name: "Friend".into(),
    }));
    assert_eq!(sent(&mut raids, &mut world, &assist).len(), 1);
    assert_eq!(sent(&mut raids, &mut world, &mark).len(), 1);
    assert_eq!(sent(&mut raids, &mut world, &assist), []);
    assert_eq!(sent(&mut raids, &mut world, &mark), []);
    assert!(raids
        .raid
        .as_ref()
        .unwrap()
        .delegation
        .roles
        .assignments()
        .next()
        .is_none());
}

/// Apply a received player record after the entity owner would have applied it.
fn find_player(raids: &mut Raids, world: &mut World, spawn: eq_network_game::world::SpawnState) {
    world.spawns.insert(spawn.clone());
    testing::run(|out| raids.observe(&Message::Event(WorldEvent::Spawns(vec![spawn])), world, out))
        .result
        .unwrap();
}

fn find_raid(raids: &mut Raids, world: &mut World) {
    delegation_raid(raids, world);
    let mut player = testing::player(7);
    player.position = eq_network_game::world::Position {
        x: 12.5,
        y: -7.25,
        z: 99.0,
        heading: 0.0,
    };
    world.player.admit(player);
    *world.own_spawn = Some(7);
    // Find PC does not share the delegation leader restriction.
    hear(
        raids,
        world,
        RaidUpdate::Leader {
            name: "Other".into(),
        },
    );
    hear(raids, world, RaidUpdate::FindPcRank { rank: Some(1) });
    let mut member = testing::spawn(8, eq_network_game::world::SpawnKind::Player);
    member.name = "Friend".into();
    member.hp_percent = Some(100);
    find_player(raids, world, member);
}

fn find_command(name: &str, spawn_id: u16) -> ClientCommand {
    raid_command(RaidCommand::FindPc {
        name: name.into(),
        spawn_id,
    })
}

#[test]
fn raid_find_pc_nonleader_sends_exact_selected_player_without_movement_or_optimistic_geometry() {
    use raid::find_pc::{self, Point};
    let mut raids = Raids::default();
    let mut world = World::new(5);
    find_raid(&mut raids, &mut world);
    let before = world.player.as_ref().unwrap().position;
    let target_before = **world.target;
    let command = find_command("friend", 8);
    let outcome = testing::run(|out| raids.handle(&command, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(
        outcome.sent,
        [find_pc::request(8, Point::from_eq_position(before)).unwrap()]
    );
    assert!(outcome
        .events
        .iter()
        .all(|event| !matches!(event, ClientEvent::World(WorldEvent::FindGeometry(_)))));
    assert_eq!(world.player.as_ref().unwrap().position, before);
    assert_eq!(**world.target, target_before);
    assert_eq!(sent(&mut raids, &mut world, &command), []);
    // No reply, chat or guessed timer is required for a fresh deliberate action.
    assert_eq!(
        sent(&mut raids, &mut world, &find_command("Friend", 8)).len(),
        1
    );
}

#[test]
fn raid_find_pc_receive_turn_rejects_same_id_same_name_replacement_and_retirement() {
    let mut raids = Raids::default();
    let mut world = World::new(5);
    find_raid(&mut raids, &mut world);
    let stale = find_command("Friend", 8);
    let replacement = world.spawns.get(8).unwrap().clone();
    find_player(&mut raids, &mut world, replacement.clone());
    assert_eq!(sent(&mut raids, &mut world, &stale), []);
    assert_eq!(
        sent(&mut raids, &mut world, &find_command("Friend", 8)).len(),
        1
    );
    testing::run(|out| raids.observe(&Message::Event(WorldEvent::Despawn(8)), &mut world, out))
        .result
        .unwrap();
    assert_eq!(sent(&mut raids, &mut world, &find_command("Friend", 8)), []);
    find_player(&mut raids, &mut world, replacement);
    assert_eq!(
        sent(&mut raids, &mut world, &find_command("Friend", 8)).len(),
        1
    );
}

#[test]
fn raid_find_pc_requires_exact_living_same_zone_player_without_name_or_target_fallback() {
    use eq_network_game::world::{PostureState, SpawnKind};
    let mut raids = Raids::default();
    let mut world = World::new(5);
    find_raid(&mut raids, &mut world);
    let valid = world.spawns.get(8).unwrap().clone();
    assert_eq!(sent(&mut raids, &mut world, &find_command("Friend", 9)), []);
    assert_eq!(
        sent(&mut raids, &mut world, &find_command("Missing", 8)),
        []
    );
    for (kind, health) in [
        (SpawnKind::Npc, Some(100)),
        (SpawnKind::PlayerCorpse, Some(100)),
        (SpawnKind::Player, None),
        (SpawnKind::Player, Some(0)),
        (SpawnKind::Player, Some(101)),
    ] {
        let mut changed = valid.clone();
        changed.kind = kind;
        changed.hp_percent = health;
        find_player(&mut raids, &mut world, changed);
        assert_eq!(sent(&mut raids, &mut world, &find_command("Friend", 8)), []);
    }
    let mut wrong = valid.clone();
    wrong.name = "Other".into();
    find_player(&mut raids, &mut world, wrong);
    assert_eq!(sent(&mut raids, &mut world, &find_command("Friend", 8)), []);
    let mut lying = valid.clone();
    lying.posture = Some(PostureState::Lying);
    find_player(&mut raids, &mut world, lying);
    assert_eq!(
        sent(&mut raids, &mut world, &find_command("Friend", 8)).len(),
        1
    );
    let mut duplicate_name = valid;
    duplicate_name.spawn_id = 9;
    find_player(&mut raids, &mut world, duplicate_name);
    assert_eq!(sent(&mut raids, &mut world, &find_command("Friend", 8)), []);
}

#[test]
fn raid_find_pc_effective_rank_replacements_and_unsupported_facts_never_use_purchased_ranks() {
    let mut raids = Raids::default();
    let mut world = World::new(5);
    find_raid(&mut raids, &mut world);
    for rank in [None, Some(0), Some(9)] {
        hear(&mut raids, &mut world, RaidUpdate::FindPcRank { rank });
        assert_eq!(sent(&mut raids, &mut world, &find_command("Friend", 8)), []);
    }
    let mut owned = [0; 32];
    owned[28] = 1;
    let purchase = Message::PointPurchases(eq_network_game::purchases::Message::Update(
        eq_network_game::purchases::Update::LeadershipRanks(Some(owned)),
    ));
    testing::run(|out| raids.observe(&purchase, &mut world, out))
        .result
        .unwrap();
    assert_eq!(sent(&mut raids, &mut world, &find_command("Friend", 8)), []);
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::FindPcRank { rank: Some(1) },
    );
    for expansion in [None, Some(false)] {
        hear(
            &mut raids,
            &mut world,
            RaidUpdate::DelegationExpansion { enabled: expansion },
        );
        hear(
            &mut raids,
            &mut world,
            RaidUpdate::FindPcRank { rank: Some(1) },
        );
        assert_eq!(sent(&mut raids, &mut world, &find_command("Friend", 8)), []);
    }
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::DelegationExpansion {
            enabled: Some(true),
        },
    );
    assert_eq!(sent(&mut raids, &mut world, &find_command("Friend", 8)), []);
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::FindPcRank { rank: Some(1) },
    );
    assert_eq!(
        sent(&mut raids, &mut world, &find_command("Friend", 8)).len(),
        1
    );
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::Leadership { ranks: None },
    );
    assert_eq!(sent(&mut raids, &mut world, &find_command("Friend", 8)), []);
}

#[test]
fn raid_find_pc_geometry_is_unattributed_current_admission_only_and_never_changes_motion() {
    use raid::find_pc::{Geometry, Point};
    let mut raids = Raids::default();
    let mut world = World::new(5);
    let geometry = Geometry::Path {
        destination: Point {
            y: 1.0,
            x: -2.0,
            z: 3.0,
        },
        points: vec![
            Point {
                y: -8.0,
                x: 9.0,
                z: 10.0,
            },
            Point {
                y: 1.0,
                x: -2.0,
                z: 3.0,
            },
        ],
    };
    let message = Message::FindGeometry(Ok(geometry.clone()));
    raids.admit(&message, &mut world, Instant::now()).unwrap();
    world.player.admit(testing::player(7));
    *world.admitted = Some(Instant::now());
    let admitted = testing::run(|out| raids.admitted(&mut world, out));
    admitted.result.unwrap();
    assert!(admitted
        .events
        .iter()
        .all(|event| !matches!(event, ClientEvent::World(WorldEvent::FindGeometry(_)))));
    let before = world.player.as_ref().unwrap().position;
    // No pending request or raid is required to attribute this data to its
    // current admission; it remains unattributed to any member/request.
    let received = testing::run(|out| raids.observe(&message, &mut world, out));
    received.result.unwrap();
    assert_eq!(received.sent, []);
    assert!(
        matches!(received.events.as_slice(), [ClientEvent::World(WorldEvent::FindGeometry(
        eq_network_game::stamp::Admitted { session_id: 5, event }
    ))] if event == &geometry)
    );
    for value in [
        Ok(Geometry::NoPath),
        Err("malformed test geometry".to_owned()),
    ] {
        let expected = if value.is_ok() {
            Geometry::NoPath
        } else {
            Geometry::Unknown
        };
        let output =
            testing::run(|out| raids.observe(&Message::FindGeometry(value), &mut world, out));
        output.result.unwrap();
        assert_eq!(output.sent, []);
        assert!(output.events.iter().any(|event| matches!(event,
            ClientEvent::World(WorldEvent::FindGeometry(eq_network_game::stamp::Admitted { session_id: 5, event })) if event == &expected)));
    }
    assert_eq!(world.player.as_ref().unwrap().position, before);
    raids.connection_ended(&mut world);
    assert_eq!(sent(&mut raids, &mut world, &find_command("Friend", 8)), []);
}

#[test]
fn raid_find_pc_position_update_keeps_incarnation_but_death_retires_it() {
    use eq_network_game::zoning::Death;
    let mut raids = Raids::default();
    let mut world = World::new(5);
    find_raid(&mut raids, &mut world);
    let queued = find_command("Friend", 8);
    let movement = Message::Event(WorldEvent::Position {
        spawn_id: 8,
        position: world.spawns.get(8).unwrap().position,
        velocity: [0.0; 3],
        forward: 0.0,
        turn: 0.0,
    });
    testing::run(|out| raids.observe(&movement, &mut world, out))
        .result
        .unwrap();
    assert_eq!(sent(&mut raids, &mut world, &queued).len(), 1);
    let death = Message::Event(WorldEvent::Death(Death {
        spawn_id: 8,
        killer_id: 9,
        corpse_id: 8,
        bind_zone_id: 0,
        killing_blow: None,
        corpse_name: None,
    }));
    testing::run(|out| raids.observe(&death, &mut world, out))
        .result
        .unwrap();
    // Even a test table retaining the old living row cannot resurrect the fence.
    assert_eq!(sent(&mut raids, &mut world, &find_command("Friend", 8)), []);
}

#[test]
fn raid_find_pc_roster_changes_and_unknown_local_position_refuse_without_sending() {
    let mut raids = Raids::default();
    let mut world = World::new(5);
    find_raid(&mut raids, &mut world);
    let stale = find_command("Friend", 8);
    hear(&mut raids, &mut world, added("NewMember"));
    assert_eq!(sent(&mut raids, &mut world, &stale), []);
    assert_eq!(
        sent(&mut raids, &mut world, &find_command("Friend", 8)).len(),
        1
    );
    let mut player = testing::player(7);
    player.position.x = f32::NAN;
    world.player.admit(player);
    assert_eq!(sent(&mut raids, &mut world, &find_command("Friend", 8)), []);
    world.player.admit(testing::player(7));
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::Created {
            leader: "Other".into(),
        },
    );
    assert_eq!(sent(&mut raids, &mut world, &find_command("Friend", 8)), []);
}

/// What a raided player's feature sends on hearing another invitation, in a
/// generation's own wire.
fn refusal_sent(
    wire: &'static dyn super::super::wire::Wire,
) -> Vec<eq_network_game::command::EncodedCommand> {
    let mut raids = Raids::default();
    let mut world = World::new(5);
    led_raid(&mut raids, &mut world);
    let mut message = Message::Event(WorldEvent::Raid(RaidUpdate::Invited {
        inviter: "Leader".into(),
    }));
    raids.explain(&mut message, &world, Instant::now());
    assert!(matches!(message, Message::Withheld));
    let outcome = testing::run_on(wire, |out| raids.observe(&message, &mut world, out));
    outcome.result.unwrap();
    outcome.sent
}

#[test]
fn a_raided_player_refuses_a_second_invitation_where_the_generation_has_the_words() {
    assert_eq!(
        refusal_sent(&super::super::wire::Titanium),
        [
            raid::refuse_invitation("Leader", "Tester", raid::InvitationRefusal::AlreadyRaided)
                .unwrap()
        ]
    );
}

#[cfg(feature = "rof2")]
#[test]
fn a_rof2_player_sends_raid_commands_in_the_longer_record_and_refuses_nothing() {
    use eq_network_game::rof2_raid::{widen, COMMAND_OPCODE};
    // The patch gives the refusal no layout, so nothing is sent.
    assert_eq!(refusal_sent(&super::super::wire::Rof2), []);
    let mut raids = Raids::default();
    let mut world = World::new(5);
    hear(
        &mut raids,
        &mut world,
        RaidUpdate::Invited {
            inviter: "Leader".into(),
        },
    );
    let accept = raid_command(RaidCommand::Accept);
    let outcome = testing::run_on(&super::super::wire::Rof2, |out| {
        raids.handle(&accept, &mut world, out)
    });
    outcome.result.unwrap();
    assert_eq!(
        outcome.sent,
        [widen(raid::accept("Leader", "Tester").unwrap())]
    );
    assert_eq!(
        (outcome.sent[0].opcode, outcome.sent[0].body.len()),
        (COMMAND_OPCODE, 140)
    );
    // The loot rules are Titanium's: asked for, they are refused and unsent.
    let mut raids = Raids::default();
    led_raid(&mut raids, &mut world);
    let loot = raid_command(RaidCommand::SetLootType {
        choice: raid::LootType::Selected,
    });
    let outcome = testing::run_on(&super::super::wire::Rof2, |out| {
        raids.handle(&loot, &mut world, out)
    });
    assert_eq!(outcome.sent, []);
}
