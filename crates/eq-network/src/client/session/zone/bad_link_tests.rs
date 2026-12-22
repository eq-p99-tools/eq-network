//! The zone loop over a bad connection, against a synthetic Titanium zone on
//! this computer.
//!
//! What the player does here can't be undone: coins are destroyed and lines
//! are said. However often the connection repeats or loses them, the zone
//! must hear each once and in order, or never.
use super::*;
use crate::client::{
    session::login::Credentials, CancellationToken, ClientConfig, ClientIdentity, ServerProtocol,
};
use eq_network_game::{
    chat::OutboundChat,
    money::{Coin, CoinCommand, CoinDestroy, CoinPlace, CoinTransfer, MOVE_OPCODE},
    stamp::Stamp,
    world::WorldEvent,
};
use eq_network_transport::{
    bad_link::{Conditions, Relay},
    modern::Session,
};
use std::{net::UdpSocket, sync::mpsc, thread};

/// Chat, as Titanium's zones number it.
const CHAT_OPCODE: u16 = 0x1004;
/// The purse's platinum in the player profile.
const PURSE_PLATINUM: usize = 4428;
/// Longer than a resend, so that anything sent twice has shown itself.
const LINGER: Duration = Duration::from_millis(2500);
const LIMIT: Duration = Duration::from_secs(45);

/// The zone's side: a session that keeps every packet the player sent.
struct Zone {
    session: Session,
    heard: Vec<(u16, Vec<u8>)>,
}

impl Zone {
    fn listen(socket: UdpSocket) -> Self {
        Self {
            session: Session::serve(socket, LIMIT).unwrap(),
            heard: Vec::new(),
        }
    }

    /// Whether another packet came, or a session's turn passed without one.
    fn hear(&mut self) -> bool {
        let packet = self.session.receive().unwrap();
        let heard = packet.is_some();
        self.heard
            .extend(packet.map(|packet| (packet.opcode, packet.body)));
        heard
    }

    /// Waits for the next packet with `opcode` past those `seen` already.
    fn expect(&mut self, opcode: u16, seen: usize) {
        let began = Instant::now();
        while self.count(opcode) <= seen {
            assert!(
                began.elapsed() < LIMIT,
                "never heard 0x{opcode:04x}, only {:04x?}",
                self.heard
                    .iter()
                    .map(|(heard, _)| heard)
                    .collect::<Vec<_>>()
            );
            self.hear();
        }
    }

    fn count(&self, opcode: u16) -> usize {
        self.heard
            .iter()
            .filter(|(heard, _)| *heard == opcode)
            .count()
    }

    /// Takes the player in, with 50 platinum in the purse. The last packet
    /// here is what makes the client say it has entered.
    fn admit(&mut self) {
        self.expect(0x7213, 0);
        let mut profile = vec![0; 19592];
        profile[PURSE_PLATINUM..][..4].copy_from_slice(&50u32.to_le_bytes());
        let mut spawn = vec![0; 385];
        spawn[7..13].copy_from_slice(b"Tester");
        spawn[340..344].copy_from_slice(&7u32.to_le_bytes());
        let mut zone = [0; 96];
        zone[64..71].copy_from_slice(b"example");
        self.session.send(0x75df, &profile).unwrap();
        self.session.send(0x7213, &spawn).unwrap();
        self.session.send(0x254d, &[0; 12]).unwrap();
        self.expect(0x5966, 0);
        self.session.send(0x0920, &zone).unwrap();
        self.expect(0x0322, 0);
        self.session.send(0x0587, &[]).unwrap();
        self.expect(0x0587, 0);
        self.session.send(0x0587, &[]).unwrap();
    }

    fn listen_on(&mut self, time: Duration) {
        let began = Instant::now();
        while began.elapsed() < time {
            self.hear();
        }
    }

    /// Serves the session until the player's side says it has acted.
    fn listen_for(&mut self, acted: &mpsc::Receiver<()>) {
        let began = Instant::now();
        while acted.try_recv().is_err() {
            assert!(began.elapsed() < LIMIT, "the player never acted");
            self.hear();
        }
    }

    /// The coin moves and chat among what was heard.
    fn actions(&self) -> Vec<(u16, Vec<u8>)> {
        self.heard
            .iter()
            .filter(|(opcode, _)| [MOVE_OPCODE, CHAT_OPCODE].contains(opcode))
            .cloned()
            .collect()
    }
}

/// Ten platinum onto the cursor, ten platinum destroyed, and two lines said.
fn act(commands: &mpsc::Sender<ClientCommand>, session_id: u64) {
    for command in [
        CoinCommand::Move {
            transfer: CoinTransfer {
                from: CoinPlace::Purse,
                to: CoinPlace::Cursor,
                coin: Coin::Platinum,
                into: Coin::Platinum,
                amount: 10,
            },
        },
        CoinCommand::Destroy {
            destroy: CoinDestroy {
                coin: Coin::Platinum,
                amount: 10,
            },
        },
    ] {
        commands
            .send(ClientCommand::Coins(Stamp::now(session_id).on(command)))
            .unwrap();
    }
    for line in ["Hail", "Farewell"] {
        commands
            .send(ClientCommand::SendChat(OutboundChat::Say(line.into())))
            .unwrap();
    }
}

/// Checks that what [`act`] asked for was heard once each, in order.
fn assert_acted_once(actions: &[(u16, Vec<u8>)]) {
    let opcodes: Vec<_> = actions.iter().map(|(opcode, _)| *opcode).collect();
    assert_eq!(
        opcodes,
        [MOVE_OPCODE, MOVE_OPCODE, CHAT_OPCODE, CHAT_OPCODE]
    );
    let destroyed = CoinDestroy {
        coin: Coin::Platinum,
        amount: 10,
    };
    assert_eq!(actions[1].1, destroyed.encode().unwrap().body);
    for (line, (_, body)) in ["Hail", "Farewell"].into_iter().zip(&actions[2..]) {
        assert!(
            body.windows(line.len()).any(|part| part == line.as_bytes()),
            "{line}"
        );
    }
}

fn socket() -> UdpSocket {
    UdpSocket::bind("127.0.0.1:0").unwrap()
}

/// Runs the player's stay in the zone behind `relay`, telling `entered`
/// each time the zone takes them in.
fn play(
    relay: &Relay,
    stop: &CancellationToken,
    commands: &mpsc::Receiver<ClientCommand>,
    mut entered: impl FnMut(u64),
) -> Result<ZoneExit> {
    let config = ClientConfig::for_protocol(
        ServerProtocol::EqEmu,
        "EXAMPLE",
        "EXAMPLE",
        "Test Server",
        "Tester",
    );
    let identity = ClientIdentity::new("example-device", "example-user");
    let credentials = Credentials {
        account: "LS#1".into(),
        key: *b"0123456789",
    };
    let context = CharacterSession::new(
        &config,
        &identity,
        &credentials,
        stop,
        Some(LIMIT),
        Some(commands),
    );
    let mut handler = |event| {
        if let ClientEvent::World(WorldEvent::Entered { session_id, .. }) = event {
            entered(session_id);
        }
        Ok(())
    };
    let mut log = Events::new(&config, &mut handler);
    run(
        &context,
        &mut None,
        "127.0.0.1",
        relay.address().port(),
        Vec::new(),
        &mut log,
    )
}

#[test]
fn admission_and_actions_survive_losing_the_first_copy_of_everything() {
    let conditions = Conditions {
        delay: Duration::from_millis(30),
        duplicate_percent: 100,
        lose_first_copies: true,
        ..Conditions::default()
    };
    let server = socket();
    let relay = Relay::start(
        server.local_addr().unwrap(),
        conditions.clone(),
        conditions,
        1,
    )
    .unwrap();
    let stop = CancellationToken::default();
    let done = stop.clone();
    let zone = thread::spawn(move || {
        let mut zone = Zone::listen(server);
        zone.admit();
        zone.expect(CHAT_OPCODE, 1);
        zone.listen_on(LINGER);
        done.cancel();
        zone
    });
    let (commands, receiver) = mpsc::channel();
    let mut admissions = 0;
    let exit = play(&relay, &stop, &receiver, |session_id| {
        admissions += 1;
        act(&commands, session_id);
    })
    .unwrap();
    assert!(matches!(exit, ZoneExit::Stopped));
    let zone = zone.join().unwrap();
    assert_eq!(admissions, 1);
    assert_acted_once(&zone.actions());
    // Nor was any step of the handshake taken twice.
    for opcode in [0x7213, 0x5966, 0x0322, 0x0587] {
        assert_eq!(zone.count(opcode), 1, "0x{opcode:04x}");
    }
    assert!(relay.tallies().iter().all(|tally| tally.lost > 5));
}

#[test]
fn actions_asked_for_during_an_outage_wait_it_out_and_happen_once() {
    let server = socket();
    let address = server.local_addr().unwrap();
    let relay = Relay::start(address, Conditions::default(), Conditions::default(), 1).unwrap();
    let relay = std::sync::Arc::new(relay);
    let stop = CancellationToken::default();
    let (done, link) = (stop.clone(), std::sync::Arc::clone(&relay));
    let (acting, acted) = mpsc::channel();
    let zone = thread::spawn(move || {
        let mut zone = Zone::listen(server);
        zone.admit();
        zone.listen_for(&acted);
        zone.listen_on(LINGER);
        let during = zone.actions();
        link.cut(false, false);
        zone.expect(CHAT_OPCODE, 1);
        zone.listen_on(LINGER);
        done.cancel();
        (zone, during)
    });
    let (commands, receiver) = mpsc::channel();
    let exit = play(&relay, &stop, &receiver, |session_id| {
        relay.cut(true, true);
        act(&commands, session_id);
        acting.send(()).unwrap();
    })
    .unwrap();
    assert!(matches!(exit, ZoneExit::Stopped));
    let (zone, during) = zone.join().unwrap();
    assert_eq!(during, [], "nothing gets through an outage");
    assert_acted_once(&zone.actions());
}

/// The zone never heard the actions, and the session that sent them is gone.
/// Whether they happened is the server's to say: the next admission must not
/// do them again by itself.
#[test]
fn actions_lost_with_their_session_are_not_done_by_the_next_one() {
    let (commands, receiver) = mpsc::channel();
    let clean = Conditions::default;
    let start = |server: &UdpSocket| {
        Relay::start(server.local_addr().unwrap(), clean(), clean(), 1).unwrap()
    };

    let server = socket();
    let relay = start(&server);
    let (acting, acted) = mpsc::channel();
    let (ending, over) = mpsc::channel::<()>();
    let closed = server.try_clone().unwrap();
    let zone = thread::spawn(move || {
        let mut zone = Zone::listen(server);
        zone.admit();
        zone.listen_for(&acted);
        zone.listen_on(LINGER);
        zone.session.close().unwrap();
        // Nothing resends a close that goes missing, so keep giving the
        // answer a server gives to a session it does not know.
        while over.try_recv() == Err(mpsc::TryRecvError::Empty) {
            closed.send(&[0, 0x1d, 0, 0, 0, 0]).unwrap();
            thread::sleep(Duration::from_millis(100));
        }
        zone
    });
    let ended = play(
        &relay,
        &CancellationToken::default(),
        &receiver,
        |session_id| {
            relay.cut(true, false);
            act(&commands, session_id);
            acting.send(()).unwrap();
        },
    );
    drop(ending);
    let error = ended.err().expect("the zone closed the session");
    assert!(
        error
            .downcast_ref::<eq_network_transport::modern::SessionTermination>()
            .is_some(),
        "{error:#}"
    );
    assert_eq!(zone.join().unwrap().actions(), []);

    let server = socket();
    let relay = start(&server);
    let stop = CancellationToken::default();
    let done = stop.clone();
    let zone = thread::spawn(move || {
        let mut zone = Zone::listen(server);
        zone.admit();
        zone.listen_on(LINGER);
        done.cancel();
        zone
    });
    let mut admissions = 0;
    play(&relay, &stop, &receiver, |_| admissions += 1).unwrap();
    assert_eq!(admissions, 1);
    assert_eq!(zone.join().unwrap().actions(), []);
}
