//! One end of a simulated connection, played by a legacy session.

use super::OldSession;
use crate::bad_link::tests::End;
use std::{net::UdpSocket, time::Duration};

impl End for OldSession {
    const NAME: &'static str = "legacy";
    const RETRY: Duration = Duration::from_secs(3);

    fn open(socket: UdpSocket) -> Self {
        Self::on(socket)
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
        self.reorder.len() + self.fragments.len()
    }
}
