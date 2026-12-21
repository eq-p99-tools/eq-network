//! One end of a simulated connection, played by a modern session.

use super::Session;
use crate::bad_link::tests::End;
use std::{net::UdpSocket, time::Duration};

impl End for Session {
    const NAME: &'static str = "modern";
    const RETRY: Duration = super::RELIABLE_RETRY_INTERVAL;

    fn open(socket: UdpSocket) -> Self {
        let mut response = vec![0, 2, 0, 0, 0, 7, 0x11, 0x22, 0x33, 0x44, 2, 1, 0];
        response.extend_from_slice(&512u32.to_be_bytes());
        Self::negotiated(socket, 7, &response, 0).unwrap()
    }

    fn socket(&self) -> &UdpSocket {
        &self.socket
    }

    fn staged(&self) -> bool {
        !self.applications.is_empty()
    }

    fn unacknowledged(&self) -> usize {
        self.pending.len()
    }

    fn unfinished(&self) -> usize {
        self.reorder.len() + usize::from(self.fragment.is_some())
    }
}

impl Session {
    /// Asks for the session statistics this much later than it would.
    pub(crate) fn ask_later(&mut self, by: Duration) {
        self.next_stats += by;
    }

    /// [`Session::with_titanium_zone_timeouts`], in place.
    pub(crate) const fn wait_as_a_titanium_zone(&mut self) {
        self.timeouts = super::Timeouts::TitaniumZone;
    }
}
