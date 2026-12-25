use crate::inbox::{Arrival, Inbox, Waker};
use crate::socket::{read, timed_out};
use crate::{clock, combined};
use anyhow::{bail, ensure, Result};
use std::{
    cell::Cell,
    collections::VecDeque,
    net::{SocketAddr, UdpSocket},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

mod reorder;
mod termination;
use reorder::Reorder;
pub use termination::SessionTermination;

const MAX_APPLICATION: usize = 16 * 1024 * 1024;
/// The most one compressed datagram may inflate to. A server compresses what
/// would fit a datagram uncompressed, and no UDP datagram is larger.
const MAX_INFLATED: usize = 65_536;
const WINDOW: u16 = 2048;
/// The most datagrams sent in answer to one, receipts and statistics replies
/// counted together, so that no mix of requests gets more. A reliable packet
/// takes at least seven bytes of a combined datagram, so one of the 512 bytes
/// the client asks for holds at most 72. A server that negotiates larger ones
/// gets no more answers: what it misses it asks for again.
const MAX_ANSWERS: usize = 128;

/// The answers one incoming datagram has had.
#[derive(Default)]
struct Answers {
    given: usize,
    /// Whether any datagram went over the limit yet: only the first is worth
    /// a warning.
    warned: bool,
}

impl Answers {
    /// Whether the datagram gets another.
    fn another(&mut self) -> bool {
        self.given += 1;
        let allowed = self.given <= MAX_ANSWERS;
        if !allowed && !self.warned {
            self.warned = true;
            log::warn!("One datagram asked for more than {MAX_ANSWERS} answers");
        }
        allowed
    }
}

/// How long a read of the socket waits for a datagram.
const READ_TIMEOUT: Duration = Duration::from_millis(50);
// Local retry policy. The native stream's effective timer and byte-budget
// parameters are set at runtime. A selective receipt never schedules a retry.
const RELIABLE_RETRY_INTERVAL: Duration = Duration::from_secs(1);
const MAX_RELIABLE_ATTEMPTS: u8 = 15;

// Titanium's world and zone connections share the receive limit set
// by the connection manager. In a zone we also use this duration for
// an outstanding reliable packet, measured from its first send.
const TITANIUM_LIMIT: Duration = Duration::from_secs(180);

#[derive(Clone, Copy)]
enum Timeouts {
    Standard,
    TitaniumWorld,
    TitaniumZone,
    TitaniumChat,
}

impl Timeouts {
    fn retry_allowed(self, pending: &Pending, now: Instant) -> bool {
        match self {
            Self::Standard | Self::TitaniumWorld => pending.attempts < MAX_RELIABLE_ATTEMPTS,
            Self::TitaniumZone => now.duration_since(pending.first_sent) <= TITANIUM_LIMIT,
            // Titanium's chat manager keeps a longer transport deadline
            // than the chat window's own check on the oldest pending send.
            Self::TitaniumChat => now.duration_since(pending.first_sent) <= Duration::from_secs(90),
        }
    }

    fn receive_expired(self, age: Duration) -> bool {
        match self {
            Self::Standard => age >= Duration::from_secs(60),
            Self::TitaniumWorld | Self::TitaniumZone => age >= TITANIUM_LIMIT,
            Self::TitaniumChat => false,
        }
    }
}

/// A session's round trip times in milliseconds, as Titanium's `/netstats`
/// shows them under "Ping Times". The first five come from the session
/// statistics exchange (control 7 answered by 8) the session runs every 30
/// seconds; they are 0 until its first answer. `master` is the value the
/// session itself reports first in that exchange, which is the latest
/// round trip, as `last` is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct PingTimes {
    /// The round trip the session reports to the server as its own.
    pub master: u32,
    /// The mean of every statistics round trip so far.
    pub average: u32,
    /// The shortest statistics round trip so far.
    pub low: u32,
    /// The longest statistics round trip so far.
    pub high: u32,
    /// The latest statistics round trip.
    pub last: u32,
    /// The mean time from sending a reliable packet to its acknowledgment,
    /// over the packets acknowledged without a resend.
    pub reliable_average: u32,
}

/// A fully reassembled application packet from an EQ UDP session.
#[derive(Debug)]
pub struct Application {
    /// Raw little-endian application opcode.
    pub opcode: u16,
    /// Reassembled application body without its opcode.
    pub body: Vec<u8>,
}

struct Pending {
    sequence: u16,
    packet: Vec<u8>,
    first_sent: Instant,
    sent: Instant,
    attempts: u8,
}

/// How many bytes an application opcode takes on a stream: two on a zone's,
/// world's or login's, one on a chat server's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OpcodeWidth {
    /// One byte, from 1 to 0xff.
    One,
    /// Two bytes, little-endian, a low byte of 0 escaped with a lead 0.
    Two,
}

/// One independent, reliable EQ UDP session. Sequence numbers and CRC state
/// belong to this socket and are discarded on world/zone transitions.
pub struct Session {
    socket: UdpSocket,
    /// One datagram's room, kept for the session: a receive reads into it
    /// and nothing reads past the length the socket gave.
    receive_buffer: Vec<u8>,
    /// The socket's datagrams, once a thread reads them for the session.
    /// Until then the session reads the socket itself.
    inbox: Option<Arc<Inbox>>,
    id: u32,
    crc_seed: u32,
    crc_bytes: usize,
    compression: bool,
    max_datagram: usize,
    opcodes: OpcodeWidth,
    timeouts: Timeouts,
    next_send: u16,
    next_receive: u16,
    ack_pending: bool,
    last_ack: Instant,
    reorder: Reorder,
    /// How many answers the datagram being handled has had.
    answers: Answers,
    pending: VecDeque<Pending>,
    fragment: Option<(usize, Vec<u8>)>,
    applications: VecDeque<Application>,
    last_receive: Instant,
    started: Instant,
    next_stats: Instant,
    stats_request: Option<(u16, Instant)>,
    rtt: u32,
    rtt_min: u32,
    rtt_max: u32,
    rtt_sum: u64,
    rtt_count: u64,
    /// Round trips of reliable packets acknowledged on their first send,
    /// for [`PingTimes::reliable_average`]: a resent packet's ack cannot say
    /// which send it answers, so it is left out.
    reliable_sum: u64,
    reliable_count: u64,
    sent_count: Cell<u64>,
    received_count: u64,
    skipped_empty_applications: u64,
    closed: bool,
    termination: Option<SessionTermination>,
}

impl Session {
    /// Allow three minutes without a receive on a negotiated Titanium world
    /// connection. Login steps and reliable sends keep their own deadlines.
    pub const fn set_titanium_world_timeouts(&mut self) {
        self.timeouts = Timeouts::TitaniumWorld;
    }

    /// After a Titanium chat login, allow a quiet server and time retries
    /// from the first send. The chat owner checks [`Self::unacknowledged_for`]
    /// against its own shorter deadline.
    pub const fn set_titanium_chat_timeouts(&mut self) {
        self.timeouts = Timeouts::TitaniumChat;
    }

    /// Use Titanium zone deadlines after UDP negotiation. Receive silence
    /// and a missing acknowledgment each have their own three-minute clock.
    /// Resending does not extend the lifetime of a packet.
    #[must_use]
    pub const fn with_titanium_zone_timeouts(mut self) -> Self {
        self.timeouts = Timeouts::TitaniumZone;
        self
    }

    /// Return the local UDP address selected for this session.
    ///
    /// # Errors
    ///
    /// Returns an error when the operating system cannot read the socket address.
    pub fn local_address(&self) -> Result<SocketAddr> {
        Ok(self.socket.local_addr()?)
    }
    /// Carry application opcodes in one byte, as a chat server's stream
    /// does: `EQEmu`'s chat server reads and writes its opcodes as one byte
    /// (`ucs/clientlist.cpp`, `opcode_size = 1`), where a zone's are two.
    /// Only opcodes from 1 to 0xff can then be sent: any other is refused
    /// with an error, never cut to its low byte. A zone's, world's or login's
    /// session keeps two bytes, which is every session's default.
    #[must_use]
    pub const fn with_one_byte_opcodes(mut self) -> Self {
        self.opcodes = OpcodeWidth::One;
        self
    }

    /// The application's opcode as this stream writes it.
    fn opcode_bytes(&self, opcode: u16) -> Result<Vec<u8>> {
        if self.opcodes == OpcodeWidth::One {
            let byte = u8::try_from(opcode)
                .ok()
                .filter(|&byte| byte != 0)
                .ok_or_else(|| anyhow::anyhow!("opcode does not fit one byte"))?;
            return Ok(vec![byte]);
        }
        let mut bytes = Vec::with_capacity(3);
        if opcode.to_le_bytes()[0] == 0 {
            bytes.push(0);
        }
        bytes.extend_from_slice(&opcode.to_le_bytes());
        Ok(bytes)
    }

    /// Exact monotonic time of this owner's last accepted receive processing.
    /// Initially the existing construction baseline; not proof of an incoming datagram.
    #[must_use]
    pub const fn last_received_at(&self) -> Option<Instant> {
        Some(self.last_receive)
    }

    /// Return whole seconds since the last valid server datagram.
    pub fn last_received_seconds(&self) -> u64 {
        clock::since(self.last_receive).as_secs()
    }

    /// Whole seconds since the oldest reliable packet that the server has not
    /// acknowledged was first sent; 0 when it has acknowledged them all.
    #[must_use]
    pub fn unacknowledged_seconds(&self) -> u64 {
        self.unacknowledged_for().as_secs()
    }

    /// How long the oldest unacknowledged reliable packet has been waiting
    /// since its first send. Zero if the server has acknowledged them all.
    #[must_use]
    pub fn unacknowledged_for(&self) -> Duration {
        self.pending
            .front()
            .map_or(Duration::ZERO, |oldest| clock::since(oldest.first_sent))
    }

    /// The session's round trip times so far ([`PingTimes`]).
    #[must_use]
    pub fn ping_times(&self) -> PingTimes {
        let mean = |sum: u64, count: u64| {
            u32::try_from(sum.checked_div(count).unwrap_or(0)).unwrap_or(u32::MAX)
        };
        PingTimes {
            master: self.rtt,
            average: mean(self.rtt_sum, self.rtt_count),
            low: self.rtt_min,
            high: self.rtt_max,
            last: self.rtt,
            reliable_average: mean(self.reliable_sum, self.reliable_count),
        }
    }

    /// Counts a reliable packet's round trip when its acknowledgment arrives,
    /// if it was sent only once.
    fn acknowledged(&mut self, pending: &Pending) {
        if pending.attempts == 1 {
            let elapsed = u64::try_from(clock::since(pending.sent).as_millis()).unwrap_or(u64::MAX);
            self.reliable_sum = self.reliable_sum.saturating_add(elapsed);
            self.reliable_count += 1;
        }
    }

    /// The first peer termination observed, including while its completed
    /// application prefix is still available from [`Self::receive`].
    #[must_use]
    pub fn termination(&self) -> Option<SessionTermination> {
        self.termination
    }
    /// Negotiate a new reliable EQ UDP session with the remote endpoint.
    ///
    /// # Errors
    ///
    /// Returns an error when socket setup, negotiation, or validation fails.
    pub fn connect(address: SocketAddr, echo_response: bool) -> Result<Self> {
        Self::connect_cancellable(address, echo_response, &AtomicBool::new(false))
    }

    /// Negotiate a session while allowing its owner to cancel network waits.
    ///
    /// # Errors
    ///
    /// Returns an error on cancellation, timeout, socket failure, or an
    /// unsupported negotiation response.
    pub fn connect_cancellable(
        address: SocketAddr,
        echo_response: bool,
        stop: &AtomicBool,
    ) -> Result<Self> {
        ensure!(!stop.load(Ordering::Relaxed), "shutdown requested");
        let socket = UdpSocket::bind(if address.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        })?;
        socket.connect(address)?;
        socket.set_read_timeout(Some(READ_TIMEOUT))?;
        let id = rand::random::<u32>();
        let mut request = vec![0, 1];
        request.extend_from_slice(&2u32.to_be_bytes());
        request.extend_from_slice(&id.to_be_bytes());
        request.extend_from_slice(&512u32.to_be_bytes());
        let mut buffer = vec![0; 65536];
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut last_send: Option<Instant> = None;
        loop {
            ensure!(!stop.load(Ordering::Relaxed), "shutdown requested");
            ensure!(
                Instant::now() < deadline,
                "UDP session negotiation timed out"
            );
            if last_send.is_none_or(|sent| sent.elapsed() >= Duration::from_secs(1)) {
                socket.send(&request)?;
                last_send = Some(Instant::now());
            }
            let n = match read(&socket, &mut buffer) {
                Ok(n) => n,
                Err(e) if timed_out(&e) => continue,
                Err(e) => return Err(e.into()),
            };
            if n < 17 || buffer[..2] != [0, 2] || be32(&buffer[2..6]) != id {
                continue;
            }
            let session = Self::negotiated(socket, id, &buffer[..n], 1 + u64::from(echo_response))?;
            if echo_response {
                session.socket.send(&buffer[..n])?;
            }
            return Ok(session);
        }
    }

    /// The session a server's negotiation response sets up on `socket`:
    /// its CRC seed and size, its compression and its largest datagram.
    fn negotiated(socket: UdpSocket, id: u32, response: &[u8], sent: u64) -> Result<Self> {
        ensure!(
            response.len() >= 17 && response[..2] == [0, 2],
            "invalid session response"
        );
        let crc_bytes = response[10] as usize;
        ensure!(crc_bytes <= 4, "unsupported CRC size");
        ensure!(
            response[11] <= 1 && response[12] == 0,
            "unsupported UDP encoding negotiation"
        );
        let max_datagram = be32(&response[13..17]) as usize;
        ensure!(
            (64..=65507).contains(&max_datagram),
            "invalid negotiated datagram size"
        );
        Ok(Self {
            socket,
            id,
            crc_seed: be32(&response[6..10]),
            crc_bytes,
            compression: response[11] == 1,
            max_datagram,
            opcodes: OpcodeWidth::Two,
            timeouts: Timeouts::Standard,
            next_send: 0,
            next_receive: 0,
            ack_pending: false,
            last_ack: clock::now(),
            reorder: Reorder::for_datagrams_of(max_datagram),
            answers: Answers::default(),
            pending: VecDeque::new(),
            fragment: None,
            applications: VecDeque::new(),
            last_receive: clock::now(),
            started: clock::now(),
            next_stats: clock::now() + Duration::from_secs(10),
            stats_request: None,
            rtt: 0,
            rtt_min: 0,
            rtt_max: 0,
            rtt_sum: 0,
            rtt_count: 0,
            reliable_sum: 0,
            reliable_count: 0,
            sent_count: Cell::new(sent),
            received_count: 1,
            skipped_empty_applications: 0,
            closed: false,
            termination: None,
            receive_buffer: vec![0; 65536],
            inbox: None,
        })
    }

    /// The server's side of a session, for a test's own server: waits on
    /// `socket` for a client's negotiation request, answers it, and again
    /// each time the client repeats it, and is ready once the client sends
    /// anything else. Its datagrams carry a CRC and no compression.
    ///
    /// # Errors
    ///
    /// Returns an error when no client gets that far within `limit`, or the
    /// socket fails.
    #[cfg(any(test, feature = "test-link"))]
    pub fn serve(socket: UdpSocket, limit: Duration) -> Result<Self> {
        socket.set_read_timeout(Some(READ_TIMEOUT))?;
        let deadline = Instant::now() + limit;
        let mut buffer = [0; 1024];
        let mut answered: Option<(SocketAddr, u32, Vec<u8>)> = None;
        loop {
            ensure!(Instant::now() < deadline, "no client negotiated a session");
            // Only looked at: a datagram that is not a request is the
            // session's to read.
            let (length, client) = match socket.peek_from(&mut buffer) {
                Ok(read) => read,
                Err(error) if timed_out(&error) => continue,
                Err(error) => return Err(error.into()),
            };
            if length == 14 && buffer[..2] == [0, 1] {
                socket.recv_from(&mut buffer)?;
                let mut response = vec![0, 2];
                response.extend_from_slice(&buffer[6..10]);
                response.extend_from_slice(&0x1122_3344_u32.to_be_bytes());
                response.extend_from_slice(&[2, 0, 0]);
                response.extend_from_slice(&512u32.to_be_bytes());
                socket.send_to(&response, client)?;
                answered = Some((client, be32(&buffer[6..10]), response));
                continue;
            }
            if let Some((_, id, response)) =
                answered.as_ref().filter(|(known, ..)| *known == client)
            {
                socket.connect(client)?;
                return Self::negotiated(socket, *id, response, 1);
            }
            socket.recv_from(&mut buffer)?;
        }
    }

    /// A session that reads recorded datagrams instead of a server's, set
    /// up from the recorded negotiation response: [`Self::replay_datagram`]
    /// then handles each recorded datagram exactly as a live session handles
    /// one from its socket. What the session sends in answer, such as
    /// acknowledgements, goes to its own loopback socket and is dropped.
    ///
    /// # Errors
    ///
    /// Returns an error when no loopback socket is available or the response
    /// is not one a live session accepts.
    #[cfg(feature = "replay")]
    pub fn replay(response: &[u8]) -> Result<Self> {
        let socket = UdpSocket::bind("127.0.0.1:0")?;
        socket.connect(socket.local_addr()?)?;
        socket.set_nonblocking(true)?;
        let id = response.get(2..6).map_or(0, be32);
        Self::negotiated(socket, id, response, 0)
    }

    /// Handles one recorded datagram as [`Self::receive`] handles one from
    /// the socket, and returns every application packet it completes, in
    /// order.
    ///
    /// # Errors
    ///
    /// Returns an error where a live session's receive would fail: a
    /// malformed datagram, or the peer's termination once nothing completed
    /// before it is left.
    #[cfg(feature = "replay")]
    pub fn replay_datagram(&mut self, datagram: &[u8]) -> Result<Vec<Application>> {
        let accepted = self.accept(datagram);
        // What the session answered went to its own socket: read it back
        // and drop it, so the socket never fills.
        let mut answer = [0; 1024];
        while self.socket.recv(&mut answer).is_ok() {}
        let mut applications: Vec<Application> = accepted?.into_iter().collect();
        applications.extend(self.applications.drain(..));
        Ok(applications)
    }

    /// The datagrams one captured record holds: usually the record itself,
    /// but a receiving computer can join datagrams that arrive together, all
    /// of one size but for a shorter last one, before its capture sees them.
    /// The program that owns the socket still gets them one by one. `None`
    /// when neither the record nor any such split of it carries the
    /// session's CRC throughout.
    #[cfg(feature = "replay")]
    #[must_use]
    pub fn recorded_datagrams<'a>(&self, record: &'a [u8]) -> Option<Vec<&'a [u8]>> {
        // An out-of-session notice and the negotiation response, which the
        // client sends back, carry no CRC.
        if matches!(record, [0, 0x02 | 0x1d, ..]) || self.sealed(record) {
            return Some(vec![record]);
        }
        // One hash runs along the record, so that a long unreadable one is
        // not read again for every size tried.
        let mut hash = keyed(self.crc_seed);
        for (end, byte) in record.iter().enumerate() {
            let size = end + self.crc_bytes;
            if size >= record.len() {
                break;
            }
            let expected = hash.clone().finalize().to_be_bytes();
            if end >= 2
                && record[end..size] == expected[4 - self.crc_bytes..]
                && record.chunks(size).all(|part| self.sealed(part))
            {
                return Some(record.chunks(size).collect());
            }
            hash.update(&[*byte]);
        }
        None
    }

    /// How many reliable packets wait for one before them that never came.
    /// Those there was no room to hold are not counted, but some that are
    /// come before them.
    #[cfg(feature = "replay")]
    #[must_use]
    pub fn held_behind_a_gap(&self) -> usize {
        self.reorder.len()
    }

    fn datagram(&self, opcode: u16, body: &[u8]) -> Vec<u8> {
        let mut packet = opcode.to_be_bytes().to_vec();
        if self.compression {
            let compressed = miniz_oxide::deflate::compress_to_vec_zlib(body, 6);
            if compressed.len() < body.len() {
                packet.push(0x5a);
                packet.extend(compressed);
            } else {
                packet.push(0xa5);
                packet.extend_from_slice(body);
            }
        } else {
            packet.extend_from_slice(body);
        }
        let crc = checksum(self.crc_seed, &packet).to_be_bytes();
        packet.extend_from_slice(&crc[4 - self.crc_bytes..]);
        packet
    }

    fn control(&self, opcode: u16, body: &[u8]) -> Result<()> {
        self.socket.send(&self.datagram(opcode, body))?;
        self.sent_count.set(self.sent_count.get() + 1);
        Ok(())
    }

    /// Answers a part of the datagram being handled. Past the limit nothing
    /// is sent, and the server repeats what it still wants answered.
    fn answer(&mut self, opcode: u16, body: &[u8]) -> Result<()> {
        if !self.answers.another() {
            return Ok(());
        }
        self.control(opcode, body)
    }

    /// Send one reliable application packet, fragmenting it when necessary.
    ///
    /// # Errors
    ///
    /// Returns an error when the session is closed, a size limit is exceeded,
    /// or the UDP socket cannot send a packet.
    pub fn send(&mut self, opcode: u16, body: &[u8]) -> Result<()> {
        self.open()?;
        ensure!(body.len() <= MAX_APPLICATION - 3, "application too large");
        let mut application = self.opcode_bytes(opcode)?;
        application.extend_from_slice(body);
        let capacity = self.max_datagram - 4 - self.crc_bytes - usize::from(self.compression);
        if application.len() <= capacity {
            self.reliable(9, &application)?;
        } else {
            let mut first = u32::try_from(application.len())?.to_be_bytes().to_vec();
            first.extend_from_slice(&application[..capacity - 4]);
            self.reliable(13, &first)?;
            for part in application[capacity - 4..].chunks(capacity) {
                self.reliable(13, part)?;
            }
        }
        Ok(())
    }

    /// Send an unsequenced application packet, used for position heartbeats.
    ///
    /// # Errors
    ///
    /// Returns an error for an unsupported opcode, an oversized datagram, or a
    /// UDP socket failure.
    pub fn send_unreliable(&self, opcode: u16, body: &[u8]) -> Result<()> {
        self.open()?;
        ensure!(
            opcode & 0xff != 0,
            "unreliable opcode requires nonzero low byte"
        );
        let op = self.opcode_bytes(opcode)?;
        let mut packet = vec![op[0]];
        let mut rest = op[1..].to_vec();
        rest.extend_from_slice(body);
        if self.compression {
            packet.push(0x5a);
            packet.extend(miniz_oxide::deflate::compress_to_vec_zlib(&rest, 6));
        } else {
            packet.extend(rest);
        }
        let crc = checksum(self.crc_seed, &packet).to_be_bytes();
        packet.extend_from_slice(&crc[4 - self.crc_bytes..]);
        ensure!(
            packet.len() <= self.max_datagram,
            "unreliable packet exceeds datagram limit"
        );
        self.socket.send(&packet)?;
        self.sent_count.set(self.sent_count.get() + 1);
        Ok(())
    }

    fn reliable(&mut self, opcode: u16, body: &[u8]) -> Result<()> {
        ensure!(
            self.pending
                .front()
                .is_none_or(|first| self.next_send.wrapping_sub(first.sequence) < WINDOW),
            "outgoing reliable window full"
        );
        let sequence = self.next_send;
        let mut framed = sequence.to_be_bytes().to_vec();
        framed.extend_from_slice(body);
        let packet = self.datagram(opcode, &framed);
        self.socket.send(&packet)?;
        self.sent_count.set(self.sent_count.get() + 1);
        let sent = clock::now();
        self.pending.push_back(Pending {
            sequence,
            packet,
            first_sent: sent,
            sent,
            attempts: 1,
        });
        self.next_send = sequence.wrapping_add(1);
        Ok(())
    }

    /// Drive retransmits and acknowledgements, returning the next full packet.
    /// Complete applications ordered before peer termination drain once before
    /// its error. No network I/O occurs after termination is observed.
    ///
    /// # Errors
    ///
    /// Returns an error for malformed packets, protocol-limit violations,
    /// timeouts, or UDP socket failures.
    pub fn receive(&mut self) -> Result<Option<Application>> {
        self.turn(None)
    }

    /// Like [`Self::receive`], but waits for a datagram until `deadline`
    /// and not for the socket's read timeout, and a [`Waker`] from
    /// [`Self::waker`] ends the wait early. From its first use a thread of
    /// the session's own reads the socket.
    ///
    /// # Errors
    ///
    /// Returns an error for malformed packets, protocol-limit violations,
    /// timeouts, or UDP socket failures.
    pub fn receive_until(&mut self, deadline: Instant) -> Result<Option<Application>> {
        self.turn(Some(deadline))
    }

    /// A handle that ends a wait in [`Self::receive_until`] early, from any
    /// thread. `None` where the socket cannot be read by a thread of its
    /// own, and then no wait can be ended early.
    pub fn waker(&mut self) -> Option<Waker> {
        self.inbox().map(Waker::new)
    }

    /// The inbox, started at its first use. `None` where it cannot start.
    fn inbox(&mut self) -> Option<&Arc<Inbox>> {
        if self.inbox.is_none() {
            self.inbox = Inbox::start(&self.socket).ok();
        }
        self.inbox.as_ref()
    }

    fn service_reliability(&mut self, now: Instant) -> Result<()> {
        for pending in &mut self.pending {
            if now.duration_since(pending.sent) >= RELIABLE_RETRY_INTERVAL {
                ensure!(
                    self.timeouts.retry_allowed(pending, now),
                    "server did not acknowledge a reliable packet"
                );
                self.socket.send(&pending.packet)?;
                self.sent_count.set(self.sent_count.get() + 1);
                pending.sent = now;
                pending.attempts += 1;
            }
        }
        ensure!(
            !self
                .timeouts
                .receive_expired(now.duration_since(self.last_receive)),
            "server stopped responding"
        );
        Ok(())
    }

    /// One turn of the session: what is due is sent, then at most one
    /// datagram is handled. With a deadline the wait for it ends there or
    /// at a wake; without one it ends at the socket's read timeout.
    fn turn(&mut self, deadline: Option<Instant>) -> Result<Option<Application>> {
        if self.termination.is_some() {
            return self.received();
        }
        self.open()?;
        if self.ack_pending && clock::since(self.last_ack) >= Duration::from_millis(100) {
            self.control(0x15, &self.next_receive.wrapping_sub(1).to_be_bytes())?;
            self.ack_pending = false;
            self.last_ack = clock::now();
        }
        if let Some(application) = self.applications.pop_front() {
            return Ok(Some(application));
        }
        self.service_reliability(clock::now())?;
        if clock::now() >= self.next_stats {
            let token =
                u16::try_from(clock::since(self.started).as_millis() % (u128::from(u16::MAX) + 1))?;
            let mut stats = token.to_be_bytes().to_vec();
            let ping = self.ping_times();
            for value in [ping.master, ping.average, ping.low, ping.high, ping.last] {
                stats.extend_from_slice(&value.to_be_bytes());
            }
            stats.extend_from_slice(&self.sent_count.get().to_be_bytes());
            stats.extend_from_slice(&self.received_count.to_be_bytes());
            self.control(7, &stats)?;
            self.stats_request = Some((token, clock::now()));
            self.next_stats = clock::now() + Duration::from_secs(30);
        }
        if deadline.is_some() {
            self.inbox();
        }
        if let Some(inbox) = &self.inbox {
            // Once a thread reads the socket, every datagram comes from it.
            let deadline = deadline.unwrap_or_else(|| Instant::now() + READ_TIMEOUT);
            return match inbox.wait(deadline) {
                Arrival::Datagram(datagram) => self.accept(&datagram),
                Arrival::Failed(error) => Err(error.into()),
                Arrival::Nothing => self.received(),
            };
        }
        // The buffer leaves the session for the read, so the handlers below
        // can borrow the session while they read the datagram.
        let mut packet = std::mem::take(&mut self.receive_buffer);
        let result = self.receive_into(&mut packet);
        self.receive_buffer = packet;
        result
    }

    /// Reads at most one datagram into `packet` and handles it.
    fn receive_into(&mut self, packet: &mut [u8]) -> Result<Option<Application>> {
        match read(&self.socket, packet) {
            Ok(n) => self.accept(&packet[..n]),
            Err(e) if timed_out(&e) => self.received(),
            Err(e) => Err(e.into()),
        }
    }

    /// Whether a datagram ends in this session's CRC of the rest of it. One
    /// that does not is dropped unread.
    fn sealed(&self, datagram: &[u8]) -> bool {
        let Some(end) = datagram.len().checked_sub(self.crc_bytes) else {
            return false;
        };
        let expected = checksum(self.crc_seed, &datagram[..end]).to_be_bytes();
        end >= 2 && datagram[end..] == expected[4 - self.crc_bytes..]
    }

    /// Handles one datagram from the server.
    fn accept(&mut self, packet: &[u8]) -> Result<Option<Application>> {
        self.received_count += 1;
        self.answers.given = 0;
        if packet.starts_with(&[0, 0x1d]) {
            if SessionTermination::out_of_session(packet) {
                self.terminate(SessionTermination::OutOfSession);
                self.open()?;
            }
            return Ok(None);
        }
        if packet.starts_with(&[0, 2]) || !self.sealed(packet) {
            return Ok(None);
        }
        if self.process(&packet[..packet.len() - self.crc_bytes], false, 0)? && !self.closed {
            self.last_receive = clock::now();
        }
        self.received()
    }

    /// Deliver the already completed prefix before reporting peer termination.
    /// The ordinary local-close guard runs before this helper is reached.
    fn received(&mut self) -> Result<Option<Application>> {
        let application = self.applications.pop_front();
        if application.is_none() {
            self.open()?;
        }
        Ok(application)
    }

    // The result says whether the frame counts as session activity. Malformed or
    // wrong-session terminal controls must not postpone the silence deadline.
    // Keeping the opcode dispatch linear makes the session state transitions auditable.
    #[allow(clippy::too_many_lines)]
    fn process(&mut self, packet: &[u8], nested: bool, depth: usize) -> Result<bool> {
        if self.closed {
            return Ok(false);
        }
        ensure!(
            depth < 8 && packet.len() >= 2,
            "invalid nested transport packet"
        );
        if packet[0] != 0 {
            let mut application = vec![packet[0]];
            if !nested && self.compression {
                match packet[1] {
                    0xa5 => application.extend_from_slice(&packet[2..]),
                    0x5a => application.extend(
                        miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(
                            &packet[2..],
                            MAX_INFLATED,
                        )
                        .map_err(|_| anyhow::anyhow!("invalid compressed raw application"))?,
                    ),
                    _ => bail!("unsupported raw application encoding"),
                }
            } else {
                application.extend_from_slice(&packet[1..]);
            }
            self.application(&application, depth + 1)?;
            return Ok(true);
        }
        let opcode = u16::from_be_bytes(packet[..2].try_into().unwrap());
        let decompressed;
        let mut body = &packet[2..];
        if !nested && self.compression {
            ensure!(!body.is_empty(), "missing compression marker");
            match body[0] {
                0xa5 => body = &body[1..],
                0x5a => {
                    decompressed = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(
                        &body[1..],
                        MAX_INFLATED,
                    )
                    .map_err(|_| anyhow::anyhow!("invalid compressed packet"))?;
                    body = &decompressed;
                }
                _ => bail!("unsupported compression marker"),
            }
        }
        match opcode {
            3 => {
                let mut received = false;
                for part in combined::parts(body)? {
                    received |= self.process(part, true, depth + 1)?;
                    if self.closed {
                        break;
                    }
                }
                return Ok(received);
            }
            0x19 => {
                for part in combined::app_parts(body)? {
                    self.application(part, depth + 1)?;
                }
            }
            9 | 13 => {
                ensure!(body.len() >= 2, "missing reliable sequence");
                let sequence = u16::from_be_bytes(body[..2].try_into().unwrap());
                let distance = sequence.wrapping_sub(self.next_receive);
                if distance >= 32768 {
                    self.ack_pending = true;
                    return Ok(true);
                }
                ensure!(distance < WINDOW, "incoming reliable window exceeded");
                let part = &body[2..];
                if distance > 0 {
                    if !self.reorder.hold(sequence, opcode, part) {
                        // Without a receipt the server sends it again, and
                        // by then the missing packet may have come.
                        return Ok(true);
                    }
                    self.answer(0x11, &sequence.to_be_bytes())?;
                } else {
                    self.ordered(opcode, part)?;
                    self.next_receive = self.next_receive.wrapping_add(1);
                    while let Some((opcode, part)) = self.reorder.take(self.next_receive) {
                        self.ordered(opcode, &part)?;
                        self.next_receive = self.next_receive.wrapping_add(1);
                    }
                }
                // A single cumulative acknowledgment covers a burst, including
                // all reliable subpackets in a combined datagram.
                self.ack_pending = true;
            }
            0x15 => {
                ensure!(body.len() == 2, "invalid cumulative acknowledgment");
                let ack = u16::from_be_bytes(body.try_into().unwrap());
                if let Some(first) = self.pending.front() {
                    // The end of this prefix may already have been selectively acknowledged.
                    let oldest = first.sequence;
                    let through = ack.wrapping_sub(oldest);
                    if through < self.next_send.wrapping_sub(oldest) {
                        while self
                            .pending
                            .front()
                            .is_some_and(|p| p.sequence.wrapping_sub(oldest) <= through)
                        {
                            if let Some(pending) = self.pending.pop_front() {
                                self.acknowledged(&pending);
                            }
                        }
                    }
                }
            }
            0x11 => {
                ensure!(body.len() == 2, "invalid out-of-order acknowledgment");
                let seen = u16::from_be_bytes(body.try_into().unwrap());
                if let Some(index) = self.pending.iter().position(|p| p.sequence == seen) {
                    if let Some(pending) = self.pending.remove(index) {
                        self.acknowledged(&pending);
                    }
                }
            }
            5 => {
                let Some(reason) = SessionTermination::disconnect(body, self.id) else {
                    return Ok(false);
                };
                self.terminate(reason);
            }
            // Stateless controls are accepted only as the established standalone
            // datagram, before negotiated framing in receive().
            0x1d => return Ok(false),
            8 => {
                ensure!(body.len() == 38, "invalid session statistics response");
                if let Some((token, sent)) = self.stats_request {
                    if body[..2] == token.to_be_bytes() {
                        // Whole milliseconds, as `/netstats` shows them: a
                        // server on this computer answers in under one, so
                        // the log says the microseconds too.
                        let elapsed = clock::since(sent);
                        log::debug!("Session statistics answered in {} us", elapsed.as_micros());
                        self.rtt = u32::try_from(elapsed.as_millis()).unwrap_or(u32::MAX);
                        self.rtt_min = if self.rtt_count == 0 {
                            self.rtt
                        } else {
                            self.rtt_min.min(self.rtt)
                        };
                        self.rtt_max = self.rtt_max.max(self.rtt);
                        self.rtt_sum += u64::from(self.rtt);
                        self.rtt_count += 1;
                        self.stats_request = None;
                    }
                }
            }
            7 => {
                ensure!(body.len() == 38, "invalid session statistics request");
                let mut reply = body[..2].to_vec();
                let elapsed =
                    u32::try_from(clock::since(self.started).as_millis()).unwrap_or(u32::MAX);
                reply.extend_from_slice(&elapsed.to_be_bytes());
                reply.extend_from_slice(&body[22..38]);
                reply.extend_from_slice(&self.sent_count.get().to_be_bytes());
                reply.extend_from_slice(&self.received_count.to_be_bytes());
                self.answer(8, &reply)?;
            }
            _ => (),
        }
        Ok(true)
    }

    fn open(&self) -> Result<()> {
        if let Some(reason) = self.termination {
            return Err(reason.into());
        }
        ensure!(!self.closed, "session is closed");
        Ok(())
    }

    fn terminate(&mut self, reason: SessionTermination) {
        if self.closed {
            return;
        }
        self.termination = Some(reason);
        self.closed = true;
        self.pending.clear();
        self.reorder.clear();
        self.fragment = None;
        // These applications were fully reassembled and ordered before the
        // terminal control. Keep their delivery order; incomplete work above
        // and any later combined suffix cannot become application evidence.
        self.ack_pending = false;
        self.stats_request = None;
    }

    fn ordered(&mut self, opcode: u16, body: &[u8]) -> Result<()> {
        if opcode == 9 {
            ensure!(
                self.fragment.is_none(),
                "ordinary packet interrupted fragment assembly"
            );
            return self.application(body, 0);
        }
        if let Some((size, collected)) = &mut self.fragment {
            ensure!(
                collected.len() + body.len() <= *size,
                "fragment exceeds declared size"
            );
            collected.extend_from_slice(body);
        } else {
            ensure!(body.len() >= 4, "missing fragment length");
            let size = be32(&body[..4]) as usize;
            ensure!(
                (2..=MAX_APPLICATION).contains(&size) && body.len() - 4 <= size,
                "invalid fragment size"
            );
            self.fragment = Some((size, body[4..].to_vec()));
        }
        if self
            .fragment
            .as_ref()
            .is_some_and(|(size, data)| *size == data.len())
        {
            let (_, data) = self.fragment.take().unwrap();
            self.application(&data, 0)?;
        }
        Ok(())
    }

    fn application(&mut self, mut bytes: &[u8], depth: usize) -> Result<()> {
        ensure!(
            depth < 8
                && bytes.len()
                    >= if self.opcodes == OpcodeWidth::One {
                        1
                    } else {
                        2
                    },
            "invalid nested application packet"
        );
        if bytes.starts_with(&[0, 0x19]) {
            for part in combined::app_parts(&bytes[2..])? {
                self.application(part, depth + 1)?;
            }
            return Ok(());
        }
        // A message that would start with 0 is sent with a 0 before it, so
        // that it is not taken for a transport message; this holds whatever
        // the opcode's width.
        if self.opcodes == OpcodeWidth::Two && bytes == [0, 0] {
            // The escape leaves only one zero byte. There is no complete
            // application opcode to deliver on this stream.
            self.skipped_empty_applications = self.skipped_empty_applications.saturating_add(1);
            log::trace!(
                "Skipped empty escaped application (session total {})",
                self.skipped_empty_applications
            );
            return Ok(());
        }
        if bytes[0] == 0 {
            bytes = &bytes[1..];
        }
        if self.opcodes == OpcodeWidth::One {
            ensure!(!bytes.is_empty(), "truncated escaped application opcode");
            self.applications.push_back(Application {
                opcode: u16::from(bytes[0]),
                body: bytes[1..].to_vec(),
            });
            return Ok(());
        }
        ensure!(bytes.len() >= 2, "truncated escaped application opcode");
        self.applications.push_back(Application {
            opcode: u16::from_le_bytes(bytes[..2].try_into().unwrap()),
            body: bytes[2..].to_vec(),
        });
        Ok(())
    }

    /// Send the session disconnect control packet once. A local close
    /// discards staged applications; if the peer already terminated the
    /// session, its completed prefix remains readable.
    ///
    /// # Errors
    ///
    /// Returns an error when the UDP socket cannot send the disconnect packet.
    pub fn close(&mut self) -> Result<()> {
        if !self.closed {
            self.control(5, &self.id.to_be_bytes())?;
            self.closed = true;
            self.applications.clear();
        }
        Ok(())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.close();
        if let Some(inbox) = &self.inbox {
            inbox.close();
        }
    }
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes(b.try_into().unwrap())
}
/// A session's CRC, before the packet it is of.
fn keyed(seed: u32) -> crc32fast::Hasher {
    let mut hash = crc32fast::Hasher::new();
    hash.update(&seed.to_le_bytes());
    hash
}
fn checksum(seed: u32, packet: &[u8]) -> u32 {
    let mut hash = keyed(seed);
    hash.update(packet);
    hash.finalize()
}

#[cfg(test)]
mod bad_link_end;

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn session() -> (Session, UdpSocket) {
        let peer = UdpSocket::bind("127.0.0.1:0").unwrap();
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.connect(peer.local_addr().unwrap()).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        (
            Session {
                socket,
                receive_buffer: vec![0; 65536],
                inbox: None,
                id: 7,
                crc_seed: 0x1122_3344,
                crc_bytes: 2,
                compression: true,
                max_datagram: 512,
                opcodes: OpcodeWidth::Two,
                timeouts: Timeouts::Standard,
                next_send: 0,
                next_receive: 0,
                ack_pending: false,
                last_ack: Instant::now(),
                reorder: Reorder::for_datagrams_of(512),
                answers: Answers::default(),
                pending: VecDeque::new(),
                fragment: None,
                applications: VecDeque::new(),
                last_receive: Instant::now(),
                started: Instant::now(),
                next_stats: Instant::now() + Duration::from_secs(10),
                stats_request: None,
                rtt: 0,
                rtt_min: 0,
                rtt_max: 0,
                rtt_sum: 0,
                rtt_count: 0,
                reliable_sum: 0,
                reliable_count: 0,
                sent_count: Cell::new(0),
                received_count: 0,
                skipped_empty_applications: 0,
                closed: false,
                termination: None,
            },
            peer,
        )
    }

    pub(super) fn packet(session: &Session, op: u16, seq: u16, body: &[u8]) -> Vec<u8> {
        let mut data = seq.to_be_bytes().to_vec();
        data.extend_from_slice(body);
        session.datagram(op, &data)
    }

    #[test]
    fn reordered_fragments_cross_sequence_wrap_once() {
        let (mut session, _peer) = session();
        session.next_receive = 65534;
        let mut first = 6u32.to_be_bytes().to_vec();
        first.extend_from_slice(&[4, 16]);
        for (seq, data) in [(0, &b"!"[..]), (65534, &first), (65535, &b"hey"[..])] {
            let frame = packet(&session, 13, seq, data);
            session
                .process(&frame[..frame.len() - 2], false, 0)
                .unwrap();
        }
        assert_eq!(session.next_receive, 1);
        let chat = session.applications.pop_front().unwrap();
        assert_eq!((chat.opcode, chat.body), (0x1004, b"hey!".to_vec()));
        let duplicate = packet(&session, 13, 0, b"!");
        session
            .process(&duplicate[..duplicate.len() - 2], false, 0)
            .unwrap();
        assert!(session.applications.is_empty());
        assert!(session.reorder.is_empty());
    }

    #[test]
    fn a_one_byte_stream_writes_and_reads_its_opcode_in_one_byte() {
        let (session, peer) = session();
        let mut session = session.with_one_byte_opcodes();
        session.compression = false;
        // A chat server's login: opcode 0x01, then a body that leads with 0.
        session.send(0x01, b"\0SOE.EQ.x").unwrap();
        let sent = &session.pending[0].packet;
        assert_eq!(&sent[..2], &[0, 9]);
        assert_eq!(&sent[4..sent.len() - 2], b"\x01\0SOE.EQ.x");
        // Only an opcode from 1 to 0xff fits.
        assert!(session.send(0x100, b"x").is_err());
        assert!(session.send(0, b"x").is_err());
        assert!(session.send_unreliable(0x100, b"x").is_err());
        // What the server sends reads the same way, an empty body too.
        for (seq, data) in [(0, &b"\x03hello"[..]), (1, &b"\x06"[..])] {
            let frame = packet(&session, 9, seq, data);
            peer.send_to(&frame, session.socket.local_addr().unwrap())
                .unwrap();
        }
        let first = session.receive().unwrap().unwrap();
        assert_eq!((first.opcode, first.body), (0x03, b"hello".to_vec()));
        let second = session.receive().unwrap().unwrap();
        assert_eq!((second.opcode, second.body), (0x06, Vec::new()));
    }

    #[test]
    fn a_session_carries_two_byte_opcodes_unless_told_otherwise() {
        let (mut session, _peer) = session();
        assert_eq!(session.opcodes, OpcodeWidth::Two);
        session.compression = false;
        session.send(0x4110, b"hi").unwrap();
        session.send(0x4100, b"").unwrap();
        let first = &session.pending[0].packet;
        assert_eq!(&first[4..first.len() - 2], b"\x10\x41hi");
        let second = &session.pending[1].packet;
        assert_eq!(&second[4..second.len() - 2], b"\0\0\x41");
        session.application(b"\x10\x41hi", 0).unwrap();
        let read = session.applications.pop_front().unwrap();
        assert_eq!((read.opcode, read.body), (0x4110, b"hi".to_vec()));
    }

    #[test]
    fn a_one_byte_stream_reads_a_combined_packet_part_by_part() {
        let (session, _peer) = session();
        let mut session = session.with_one_byte_opcodes();
        session
            .application(&[0, 0x19, 3, 0x03, b'h', b'i', 1, 0x06], 0)
            .unwrap();
        let first = session.applications.pop_front().unwrap();
        assert_eq!((first.opcode, first.body), (0x03, b"hi".to_vec()));
        let second = session.applications.pop_front().unwrap();
        assert_eq!((second.opcode, second.body), (0x06, Vec::new()));
    }

    #[test]
    fn empty_escaped_messages_preserve_neighboring_applications() {
        let (mut session, _peer) = session();
        for message in [&[4, 16, 1][..], &[0, 0], &[0, 0], &[0, 0, 16, 2]] {
            session.application(message, 0).unwrap();
        }
        let delivered: Vec<_> = session
            .applications
            .drain(..)
            .map(|a| (a.opcode, a.body))
            .collect();
        assert_eq!(delivered, [(0x1004, vec![1]), (0x1000, vec![2])]);
        assert!(session.application(&[0], 0).is_err());
        assert!(session.application(&[0, 0], 8).is_err());
        assert_eq!(session.skipped_empty_applications, 2);
    }

    #[test]
    fn a_one_byte_stream_reads_an_escaped_opcode_0() {
        // A chat server's keep-alive: opcode 0 with nothing after it, sent
        // with the escaping 0 before it.
        let (session, _peer) = session();
        let mut session = session.with_one_byte_opcodes();
        session.application(&[0, 0], 0).unwrap();
        let read = session.applications.pop_front().unwrap();
        assert_eq!((read.opcode, read.body), (0, Vec::new()));
        assert!(session.application(&[0], 0).is_err());
    }

    #[test]
    fn damaged_datagram_is_discarded_then_retransmission_delivered() {
        let (mut session, peer) = session();
        let frame = packet(&session, 9, 0, b"\x04\x10hello");
        let mut damaged = frame.clone();
        damaged[5] ^= 0x80;
        peer.send_to(&damaged, session.socket.local_addr().unwrap())
            .unwrap();
        assert!(session.receive().unwrap().is_none());
        peer.send_to(&frame, session.socket.local_addr().unwrap())
            .unwrap();
        assert_eq!(session.receive().unwrap().unwrap().body, b"hello");
    }

    #[test]
    fn selective_receipts_leave_only_the_gap_for_the_retry_timer() {
        let (mut session, _peer) = session();
        session.next_send = u16::MAX;
        for payload in *b"abc" {
            session.send(1, &[payload]).unwrap();
        }
        let deadline_start = session.pending[0].sent;
        let receipt = packet(&session, 0x11, 0, &[]);
        for _ in 0..3 {
            session.accept(&receipt).unwrap();
        }
        assert_eq!(session.sent_count.get(), 3);
        assert_eq!(session.pending.len(), 2);
        assert_eq!(session.pending[0].sent, deadline_start);
        assert_eq!(session.pending[0].sequence, u16::MAX);
        assert_eq!(session.pending[1].sequence, 1);

        assert_eq!(session.unacknowledged_seconds(), 0);
        let earlier = Instant::now().checked_sub(Duration::from_secs(2)).unwrap();
        session.pending[0].first_sent = earlier;
        session.pending[0].sent = earlier;
        session.receive().unwrap();
        assert_eq!(session.sent_count.get(), 4);
        // Another send does not make the packet any younger.
        assert_eq!(session.unacknowledged_seconds(), 2);
        assert_eq!(session.pending[0].attempts, 2);
        assert_eq!(session.pending[1].attempts, 1);
        // An acknowledgment for an unsent packet cannot retire the gap.
        session.accept(&packet(&session, 0x15, 2, &[])).unwrap();
        assert_eq!(session.pending.len(), 2);
        // A cumulative receipt for the already-retired sequence closes the gap.
        session.accept(&packet(&session, 0x15, 0, &[])).unwrap();
        assert_eq!(session.pending.len(), 1);
        assert_eq!(session.pending[0].sequence, 1);
        session.accept(&packet(&session, 0x11, 1, &[])).unwrap();
        session.send(1, b"next").unwrap();
        assert_eq!(session.pending.len(), 1);
        assert_eq!(session.pending[0].sequence, 2);
    }

    #[test]
    fn outgoing_fragment_sizes_and_cumulative_ack() {
        let (mut session, _peer) = session();
        let body: Vec<u8> = (0..=u8::MAX).cycle().take(2056).collect();
        session.send(0x5072, &body).unwrap();
        assert_eq!(session.pending.len(), 5);
        assert!(session.pending.iter().all(|p| p.packet.len() <= 512));
        let frames: Vec<_> = session.pending.iter().map(|p| p.packet.clone()).collect();
        for frame in frames {
            session
                .process(&frame[..frame.len() - 2], false, 0)
                .unwrap();
        }
        assert_eq!(session.applications.pop_front().unwrap().body, body);
        let ack = session.datagram(0x15, &4u16.to_be_bytes());
        session.process(&ack[..ack.len() - 2], false, 0).unwrap();
        assert!(session.pending.is_empty());
    }

    #[test]
    fn raw_position_packet_uses_marker_between_opcode_bytes() {
        let (mut session, peer) = session();
        let position = [0; 36];
        session.send_unreliable(0x14cb, &position).unwrap();
        let mut bytes = [0; 512];
        let n = peer.recv(&mut bytes).unwrap();
        assert_eq!(&bytes[..2], &[0xcb, 0x5a]);
        assert!(n < 41);
        peer.send_to(&bytes[..n], session.socket.local_addr().unwrap())
            .unwrap();
        let packet = session.receive().unwrap().unwrap();
        assert_eq!(packet.opcode, 0x14cb);
        assert_eq!(packet.body, position);
    }

    #[test]
    fn reliable_burst_gets_one_cumulative_ack() {
        let (mut session, peer) = session();
        peer.set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        for sequence in 0..200 {
            let frame = packet(&session, 9, sequence, b"\x04\x10hello");
            session
                .process(&frame[..frame.len() - 2], false, 0)
                .unwrap();
        }
        let mut wire = [0; 512];
        assert!(
            peer.recv(&mut wire).is_err(),
            "burst must not ACK each packet"
        );
        session.last_ack = Instant::now()
            .checked_sub(Duration::from_millis(100))
            .unwrap();
        assert!(session.receive().unwrap().is_some());
        let n = peer.recv(&mut wire).unwrap();
        assert_eq!(&wire[..n], session.datagram(0x15, &199u16.to_be_bytes()));
        assert!(!session.ack_pending);
    }

    #[test]
    fn a_combined_reliable_packet_of_255_bytes_is_delivered() {
        let (mut session, _peer) = session();
        // A reliable packet: OP_Packet, sequence 0, then an application packet.
        let mut reliable = vec![0, 9, 0, 0, 0x04, 0x10];
        reliable.resize(255, b'x');
        let mut combined = vec![255];
        combined.extend_from_slice(&reliable);
        combined.extend_from_slice(&[4, 0, 0x15, 0, 0]);
        let frame = session.datagram(3, &combined);
        session
            .process(&frame[..frame.len() - 2], false, 0)
            .unwrap();
        let chat = session.applications.pop_front().unwrap();
        assert_eq!((chat.opcode, chat.body.len()), (0x1004, 249));
    }
}

#[cfg(test)]
mod termination_tests;

#[cfg(test)]
mod waiting_tests;

#[cfg(test)]
mod ping_tests;

#[cfg(test)]
mod receive_clock_tests;
#[cfg(all(test, feature = "replay"))]
mod recorded_tests;
#[cfg(test)]
mod reorder_tests;
#[cfg(test)]
mod timeout_tests;
