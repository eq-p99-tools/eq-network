use super::super::feature::testing;
use super::*;
use eq_network_game::command;
use eq_network_game::stamp::Stamp;
use std::time::Instant;
#[test]
fn the_player_stance_goes_out_and_is_reported_since_the_server_never_echoes_it() {
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    world.player.admit(testing::player(7));
    let mut stances = Stances;
    let sit = |spawn_id| {
        ClientCommand::Posture(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(PostureCommand::Set {
                spawn_id,
                posture: command::Posture::Sitting,
            }),
        )
    };
    let outcome = testing::run(|out| stances.handle(&sit(7), &mut world, out));
    outcome.result.unwrap();
    assert_eq!(
        outcome.sent,
        [command::titanium_posture(7, command::Posture::Sitting).unwrap()]
    );
    assert!(matches!(
        outcome.events[..],
        [ClientEvent::World(WorldEvent::Posture {
            spawn_id: 7,
            posture: PostureState::Sitting
        })]
    ));
    let outcome = testing::run(|out| stances.handle(&sit(8), &mut world, out));
    outcome.result.unwrap();
    assert!(
        outcome.sent.is_empty(),
        "expected nothing sent, got {:?}",
        outcome.sent
    );
}

/// The lying appearance goes out before a feign unless the player
/// already lies, when the program's posture setter sends nothing.
#[test]
fn the_feign_posture_goes_out_once_until_the_player_stands_again() {
    const EQMAC: &dyn super::super::wire::Wire = &super::super::wire::EqMac;
    let mut posture = OwnPosture::default();
    let outcome = testing::run_on(EQMAC, |out| posture.lie_for_feign(7, out));
    outcome.result.unwrap();
    assert_eq!(
        outcome.sent,
        [eq_network_game::abilities::eqmac::feign_posture(7).unwrap()]
    );
    assert_eq!(posture.current(), Some(PostureState::Lying));
    let outcome = testing::run_on(EQMAC, |out| posture.lie_for_feign(7, out));
    outcome.result.unwrap();
    assert!(outcome.sent.is_empty() && outcome.events.is_empty());
    posture.observed(PostureState::Standing);
    let outcome = testing::run_on(EQMAC, |out| posture.lie_for_feign(7, out));
    outcome.result.unwrap();
    assert_eq!(outcome.sent.len(), 1);
}

fn hit(target_id: u16, source_id: u16, outcome: DamageOutcome) -> Message {
    Message::Event(WorldEvent::Damage(Damage {
        target_id,
        source_id,
        kind: 231,
        spell_id: Some(5),
        outcome,
        push: None,
    }))
}

fn hit_world(posture: PostureState) -> World {
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    world.player.admit(testing::player(7));
    world
        .spawns
        .insert(testing::spawn(42, eq_network_game::world::SpawnKind::Npc));
    world.posture.observed(posture);
    world
}

/// Titanium's `OP_Damage` handler stands a sitter or a looter on any
/// record over 0 to them, whatever its type, and leaves a lying or
/// ducking player as they are (read R19 b and R19b 2).
#[test]
fn a_hit_stands_a_sitter_or_a_looter_and_leaves_a_lying_player_lying() {
    for (posture, stands) in [
        (PostureState::Sitting, true),
        (PostureState::Looting, true),
        (PostureState::Lying, false),
        (PostureState::Ducking, false),
        (PostureState::Standing, false),
        (PostureState::Frozen, false),
    ] {
        let mut world = hit_world(posture);
        let outcome = testing::run(|out| {
            Stances.observe(&hit(7, 42, DamageOutcome::Hit(3)), &mut world, out)
        });
        outcome.result.unwrap();
        let expected = if stands {
            vec![command::titanium_posture(7, command::Posture::Standing).unwrap()]
        } else {
            Vec::new()
        };
        assert_eq!(outcome.sent, expected, "{posture:?}");
        let now = if stands {
            PostureState::Standing
        } else {
            posture
        };
        assert_eq!(world.posture.current(), Some(now), "{posture:?}");
    }
}

#[test]
fn misses_hits_on_others_and_unknown_sources_stand_no_one() {
    for message in [
        hit(7, 42, DamageOutcome::Miss),
        hit(7, 42, DamageOutcome::Hit(0)),
        hit(42, 7, DamageOutcome::Hit(3)),
        hit(7, 99, DamageOutcome::Hit(3)),
    ] {
        let mut world = hit_world(PostureState::Sitting);
        let outcome = testing::run(|out| Stances.observe(&message, &mut world, out));
        outcome.result.unwrap();
        assert!(outcome.sent.is_empty(), "{message:?}");
        assert_eq!(world.posture.current(), Some(PostureState::Sitting));
    }
    // A record with no source, such as a fall, still counts.
    let mut world = hit_world(PostureState::Sitting);
    let outcome =
        testing::run(|out| Stances.observe(&hit(7, 0, DamageOutcome::Hit(3)), &mut world, out));
    outcome.result.unwrap();
    assert_eq!(outcome.sent.len(), 1);
}

/// A world whose player chose to stay seated when hit (6.453).
fn choosing_world(posture: PostureState) -> World {
    let start = Instant::now();
    let mut world = hit_world(posture);
    let mut motion = eq_network_game::movement::MotionSession::new(
        5,
        7,
        eq_network_game::world::Position::default(),
        start,
    )
    .unwrap();
    motion
        .set_options(
            eq_network_game::movement::MovementOptions {
                posture: eq_network_game::movement::PostureOptions {
                    stay_seated_when_hit: true,
                    ..Default::default()
                },
                ..Default::default()
            },
            start,
        )
        .unwrap();
    world.body.admit(motion);
    world
}

#[test]
fn a_hit_leaves_a_sitter_or_looter_seated_only_when_they_chose_it() {
    for posture in [
        PostureState::Sitting,
        PostureState::Looting,
        PostureState::Lying,
    ] {
        let mut world = choosing_world(posture);
        let outcome = testing::run(|out| {
            Stances.observe(&hit(7, 42, DamageOutcome::Hit(3)), &mut world, out)
        });
        outcome.result.unwrap();
        assert!(outcome.sent.is_empty(), "{posture:?}: {:?}", outcome.sent);
        assert_eq!(world.posture.current(), Some(posture));
    }
}

#[test]
fn the_mac_client_stands_no_one_when_hit() {
    const EQMAC: &dyn super::super::wire::Wire = &super::super::wire::EqMac;
    for posture in [
        PostureState::Sitting,
        PostureState::Looting,
        PostureState::Lying,
    ] {
        let mut world = hit_world(posture);
        let outcome = testing::run_on(EQMAC, |out| {
            Stances.observe(&hit(7, 42, DamageOutcome::Hit(3)), &mut world, out)
        });
        outcome.result.unwrap();
        assert!(outcome.sent.is_empty(), "{posture:?}: {:?}", outcome.sent);
    }
}

fn ask(posture: command::Posture) -> ClientCommand {
    ClientCommand::Posture(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(PostureCommand::Set {
            spawn_id: 7,
            posture,
        }),
    )
}

/// Titanium's posture routine changes nothing for the posture the player
/// has (read R19); a feign pressed standing (6.454) is ended by one stand.
#[test]
fn a_stand_ends_a_feign_pressed_standing_once() {
    let mut world = hit_world(PostureState::Standing);
    let stand = ask(command::Posture::Standing);
    let outcome = testing::run(|out| Stances.handle(&stand, &mut world, out));
    outcome.result.unwrap();
    assert!(
        outcome.sent.is_empty(),
        "already standing: {:?}",
        outcome.sent
    );
    world.posture.owe_stand();
    let outcome = testing::run(|out| Stances.handle(&stand, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(
        outcome.sent,
        [command::titanium_posture(7, command::Posture::Standing).unwrap()]
    );
    let outcome = testing::run(|out| Stances.handle(&stand, &mut world, out));
    outcome.result.unwrap();
    assert!(
        outcome.sent.is_empty(),
        "a second stand: {:?}",
        outcome.sent
    );
    // A sit ends it too, and a stand after it is an ordinary stand.
    world.posture.owe_stand();
    let outcome =
        testing::run(|out| Stances.handle(&ask(command::Posture::Sitting), &mut world, out));
    outcome.result.unwrap();
    assert_eq!(
        outcome.sent,
        [command::titanium_posture(7, command::Posture::Sitting).unwrap()]
    );
    assert!(!world.posture.stand_owed());
    // A report from the server and the player's death end it as well.
    world.posture.owe_stand();
    world.posture.observed(PostureState::Standing);
    assert!(!world.posture.stand_owed());
    world.posture.owe_stand();
    let death = Message::Event(WorldEvent::Death(eq_network_game::zoning::Death {
        spawn_id: 7,
        killer_id: 42,
        corpse_id: 7,
        bind_zone_id: 1,
        killing_blow: None,
        corpse_name: None,
    }));
    testing::run(|out| Stances.observe(&death, &mut world, out))
        .result
        .unwrap();
    assert!(!world.posture.stand_owed());
}

fn held(outcome_events: &[ClientEvent]) -> Vec<bool> {
    outcome_events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::World(WorldEvent::FeignHeld(held)) => Some(*held),
            _ => None,
        })
        .collect()
}

/// A feign held standing (6.454) is reported once when it starts and
/// once when anything ends it: a stand, a duck, a server's report or
/// death (6.599). A camp's owed stand is no feign and reports nothing.
#[test]
fn a_feign_held_standing_is_reported_as_it_starts_and_ends() {
    let mut world = hit_world(PostureState::Standing);
    let hold = |world: &mut World| {
        let outcome = testing::run(|out| world.posture.hold_feign(out.log));
        outcome.result.unwrap();
        held(&outcome.events)
    };
    assert_eq!(hold(&mut world), [true]);
    assert_eq!(hold(&mut world), Vec::<bool>::new(), "held already");
    assert!(world.posture.feign_held());
    // The stand ends it, before the stand's own report.
    let outcome =
        testing::run(|out| Stances.handle(&ask(command::Posture::Standing), &mut world, out));
    outcome.result.unwrap();
    assert!(matches!(
        &outcome.events[..],
        [
            ClientEvent::World(WorldEvent::FeignHeld(false)),
            ClientEvent::World(WorldEvent::Posture {
                posture: PostureState::Standing,
                ..
            }),
        ]
    ));
    assert!(!world.posture.feign_held());
    // A duck ends it too.
    assert_eq!(hold(&mut world), [true]);
    let outcome =
        testing::run(|out| Stances.handle(&ask(command::Posture::Ducking), &mut world, out));
    outcome.result.unwrap();
    assert_eq!(held(&outcome.events), [false]);
    // So does a posture the server reports.
    let report = Message::Event(WorldEvent::Posture {
        spawn_id: 7,
        posture: PostureState::Standing,
    });
    assert_eq!(hold(&mut world), [true]);
    let outcome = testing::run(|out| Stances.observe(&report, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(held(&outcome.events), [false]);
    // And death.
    assert_eq!(hold(&mut world), [true]);
    let death = Message::Event(WorldEvent::Death(eq_network_game::zoning::Death {
        spawn_id: 7,
        killer_id: 42,
        corpse_id: 7,
        bind_zone_id: 1,
        killing_blow: None,
        corpse_name: None,
    }));
    let outcome = testing::run(|out| Stances.observe(&death, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(held(&outcome.events), [false]);
    // A camp's owed stand is no feign: its stand reports none.
    world.posture.owe_stand();
    let outcome =
        testing::run(|out| Stances.handle(&ask(command::Posture::Standing), &mut world, out));
    outcome.result.unwrap();
    assert_eq!(held(&outcome.events), Vec::<bool>::new());
}

/// The Mac-era client's routine is unread, so every request but a second
/// lie still goes.
#[test]
fn the_mac_client_still_sends_an_unchanged_posture() {
    const EQMAC: &dyn super::super::wire::Wire = &super::super::wire::EqMac;
    let mut world = hit_world(PostureState::Standing);
    let outcome = testing::run_on(EQMAC, |out| {
        Stances.handle(&ask(command::Posture::Standing), &mut world, out)
    });
    outcome.result.unwrap();
    assert_eq!(outcome.sent.len(), 1);
}

/// The press lies the player down on Titanium too, before the feign
/// request (read R19 a).
#[test]
fn titanium_lies_down_once_for_a_feign() {
    let mut posture = OwnPosture::default();
    let outcome = testing::run(|out| posture.lie_for_feign(7, out));
    outcome.result.unwrap();
    assert_eq!(
        outcome.sent,
        [eq_network_game::feign::titanium_posture(7).unwrap()]
    );
    let outcome = testing::run(|out| posture.lie_for_feign(7, out));
    outcome.result.unwrap();
    assert!(outcome.sent.is_empty(), "{:?}", outcome.sent);
}

#[test]
fn a_server_lying_report_holds_the_player_still_and_keeps_auto_attack() {
    let mut world = hit_world(PostureState::Standing);
    *world.attacking = true;
    let outcome = testing::run(|out| {
        Stances.observe(
            &Message::Event(WorldEvent::Posture {
                spawn_id: 7,
                posture: PostureState::Lying,
            }),
            &mut world,
            out,
        )
    });
    outcome.result.unwrap();
    assert!(outcome.sent.is_empty(), "{:?}", outcome.sent);
    assert_eq!(world.posture.current(), Some(PostureState::Lying));
    // Only the press turns auto attack off, never a lying report.
    assert!(*world.attacking);
}

fn landed(spawn_id: u16) -> ClientCommand {
    ClientCommand::Posture(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(PostureCommand::FeignLanded { spawn_id }),
    )
}

/// A feign spell's landing lies the player down through the posture
/// routine alone (read R21): one lying report, no feign request, auto
/// attack left as it is; nothing when they already lie; one report from
/// any other posture.
#[test]
fn a_feign_spell_landing_lies_the_player_once_and_sends_nothing_else() {
    for posture in [PostureState::Standing, PostureState::Sitting] {
        let mut world = hit_world(posture);
        *world.attacking = true;
        let outcome = testing::run(|out| Stances.handle(&landed(7), &mut world, out));
        outcome.result.unwrap();
        assert_eq!(
            outcome.sent,
            [eq_network_game::feign::titanium_posture(7).unwrap()],
            "{posture:?}"
        );
        assert!(matches!(
            outcome.events[..],
            [ClientEvent::World(WorldEvent::Posture {
                spawn_id: 7,
                posture: PostureState::Lying,
            })]
        ));
        assert_eq!(world.posture.current(), Some(PostureState::Lying));
        assert!(*world.attacking, "the landing leaves auto attack alone");
        // Already lying, as after the press: nothing more.
        let outcome = testing::run(|out| Stances.handle(&landed(7), &mut world, out));
        outcome.result.unwrap();
        assert!(outcome.sent.is_empty() && outcome.events.is_empty());
    }
}

#[test]
fn a_feign_landing_for_another_spawn_or_on_the_mac_client_changes_nothing() {
    const EQMAC: &dyn super::super::wire::Wire = &super::super::wire::EqMac;
    let mut world = hit_world(PostureState::Standing);
    let outcome = testing::run(|out| Stances.handle(&landed(42), &mut world, out));
    outcome.result.unwrap();
    assert!(outcome.sent.is_empty(), "{:?}", outcome.sent);
    assert_eq!(world.posture.current(), Some(PostureState::Standing));
    // The Mac-era client's landing is unread (6.455).
    let outcome = testing::run_on(EQMAC, |out| Stances.handle(&landed(7), &mut world, out));
    outcome.result.unwrap();
    assert!(outcome.sent.is_empty() && outcome.events.is_empty());
    assert_eq!(world.posture.current(), Some(PostureState::Standing));
}

/// Moving while feigned (6.454) covers a feign spell too: the landing
/// sends nothing, and the next stand goes out once to end the feign.
#[test]
fn a_player_who_moves_while_feigned_stays_standing_when_a_feign_spell_lands() {
    let mut world = hit_world(PostureState::Standing);
    let now = Instant::now();
    let mut motion = eq_network_game::movement::MotionSession::new(
        5,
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
    let outcome = testing::run(|out| Stances.handle(&landed(7), &mut world, out));
    outcome.result.unwrap();
    assert!(outcome.sent.is_empty(), "{:?}", outcome.sent);
    // The host hears only that the feign is held (6.599).
    assert!(
        matches!(
            outcome.events[..],
            [ClientEvent::World(WorldEvent::FeignHeld(true))]
        ),
        "{:?}",
        outcome.events
    );
    assert_eq!(world.posture.current(), Some(PostureState::Standing));
    assert!(world.posture.stand_owed());
    let stand = |world: &mut World| {
        testing::run(|out| Stances.handle(&ask(command::Posture::Standing), world, out))
    };
    let outcome = stand(&mut world);
    outcome.result.unwrap();
    assert_eq!(outcome.sent.len(), 1);
    let outcome = stand(&mut world);
    outcome.result.unwrap();
    assert!(outcome.sent.is_empty(), "{:?}", outcome.sent);
}

#[test]
fn only_seated_or_prone_characters_stand_to_move() {
    use eq_network_game::GameDialect;
    let mut posture = OwnPosture::default();
    assert!(!posture.grounded(GameDialect::EqMac));
    assert!(!posture.grounded(GameDialect::Titanium));
    for (state, grounded) in [
        (PostureState::Sitting, true),
        (PostureState::Ducking, false),
        (PostureState::Lying, true),
        (PostureState::Standing, false),
        (PostureState::Looting, false),
        (PostureState::Frozen, false),
    ] {
        posture.observed(state);
        assert_eq!(posture.grounded(GameDialect::EqMac), grounded, "{state:?}");
        // Titanium stands no lying player to move (read R19 c), and
        // moves a ducking one ducked (read R23).
        let titanium = grounded && !matches!(state, PostureState::Lying | PostureState::Ducking);
        assert_eq!(
            posture.grounded(GameDialect::Titanium),
            titanium,
            "{state:?}"
        );
    }
}
