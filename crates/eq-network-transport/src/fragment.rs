use crate::{
    error::{ProtocolError, Result},
    soe::TransportOp,
};

/// Bytes consumed by transport opcode, sequence, and total application length.
pub const FIRST_FRAG_OVERHEAD: usize = 8;
/// Bytes consumed by transport opcode and sequence on continuation fragments.
pub const SUBSEQUENT_FRAG_OVERHEAD: usize = 4;

/// Reassembles one SOE application by wrapping sequence number.
///
/// With [`Default`], deliver the header first. Continuations have the same
/// opcode and can start with any four bytes, including a plausible length.
/// Use [`Self::starting_at`] when the header itself can arrive late.
#[derive(Debug, Default)]
pub struct FragmentAssembler {
    fragments: std::collections::BTreeMap<u16, Vec<u8>>,
    total_len: Option<u32>,
    first_seq: Option<u16>,
}

impl FragmentAssembler {
    /// Expect the header of this application at the transport's next reliable
    /// sequence. Earlier arrivals within the forward half of the sequence
    /// space wait for that header. Completion and reset forget this anchor.
    #[must_use]
    pub fn starting_at(first_seq: u16) -> Self {
        Self {
            first_seq: Some(first_seq),
            ..Self::default()
        }
    }

    #[must_use]
    /// Whether an application is expected or partially assembled.
    pub fn is_active(&self) -> bool {
        self.first_seq.is_some()
    }

    /// Discard every buffered fragment and sequence marker.
    pub fn reset(&mut self) {
        self.fragments.clear();
        self.total_len = None;
        self.first_seq = None;
    }

    /// Add one raw fragment and return the application after all contiguous
    /// bytes have arrived.
    pub fn add(&mut self, seq: u16, raw_frag: &[u8]) -> Option<Vec<u8>> {
        if raw_frag.len() < 4 {
            return None;
        }
        let frag_data = &raw_frag[4..];

        let first = self.first_seq.unwrap_or(seq);
        let payload = if seq == first {
            let (length, payload) = frag_data.split_first_chunk::<4>()?;
            let length = u32::from_be_bytes(*length);
            if self.total_len.is_some_and(|known| known != length) {
                return None;
            }
            self.first_seq = Some(first);
            self.total_len = Some(length);
            payload
        } else if seq.wrapping_sub(first) <= u16::MAX / 2 {
            frag_data
        } else {
            // An old retransmission cannot replace the current header.
            return None;
        };
        // A retransmission replaces a short copy without counting it twice.
        self.fragments.insert(seq, payload.to_vec());

        let total_len = self.total_len? as usize;
        if self.contiguous_len() >= total_len {
            return Some(self.reassemble(total_len));
        }
        None
    }

    fn contiguous_len(&self) -> usize {
        let Some(mut seq) = self.first_seq else {
            return 0;
        };
        let mut len = 0;
        for _ in 0..self.fragments.len() {
            let Some(payload) = self.fragments.get(&seq) else {
                break;
            };
            len += payload.len();
            seq = seq.wrapping_add(1);
        }
        len
    }

    fn reassemble(&mut self, total_len: usize) -> Vec<u8> {
        let mut joined = Vec::with_capacity(total_len);
        let mut seq = self.first_seq.expect("active assembler has first sequence");
        while joined.len() < total_len {
            let payload = self
                .fragments
                .get(&seq)
                .expect("completion requires contiguous fragments");
            joined.extend_from_slice(payload);
            seq = seq.wrapping_add(1);
        }
        self.reset();
        joined.truncate(total_len);
        joined
    }
}

#[must_use]
/// Read the transport opcode, total length, and application opcode from a first
/// fragment header.
pub fn parse_first_fragment_header(data: &[u8]) -> Option<(u16, u32, u16)> {
    if data.len() < 10 {
        return None;
    }
    let op = u16::from_be_bytes([data[0], data[1]]);
    let total_len = u32::from_be_bytes(data[4..8].try_into().ok()?);
    let app_op = u16::from_le_bytes([data[8], data[9]]);
    Some((op, total_len, app_op))
}

/// Split an application payload across reliable transport fragments.
///
/// # Errors
///
/// Returns an error when the payload length exceeds the wire field or when
/// `max_packet` cannot hold a fragment header and data byte.
pub fn build_fragments(
    app_payload: &[u8],
    start_seq: u16,
    max_packet: usize,
) -> Result<Vec<Vec<u8>>> {
    let total_len = app_payload.len();
    let wire_len = u32::try_from(total_len)
        .map_err(|_| ProtocolError::ApplicationTooLong { len: total_len })?;
    let first_capacity = max_packet.saturating_sub(FIRST_FRAG_OVERHEAD);
    let subsequent_capacity = max_packet.saturating_sub(SUBSEQUENT_FRAG_OVERHEAD);
    if first_capacity == 0 || subsequent_capacity == 0 {
        return Err(ProtocolError::PacketSizeTooSmall { size: max_packet });
    }
    let mut frags = Vec::new();

    let chunk = &app_payload[..app_payload.len().min(first_capacity)];
    let mut hdr = Vec::with_capacity(FIRST_FRAG_OVERHEAD + chunk.len());
    hdr.extend_from_slice(&(TransportOp::Fragment as u16).to_be_bytes());
    hdr.extend_from_slice(&start_seq.to_be_bytes());
    hdr.extend_from_slice(&wire_len.to_be_bytes());
    hdr.extend_from_slice(chunk);
    frags.push(hdr);

    let mut pos = first_capacity;
    let mut seq = start_seq.wrapping_add(1);
    while pos < total_len {
        let end = (pos + subsequent_capacity).min(total_len);
        let chunk = &app_payload[pos..end];
        let mut hdr = Vec::with_capacity(SUBSEQUENT_FRAG_OVERHEAD + chunk.len());
        hdr.extend_from_slice(&(TransportOp::Fragment as u16).to_be_bytes());
        hdr.extend_from_slice(&seq.to_be_bytes());
        hdr.extend_from_slice(chunk);
        frags.push(hdr);
        pos = end;
        seq = seq.wrapping_add(1);
    }
    Ok(frags)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload() -> Vec<u8> {
        (0..40).collect()
    }

    #[test]
    fn all_arrival_orders_preserve_the_payload_even_across_wrap() {
        for first in [10_u16, u16::MAX - 1] {
            let bytes = payload();
            let parts = build_fragments(&bytes, first, 16).unwrap();
            assert_eq!(parts.len(), 4);
            let mut orders = 0;
            for a in 0..4 {
                for b in 0..4 {
                    for c in 0..4 {
                        if a == b || a == c || b == c {
                            continue;
                        }
                        let order = [a, b, c, 6 - a - b - c];
                        let mut assembler = FragmentAssembler::starting_at(first);
                        for (index, part) in order.into_iter().enumerate() {
                            let seq = first.wrapping_add(u16::try_from(part).unwrap());
                            let result = assembler.add(seq, &parts[part]);
                            assert_eq!(
                                result.as_ref(),
                                (index == 3).then_some(&bytes),
                                "{order:?}"
                            );
                        }
                        assert!(!assembler.is_active());
                        orders += 1;
                    }
                }
            }
            assert_eq!(orders, 24);
        }
    }

    #[test]
    fn a_continuation_can_look_like_a_complete_first_fragment() {
        let mut bytes = payload();
        bytes[8..12].copy_from_slice(&2_u32.to_be_bytes());
        let parts = build_fragments(&bytes, 0, 16).unwrap();
        let mut assembler = FragmentAssembler::starting_at(0);
        assert_eq!(assembler.add(1, &parts[1]), None);
        assert_eq!(assembler.add(1, &parts[1]), None);
        assert_eq!(assembler.add(0, &parts[0][..7]), None);
        assert_eq!(assembler.add(0, &parts[0]), None);
        assert_eq!(assembler.add(u16::MAX, &parts[0]), None);
        assert_eq!(assembler.add(3, &parts[3]), None);
        assert_eq!(assembler.add(2, &parts[2]), Some(bytes));
    }

    #[test]
    fn retransmissions_can_complete_short_copies() {
        let parts = build_fragments(&payload(), 10, 16).unwrap();
        let mut assembler = FragmentAssembler::default();
        assert_eq!(assembler.add(10, &parts[0][..8]), None);
        assert_eq!(assembler.add(10, &parts[0]), None);
        assert_eq!(assembler.add(11, &parts[1][..6]), None);
        assert_eq!(assembler.add(11, &parts[1]), None);
        assert_eq!(assembler.add(12, &parts[2]), None);
        assert_eq!(assembler.add(13, &parts[3]), Some(payload()));
    }

    #[test]
    fn reset_discards_early_continuations_and_the_expected_sequence() {
        let parts = build_fragments(&[42; 9], 10, 16).unwrap();
        let mut assembler = FragmentAssembler::starting_at(10);
        assert_eq!(assembler.add(11, &parts[1]), None);
        assert!(assembler.is_active());
        assembler.reset();
        assert!(!assembler.is_active());
        let next = build_fragments(&[7; 9], 10, 16).unwrap();
        assert_eq!(assembler.add(10, &next[0]), None);
        assert_eq!(assembler.add(11, &next[1]), Some(vec![7; 9]));
    }

    #[test]
    fn duplicate_fragments_do_not_complete_with_gaps() {
        let payload = payload();
        let fragments = build_fragments(&payload, 10, 16).unwrap();
        let mut assembler = FragmentAssembler::default();

        assert_eq!(assembler.add(10, &fragments[0]), None);
        for _ in 0..10 {
            assert_eq!(assembler.add(12, &fragments[2]), None);
        }
        assert_eq!(assembler.add(11, &fragments[1]), None);
        assert_eq!(assembler.add(13, &fragments[3]), Some(payload));
    }

    #[test]
    fn duplicate_first_fragment_does_not_include_total_length() {
        let payload = payload();
        let fragments = build_fragments(&payload, 20, 16).unwrap();
        let mut assembler = FragmentAssembler::default();

        assert_eq!(assembler.add(20, &fragments[0]), None);
        assert_eq!(assembler.add(20, &fragments[0]), None);
        assert_eq!(assembler.add(21, &fragments[1]), None);
        assert_eq!(assembler.add(22, &fragments[2]), None);
        assert_eq!(assembler.add(23, &fragments[3]), Some(payload));
    }

    #[test]
    fn reassembles_contiguous_fragments_across_sequence_wrap() {
        let payload = payload();
        let fragments = build_fragments(&payload, u16::MAX - 1, 16).unwrap();
        let mut assembler = FragmentAssembler::default();

        assert_eq!(assembler.add(u16::MAX - 1, &fragments[0]), None);
        assert_eq!(assembler.add(u16::MAX, &fragments[1]), None);
        assert_eq!(assembler.add(0, &fragments[2]), None);
        assert_eq!(assembler.add(1, &fragments[3]), Some(payload));
    }
}
