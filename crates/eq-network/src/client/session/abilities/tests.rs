use super::super::{feature::testing, targeting::Target};
use super::*;
use eq_network_game::{
    bind_wound::BindWoundEnd,
    inventory::{Inventory, InventorySlot, InventoryUpdate},
    world::Position,
    GameDialect,
};
use std::time::Duration;

/// An admitted warrior (7) with kick and taunt, beside an NPC (42), with
/// another (43) twenty units away.
fn warrior() -> World {
    let mut world = World::new(5);
    let mut player = testing::player(7);
    let mut skills = vec![0; 100];
    skills[30] = 25;
    skills[73] = 10;
    player.skills = Some(skills);
    player.race = 1;
    world.player.admit(player);
    *world.own_spawn = Some(7);
    world.spawns.insert(testing::spawn(42, SpawnKind::Npc));
    let mut far = testing::spawn(43, SpawnKind::Npc);
    far.position = Position {
        x: 20.0,
        ..Position::default()
    };
    world.spawns.insert(far);
    world
}

/// The warrior with a bandage in the bag in their first pack slot, beside
/// one player (46) ten units away and another (47) sixteen units away,
/// past the program's 15 though inside the server's 20.
fn bandager() -> World {
    let mut world = warrior();
    let mut bag = testing::item(22);
    bag.bag_slots = 8;
    let mut bandage = testing::item(251);
    bandage.rules.item_type = bind_wound::BANDAGE;
    let mut inventory = Inventory::default();
    inventory.apply(InventoryUpdate::Snapshot(vec![bag, bandage]));
    *world.inventory = inventory.into();
    for (id, x) in [(46, 10.0), (47, 16.0)] {
        let mut player = testing::spawn(id, SpawnKind::Player);
        player.position = Position {
            x,
            ..Position::default()
        };
        world.spawns.insert(player);
    }
    world
}

/// The official string and its arguments of each refusal.
fn official(events: &[ClientEvent]) -> Vec<(Option<u32>, Vec<String>)> {
    events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::World(WorldEvent::AbilityAnswer(Admitted {
                event:
                    AbilityAnswer::Refused {
                        string_id,
                        arguments,
                        ..
                    },
                ..
            })) => Some((*string_id, arguments.clone())),
            _ => None,
        })
        .collect()
}

fn refused(events: &[ClientEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::World(WorldEvent::AbilityAnswer(Admitted {
                event: AbilityAnswer::Refused { reason, .. },
                ..
            })) => Some(reason.clone()),
            _ => None,
        })
        .collect()
}

fn try_ability(
    abilities: &mut Abilities,
    world: &mut World,
    ability: Ability,
    now: Instant,
) -> testing::Outcome<Result<()>> {
    testing::run(|out| {
        out.now = now;
        abilities.use_ability((5, ability), world, out, now)
    })
}

#[test]
fn an_ability_the_server_type_does_not_list_is_refused_and_the_host_hears_the_list() {
    const LISTED: [Ability; 2] = [Ability::Kick, Ability::Taunt];
    let mut abilities = Abilities::new(&LISTED, BandageStock::Unwatched);
    let mut world = warrior();
    let outcome = testing::run(|out| abilities.admitted(&mut world, out));
    assert!(matches!(
        &outcome.events[..],
        [ClientEvent::World(WorldEvent::AbilitiesOffered(offered))] if offered == &LISTED
    ));
    // Anyone could fish, but this server type does not list it.
    let outcome = try_ability(&mut abilities, &mut world, Ability::Fishing, Instant::now());
    assert!(outcome.sent.is_empty(), "sent {:?}", outcome.sent);
    assert_eq!(refused(&outcome.events), ["Not available on this server"]);
}

/// The Titanium press lies the player down, then sends the program's
/// 12 bytes; a press while lying sends the request alone (read R19 a).
#[test]
fn titanium_feign_death_lies_down_first_then_feigns() {
    let mut abilities = Abilities::new(&Ability::ALL, BandageStock::Unwatched);
    let mut world = warrior();
    world.player.corrected().unwrap().skills.as_mut().unwrap()[25] = 50;
    let now = Instant::now();
    let outcome = try_ability(&mut abilities, &mut world, Ability::FeignDeath, now);
    outcome.result.unwrap();
    assert_eq!(
        outcome.sent,
        [
            eq_network_game::feign::titanium_posture(7).unwrap(),
            eq_network_game::feign::titanium_request(7).unwrap(),
        ]
    );
    assert_eq!(world.posture.current(), Some(PostureState::Lying));
    // The host hears the press after the request, and turns its auto
    // attack off on it.
    assert!(matches!(
        outcome.events[..],
        [
            ClientEvent::World(WorldEvent::Posture {
                posture: PostureState::Lying,
                ..
            }),
            ClientEvent::World(WorldEvent::AbilityAnswer(Admitted {
                event: AbilityAnswer::Used {
                    ability: Ability::FeignDeath,
                    ..
                },
                ..
            }))
        ]
    ));
    let later = now + Duration::from_secs(11);
    let outcome = try_ability(&mut abilities, &mut world, Ability::FeignDeath, later);
    outcome.result.unwrap();
    assert_eq!(
        outcome.sent,
        [eq_network_game::feign::titanium_request(7).unwrap()]
    );
}

/// Feigning standing (6.454) sends the request alone and leaves the
/// player standing; the next stand is owed to the server.
#[test]
fn a_player_who_feigns_standing_sends_no_lying_posture() {
    let mut abilities = Abilities::new(&Ability::ALL, BandageStock::Unwatched);
    let mut world = warrior();
    world.player.corrected().unwrap().skills.as_mut().unwrap()[25] = 50;
    let now = Instant::now();
    let mut motion = eq_network_game::movement::MotionSession::new(
        world.session_id(),
        7,
        eq_network_game::world::Position::default(),
        now,
    )
    .unwrap();
    motion
        .set_options(
            eq_network_game::movement::MovementOptions {
                posture: eq_network_game::movement::PostureOptions {
                    feign_standing: true,
                    ..Default::default()
                },
                ..Default::default()
            },
            now,
        )
        .unwrap();
    world.body.admit(motion);
    let outcome = try_ability(&mut abilities, &mut world, Ability::FeignDeath, now);
    outcome.result.unwrap();
    assert_eq!(
        outcome.sent,
        [eq_network_game::feign::titanium_request(7).unwrap()]
    );
    assert_ne!(world.posture.current(), Some(PostureState::Lying));
    assert!(world.posture.stand_owed() && world.posture.feign_held());
    // The host hears the feign is held (6.599), then the press.
    assert!(matches!(
        outcome.events[..],
        [
            ClientEvent::World(WorldEvent::FeignHeld(true)),
            ClientEvent::World(WorldEvent::AbilityAnswer(Admitted {
                event: AbilityAnswer::Used {
                    ability: Ability::FeignDeath,
                    ..
                },
                ..
            }))
        ]
    ));
}

#[test]
fn a_strike_needs_the_skill_and_a_target_in_reach() {
    let mut abilities = Abilities::new(&Ability::ALL, BandageStock::Unwatched);
    let mut world = warrior();
    let now = Instant::now();
    let outcome = try_ability(&mut abilities, &mut world, Ability::Kick, now);
    assert!(
        outcome.sent.is_empty(),
        "no target, sent {:?}",
        outcome.sent
    );
    assert_eq!(refused(&outcome.events), ["Select a target for that first"]);
    *world.target = super::super::targeting::Target::from(43);
    let outcome = try_ability(&mut abilities, &mut world, Ability::Kick, now);
    assert_eq!(refused(&outcome.events), ["Your target is out of reach"]);
    let outcome = try_ability(&mut abilities, &mut world, Ability::Bash, now);
    assert_eq!(refused(&outcome.events), ["You do not have that ability"]);
    *world.target = super::super::targeting::Target::from(42);
    let outcome = try_ability(&mut abilities, &mut world, Ability::Kick, now);
    assert_eq!(outcome.sent, [Ability::Kick.encode(42).unwrap()]);
    assert!(matches!(
        outcome.events[..],
        [ClientEvent::World(WorldEvent::AbilityAnswer(Admitted {
            event: AbilityAnswer::Used {
                ability: Ability::Kick,
                ..
            },
            ..
        }))]
    ));
}

#[test]
fn reach_counts_the_players_size_and_taunt_wants_an_npc() {
    let now = Instant::now();
    let at = |x| Position {
        x,
        ..Position::default()
    };
    // A human counts as size 6: twelve units of reach against a size 6
    // creature, where a gnome, counted small, has sixteen.
    let mut world = warrior();
    let mut near = testing::spawn(45, SpawnKind::Npc);
    near.position = at(13.0);
    near.size = 6.0;
    world.spawns.insert(near);
    *world.target = super::super::targeting::Target::from(45);
    let outcome = try_ability(
        &mut Abilities::new(&Ability::ALL, BandageStock::Unwatched),
        &mut world,
        Ability::Kick,
        now,
    );
    assert_eq!(refused(&outcome.events), ["Your target is out of reach"]);
    world.player.corrected().unwrap().race = 12;
    let outcome = try_ability(
        &mut Abilities::new(&Ability::ALL, BandageStock::Unwatched),
        &mut world,
        Ability::Kick,
        now,
    );
    assert_eq!(outcome.sent, [Ability::Kick.encode(45).unwrap()]);
    // Taunt reaches past melee range, but never another player.
    *world.target = super::super::targeting::Target::from(43);
    let outcome = try_ability(
        &mut Abilities::new(&Ability::ALL, BandageStock::Unwatched),
        &mut world,
        Ability::Taunt,
        now,
    );
    assert_eq!(outcome.sent, [Ability::Taunt.encode(43).unwrap()]);
    world.spawns.insert(testing::spawn(46, SpawnKind::Player));
    *world.target = super::super::targeting::Target::from(46);
    let outcome = try_ability(
        &mut Abilities::new(&Ability::ALL, BandageStock::Unwatched),
        &mut world,
        Ability::Taunt,
        now,
    );
    assert_eq!(
        refused(&outcome.events),
        ["You cannot use that on your target"]
    );
    let outcome = try_ability(
        &mut Abilities::new(&Ability::ALL, BandageStock::Unwatched),
        &mut world,
        Ability::Kick,
        now,
    );
    assert_eq!(outcome.sent, [Ability::Kick.encode(46).unwrap()]);
}

#[test]
fn bandaging_needs_a_bandage_and_another_player_close_by() {
    let now = Instant::now();
    // Without a bandage the server would answer as if the player moved.
    let outcome = try_ability(
        &mut Abilities::new(&Ability::ALL, BandageStock::Unwatched),
        &mut warrior(),
        Ability::BindWound,
        now,
    );
    assert!(outcome.sent.is_empty(), "sent {:?}", outcome.sent);
    assert_eq!(
        official(&outcome.events),
        [(Some(strings::NO_BANDAGES), vec![])]
    );
    // With one and no target, the player bandages themselves.
    let mut world = bandager();
    let outcome = try_ability(
        &mut Abilities::new(&Ability::ALL, BandageStock::Unwatched),
        &mut world,
        Ability::BindWound,
        now,
    );
    assert_eq!(outcome.sent, [bind_wound::encode(7)]);
    assert!(matches!(
        &outcome.events[..],
        [
            ClientEvent::World(WorldEvent::AbilityAnswer(Admitted {
                event: AbilityAnswer::Used {
                    ability: Ability::BindWound,
                    ..
                },
                ..
            })),
            ClientEvent::World(WorldEvent::BindWound(BindWoundUpdate::Started {
                target: None
            })),
        ]
    ));
    // An NPC is not for bandaging, nor a player out of reach.
    *world.target = Target::from(42);
    let outcome = try_ability(
        &mut Abilities::new(&Ability::ALL, BandageStock::Unwatched),
        &mut world,
        Ability::BindWound,
        now,
    );
    assert_eq!(
        official(&outcome.events),
        [(Some(strings::NOT_A_PLAYER), vec![])]
    );
    *world.target = Target::from(47);
    let outcome = try_ability(
        &mut Abilities::new(&Ability::ALL, BandageStock::Unwatched),
        &mut world,
        Ability::BindWound,
        now,
    );
    assert!(outcome.sent.is_empty(), "sent {:?}", outcome.sent);
    // Titanium's bandage line takes the selected player's name.
    assert_eq!(
        official(&outcome.events),
        [(Some(420), vec!["Spawn 47".to_owned()])]
    );
    *world.target = Target::from(46);
    let outcome = try_ability(
        &mut Abilities::new(&Ability::ALL, BandageStock::Unwatched),
        &mut world,
        Ability::BindWound,
        now,
    );
    assert_eq!(outcome.sent, [bind_wound::encode(46)]);
    assert!(outcome.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::BindWound(BindWoundUpdate::Started {
            target: Some(name)
        })) if name == "Spawn 46"
    )));
}

#[test]
fn a_bandaging_holds_the_next_until_it_ends() {
    let mut abilities = Abilities::new(&Ability::ALL, BandageStock::Unwatched);
    let mut world = bandager();
    let now = Instant::now();
    try_ability(&mut abilities, &mut world, Ability::BindWound, now)
        .result
        .unwrap();
    let outcome = try_ability(&mut abilities, &mut world, Ability::BindWound, now);
    assert!(outcome.sent.is_empty(), "sent {:?}", outcome.sent);
    assert_eq!(refused(&outcome.events), ["You are bandaging already"]);
    // The server's answer that it ended leaves the button's own time
    // running, as the official client does.
    let ended = Message::Event(WorldEvent::BindWound(BindWoundUpdate::Ended(
        BindWoundEnd::YouMoved,
    )));
    testing::run(|out| abilities.observe(&ended, &mut world, out))
        .result
        .unwrap();
    let outcome = try_ability(&mut abilities, &mut world, Ability::BindWound, now);
    assert_eq!(refused(&outcome.events), ["You are bandaging already"]);
    let reuse = Ability::BindWound.reuse(GameDialect::Titanium);
    let outcome = try_ability(&mut abilities, &mut world, Ability::BindWound, now + reuse);
    assert_eq!(outcome.sent, [bind_wound::encode(7)]);
}

fn reply_to_bandage(
    abilities: &mut Abilities,
    world: &mut World,
    update: BindWoundUpdate,
) -> testing::Outcome<Result<()>> {
    let message = Message::Event(WorldEvent::BindWound(update));
    testing::run(|out| abilities.observe(&message, world, out))
}

#[test]
fn titanium_bandages_then_kneels_and_stands_once_on_each_terminal_reply() {
    use eq_network_game::command::{titanium_posture, Posture};
    let kneel = testing::bandage_kneel();
    assert_eq!(kneel.opcode, 0x7c32);
    assert_eq!(kneel.body, [7, 0, 14, 0, 105, 0, 0, 0]);
    for ending in [
        BindWoundUpdate::Ended(BindWoundEnd::Complete),
        BindWoundUpdate::Ended(BindWoundEnd::Died),
        BindWoundUpdate::Ended(BindWoundEnd::Left),
        BindWoundUpdate::Ended(BindWoundEnd::TheyMoved),
        BindWoundUpdate::Ended(BindWoundEnd::YouMoved),
        BindWoundUpdate::Released,
    ] {
        let mut abilities = Abilities::new(&Ability::ALL, BandageStock::Unwatched);
        let mut world = bandager();
        world.posture.observed(PostureState::Standing);
        *world.target = Target::from(46);
        let now = Instant::now();
        let start = try_ability(&mut abilities, &mut world, Ability::BindWound, now);
        start.result.unwrap();
        assert_eq!(start.sent, [bind_wound::encode(46), kneel.clone()]);
        assert!(start.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::Posture {
                spawn_id: 7,
                posture: PostureState::Bandaging
            })
        )));
        // A repeated appearance gives no new reason for the kneel.
        world.posture.observed(PostureState::from(105));
        for update in [BindWoundUpdate::Bandaged, BindWoundUpdate::Unlocked] {
            let still = reply_to_bandage(&mut abilities, &mut world, update);
            still.result.unwrap();
            assert_eq!(still.sent, []);
            assert_eq!(world.posture.current(), Some(PostureState::Bandaging));
        }
        let result = reply_to_bandage(&mut abilities, &mut world, ending.clone());
        result.result.unwrap();
        assert_eq!(
            result.sent,
            [titanium_posture(7, Posture::Standing).unwrap()]
        );
        assert_eq!(world.posture.current(), Some(PostureState::Standing));
        let repeat = reply_to_bandage(&mut abilities, &mut world, ending);
        repeat.result.unwrap();
        assert_eq!(repeat.sent, []);
    }
}

#[test]
fn a_seated_bandager_stays_seated_with_other_posture_departures() {
    use eq_network_game::movement::{MotionSession, MovementOptions, PostureOptions};
    for (feign_standing, stay_seated_when_hit) in
        [(false, false), (true, false), (false, true), (true, true)]
    {
        for target in [7, 46] {
            let now = Instant::now();
            let mut world = bandager();
            let mut motion = MotionSession::new(5, 7, Position::default(), now).unwrap();
            motion
                .set_options(
                    MovementOptions {
                        posture: PostureOptions {
                            feign_standing,
                            stay_seated_when_hit,
                        },
                        ..MovementOptions::default()
                    },
                    now,
                )
                .unwrap();
            world.body.admit(motion);
            world.posture.observed(PostureState::Sitting);
            *world.target = Target::from(target);
            let mut abilities = Abilities::new(&Ability::ALL, BandageStock::Unwatched);
            let start = try_ability(&mut abilities, &mut world, Ability::BindWound, now);
            start.result.unwrap();
            assert_eq!(start.sent, [bind_wound::encode(target)]);
            assert!(abilities.waiting(Ability::BindWound, now));
            let end = reply_to_bandage(&mut abilities, &mut world, BindWoundUpdate::Released);
            end.result.unwrap();
            assert_eq!(end.sent, []);
            assert_eq!(world.posture.current(), Some(PostureState::Sitting));
        }
    }
}

#[test]
fn a_bandage_kneel_survives_damage_and_expires_after_twelve_seconds() {
    use eq_network_game::command::{titanium_posture, Posture};
    let mut world = bandager();
    world.posture.observed(PostureState::Standing);
    let now = Instant::now();
    let mut abilities = Abilities::new(&Ability::ALL, BandageStock::Unwatched);
    let start = try_ability(&mut abilities, &mut world, Ability::BindWound, now);
    start.result.unwrap();
    assert_eq!(
        start.sent,
        [bind_wound::encode(7), testing::bandage_kneel()]
    );
    let still = testing::run(|out| {
        super::super::posture::stand_for_own_damage(1, &mut world, out)?;
        abilities.tick(now + Duration::from_millis(11_999), &mut world, out)
    });
    still.result.unwrap();
    assert_eq!(still.sent, []);
    assert_eq!(world.posture.current(), Some(PostureState::Bandaging));
    let end = testing::run(|out| abilities.tick(now + Duration::from_secs(12), &mut world, out));
    end.result.unwrap();
    assert_eq!(end.sent, [titanium_posture(7, Posture::Standing).unwrap()]);
    let late = reply_to_bandage(&mut abilities, &mut world, BindWoundUpdate::Released);
    late.result.unwrap();
    assert_eq!(late.sent, []);
}

#[test]
fn a_bandage_reply_does_not_stand_a_new_posture_or_another_player() {
    for replaced in [false, true] {
        let mut abilities = Abilities::new(&Ability::ALL, BandageStock::Unwatched);
        let mut world = bandager();
        world.posture.observed(PostureState::Standing);
        let start = try_ability(
            &mut abilities,
            &mut world,
            Ability::BindWound,
            Instant::now(),
        );
        start.result.unwrap();
        if replaced {
            *world.own_spawn = Some(46);
        } else {
            world.posture.observed(PostureState::Sitting);
            world.posture.observed(PostureState::Looting);
        }
        assert!(abilities.bandages.check().is_err());
        let end = reply_to_bandage(&mut abilities, &mut world, BindWoundUpdate::Released);
        end.result.unwrap();
        assert_eq!(end.sent, []);
        assert_eq!(abilities.bandages.check().is_err(), replaced);
    }
}

#[test]
fn self_bandage_waits_eleven_seconds_after_a_terminal_reply() {
    let now = Instant::now();
    let mut world = bandager();
    *world.admitted = Some(now);
    world
        .posture
        .observed(eq_network_game::world::PostureState::Standing);
    *world.target = Target::from(7);
    let mut abilities = Abilities::new(&Ability::ALL, BandageStock::Followed);
    let attempt = try_ability(&mut abilities, &mut world, Ability::BindWound, now);
    attempt.result.unwrap();
    assert_eq!(
        attempt.sent,
        [bind_wound::encode(7), testing::bandage_kneel()]
    );
    let stock = world.inventory.items().values().cloned().collect();
    let ended = BindWoundUpdate::Ended(BindWoundEnd::YouMoved);
    testing::run(|out| {
        let update = InventoryUpdate::Snapshot(stock);
        *world.inventory = {
            let mut inventory = (**world.inventory).clone();
            inventory.apply(update.clone());
            inventory.into()
        };
        abilities.observe(
            &Message::Event(WorldEvent::Inventory(update)),
            &mut world,
            out,
        )?;
        abilities.observe(
            &Message::Event(WorldEvent::BindWound(ended)),
            &mut world,
            out,
        )
    })
    .result
    .unwrap();

    let last_millisecond = now + Duration::from_millis(10_999);
    let too_soon = try_ability(
        &mut abilities,
        &mut world,
        Ability::BindWound,
        last_millisecond,
    );
    too_soon.result.unwrap();
    assert_eq!(too_soon.sent, []);
    assert_eq!(refused(&too_soon.events), ["You are bandaging already"]);
    let ready = now + Duration::from_secs(11);
    let again = try_ability(&mut abilities, &mut world, Ability::BindWound, ready);
    again.result.unwrap();
    assert_eq!(
        again.sent,
        [bind_wound::encode(7), testing::bandage_kneel()]
    );
}

#[test]
fn self_bandage_expiry_keeps_result_ownership_after_stock_recovers() {
    let now = Instant::now();
    let mut world = bandager();
    *world.admitted = Some(now);
    world.posture.observed(PostureState::Standing);
    *world.target = Target::from(7);
    let mut abilities = Abilities::new(&Ability::ALL, BandageStock::Followed);
    let attempt = try_ability(&mut abilities, &mut world, Ability::BindWound, now);
    attempt.result.unwrap();
    assert_eq!(
        attempt.sent,
        [bind_wound::encode(7), testing::bandage_kneel()]
    );

    let ready = now + Duration::from_secs(13);
    testing::run(|out| {
        let stock = InventoryUpdate::Snapshot(world.inventory.items().values().cloned().collect());
        abilities.observe(
            &Message::Event(WorldEvent::Inventory(stock)),
            &mut world,
            out,
        )?;
        abilities.tick(ready, &mut world, out)
    })
    .result
    .unwrap();
    let held = try_ability(&mut abilities, &mut world, Ability::BindWound, ready);
    held.result.unwrap();
    assert_eq!(held.sent, []);
    assert_eq!(
        refused(&held.events),
        ["No answer from the server about that bandage yet. Try again in a moment"]
    );

    testing::run(|out| {
        abilities.observe(
            &Message::Event(WorldEvent::BindWound(BindWoundUpdate::Released)),
            &mut world,
            out,
        )
    })
    .result
    .unwrap();
    let retry = try_ability(&mut abilities, &mut world, Ability::BindWound, ready);
    retry.result.unwrap();
    assert_eq!(
        retry.sent,
        [bind_wound::encode(7), testing::bandage_kneel()]
    );
}

#[test]
fn a_silent_move_of_possible_stock_cannot_authorize_self_bandaging() {
    let now = Instant::now();
    for spare in [false, true] {
        let mut world = bandager();
        *world.admitted = Some(now);
        world.posture.observed(PostureState::Standing);
        *world.target = Target::from(7);
        let mut inventory = (*world.inventory).clone();
        let mut original: Vec<_> = inventory.items().values().cloned().collect();
        if spare {
            let mut item = testing::item(24);
            item.rules.item_type = bind_wound::BANDAGE;
            original.push(item);
        }
        inventory.apply(InventoryUpdate::Snapshot(original.clone()));
        let moved = original
            .iter_mut()
            .find(|item| item.slot == InventorySlot(251))
            .unwrap();
        moved.slot = InventorySlot::CURSOR;
        inventory.apply(InventoryUpdate::Prediction(original));
        inventory.apply(InventoryUpdate::Settled);
        assert!(!inventory.predicted());
        *world.inventory = inventory.into();
        let mut abilities = Abilities::new(&Ability::ALL, BandageStock::Followed);
        let refused = try_ability(&mut abilities, &mut world, Ability::BindWound, now);
        assert_eq!(refused.sent, []);
        assert_eq!(official(&refused.events), [(None, vec![])]);
        assert!(refused.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::AbilityAnswer(Admitted { event: AbilityAnswer::Refused { reason, .. }, .. }))
                if reason == "Bandage stock is not current"
        )));
    }
}

#[test]
fn strikes_share_a_timer_and_other_abilities_keep_their_own() {
    let mut abilities = Abilities::new(&Ability::ALL, BandageStock::Unwatched);
    let mut world = warrior();
    *world.target = super::super::targeting::Target::from(42);
    let now = Instant::now();
    try_ability(&mut abilities, &mut world, Ability::Kick, now)
        .result
        .unwrap();
    let outcome = try_ability(&mut abilities, &mut world, Ability::Kick, now);
    assert!(outcome.sent.is_empty(), "sent {:?}", outcome.sent);
    assert_eq!(
        refused(&outcome.events),
        ["Ability recovery time not yet met."]
    );
    // Taunt waits on its own timer.
    let outcome = try_ability(&mut abilities, &mut world, Ability::Taunt, now);
    assert_eq!(outcome.sent, [Ability::Taunt.encode(42).unwrap()]);
    // The official client waits longer than the emulator's own timer.
    let emulator = now + Duration::from_secs(4);
    let outcome = try_ability(&mut abilities, &mut world, Ability::Kick, emulator);
    assert!(outcome.sent.is_empty(), "sent {:?}", outcome.sent);
    let outcome = try_ability(
        &mut abilities,
        &mut world,
        Ability::Kick,
        now + Ability::Kick.reuse(GameDialect::Titanium),
    );
    assert_eq!(outcome.sent.len(), 1);
    // A Barbarian bashes without the skill; an untargeted ability needs
    // no target.
    let mut world = warrior();
    world.player.corrected().unwrap().race = 2;
    *world.target = super::super::targeting::Target::from(42);
    let outcome = try_ability(
        &mut Abilities::new(&Ability::ALL, BandageStock::Unwatched),
        &mut world,
        Ability::Bash,
        now,
    );
    assert_eq!(outcome.sent, [Ability::Bash.encode(42).unwrap()]);
    let outcome = try_ability(
        &mut Abilities::new(&Ability::ALL, BandageStock::Unwatched),
        &mut world,
        Ability::Hide,
        now,
    );
    assert_eq!(refused(&outcome.events), ["You do not have that ability"]);
}

/// `EQEmu` ends sneaking on the request that begins it, so a second press is
/// that request again.
#[test]
fn titaniums_second_press_of_sneak_is_the_same_request() {
    let mut abilities = Abilities::new(&Ability::ALL, BandageStock::Unwatched);
    let mut world = warrior();
    world.player.corrected().unwrap().skills.as_mut().unwrap()[42] = 50;
    let now = Instant::now();
    let first = try_ability(&mut abilities, &mut world, Ability::Sneak, now).sent;
    assert_eq!(first.len(), 1);
    let success = Message::Event(WorldEvent::Appearance {
        spawn_id: 7,
        change: AppearanceChange::Sneaking(true),
    });
    abilities.admit(&success, &mut world, now).unwrap();
    let ready = now + Ability::Sneak.reuse(GameDialect::Titanium);
    let second = try_ability(&mut abilities, &mut world, Ability::Sneak, ready).sent;
    assert_eq!(second, first);
}

#[test]
fn standing_bandage_kneel_is_independent_of_other_posture_departures() {
    use eq_network_game::movement::{MotionSession, MovementOptions, PostureOptions};
    for (feign_standing, stay_seated_when_hit) in
        [(false, false), (true, false), (false, true), (true, true)]
    {
        for target in [7, 46] {
            let now = Instant::now();
            let mut world = bandager();
            let mut motion = MotionSession::new(5, 7, Position::default(), now).unwrap();
            motion
                .set_options(
                    MovementOptions {
                        posture: PostureOptions {
                            feign_standing,
                            stay_seated_when_hit,
                        },
                        ..MovementOptions::default()
                    },
                    now,
                )
                .unwrap();
            world.body.admit(motion);
            world.posture.observed(PostureState::Standing);
            *world.target = Target::from(target);
            let mut abilities = Abilities::new(&Ability::ALL, BandageStock::Unwatched);
            let start = try_ability(&mut abilities, &mut world, Ability::BindWound, now);
            start.result.unwrap();
            assert_eq!(
                start.sent,
                [bind_wound::encode(target), testing::bandage_kneel()]
            );
            assert_eq!(world.posture.current(), Some(PostureState::Bandaging));
            let end = reply_to_bandage(&mut abilities, &mut world, BindWoundUpdate::Released);
            end.result.unwrap();
            assert_eq!(
                end.sent,
                [eq_network_game::command::titanium_posture(
                    7,
                    eq_network_game::command::Posture::Standing
                )
                .unwrap()]
            );
        }
    }
}

fn received_zero_hider() -> World {
    let mut world = warrior();
    let player = world.player.corrected().unwrap();
    player.name = "Tester".into();
    player.class = Some(9);
    player.race = 11;
    player.titanium_profile_type = Some(0);
    player.skills = Some(vec![0; 100]);
    *world.admitted = Some(Instant::now());
    world.spawns.own_player(7);
    world
}

#[test]
fn zero_hide_does_not_bypass_the_existing_server_provider() {
    let mut world = received_zero_hider();
    let outcome = try_ability(
        &mut Abilities::new(&[], BandageStock::Unwatched),
        &mut world,
        Ability::Hide,
        Instant::now(),
    );
    outcome.result.unwrap();
    assert_eq!(
        outcome.sent,
        [] as [eq_network_game::command::EncodedCommand; 0]
    );
    assert_eq!(refused(&outcome.events), ["Not available on this server"]);
    let outcome = try_ability(
        &mut Abilities::new(&Ability::ALL, BandageStock::Unwatched),
        &mut world,
        Ability::Hide,
        Instant::now(),
    );
    outcome.result.unwrap();
    assert_eq!(outcome.sent.len(), 1);
    assert_eq!(outcome.sent[0].opcode, 0x4312);
}

struct FailedHide(usize);

impl super::super::feature::Sink for FailedHide {
    fn send(&mut self, packet: &eq_network_game::command::EncodedCommand) -> Result<()> {
        assert_eq!(packet.opcode, 0x4312);
        self.0 += 1;
        anyhow::bail!("synthetic Hide transport failure")
    }

    fn send_unreliable(&mut self, packet: &eq_network_game::command::EncodedCommand) -> Result<()> {
        self.send(packet)
    }

    fn last_received_seconds(&self) -> u64 {
        0
    }
}

#[test]
fn zero_hide_failed_wire_submission_never_publishes_used_or_starts_recovery() {
    let mut world = received_zero_hider();
    let mut abilities = Abilities::new(&Ability::ALL, BandageStock::Unwatched);
    let mut failure = FailedHide(0);
    let before = world.player.as_ref().unwrap().clone();
    let outcome = testing::run(|out| {
        let mut failed = Out {
            sink: &mut failure,
            log: &mut *out.log,
            wire: out.wire,
            sender: out.sender,
            now: out.now,
        };
        abilities.carry_out(
            &ClientCommand::Skill(Stamp::now(5).on(SkillCommand::Use {
                ability: Ability::Hide,
                target: None,
                in_liquid: false,
            })),
            &mut world,
            &mut failed,
        )
    });
    assert!(outcome.result.is_err());
    assert_eq!(failure.0, 1);
    assert_eq!(
        outcome.sent,
        [] as [eq_network_game::command::EncodedCommand; 0]
    );
    assert!(!outcome.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::AbilityAnswer(Admitted {
            event: AbilityAnswer::Used { .. },
            ..
        }))
    )));
    assert_eq!(abilities.ready, BTreeMap::new());
    assert_eq!(world.player.as_ref(), Some(&before));
}
