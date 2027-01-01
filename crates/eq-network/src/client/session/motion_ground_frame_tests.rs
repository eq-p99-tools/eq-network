//! Current-state producer through the ordinary owner and existing wire codecs.
#![allow(
    clippy::float_cmp,
    reason = "Exact assigned samples and unchanged ownership are the assertion"
)]
use super::*;
use crate::client::session::{
    control::Stuns,
    feature::testing,
    wire::{EqMac, Titanium, Wire},
};
use eq_network_game::movement::{HeadingUpdate, MovementMode};
use eq_network_game::{movement::MotionAnswer, stamp::Admitted};
use eq_network_game::{movement::MotionCommand, stamp::Stamp};

fn world(start: Instant, wire: &'static dyn Wire) -> World {
    let mut world = World::new(5);
    *world.admitted = Some(start);
    *world.own_spawn = Some(7);
    world.player.admit(testing::player(7));
    let mut owner = MotionSession::new(5, 7, Position::default(), start)
        .unwrap()
        .with_gate(wire.update_gate());
    owner
        .calibrate(
            MotionCalibration {
                units_per_second: 6.,
                velocity_scale: 0.05,
                animation: 12,
                backward: None,
                walk: None,
                strafe: None,
                swim: None,
                swim_backward_units_per_second: None,
                diagonal: DiagonalRates::default(),
            },
            start,
        )
        .unwrap();
    world.body.admit(owner);
    world
}

fn request(start: Instant, ms: u64, x: f32) -> Stamped<MovementRequest> {
    Stamp {
        session_id: 5,
        created: start + Duration::from_millis(ms),
    }
    .on(MovementRequest {
        mode: MovementMode::Forward,
        heading: HeadingUpdate::Rate,
        position: Position {
            x,
            ..Position::default()
        },
        support: None,
        vertical_speed: None,
        history: None,
        asked: true,
        deflected: false,
    })
}

fn received(events: &[ClientEvent]) -> Vec<(Instant, Position, bool)> {
    events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
                event:
                    MotionAnswer::Sent {
                        created,
                        position,
                        refused,
                        ..
                    },
                ..
            })) => Some((*created, *position, refused.is_none())),
            _ => None,
        })
        .collect()
}

#[test]
fn ground_frame_waits_without_publishing_false_acceptance_and_coalesces_a_tap() {
    let start = Instant::now();
    let mut world = world(start, &Titanium);
    for (ms, x, speed, forward, accepted) in [
        (100, 0.10, 2., true, true),
        (116, 0.12, 1., false, false),
        (150, 0.14, 0., false, true),
    ] {
        let request = request(start, ms, x);
        let output = testing::run(|out| {
            Motion::step_with_ground(
                request.as_ref(),
                Some(GroundState::new([speed, 0.], forward).unwrap()),
                request.stamp.created,
                &mut world,
                out,
            )
        });
        output.result.unwrap();
        assert!(output.sent.is_empty() && output.unreliable.is_empty());
        if accepted {
            assert_eq!(
                received(&output.events),
                [(request.stamp.created, request.command.position, true)]
            );
        } else {
            assert!(
                received(&output.events).is_empty(),
                "waiting is not acceptance"
            );
            assert_eq!(world.body.position().unwrap().x, 0.10);
        }
    }
    let output = testing::run(|out| {
        world
            .body
            .heartbeat(start + Duration::from_millis(281), out)
    });
    output.result.unwrap();
    assert_eq!(output.unreliable.len(), 1);
    let owner = world.body.motion_mut().unwrap();
    assert_eq!(owner.position().x, 0.14);
    assert!(!owner.stop_pending());
    let next = testing::run(|out| {
        world
            .body
            .heartbeat(start + Duration::from_millis(282), out)
    });
    next.result.unwrap();
    assert!(next.unreliable.is_empty(), "no special final report");
}

#[test]
fn ground_frame_uses_identical_ordinary_reporting_when_the_observed_fields_match() {
    let start = Instant::now();
    for wire in [&Titanium as &dyn Wire, &EqMac] {
        let (mut old, mut current) = (world(start, wire), world(start, wire));
        let (mut x, mut speed) = (0.0_f32, 0.0_f32);
        for step in 1_u8..=11 {
            let ms = u64::from(step) * 100;
            let released = step == 11;
            // The program's own build-up to a pace of 5.
            speed = if released {
                0.
            } else {
                speed.mul_add(0.625, 5. * 0.375)
            };
            x += speed * 0.1;
            let request = request(start, ms, x);
            let legacy = testing::run_on(wire, |out| {
                Motion::step_at(request.as_ref(), request.stamp.created, &mut old, out)
            });
            let framed = testing::run_on(wire, |out| {
                Motion::step_with_ground(
                    request.as_ref(),
                    Some(GroundState::new([speed, 0.], !released).unwrap()),
                    request.stamp.created,
                    &mut current,
                    out,
                )
            });
            legacy.result.unwrap();
            framed.result.unwrap();
            assert_eq!(legacy.sent, framed.sent);
            assert_eq!(
                legacy.unreliable, framed.unreliable,
                "native packet/cadence changed at {ms}"
            );
            assert_eq!(received(&legacy.events), received(&framed.events));
        }
        for ms in [1101, 1200, 1280, 1281, 1400, 2000] {
            let now = start + Duration::from_millis(ms);
            let legacy = testing::run_on(wire, |out| old.body.heartbeat(now, out));
            let framed = testing::run_on(wire, |out| current.body.heartbeat(now, out));
            legacy.result.unwrap();
            framed.result.unwrap();
            assert_eq!(legacy.unreliable, framed.unreliable);
        }
    }
}

#[test]
fn ground_frame_controls_cannot_hide_velocity_behind_an_unmoved_position() {
    let start = Instant::now();
    for lying in [false, true] {
        let mut world = world(start, &Titanium);
        if lying {
            world.posture.observed(PostureState::Lying);
        } else {
            testing::run(|out| {
                Stuns::observe_at(
                    &Message::Event(WorldEvent::Stun(Some(Duration::from_secs(2)))),
                    start,
                    &mut world,
                    out,
                )
            })
            .result
            .unwrap();
        }
        let request = request(start, 100, 0.);
        let output = testing::run(|out| {
            Motion::step_with_ground(
                request.as_ref(),
                Some(GroundState::new([1., 0.], false).unwrap()),
                request.stamp.created,
                &mut world,
                out,
            )
        });
        output.result.unwrap();
        assert!(output.sent.is_empty() && output.unreliable.is_empty());
        assert_eq!(
            received(&output.events),
            [(request.stamp.created, Position::default(), false)]
        );
        assert_eq!(world.body.position(), Some(Position::default()));
    }
}

#[test]
fn ground_frame_correction_rejects_queued_old_samples_before_any_publication() {
    let start = Instant::now();
    let mut world = world(start, &Titanium);
    let old = request(start, 100, 0.1);
    let corrected = Position {
        x: -1.,
        ..Position::default()
    };
    world
        .correct_own(corrected, start + Duration::from_millis(150))
        .unwrap();
    let output = testing::run(|out| {
        Motion::step_with_ground(
            old.as_ref(),
            Some(GroundState::new([1., 0.], true).unwrap()),
            start + Duration::from_millis(160),
            &mut world,
            out,
        )
    });
    output.result.unwrap();
    assert_eq!(
        output.unreliable,
        Vec::<eq_network_game::command::EncodedCommand>::new()
    );
    assert_eq!(
        received(&output.events),
        [(old.stamp.created, corrected, false)]
    );
    assert_eq!(world.body.position(), Some(corrected));
}

#[test]
fn ground_frame_is_owned_by_the_normal_feature_entry_without_a_new_packet_type() {
    let now = Instant::now();
    let start = now.checked_sub(Duration::from_secs(1)).unwrap();
    let mut world = world(start, &Titanium);
    let motion = Motion::new(false, false, None);
    let command =
        ClientCommand::Step(
            request(start, 1000, 0.1).map(|request| StepCommand::Ground {
                request,
                state: GroundState::new([1., 0.], true).unwrap(),
            }),
        );
    assert!(motion.owns(&command));
    let mut motion = motion;
    // The fixture has already applied this grant for these inventory inputs.
    motion.belongings = Some((
        world.inventory.revision(),
        world.coins.purse,
        world.coins.cursor,
    ));
    let output = testing::run(|out| motion.handle(&command, &mut world, out));
    output.result.unwrap();
    assert_eq!(output.unreliable.len(), 1);
    assert_eq!(
        output.unreliable[0].opcode,
        eq_network_game::movement::POSITION_OPCODE
    );
    assert_eq!(received(&output.events).len(), 1);
}

#[test]
fn ground_frame_packet_counter_matches_transport_submissions_not_local_acceptances() {
    let start = Instant::now();
    let mut world = world(start, &Titanium);
    let output = testing::run(|out| {
        for frame in 1_u32..=600 {
            let created = start + Duration::from_nanos(u64::from(frame) * 16_666_667);
            let mut request = request(start, 0, f32::from(u16::try_from(frame).unwrap()) * 0.1);
            request.stamp.created = created;
            Motion::step_with_ground(
                request.as_ref(),
                Some(GroundState::new([6., 0.], true).unwrap()),
                created,
                &mut world,
                out,
            )
            .unwrap();
            world.body.heartbeat(created, out).unwrap();
        }
        out.log.movement_packets_sent
    });
    assert!((1..40).contains(&output.result));
    assert_eq!(
        output.result,
        u64::try_from(output.unreliable.len()).unwrap()
    );
    assert_eq!(
        output.sent,
        Vec::<eq_network_game::command::EncodedCommand>::new()
    );
    assert!(received(&output.events).len() > output.unreliable.len());
}

#[test]
fn counter_snapshot_boundaries_are_current_timestamped_and_do_not_change_movement() {
    let start = Instant::now();
    let mut recordings = Vec::new();
    for observe in [false, true] {
        let mut world = world(start, &Titanium);
        let mut feature = Motion::new(true, false, None);
        let before = Instant::now();
        let output = testing::run(|out| {
            if observe {
                feature
                    .handle(
                        &ClientCommand::Motion(
                            Stamp::now(5).on(MotionCommand::PacketSnapshot { request_id: 41 }),
                        ),
                        &mut world,
                        out,
                    )
                    .unwrap();
            }
            for frame in 1_u16..=600 {
                let created = start + Duration::from_nanos(u64::from(frame) * 16_666_667);
                let mut request = request(start, 0, f32::from(frame) * 0.1);
                request.stamp.created = created;
                Motion::step_with_ground(
                    request.as_ref(),
                    Some(GroundState::new([6., 0.], true).unwrap()),
                    created,
                    &mut world,
                    out,
                )
                .unwrap();
                world.body.heartbeat(created, out).unwrap();
            }
            let position = world.body.position();
            if observe {
                feature
                    .handle(
                        &ClientCommand::Motion(
                            Stamp::now(5).on(MotionCommand::PacketSnapshot { request_id: 42 }),
                        ),
                        &mut world,
                        out,
                    )
                    .unwrap();
            }
            assert_eq!(world.body.position(), position);
        });
        let after = Instant::now();
        let snapshots: Vec<_> = output
            .events
            .iter()
            .filter_map(|event| match event {
                ClientEvent::MovementPacketSnapshot {
                    session_id,
                    request_id,
                    run_id,
                    sent,
                    observed,
                    unix_timestamp_ms,
                } => Some((
                    *session_id,
                    *request_id,
                    *run_id,
                    *sent,
                    *observed,
                    *unix_timestamp_ms,
                )),
                _ => None,
            })
            .collect();
        if observe {
            assert_eq!(snapshots.len(), 2);
            assert_eq!((snapshots[0].0, snapshots[0].1, snapshots[0].3), (5, 41, 0));
            assert_eq!((snapshots[1].0, snapshots[1].1), (5, 42));
            assert_eq!(snapshots[0].2, snapshots[1].2);
            assert_eq!(
                snapshots[1].3,
                u64::try_from(output.unreliable.len()).unwrap()
            );
            assert!(
                before <= snapshots[0].4
                    && snapshots[0].4 <= snapshots[1].4
                    && snapshots[1].4 <= after
            );
            assert!(snapshots.iter().all(|snapshot| snapshot.5 > 0));
        } else {
            assert_eq!(snapshots, Vec::new());
        }
        recordings.push((output.sent, output.unreliable));
    }
    assert_eq!(
        recordings[0], recordings[1],
        "diagnostic requests changed movement reports"
    );
}

#[test]
fn counter_snapshot_requires_the_exact_live_admission_and_bypasses_motion_refresh() {
    let start = Instant::now();
    for (admitted, session_id) in [(false, 5), (true, 6), (true, 5)] {
        let mut world = world(start, &Titanium);
        if !admitted {
            *world.admitted = None;
        }
        let before = world.body.position();
        let mut feature = Motion::new(true, false, None);
        let output = testing::run(|out| {
            out.log.movement_packets_sent = 7;
            feature
                .handle(
                    &ClientCommand::Motion(
                        Stamp::now(session_id).on(MotionCommand::PacketSnapshot { request_id: 99 }),
                    ),
                    &mut world,
                    out,
                )
                .unwrap();
            assert_eq!(out.log.movement_packets_sent, 7);
        });
        assert_eq!(world.body.position(), before);
        assert_eq!(
            output.sent,
            Vec::<eq_network_game::command::EncodedCommand>::new()
        );
        assert_eq!(
            output.unreliable,
            Vec::<eq_network_game::command::EncodedCommand>::new()
        );
        let snapshots = output
            .events
            .iter()
            .filter(|event| matches!(event, ClientEvent::MovementPacketSnapshot { .. }))
            .count();
        assert_eq!(snapshots, usize::from(admitted && session_id == 5));
        if admitted && session_id == 5 {
            assert_eq!(
                output.events.len(),
                1,
                "snapshot refreshed movement prerequisites"
            );
        }
    }
}

#[test]
fn ground_frames_keep_moving_after_a_speed_change_mid_session() {
    // A run speed buff landing mid-session (Spirit of Wolf on a live run)
    // once refused every later ground frame, so the player snapped back
    // and stayed stuck until a relog.
    let start = Instant::now();
    let mut world = world(start, &Titanium);
    let step = |world: &mut World, ms: u64, x: f32, speed: f32| {
        let request = request(start, ms, x);
        let output = testing::run(|out| {
            Motion::step_with_ground(
                request.as_ref(),
                Some(GroundState::new([speed, 0.], true).unwrap()),
                request.stamp.created,
                world,
                out,
            )
        });
        output.result.unwrap();
        received(&output.events)
    };
    let (mut x, mut speed) = (0., 0.);
    let mut run = |world: &mut World, grant: f32, from: u64, to: u64| {
        for ms in (from..=to).step_by(50) {
            speed = f32::mul_add(speed, 0.625, grant * 0.375);
            x += speed * 0.05;
            assert_eq!(
                step(world, ms, x, speed),
                [(
                    start + Duration::from_millis(ms),
                    Position {
                        x,
                        ..Position::default()
                    },
                    true
                )]
            );
        }
        speed
    };
    assert!((run(&mut world, 6., 100, 1000) - 6.).abs() < 0.01);
    let slow = world.body.motion_mut().unwrap().calibration().unwrap();
    let grant = |world: &mut World, units_per_second: f32, ms: u64| {
        world
            .body
            .motion_mut()
            .unwrap()
            .calibrate(
                MotionCalibration {
                    units_per_second,
                    ..slow
                },
                start + Duration::from_millis(ms),
            )
            .unwrap();
    };
    grant(&mut world, 9., 1025);
    assert!((run(&mut world, 9., 1050, 3000) - 9.).abs() < 0.01);
    // The buff fading is another change, measured the same way.
    grant(&mut world, 6., 3025);
    assert!((run(&mut world, 6., 3050, 5000) - 6.).abs() < 0.01);
}

/// A seated player at the session's first point.
fn seated(start: Instant) -> World {
    let mut world = world(start, &Titanium);
    testing::run(|out| world.posture.set(7, Posture::Sitting, out))
        .result
        .unwrap();
    world
}

fn stamp(start: Instant, ms: u64) -> Stamp {
    Stamp {
        session_id: 5,
        created: start + Duration::from_millis(ms),
    }
}

#[test]
fn a_turn_faces_the_seated_player_at_the_session_point_and_stands_no_one() {
    // Titanium's turn keys only rotate a seated player (0x4a2019, 0x4a2347).
    let start = Instant::now();
    let mut world = seated(start);
    let origin = world.body.position().unwrap();
    for (ms, heading, update) in [
        (100, 40., HeadingUpdate::Rate),
        (300, 90., HeadingUpdate::Rate),
        // The still update between turns.
        (500, 90., HeadingUpdate::Rate),
    ] {
        let at = stamp(start, ms);
        let output = testing::run_on(&Titanium, |out| {
            Motion::turn(at, heading, update, at.created, &mut world, out)
        });
        output.result.unwrap();
        let faced = Position { heading, ..origin };
        assert_eq!(
            received(&output.events),
            [(at.created, faced, true)],
            "{:?}",
            output.events
        );
        assert_eq!(
            world.body.position(),
            Some(faced),
            "the session's own point"
        );
        assert_eq!(world.posture.current(), Some(PostureState::Sitting));
        assert!(output.sent.is_empty(), "no Standing appearance");
    }
}

#[test]
fn a_turn_is_paced_as_a_still_ground_frame_is() {
    let start = Instant::now();
    let mut world = seated(start);
    let first = stamp(start, 100);
    testing::run(|out| {
        Motion::turn(
            first,
            10.,
            HeadingUpdate::Rate,
            first.created,
            &mut world,
            out,
        )
    })
    .result
    .unwrap();
    // Inside the minimum interval the turn waits: no answer and no change.
    let early = stamp(start, 110);
    let output = testing::run(|out| {
        Motion::turn(
            early,
            20.,
            HeadingUpdate::Rate,
            early.created,
            &mut world,
            out,
        )
    });
    output.result.unwrap();
    assert!(received(&output.events).is_empty(), "{:?}", output.events);
    assert_eq!(world.body.position().unwrap().heading, 10.);
}

#[test]
fn a_turn_goes_through_the_feature_entry_and_a_rider_has_none() {
    let start = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
    let mut world = seated(start);
    let mut motion = Motion::new(false, false, None);
    let turn = |ms| {
        ClientCommand::Step(stamp(start, ms).on(StepCommand::Turn {
            heading: 40.,
            update: HeadingUpdate::Rate,
        }))
    };
    // The movement owner answers it, as it answers a frame.
    let output = testing::run(|out| motion.handle(&turn(1000), &mut world, out));
    output.result.unwrap();
    assert_eq!(received(&output.events).len(), 1, "{:?}", output.events);
    assert_eq!(world.posture.current(), Some(PostureState::Sitting));

    // A rider's point is its carrier's to move.
    let mut boat = testing::spawn(8, eq_network_game::world::SpawnKind::Npc);
    boat.race = 141;
    world.carriers.observe(
        &WorldEvent::Spawns(vec![boat]),
        eq_network_game::GameDialect::Titanium,
        start,
    );
    let sample = world.carriers.latest(8).unwrap().sample();
    world
        .body
        .write(&OWNER)
        .record_carrier_support(Some(sample));
    let at = world.body.position();
    let output = testing::run(|out| motion.handle(&turn(1000), &mut world, out));
    output.result.unwrap();
    assert_eq!(world.body.position(), at);
    assert!(
        output.events.iter().any(|event| matches!(
            event,
            ClientEvent::Diagnostic(text) if text.contains("Rejected Turn")
        )),
        "{:?}",
        output.events
    );
}

#[test]
fn rest_facts_retry_only_a_matching_unfinished_stop() {
    let start = Instant::now();
    let mut world = world(start, &Titanium);
    let mut motion = Motion::new(true, true, None);
    motion.belongings = Some((
        world.inventory.revision(),
        world.coins.purse,
        world.coins.cursor,
    ));
    let first = request(start, 100, 0.4);
    let at = first.command.position;
    let output = testing::run(|out| {
        Motion::step_at(first.as_ref(), first.stamp.created, &mut world, out)?;
        world
            .body
            .heartbeat(start + Duration::from_millis(300), out)
    });
    output.result.unwrap();
    assert_eq!(world.body.stop_pending(), Some(true));
    for (ms, position, expected) in [
        (100, at, None),
        (310, Position { heading: 2., ..at }, None),
        (370, Position { x: 0.41, ..at }, None),
        (430, at, Some(false)),
        (490, at, Some(false)),
        (850, at, Some(true)),
    ] {
        let stamp = request(start, ms, 0.).stamp;
        let command = ClientCommand::Motion(stamp.on(MotionCommand::AtRest { position }));
        let output = testing::run(|out| {
            // A queued observation that has grown stale must not pay the stop.
            out.now = if expected == Some(false) {
                stamp.created + Duration::from_millis(300)
            } else {
                stamp.created
            };
            motion.carry_out(&command, &mut world, out)
        });
        output.result.unwrap();
        assert_eq!(
            received(&output.events),
            expected
                .map(|ok| (stamp.created, at, ok))
                .into_iter()
                .collect::<Vec<_>>(),
            "at {ms}: {:?}",
            output.events
        );
        if position != at {
            assert_eq!(output.events.len(), usize::from(ms == 310));
        }
        assert_eq!(world.body.position(), Some(at));
        if expected != Some(true) {
            assert_eq!(world.body.stop_pending(), Some(true));
        }
    }
    testing::run(|out| {
        world
            .body
            .heartbeat(start + Duration::from_millis(1100), out)
    })
    .result
    .unwrap();
    assert_eq!(world.body.stop_pending(), Some(false));
}

#[test]
fn rest_facts_for_a_minute_leave_only_the_usual_heartbeats() {
    let start = Instant::now();
    let (mut idle, mut control) = (world(start, &Titanium), world(start, &Titanium));
    let mut motion = Motion::new(true, true, None);
    motion.belongings = Some((
        idle.inventory.revision(),
        idle.coins.purse,
        idle.coins.cursor,
    ));
    let mut total = 0;
    for step in 1..=1200 {
        let stamp = request(start, step * 50, 0.).stamp;
        let output = testing::run(|out| {
            out.now = stamp.created;
            let command = ClientCommand::Motion(stamp.on(MotionCommand::AtRest {
                position: Position::default(),
            }));
            motion.carry_out(&command, &mut idle, out).unwrap();
            idle.body.heartbeat(stamp.created, out)
        });
        output.result.unwrap();
        let usual = testing::run(|out| control.body.heartbeat(stamp.created, out));
        usual.result.unwrap();
        total += usual.unreliable.len();
        assert!(output.events.is_empty() && output.sent.is_empty());
        assert_eq!(output.unreliable.len(), usual.unreliable.len());
    }
    assert!(total > 0);
    assert_eq!(idle.body.motion_mut().unwrap().sampled(), start);
}
