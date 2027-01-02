use super::super::feature::testing;
use super::*;
use eq_network_game::guild::{self, InviteAnswer};
use eq_network_game::stamp::Stamp;
use eq_network_game::{guild::GuildAnswer, stamp::Admitted};
use std::time::Instant;

fn guild_world(guild_id: Option<u32>) -> World {
    let mut world = World::new(5);
    let mut player = testing::player(7);
    player.name = "Tester".into();
    player.listing.guild = guild_id;
    player.listing.guild_rank = guild_id.map(|_| GuildRank::Member);
    world.player.admit(player);
    *world.own_spawn = Some(7);
    *world.admitted = Some(std::time::Instant::now());
    world
}

fn members(names: &[&str]) -> Message {
    Message::Event(WorldEvent::Guild(GuildUpdate::Members(
        names
            .iter()
            .map(|name| GuildMember {
                name: (*name).into(),
                level: 10,
                class: 1,
                rank: GuildRank::Member,
                banker: false,
                alt: false,
                last_on: 0,
                tribute: guild::GuildTribute {
                    on: false,
                    total: 0,
                    last: 0,
                },
                note: String::new(),
                zone_id: None,
            })
            .collect(),
    )))
}

fn refusal(events: &[crate::client::ClientEvent]) -> Option<String> {
    events.iter().find_map(|event| match event {
        crate::client::ClientEvent::World(WorldEvent::GuildAnswer(Admitted {
            event: GuildAnswer::Refused { reason, .. },
            ..
        })) => Some(reason.clone()),
        _ => None,
    })
}

fn bound_roster() -> (RosterTransfer, Guilds, World) {
    let transfer = RosterTransfer::default();
    let mut feature = Guilds::new(transfer.clone());
    let mut world = guild_world(Some(3));
    testing::run(|out| feature.admitted(&mut world, out))
        .result
        .unwrap();
    testing::run(|out| feature.observe(&members(&["Tester", "Member"]), &mut world, out))
        .result
        .unwrap();
    world
        .lifecycle
        .offer(
            eq_network_game::zoning::ZoneOffer {
                zone_id: 2,
                instance_id: 3,
                position: eq_network_game::world::Position::default(),
                reason: 0,
                to_bind: false,
                solicited: false,
            },
            std::time::Instant::now(),
        )
        .unwrap();
    testing::run(|out| feature.tick(std::time::Instant::now(), &mut world, out))
        .result
        .unwrap();
    (transfer, feature, world)
}

fn arrival() -> World {
    let mut world = guild_world(Some(3));
    world.set_session_id(6);
    *world.zone = (2, 3);
    world
}

#[test]
fn inherited_names_require_the_same_character_guild_and_offered_destination_once() {
    for (name, guild, session, destination) in [
        ("Other", Some(3), 6, (2, 3)),
        ("Tester", Some(4), 6, (2, 3)),
        ("Tester", None, 6, (2, 3)),
        ("Tester", Some(3), 5, (2, 3)),
        ("Tester", Some(3), 6, (9, 3)),
        ("Tester", Some(3), 6, (2, 9)),
    ] {
        let (transfer, _, _) = bound_roster();
        let mut feature = Guilds::new(transfer.clone());
        let mut world = arrival();
        let mut player = testing::player(44);
        player.name = name.into();
        player.listing.guild = guild;
        world.player.admit(player);
        world.set_session_id(session);
        *world.zone = destination;
        testing::run(|out| feature.admitted(&mut world, out))
            .result
            .unwrap();
        assert_eq!(
            feature.members, None,
            "{name} {guild:?} {session} {destination:?}"
        );
        // A mismatched admission consumes the transfer; a later match
        // cannot recover evidence from before this boundary.
        let mut later = Guilds::new(transfer);
        testing::run(|out| later.admitted(&mut arrival(), out))
            .result
            .unwrap();
        assert_eq!(later.members, None);
    }
}

#[test]
fn unexpected_loss_denial_and_a_fresh_login_withdraw_transfer_names() {
    for denied in [false, true] {
        let (transfer, mut old, mut world) = bound_roster();
        if denied {
            world
                .lifecycle
                .finish(None, std::time::Instant::now())
                .unwrap();
            testing::run(|out| old.tick(std::time::Instant::now(), &mut world, out))
                .result
                .unwrap();
        } else {
            old.connection_ended(&mut world);
        }
        let mut next = Guilds::new(transfer);
        testing::run(|out| next.admitted(&mut arrival(), out))
            .result
            .unwrap();
        assert_eq!(next.members, None);
    }
    let (_old_login, _, _) = bound_roster();
    let mut fresh = Guilds::new(RosterTransfer::default());
    testing::run(|out| fresh.admitted(&mut arrival(), out))
        .result
        .unwrap();
    assert_eq!(fresh.members, None);
}

#[test]
fn names_follow_the_player_into_the_instance_the_server_picks() {
    for (approved, kept) in [((2, 9), true), ((2, 3), false)] {
        let (transfer, mut old, mut world) = bound_roster();
        world
            .lifecycle
            .finish(Some(approved), Instant::now())
            .unwrap();
        old.connection_ended(&mut world);
        let mut next = Guilds::new(transfer);
        let mut world = arrival();
        *world.zone = (2, 9);
        testing::run(|out| next.admitted(&mut world, out))
            .result
            .unwrap();
        assert_eq!(next.members.is_some(), kept, "{approved:?}");
    }
}

#[test]
fn an_approved_departure_keeps_names_but_never_invitations_or_rank_authority() {
    let (transfer, mut old, mut world) = bound_roster();
    old.follow(&Message::Event(WorldEvent::Guild(GuildUpdate::Invite {
        inviter: "Leader".into(),
        guild_id: 3,
        rank: GuildRank::Officer,
    })));
    world
        .lifecycle
        .finish(Some((2, 3)), std::time::Instant::now())
        .unwrap();
    old.connection_ended(&mut world);
    let mut next = Guilds::new(transfer);
    let mut world = arrival();
    let rank = world.player.as_ref().unwrap().listing.guild_rank;
    testing::run(|out| next.admitted(&mut world, out))
        .result
        .unwrap();
    assert_eq!(next.members, Some(vec!["Tester".into(), "Member".into()]));
    assert_eq!(next.invitations, Vec::<Invitation>::new());
    assert_eq!(world.player.as_ref().unwrap().listing.guild_rank, rank);
    // Submission is not evidence of a removal, demotion or new leader.
    let before = next.members.clone();
    for command in [
        ClientCommand::Guild(Stamp::now(6).on(GuildCommand::Remove {
            name: "member".into(),
        })),
        ClientCommand::Guild(Stamp::now(6).on(GuildCommand::Demote {
            name: "member".into(),
        })),
        ClientCommand::Guild(Stamp::now(6).on(GuildCommand::MakeLeader {
            name: "member".into(),
        })),
    ] {
        let outcome = testing::run(|out| next.handle(&command, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent.len(), 1);
        assert_eq!(refusal(&outcome.events), None);
        assert_eq!(next.members, before);
        assert_eq!(world.player.as_ref().unwrap().listing.guild_rank, rank);
    }
}

#[test]
fn a_fresh_admission_list_replaces_inherited_names_and_is_published_once() {
    let (transfer, _, _) = bound_roster();
    let mut next = Guilds::new(transfer);
    let mut world = arrival();
    next.admit(&members(&["Replacement"]), &mut world, Instant::now())
        .unwrap();
    let outcome = testing::run(|out| next.admitted(&mut world, out));
    outcome.result.unwrap();
    assert_eq!(next.members, Some(vec!["Replacement".into()]));
    assert_eq!(
        outcome
            .events
            .iter()
            .filter(|event| matches!(
                event,
                super::super::ClientEvent::World(WorldEvent::Guild(GuildUpdate::Members(_)))
            ))
            .count(),
        1
    );
}

#[test]
fn admission_deltas_follow_inheritance_without_inventing_a_full_list() {
    for inherited in [false, true] {
        let transfer = if inherited {
            bound_roster().0
        } else {
            RosterTransfer::default()
        };
        let mut next = Guilds::new(transfer);
        let mut world = arrival();
        next.admit(
            &Message::Event(WorldEvent::Guild(GuildUpdate::MemberRemoved {
                guild_id: 3,
                name: "Member".into(),
            })),
            &mut world,
            Instant::now(),
        )
        .unwrap();
        testing::run(|out| next.admitted(&mut world, out))
            .result
            .unwrap();
        assert_eq!(next.members, inherited.then(|| vec!["Tester".into()]));
    }
}

#[test]
fn received_membership_boundaries_and_deltas_remain_authoritative() {
    for update in [
        GuildUpdate::Disbanded { guild_id: 3 },
        GuildUpdate::MemberRemoved {
            guild_id: 3,
            name: "Tester".into(),
        },
    ] {
        let (transfer, mut feature, mut world) = bound_roster();
        testing::run(|out| {
            feature.observe(&Message::Event(WorldEvent::Guild(update)), &mut world, out)
        })
        .result
        .unwrap();
        assert_eq!(feature.members, None);
        let mut next = Guilds::new(transfer);
        testing::run(|out| next.admitted(&mut arrival(), out))
            .result
            .unwrap();
        assert_eq!(next.members, None);
    }
    let (_, mut feature, mut world) = bound_roster();
    let foreign = Message::Event(WorldEvent::Guild(GuildUpdate::MemberRemoved {
        guild_id: 9,
        name: "Member".into(),
    }));
    testing::run(|out| feature.observe(&foreign, &mut world, out))
        .result
        .unwrap();
    assert_eq!(
        feature.members,
        Some(vec!["Tester".into(), "Member".into()])
    );
    let renamed = Message::Event(WorldEvent::Guild(GuildUpdate::MemberRenamed {
        guild_id: 3,
        old_name: "Member".into(),
        new_name: "Renamed".into(),
    }));
    testing::run(|out| feature.observe(&renamed, &mut world, out))
        .result
        .unwrap();
    assert_eq!(feature.member("renamed").unwrap(), "Renamed");
    assert!(feature.member("Member").is_err());
    let mut player = testing::player(7);
    player.listing.guild = Some(4);
    world.player.admit(player);
    let outcome = testing::run(|out| {
        feature.handle(
            &ClientCommand::Guild(Stamp::now(5).on(GuildCommand::Remove {
                name: "Renamed".into(),
            })),
            &mut world,
            out,
        )
    });
    outcome.result.unwrap();
    assert_eq!(outcome.sent, []);
    assert_eq!(feature.members, None);
}

#[test]
fn an_invitation_is_answered_once_with_what_it_offered() {
    let mut feature = Guilds::default();
    let mut world = guild_world(None);
    let answer = |inviter: &str, answer| {
        ClientCommand::Guild(Stamp::now(5).on(GuildCommand::AnswerInvite {
            inviter: inviter.into(),
            answer,
        }))
    };
    let outcome = testing::run(|out| {
        feature.handle(&answer("Inviter", InviteAnswer::Accept), &mut world, out)
    });
    outcome.result.unwrap();
    assert_eq!(outcome.sent, []);
    assert_eq!(
        refusal(&outcome.events).as_deref(),
        Some("No guild invitation from them is waiting for an answer.")
    );
    let invite = Message::Event(WorldEvent::Guild(GuildUpdate::Invite {
        inviter: "Inviter".into(),
        guild_id: 3,
        rank: GuildRank::Member,
    }));
    testing::run(|out| feature.observe(&invite, &mut world, out))
        .result
        .unwrap();
    let other = Message::Event(WorldEvent::Guild(GuildUpdate::Invite {
        inviter: "Second".into(),
        guild_id: 4,
        rank: GuildRank::Officer,
    }));
    testing::run(|out| feature.observe(&other, &mut world, out))
        .result
        .unwrap();
    // Each invitation is answered by its inviter, with what it offered.
    let outcome =
        testing::run(|out| feature.handle(&answer("Second", InviteAnswer::Busy), &mut world, out));
    outcome.result.unwrap();
    assert_eq!(
        outcome.sent,
        [guild::titanium_answer_invite(
            "Second",
            "Tester",
            4,
            GuildRank::Officer,
            InviteAnswer::Busy
        )
        .unwrap()]
    );
    let outcome = testing::run(|out| {
        feature.handle(&answer("Inviter", InviteAnswer::Decline), &mut world, out)
    });
    outcome.result.unwrap();
    assert_eq!(
        outcome.sent,
        [guild::titanium_answer_invite(
            "Inviter",
            "Tester",
            3,
            GuildRank::Member,
            InviteAnswer::Decline
        )
        .unwrap()]
    );
    let outcome = testing::run(|out| {
        feature.handle(&answer("Inviter", InviteAnswer::Accept), &mut world, out)
    });
    outcome.result.unwrap();
    assert_eq!(outcome.sent, [], "a second answer must not go");
    // An invitation from the zone the player left is not answered.
    testing::run(|out| feature.observe(&invite, &mut world, out))
        .result
        .unwrap();
    feature.connection_ended(&mut world);
    let outcome = testing::run(|out| {
        feature.handle(&answer("Inviter", InviteAnswer::Accept), &mut world, out)
    });
    outcome.result.unwrap();
    assert_eq!(outcome.sent, [], "an old zone's invitation must not go");
}

#[test]
fn management_names_members_as_the_list_spells_them() {
    let mut feature = Guilds::default();
    let mut world = guild_world(Some(3));
    let remove = |name: &str| {
        ClientCommand::Guild(Stamp::now(5).on(GuildCommand::Remove { name: name.into() }))
    };
    let outcome = testing::run(|out| feature.handle(&remove("member"), &mut world, out));
    outcome.result.unwrap();
    assert_eq!(
        refusal(&outcome.events).as_deref(),
        Some("Wait for your guild's member list.")
    );
    feature
        .admit(&members(&["Member", "Other"]), &mut world, Instant::now())
        .unwrap();
    testing::run(|out| feature.admitted(&mut world, out))
        .result
        .unwrap();
    let outcome = testing::run(|out| feature.handle(&remove("member"), &mut world, out));
    outcome.result.unwrap();
    assert_eq!(
        outcome.sent,
        [guild::titanium_remove("Member", "Tester", 3).unwrap()]
    );
    let outcome = testing::run(|out| feature.handle(&remove("Nobody"), &mut world, out));
    outcome.result.unwrap();
    assert_eq!(outcome.sent, []);
    let removed = Message::Event(WorldEvent::Guild(GuildUpdate::MemberRemoved {
        guild_id: 3,
        name: "Other".into(),
    }));
    testing::run(|out| feature.observe(&removed, &mut world, out))
        .result
        .unwrap();
    let demote = ClientCommand::Guild(Stamp::now(5).on(GuildCommand::Demote {
        name: "Other".into(),
    }));
    let outcome = testing::run(|out| feature.handle(&demote, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(outcome.sent, []);
    let leader = ClientCommand::Guild(Stamp::now(5).on(GuildCommand::MakeLeader {
        name: "MEMBER".into(),
    }));
    let outcome = testing::run(|out| feature.handle(&leader, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(
        outcome.sent,
        [guild::titanium_make_leader("Tester", "Member").unwrap()]
    );
}

#[test]
fn guild_requests_need_a_guild_and_the_motd_question_names_it() {
    let mut feature = Guilds::default();
    let mut world = guild_world(None);
    let ask = ClientCommand::Guild(Stamp::now(5).on(GuildCommand::RequestMotd));
    let outcome = testing::run(|out| feature.handle(&ask, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(outcome.sent, []);
    assert!(outcome.events.iter().any(|event| matches!(
        event,
        crate::client::ClientEvent::World(WorldEvent::GuildAnswer(Admitted {
            event: GuildAnswer::Refused {
                string_id: Some(NO_GUILD),
                ..
            },
            ..
        }))
    )));
    for command in [
        ClientCommand::Guild(Stamp::now(5).on(GuildCommand::Invite {
            name: "Friend".into(),
            officer: false,
        })),
        ClientCommand::Guild(Stamp::now(5).on(GuildCommand::SetMotd {
            motd: "Hello".into(),
        })),
    ] {
        let outcome = testing::run(|out| feature.handle(&command, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent, []);
        assert_eq!(
            refusal(&outcome.events).as_deref(),
            Some("You are not in a guild.")
        );
    }
    let mut world = guild_world(Some(3));
    let outcome = testing::run(|out| feature.handle(&ask, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(
        outcome.sent,
        [guild::titanium_get_motd(3, "Tester").unwrap()]
    );
    let invite = ClientCommand::Guild(Stamp::now(5).on(GuildCommand::Invite {
        name: " Friend ".into(),
        officer: true,
    }));
    let outcome = testing::run(|out| feature.handle(&invite, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(
        outcome.sent,
        [guild::titanium_invite("Friend", "Tester", 3, GuildRank::Officer).unwrap()]
    );
    let motd = ClientCommand::Guild(Stamp::now(5).on(GuildCommand::SetMotd {
        motd: "x".repeat(600),
    }));
    let outcome = testing::run(|out| feature.handle(&motd, &mut world, out));
    outcome.result.unwrap();
    // The program sends a message of 512 bytes or more as an empty one.
    assert_eq!(
        outcome.sent,
        [guild::titanium_set_motd("Tester", "").unwrap()]
    );
    let motd = ClientCommand::Guild(Stamp::now(5).on(GuildCommand::SetMotd {
        motd: "line\nbreak".into(),
    }));
    let outcome = testing::run(|out| feature.handle(&motd, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(
        refusal(&outcome.events).as_deref(),
        Some("That guild request cannot be sent.")
    );
}

#[test]
fn public_note_uses_current_guild_rank_and_canonical_member_without_fabricating_a_reply() {
    let mut feature = Guilds::new(RosterTransfer::default());
    let mut world = guild_world(Some(3));
    testing::run(|out| feature.observe(&members(&["Tester", "Friend"]), &mut world, out))
        .result
        .unwrap();
    let ask = |guild_id, name: &str| GuildCommand::SetPublicNote {
        guild_id,
        name: name.into(),
        note: "hello".into(),
    };
    assert!(feature.request(&ask(3, "friend"), &world).is_err());
    let mut officer = world.player.as_ref().unwrap().clone();
    officer.listing.guild_rank = Some(GuildRank::Officer);
    world.player.admit(officer);
    assert!(feature.request(&ask(4, "friend"), &world).is_err());
    assert!(feature.request(&ask(3, "missing"), &world).is_err());
    assert!(
        matches!(feature.request(&ask(3,"friend"),&world),Ok(Request::GuildPublicNote {guild_id:3, name,note}) if name=="Friend" && note=="hello")
    );
}

#[test]
fn war_goes_at_any_rank_and_peace_only_from_the_leader_where_the_server_takes_them() {
    let war = |name: &str| GuildCommand::DeclareWar {
        name: name.into(),
        days: 3,
    };
    let peace = || GuildCommand::MakePeace {
        name: " Leader ".into(),
    };
    let stock = Guilds::new(RosterTransfer::default());
    assert!(!stock
        .capabilities()
        .contains(&crate::world::Capability::GuildWars));
    assert!(!stock.owns(&ClientCommand::Guild(Stamp::now(5).on(war("Leader")))));

    let mut feature = Guilds::with_wars(RosterTransfer::default());
    assert!(feature
        .capabilities()
        .contains(&crate::world::Capability::GuildWars));
    assert!(feature.owns(&ClientCommand::Guild(Stamp::now(5).on(peace()))));
    assert!(feature.request(&war("Leader"), &guild_world(None)).is_err());
    let mut world = guild_world(Some(3));
    assert_eq!(
        feature.request(&war("  "), &world),
        Err(("Name the other guild's leader.", None))
    );
    assert_eq!(
        feature.request(&war("Leader"), &world),
        Ok(Request::GuildWar {
            name: "Leader".into(),
            guild_id: 3,
            days: 3
        })
    );
    assert_eq!(
        feature.request(&peace(), &world),
        Err((
            "Only your guild's leader can offer peace.",
            Some(PEACE_NOT_LEADER)
        ))
    );
    let mut leader = world.player.as_ref().unwrap().clone();
    leader.listing.guild_rank = Some(GuildRank::Leader);
    world.player.admit(leader);
    assert_eq!(
        feature.request(&peace(), &world),
        Ok(Request::GuildPeace {
            name: "Leader".into(),
            guild_id: 3
        })
    );
}

#[test]
fn only_the_leader_disbands_their_own_guild() {
    let disband = GuildCommand::Disband;
    let mut feature = Guilds::new(RosterTransfer::default());
    assert!(feature.owns(&ClientCommand::Guild(
        Stamp::now(5).on(GuildCommand::Disband)
    )));
    assert_eq!(
        feature.request(&disband, &guild_world(None)),
        Err(("You are not in a guild.", None))
    );
    let mut world = guild_world(Some(3));
    for rank in [GuildRank::Member, GuildRank::Officer] {
        let mut player = world.player.as_ref().unwrap().clone();
        player.listing.guild_rank = Some(rank);
        world.player.admit(player);
        assert_eq!(
            feature.request(&disband, &world),
            Err((
                "Only your guild's leader can disband it.",
                Some(DISBAND_NOT_LEADER)
            )),
            "{rank:?}"
        );
    }
    let mut leader = world.player.as_ref().unwrap().clone();
    leader.listing.guild_rank = Some(GuildRank::Leader);
    world.player.admit(leader);
    assert_eq!(
        feature.request(&disband, &world),
        Ok(Request::GuildDelete { guild_id: 3 })
    );
}

#[cfg(feature = "rof2")]
#[test]
fn a_rof2_player_invites_answers_and_disbands_in_the_longer_records_with_its_own_ranks() {
    use eq_network_game::rof2_guild::{self, DISBAND_OPCODE};
    let wire = &super::super::wire::Rof2;
    let mut feature = Guilds::new(RosterTransfer::default());
    let mut world = guild_world(Some(3));
    let send = |feature: &mut Guilds, world: &mut World, command: GuildCommand| {
        let command = ClientCommand::Guild(Stamp::now(5).on(command));
        testing::run_on(wire, |out| feature.handle(&command, world, out))
    };
    // A member's invitation is offered at RoF2's member rank, in the record
    // RoF2's server sizes at 136 bytes.
    let invite = GuildCommand::Invite {
        name: "Friend".into(),
        officer: false,
    };
    let outcome = send(&mut feature, &mut world, invite.clone());
    outcome.result.unwrap();
    assert_eq!(
        outcome.sent,
        [rof2_guild::invite("Friend", "Tester", 3, GuildRank::Member).unwrap()]
    );
    assert_eq!(outcome.sent[0].body.len(), 136);
    // An officer's rank goes out as RoF2's number for it (the server checks
    // who may offer it).
    let officer = GuildCommand::Invite {
        name: "Friend".into(),
        officer: true,
    };
    let mut leader = world.player.as_ref().unwrap().clone();
    leader.listing.guild_rank = Some(GuildRank::Leader);
    world.player.admit(leader);
    let outcome = send(&mut feature, &mut world, officer);
    outcome.result.unwrap();
    assert_eq!(
        outcome.sent,
        [rof2_guild::invite("Friend", "Tester", 3, GuildRank::Officer).unwrap()]
    );
    assert_ne!(
        outcome.sent[0].body,
        rof2_guild::invite("Friend", "Tester", 3, GuildRank::Member)
            .unwrap()
            .body
    );
    // The leader disbands; the encoder keeps the guild's number.
    let outcome = send(&mut feature, &mut world, GuildCommand::Disband);
    outcome.result.unwrap();
    assert_eq!(outcome.sent, [rof2_guild::delete(3, "Tester").unwrap()]);
    assert_ne!(outcome.sent[0].opcode, DISBAND_OPCODE);
}
