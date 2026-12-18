//! Datagrams from a server, read by the reliable transport session the
//! client runs live. The first byte picks compression; the rest is
//! datagrams, each a big-endian two-byte length then its bytes. The session
//! is negotiated without a CRC, so every datagram reaches the decoder.
#![no_main]

use eq_network_transport::modern::Session;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Some((&mode, mut rest)) = data.split_first() else {
        return;
    };
    let mut response = vec![0, 2, 0, 0, 0, 1, 0, 0, 0, 0, 0, mode & 1, 0];
    response.extend_from_slice(&512u32.to_be_bytes());
    let Ok(mut session) = Session::replay(&response) else {
        return;
    };
    while let Some((length, after)) = rest.split_first_chunk::<2>() {
        let length = usize::from(u16::from_be_bytes(*length)).min(after.len());
        let (datagram, next) = after.split_at(length);
        rest = next;
        if session.replay_datagram(datagram).is_err() {
            break;
        }
    }
});
