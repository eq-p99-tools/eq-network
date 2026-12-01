//! Telling the session that a command waits for it.
//!
//! The session takes the host's commands once a turn, and a turn ends when
//! a packet arrives or a timeout passes. A host that sends its commands
//! through a [`CommandSender`] ends the session's wait as it sends, so the
//! command is taken at once and not at the next packet.

use super::ClientCommand;
use eq_network_transport::Waker;
use std::{
    fmt,
    sync::{
        mpsc::{SendError, SyncSender, TrySendError},
        Arc, Mutex, MutexGuard, PoisonError,
    },
    time::{Duration, Instant},
};

/// What a [`Wake`] and the session it wakes share.
#[derive(Default)]
struct Shared {
    /// The zone session's connection, while one runs.
    waker: Option<Waker>,
    /// When the oldest wake the session has not answered was asked for.
    asked: Option<Instant>,
}

/// Ends the zone session's wait for its next packet, from any thread.
///
/// Give one to [`Client::with_wake`](super::Client::with_wake) and keep a
/// clone: [`Self::wake`] after queueing a command means the session takes it
/// at once. Outside a zone session a wake does nothing, and the command is
/// read when the session next looks. [`CommandSender`] does both steps.
#[derive(Clone, Default)]
pub struct Wake(Arc<Mutex<Shared>>);

impl Wake {
    /// A wake that no session answers yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Ends the zone session's current wait, or its next one. Several
    /// wakes before the session answers count as one.
    pub fn wake(&self) {
        let mut shared = self.lock();
        let Some(waker) = shared.waker.clone() else {
            return;
        };
        shared.asked.get_or_insert_with(Instant::now);
        drop(shared);
        waker.wake();
    }

    /// Wakes a zone session's connection for as long as the result lives.
    pub(in crate::client) fn attach(&self, waker: Option<Waker>) -> Attached<'_> {
        let mut shared = self.lock();
        shared.waker = waker;
        shared.asked = None;
        Attached(self)
    }

    /// How long ago the oldest unanswered wake was asked for, which this
    /// answers.
    pub(in crate::client) fn answer(&self, now: Instant) -> Option<Duration> {
        self.lock()
            .asked
            .take()
            .map(|asked| now.saturating_duration_since(asked))
    }

    /// What is shared, whatever a panicking holder left: each change to it
    /// is one whole step.
    fn lock(&self) -> MutexGuard<'_, Shared> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl fmt::Debug for Wake {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Wake")
            .field("attached", &self.lock().waker.is_some())
            .finish()
    }
}

/// A zone session's connection attached to a [`Wake`], until dropped.
pub(in crate::client) struct Attached<'a>(&'a Wake);

impl Drop for Attached<'_> {
    fn drop(&mut self) {
        let mut shared = self.0.lock();
        shared.waker = None;
        shared.asked = None;
    }
}

/// The sending side of the host's command queue, which wakes the session
/// after each command it queues.
///
/// ```
/// use eq_network::client::{CommandSender, Wake};
///
/// let wake = Wake::new();
/// let (queue, commands) = std::sync::mpsc::sync_channel(32);
/// let sender = CommandSender::new(queue, wake.clone());
/// // `wake` goes to `Client::with_wake`, `commands` to
/// // `Client::run_with_commands`, and `sender` to whatever sends.
/// # let _ = (sender, commands);
/// ```
#[derive(Clone, Debug)]
pub struct CommandSender {
    /// The queue the session reads.
    queue: SyncSender<ClientCommand>,
    /// Ends the session's wait once a command is queued.
    wake: Wake,
}

impl CommandSender {
    /// A sender that queues on `queue` and then wakes through `wake`.
    #[must_use]
    pub const fn new(queue: SyncSender<ClientCommand>, wake: Wake) -> Self {
        Self { queue, wake }
    }

    /// Queues a command without waiting for room, and wakes the session.
    ///
    /// # Errors
    /// Returns the command when the queue is full or the session is gone.
    // The same result as `SyncSender` gives, so a host swaps the type
    // without touching its call sites.
    #[allow(clippy::result_large_err)]
    pub fn try_send(&self, command: ClientCommand) -> Result<(), TrySendError<ClientCommand>> {
        self.queue.try_send(command)?;
        self.wake.wake();
        Ok(())
    }

    /// Queues a command, waiting for room, and wakes the session.
    ///
    /// # Errors
    /// Returns the command when the session is gone.
    // The same result as `SyncSender` gives, so a host swaps the type
    // without touching its call sites.
    #[allow(clippy::result_large_err)]
    pub fn send(&self, command: ClientCommand) -> Result<(), SendError<ClientCommand>> {
        self.queue.send(command)?;
        self.wake.wake();
        Ok(())
    }
}

impl From<SyncSender<ClientCommand>> for CommandSender {
    /// A sender that wakes nothing: its commands are read when the session
    /// next looks.
    fn from(queue: SyncSender<ClientCommand>) -> Self {
        Self::new(queue, Wake::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eq_network_game::command::PostureCommand;
    use eq_network_game::stamp::Stamp;

    fn command() -> ClientCommand {
        ClientCommand::Posture(Stamp::now(1).on(PostureCommand::Set {
            spawn_id: 1,
            posture: eq_network_game::command::Posture::Standing,
        }))
    }

    /// A connection that can be woken, and the peer that keeps it open.
    fn connection() -> (
        eq_network_transport::legacy::OldSession,
        std::net::UdpSocket,
    ) {
        let peer = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let session = eq_network_transport::legacy::OldSession::connect_cancellable(
            peer.local_addr().unwrap(),
            &std::sync::atomic::AtomicBool::new(false),
        )
        .unwrap();
        (session, peer)
    }

    #[test]
    fn a_command_sent_ends_the_sessions_wait_and_tells_how_long_it_waited() {
        let (mut session, _peer) = connection();
        let wake = Wake::new();
        let attached = wake.attach(session.waker());
        let (queue, commands) = std::sync::mpsc::sync_channel(1);
        let sender = CommandSender::new(queue, wake.clone());
        let began = Instant::now();
        sender.try_send(command()).unwrap();
        let far = began + Duration::from_secs(30);
        assert!(session.receive_until(far).unwrap().is_none());
        assert!(began.elapsed() < Duration::from_secs(10));
        assert!(commands.try_recv().is_ok());
        let waited = wake.answer(Instant::now()).unwrap();
        assert!(waited < Duration::from_secs(10));
        // One answer for the wake, and none once the session has gone.
        assert_eq!(wake.answer(Instant::now()), None);
        drop(attached);
        wake.wake();
        assert_eq!(wake.answer(Instant::now()), None);
    }

    #[test]
    fn a_wake_nobody_answers_asks_for_nothing() {
        let wake = Wake::new();
        wake.wake();
        assert_eq!(wake.answer(Instant::now()), None);
    }

    #[test]
    fn a_sender_queues_its_command_with_or_without_a_session() {
        let (queue, commands) = std::sync::mpsc::sync_channel(1);
        let sender = CommandSender::from(queue);
        sender.try_send(command()).unwrap();
        assert!(matches!(
            sender.try_send(command()),
            Err(TrySendError::Full(_))
        ));
        assert!(commands.try_recv().is_ok());
        sender.send(command()).unwrap();
        assert!(commands.try_recv().is_ok());
        drop(commands);
        assert!(sender.send(command()).is_err());
    }
}
