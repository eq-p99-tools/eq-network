#[must_use]
/// Calculate the keyed CRC-32 variant used by the SOE transport.
pub fn soe_crc32(data: &[u8], key: u32) -> u32 {
    let mut hash = keyed(key);
    hash.update(data);
    hash.finalize()
}

/// A session's CRC, before the packet it is of.
pub(crate) fn keyed(key: u32) -> crc32fast::Hasher {
    let mut hash = crc32fast::Hasher::new();
    hash.update(&key.to_le_bytes());
    hash
}

#[must_use]
/// Append the negotiated two- or four-byte CRC representation to a packet.
pub fn append_crc(packet: &[u8], key: u32, crc_bytes: u8) -> Vec<u8> {
    if crc_bytes == 0 {
        return packet.to_vec();
    }
    let crc = soe_crc32(packet, key);
    let mut out = packet.to_vec();
    if crc_bytes == 2 {
        out.extend_from_slice(&crc.to_be_bytes()[2..]);
    } else {
        out.extend_from_slice(&crc.to_be_bytes());
    }
    out
}

#[must_use]
/// Remove the negotiated CRC suffix without validating its value.
pub fn strip_crc(packet: &[u8], crc_bytes: u8) -> &[u8] {
    if crc_bytes == 0 || packet.len() < crc_bytes as usize {
        return packet;
    }
    &packet[..packet.len() - crc_bytes as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_matches_eqemu_keyed_vectors() {
        assert_eq!(soe_crc32(b"123456789", 0), 0x2289_6B0A);
        assert_eq!(soe_crc32(b"123456789", 0x1234_5678), 0xAAD0_5244);
    }
}
