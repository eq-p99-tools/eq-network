//! One server packet, read as the Titanium world session reads it: the
//! first two bytes are the opcode (little-endian), the rest the body.
//! Seeds: `cargo run -p eq-network-replay --bin eq-clip -- seeds fuzz/corpus/titanium_world`.
#![no_main]

use eq_network_game::GameDialect;
use eq_network_replay::{capture::Stage, decode};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Some((opcode, body)) = data.split_first_chunk::<2>() else {
        return;
    };
    let read = decode::server_packet(
        GameDialect::Titanium,
        Stage::World,
        u16::from_le_bytes(*opcode),
        body,
    );
    std::hint::black_box(read);
});
