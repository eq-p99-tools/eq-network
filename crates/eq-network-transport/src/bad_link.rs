//! A bad connection for tests: delay, jitter, loss, duplicates, reordering
//! and outages, decided by a seed.
//!
//! [`Link`] is one direction of the connection and holds no clock and no
//! socket: its owner says what time it is. This crate's tests drive it with
//! a clock held by hand. [`Relay`] puts two of them between real sockets on
//! this computer, for tests of a whole client.
//!
//! Nothing here touches the computer's network settings, and a [`Relay`]
//! refuses any server that is not on the loopback.

use crate::socket::read_from;
use anyhow::{ensure, Result};
use std::{
    collections::{BTreeMap, HashSet},
    fmt, io,
    net::{Ipv4Addr, SocketAddr, UdpSocket},
    ops::Range,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, PoisonError,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// What one direction of a connection does to the datagrams it carries. The
/// default carries each one at once, once and in order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Conditions {
    /// How long every datagram takes.
    pub delay: Duration,
    /// The most a datagram takes beyond [`Self::delay`]. Each draws its own
    /// share, so datagrams sent closer together than this can swap places.
    pub jitter: Duration,
    /// How many datagrams in a hundred are lost.
    pub loss_percent: u8,
    /// How many datagrams in a hundred arrive twice.
    pub duplicate_percent: u8,
    /// Whether every distinct datagram is lost the first time it is sent.
    /// Each message then depends on its resend, whatever the timing.
    pub lose_first_copies: bool,
    /// When nothing sent gets through, as times since the link began.
    pub outages: Vec<Range<Duration>>,
}

/// What a [`Link`] did with the datagrams it was offered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    /// Datagrams offered.
    pub offered: u64,
    /// Of those, the ones lost to chance or as first copies.
    pub lost: u64,
    /// Of those, the ones an outage swallowed.
    pub cut: u64,
    /// Second copies made.
    pub duplicated: u64,
    /// Datagrams handed over after one that was offered later.
    pub reordered: u64,
    /// Datagrams handed over, second copies included.
    pub delivered: u64,
}

impl fmt::Display for Tally {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "offered {}, lost {}, cut {}, duplicated {}, reordered {}, delivered {}",
            self.offered, self.lost, self.cut, self.duplicated, self.reordered, self.delivered
        )
    }
}

/// One direction of a bad connection.
#[derive(Clone, Debug)]
pub struct Link {
    conditions: Conditions,
    /// Whether its owner has cut it, on top of the planned outages.
    down: bool,
    random: Random,
    /// Datagrams under way, by arrival and then by the order offered.
    under_way: BTreeMap<(Duration, u64), Vec<u8>>,
    /// The datagrams offered so far, where first copies are lost.
    seen: HashSet<Vec<u8>>,
    next: u64,
    /// The latest-offered datagram handed over so far.
    newest: Option<u64>,
    tally: Tally,
}

impl Link {
    /// A link whose every choice follows from `seed`: the same datagrams
    /// offered at the same times always meet the same fate.
    #[must_use]
    pub fn new(conditions: Conditions, seed: u64) -> Self {
        Self {
            conditions,
            down: false,
            random: Random(seed),
            under_way: BTreeMap::new(),
            seen: HashSet::new(),
            next: 0,
            newest: None,
            tally: Tally::default(),
        }
    }

    /// Takes one datagram sent at `now`, a time since the link began.
    pub fn offer(&mut self, now: Duration, datagram: &[u8]) {
        // Always the same draws for each datagram, so that changing one
        // condition leaves the others' choices as they were.
        let lost = self.random.percent(self.conditions.loss_percent);
        let twice = self.random.percent(self.conditions.duplicate_percent);
        let takes = [(); 2].map(|()| {
            self.conditions.delay + self.conditions.jitter.mul_f64(self.random.fraction())
        });
        self.tally.offered += 1;
        if self.down || self.conditions.outages.iter().any(|cut| cut.contains(&now)) {
            self.tally.cut += 1;
            return;
        }
        let first = self.conditions.lose_first_copies && self.seen.insert(datagram.to_vec());
        if lost || first {
            self.tally.lost += 1;
            return;
        }
        self.tally.duplicated += u64::from(twice);
        for takes in takes.into_iter().take(1 + usize::from(twice)) {
            self.under_way
                .insert((now + takes, self.next), datagram.to_vec());
            self.next += 1;
        }
    }

    /// The next datagram that has arrived by `now`, if any is left.
    pub fn arrived(&mut self, now: Duration) -> Option<Vec<u8>> {
        let entry = self.under_way.first_entry()?;
        let (due, order) = *entry.key();
        if due > now {
            return None;
        }
        let datagram = entry.remove();
        self.tally.delivered += 1;
        if self.newest.is_some_and(|newest| order < newest) {
            self.tally.reordered += 1;
        } else {
            self.newest = Some(order);
        }
        Some(datagram)
    }

    /// Starts or ends an outage by hand. What is under way still arrives.
    pub const fn cut(&mut self, down: bool) {
        self.down = down;
    }

    /// What the link has done so far.
    #[must_use]
    pub const fn tally(&self) -> Tally {
        self.tally
    }
}

/// `SplitMix64`, written out so that a seed means the same thing in every
/// version of every dependency.
#[derive(Clone, Debug)]
struct Random(u64);

impl Random {
    const fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        mixed ^ (mixed >> 31)
    }

    /// True `percent` times in a hundred.
    fn percent(&mut self, percent: u8) -> bool {
        self.next() % 100 < u64::from(percent)
    }

    /// Evenly from 0 up to, not including, 1.
    fn fraction(&mut self) -> f64 {
        let top = u32::try_from(self.next() >> 32).unwrap_or(u32::MAX);
        f64::from(top) / (f64::from(u32::MAX) + 1.0)
    }
}

/// How often a [`Relay`] looks at what is due.
const RELAY_TURN: Duration = Duration::from_millis(2);

/// A bad connection between real sockets on this computer. The client is
/// told [`Self::address`] in place of the server's.
///
/// The seed fixes what happens to the first, second and any later datagram
/// in each direction, but real time decides which datagram that is, so a
/// test that must come out the same every time asks for
/// [`Conditions::lose_first_copies`] and outages, and not for chance.
pub struct Relay {
    address: SocketAddr,
    stop: Arc<AtomicBool>,
    directions: [Direction; 2],
}

/// One direction of a [`Relay`]: its link, and the thread that works it.
struct Direction {
    link: Arc<Mutex<Link>>,
    worker: Option<JoinHandle<()>>,
}

impl Relay {
    /// Puts a bad connection in front of `server`.
    ///
    /// # Errors
    ///
    /// Returns an error when `server` is not on this computer's IPv4
    /// loopback, or no socket is available.
    pub fn start(
        server: SocketAddr,
        to_server: Conditions,
        to_client: Conditions,
        seed: u64,
    ) -> Result<Self> {
        ensure!(
            server.is_ipv4() && server.ip().is_loopback(),
            "a relay only carries traffic within this computer"
        );
        let bind = || -> io::Result<UdpSocket> {
            let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
            socket.set_read_timeout(Some(RELAY_TURN))?;
            Ok(socket)
        };
        let (front, back) = (bind()?, bind()?);
        let address = front.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let client = Arc::new(Mutex::new(None));
        let began = Instant::now();

        let up = Arc::new(Mutex::new(Link::new(to_server, seed)));
        let down = Arc::new(Mutex::new(Link::new(to_client, !seed)));
        let upward = {
            let (from, to) = (front.try_clone()?, back.try_clone()?);
            let (link, stop, client) = (Arc::clone(&up), Arc::clone(&stop), Arc::clone(&client));
            move || {
                carry(
                    &from,
                    &link,
                    &stop,
                    began,
                    |sender| {
                        *lock(&client) = Some(sender);
                        true
                    },
                    |datagram| {
                        let _ = to.send_to(datagram, server);
                    },
                );
            }
        };
        let downward = {
            let (link, stop) = (Arc::clone(&down), Arc::clone(&stop));
            move || {
                carry(
                    &back,
                    &link,
                    &stop,
                    began,
                    |sender| sender == server,
                    |datagram| {
                        if let Some(client) = *lock(&client) {
                            let _ = front.send_to(datagram, client);
                        }
                    },
                );
            }
        };
        Ok(Self {
            address,
            stop,
            directions: [
                Direction {
                    link: up,
                    worker: Some(thread::spawn(upward)),
                },
                Direction {
                    link: down,
                    worker: Some(thread::spawn(downward)),
                },
            ],
        })
    }

    /// Where the client finds the server through this connection.
    #[must_use]
    pub const fn address(&self) -> SocketAddr {
        self.address
    }

    /// Starts or ends an outage in each direction: to the server, and to the
    /// client.
    pub fn cut(&self, to_server: bool, to_client: bool) {
        for (direction, down) in self.directions.iter().zip([to_server, to_client]) {
            lock(&direction.link).cut(down);
        }
    }

    /// What each direction has done so far: to the server, to the client.
    #[must_use]
    pub fn tallies(&self) -> [Tally; 2] {
        [0, 1].map(|index: usize| lock(&self.directions[index].link).tally())
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for direction in &mut self.directions {
            if let Some(worker) = direction.worker.take() {
                let _ = worker.join();
            }
        }
    }
}

/// Works one direction of a [`Relay`] until it stops.
fn carry(
    from: &UdpSocket,
    link: &Mutex<Link>,
    stop: &AtomicBool,
    began: Instant,
    accepts: impl Fn(SocketAddr) -> bool,
    forward: impl Fn(&[u8]),
) {
    let mut buffer = vec![0; 65_536];
    while !stop.load(Ordering::Relaxed) {
        // A read that fails, for a timeout or because the far socket is
        // gone, leaves only what is under way to hand over.
        let read = read_from(from, &mut buffer);
        let mut link = lock(link);
        if let Ok((length, sender)) = read {
            if accepts(sender) {
                link.offer(began.elapsed(), &buffer[..length]);
            }
        }
        while let Some(datagram) = link.arrived(began.elapsed()) {
            forward(&datagram);
        }
    }
}

/// What the lock holds, whatever a panicking holder left.
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
pub(crate) mod tests;
