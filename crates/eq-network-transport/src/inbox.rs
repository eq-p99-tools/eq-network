//! What a session's socket has received, read by a thread of its own.
//!
//! A session that reads its socket itself can only wait for a datagram or
//! for the socket's read timeout. With an inbox its owner waits for a
//! datagram, a deadline or a [`Waker`], whichever comes first, so a command
//! from another thread or a due timer never sits behind a quiet socket.

use std::{
    collections::VecDeque,
    fmt, io,
    net::UdpSocket,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread,
    time::Instant,
};

/// The most datagrams kept for an owner that is not reading. A later one is
/// dropped, as a full socket buffer drops it, and the reliable layer above
/// asks for it again.
const CAPACITY: usize = 4096;

/// What ended a wait on an [`Inbox`].
#[derive(Debug)]
pub(crate) enum Arrival {
    /// One datagram, exactly as the socket gave it.
    Datagram(Vec<u8>),
    /// The socket failed. Datagrams read before the failure come first, and
    /// every wait after them tells the failure again.
    Failed(io::Error),
    /// A [`Waker`] ended the wait or the deadline passed.
    Nothing,
}

/// The reader's side and the owner's side of one socket's datagrams.
#[derive(Default)]
struct State {
    /// Datagrams read and not yet taken, oldest first.
    datagrams: VecDeque<Vec<u8>>,
    /// Why the reader stopped, once it has.
    failure: Option<Failure>,
    /// Whether a [`Waker`] asked for the next wait to end.
    woken: bool,
    /// Whether the owner is gone, which stops the reader.
    closed: bool,
}

/// A socket failure, kept so every later wait can tell it.
struct Failure {
    /// The error itself, for the first wait that meets it.
    first: Option<io::Error>,
    /// Its kind and text, for the waits after.
    kind: io::ErrorKind,
    /// See `kind`.
    text: String,
}

/// Datagrams from one connected UDP socket, with a wait that a deadline or
/// a [`Waker`] can end.
pub(crate) struct Inbox {
    /// Guarded by one lock so a wait misses neither a datagram nor a wake.
    state: Mutex<State>,
    /// Told whenever `state` changes in a way a wait cares about.
    changed: Condvar,
}

impl Inbox {
    /// Starts reading `socket` on a thread of its own. The socket keeps its
    /// read timeout, which is how often the reader notices [`Self::close`].
    ///
    /// # Errors
    /// Returns an error when the socket cannot be shared with the reader or
    /// the thread cannot start.
    pub(crate) fn start(socket: &UdpSocket) -> io::Result<Arc<Self>> {
        let socket = socket.try_clone()?;
        let inbox = Arc::new(Self {
            state: Mutex::default(),
            changed: Condvar::new(),
        });
        let reader = Arc::clone(&inbox);
        thread::Builder::new()
            .name("eq-udp-receive".to_owned())
            .spawn(move || reader.read(&socket))?;
        Ok(inbox)
    }

    /// The reader: moves datagrams from the socket to the inbox until the
    /// owner closes it or the socket fails.
    fn read(&self, socket: &UdpSocket) {
        let mut buffer = vec![0; 65_536];
        loop {
            let read = socket.recv(&mut buffer);
            let mut state = self.lock();
            if state.closed {
                return;
            }
            match read {
                Ok(length) => {
                    if state.datagrams.len() < CAPACITY {
                        state
                            .datagrams
                            .push_back(buffer.get(..length).unwrap_or(&buffer).to_vec());
                    }
                }
                Err(error) if timed_out(&error) => continue,
                Err(error) => {
                    state.failure = Some(Failure {
                        kind: error.kind(),
                        text: error.to_string(),
                        first: Some(error),
                    });
                    drop(state);
                    self.changed.notify_all();
                    return;
                }
            }
            drop(state);
            self.changed.notify_all();
        }
    }

    /// Waits for the next datagram until `deadline`. A wake asked for since
    /// the last wait that had nothing to give ends this one at once.
    pub(crate) fn wait(&self, deadline: Instant) -> Arrival {
        let mut state = self.lock();
        loop {
            if let Some(datagram) = state.datagrams.pop_front() {
                return Arrival::Datagram(datagram);
            }
            if let Some(failure) = &mut state.failure {
                return Arrival::Failed(
                    failure
                        .first
                        .take()
                        .unwrap_or_else(|| io::Error::new(failure.kind, failure.text.clone())),
                );
            }
            if std::mem::take(&mut state.woken) {
                return Arrival::Nothing;
            }
            let Some(left) = deadline
                .checked_duration_since(Instant::now())
                .filter(|left| !left.is_zero())
            else {
                return Arrival::Nothing;
            };
            state = self
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Ends the owner's current wait, or its next one.
    fn wake(&self) {
        self.lock().woken = true;
        self.changed.notify_all();
    }

    /// Stops the reader, within one read timeout of the socket.
    pub(crate) fn close(&self) {
        self.lock().closed = true;
        self.changed.notify_all();
    }

    /// The state, whatever a panicking holder left: every change to it is
    /// one whole step, so it is sound to read after a poisoning.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Ends a session's wait for its next packet early, from any thread. A
/// session's owner hands clones to whoever queues work for it: a wake after
/// queueing means the work is seen at once and not at the next packet or
/// read timeout.
#[derive(Clone)]
pub struct Waker(Arc<Inbox>);

impl Waker {
    /// A waker for `inbox`.
    pub(crate) fn new(inbox: &Arc<Inbox>) -> Self {
        Self(Arc::clone(inbox))
    }

    /// Ends the session's current wait, or its next one if it is not
    /// waiting. Several wakes before a wait count as one.
    pub fn wake(&self) {
        self.0.wake();
    }
}

impl fmt::Debug for Waker {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Waker").finish_non_exhaustive()
    }
}

/// Whether a read only ran out of time. On Windows, std's sockets are
/// overlapped and the read timeout is `SO_RCVTIMEO`, which leaves a socket
/// whose read timed out in an indeterminate state: the cancelled read can
/// come back as `ERROR_IO_PENDING` (997) or `ERROR_OPERATION_ABORTED` (995)
/// instead of `WSAETIMEDOUT`, and it is still only a timeout.
pub(crate) fn timed_out(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    ) || (cfg!(windows) && matches!(error.raw_os_error(), Some(997 | 995)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    #[cfg(windows)]
    fn a_cancelled_overlapped_read_is_a_timeout() {
        for code in [997, 995] {
            assert!(timed_out(&io::Error::from_raw_os_error(code)));
        }
        // A reset connection is not.
        assert!(!timed_out(&io::Error::from_raw_os_error(10054)));
    }

    /// A connected pair on the loopback: the session's socket and its peer.
    fn pair() -> (UdpSocket, UdpSocket) {
        let near = UdpSocket::bind("127.0.0.1:0").expect("bind");
        let far = UdpSocket::bind("127.0.0.1:0").expect("bind");
        near.connect(far.local_addr().expect("address"))
            .expect("connect");
        far.connect(near.local_addr().expect("address"))
            .expect("connect");
        near.set_read_timeout(Some(Duration::from_millis(50)))
            .expect("timeout");
        (near, far)
    }

    fn long() -> Instant {
        Instant::now() + Duration::from_secs(30)
    }

    #[test]
    fn a_datagram_ends_the_wait_and_arrives_whole_and_in_order() {
        let (near, far) = pair();
        let inbox = Inbox::start(&near).expect("start");
        far.send(b"first").expect("send");
        far.send(b"second").expect("send");
        for expected in [&b"first"[..], b"second"] {
            match inbox.wait(long()) {
                Arrival::Datagram(datagram) => assert_eq!(datagram, expected),
                other => panic!("expected a datagram, not {other:?}"),
            }
        }
        inbox.close();
    }

    #[test]
    fn a_wake_ends_a_wait_long_before_its_deadline() {
        let (near, _far) = pair();
        let inbox = Inbox::start(&near).expect("start");
        let waker = Waker::new(&inbox);
        let began = Instant::now();
        let waking = thread::spawn(move || {
            thread::sleep(Duration::from_millis(20));
            waker.wake();
        });
        assert!(matches!(inbox.wait(long()), Arrival::Nothing));
        assert!(began.elapsed() < Duration::from_secs(10));
        waking.join().expect("join");
        inbox.close();
    }

    #[test]
    fn a_wake_before_the_wait_ends_the_next_wait_once() {
        let (near, _far) = pair();
        let inbox = Inbox::start(&near).expect("start");
        let waker = Waker::new(&inbox);
        waker.wake();
        waker.wake();
        let began = Instant::now();
        assert!(matches!(inbox.wait(long()), Arrival::Nothing));
        assert!(began.elapsed() < Duration::from_secs(10));
        // The wake is spent: the next wait runs to its deadline.
        let deadline = Instant::now() + Duration::from_millis(30);
        assert!(matches!(inbox.wait(deadline), Arrival::Nothing));
        assert!(Instant::now() >= deadline);
        inbox.close();
    }

    #[test]
    fn a_datagram_is_given_before_a_wake_is_spent() {
        let (near, far) = pair();
        let inbox = Inbox::start(&near).expect("start");
        far.send(b"packet").expect("send");
        assert!(matches!(inbox.wait(long()), Arrival::Datagram(_)));
        far.send(b"packet").expect("send");
        // Let the reader take it before the wake, so both are waiting.
        while inbox.lock().datagrams.is_empty() {
            thread::sleep(Duration::from_millis(1));
        }
        Waker::new(&inbox).wake();
        assert!(matches!(inbox.wait(long()), Arrival::Datagram(_)));
        let began = Instant::now();
        assert!(matches!(inbox.wait(long()), Arrival::Nothing));
        assert!(began.elapsed() < Duration::from_secs(10));
        inbox.close();
    }

    #[test]
    fn a_passed_deadline_gives_nothing_without_waiting() {
        let (near, _far) = pair();
        let inbox = Inbox::start(&near).expect("start");
        let began = Instant::now();
        assert!(matches!(inbox.wait(began), Arrival::Nothing));
        assert!(began.elapsed() < Duration::from_secs(10));
        inbox.close();
    }

    #[test]
    fn a_failure_is_told_after_the_datagrams_before_it_and_on_every_wait_after() {
        let inbox = Arc::new(Inbox {
            state: Mutex::default(),
            changed: Condvar::new(),
        });
        {
            let mut state = inbox.lock();
            state.datagrams.push_back(b"last".to_vec());
            let error = io::Error::new(io::ErrorKind::ConnectionReset, "reset by peer");
            state.failure = Some(Failure {
                kind: error.kind(),
                text: error.to_string(),
                first: Some(error),
            });
        }
        assert!(matches!(inbox.wait(long()), Arrival::Datagram(_)));
        for _ in 0..2 {
            match inbox.wait(long()) {
                Arrival::Failed(error) => {
                    assert_eq!(error.kind(), io::ErrorKind::ConnectionReset);
                    assert_eq!(error.to_string(), "reset by peer");
                }
                other => panic!("expected the failure, not {other:?}"),
            }
        }
    }

    #[test]
    fn closing_stops_the_reader() {
        let (near, _far) = pair();
        let inbox = Inbox::start(&near).expect("start");
        inbox.close();
        // The reader holds one of the two references until it returns.
        let began = Instant::now();
        while Arc::strong_count(&inbox) > 1 {
            assert!(
                began.elapsed() < Duration::from_secs(10),
                "reader still runs"
            );
            thread::sleep(Duration::from_millis(5));
        }
    }
}
