//! Sessions of both client generations over a simulated bad connection.
//!
//! Two real sessions talk to each other through two [`Link`]s, on a clock
//! held by hand: each turn is ten simulated milliseconds. Both ends are our
//! own sessions, so this proves they keep the reliable stream's promises
//! under faults, not that a server reads them the same way.
//!
//! A failure prints the seed and conditions that led to it. To run one seed
//! alone, or more of them than usual:
//!
//! ```text
//! EQ_BAD_LINK_SEED=17 cargo test -p eq-network-transport bad_link
//! EQ_BAD_LINK_SEEDS=2000 cargo test -p eq-network-transport bad_link
//! ```

use super::{Conditions, Link, Tally};
use crate::{clock::held::HeldClock, Application, Transport};
use std::{
    fmt::Write as _,
    net::{Ipv4Addr, UdpSocket},
    ops::Range,
    time::Duration,
};

mod outages;
mod relayed;

/// A session as the simulation needs to see it.
pub(crate) trait End: Transport + Sized {
    const NAME: &'static str;
    /// How long a session waits for an acknowledgement before it resends.
    const RETRY: Duration;
    /// A session on a connected socket, past any negotiation.
    fn open(socket: UdpSocket) -> Self;
    fn socket(&self) -> &UdpSocket;
    /// Whether an application packet is ready to be taken.
    fn staged(&self) -> bool;
    /// Reliable packets sent and not yet acknowledged.
    fn unacknowledged(&self) -> usize;
    /// Packets held for an earlier one, and messages with parts missing.
    fn unfinished(&self) -> usize;
}

/// How long a turn is.
const TURN: Duration = Duration::from_millis(10);

/// Follows a session's own datagrams on its socket, so that the simulation
/// knows it has read them all.
const MARKER: &[u8] = b"that was all";

/// A message as sent: its opcode and body.
type Message = (u16, Vec<u8>);

/// One session, its socket's far side, and the link for what it sends.
struct Side<E> {
    session: E,
    wire: UdpSocket,
    out: Link,
    sent: Vec<Message>,
    /// How many of the other side's messages it has received.
    received: usize,
    /// Why the session ended, once it has.
    ended: Option<String>,
}

impl<E: End> Side<E> {
    fn new(conditions: Conditions, seed: u64) -> Self {
        let bind = || UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let (near, wire) = (bind(), bind());
        near.connect(wire.local_addr().unwrap()).unwrap();
        wire.connect(near.local_addr().unwrap()).unwrap();
        // Only ever waited for what has already been sent.
        for socket in [&near, &wire] {
            socket
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
        }
        Self {
            session: E::open(near),
            wire,
            out: Link::new(conditions, seed),
            sent: Vec::new(),
            received: 0,
            ended: None,
        }
    }

    /// Lets the session take one datagram, or none and only serve its timers.
    fn receive(&mut self, datagram: Option<&[u8]>) -> Vec<Application> {
        let mut applications = Vec::new();
        if self.ended.is_some() {
            return applications;
        }
        if let Some(datagram) = datagram {
            self.wire.send(datagram).unwrap();
        } else {
            self.session.socket().set_nonblocking(true).unwrap();
        }
        loop {
            match self.session.receive() {
                Ok(application) => applications.extend(application),
                Err(error) => {
                    self.ended = Some(error.to_string());
                    break;
                }
            }
            if !self.session.staged() {
                break;
            }
        }
        self.session.socket().set_nonblocking(false).unwrap();
        applications
    }

    /// Moves what the session has sent onto its link.
    fn dispatch(&mut self, now: Duration) {
        self.session.socket().send(MARKER).unwrap();
        let mut buffer = [0; 2048];
        loop {
            let length = self.wire.recv(&mut buffer).unwrap();
            if &buffer[..length] == MARKER {
                return;
            }
            self.out.offer(now, &buffer[..length]);
        }
    }
}

/// A connection between two sessions, and what has happened on it.
struct Simulation<E> {
    clock: HeldClock,
    now: Duration,
    sides: [Side<E>; 2],
    conditions: [Conditions; 2],
    seed: u64,
}

impl<E: End> Simulation<E> {
    fn new(conditions: [Conditions; 2], seed: u64) -> Self {
        let clock = HeldClock::hold();
        let [near, far] = conditions.clone();
        Self {
            clock,
            now: Duration::ZERO,
            sides: [Side::new(near, seed), Side::new(far, !seed)],
            conditions,
            seed,
        }
    }

    /// The same conditions in both directions.
    fn even(conditions: &Conditions, seed: u64) -> Self {
        Self::new([conditions.clone(), conditions.clone()], seed)
    }

    /// Sends one reliable message from a side.
    fn send(&mut self, side: usize, message: Message) {
        self.sides[side]
            .session
            .send(message.0, &message.1)
            .unwrap_or_else(|error| panic!("{error}\n{}", self.report()));
        self.sides[side].sent.push(message);
    }

    /// Ten milliseconds. Every message must be the next one the other side
    /// sent, whole: none lost, repeated, damaged or out of order.
    fn turn(&mut self) {
        for side in 0..2 {
            while let Some(datagram) = self.sides[1 - side].out.arrived(self.now) {
                let applications = self.sides[side].receive(Some(&datagram));
                self.accept(side, applications);
            }
            let applications = self.sides[side].receive(None);
            self.accept(side, applications);
            self.sides[side].dispatch(self.now);
        }
        self.clock.advance(TURN);
        self.now += TURN;
    }

    fn accept(&mut self, side: usize, applications: Vec<Application>) {
        for application in applications {
            let received = self.sides[side].received;
            let expected = self.sides[1 - side].sent.get(received);
            assert!(
                expected.is_some_and(|(opcode, body)| {
                    (*opcode, body) == (application.opcode, &application.body)
                }),
                "side {side} received 0x{:04x} ({} bytes) as message {received}\n{}",
                application.opcode,
                application.body.len(),
                self.report()
            );
            self.sides[side].received += 1;
        }
    }

    fn turns(&mut self, time: Duration) {
        let end = self.now + time;
        while self.now < end {
            self.turn();
        }
    }

    /// Whether every message has arrived and been acknowledged, with
    /// nothing kept back on either side.
    fn settled(&self) -> bool {
        (0..2).all(|side| {
            let (own, other) = (&self.sides[side], &self.sides[1 - side]);
            own.received == other.sent.len()
                && own.session.unacknowledged() == 0
                && own.session.unfinished() == 0
        })
    }

    /// Runs until the connection has [settled](Self::settled), and says how
    /// long that took.
    fn settle(&mut self, limit: Duration) -> Duration {
        let began = self.now;
        while !self.settled() {
            for side in &self.sides {
                assert!(side.ended.is_none(), "a session ended\n{}", self.report());
            }
            assert!(
                self.now < began + limit,
                "not settled after {limit:?}\n{}",
                self.report()
            );
            self.turn();
        }
        self.now.saturating_sub(began)
    }

    fn tallies(&self) -> [Tally; 2] {
        [0, 1].map(|side: usize| self.sides[side].out.tally())
    }

    /// What is needed to run it again and to see where it stood.
    fn report(&self) -> String {
        let mut report = format!(
            "{} sessions, seed {}, at {:?}",
            E::NAME,
            self.seed,
            self.now
        );
        for (index, side) in self.sides.iter().enumerate() {
            let _ = write!(
                report,
                "\nside {index}: sent {}, received {}, {} unacknowledged, {} unfinished, {}\
                 \n  its link: {:?}\n  {}",
                side.sent.len(),
                side.received,
                side.session.unacknowledged(),
                side.session.unfinished(),
                side.ended.as_deref().unwrap_or("open"),
                self.conditions[index],
                side.out.tally()
            );
        }
        report
    }
}

/// The message number `index` of a side: most are short, every ninth needs
/// fragments, and some opcodes have the low byte 0 that needs escaping.
fn message(side: usize, index: usize) -> Message {
    let opcode = [0x1004, 0x4110, 0x1000, 0x7752][index % 4];
    let length = if index % 9 == 8 {
        900 + index * 7 % 900
    } else {
        index * 5 % 60
    };
    let body = (0..length)
        .map(|at| (at * 31 + index * 7 + side).to_le_bytes()[0])
        .collect();
    (opcode, body)
}

/// Both sides send a message every 50 ms for `time`.
fn converse<E: End>(simulation: &mut Simulation<E>, time: Duration) {
    let end = simulation.now + time;
    while simulation.now < end {
        for side in 0..2 {
            let index = simulation.sides[side].sent.len();
            simulation.send(side, message(side, index));
        }
        simulation.turns(Duration::from_millis(50));
    }
}

/// The seeds to run a random scenario with.
fn seeds() -> Range<u64> {
    let asked = |name| -> Option<u64> { std::env::var(name).ok()?.parse().ok() };
    match (asked("EQ_BAD_LINK_SEED"), asked("EQ_BAD_LINK_SEEDS")) {
        (Some(seed), _) => seed..seed + 1,
        (None, Some(count)) => 0..count,
        (None, None) => 0..12,
    }
}

const fn millis(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

const fn seconds(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

/// Runs a conversation of `time` for every seed, then lets it settle.
fn survives<E: End>(conditions: &Conditions, time: Duration, limit: Duration) -> [Tally; 2] {
    let mut total = [Tally::default(); 2];
    for seed in seeds() {
        let mut simulation = Simulation::<E>::even(conditions, seed);
        converse(&mut simulation, time);
        simulation.settle(limit);
        for (total, tally) in total.iter_mut().zip(simulation.tallies()) {
            total.lost += tally.lost;
            total.duplicated += tally.duplicated;
            total.reordered += tally.reordered;
        }
    }
    total
}

fn a_clean_link_carries_each_message_with_no_resend<E: End>() {
    let mut simulation = Simulation::<E>::even(&Conditions::default(), 0);
    converse(&mut simulation, seconds(5));
    // Only the last acknowledgements are left.
    assert!(simulation.settle(seconds(1)) <= millis(200));
    let sent = simulation.tallies();
    drop(simulation);
    // A clean link still takes the same time and the same datagrams when
    // it is told to delay them, as long as answers beat the resend.
    let mut delayed = Simulation::<E>::even(
        &Conditions {
            delay: millis(200),
            ..Conditions::default()
        },
        0,
    );
    converse(&mut delayed, seconds(5));
    delayed.settle(seconds(2));
    for (clean, delayed) in sent.into_iter().zip(delayed.tallies()) {
        assert_eq!((clean.lost, clean.duplicated, clean.reordered), (0, 0, 0));
        // The slower link needs a few more acknowledgements at its end.
        assert!(
            delayed.offered.abs_diff(clean.offered) <= 10,
            "clean: {clean}\ndelayed: {delayed}"
        );
    }
}

fn jitter_never_changes_the_order_messages_arrive_in<E: End>() {
    let conditions = Conditions {
        delay: millis(40),
        jitter: millis(300),
        ..Conditions::default()
    };
    for tally in survives::<E>(&conditions, seconds(5), seconds(10)) {
        assert!(tally.reordered > 50, "{tally}");
    }
}

fn a_doubled_datagram_is_one_message<E: End>() {
    let conditions = Conditions {
        delay: millis(40),
        duplicate_percent: 100,
        ..Conditions::default()
    };
    for tally in survives::<E>(&conditions, seconds(5), seconds(10)) {
        assert!(tally.duplicated > 100, "{tally}");
    }
}

fn a_lossy_link_delays_messages_and_loses_none<E: End>() {
    let conditions = Conditions {
        delay: millis(40),
        loss_percent: 20,
        ..Conditions::default()
    };
    for tally in survives::<E>(&conditions, seconds(5), seconds(30)) {
        assert!(tally.lost > 50, "{tally}");
    }
}

fn everything_wrong_at_once_still_loses_none<E: End>() {
    let conditions = Conditions {
        delay: millis(120),
        jitter: millis(400),
        loss_percent: 15,
        duplicate_percent: 15,
        ..Conditions::default()
    };
    for tally in survives::<E>(&conditions, seconds(10), seconds(30)) {
        assert!(
            tally.lost > 50 && tally.duplicated > 50 && tally.reordered > 50,
            "{tally}"
        );
    }
}

/// An answer that takes longer than the resend timer makes every packet go
/// twice or more, and each still counts once.
fn an_answer_slower_than_the_resend_is_no_loss<E: End>() {
    let conditions = Conditions {
        delay: E::RETRY.mul_f64(0.8),
        ..Conditions::default()
    };
    let mut simulation = Simulation::<E>::even(&conditions, 0);
    converse(&mut simulation, seconds(5));
    simulation.settle(seconds(20));
    for (side, tally) in simulation.sides.iter().zip(simulation.tallies()) {
        let messages = u64::try_from(side.sent.len()).unwrap();
        assert!(tally.offered >= 2 * messages, "{tally}");
    }
}

fn a_seed_always_gives_the_same_run<E: End>() {
    let conditions = Conditions {
        delay: millis(60),
        jitter: millis(200),
        loss_percent: 10,
        duplicate_percent: 10,
        ..Conditions::default()
    };
    let run = |seed| {
        let mut simulation = Simulation::<E>::even(&conditions, seed);
        converse(&mut simulation, seconds(3));
        let took = simulation.settle(seconds(30));
        (took, simulation.tallies())
    };
    assert_eq!(run(3), run(3));
    assert_ne!(run(3), run(4));
}

/// Makes one test of each function for each client generation's session.
macro_rules! for_both_generations {
    ($($name:ident),+ $(,)?) => {
        mod modern_session {
            $(#[test]
            fn $name() {
                super::$name::<crate::modern::Session>();
            })+
        }
        mod legacy_session {
            $(#[test]
            fn $name() {
                super::$name::<crate::legacy::OldSession>();
            })+
        }
    };
}
use for_both_generations;

for_both_generations!(
    a_clean_link_carries_each_message_with_no_resend,
    jitter_never_changes_the_order_messages_arrive_in,
    a_doubled_datagram_is_one_message,
    a_lossy_link_delays_messages_and_loses_none,
    everything_wrong_at_once_still_loses_none,
    an_answer_slower_than_the_resend_is_no_loss,
    a_seed_always_gives_the_same_run,
);
