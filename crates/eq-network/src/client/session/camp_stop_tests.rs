//! Deterministic production-owner timing; no sleeps, captures or server ACKs.
use super::*;
use crate::client::session::{
    feature::{testing, Sink},
    wire::{EqMac, Titanium, Wire},
};
use crate::client::{ClientConfig, Events};
use eq_network_game::{
    command::EncodedCommand,
    movement::{
        DiagonalRates, MotionCalibration, MotionSession, MovementMode, MovementRequest,
        PositionPacket,
    },
    quarm,
    request::Sender,
    world::Position,
    GameDialect,
};

#[derive(Default)]
struct Recording {
    /// One order across reliable/unreliable submissions, including failures.
    order: Vec<(bool, EncodedCommand)>,
    fail_stop: bool,
    fail_camp: bool,
}

impl Sink for Recording {
    fn send(&mut self, packet: &EncodedCommand) -> Result<()> {
        self.order.push((true, packet.clone()));
        if self.fail_camp {
            anyhow::bail!("synthetic camp transport failure");
        }
        Ok(())
    }

    fn send_unreliable(&mut self, packet: &EncodedCommand) -> Result<()> {
        self.order.push((false, packet.clone()));
        if self.fail_stop {
            anyhow::bail!("synthetic stop transport failure");
        }
        Ok(())
    }

    fn last_received_seconds(&self) -> u64 {
        0
    }
}

/// Real feature output with one ordered sink; tests inspect local submission.
fn with_out<R>(
    wire: &'static dyn Wire,
    sink: &mut Recording,
    step: impl FnOnce(&mut Out<'_, '_>) -> R,
) -> (R, Vec<ClientEvent>) {
    let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "Tester");
    let mut events = Vec::new();
    let result = {
        let mut handler = |event| {
            events.push(event);
            Ok(())
        };
        let mut log = Events::new(&config, &mut handler);
        step(&mut Out {
            now: Instant::now(),
            wire,
            sink,
            log: &mut log,
            sender: Sender {
                name: "Tester",
                spawn_id: Some(7),
            },
        })
    };
    (result, events)
}

fn at(start: Instant, ms: u64) -> Instant {
    start + Duration::from_millis(ms)
}

fn assert_abandoned(events: &[ClientEvent]) {
    assert!(
        matches!(
            events,
            [ClientEvent::World(WorldEvent::Camp(
                CampStatus::Abandoned { by: CampEnd::Other }
            ))]
        ),
        "{events:?}"
    );
}

fn request(created: Instant, position: Position) -> ClientCommand {
    ClientCommand::Step(
        Stamp {
            session_id: 5,
            created,
        }
        .on(StepCommand::Move(MovementRequest {
            mode: MovementMode::Forward,
            heading: eq_network_game::movement::HeadingUpdate::Rate,
            position,
            support: None,
            vertical_speed: None,
            history: None,
            asked: true,
            deflected: false,
        })),
    )
}

/// The same step, moving a player who asks for nothing.
fn unasked(mut command: ClientCommand) -> ClientCommand {
    if let ClientCommand::Step(Stamped {
        command: StepCommand::Move(request),
        ..
    }) = &mut command
    {
        request.asked = false;
    }
    command
}

/// Submit through the real movement owner and current generation/sink.
fn move_owner(
    world: &mut World,
    command: &ClientCommand,
    now: Instant,
    out: &mut Out<'_, '_>,
) -> Result<()> {
    let ClientCommand::Step(Stamped {
        stamp,
        command: StepCommand::Move(request),
    }) = command
    else {
        unreachable!()
    };
    world
        .body
        .motion_mut()
        .unwrap()
        .send_move_sample(stamp.on(request), now, |sample| {
            out.request_unreliable_or_end(&Request::Position(*sample))
        })
}

fn walking(start: Instant) -> World {
    walking_on(start, &EqMac, 100)
}

fn walking_on(start: Instant, wire: &'static dyn Wire, first_ms: u64) -> World {
    let mut motion = MotionSession::new(5, 7, Position::default(), start)
        .unwrap()
        .with_gate(wire.update_gate());
    motion
        .calibrate(
            MotionCalibration {
                swim_backward_units_per_second: None,
                swim: None,
                diagonal: DiagonalRates::default(),
                units_per_second: 6.0,
                velocity_scale: 0.05,
                animation: 12,
                backward: None,
                walk: None,
                strafe: None,
            },
            start,
        )
        .unwrap();
    let mut world = World::new(5);
    *world.admitted = Some(start);
    world.player.admit(testing::player(7));
    *world.own_spawn = Some(7);
    world.body.admit(motion);
    let command = request(
        at(start, first_ms),
        Position {
            x: 0.5,
            ..Position::default()
        },
    );
    with_out(wire, &mut Recording::default(), |out| {
        move_owner(&mut world, &command, at(start, first_ms), out)
    })
    .0
    .unwrap();
    world
}

fn queued(start: Instant) -> (World, Camp) {
    let world = walking(start);
    let mut camp = Camp::default();
    let mut sink = Recording::default();
    let (result, events) = with_out(&EqMac, &mut sink, |out| {
        camp.request(at(start, 133), &world, out)
    });
    result.unwrap();
    assert_eq!(sink.order, Vec::new());
    assert!(events.is_empty(), "{events:?}");
    assert!(matches!(camp.phase, Phase::WaitingForStop { .. }));
    (world, camp)
}

/// The production server feature list runs Motion's timer before Camp's.
fn pass(camp: &mut Camp, world: &mut World, now: Instant, out: &mut Out<'_, '_>) -> Result<()> {
    world.body.heartbeat(now, out)?;
    camp.tick(now, world, out)
}

fn accept_trailing_stop(world: &mut World, camp: &mut Camp, start: Instant) {
    let stop = request(at(start, 200), world.body.position().unwrap());
    let mut sink = Recording::default();
    with_out(&EqMac, &mut sink, |out| {
        camp.notice(&stop, world, out)?;
        move_owner(world, &stop, at(start, 200), out)
    })
    .0
    .unwrap();
    assert_eq!(sink.order, Vec::new(), "held stop cannot bypass spacing");
}

#[test]
fn the_33ms_camp_waits_for_the_100ms_trailing_stop_and_paced_submission() {
    let start = Instant::now();
    let (mut world, mut camp) = queued(start);
    accept_trailing_stop(&mut world, &mut camp, start);
    let mut sink = Recording::default();
    with_out(&EqMac, &mut sink, |out| {
        pass(&mut camp, &mut world, at(start, 250), out)
    })
    .0
    .unwrap();
    assert_eq!(sink.order, Vec::new());
    let (result, events) = with_out(&EqMac, &mut sink, |out| {
        pass(&mut camp, &mut world, at(start, 251), out)
    });
    result.unwrap();
    assert_eq!(sink.order.len(), 2);
    assert!(!sink.order[0].0);
    assert_eq!(sink.order[0].1.opcode, quarm::ZONE_CLIENT_UPDATE);
    assert_eq!(sink.order[0].1.body[2], 0, "actual stop animation");
    assert_eq!(sink.order[1], (true, quarm::camp()));
    assert!(matches!(
        events.as_slice(),
        [ClientEvent::World(WorldEvent::Camp(CampStatus::Preparing))]
    ));
    assert!(!camp.logout_due(at(start, 30_250)));
    assert!(camp.logout_due(at(start, 30_251)));
}

#[test]
fn current_ground_glide_finishes_camping_without_a_special_endpoint_report() {
    use eq_network_game::movement::{GroundSampleResult, GroundState};
    let start = Instant::now();
    let mut world = walking_on(start, &Titanium, 300);
    let mut camp = Camp::default();
    let mut sink = Recording::default();
    with_out(&Titanium, &mut sink, |out| {
        camp.request(at(start, 333), &world, out)
    })
    .0
    .unwrap();
    assert!(matches!(camp.phase, Phase::WaitingForStop { .. }));
    for (ms, x, speed) in [(350, 0.52, 1.), (400, 0.53, 0.), (416, 0.53, 0.)] {
        let request = eq_network_game::stamp::Stamp {
            session_id: 5,
            created: at(start, ms),
        }
        .on(MovementRequest::new(
            MovementMode::Forward,
            Position {
                x,
                ..Position::default()
            },
        ));
        let state = GroundState::new([speed, 0.], false).unwrap();
        let command = ClientCommand::Step(
            request
                .clone()
                .map(|request| StepCommand::Ground { request, state }),
        );
        with_out(&Titanium, &mut sink, |out| -> Result<()> {
            camp.notice(&command, &mut world, out)?;
            let owner = world.body.motion_mut().unwrap();
            let admitted = owner.try_send_ground_sample(
                request.as_ref(),
                state,
                request.stamp.created,
                |p| out.request_unreliable_or_end(&Request::Position(*p)),
            )?;
            if admitted == GroundSampleResult::WaitingForInterval {
                owner.observe_ground_input(
                    request.stamp,
                    request.command.mode,
                    false,
                    request.stamp.created,
                )?;
            }
            Ok(())
        })
        .0
        .unwrap();
        assert!(matches!(camp.phase, Phase::WaitingForStop { .. }));
    }
    assert!(
        sink.order.is_empty(),
        "the ordinary native spacing still holds"
    );
    with_out(&Titanium, &mut sink, |out| {
        pass(&mut camp, &mut world, at(start, 581), out)
    })
    .0
    .unwrap();
    assert_eq!(
        sink.order.len(),
        2,
        "one ordinary current-state report, then camp"
    );
    assert!(!sink.order[0].0 && sink.order[1].0);
    assert!(matches!(camp.phase, Phase::Preparing(_)));
    with_out(&Titanium, &mut sink, |out| {
        world.body.heartbeat(at(start, 582), out)
    })
    .0
    .unwrap();
    assert_eq!(sink.order.len(), 2, "no extra stopped report");
}

#[test]
fn without_the_hosts_stop_the_camp_waits_and_a_stall_sends_nothing() {
    let start = Instant::now();
    let (mut world, mut camp) = queued(start);
    let mut sink = Recording::default();
    // A gap without input never stops a moving player, so nothing goes out
    // and the camp keeps waiting.
    for ms in [349, 350, 1_000, 30_000] {
        with_out(&EqMac, &mut sink, |out| {
            pass(&mut camp, &mut world, at(start, ms), out)
        })
        .0
        .unwrap();
    }
    assert_eq!(sink.order, Vec::new());
    assert!(matches!(camp.phase, Phase::WaitingForStop { .. }));
    // The host's own stop lets the camp go after it.
    accept_trailing_stop(&mut world, &mut camp, start);
    with_out(&EqMac, &mut sink, |out| {
        pass(&mut camp, &mut world, at(start, 30_100), out)
    })
    .0
    .unwrap();
    assert_eq!(sink.order.len(), 2);
    assert_eq!(sink.order[0].1.body[2], 0, "actual stop animation");
    assert_eq!(sink.order[1], (true, quarm::camp()));
}

#[test]
fn new_movement_including_same_stamp_intent_cancels_without_a_standing_packet() {
    let start = Instant::now();
    for (ms, x, heading) in [(100, 0.5, 0.0), (200, 0.6, 0.0), (200, 0.6, 1.0)] {
        let (mut world, mut camp) = queued(start);
        let command = request(
            at(start, ms),
            Position {
                x,
                heading,
                ..Position::default()
            },
        );
        let mut sink = Recording::default();
        with_out(&EqMac, &mut sink, |out| {
            camp.notice(&command, &mut world, out)
        })
        .0
        .unwrap();
        assert!(!camp.active());
        assert_eq!(sink.order, Vec::new());
        with_out(&EqMac, &mut sink, |out| {
            pass(&mut camp, &mut world, at(start, 350), out)
        })
        .0
        .unwrap();
        assert!(sink
            .order
            .iter()
            .all(|(_, packet)| packet.opcode != quarm::camp().opcode));
    }
}

#[test]
fn a_refused_trailing_stop_cannot_be_replaced_by_a_later_idle_stop() {
    let start = Instant::now();
    let (mut world, mut camp) = queued(start);
    let stop = request(at(start, 120), world.body.position().unwrap());
    let mut sink = Recording::default();
    let (result, _) = with_out(&EqMac, &mut sink, |out| {
        camp.notice(&stop, &mut world, out)?;
        move_owner(&mut world, &stop, at(start, 133), out)
    });
    assert!(
        result.is_err(),
        "20ms proposal violates the real sample guard"
    );
    with_out(&EqMac, &mut sink, |out| {
        camp.tick(at(start, 133), &mut world, out)
    })
    .0
    .unwrap();
    assert!(!camp.active());
    with_out(&EqMac, &mut sink, |out| {
        pass(&mut camp, &mut world, at(start, 350), out)
    })
    .0
    .unwrap();
    assert!(sink
        .order
        .iter()
        .all(|(_, packet)| packet.opcode != quarm::camp().opcode));
}

struct RefusePosition;
struct RefuseCamp;

impl Wire for RefusePosition {
    fn dialect(&self) -> GameDialect {
        GameDialect::EqMac
    }
    fn window_closes(&self) -> eq_network_game::exchange::WindowCloses {
        EqMac.window_closes()
    }
    fn reaches(&self) -> &'static eq_network_game::reach::Reaches {
        EqMac.reaches()
    }
    fn update_counter(&self) -> eq_network_game::movement::UpdateCounter {
        EqMac.update_counter()
    }
    fn encode(&self, request: &Request, sender: Sender<'_>) -> Result<EncodedCommand> {
        if matches!(request, Request::Position(_)) {
            anyhow::bail!("synthetic position codec refusal");
        }
        EqMac.encode(request, sender)
    }
}

impl Wire for RefuseCamp {
    fn dialect(&self) -> GameDialect {
        GameDialect::EqMac
    }
    fn window_closes(&self) -> eq_network_game::exchange::WindowCloses {
        EqMac.window_closes()
    }
    fn reaches(&self) -> &'static eq_network_game::reach::Reaches {
        EqMac.reaches()
    }
    fn update_counter(&self) -> eq_network_game::movement::UpdateCounter {
        EqMac.update_counter()
    }
    fn encode(&self, request: &Request, sender: Sender<'_>) -> Result<EncodedCommand> {
        if matches!(request, Request::Camp) {
            anyhow::bail!("synthetic camp codec refusal");
        }
        EqMac.encode(request, sender)
    }
}

#[test]
fn failed_stop_encoding_or_transport_never_reaches_camp_or_preparing() {
    let start = Instant::now();
    for wire in [&RefusePosition as &dyn Wire, &EqMac] {
        let (mut world, mut camp) = queued(start);
        accept_trailing_stop(&mut world, &mut camp, start);
        let mut sink = Recording {
            fail_stop: true,
            ..Recording::default()
        };
        let (result, events) = with_out(wire, &mut sink, |out| {
            pass(&mut camp, &mut world, at(start, 251), out)
        });
        assert!(result.is_err());
        assert!(events.is_empty(), "{events:?}");
        assert!(sink.order.iter().all(|(reliable, _)| !reliable));
        assert_eq!(world.body.stop_pending(), Some(true));
        with_out(&EqMac, &mut sink, |out| {
            camp.tick(at(start, 500), &mut world, out)
        })
        .0
        .unwrap();
        assert!(matches!(camp.phase, Phase::WaitingForStop { .. }));
        assert!(sink.order.iter().all(|(reliable, _)| !reliable));
    }
}

#[test]
fn failed_camp_encoding_or_transport_leaves_no_timer_or_replayable_intent() {
    let start = Instant::now();
    for wire in [&RefuseCamp as &dyn Wire, &EqMac] {
        let (mut world, mut camp) = queued(start);
        accept_trailing_stop(&mut world, &mut camp, start);
        let mut sink = Recording::default();
        with_out(&EqMac, &mut sink, |out| {
            world.body.heartbeat(at(start, 350), out)
        })
        .0
        .unwrap();
        sink.fail_camp = true;
        let (result, events) = with_out(wire, &mut sink, |out| {
            camp.tick(at(start, 350), &mut world, out)
        });
        assert!(result.is_err());
        assert!(events.is_empty(), "{events:?}");
        assert!(!camp.active());
        let attempts = sink.order.len();
        sink.fail_camp = false;
        with_out(&EqMac, &mut sink, |out| {
            camp.tick(at(start, 500), &mut world, out)
        })
        .0
        .unwrap();
        assert_eq!(sink.order.len(), attempts);
    }
}

#[test]
fn admission_withdrawal_correction_and_owner_replacement_cancel_pending_camp() {
    let start = Instant::now();
    for boundary in 0..8 {
        let (mut world, mut camp) = queued(start);
        match boundary {
            0 => world = World::new(6),
            1 => *world.admitted = Some(at(start, 1)),
            2 => world.body.motion_mut().unwrap().withdraw(),
            3 => world
                .body
                .motion_mut()
                .unwrap()
                .correct(Position::default(), at(start, 150))
                .unwrap(),
            4 => world.body.suspend(),
            5 => {
                let calibration = world.body.motion_mut().unwrap().calibration().unwrap();
                let mut replacement =
                    MotionSession::new(5, 7, Position::default(), at(start, 150)).unwrap();
                replacement.calibrate(calibration, at(start, 150)).unwrap();
                world.body.admit(replacement);
            }
            6 => *world.admitted = None,
            7 => world.lifecycle.mark_dead(),
            _ => unreachable!(),
        }
        let mut sink = Recording::default();
        let (result, events) = with_out(&EqMac, &mut sink, |out| {
            camp.tick(at(start, 350), &mut world, out)
        });
        result.unwrap();
        assert_abandoned(&events);
        assert!(!camp.active());
        assert_eq!(sink.order, Vec::new());
        let (result, events) = with_out(&EqMac, &mut sink, |out| {
            camp.tick(at(start, 351), &mut world, out)
        });
        result.unwrap();
        assert!(events.is_empty());
        assert_eq!(sink.order, Vec::new());
    }
}

#[test]
fn real_death_or_zone_offer_discards_waiting_without_submitting_camp() {
    use eq_network_game::zoning::{Death, ZoneOffer};

    let start = Instant::now();
    for event in [
        WorldEvent::Death(Death {
            spawn_id: 7,
            killer_id: 0,
            corpse_id: 0,
            bind_zone_id: 0,
            killing_blow: None,
            corpse_name: None,
        }),
        WorldEvent::ZoneTransfer(ZoneOffer {
            zone_id: 4,
            instance_id: 0,
            position: Position::default(),
            reason: 0,
            to_bind: false,
            solicited: true,
        }),
    ] {
        let (mut world, mut camp) = queued(start);
        let mut sink = Recording::default();
        let message = Message::Event(event);
        let (result, events) = with_out(&EqMac, &mut sink, |out| {
            camp.observe(&message, &mut world, out)
        });
        result.unwrap();
        assert_abandoned(&events);
        assert!(!camp.active());
        let (result, events) = with_out(&EqMac, &mut sink, |out| {
            camp.observe(&message, &mut world, out)?;
            world.lifecycle.mark_dead();
            camp.tick(at(start, 349), &mut world, out)?;
            pass(&mut camp, &mut world, at(start, 350), out)
        });
        result.unwrap();
        assert!(events.is_empty(), "overlapping cancellation: {events:?}");
        assert!(sink
            .order
            .iter()
            .all(|(_, p)| p.opcode != quarm::camp().opcode));
    }
}

#[test]
fn withdrawn_motion_cannot_turn_a_new_camp_into_an_unguarded_submission() {
    let start = Instant::now();
    let mut world = walking(start);
    world.body.motion_mut().unwrap().withdraw();
    let mut camp = Camp::default();
    let mut sink = Recording::default();
    let (result, events) = with_out(&EqMac, &mut sink, |out| {
        camp.request(at(start, 133), &world, out)
    });
    result.unwrap();
    assert!(!camp.active());
    assert_eq!(sink.order, Vec::new());
    assert!(matches!(
        events.as_slice(),
        [ClientEvent::World(WorldEvent::Camp(CampStatus::Rejected(
            _
        )))]
    ));
}

#[test]
fn invalidation_clears_waiting_before_a_failed_notification_and_never_replays() {
    let start = Instant::now();
    let (mut world, mut camp) = queued(start);
    world.body.suspend();
    let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "Tester");
    let mut sink = Recording::default();
    let mut calls = 0;
    let result = {
        let mut handler = |event| {
            assert_abandoned(&[event]);
            calls += 1;
            anyhow::bail!("synthetic notification failure")
        };
        let mut log = Events::new(&config, &mut handler);
        camp.tick(
            at(start, 350),
            &mut world,
            &mut Out {
                now: Instant::now(),
                wire: &EqMac,
                sink: &mut sink,
                log: &mut log,
                sender: Sender {
                    name: "Tester",
                    spawn_id: Some(7),
                },
            },
        )
    };
    assert!(result.is_err());
    assert_eq!(calls, 1);
    assert!(!camp.active());
    let (result, events) = with_out(&EqMac, &mut sink, |out| {
        world.lifecycle.mark_dead();
        camp.tick(at(start, 500), &mut world, out)
    });
    result.unwrap();
    assert!(events.is_empty());
    assert_eq!(sink.order, Vec::new());
}

#[test]
fn overlapping_invalidation_transfer_and_death_notify_once_in_either_order() {
    use eq_network_game::zoning::{Death, ZoneOffer};
    let start = Instant::now();
    for invalidate_first in [true, false] {
        let (mut world, mut camp) = queued(start);
        let mut sink = Recording::default();
        let (result, events) = with_out(&EqMac, &mut sink, |out| {
            if invalidate_first {
                world.body.suspend();
                camp.tick(at(start, 350), &mut world, out)?;
            }
            camp.observe(
                &Message::Event(WorldEvent::ZoneTransfer(ZoneOffer {
                    zone_id: 4,
                    instance_id: 0,
                    position: Position::default(),
                    reason: 0,
                    to_bind: false,
                    solicited: true,
                })),
                &mut world,
                out,
            )?;
            camp.observe(
                &Message::Event(WorldEvent::Death(Death {
                    spawn_id: 7,
                    killer_id: 0,
                    corpse_id: 0,
                    bind_zone_id: 0,
                    killing_blow: None,
                    corpse_name: None,
                })),
                &mut world,
                out,
            )?;
            world.lifecycle.mark_dead();
            camp.tick(at(start, 351), &mut world, out)
        });
        result.unwrap();
        assert_abandoned(&events);
        assert!(!camp.active());
        assert_eq!(sink.order, Vec::new());
    }
}

fn titanium_queued(start: Instant) -> (World, Camp) {
    let world = walking_on(start, &Titanium, 300);
    let mut camp = Camp::default();
    let mut sink = Recording::default();
    let (result, events) = with_out(&Titanium, &mut sink, |out| {
        camp.request(at(start, 333), &world, out)
    });
    result.unwrap();
    assert!(events.is_empty());
    assert_eq!(sink.order, Vec::new());
    assert!(matches!(camp.phase, Phase::WaitingForStop { .. }));
    (world, camp)
}

fn titanium_stop(world: &mut World, camp: &mut Camp, start: Instant) {
    let stop = request(at(start, 400), world.body.position().unwrap());
    let mut sink = Recording::default();
    let (result, events) = with_out(&Titanium, &mut sink, |out| {
        camp.notice(&stop, world, out)?;
        move_owner(world, &stop, at(start, 400), out)
    });
    result.unwrap();
    assert!(events.is_empty());
    assert!(sink.order.is_empty(), "the gate must hold the stop");
    assert_eq!(world.body.stop_pending(), Some(true));
}

#[test]
fn titanium_flagged_submits_the_paced_stop_before_camp_and_starts_the_timer_then() {
    let start = Instant::now();
    let (mut world, mut camp) = titanium_queued(start);
    titanium_stop(&mut world, &mut camp, start);
    let mut sink = Recording::default();
    let (result, events) = with_out(&Titanium, &mut sink, |out| {
        pass(&mut camp, &mut world, at(start, 580), out)
    });
    result.unwrap();
    assert_eq!(sink.order, Vec::new());
    assert!(events.is_empty());
    let (result, events) = with_out(&Titanium, &mut sink, |out| {
        pass(&mut camp, &mut world, at(start, 581), out)
    });
    result.unwrap();
    let stop = PositionPacket {
        spawn_id: 7,
        sequence: 1,
        position: world.body.position().unwrap(),
        delta: [0.0; 3],
        animation: 0,
        delta_heading: 0,
    }
    .packet()
    .unwrap();
    assert_eq!(
        sink.order,
        [
            (false, stop),
            (true, eq_network_game::command::titanium_camp())
        ]
    );
    assert!(matches!(
        events.as_slice(),
        [ClientEvent::World(WorldEvent::Camp(CampStatus::Preparing))]
    ));
    assert!(!camp.logout_due(at(start, 30_580)));
    assert!(camp.logout_due(at(start, 30_581)));
    let (result, events) = with_out(&Titanium, &mut sink, |out| {
        pass(&mut camp, &mut world, at(start, 1_580), out)
    });
    result.unwrap();
    assert!(events.is_empty());
    assert_eq!(
        sink.order.len(),
        3,
        "ordinary stationary heartbeat continues"
    );
    assert!(!sink.order[2].0);
    assert_eq!(world.body.stop_pending(), Some(false));
    assert!(matches!(camp.phase, Phase::Preparing(_)));
}

struct RefuseTitaniumPosition;

impl Wire for RefuseTitaniumPosition {
    fn dialect(&self) -> GameDialect {
        GameDialect::Titanium
    }
    fn window_closes(&self) -> eq_network_game::exchange::WindowCloses {
        Titanium.window_closes()
    }
    fn reaches(&self) -> &'static eq_network_game::reach::Reaches {
        Titanium.reaches()
    }
    fn update_counter(&self) -> eq_network_game::movement::UpdateCounter {
        Titanium.update_counter()
    }
    fn encode(&self, request: &Request, sender: Sender<'_>) -> Result<EncodedCommand> {
        if matches!(request, Request::Position(_)) {
            anyhow::bail!("synthetic Titanium position codec refusal");
        }
        Titanium.encode(request, sender)
    }
}

#[test]
fn titanium_flagged_failed_stop_never_submits_camp_or_starts_its_timer() {
    let start = Instant::now();
    for wire in [&RefuseTitaniumPosition as &dyn Wire, &Titanium] {
        let (mut world, mut camp) = titanium_queued(start);
        titanium_stop(&mut world, &mut camp, start);
        let mut sink = Recording {
            fail_stop: true,
            ..Recording::default()
        };
        let (result, events) = with_out(wire, &mut sink, |out| {
            pass(&mut camp, &mut world, at(start, 581), out)
        });
        assert!(result.is_err());
        assert!(events.is_empty());
        assert!(sink.order.iter().all(|(reliable, _)| !reliable));
        assert_eq!(world.body.stop_pending(), Some(true));
        let (result, events) = with_out(&Titanium, &mut sink, |out| {
            camp.tick(at(start, 600), &mut world, out)
        });
        result.unwrap();
        assert!(events.is_empty());
        assert!(matches!(camp.phase, Phase::WaitingForStop { .. }));
        assert!(!camp.logout_due(at(start, 31_000)));
    }
}

#[test]
fn titanium_flagged_refused_stop_or_new_movement_cancels_before_camp() {
    let start = Instant::now();
    for refused in [true, false] {
        let (mut world, mut camp) = titanium_queued(start);
        let command = request(
            at(start, if refused { 320 } else { 400 }),
            Position {
                x: if refused { 0.5 } else { 0.6 },
                ..Position::default()
            },
        );
        let mut sink = Recording::default();
        let (result, events) = with_out(&Titanium, &mut sink, |out| {
            camp.notice(&command, &mut world, out)?;
            if refused {
                assert!(move_owner(&mut world, &command, at(start, 333), out).is_err());
                camp.tick(at(start, 333), &mut world, out)?;
            }
            Ok::<_, anyhow::Error>(())
        });
        result.unwrap();
        assert!(matches!(
            events.as_slice(),
            [ClientEvent::World(WorldEvent::Camp(
                CampStatus::Abandoned { .. }
            ))]
        ));
        assert!(!camp.active());
        assert_eq!(sink.order, Vec::new());
        let (result, events) = with_out(&Titanium, &mut sink, |out| {
            pass(&mut camp, &mut world, at(start, 580), out)
        });
        result.unwrap();
        assert!(events.is_empty());
        assert!(sink.order.iter().all(|(reliable, _)| !reliable));
    }
}

#[test]
fn duplicate_camp_keeps_one_intent_and_stationary_repeats_do_not_delay_camp() {
    let start = Instant::now();
    let (mut world, mut camp) = queued(start);
    accept_trailing_stop(&mut world, &mut camp, start);
    let mut sink = Recording::default();
    with_out(&EqMac, &mut sink, |out| {
        camp.request(at(start, 140), &world, out)
    })
    .0
    .unwrap();
    with_out(&EqMac, &mut sink, |out| {
        pass(&mut camp, &mut world, at(start, 350), out)
    })
    .0
    .unwrap();
    with_out(&EqMac, &mut sink, |out| {
        pass(&mut camp, &mut world, at(start, 1300), out)
    })
    .0
    .unwrap();
    assert_eq!(
        sink.order
            .iter()
            .filter(|(_, p)| p.opcode == quarm::camp().opcode)
            .count(),
        1
    );
    assert!(matches!(camp.phase, Phase::Preparing(_)));
    let mut next = Camp::default();
    let mut still_sink = Recording::default();
    with_out(&EqMac, &mut still_sink, |out| {
        next.request(at(start, 1400), &world, out)
    })
    .0
    .unwrap();
    assert_eq!(still_sink.order, [(true, quarm::camp())]);
}

#[test]
fn a_turn_in_place_keeps_the_camp_and_stands_no_one() {
    let start = Instant::now();
    let turn = |world: &World, ms| {
        unasked(request(
            at(start, ms),
            Position {
                heading: 100.0,
                ..world.body.position().unwrap()
            },
        ))
    };
    // While the camp waits for its stop.
    let (mut world, mut camp) = titanium_queued(start);
    let mut sink = Recording::default();
    let (result, events) = with_out(&Titanium, &mut sink, |out| {
        camp.notice(&turn(&world, 380), &mut world, out)
    });
    result.unwrap();
    assert!(events.is_empty(), "{events:?}");
    assert!(matches!(camp.phase, Phase::WaitingForStop { .. }));
    assert_eq!(sink.order, Vec::new());

    // And once it counts down: the program's turn keys only rotate a
    // seated player (0x4a2019, 0x4a2347).
    let (mut world, mut camp) = titanium_queued(start);
    titanium_stop(&mut world, &mut camp, start);
    with_out(&Titanium, &mut sink, |out| {
        pass(&mut camp, &mut world, at(start, 581), out)
    })
    .0
    .unwrap();
    assert!(matches!(camp.phase, Phase::Preparing(_)));
    let mut sink = Recording::default();
    let (result, events) = with_out(&Titanium, &mut sink, |out| {
        camp.notice(&turn(&world, 700), &mut world, out)
    });
    result.unwrap();
    assert!(events.is_empty(), "{events:?}");
    assert!(matches!(camp.phase, Phase::Preparing(_)));
    assert_eq!(sink.order, Vec::new(), "no Standing appearance");

    // A step the player asks for still abandons it.
    let step = request(
        at(start, 800),
        Position {
            x: 0.7,
            ..world.body.position().unwrap()
        },
    );
    let (result, events) = with_out(&Titanium, &mut sink, |out| {
        camp.notice(&step, &mut world, out)
    });
    result.unwrap();
    assert!(!camp.active());
    assert!(
        events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::Camp(CampStatus::Abandoned {
                by: CampEnd::Moving
            }))
        )),
        "{events:?}"
    );
}

#[test]
fn a_camp_typed_while_only_turning_goes_at_once_and_outlasts_the_key_release() {
    // The program sends a camp whatever the player is doing (0x49dda6); a
    // turn in place never holds it back, though travel still does.
    let start = Instant::now();
    let mut world = walking_on(start, &Titanium, 300);
    let at_rest = world.body.position().unwrap();
    // The walk's stop goes out first.
    let stop = request(at(start, 400), at_rest);
    with_out(&Titanium, &mut Recording::default(), |out| {
        move_owner(&mut world, &stop, at(start, 400), out)?;
        world.body.heartbeat(at(start, 700), out)
    })
    .0
    .unwrap();
    assert_eq!(world.body.travel_pending(), Some(false));
    let turn = request(
        at(start, 800),
        Position {
            heading: at_rest.heading + 40.0,
            ..at_rest
        },
    );
    with_out(&Titanium, &mut Recording::default(), |out| {
        move_owner(&mut world, &turn, at(start, 800), out)
    })
    .0
    .unwrap();
    assert_eq!(world.body.stop_pending(), Some(true), "a turn is motion");
    assert_eq!(world.body.travel_pending(), Some(false), "but no travel");
    let mut camp = Camp::default();
    let mut sink = Recording::default();
    let (result, events) = with_out(&Titanium, &mut sink, |out| {
        camp.request(at(start, 820), &world, out)
    });
    result.unwrap();
    assert!(matches!(camp.phase, Phase::Preparing(_)));
    assert!(
        events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::Camp(CampStatus::Preparing))
        )),
        "{events:?}"
    );
    // Letting the turn key go sends a still update at the heading reached:
    // the camp goes on, and the player is not stood up.
    let turned = world.body.position().unwrap();
    assert_eq!(turned.heading.to_bits(), (at_rest.heading + 40.0).to_bits());
    let let_go = unasked(request(at(start, 900), turned));
    let sent = sink.order.len();
    let (result, events) = with_out(&Titanium, &mut sink, |out| {
        camp.notice(&let_go, &mut world, out)
    });
    result.unwrap();
    assert!(
        matches!(camp.phase, Phase::Preparing(_)),
        "{:?}",
        camp.phase
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ClientEvent::World(WorldEvent::Camp(_)))),
        "{events:?}"
    );
    assert_eq!(sink.order.len(), sent, "no stand goes out");
    // A step off the spot still ends it.
    let walk = request(
        at(start, 1000),
        Position {
            x: turned.x + 1.0,
            ..turned
        },
    );
    let (result, events) = with_out(&Titanium, &mut sink, |out| {
        camp.notice(&walk, &mut world, out)
    });
    result.unwrap();
    assert!(matches!(camp.phase, Phase::Idle), "{:?}", camp.phase);
    assert!(
        events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::Camp(CampStatus::Abandoned {
                by: CampEnd::Moving
            }))
        )),
        "{events:?}"
    );
}
