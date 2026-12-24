//! Reliable UDP framing used by the 2001-era EQMac/TAKP client.

use crate::clock;
use crate::inbox::{Arrival, Inbox, Waker};
use crate::modern::Application;
use crate::socket::{read, send, timed_out};
use anyhow::{ensure, Context, Result};
use std::{
    collections::{HashMap, VecDeque},
    net::{SocketAddr, UdpSocket},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

const MAX_APPLICATION: usize = 16 * 1024 * 1024;
const FRAGMENT_FIRST: usize = 510;
const FRAGMENT_NEXT: usize = 512;
const MAX_FRAGMENTS: usize = 1 + MAX_APPLICATION / FRAGMENT_NEXT;
const MAX_FRAGMENT_GROUPS: usize = 16;
const WINDOW: usize = 2048;
/// How long a read of the socket waits for a datagram.
const READ_TIMEOUT: Duration = Duration::from_millis(50);
/// How long a server that has closed may be silent while something it sent
/// before that is still missing. Our choice: Quarm repeats it every 450 ms
/// (`EQOldStream::SendPacketQueue`) and TAKP after a few round trips, so by
/// then several repeats are lost, or the server is gone.
const CLOSING_SILENCE: Duration = Duration::from_secs(5);

const A_ARQ: u8 = 1 << 1;
const A_CLOSING_1: u8 = 1 << 2;
const A_FRAGMENT: u8 = 1 << 3;
const A_ASQ: u8 = 1 << 4;
const A_SEQUENCE_START: u8 = 1 << 5;
const A_CLOSING_2: u8 = 1 << 6;
/// The server has every packet up to the number that follows.
const B_ARSP: u8 = 1 << 2;
/// The server has the packet of the number that follows, and misses one
/// before it. TAKP's sends this when the gap is more than eight packets back
/// (rdplib `rx_append_ack`).
const B_ARSP_AFTER_GAP: u8 = 1 << 3;

struct Pending {
    arq: u16,
    wire: Vec<u8>,
    first_sent: Instant,
    sent: Instant,
    attempts: u8,
}

impl Pending {
    /// Gives the datagram the packet number of its next send; the message in
    /// it keeps its ARQ.
    ///
    /// The original clients number every send, repeats too, and TAKP's server
    /// counts on it: before it reads anything else it drops a packet number
    /// it has seen, or one more than 64 behind the newest (rdplib
    /// `rx_validate_seqnum_arrival`). Under its old number, a message whose
    /// acknowledgement was lost is never acknowledged again. Quarm's server
    /// compares the number with nothing (`EQOldStream::ProcessPacket`).
    fn renumber(&mut self, sequence: u16) {
        let end = self.wire.len() - 4;
        self.wire[2..4].copy_from_slice(&sequence.to_be_bytes());
        let crc = crc32fast::hash(&self.wire[..end]);
        self.wire[end..].copy_from_slice(&crc.to_be_bytes());
    }
}

struct Fragment {
    opcode: Option<u16>,
    parts: Vec<Option<Vec<u8>>>,
}

struct Decoded {
    header_a: u8,
    arsp: Option<u16>,
    arsp_after_gap: Option<u16>,
    selective_ack: Vec<u8>,
    arq: Option<u16>,
    fragment: Option<(u16, u16, u16)>,
    opcode: Option<u16>,
    body: Vec<u8>,
}

impl Decoded {
    /// Whether the sender closes the stream with this packet.
    const fn closes(&self) -> bool {
        self.header_a & (A_CLOSING_1 | A_CLOSING_2) == (A_CLOSING_1 | A_CLOSING_2)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Open,
    /// The server has closed, and all it sent before that is here. The
    /// session ends once its owner has taken the last application.
    ServerClosed,
    Ended,
}

/// Both legacy closing flags arrived from the server. The flags give
/// no reason for the close.
#[derive(Debug, thiserror::Error)]
#[error("server closed session")]
pub struct ServerClosed;

/// One legacy EQ UDP stream. Unlike the later Daybreak stream, it begins with
/// an application packet and has no separate session negotiation datagram.
pub struct OldSession {
    socket: UdpSocket,
    /// One datagram's room, kept for the session: a receive reads into it
    /// and nothing reads past the length the socket gave.
    receive_buffer: Vec<u8>,
    /// The socket's datagrams, once a thread reads them for the session.
    /// Until then the session reads the socket itself.
    inbox: Option<Arc<Inbox>>,
    next_sequence: u16,
    next_arq: u16,
    next_asq: u8,
    next_fragment: u16,
    sent_start: bool,
    received_start: Option<u16>,
    last_received_arq: Option<u16>,
    ack_pending: bool,
    last_ack: Instant,
    reorder: HashMap<u16, Decoded>,
    pending: VecDeque<Pending>,
    fragments: HashMap<u16, Fragment>,
    applications: VecDeque<Application>,
    last_receive: Instant,
    state: State,
}

impl OldSession {
    /// Open a legacy stream to an `EQMac` login, world, or zone endpoint.
    ///
    /// # Errors
    ///
    /// Returns an error when cancellation was requested or the UDP socket
    /// cannot be bound, connected, or configured.
    pub fn connect_cancellable(address: SocketAddr, stop: &AtomicBool) -> Result<Self> {
        ensure!(!stop.load(Ordering::Relaxed), "shutdown requested");
        let socket = UdpSocket::bind(if address.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        })?;
        socket.connect(address)?;
        socket.set_read_timeout(Some(READ_TIMEOUT))?;
        Ok(Self::on(socket))
    }

    /// A fresh stream on a connected socket. Nothing is sent to open it.
    fn on(socket: UdpSocket) -> Self {
        Self {
            socket,
            receive_buffer: vec![0; 65_536],
            inbox: None,
            next_sequence: 0,
            // EQOldStream omits ARSP zero and drops SEQStart at its current
            // expected ARQ (initially one). Two establishes an acknowledgeable
            // origin with the startup flag retained for EQMac login services.
            next_arq: 2,
            next_asq: 0,
            next_fragment: 0,
            sent_start: false,
            received_start: None,
            last_received_arq: None,
            ack_pending: false,
            last_ack: clock::now(),
            reorder: HashMap::new(),
            pending: VecDeque::new(),
            fragments: HashMap::new(),
            applications: VecDeque::new(),
            last_receive: clock::now(),
            state: State::Open,
        }
    }

    /// Exact monotonic time of this owner's last accepted receive processing.
    /// Initially the existing construction baseline; not proof of an incoming datagram.
    #[must_use]
    pub const fn last_received_at(&self) -> Option<Instant> {
        Some(self.last_receive)
    }

    /// Return whole seconds since the last valid server datagram.
    #[must_use]
    pub fn last_received_seconds(&self) -> u64 {
        clock::since(self.last_receive).as_secs()
    }

    /// Whole seconds since the oldest reliable packet that the server has not
    /// acknowledged was first sent; 0 when it has acknowledged them all.
    #[must_use]
    pub fn unacknowledged_seconds(&self) -> u64 {
        self.pending
            .front()
            .map_or(0, |oldest| clock::since(oldest.first_sent).as_secs())
    }

    /// Send one reliable application packet, using `EQMac`'s 510/512-byte fragments.
    ///
    /// # Errors
    ///
    /// Returns an error when the session is closed, a protocol limit is
    /// exceeded, or the UDP socket cannot send a fragment.
    pub fn send(&mut self, opcode: u16, body: &[u8]) -> Result<()> {
        ensure!(self.state != State::Ended, "session is closed");
        ensure!(body.len() <= MAX_APPLICATION, "application too large");
        if body.len() < FRAGMENT_NEXT {
            self.send_part(Some(opcode), body, None, true)?;
            return Ok(());
        }

        let total = 1 + body
            .len()
            .saturating_sub(FRAGMENT_FIRST)
            .div_ceil(FRAGMENT_NEXT);
        let total = u16::try_from(total)?;
        let fragment_id = self.next_fragment;
        self.next_fragment = self.next_fragment.wrapping_add(1);
        let mut offset = 0;
        for current in 0..total {
            let length = if current == 0 {
                FRAGMENT_FIRST
            } else {
                FRAGMENT_NEXT
            }
            .min(body.len() - offset);
            self.send_part(
                (current == 0).then_some(opcode),
                &body[offset..offset + length],
                Some((fragment_id, current, total)),
                current == 0,
            )?;
            offset += length;
        }
        Ok(())
    }

    fn send_part(
        &mut self,
        opcode: Option<u16>,
        body: &[u8],
        fragment: Option<(u16, u16, u16)>,
        include_asq: bool,
    ) -> Result<()> {
        ensure!(self.pending.len() < WINDOW, "outgoing reliable window full");
        let arq = self.next_arq;
        self.next_arq = self.next_arq.wrapping_add(1);
        let mut header_a = A_ARQ;
        if !self.sent_start {
            header_a |= A_SEQUENCE_START;
            self.sent_start = true;
        }
        if fragment.is_some() {
            header_a |= A_FRAGMENT;
        }
        if include_asq {
            header_a |= A_ASQ;
        }
        let wire = self.frame(header_a, Some(arq), fragment, opcode, body, include_asq);
        send(&self.socket, &wire)?;
        let now = clock::now();
        self.pending.push_back(Pending {
            arq,
            wire,
            first_sent: now,
            sent: now,
            attempts: 1,
        });
        Ok(())
    }

    fn frame(
        &mut self,
        header_a: u8,
        arq: Option<u16>,
        fragment: Option<(u16, u16, u16)>,
        opcode: Option<u16>,
        body: &[u8],
        include_asq: bool,
    ) -> Vec<u8> {
        let arsp = self.ack_pending.then_some(self.last_received_arq).flatten();
        if arsp.is_some() {
            self.ack_pending = false;
            self.last_ack = clock::now();
        }
        let mut wire = Vec::with_capacity(body.len() + 20);
        wire.push(header_a);
        wire.push(if arsp.is_some() { B_ARSP } else { 0 });
        wire.extend_from_slice(&self.next_sequence.to_be_bytes());
        self.next_sequence = self.next_sequence.wrapping_add(1);
        if let Some(arsp) = arsp {
            wire.extend_from_slice(&arsp.to_be_bytes());
        }
        if let Some(arq) = arq {
            wire.extend_from_slice(&arq.to_be_bytes());
        }
        if let Some((sequence, current, total)) = fragment {
            wire.extend_from_slice(&sequence.to_be_bytes());
            wire.extend_from_slice(&current.to_be_bytes());
            wire.extend_from_slice(&total.to_be_bytes());
        }
        if include_asq {
            wire.extend_from_slice(&[0, self.next_asq]);
            self.next_asq = self.next_asq.wrapping_add(1);
        }
        if let Some(opcode) = opcode {
            wire.extend_from_slice(&opcode.to_be_bytes());
        }
        if opcode.is_some() || fragment.is_some() {
            wire.extend_from_slice(body);
        }
        let crc = crc32fast::hash(&wire);
        wire.extend_from_slice(&crc.to_be_bytes());
        wire
    }

    /// Drive acknowledgements and retransmits, returning the next application packet.
    ///
    /// # Errors
    ///
    /// Returns an error for malformed datagrams, protocol-limit violations,
    /// timeouts, or UDP socket failures. After a server close, the first
    /// read past the last available message returns [`ServerClosed`].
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
    /// Returns an error for malformed datagrams, protocol-limit violations,
    /// timeouts, or UDP socket failures. The same [`ServerClosed`] rule
    /// applies as in [`Self::receive`].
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

    /// One turn of the session: what is due is sent, then at most one
    /// datagram is handled. With a deadline the wait for it ends there or
    /// at a wake; without one it ends at the socket's read timeout.
    fn turn(&mut self, deadline: Option<Instant>) -> Result<Option<Application>> {
        if let Some(application) = self.applications.pop_front() {
            return Ok(Some(application));
        }
        if self.state == State::ServerClosed {
            self.state = State::Ended;
            return Err(ServerClosed.into());
        }
        ensure!(self.state != State::Ended, "server closed session");

        if self.ack_pending && clock::since(self.last_ack) >= Duration::from_millis(100) {
            self.send_ack()?;
        }
        for pending in &mut self.pending {
            if clock::since(pending.sent) >= Duration::from_secs(3) {
                ensure!(pending.attempts < 10, "server did not acknowledge a packet");
                pending.renumber(self.next_sequence);
                self.next_sequence = self.next_sequence.wrapping_add(1);
                send(&self.socket, &pending.wire)?;
                pending.sent = clock::now();
                pending.attempts += 1;
            }
        }
        ensure!(
            clock::since(self.last_receive) < Duration::from_secs(60),
            "server stopped responding"
        );

        if deadline.is_some() {
            self.inbox();
        }
        // What this protocol cannot read is dropped, as the modern transport
        // does: anybody can send a datagram from the server's address.
        let packet = if let Some(inbox) = &self.inbox {
            // Once a thread reads the socket, every datagram comes from it.
            let deadline = deadline.unwrap_or_else(|| Instant::now() + READ_TIMEOUT);
            match inbox.wait(deadline) {
                Arrival::Datagram(datagram) => decode(&datagram).ok(),
                Arrival::Failed(error) => return Err(error.into()),
                Arrival::Nothing => None,
            }
        } else {
            match read(&self.socket, &mut self.receive_buffer) {
                Ok(length) => decode(&self.receive_buffer[..length]).ok(),
                Err(error) if timed_out(&error) => None,
                Err(error) => return Err(error.into()),
            }
        };
        if let Some(packet) = packet {
            self.last_receive = clock::now();
            self.process(packet)?;
        } else if clock::since(self.last_receive) >= CLOSING_SILENCE
            && self.reorder.values().any(Decoded::closes)
        {
            // What it sent before closing is lost for good.
            self.state = State::ServerClosed;
        }
        Ok(self.applications.pop_front())
    }

    fn send_ack(&mut self) -> Result<()> {
        let wire = self.frame(0, None, None, None, &[], false);
        send(&self.socket, &wire)?;
        Ok(())
    }

    fn process(&mut self, packet: Decoded) -> Result<()> {
        if let Some(arsp) = packet.arsp {
            self.acknowledge(arsp);
        }
        if let Some(arsp) = packet.arsp_after_gap {
            self.pending.retain(|pending| pending.arq != arsp);
            for pending in &mut self.pending {
                if arsp.wrapping_sub(pending.arq) < 32768 {
                    pending.sent = clock::now()
                        .checked_sub(Duration::from_secs(3))
                        .unwrap_or_else(clock::now);
                }
            }
        }
        if !packet.selective_ack.is_empty() {
            // The legacy bit field describes the packets after the number it
            // came with. One retires that packet; zero requests
            // retransmission of that packet.
            let start = packet
                .arsp
                .or(packet.arsp_after_gap)
                .unwrap_or(0)
                .wrapping_add(1);
            for (byte_index, byte) in packet.selective_ack.iter().enumerate() {
                for bit in 0..8 {
                    let offset = u16::try_from(byte_index * 8 + bit)
                        .context("selective ACK offset exceeds sequence space")?;
                    let arq = start.wrapping_add(offset);
                    if byte & (0x80 >> bit) != 0 {
                        self.pending.retain(|pending| pending.arq != arq);
                    } else if let Some(pending) = self.pending.iter_mut().find(|p| p.arq == arq) {
                        pending.sent = clock::now()
                            .checked_sub(Duration::from_secs(3))
                            .unwrap_or_else(clock::now);
                    }
                }
            }
        }

        let Some(arq) = packet.arq else {
            return self.deliver(packet);
        };
        if packet.header_a & A_SEQUENCE_START != 0 && self.received_start != Some(arq) {
            // A retransmitted start belongs to the same reliable stream;
            // it must not rewind delivery or discard buffered successors.
            self.received_start = Some(arq);
            if self.last_received_arq.is_some() {
                self.reorder.clear();
            }
            self.last_received_arq = Some(arq.wrapping_sub(1));
        } else if self.last_received_arq.is_none() {
            if arq == 0 {
                self.last_received_arq = Some(u16::MAX);
            } else {
                ensure!(
                    self.reorder.len() < WINDOW,
                    "incoming reliable window exceeded"
                );
                self.reorder.entry(arq).or_insert(packet);
                return Ok(());
            }
        }
        if let Some(last) = self.last_received_arq {
            let expected = last.wrapping_add(1);
            let distance = arq.wrapping_sub(expected);
            if distance >= 32768 {
                self.ack_pending = true;
                if packet.closes() {
                    // No repeat: the session would have ended with the first.
                    self.state = State::ServerClosed;
                }
                return Ok(());
            }
            ensure!(
                usize::from(distance) < WINDOW,
                "incoming reliable window exceeded"
            );
            if distance > 0 {
                self.reorder.entry(arq).or_insert(packet);
                return Ok(());
            }
        }
        self.accept(arq, packet)?;
        while let Some(last) = self.last_received_arq {
            let expected = last.wrapping_add(1);
            let Some(packet) = self.reorder.remove(&expected) else {
                break;
            };
            self.accept(expected, packet)?;
        }
        Ok(())
    }

    fn accept(&mut self, arq: u16, packet: Decoded) -> Result<()> {
        self.last_received_arq = Some(arq);
        self.ack_pending = true;
        self.deliver(packet)
    }

    fn deliver(&mut self, packet: Decoded) -> Result<()> {
        if packet.closes() {
            self.state = State::ServerClosed;
            return Ok(());
        }
        let Some((sequence, current, total)) = packet.fragment else {
            if let Some(opcode) = packet.opcode {
                self.applications.push_back(Application {
                    opcode,
                    body: packet.body,
                });
            }
            return Ok(());
        };
        ensure!(total > 0 && current < total, "invalid fragment indexes");
        ensure!(
            usize::from(total) <= MAX_FRAGMENTS,
            "fragment count exceeds application limit"
        );
        if !self.fragments.contains_key(&sequence) {
            ensure!(
                self.fragments.len() < MAX_FRAGMENT_GROUPS,
                "too many fragment groups"
            );
        }
        let fragment = self.fragments.entry(sequence).or_insert_with(|| Fragment {
            opcode: None,
            parts: vec![None; total as usize],
        });
        ensure!(
            fragment.parts.len() == total as usize,
            "fragment count changed"
        );
        if packet.opcode.is_some() {
            fragment.opcode = packet.opcode;
        }
        fragment.parts[current as usize] = Some(packet.body);
        if fragment.opcode.is_some() && fragment.parts.iter().all(Option::is_some) {
            let mut fragment = self.fragments.remove(&sequence).unwrap();
            let mut body = Vec::new();
            for part in &mut fragment.parts {
                body.extend(part.take().unwrap());
            }
            ensure!(
                body.len() <= MAX_APPLICATION,
                "reassembled application too large"
            );
            self.applications.push_back(Application {
                opcode: fragment.opcode.unwrap(),
                body,
            });
        }
        Ok(())
    }

    fn acknowledge(&mut self, arsp: u16) {
        while self
            .pending
            .front()
            .is_some_and(|pending| arsp.wrapping_sub(pending.arq) < 32768)
        {
            self.pending.pop_front();
        }
    }

    /// Send the legacy closing flags once.
    ///
    /// # Errors
    ///
    /// Returns an error when the UDP socket cannot send the closing packet.
    pub fn close(&mut self) -> Result<()> {
        if self.state != State::Ended {
            let arq = self.next_arq;
            self.next_arq = self.next_arq.wrapping_add(1);
            let wire = self.frame(
                A_CLOSING_1 | A_CLOSING_2 | A_ARQ,
                Some(arq),
                None,
                None,
                &[],
                false,
            );
            send(&self.socket, &wire)?;
            self.state = State::Ended;
        }
        Ok(())
    }
}

impl Drop for OldSession {
    fn drop(&mut self) {
        let _ = self.close();
        if let Some(inbox) = &self.inbox {
            inbox.close();
        }
    }
}

fn decode(wire: &[u8]) -> Result<Decoded> {
    ensure!(wire.len() >= 10, "truncated legacy datagram");
    let payload_end = wire.len() - 4;
    let expected = u32::from_be_bytes(wire[payload_end..].try_into().unwrap());
    ensure!(
        crc32fast::hash(&wire[..payload_end]) == expected,
        "invalid legacy CRC"
    );

    let header_a = wire[0];
    let header_b = wire[1];
    let mut position = 4; // two header bytes and the global sequence
    let arsp = if header_b & B_ARSP != 0 {
        Some(take_word(wire, &mut position, payload_end)?)
    } else {
        None
    };
    let arsp_after_gap = if header_b & B_ARSP_AFTER_GAP != 0 {
        Some(take_word(wire, &mut position, payload_end)?)
    } else {
        None
    };
    let selective_length = usize::from(header_b >> 4);
    ensure!(
        position + selective_length <= payload_end,
        "truncated selective ACK"
    );
    let selective_ack = wire[position..position + selective_length].to_vec();
    position += selective_length;
    let arq = if header_a & A_ARQ != 0 {
        Some(take_word(wire, &mut position, payload_end)?)
    } else {
        None
    };
    let fragment = if header_a & A_FRAGMENT != 0 {
        Some((
            take_word(wire, &mut position, payload_end)?,
            take_word(wire, &mut position, payload_end)?,
            take_word(wire, &mut position, payload_end)?,
        ))
    } else {
        None
    };
    if header_a & A_ASQ != 0 {
        let length = if header_a & A_ARQ != 0 { 2 } else { 1 };
        ensure!(position + length <= payload_end, "truncated ASQ");
        position += length;
    }
    let has_application = payload_end.saturating_sub(position) > 0
        && header_a & (A_CLOSING_1 | A_CLOSING_2) != (A_CLOSING_1 | A_CLOSING_2);
    let opcode = if has_application && fragment.is_none_or(|(_, current, _)| current == 0) {
        Some(take_word(wire, &mut position, payload_end)?)
    } else {
        None
    };
    Ok(Decoded {
        header_a,
        arsp,
        arsp_after_gap,
        selective_ack,
        arq,
        fragment,
        opcode,
        body: wire[position..payload_end].to_vec(),
    })
}

fn take_word(wire: &[u8], position: &mut usize, end: usize) -> Result<u16> {
    ensure!(*position + 2 <= end, "truncated legacy header");
    let value = u16::from_be_bytes(wire[*position..*position + 2].try_into().unwrap());
    *position += 2;
    Ok(value)
}

#[cfg(test)]
mod bad_link_end;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::held::HeldClock;

    const CLOSING: u8 = A_CLOSING_1 | A_CLOSING_2 | A_ARQ;

    fn session() -> (OldSession, UdpSocket) {
        let peer = UdpSocket::bind("127.0.0.1:0").unwrap();
        peer.set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        let session =
            OldSession::connect_cancellable(peer.local_addr().unwrap(), &AtomicBool::new(false))
                .unwrap();
        (session, peer)
    }

    #[test]
    fn first_application_uses_old_stream_flags_byte_order_and_crc() {
        let (mut session, peer) = session();
        session.send(0x5900, &[]).unwrap();
        let mut wire = [0; 64];
        let length = peer.recv(&mut wire).unwrap();
        assert_eq!(length, 14);
        assert_eq!(&wire[..length - 4], &[0x32, 0, 0, 0, 0, 2, 0, 0, 0x59, 0]);
        assert_eq!(
            &wire[length - 4..length],
            crc32fast::hash(&wire[..length - 4]).to_be_bytes()
        );
        let decoded = decode(&wire[..length]).unwrap();
        assert_eq!(decoded.opcode, Some(0x5900));
        assert_eq!(decoded.arq, Some(2));
    }

    #[test]
    fn fragmented_application_reassembles_after_reordering() {
        let (mut sender, peer) = session();
        let body: Vec<_> = (0..=u8::MAX).cycle().take(1300).collect();
        sender.send(0x3640, &body).unwrap();
        let mut wires = Vec::new();
        for _ in 0..3 {
            let mut wire = vec![0; 1024];
            let length = peer.recv(&mut wire).unwrap();
            wire.truncate(length);
            wires.push(wire);
        }

        let (mut receiver, _unused) = session();
        assert_eq!(decode(&wires[0]).unwrap().fragment, Some((0, 0, 3)));
        assert_eq!(decode(&wires[1]).unwrap().fragment, Some((0, 1, 3)));
        assert_eq!(decode(&wires[2]).unwrap().fragment, Some((0, 2, 3)));
        for index in [1, 0, 2] {
            receiver.process(decode(&wires[index]).unwrap()).unwrap();
        }
        let application = receiver.applications.pop_front().unwrap();
        assert_eq!(application.opcode, 0x3640);
        assert_eq!(application.body.len(), body.len());
        assert_eq!(application.body, body);
    }

    #[test]
    fn acknowledgment_removes_every_prior_reliable_packet() {
        let (mut session, _peer) = session();
        session.send(0x5900, &[]).unwrap();
        session.send(0x0100, &[0; 40]).unwrap();
        assert_eq!(session.pending.len(), 2);
        session.acknowledge(3);
        assert!(session.pending.is_empty());
    }

    #[test]
    fn cumulative_ack_and_retry_keep_the_reliable_sequence_across_wraparound() {
        let (mut session, peer) = session();
        session.next_arq = u16::MAX;
        for opcode in [0x5818, 0x8b40, 0x0180] {
            session.send(opcode, &[]).unwrap();
        }
        let mut wire = [0; 64];
        for arq in [u16::MAX, 0, 1] {
            let length = peer.recv(&mut wire).unwrap();
            assert_eq!(decode(&wire[..length]).unwrap().arq, Some(arq));
        }
        let original = session.pending[0].wire.clone();
        assert_eq!(session.unacknowledged_seconds(), 0);
        session.pending[0].first_sent = Instant::now().checked_sub(Duration::from_secs(3)).unwrap();
        session.pending[0].sent = Instant::now().checked_sub(Duration::from_secs(3)).unwrap();
        assert!(session.receive().unwrap().is_none());
        let length = peer.recv(&mut wire).unwrap();
        // The same message, under the packet number after the three sent.
        assert!(decode(&wire[..length]).is_ok());
        assert_eq!(wire[..2], original[..2]);
        assert_eq!(wire[2..4], 3_u16.to_be_bytes());
        assert_eq!(wire[4..length - 4], original[4..original.len() - 4]);
        assert_eq!(session.pending[0].attempts, 2);
        // Another send does not make the packet any younger.
        assert_eq!(session.unacknowledged_seconds(), 3);
        assert_eq!(session.next_arq, 2);
        // Zero is a valid cumulative ACK after wraparound, even though this
        // server's startup cannot emit it before a nonzero client request.
        session.acknowledge(0);
        assert_eq!(session.pending.len(), 1);
        assert_eq!(session.pending[0].arq, 1);
        assert_eq!(session.unacknowledged_seconds(), 0);
        session.acknowledge(u16::MAX); // stale ACK cannot retire sequence one
        assert_eq!(session.pending.len(), 1);
        session.acknowledge(1);
        assert!(session.pending.is_empty());
    }

    #[test]
    fn duplicate_start_does_not_rewind_delivery_or_lose_buffered_successors() {
        let (mut sender, _peer) = session();
        let start = sender.frame(
            A_SEQUENCE_START | A_ARQ,
            Some(10),
            None,
            Some(0xc341),
            &[1],
            false,
        );
        let future = sender.frame(A_ARQ, Some(12), None, Some(0x4740), &[3], false);
        let missing = sender.frame(A_ARQ, Some(11), None, Some(0xd841), &[2], false);
        let (mut receiver, _peer) = session();
        for wire in [&start, &future, &start, &missing] {
            receiver.process(decode(wire).unwrap()).unwrap();
        }
        assert_eq!(
            receiver
                .applications
                .drain(..)
                .map(|packet| packet.opcode)
                .collect::<Vec<_>>(),
            [0xc341, 0xd841, 0x4740]
        );
        assert_eq!(receiver.last_received_arq, Some(12));
        assert!(receiver.ack_pending);
        // A distinct sequence start may establish a new reliable origin.
        let restart = sender.frame(
            A_SEQUENCE_START | A_ARQ,
            Some(100),
            None,
            Some(0x0710),
            &[4],
            false,
        );
        receiver.process(decode(&restart).unwrap()).unwrap();
        assert_eq!(receiver.last_received_arq, Some(100));
        assert_eq!(receiver.applications.pop_front().unwrap().opcode, 0x0710);
        assert!(receiver.reorder.is_empty());
    }

    /// Datagrams of a server, numbered from 10: a start, two messages with
    /// their number for a body, and the closing packet behind them.
    fn closing_server() -> [Vec<u8>; 4] {
        let (mut server, _peer) = session();
        [
            (A_SEQUENCE_START | A_ARQ, 10, Some(0xc341)),
            (A_ARQ, 11, Some(0x4740)),
            (A_ARQ, 12, Some(0x0480)),
            (CLOSING, 13, None),
        ]
        .map(|(flags, arq, opcode)| {
            let body: &[u8] = if opcode.is_some() { &[arq] } else { &[] };
            server.frame(flags, Some(arq.into()), None, opcode, body, false)
        })
    }

    fn hear(session: &mut OldSession, wire: &[u8]) {
        session.process(decode(wire).unwrap()).unwrap();
    }

    fn assert_ended(session: &mut OldSession) {
        let error = session.receive().unwrap_err();
        assert_eq!(error.to_string(), "server closed session");
        assert!(error.is::<ServerClosed>());
        assert!(!session
            .receive_until(Instant::now())
            .unwrap_err()
            .is::<ServerClosed>());
    }

    #[test]
    fn a_local_close_does_not_claim_the_server_ended_the_session() {
        let (mut stream, _peer) = session();
        stream.close().unwrap();
        assert!(!stream.receive().unwrap_err().is::<ServerClosed>());
        assert!(!stream.send(0x1234, &[]).unwrap_err().is::<ServerClosed>());
    }

    /// A Mac world server sends the zone's address and closes right behind
    /// it. Where the address is lost, or slower, it still counts.
    #[test]
    fn a_closing_packet_waits_for_what_was_sent_before_it() {
        let [start, list, address, closing] = closing_server();
        let (mut session, _peer) = session();
        for wire in [&start, &list, &closing, &closing] {
            hear(&mut session, wire);
        }
        for opcode in [0xc341, 0x4740] {
            assert_eq!(session.receive().unwrap().unwrap().opcode, opcode);
        }
        assert!(session.receive().unwrap().is_none());
        hear(&mut session, &address);
        let application = session.receive().unwrap().unwrap();
        assert_eq!((application.opcode, application.body), (0x0480, vec![12]));
        assert_ended(&mut session);
    }

    /// The owner takes held messages one at a time and may answer each, as
    /// it does where they arrive one by one.
    #[test]
    fn what_a_closed_server_sent_before_can_still_be_answered() {
        let [start, list, address, closing] = closing_server();
        let (mut session, _peer) = session();
        for wire in [&start, &closing, &address, &list] {
            hear(&mut session, wire);
        }
        for opcode in [0xc341, 0x4740, 0x0480] {
            assert_eq!(session.receive().unwrap().unwrap().opcode, opcode);
            session.send(0x5900, &[]).unwrap();
        }
        assert_ended(&mut session);
        assert_eq!(
            session.send(0x5900, &[]).unwrap_err().to_string(),
            "session is closed"
        );
    }

    /// A server that refuses the session closes it with its first packet:
    /// TAKP marks that as the start, and Quarm counts from zero.
    #[test]
    fn a_closing_packet_with_nothing_before_it_ends_the_session_at_once() {
        for (flags, arq) in [
            (CLOSING | A_SEQUENCE_START, Some(700)),
            (CLOSING, Some(0)),
            (CLOSING & !A_ARQ, None),
        ] {
            let (mut server, _peer) = session();
            // A datagram without a number carries an acknowledgement.
            (server.last_received_arq, server.ack_pending) = (Some(2), true);
            let closing = server.frame(flags, arq, None, None, &[], false);
            let (mut session, _peer) = session();
            hear(&mut session, &closing);
            assert_ended(&mut session);
        }
    }

    #[test]
    fn a_closing_packet_with_an_old_number_ends_the_session_at_once() {
        let [start, ..] = closing_server();
        let (mut server, _peer) = session();
        let closing = server.frame(CLOSING, Some(10), None, None, &[], false);
        let (mut session, _peer) = session();
        hear(&mut session, &start);
        hear(&mut session, &closing);
        assert!(session.receive().unwrap().is_some());
        assert_ended(&mut session);
    }

    #[test]
    fn a_closed_server_is_waited_for_until_it_is_silent() {
        let clock = HeldClock::hold();
        let [start, _list, address, closing] = closing_server();
        let (mut session, server) = session();
        let near = session.socket.local_addr().unwrap();
        for wire in [&start, &address, &closing] {
            server.send_to(wire, near).unwrap();
        }
        assert_eq!(session.receive().unwrap().unwrap().opcode, 0xc341);
        for _ in 0..2 {
            assert!(session.receive().unwrap().is_none());
        }
        // Each repeat shows that the server is still there.
        for _ in 0..3 {
            clock.advance(CLOSING_SILENCE * 999 / 1000);
            assert!(session.receive().unwrap().is_none());
            server.send_to(&closing, near).unwrap();
            assert!(session.receive().unwrap().is_none());
        }
        // A repeat that waits to be read counts, however late the read is.
        clock.advance(CLOSING_SILENCE * 2);
        server.send_to(&closing, near).unwrap();
        for _ in 0..2 {
            assert!(session.receive().unwrap().is_none());
        }
        clock.advance(CLOSING_SILENCE);
        assert!(session.receive().unwrap().is_none());
        assert_ended(&mut session);
    }

    /// Only a server that has closed is given up that soon.
    #[test]
    fn a_missing_packet_alone_does_not_shorten_the_wait() {
        let clock = HeldClock::hold();
        let [start, _list, address, _closing] = closing_server();
        let (mut session, _peer) = session();
        for wire in [&start, &address] {
            hear(&mut session, wire);
        }
        assert!(session.receive().unwrap().is_some());
        clock.advance(CLOSING_SILENCE * 2);
        for _ in 0..2 {
            assert!(session.receive().unwrap().is_none());
        }
    }

    #[test]
    fn unacknowledged_requests_still_exhaust_the_existing_retry_budget() {
        let (mut session, _peer) = session();
        session.send(0x5818, &[]).unwrap();
        for _ in 1..10 {
            session.pending[0].sent = Instant::now().checked_sub(Duration::from_secs(3)).unwrap();
            assert!(session.receive().unwrap().is_none());
        }
        session.pending[0].sent = Instant::now().checked_sub(Duration::from_secs(3)).unwrap();
        assert_eq!(
            session.receive().unwrap_err().to_string(),
            "server did not acknowledge a packet"
        );
    }

    /// Whether TAKP's server reads a datagram at all: it drops a packet
    /// number it has seen, and one more than 64 behind the newest (rdplib
    /// `rx_validate_seqnum_arrival`).
    fn takp_reads(seen: &mut Vec<u16>, wire: &[u8]) -> bool {
        let number = u16::from_be_bytes([wire[2], wire[3]]);
        let too_old = |newer: &u16| (65..32768).contains(&newer.wrapping_sub(number));
        let reads = !seen.contains(&number) && !seen.iter().any(too_old);
        if reads {
            seen.push(number);
        }
        reads
    }

    #[test]
    fn takps_server_reads_every_repeat() {
        let clock = HeldClock::hold();
        let (mut session, peer) = session();
        // The packet numbers wrap around on the way.
        session.next_sequence = u16::MAX - 100;
        let (mut seen, mut wire) = (Vec::new(), [0; 64]);
        for index in 0..70 {
            session.send(0x5818, &[]).unwrap();
            let length = peer.recv(&mut wire).unwrap();
            // The first is lost on its way. The others arrive, and what is
            // lost are the server's acknowledgements.
            assert!(index == 0 || takp_reads(&mut seen, &wire[..length]));
        }
        for repeat in 1..=2 {
            clock.advance(Duration::from_secs(3));
            assert!(session.receive().unwrap().is_none());
            for index in 0..70 {
                let length = peer.recv(&mut wire).unwrap();
                assert_eq!(decode(&wire[..length]).unwrap().arq, Some(2 + index));
                assert!(
                    takp_reads(&mut seen, &wire[..length]),
                    "repeat {repeat} of message {index} is dropped unread"
                );
            }
        }
    }

    /// The server misses packet 10. Once it has acknowledged 11 to 18, the
    /// next ones, 19 to 29, are more than eight past the gap.
    #[test]
    fn an_acknowledgement_after_a_gap_counts_from_its_own_number() {
        let (mut session, _peer) = session();
        for _ in 2..=31 {
            session.send(0x5818, &[]).unwrap();
        }
        let acknowledged = [
            (B_ARSP, 9, [0b0111_1111, 0b1000_0000]),
            (B_ARSP_AFTER_GAP, 19, [0b1111_1111, 0b1100_0000]),
        ];
        for (flag, number, bits) in acknowledged {
            let mut wire = vec![0, flag | (2 << 4), 0, 0, 0, number];
            wire.extend(bits);
            wire.extend(crc32fast::hash(&wire).to_be_bytes());
            session.process(decode(&wire).unwrap()).unwrap();
        }
        let left: Vec<_> = session.pending.iter().map(|pending| pending.arq).collect();
        assert_eq!(left, [10, 30, 31]);
    }

    #[test]
    fn selective_ack_retires_set_bits_and_retries_clear_bits() {
        let (mut session, _peer) = session();
        for opcode in [0x5900, 0x0100, 0x8800] {
            session.send(opcode, &[]).unwrap();
        }
        let third_sent = session.pending[2].sent;
        session
            .process(Decoded {
                header_a: 0,
                arsp: Some(2),
                arsp_after_gap: None,
                selective_ack: vec![0x80],
                arq: None,
                fragment: None,
                opcode: None,
                body: Vec::new(),
            })
            .unwrap();
        assert_eq!(session.pending.len(), 1);
        assert_eq!(session.pending[0].arq, 4);
        assert!(session.pending[0].sent < third_sent);
    }

    #[test]
    fn server_style_stream_can_start_at_arq_zero_without_sequence_start() {
        let (mut sender, peer) = session();
        sender.sent_start = true;
        sender.next_arq = 0;
        sender.send(0xdd41, b"Welcome\0").unwrap();
        let mut wire = [0; 64];
        let length = peer.recv(&mut wire).unwrap();
        assert_eq!(wire[0] & A_SEQUENCE_START, 0);

        let (mut receiver, _unused) = session();
        receiver.process(decode(&wire[..length]).unwrap()).unwrap();
        let application = receiver.applications.pop_front().unwrap();
        assert_eq!(application.opcode, 0xdd41);
        assert_eq!(application.body, b"Welcome\0");
    }

    #[test]
    fn a_session_that_only_receives_reads_its_socket_itself() {
        let (mut session, _peer) = session();
        assert!(session.receive().unwrap().is_none());
        assert!(session.inbox.is_none());
    }

    #[test]
    fn a_datagram_that_is_no_packet_does_not_end_the_session() {
        for threaded in [false, true] {
            let (mut session, peer) = session();
            assert!(!threaded || session.waker().is_some());
            session.send(0x5900, &[]).unwrap();
            let mut wire = [0; 64];
            let (length, client) = peer.recv_from(&mut wire).unwrap();
            let packet = &wire[..length];
            let mut damaged = packet.to_vec();
            damaged[8] ^= 1;
            for datagram in [&b"short"[..], &damaged] {
                peer.send_to(datagram, client).unwrap();
                assert!(session.receive().unwrap().is_none());
            }
            peer.send_to(packet, client).unwrap();
            assert_eq!(session.receive().unwrap().unwrap().opcode, 0x5900);
        }
    }

    #[test]
    fn a_wake_ends_the_wait_long_before_the_deadline() {
        let (mut session, _peer) = session();
        let waker = session.waker().unwrap();
        let began = Instant::now();
        let waking = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            waker.wake();
        });
        let far = Instant::now() + Duration::from_secs(30);
        assert!(session.receive_until(far).unwrap().is_none());
        assert!(began.elapsed() < Duration::from_secs(10));
        waking.join().unwrap();
    }

    #[test]
    fn the_wait_ends_at_its_deadline_when_nothing_arrives() {
        let (mut session, _peer) = session();
        let deadline = Instant::now() + Duration::from_millis(30);
        assert!(session.receive_until(deadline).unwrap().is_none());
        assert!(Instant::now() >= deadline);
    }

    #[test]
    fn legacy_exposes_its_existing_owner_clock_without_rounding() {
        let (mut connection, _peer) = session();
        let exact = Instant::now()
            .checked_sub(Duration::from_millis(1234))
            .unwrap();
        connection.last_receive = exact;
        assert_eq!(crate::Transport::last_received_at(&connection), Some(exact));
    }
}
