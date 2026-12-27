//! The actual zone loop, with an exact scripted owner clock and no sockets.
use super::*;
use crate::client::{ReceiveClock, TransportFreshness};
use std::sync::{Arc, Mutex};

enum Turn {
    Packet(Application),
    Receive,
    Quiet,
    Failure,
    Terminal,
    Stop,
}

struct ClockScript {
    inner: Script,
    clock: Instant,
    turns: VecDeque<Turn>,
    stop: CancellationToken,
    terminal: bool,
}

impl Transport for ClockScript {
    fn send(&mut self, opcode: u16, body: &[u8]) -> Result<()> {
        self.inner.send(opcode, body)
    }
    fn receive(&mut self) -> Result<Option<Application>> {
        if !self.inner.incoming.is_empty() {
            self.clock += Duration::from_millis(1);
            return self.inner.receive();
        }
        match self.turns.pop_front().expect("unexpected clock receive") {
            // Already completed application prefix: no new accepted datagram.
            Turn::Packet(packet) => Ok(Some(packet)),
            Turn::Receive => {
                self.clock += Duration::from_millis(10);
                Ok(None)
            }
            Turn::Quiet => Ok(None),
            Turn::Failure => anyhow::bail!("scripted receive failure"),
            Turn::Terminal => {
                self.terminal = true;
                Ok(Some(Application {
                    opcode: 0x1477,
                    body: 8_u32.to_le_bytes().to_vec(),
                }))
            }
            Turn::Stop => {
                self.stop.cancel();
                Ok(None)
            }
        }
    }
    fn close(&mut self) -> Result<()> {
        self.inner.close()
    }
    fn last_received_seconds(&self) -> u64 {
        37
    }
    fn last_received_at(&self) -> Option<Instant> {
        Some(self.clock)
    }
    fn termination(&self) -> Option<eq_network_transport::modern::SessionTermination> {
        self.terminal.then_some(
            eq_network_transport::modern::SessionTermination::PeerDisconnected { reason: None },
        )
    }
}

fn script(turns: Vec<Turn>, stop: &CancellationToken) -> ClockScript {
    ClockScript {
        inner: Script::titanium(1.0),
        clock: Instant::now(),
        turns: turns.into(),
        stop: stop.clone(),
        terminal: false,
    }
}

fn active(value: TransportFreshness) -> Option<(u64, Instant)> {
    match value.clock {
        ReceiveClock::Unavailable => None,
        ReceiveClock::Active {
            session_id,
            received_at,
        } => Some((session_id, received_at)),
    }
}

fn observe(log: &mut Events<'_>, seen: &Arc<Mutex<Vec<TransportFreshness>>>) {
    let seen = Arc::clone(seen);
    log.set_transport_freshness(Some(Arc::new(move |clock| {
        seen.lock().unwrap().push(clock);
    })));
}

#[test]
fn freshness_observed_after_none_receive_before_continue_and_quiet_turns_do_not_repeat_admission() {
    let config = config();
    let identity = ClientIdentity::new("device", "user");
    let credentials = credentials();
    let stop = CancellationToken::default();
    let context = context(&config, &identity, &credentials, &stop, None);
    let mut script = script(
        vec![Turn::Receive, Turn::Quiet, Turn::Receive, Turn::Stop],
        &stop,
    );
    let first = script.clock + Duration::from_millis(7);
    let seen: Arc<Mutex<Vec<TransportFreshness>>> = Arc::new(Mutex::new(Vec::new()));
    let mut events = Vec::new();
    let mut handler = |event| {
        events.push(event);
        Ok(())
    };
    let mut log = Events::new(&config, &mut handler);
    observe(&mut log, &seen);
    let run_id = log.spell_tables.run_id();
    let exit = run_connected(
        &context,
        servers::server_type(config.protocol),
        &mut script,
        &mut None,
        Vec::new(),
        &mut log,
    )
    .unwrap();
    assert!(matches!(exit, ZoneExit::Stopped));
    drop(log);
    let seen = seen.lock().unwrap();
    assert!(seen.iter().all(|clock| clock.run_id == run_id));
    let actual: Vec<_> = seen.iter().copied().filter_map(active).collect();
    let [(session_id, at), (_, next), (_, latest)] = actual.as_slice() else {
        panic!("expected admission plus two real control receives: {actual:?}")
    };
    assert_eq!(
        (*at, *next, *latest),
        (
            first,
            first + Duration::from_millis(10),
            first + Duration::from_millis(20)
        )
    );
    assert!(actual.iter().all(|(id, _)| id == session_id));
    assert!(matches!(
        seen.last().unwrap().clock,
        ReceiveClock::Unavailable
    ));
    assert_eq!(seen.len(), 4);
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, ClientEvent::Progress(ConnectionStage::Ready)))
            .count(),
        1
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, ClientEvent::World(WorldEvent::Entered { .. })))
            .count(),
        1
    );
}

#[test]
fn freshness_retires_on_receive_failure_and_latched_termination() {
    for terminal in [false, true] {
        let config = config();
        let identity = ClientIdentity::new("device", "user");
        let credentials = credentials();
        let stop = CancellationToken::default();
        let context = context(&config, &identity, &credentials, &stop, None);
        let turns = if terminal {
            vec![Turn::Terminal, Turn::Failure]
        } else {
            vec![Turn::Failure]
        };
        let mut script = script(turns, &stop);
        let seen: Arc<Mutex<Vec<TransportFreshness>>> = Arc::new(Mutex::new(Vec::new()));
        let mut handler = |event| {
            if matches!(event, ClientEvent::World(WorldEvent::Target(Some(8)))) {
                assert!(matches!(
                    seen.lock().unwrap().last().unwrap().clock,
                    ReceiveClock::Unavailable
                ));
            }
            Ok(())
        };
        let mut log = Events::new(&config, &mut handler);
        observe(&mut log, &seen);
        assert!(run_connected(
            &context,
            servers::server_type(config.protocol),
            &mut script,
            &mut None,
            Vec::new(),
            &mut log,
        )
        .is_err());
        assert!(matches!(
            seen.lock().unwrap().last().unwrap().clock,
            ReceiveClock::Unavailable
        ));
    }
}

#[test]
fn general_handler_failure_retires_observer_without_calling_handler_again() {
    let config = config();
    let identity = ClientIdentity::new("device", "user");
    let credentials = credentials();
    let stop = CancellationToken::default();
    let context = context(&config, &identity, &credentials, &stop, None);
    let mut script = script(vec![], &stop);
    script.inner.packet(0x1477, 8_u32.to_le_bytes().to_vec());
    let seen: Arc<Mutex<Vec<TransportFreshness>>> = Arc::new(Mutex::new(Vec::new()));
    let mut failed = false;
    let mut handler = |event| {
        assert!(!failed, "normal handler was called after its error");
        if matches!(event, ClientEvent::World(WorldEvent::Target(Some(8)))) {
            failed = true;
            anyhow::bail!("handler sentinel");
        }
        Ok(())
    };
    let mut log = Events::new(&config, &mut handler);
    observe(&mut log, &seen);
    let Err(error) = run_connected(
        &context,
        servers::server_type(config.protocol),
        &mut script,
        &mut None,
        Vec::new(),
        &mut log,
    ) else {
        panic!("the failing event handler must stop the session");
    };
    assert!(error.is::<crate::client::EventDeliveryError>());
    assert_eq!(error.to_string(), "deliver client event: handler sentinel");
    assert!(seen
        .lock()
        .unwrap()
        .iter()
        .copied()
        .any(|clock| active(clock).is_some()));
    assert!(matches!(
        seen.lock().unwrap().last().unwrap().clock,
        ReceiveClock::Unavailable
    ));
}

#[test]
fn freshness_retires_before_transfer_notification_and_new_zone_has_new_admission() {
    let config = config();
    let identity = ClientIdentity::new("device", "user");
    let credentials = credentials();
    let stop = CancellationToken::default();
    let mut context = context(&config, &identity, &credentials, &stop, None);
    let seen: Arc<Mutex<Vec<TransportFreshness>>> = Arc::new(Mutex::new(Vec::new()));
    let mut handler = |event| {
        if matches!(event, ClientEvent::World(WorldEvent::ZoneTransfer(_))) {
            assert!(matches!(
                seen.lock().unwrap().last().unwrap().clock,
                ReceiveClock::Unavailable
            ));
        }
        Ok(())
    };
    let mut log = Events::new(&config, &mut handler);
    observe(&mut log, &seen);
    let mut first = script(vec![], &stop);
    first.inner.transfer();
    let exit = run_connected(
        &context,
        servers::server_type(config.protocol),
        &mut first,
        &mut None,
        Vec::new(),
        &mut log,
    )
    .unwrap();
    assert!(matches!(exit, ZoneExit::Direct(_)));
    context.on_zone_exit(&exit);
    let mut second = script(vec![Turn::Stop], &stop);
    assert!(matches!(
        run_connected(
            &context,
            servers::server_type(config.protocol),
            &mut second,
            &mut None,
            Vec::new(),
            &mut log,
        )
        .unwrap(),
        ZoneExit::Stopped
    ));
    let seen = seen.lock().unwrap();
    let ids: Vec<_> = seen
        .iter()
        .copied()
        .filter_map(active)
        .map(|(id, _)| id)
        .collect();
    assert!(ids.iter().any(|id| *id != ids[0]));
    assert!(matches!(
        seen.last().unwrap().clock,
        ReceiveClock::Unavailable
    ));
}

#[test]
fn no_registration_and_failed_admission_produce_no_live_clock() {
    for register in [false, true] {
        let config = config();
        let identity = ClientIdentity::new("device", "user");
        let credentials = credentials();
        let stop = CancellationToken::default();
        let context = context(&config, &identity, &credentials, &stop, None);
        let seen: Arc<Mutex<Vec<TransportFreshness>>> = Arc::new(Mutex::new(Vec::new()));
        let mut handler = |_| Ok(());
        let mut log = Events::new(&config, &mut handler);
        if register {
            observe(&mut log, &seen);
        }
        let mut script = script(vec![Turn::Failure], &stop);
        if register {
            script.inner.incoming.clear();
        }
        assert!(run_connected(
            &context,
            servers::server_type(config.protocol),
            &mut script,
            &mut None,
            Vec::new(),
            &mut log,
        )
        .is_err());
        let observed = seen.lock().unwrap();
        assert!(
            observed.is_empty(),
            "unexpected clock observations: {observed:?}"
        );
    }
}

#[test]
fn denied_transfer_restores_the_same_owner_clock_without_a_synthetic_receive() {
    let config = config();
    let identity = ClientIdentity::new("device", "user");
    let credentials = credentials();
    let stop = CancellationToken::default();
    let context = context(&config, &identity, &credentials, &stop, None);
    let mut offer = vec![0; 24];
    offer[..2].copy_from_slice(&2_u16.to_le_bytes());
    let mut denial = vec![0; 88];
    denial[..6].copy_from_slice(b"Tester");
    denial[84..].copy_from_slice(&(-1_i32).to_le_bytes());
    let mut script = script(
        vec![
            Turn::Packet(Application {
                opcode: MOVE_OPCODE,
                body: offer,
            }),
            Turn::Quiet,
            Turn::Packet(Application {
                opcode: eq_network_game::zoning::CHANGE_OPCODE,
                body: denial,
            }),
            Turn::Quiet,
            Turn::Stop,
        ],
        &stop,
    );
    let seen: Arc<Mutex<Vec<TransportFreshness>>> = Arc::new(Mutex::new(Vec::new()));
    let mut handler = |_| Ok(());
    let mut log = Events::new(&config, &mut handler);
    observe(&mut log, &seen);
    assert!(matches!(
        run_connected(
            &context,
            servers::server_type(config.protocol),
            &mut script,
            &mut None,
            Vec::new(),
            &mut log,
        )
        .unwrap(),
        ZoneExit::Stopped
    ));
    let seen = seen.lock().unwrap();
    let [before, retired, restored, ended] = seen.as_slice() else {
        panic!("expected actual transfer retirement and recovery: {seen:?}")
    };
    assert_eq!(active(*before), active(*restored));
    assert!(active(*before).is_some());
    assert!(matches!(retired.clock, ReceiveClock::Unavailable));
    assert!(matches!(ended.clock, ReceiveClock::Unavailable));
}

#[test]
fn unknown_transport_and_recording_only_admission_remain_unavailable() {
    for recording_only in [false, true] {
        let config = config();
        let identity = ClientIdentity::new("device", "user");
        let credentials = credentials();
        let stop = CancellationToken::default();
        let context = context(&config, &identity, &credentials, &stop, None);
        let seen: Arc<Mutex<Vec<TransportFreshness>>> = Arc::new(Mutex::new(Vec::new()));
        let mut handler = |_| Ok(());
        let mut log = Events::new(&config, &mut handler);
        observe(&mut log, &seen);
        let mut script = script(vec![Turn::Stop], &stop);
        if recording_only {
            let spawn = script
                .inner
                .incoming
                .iter_mut()
                .find(|packet| packet.opcode == 0x7213)
                .unwrap();
            spawn.body[340..344].copy_from_slice(&0_u32.to_le_bytes());
            assert!(matches!(
                run_connected(
                    &context,
                    servers::server_type(config.protocol),
                    &mut script,
                    &mut None,
                    Vec::new(),
                    &mut log,
                )
                .unwrap(),
                ZoneExit::Stopped
            ));
        } else {
            script.inner.stop_when_drained = Some(stop.clone());
            assert!(matches!(
                run_script(&context, &mut script.inner, &mut log).unwrap(),
                ZoneExit::Stopped
            ));
        }
        let observed = seen.lock().unwrap();
        assert!(
            observed.is_empty(),
            "unexpected clock observations: {observed:?}"
        );
    }
}
