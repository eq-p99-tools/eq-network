//! Reliable packets that arrived before an earlier one, held for it.

use super::{MAX_APPLICATION, WINDOW};
use std::collections::HashMap;

/// The packets held, by sequence, within a budget of bytes.
///
/// A packet that does not fit is not held and not acknowledged, so the
/// server sends it again. The one the others wait for is never held, so it
/// always gets through and frees them.
pub(super) struct Reorder {
    packets: HashMap<u16, (u16, Vec<u8>)>,
    /// The bytes of every body held.
    bytes: usize,
    budget: usize,
    /// Whether a packet did not fit yet: only the first is worth a warning.
    refused: bool,
}

impl Reorder {
    /// Room for a whole window of the largest packets a server that keeps to
    /// `max_datagram` can send: 1 MiB at the 512 bytes the client asks for.
    /// Captured play never held more than 19 KB.
    /// However much a server negotiates, never more than one application.
    pub(super) fn for_datagrams_of(max_datagram: usize) -> Self {
        Self {
            packets: HashMap::new(),
            bytes: 0,
            budget: (usize::from(WINDOW) * max_datagram).min(MAX_APPLICATION),
            refused: false,
        }
    }

    /// Holds a packet, and says whether it is held: again is as good as the
    /// first time, and keeps the first copy.
    pub(super) fn hold(&mut self, sequence: u16, opcode: u16, body: &[u8]) -> bool {
        if self.packets.contains_key(&sequence) {
            return true;
        }
        if body.len() > self.budget - self.bytes {
            let level = if self.refused {
                log::Level::Debug
            } else {
                log::Level::Warn
            };
            self.refused = true;
            log::log!(
                level,
                "No room to hold packet {sequence} behind a missing one: {} bytes are held",
                self.bytes
            );
            return false;
        }
        self.bytes += body.len();
        self.packets.insert(sequence, (opcode, body.to_vec()));
        true
    }

    /// Gives up the packet with this sequence, if it is held.
    pub(super) fn take(&mut self, sequence: u16) -> Option<(u16, Vec<u8>)> {
        let packet = self.packets.remove(&sequence)?;
        self.bytes -= packet.1.len();
        Some(packet)
    }

    #[cfg(any(test, feature = "replay"))]
    pub(super) fn len(&self) -> usize {
        self.packets.len()
    }

    pub(super) fn clear(&mut self) {
        self.packets.clear();
        self.bytes = 0;
    }
}

#[cfg(test)]
impl Reorder {
    pub(super) fn is_empty(&self) -> bool {
        self.packets.is_empty()
    }

    pub(super) const fn bytes(&self) -> usize {
        self.bytes
    }
}
