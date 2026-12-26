use super::*;
use crate::client::session::{feature::testing, posture::Stances};
use eq_network_game::{
    combat::{Damage, DamageOutcome},
    command::{titanium_camp, titanium_logout, titanium_posture},
    world::PostureState,
};

fn seated() -> World {
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    world.player.admit(testing::player(7));
    world.posture.observed(PostureState::Sitting);
    world
}

fn leave(command: LeaveCommand, now: Instant) -> ClientCommand {
    ClientCommand::Leave(
        Stamp {
            created: now,
            session_id: 5,
        }
        .on(command),
    )
}

fn damage(target: u16, amount: DamageOutcome) -> Message {
    Message::Event(WorldEvent::Damage(Damage {
        target_id: target,
        source_id: 0,
        kind: 4,
        spell_id: None,
        outcome: amount,
        push: None,
    }))
}

fn hear_hit(
    camp: &mut Camp,
    world: &mut World,
    hit: &Message,
    out: &mut Out<'_, '_>,
) -> Result<()> {
    // The normal zone feature list delivers to posture before camp.
    Stances.observe(hit, world, out)?;
    camp.observe(hit, world, out)
}

#[test]
fn a_nonlethal_own_hit_stands_and_abandons_only_the_default_camp() {
    for (choice, keep) in [
        (LeaveCommand::Camp, false),
        (LeaveCommand::CampKeepingSeat, true),
    ] {
        let mut world = seated();
        let mut camp = Camp::default();
        let now = Instant::now();
        let hit = damage(7, DamageOutcome::Hit(1));
        let outcome = testing::run(|out| -> Result<()> {
            camp.handle(&leave(choice, now), &mut world, out)?;
            hear_hit(&mut camp, &mut world, &hit, out)?;
            hear_hit(&mut camp, &mut world, &hit, out)?;
            camp.tick(now + Duration::from_secs(31), &mut world, out)
        });
        outcome.result.unwrap();
        let expected = if keep {
            titanium_logout()
        } else {
            titanium_posture(7, Posture::Standing).unwrap()
        };
        assert_eq!(outcome.sent, [titanium_camp(), expected]);
        assert_eq!(camp.logging_out(), keep);
        assert_eq!(
            world.posture.current(),
            Some(if keep {
                PostureState::Sitting
            } else {
                PostureState::Standing
            })
        );
        assert_eq!(
            outcome
                .events
                .iter()
                .filter(|e| matches!(
                    e,
                    ClientEvent::World(WorldEvent::Camp(CampStatus::Abandoned { .. }))
                ))
                .count(),
            usize::from(!keep)
        );
    }
}

#[test]
fn misses_and_damage_to_another_actor_leave_native_camp_running() {
    let mut world = seated();
    let mut camp = Camp::default();
    let now = Instant::now();
    let outcome = testing::run(|out| -> Result<()> {
        camp.handle(&leave(LeaveCommand::Camp, now), &mut world, out)?;
        for message in [
            damage(7, DamageOutcome::Miss),
            damage(7, DamageOutcome::Hit(0)),
            damage(8, DamageOutcome::Hit(1)),
        ] {
            hear_hit(&mut camp, &mut world, &message, out)?;
        }
        camp.tick(now + Duration::from_secs(31), &mut world, out)
    });
    outcome.result.unwrap();
    assert_eq!(outcome.sent, [titanium_camp(), titanium_logout()]);
    assert_eq!(world.posture.current(), Some(PostureState::Sitting));
}

#[test]
fn keeping_seated_normally_remains_effective_during_an_ordinary_camp() {
    use eq_network_game::movement::{MotionSession, MovementOptions, PostureOptions};
    let now = Instant::now();
    let mut world = seated();
    let mut motion =
        MotionSession::new(5, 7, eq_network_game::world::Position::default(), now).unwrap();
    motion
        .set_options(
            MovementOptions {
                posture: PostureOptions {
                    stay_seated_when_hit: true,
                    ..PostureOptions::default()
                },
                ..MovementOptions::default()
            },
            now,
        )
        .unwrap();
    world.body.admit(motion);
    let mut camp = Camp::default();
    let outcome = testing::run(|out| -> Result<()> {
        camp.handle(&leave(LeaveCommand::Camp, now), &mut world, out)?;
        hear_hit(
            &mut camp,
            &mut world,
            &damage(7, DamageOutcome::Hit(2)),
            out,
        )?;
        camp.tick(now + Duration::from_secs(31), &mut world, out)
    });
    outcome.result.unwrap();
    assert_eq!(outcome.sent, [titanium_camp(), titanium_logout()]);
    assert_eq!(world.posture.current(), Some(PostureState::Sitting));
}

#[test]
fn death_or_stun_abandons_a_protected_camp() {
    use eq_network_game::zoning::Death;
    for message in [
        Message::Event(WorldEvent::Stun(None)),
        Message::Event(WorldEvent::Death(Death {
            spawn_id: 7,
            killer_id: 0,
            corpse_id: 0,
            bind_zone_id: 0,
            killing_blow: None,
            corpse_name: None,
        })),
    ] {
        let mut world = seated();
        let mut camp = Camp::default();
        let now = Instant::now();
        let outcome = testing::run(|out| -> Result<()> {
            camp.handle(&leave(LeaveCommand::CampKeepingSeat, now), &mut world, out)?;
            super::super::control::Stuns::observe_at(&message, now, &mut world, out)?;
            camp.observe(&message, &mut world, out)?;
            camp.tick(now + Duration::from_secs(31), &mut world, out)
        });
        outcome.result.unwrap();
        assert_eq!(outcome.sent, [titanium_camp()]);
        assert!(!camp.active());
        assert!(*world.camp_seat == Seat::Inactive);
    }
}

#[test]
fn a_manual_stand_abandons_the_protected_camp_and_restores_normal_hit_behavior() {
    let mut world = seated();
    let mut camp = Camp::default();
    let now = Instant::now();
    let stand = ClientCommand::Posture(
        Stamp {
            session_id: 5,
            created: now,
        }
        .on(PostureCommand::Set {
            spawn_id: 7,
            posture: Posture::Standing,
        }),
    );
    let outcome = testing::run(|out| -> Result<()> {
        camp.handle(&leave(LeaveCommand::CampKeepingSeat, now), &mut world, out)?;
        camp.notice(&stand, &mut world, out)?;
        Stances.handle(&stand, &mut world, out)?;
        world.posture.observed(PostureState::Sitting);
        hear_hit(
            &mut camp,
            &mut world,
            &damage(7, DamageOutcome::Hit(1)),
            out,
        )?;
        camp.tick(now + Duration::from_secs(31), &mut world, out)
    });
    outcome.result.unwrap();
    let standing = titanium_posture(7, Posture::Standing).unwrap();
    assert_eq!(outcome.sent, [titanium_camp(), standing.clone(), standing]);
    assert!(!camp.active());
}
