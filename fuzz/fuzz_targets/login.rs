//! What the login stage and the login proxy read from a server or client:
//! session responses, combined datagrams, fragments, login requests and
//! results, and the server list.
#![no_main]

use eq_network_login::{
    login::{is_bad_password_login_result, parse_login_base, LoginPacket},
    parse_server_list, DesKeyIv, DEFAULT_DES_IV, DEFAULT_DES_KEY,
};
use eq_network_transport::{combined, fragment::FragmentAssembler, soe};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let key = DesKeyIv {
        key: DEFAULT_DES_KEY,
        iv: DEFAULT_DES_IV,
    };
    let _ = soe::parse_session_response(data);
    let _ = combined::CombinedPacket::parse(data, 0, None);
    let _ = combined::split_combined(data);
    let _ = parse_login_base(data);
    let _ = LoginPacket::parse(data, key);
    let _ = is_bad_password_login_result(data, key);
    let _ = parse_server_list(data);
    let mut fragments = FragmentAssembler::default();
    for (index, chunk) in data.chunks(64).enumerate() {
        let _ = fragments.add(u16::try_from(index).unwrap_or(u16::MAX), chunk);
    }
});
