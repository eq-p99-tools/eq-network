//! Reliable UDP sessions and wire helpers used by EverQuest-compatible servers.

#[cfg(any(test, feature = "test-link"))]
pub mod bad_link;
mod clock;
/// Encoding and decoding for SOE combined transport packets.
pub mod combined;
/// SOE keyed CRC helpers.
pub mod crc;
/// Transport codec errors.
pub mod error;
/// SOE application-fragment assembly and encoding.
pub mod fragment;
mod inbox;
/// Reliable UDP used by the `EQMac` client generation.
pub mod legacy;
/// Reliable UDP used by later SOE client generations.
pub mod modern;
mod socket;
/// Primitive SOE session and transport packet codecs.
pub mod soe;

pub use combined::{build_combined, CombinedPacket, SubPacket};
pub use inbox::Waker;

/// What a game session needs from its connection to a server, whichever
/// client generation's transport carries it.
pub trait Transport {
    /// Sends one application packet the server must receive.
    ///
    /// # Errors
    /// Returns an error when the session is closed, the packet is too large
    /// or the socket fails.
    fn send(&mut self, opcode: u16, body: &[u8]) -> anyhow::Result<()>;

    /// Sends a packet the next one replaces, such as a position, without
    /// asking for an acknowledgement. A generation without unreliable
    /// delivery sends it reliably.
    ///
    /// # Errors
    /// Returns an error when the packet cannot be sent.
    fn send_unreliable(&mut self, opcode: u16, body: &[u8]) -> anyhow::Result<()> {
        self.send(opcode, body)
    }

    /// The next application packet from the server, if one is ready.
    ///
    /// # Errors
    /// Returns an error when the connection fails or a datagram is malformed.
    fn receive(&mut self) -> anyhow::Result<Option<Application>>;

    /// Like [`Self::receive`], but waits for a packet until `deadline`, and
    /// the session's [`Self::waker`] ends the wait early. A transport that
    /// cannot wait this way receives as it always does.
    ///
    /// # Errors
    /// Returns an error when the connection fails or a datagram is malformed.
    fn receive_until(
        &mut self,
        deadline: std::time::Instant,
    ) -> anyhow::Result<Option<Application>> {
        let _ = deadline;
        self.receive()
    }

    /// A handle that ends a wait in [`Self::receive_until`] early, from any
    /// thread. `None` where the transport cannot be woken.
    fn waker(&mut self) -> Option<Waker> {
        None
    }

    /// Closes the session, telling the server.
    ///
    /// # Errors
    /// Returns an error when the closing packet cannot be sent.
    fn close(&mut self) -> anyhow::Result<()>;

    /// Whole seconds since the server last sent anything.
    fn last_received_seconds(&self) -> u64;

    /// Whole seconds since the oldest reliable packet that the server has not
    /// acknowledged was first sent: 0 when it has acknowledged them all, or
    /// where this transport does not say.
    fn unacknowledged_seconds(&self) -> u64 {
        0
    }

    /// Exact monotonic time of the owner's last accepted receive processing.
    /// None when this transport does not expose that clock; never a rounded estimate.
    fn last_received_at(&self) -> Option<std::time::Instant> {
        None
    }

    /// A latched modern peer termination, before its completed application
    /// prefix has necessarily drained. Owners must stop outbound work and keep
    /// receiving that prefix; termination is not an application acknowledgement.
    fn termination(&self) -> Option<modern::SessionTermination> {
        None
    }

    /// The connection's round trip times, as `/netstats` shows them.
    /// `None` where the transport does not measure them.
    fn ping_times(&self) -> Option<modern::PingTimes> {
        None
    }
}

impl Transport for modern::Session {
    fn last_received_at(&self) -> Option<std::time::Instant> {
        Self::last_received_at(self)
    }

    fn termination(&self) -> Option<modern::SessionTermination> {
        Self::termination(self)
    }
    fn send(&mut self, opcode: u16, body: &[u8]) -> anyhow::Result<()> {
        Self::send(self, opcode, body)
    }

    fn send_unreliable(&mut self, opcode: u16, body: &[u8]) -> anyhow::Result<()> {
        Self::send_unreliable(self, opcode, body)
    }

    fn receive(&mut self) -> anyhow::Result<Option<Application>> {
        Self::receive(self)
    }

    fn receive_until(
        &mut self,
        deadline: std::time::Instant,
    ) -> anyhow::Result<Option<Application>> {
        Self::receive_until(self, deadline)
    }

    fn waker(&mut self) -> Option<Waker> {
        Self::waker(self)
    }

    fn close(&mut self) -> anyhow::Result<()> {
        Self::close(self)
    }

    fn last_received_seconds(&self) -> u64 {
        Self::last_received_seconds(self)
    }

    fn unacknowledged_seconds(&self) -> u64 {
        Self::unacknowledged_seconds(self)
    }

    fn ping_times(&self) -> Option<modern::PingTimes> {
        Some(Self::ping_times(self))
    }
}

impl<T: Transport + ?Sized> Transport for Box<T> {
    fn last_received_at(&self) -> Option<std::time::Instant> {
        (**self).last_received_at()
    }

    fn termination(&self) -> Option<modern::SessionTermination> {
        (**self).termination()
    }
    fn send(&mut self, opcode: u16, body: &[u8]) -> anyhow::Result<()> {
        (**self).send(opcode, body)
    }

    fn send_unreliable(&mut self, opcode: u16, body: &[u8]) -> anyhow::Result<()> {
        (**self).send_unreliable(opcode, body)
    }

    fn receive(&mut self) -> anyhow::Result<Option<Application>> {
        (**self).receive()
    }

    // Every method the trait gives a default is passed on too: the zone
    // loop holds its connection in a box, and a default taken here would
    // hide what the session inside can do.
    fn receive_until(
        &mut self,
        deadline: std::time::Instant,
    ) -> anyhow::Result<Option<Application>> {
        (**self).receive_until(deadline)
    }

    fn waker(&mut self) -> Option<Waker> {
        (**self).waker()
    }

    fn close(&mut self) -> anyhow::Result<()> {
        (**self).close()
    }

    fn last_received_seconds(&self) -> u64 {
        (**self).last_received_seconds()
    }

    fn unacknowledged_seconds(&self) -> u64 {
        (**self).unacknowledged_seconds()
    }

    fn ping_times(&self) -> Option<modern::PingTimes> {
        (**self).ping_times()
    }
}

/// `EQMac` has no unreliable channel, so positions travel reliably.
impl Transport for legacy::OldSession {
    fn last_received_at(&self) -> Option<std::time::Instant> {
        Self::last_received_at(self)
    }

    fn send(&mut self, opcode: u16, body: &[u8]) -> anyhow::Result<()> {
        Self::send(self, opcode, body)
    }

    fn receive(&mut self) -> anyhow::Result<Option<Application>> {
        Self::receive(self)
    }

    fn receive_until(
        &mut self,
        deadline: std::time::Instant,
    ) -> anyhow::Result<Option<Application>> {
        Self::receive_until(self, deadline)
    }

    fn waker(&mut self) -> Option<Waker> {
        Self::waker(self)
    }

    fn close(&mut self) -> anyhow::Result<()> {
        Self::close(self)
    }

    fn last_received_seconds(&self) -> u64 {
        Self::last_received_seconds(self)
    }

    fn unacknowledged_seconds(&self) -> u64 {
        Self::unacknowledged_seconds(self)
    }
}
pub use fragment::FragmentAssembler;
pub use modern::{Application, PingTimes};
pub use soe::{
    build_ack, build_disconnect, build_keepalive, build_session_request, build_session_response,
    get_sequence, set_sequence, transport_opcode, wrap_app_packet, SessionResponse, TransportOp,
};

#[cfg(test)]
mod tests {
    use super::*;

    /// A transport that remembers what it was asked to send.
    #[derive(Default)]
    struct Recorder(Vec<u16>);

    impl Transport for Recorder {
        fn send(&mut self, opcode: u16, _body: &[u8]) -> anyhow::Result<()> {
            self.0.push(opcode);
            Ok(())
        }

        fn receive(&mut self) -> anyhow::Result<Option<Application>> {
            Ok(None)
        }

        fn close(&mut self) -> anyhow::Result<()> {
            Ok(())
        }

        fn last_received_seconds(&self) -> u64 {
            0
        }
    }

    /// A transport that tells which of the trait's waits it was asked for.
    #[derive(Default)]
    struct Waits {
        until: Vec<std::time::Instant>,
        plain: usize,
        asked_for_a_waker: usize,
    }

    impl Transport for Waits {
        fn send(&mut self, _opcode: u16, _body: &[u8]) -> anyhow::Result<()> {
            Ok(())
        }

        fn receive(&mut self) -> anyhow::Result<Option<Application>> {
            self.plain += 1;
            Ok(None)
        }

        fn receive_until(
            &mut self,
            deadline: std::time::Instant,
        ) -> anyhow::Result<Option<Application>> {
            self.until.push(deadline);
            Ok(None)
        }

        fn waker(&mut self) -> Option<Waker> {
            self.asked_for_a_waker += 1;
            None
        }

        fn close(&mut self) -> anyhow::Result<()> {
            Ok(())
        }

        fn last_received_seconds(&self) -> u64 {
            0
        }
    }

    /// What the zone loop does with the connection it holds.
    fn wait(session: &mut impl Transport, deadline: std::time::Instant) {
        assert!(session.waker().is_none());
        assert!(session.receive_until(deadline).unwrap().is_none());
    }

    #[test]
    fn a_box_passes_the_wait_to_a_deadline_and_the_waker_to_what_it_holds() {
        let deadline = std::time::Instant::now();
        let mut boxed = Box::new(Waits::default());
        wait(&mut boxed, deadline);
        assert_eq!(boxed.until, [deadline]);
        assert_eq!((boxed.plain, boxed.asked_for_a_waker), (0, 1));
    }

    #[test]
    fn a_generation_without_unreliable_delivery_sends_reliably_and_boxes_pass_through() {
        let mut boxed: Box<dyn Transport> = Box::new(Recorder::default());
        boxed.send_unreliable(0x14cb, &[]).unwrap();
        boxed.send(0x7752, &[]).unwrap();
        assert!(boxed.receive().unwrap().is_none());
        let mut recorder = Recorder::default();
        recorder.send_unreliable(0x14cb, &[]).unwrap();
        assert_eq!(recorder.0, [0x14cb]);
    }

    struct ExactClock(std::time::Instant);
    impl Transport for ExactClock {
        fn send(&mut self, _: u16, _: &[u8]) -> anyhow::Result<()> {
            Ok(())
        }
        fn receive(&mut self) -> anyhow::Result<Option<Application>> {
            Ok(None)
        }
        fn close(&mut self) -> anyhow::Result<()> {
            Ok(())
        }
        fn last_received_seconds(&self) -> u64 {
            42
        }
        fn unacknowledged_seconds(&self) -> u64 {
            6
        }
        fn last_received_at(&self) -> Option<std::time::Instant> {
            Some(self.0)
        }
    }
    #[test]
    fn boxed_transport_forwards_exact_receive_clock_and_unknown_stays_unknown() {
        let exact = std::time::Instant::now();
        let boxed: Box<dyn Transport> = Box::new(ExactClock(exact));
        assert_eq!(boxed.last_received_at(), Some(exact));
        assert_eq!(boxed.unacknowledged_seconds(), 6);
        assert_eq!(Recorder::default().last_received_at(), None);
    }
}
