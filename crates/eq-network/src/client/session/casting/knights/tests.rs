use super::*;
use eq_network_game::{
    spells::{CastCommand, CastProducerKey, CastProducerOutcome},
    stamp::Stamp,
};

use crate::client::session::{
    feature::{testing, Feature},
    targeting::Target,
};
use eq_network_game::{message::Message, spells::SpellUpdate};

#[test]
fn self_heal_requires_the_right_class_and_settled_target() {
    let mut world = World::new(5);
    let mut player = testing::player(7);
    player.class = Some(3);
    player.level = 1;
    world.player.admit(player);
    *world.target = Target::from(7);
    let mut casting = Casting::with_titanium_combat(false, Duration::from_mins(72));
    let command = |target, ability| {
        ClientCommand::Casting(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(CastCommand::KnightAbility {
                request_id: 1,
                ability,
                target,
            }),
        )
    };
    let selected = world.target.state();
    let stale = TargetState {
        revision: 99,
        ..selected
    };
    let heal = command(selected, KnightAbility::LayOnHands);
    for command in [
        command(stale, KnightAbility::LayOnHands),
        command(selected, KnightAbility::HarmTouch),
    ] {
        let output = testing::run(|out| casting.handle(&command, &mut world, out));
        output.result.unwrap();
        assert_eq!(output.sent, []);
        assert!(matches!(
            output.events.first(),
            Some(ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                event: CastAnswer::Rejected { .. },
                ..
            })))
        ));
    }
    let output = testing::run(|out| casting.handle(&heal, &mut world, out));
    output.result.unwrap();
    assert_eq!(output.sent.len(), 1);
    assert!(matches!(
        output.events.as_slice(),
        [
            ClientEvent::World(WorldEvent::KnightAnswer(Admitted {
                event: KnightAnswer::Reuse {
                    source: ReuseSource::LocalEstimate,
                    ..
                },
                ..
            })),
            ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                event: CastAnswer::Pending {
                    spell_id: Some(87),
                    ..
                },
                ..
            }))
        ]
    ));

    let result = Message::Event(WorldEvent::Spell(SpellUpdate::Mana {
        spell_id: 87,
        keep_casting: false,
    }));
    testing::run(|out| casting.observe(&result, &mut world, out))
        .result
        .unwrap();
    let duplicate = testing::run(|out| casting.handle(&heal, &mut world, out));
    duplicate.result.unwrap();
    assert_eq!(duplicate.sent, []);
}

#[test]
fn titanium_refuses_a_knights_special_while_the_player_lies() {
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    let mut player = testing::player(7);
    player.class = Some(3);
    player.level = 1;
    world.player.admit(player);
    *world.target = Target::from(7);
    world.posture.observed(crate::world::PostureState::Lying);
    let mut casting = Casting::with_titanium_combat(false, Duration::from_mins(72));
    let heal = ClientCommand::Casting(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(CastCommand::KnightAbility {
            request_id: 1,
            ability: KnightAbility::LayOnHands,
            target: world.target.state(),
        }),
    );
    let output = testing::run(|out| casting.handle(&heal, &mut world, out));
    output.result.unwrap();
    assert_eq!(output.sent, []);
    assert!(matches!(
        output.events.as_slice(),
        [
            ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                event: CastAnswer::Rejected {
                    spell_id: 87,
                    string_id: Some(0x3099),
                    ..
                },
                ..
            })),
            ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                event: CastAnswer::ProducerSettled {
                    producer: CastProducerKey::KnightAbility { request_id: 1 },
                    outcome: CastProducerOutcome::Refused { .. },
                },
                ..
            })),
            ClientEvent::Diagnostic(_)
        ]
    ));
    // Nothing was spent: the reuse timer still allows the special.
    world.posture.observed(crate::world::PostureState::Standing);
    let output = testing::run(|out| casting.handle(&heal, &mut world, out));
    output.result.unwrap();
    assert_eq!(output.sent.len(), 1);
}

#[test]
fn alternative_harm_touch_rank_can_settle_the_hold() {
    let mut guard = super::super::CastGuard::default();
    guard.submitted(
        88,
        Some(Source::Knight(KnightAbility::HarmTouch)),
        Instant::now(),
    );
    guard.observe(
        7,
        &SpellUpdate::Mana {
            spell_id: 2821,
            keep_casting: false,
        },
    );
    assert!(!guard.active());
}

#[test]
fn an_alternate_rank_refresh_uses_the_class_or_eqemu_translated_slot() {
    for (slot, released) in [(8, false), (9, true), (10, true)] {
        let mut guard = super::super::CastGuard::default();
        guard.submitted(
            88,
            Some(Source::Knight(KnightAbility::HarmTouch)),
            Instant::now(),
        );
        guard.observe(
            7,
            &SpellUpdate::BarRefresh {
                slot,
                spell_id: 2821,
                reduction_ms: 0,
            },
        );
        assert_eq!(!guard.active(), released);
    }
}

#[test]
fn without_an_installed_recast_the_profile_timer_still_holds_the_press() {
    let now = Instant::now();
    let mut reuse = Reuse::new(Duration::from_mins(72));
    assert!(reuse.check(now, false).is_ok());
    reuse.received(Duration::from_secs(30), now);
    assert!(reuse.check(now + RETRY_DELAY, false).is_err());
    assert!(reuse.check(now + Duration::from_secs(30), false).is_ok());
    // With the installed recast the long timer is only shown.
    assert!(reuse.check(now, true).is_ok());
}

#[test]
fn an_overflowing_spend_keeps_both_previous_holds() {
    let now = Instant::now();
    let mut reuse = Reuse::new(Duration::MAX);
    let gem = now + RETRY_DELAY;
    let ready = now + Duration::from_secs(30);
    reuse.gem = Some(gem);
    reuse.received(Duration::from_secs(30), now);

    reuse.spend(KnightAbility::LayOnHands, now + Duration::from_secs(1));

    assert_eq!(reuse.gem, Some(gem));
    assert_eq!(reuse.ready, Some((ready, ReuseSource::Profile)));
    assert!(reuse.waiting(now));
    assert!(!reuse.waiting(gem));
}

#[test]
fn the_gem_refresh_waits_the_spells_recast_or_the_sent_specials() {
    let now = Instant::now();
    let recast = |spell| (spell == 87).then_some(Duration::from_secs(30));
    let mut reuse = Reuse::new(Duration::from_mins(72));
    reuse.spend(KnightAbility::LayOnHands, now);
    let later = now + Duration::from_secs(2);
    reuse.refreshed(87, recast, later);
    assert_eq!(reuse.gem, Some(later + Duration::from_secs(30)));
    // A rank the data doesn't know takes the sent special's recast.
    reuse.refreshed(2821, recast, now);
    assert_eq!(reuse.gem, Some(now + Duration::from_secs(30)));
    // With no recast at all the timer stays.
    let mut unknown = Reuse::new(Duration::from_mins(72));
    unknown.spend(KnightAbility::HarmTouch, now);
    unknown.refreshed(88, recast, later);
    assert_eq!(unknown.gem, Some(now + RETRY_DELAY));
}

#[derive(Debug)]
struct Recasts;

impl eq_network_game::vision::SightCatalog for Recasts {
    fn sees_invisible(&self, _: u32, _: u16, _: bool) -> bool {
        false
    }

    fn recast(&self, spell_id: u32) -> Option<Duration> {
        matches!(spell_id, 87 | 88).then_some(Duration::from_secs(30))
    }
}

#[test]
fn with_the_installed_recast_the_press_waits_the_gem_and_not_the_server() {
    let now = Instant::now();
    let ability = KnightAbility::LayOnHands;
    let mut world = World::new(5);
    *world.sight = crate::client::session::sight::Sight::new(Some(std::sync::Arc::new(Recasts)));
    let mut player = testing::player(7);
    player.class = Some(3);
    player.level = 1;
    world.player.admit(player);
    *world.target = Target::from(7);
    let target = world.target.state();
    let mut casting = Casting::with_titanium_combat(false, Duration::from_mins(72));
    let send = |casting: &mut Casting, world: &World, at| {
        testing::run(|out| {
            casting.knight(
                &ClientCommand::Casting(
                    Stamp {
                        session_id: 5,
                        created: at,
                    }
                    .on(CastCommand::KnightAbility {
                        request_id: 1,
                        ability,
                        target,
                    }),
                ),
                ability,
                target,
                at,
                world,
                out,
            )
        })
    };
    assert_eq!(send(&mut casting, &world, now).sent.len(), 1);
    let result = Message::Event(WorldEvent::Spell(SpellUpdate::Mana {
        spell_id: 87,
        keep_casting: false,
    }));
    testing::run(|out| casting.observe(&result, &mut world, out))
        .result
        .unwrap();
    // Inside the 10 s from the send: the program's line, nothing sent.
    let early = send(&mut casting, &world, now + Duration::from_secs(5));
    early.result.unwrap();
    assert_eq!(early.sent, []);
    assert!(early.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::CastAnswer(Admitted {
            event: CastAnswer::Rejected {
                spell_id: 87,
                string_id: Some(0x2efd),
                ..
            },
            ..
        }))
    )));
    // The server's refresh of gem 9 starts the 30 s recast.
    let refreshed = now + Duration::from_secs(3);
    casting
        .knights
        .as_mut()
        .unwrap()
        .refreshed(87, |spell| world.sight.recast(spell), refreshed);
    let waiting = send(&mut casting, &world, refreshed + Duration::from_secs(29));
    assert_eq!(waiting.sent, []);
    // After it the press goes, though the server's long reuse runs: the
    // server is left to refuse it, as the program leaves it.
    let again = send(&mut casting, &world, refreshed + Duration::from_secs(30));
    again.result.unwrap();
    assert_eq!(again.sent, [titanium_cast(ability, 7).unwrap()]);
    // A new zone session's casting starts with no wait.
    let mut fresh = Casting::with_titanium_combat(false, Duration::from_mins(72));
    assert_eq!(
        send(&mut fresh, &world, refreshed + Duration::from_secs(31))
            .sent
            .len(),
        1
    );
}

#[test]
fn a_sent_knight_ability_can_be_sent_again_after_the_same_admission_estimate() {
    let now = Instant::now();
    let estimate = Duration::from_mins(72);
    let ability = KnightAbility::LayOnHands;
    let mut world = World::new(5);
    let mut player = testing::player(7);
    player.class = Some(3);
    player.level = 1;
    world.player.admit(player);
    *world.target = Target::from(7);
    let target = world.target.state();
    let mut casting = Casting::with_titanium_combat(false, estimate);
    let send = |casting: &mut Casting, world: &World, at| {
        testing::run(|out| {
            casting.knight(
                &ClientCommand::Casting(
                    Stamp {
                        session_id: 5,
                        created: at,
                    }
                    .on(CastCommand::KnightAbility {
                        request_id: 1,
                        ability,
                        target,
                    }),
                ),
                ability,
                target,
                at,
                world,
                out,
            )
        })
    };
    let first = send(&mut casting, &world, now);
    first.result.unwrap();
    assert_eq!(first.sent, [titanium_cast(ability, 7).unwrap()]);
    assert!(first.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::KnightAnswer(Admitted { session_id: 5, event: KnightAnswer::Reuse { remaining, source: ReuseSource::LocalEstimate } })) if *remaining == estimate
    )));
    let result = Message::Event(WorldEvent::Spell(SpellUpdate::Mana {
        spell_id: 87,
        keep_casting: false,
    }));
    testing::run(|out| casting.observe(&result, &mut world, out))
        .result
        .unwrap();
    let before_estimate = estimate.checked_sub(Duration::from_secs(1)).unwrap();
    for later in [RETRY_DELAY, before_estimate] {
        assert_eq!(send(&mut casting, &world, now + later).sent, []);
    }
    let again = send(&mut casting, &world, now + estimate);
    again.result.unwrap();
    assert_eq!(again.sent, [titanium_cast(ability, 7).unwrap()]);
}

#[test]
fn an_authoritative_profile_replaces_the_estimate_but_keeps_the_short_hold() {
    let now = Instant::now();
    let mut reuse = Reuse::new(Duration::from_secs(4300));
    reuse.spend(KnightAbility::LayOnHands, now);
    reuse.received(Duration::MAX, now);
    assert_eq!(reuse.ready.unwrap().1, ReuseSource::LocalEstimate);
    reuse.received(Duration::from_secs(3), now);
    assert_eq!(reuse.ready.unwrap().1, ReuseSource::Profile);
    assert!(reuse.check(now + Duration::from_secs(3), false).is_ok());
    assert!(reuse.waiting(now + Duration::from_secs(3)));
    assert!(!reuse.waiting(now + RETRY_DELAY));
}

#[test]
fn a_special_during_a_cast_meets_its_timer_first_then_the_cast() {
    let mut world = World::new(5);
    let mut player = testing::player(7);
    player.class = Some(3);
    player.level = 1;
    world.player.admit(player);
    *world.target = Target::from(7);
    let mut casting = Casting::with_titanium_combat(false, Duration::from_mins(72));
    let start = Instant::now();
    let heal = ClientCommand::Casting(Stamp::now(5).on(CastCommand::KnightAbility {
        request_id: 1,
        ability: KnightAbility::LayOnHands,
        target: world.target.state(),
    }));
    casting
        .guard
        .submitted(200, Some(Source::Gem(0)), Instant::now());
    let mut line = |casting: &mut Casting| {
        let output = testing::run(|out| casting.handle(&heal, &mut world, out));
        output.result.unwrap();
        assert_eq!(output.sent, []);
        assert!(output.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                event: CastAnswer::ProducerSettled {
                    producer: CastProducerKey::KnightAbility { request_id: 1 },
                    outcome: CastProducerOutcome::Refused { .. },
                },
                ..
            }))
        )));
        output.events.iter().find_map(|event| match event {
            ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                event: CastAnswer::Rejected { string_id, .. },
                ..
            })) => *string_id,
            _ => None,
        })
    };
    assert_eq!(line(&mut casting), Some(12442));
    // The refused press spent nothing.
    assert!(!casting.knights.as_ref().unwrap().waiting(Instant::now()));
    casting.knights.as_mut().unwrap().gem = start.checked_add(Duration::from_mins(1));
    assert_eq!(line(&mut casting), Some(12029));
}
