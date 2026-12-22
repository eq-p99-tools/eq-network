use super::*;
use crate::client::{ClientConfig, ServerProtocol};
use eq_network_game::hazards::HazardAnswer;
use eq_network_game::{
    command::{self, EncodedCommand, Posture},
    hazards::LiquidObservation,
    movement::{MotionSession, MovementOptions, PostureOptions},
    world::PostureState,
};
use eq_network_game::{control::VitalsCommand, stamp::Stamp};
use eq_network_game::{hazards::HazardCommand, stamp::Stamped};
use eq_network_game::{stamp::Admitted, zoning::ZoningAnswer};

fn seated_world(posture: PostureState, stay_seated: bool) -> World {
    let mut config = ClientConfig::new("Example", "Fixture", "Local", "Tester");
    config.local_only = true;
    config.protocol = ServerProtocol::EqEmu;
    let mut world = World::for_zone(5, &config);
    let player = testing::player(7);
    let now = Instant::now();
    let mut motion = MotionSession::new(5, 7, player.position, now).unwrap();
    motion
        .set_options(
            MovementOptions {
                posture: PostureOptions {
                    stay_seated_when_hit: stay_seated,
                    ..Default::default()
                },
                ..Default::default()
            },
            now,
        )
        .unwrap();
    world.body.admit(motion);
    *world.own_spawn = Some(7);
    world.player.admit(player);
    *world.admitted = Some(now);
    world.posture.observed(posture);
    world
}

fn enter(feature: &Hazards, world: &World, out: &mut Out<'_, '_>) -> Result<()> {
    out.log.send(ClientEvent::World(WorldEvent::Entered {
        capabilities: feature.capabilities(),
        choices: Vec::new(),
        session_id: 5,
        zone: "example".into(),
        player: Box::new(world.player.as_ref().unwrap().clone()),
        far_clip: None,
        server: eq_network_game::server_rules::Server::EqEmu,
        zone_id: 0,
    }))
}

fn local_report(hazard: Hazard, amount: u32) -> ClientCommand {
    match hazard {
        Hazard::Falling => report(hazard, amount),
        Hazard::Drowning | Hazard::Lava => {
            ClientCommand::Hazard(Stamp::now(5).on(HazardCommand::Liquid {
                hazard: if hazard == Hazard::Drowning {
                    LiquidHazard::Drowning
                } else {
                    LiquidHazard::Lava
                },
                amount,
                observation: LiquidObservation {
                    revision: 0,
                    position: Position::default(),
                    sampled_at: Instant::now(),
                },
            }))
        }
        Hazard::Freezing | Hazard::ZoneHeat => {
            unreachable!("this fixture reports only fall, drowning and lava")
        }
    }
}

fn all_hazards() -> Hazards {
    Hazards::new(&[Hazard::Falling, Hazard::Drowning, Hazard::Lava], false)
}

#[test]
fn submitted_drowning_at_one_hp_lies_holds_reports_and_wakes_without_inventing_death() {
    use crate::client::session::posture::Stances;
    use eq_network_game::{
        control::HitPointBasis,
        inventory::{Inventory, InventoryUpdate},
    };
    let mut world = seated_world(PostureState::Standing, false);
    let mut inventory = Inventory::default();
    inventory.apply(InventoryUpdate::Snapshot(Vec::new()));
    *world.inventory = inventory.into();
    let mut feature = all_hazards();
    let start = Instant::now();
    let output = testing::run(|out| -> Result<()> {
        enter(&feature, &world, out)?;
        Stances.observe(&hit_points(1), &mut world, out)?;
        let count = |world: &World| {
            ClientCommand::Vitals(
                Stamp {
                    session_id: 5,
                    created: Instant::now(),
                }
                .on(VitalsCommand::HitPoints {
                    basis: HitPointBasis {
                        reported_current: 1,
                        reported_maximum: 100,
                        item_hit_points: 0,
                        inventory_revision: world.inventory.revision(),
                        local_damage: 0,
                        local_base: None,
                        damage_floor: Some(-10),
                    },
                }),
            )
        };
        Stances.handle(&count(&world), &mut world, out)?;
        for tick in 0..8 {
            let revision = out.log.liquid_inputs.current.unwrap().2;
            feature.handle(
                &ClientCommand::Hazard(Stamp::now(5).on(HazardCommand::Liquid {
                    hazard: LiquidHazard::Drowning,
                    amount: 2,
                    observation: LiquidObservation {
                        revision,
                        position: Position::default(),
                        sampled_at: start + Duration::from_secs(tick),
                    },
                })),
                &mut world,
                out,
            )?;
            assert!(world.posture.unconscious());
            assert!(world.motion_held());
            assert!(!world.lifecycle.is_dead());
            world
                .body
                .heartbeat(start + Duration::from_secs(tick + 1), out)?;
        }
        // The same positive server value is a fresh refresh: it replaces
        // local subtraction, and the confirmed count wakes through one stand.
        Stances.observe(&hit_points(1), &mut world, out)?;
        Stances.handle(&count(&world), &mut world, out)?;
        assert!(!world.posture.unconscious());
        assert!(!world.lifecycle.is_dead());
        Ok(())
    });
    output.result.unwrap();
    assert_eq!(
        output
            .sent
            .iter()
            .filter(|packet| packet.opcode == hazards::ENV_DAMAGE_OPCODE)
            .count(),
        6
    );
    assert_eq!(
        output
            .sent
            .iter()
            .filter(|packet| **packet == eq_network_game::feign::titanium_posture(7).unwrap())
            .count(),
        1
    );
    assert_eq!(
        output
            .sent
            .iter()
            .filter(|packet| **packet == command::titanium_posture(7, Posture::Standing).unwrap())
            .count(),
        1
    );
    assert_eq!(output.unreliable, []);
    assert_no_damage_authority(&output.events);
    assert!(!output.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(
            WorldEvent::Death(_)
                | WorldEvent::ZoningAnswer(Admitted {
                    event: ZoningAnswer::DeathBind,
                    ..
                })
        )
    )));
}

/// What the Titanium session sends for a report: `OP_EnvDamage`, then the
/// damage record (read R49-3 c, R49-3a).
fn titanium_report(hazard: Hazard, amount: u32) -> Vec<EncodedCommand> {
    vec![
        hazards::titanium_damage(7, hazard, amount).unwrap(),
        hazards::titanium_damage_record(7, hazard, amount).unwrap(),
    ]
}

fn assert_no_damage_authority(events: &[ClientEvent]) {
    assert!(!events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::Damage(_) | WorldEvent::HitPoints { .. })
    )));
}

#[test]
fn local_fall_drowning_and_lava_stand_only_sitters_and_looters() {
    for hazard in [Hazard::Falling, Hazard::Drowning, Hazard::Lava] {
        for (posture, stands) in [
            (PostureState::Sitting, true),
            (PostureState::Looting, true),
            (PostureState::Lying, false),
            (PostureState::Ducking, false),
            (PostureState::Standing, false),
            (PostureState::Frozen, false),
        ] {
            let mut world = seated_world(posture, false);
            let mut feature = all_hazards();
            let outcome = testing::run(|out| -> Result<()> {
                enter(&feature, &world, out)?;
                feature.handle(&local_report(hazard, 13), &mut world, out)
            });
            outcome.result.unwrap();
            // The program reports no damage in the freeze stance (read
            // R49-3 d, R49-3a).
            let skipped = posture == PostureState::Frozen;
            let mut expected = if skipped {
                Vec::new()
            } else {
                titanium_report(hazard, 13)
            };
            if stands {
                expected.push(command::titanium_posture(7, Posture::Standing).unwrap());
            }
            assert_eq!(outcome.sent, expected, "{hazard:?}, {posture:?}");
            assert_eq!(
                world.posture.current(),
                Some(if stands {
                    PostureState::Standing
                } else {
                    posture
                }),
                "{hazard:?}, {posture:?}"
            );
            assert_no_damage_authority(&outcome.events);
        }
    }
}

#[test]
fn the_stay_seated_option_applies_to_every_local_report() {
    for hazard in [Hazard::Falling, Hazard::Drowning, Hazard::Lava] {
        for posture in [PostureState::Sitting, PostureState::Looting] {
            let mut world = seated_world(posture, true);
            let mut feature = all_hazards();
            let outcome = testing::run(|out| -> Result<()> {
                enter(&feature, &world, out)?;
                feature.handle(&local_report(hazard, 13), &mut world, out)
            });
            outcome.result.unwrap();
            assert_eq!(outcome.sent, titanium_report(hazard, 13));
            assert_eq!(world.posture.current(), Some(posture));
            assert_no_damage_authority(&outcome.events);
        }
    }
}

#[test]
fn zero_unencodable_and_refused_reports_stand_no_one() {
    for command in [
        report(Hazard::Falling, 0),
        report(Hazard::Falling, u32::MAX),
        report(Hazard::Drowning, 13),
        report(Hazard::Lava, 13),
        local_report(Hazard::Drowning, 0),
        local_report(Hazard::Lava, 0),
        // Entered seeds revision 0; this observation names another revision.
        ClientCommand::Hazard(Stamp::now(5).on(HazardCommand::Liquid {
            hazard: LiquidHazard::Lava,
            amount: 13,
            observation: LiquidObservation {
                revision: 1,
                position: Position::default(),
                sampled_at: Instant::now(),
            },
        })),
    ] {
        let mut world = seated_world(PostureState::Sitting, false);
        let mut feature = all_hazards();
        let outcome = testing::run(|out| -> Result<()> {
            enter(&feature, &world, out)?;
            feature.handle(&command, &mut world, out)
        });
        outcome.result.unwrap();
        assert!(outcome.sent.is_empty(), "{command:?}");
        assert_eq!(world.posture.current(), Some(PostureState::Sitting));
        assert_no_damage_authority(&outcome.events);
    }
    let mut world = seated_world(PostureState::Sitting, false);
    let mut unavailable = Hazards::new(&[], false);
    let outcome =
        testing::run(|out| unavailable.handle(&report(Hazard::Falling, 13), &mut world, out));
    outcome.result.unwrap();
    assert_eq!(outcome.sent, []);
    assert_eq!(world.posture.current(), Some(PostureState::Sitting));
}

#[test]
fn safe_fall_stands_only_when_damage_remains() {
    for amount in [0, 40] {
        let mut world = seated_world(PostureState::Sitting, false);
        let mut feature = all_hazards();
        let command = ClientCommand::Hazard(Stamp::now(5).on(HazardCommand::Environmental {
            hazard: Hazard::Falling,
            amount,
            safe_fall: true,
        }));
        let outcome = testing::run(|out| feature.handle(&command, &mut world, out));
        outcome.result.unwrap();
        let mut expected = vec![hazards::safe_fall(true)];
        if amount > 0 {
            expected.extend([
                hazards::titanium_damage(7, Hazard::Falling, amount).unwrap(),
                hazards::titanium_damage_record(7, Hazard::Falling, amount).unwrap(),
                command::titanium_posture(7, Posture::Standing).unwrap(),
            ]);
        }
        assert_eq!(outcome.sent, expected);
        assert_eq!(
            world.posture.current(),
            Some(if amount > 0 {
                PostureState::Standing
            } else {
                PostureState::Sitting
            })
        );
        assert_no_damage_authority(&outcome.events);
    }
}

#[test]
fn a_repeated_liquid_sample_cannot_stand_a_player_who_sat_again() {
    let mut world = seated_world(PostureState::Sitting, false);
    let mut feature = all_hazards();
    let mut command = local_report(Hazard::Lava, 13);
    let outcome = testing::run(|out| -> Result<()> {
        enter(&feature, &world, out)?;
        feature.handle(&command, &mut world, out)?;
        assert_eq!(world.posture.current(), Some(PostureState::Standing));
        world.posture.set(7, Posture::Sitting, out)?;
        // Standing and sitting advance the input revision. Keep the timestamp
        // but name the current revision to exercise the no-new-tick refusal.
        if let ClientCommand::Hazard(Stamped {
            command: HazardCommand::Liquid { observation, .. },
            ..
        }) = &mut command
        {
            observation.revision = 2;
        }
        feature.handle(&command, &mut world, out)
    });
    outcome.result.unwrap();
    assert_eq!(
        outcome.sent,
        [
            hazards::titanium_damage(7, Hazard::Lava, 13).unwrap(),
            hazards::titanium_damage_record(7, Hazard::Lava, 13).unwrap(),
            command::titanium_posture(7, Posture::Standing).unwrap(),
            command::titanium_posture(7, Posture::Sitting).unwrap(),
        ]
    );
    assert_eq!(world.posture.current(), Some(PostureState::Sitting));
    assert!(outcome.events.iter().any(|event| matches!(
        event,
        ClientEvent::Diagnostic(line) if line.contains("no new damage")
    )));
}

struct FailsAt {
    sent: Vec<EncodedCommand>,
    fail_at: usize,
}

impl super::super::super::feature::Sink for FailsAt {
    fn send(&mut self, packet: &EncodedCommand) -> Result<()> {
        anyhow::ensure!(self.sent.len() != self.fail_at, "synthetic send failure");
        self.sent.push(packet.clone());
        Ok(())
    }

    fn send_unreliable(&mut self, _: &EncodedCommand) -> Result<()> {
        anyhow::bail!("unexpected unreliable hazard send")
    }

    fn last_received_seconds(&self) -> u64 {
        0
    }
}

#[test]
fn failed_safe_fall_damage_or_posture_submission_keeps_the_sent_prefix_explicit() {
    let expected = [
        hazards::safe_fall(true),
        hazards::titanium_damage(7, Hazard::Falling, 40).unwrap(),
        hazards::titanium_damage_record(7, Hazard::Falling, 40).unwrap(),
        command::titanium_posture(7, Posture::Standing).unwrap(),
    ];
    for fail_at in 0..expected.len() {
        let mut world = seated_world(PostureState::Sitting, false);
        let mut feature = all_hazards();
        let command = ClientCommand::Hazard(Stamp::now(5).on(HazardCommand::Environmental {
            hazard: Hazard::Falling,
            amount: 40,
            safe_fall: true,
        }));
        let mut sink = FailsAt {
            sent: Vec::new(),
            fail_at,
        };
        let outcome = testing::run(|out| {
            let mut failing = Out {
                now: out.now,
                sink: &mut sink,
                log: &mut *out.log,
                wire: out.wire,
                sender: out.sender,
            };
            feature.handle(&command, &mut world, &mut failing)
        });
        assert!(outcome.result.is_err());
        assert_eq!(sink.sent, expected[..fail_at]);
        assert_eq!(world.posture.current(), Some(PostureState::Sitting));
        assert!(outcome.events.is_empty());
    }
}

#[test]
fn local_fall_reports_add_no_unread_mac_posture_rule() {
    for posture in [
        PostureState::Sitting,
        PostureState::Looting,
        PostureState::Lying,
    ] {
        let mut world = seated_world(posture, false);
        let mut feature = Hazards::new(&[Hazard::Falling], true);
        let outcome = testing::run_on(&super::super::super::wire::EqMac, |out| {
            feature.handle(&report(Hazard::Falling, 40), &mut world, out)
        });
        outcome.result.unwrap();
        assert_eq!(
            outcome.sent,
            [
                hazards::eqmac_notice(7, Hazard::Falling, 40).unwrap(),
                hazards::eqmac_damage(7, Hazard::Falling, 40).unwrap(),
            ]
        );
        assert_eq!(world.posture.current(), Some(posture));
        assert_no_damage_authority(&outcome.events);
    }
}

fn liquid_report(hazard: LiquidHazard, amount: u32) -> ClientCommand {
    ClientCommand::Hazard(Stamp::now(5).on(HazardCommand::Liquid {
        hazard,
        amount,
        observation: LiquidObservation {
            revision: 0,
            position: Position::default(),
            sampled_at: Instant::now(),
        },
    }))
}

fn hit_points(current: i32) -> Message {
    Message::Event(WorldEvent::HitPoints {
        spawn_id: 7,
        current,
        maximum: 100,
        items: eq_network_game::world::ItemHitPoints::LeftOut,
    })
}

#[test]
fn a_report_that_would_leave_the_player_dead_sends_no_damage_record() {
    // The death floor is -10 (inferred, 6.491b): at -10 the record goes, and
    // one point past it the program takes the death path instead.
    // Items add 2 here, so a report of 1 is 3 HP.
    let items: ItemCount = |_| Ok(2);
    for (hp, amount, recorded) in [
        (1, 13, true),
        (1, 14, false),
        (-12, 1, false),
        (48, 13, true),
    ] {
        let mut world = seated_world(PostureState::Standing, false);
        let mut feature = all_hazards().with_item_count(items);
        let outcome = testing::run(|out| -> Result<()> {
            enter(&feature, &world, out)?;
            feature.observe(&hit_points(hp), &mut world, out)?;
            feature.handle(
                &liquid_report(LiquidHazard::Drowning, amount),
                &mut world,
                out,
            )
        });
        outcome.result.unwrap();
        let mut expected = vec![hazards::titanium_damage(7, Hazard::Drowning, amount).unwrap()];
        if recorded {
            expected.push(hazards::titanium_damage_record(7, Hazard::Drowning, amount).unwrap());
        }
        assert_eq!(outcome.sent, expected, "hp {hp}, amount {amount}");
        assert!(
            outcome.events.iter().any(|event| matches!(
                event,
                ClientEvent::World(WorldEvent::HazardAnswer(Admitted { event: HazardAnswer::Reported { record, .. }, .. })) if *record == recorded
            )),
            "hp {hp}, amount {amount}"
        );
    }
}

#[test]
fn without_an_item_count_the_record_goes_whatever_the_reported_hp() {
    // The report leaves item HP out, so it can't place the player below
    // the floor (6.491b).
    let mut world = seated_world(PostureState::Standing, false);
    let mut feature = all_hazards();
    let outcome = testing::run(|out| -> Result<()> {
        enter(&feature, &world, out)?;
        feature.observe(&hit_points(-5), &mut world, out)?;
        feature.handle(&liquid_report(LiquidHazard::Drowning, 13), &mut world, out)
    });
    outcome.result.unwrap();
    assert_eq!(outcome.sent, titanium_report(Hazard::Drowning, 13));
}

#[test]
fn a_carrier_race_reports_no_liquid_damage() {
    for race in CARRIER_RACES {
        let mut world = seated_world(PostureState::Standing, false);
        let mut player = testing::player(7);
        player.race = race;
        world.player.admit(player);
        let mut feature = all_hazards();
        let outcome = testing::run(|out| -> Result<()> {
            enter(&feature, &world, out)?;
            feature.handle(&liquid_report(LiquidHazard::Lava, 13), &mut world, out)
        });
        outcome.result.unwrap();
        assert_eq!(outcome.sent, [], "race {race}");
    }
}

#[test]
fn zone_200_lava_goes_as_its_own_type_with_its_record() {
    let mut world = seated_world(PostureState::Standing, false);
    let mut feature = Hazards::new(
        &[
            Hazard::Falling,
            Hazard::Drowning,
            Hazard::Lava,
            Hazard::ZoneHeat,
        ],
        false,
    );
    let outcome = testing::run(|out| -> Result<()> {
        enter(&feature, &world, out)?;
        feature.handle(&liquid_report(LiquidHazard::ZoneHeat, 90), &mut world, out)
    });
    outcome.result.unwrap();
    assert_eq!(outcome.sent, titanium_report(Hazard::ZoneHeat, 90));
    assert_eq!(outcome.sent[0].body[22], 244);
}

#[test]
fn velious_waters_cold_goes_as_type_246_with_its_record_and_only_where_taken() {
    let mut world = seated_world(PostureState::Standing, false);
    let mut feature = Hazards::new(
        &[
            Hazard::Falling,
            Hazard::Drowning,
            Hazard::Lava,
            Hazard::Freezing,
        ],
        false,
    );
    let outcome = testing::run(|out| -> Result<()> {
        enter(&feature, &world, out)?;
        feature.handle(&liquid_report(LiquidHazard::Cold, 40), &mut world, out)
    });
    outcome.result.unwrap();
    assert_eq!(outcome.sent, titanium_report(Hazard::Freezing, 40));
    assert_eq!(outcome.sent[0].body[22], 246);
    // A session that doesn't take cold refuses it and sends nothing.
    let mut world = seated_world(PostureState::Standing, false);
    let mut feature = Hazards::new(&[Hazard::Falling, Hazard::Drowning, Hazard::Lava], false);
    let outcome = testing::run(|out| -> Result<()> {
        enter(&feature, &world, out)?;
        feature.handle(&liquid_report(LiquidHazard::Cold, 40), &mut world, out)
    });
    assert!(outcome.sent.is_empty(), "{:?}", outcome.sent);
}
