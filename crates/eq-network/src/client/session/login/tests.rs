use super::*;

#[test]
fn an_unreadable_login_reply_leaves_a_gap_in_the_reader_s_own_words() {
    let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "Tester");
    let mut gaps = Vec::new();
    let mut handler = |event| {
        if let ClientEvent::Gap(gap) = event {
            gaps.push(*gap);
        }
        Ok(())
    };
    let mut log = Events::new(&config, &mut handler);
    log.begin_stage(crate::client::GapStage::Login).unwrap();
    let reply = Application {
        opcode: 0x0017,
        body: b"ACCOUNT PASSWORD".to_vec(),
    };
    let Err(error) = read_reply(
        "login reply",
        &reply,
        login_credentials(&reply.body),
        &mut log,
    ) else {
        panic!("the reply was read");
    };
    assert_eq!(error.to_string(), "invalid login response");
    let list = Application {
        opcode: 0x0018,
        body: vec![0; 4],
    };
    let read = Err(anyhow::anyhow!("truncated server list"));
    read_reply::<()>("server list", &list, read, &mut log).unwrap_err();
    // A refused account is an answer the session reads, not a gap.
    let refused = Err(LoginError::InvalidCredentials.into());
    read_reply::<()>("login reply", &reply, refused, &mut log).unwrap_err();
    drop(log);
    let said: Vec<_> = gaps
        .iter()
        .map(|gap| match &gap.kind {
            GapKind::Unreadable { part, error } => {
                assert_eq!(gap.stage, crate::client::GapStage::Login);
                assert_eq!(gap.sample, None);
                (gap.opcode, part.as_str(), error.as_str())
            }
            kind => panic!("{kind:?}"),
        })
        .collect();
    assert_eq!(
        said,
        [
            (0x0017, "login reply", "invalid login response"),
            (0x0018, "server list", "truncated server list"),
        ]
    );
    let json = serde_json::to_string(&gaps).unwrap();
    assert!(!json.contains("ACCOUNT") && !json.contains("PASSWORD") && !json.contains("Tester"));
}
use crate::world::WorldEvent;
use eq_network_login::crypto::des_encrypt;

/// A listed world as the player sees it, by name, taking players.
fn world(name: &str) -> ServerChoice {
    ServerChoice {
        name: name.into(),
        status: ServerStatus::Up,
        players: Some(1),
        preferred: false,
    }
}

/// A list shared by P99 and other `EQEmu` worlds, each with its place
/// in the login server's list.
fn shared_list() -> Vec<(usize, ServerChoice)> {
    [
        "Example EQEmu Server",
        "Project 1999: Green (Velious, PvE)",
        "Another EQEmu Server",
        "An Interesting Hole",
        "Project 1999: Red (Velious, PvP)",
    ]
    .into_iter()
    .map(world)
    .enumerate()
    .collect()
}

#[test]
fn a_p99_login_shows_and_plays_only_the_worlds_p99_plays_on() {
    let config = ClientConfig::new("ACCOUNT", "PASSWORD", "", "");
    let mut events = Vec::new();
    let mut handler = |event| {
        events.push(event);
        Ok(())
    };
    let mut log = Events::new(&config, &mut handler);
    let mut choice = WorldChoice::default();
    assert!(choice
        .list(shared_list(), &config, &mut log)
        .unwrap()
        .is_none());
    drop(log);
    let Some(ClientEvent::World(WorldEvent::ServerSelection {
        selection_id,
        servers,
    })) = events.pop()
    else {
        panic!("the list is published");
    };
    let shown: Vec<&str> = servers.iter().map(|server| server.name.as_str()).collect();
    assert_eq!(
        shown,
        [
            "Project 1999: Green (Velious, PvE)",
            "An Interesting Hole",
            "Project 1999: Red (Velious, PvP)",
        ]
    );
    // The player's choice of the second shown world asks for the
    // login server's fourth.
    let (sender, commands) = std::sync::mpsc::channel();
    sender
        .send(ClientCommand::SelectServer {
            selection_id,
            index: 1,
        })
        .unwrap();
    let mut handler = |_| Ok(());
    let mut log = Events::new(&config, &mut handler);
    assert_eq!(
        choice
            .worlds
            .as_ref()
            .unwrap()
            .poll(Some(&commands), &mut log)
            .unwrap(),
        Some(1)
    );
    assert_eq!(choice.listed.as_ref().unwrap()[1], 3);
}

#[test]
fn a_configured_world_is_found_among_the_kept_worlds_only() {
    let mut handler = |_| Ok(());
    let config = ClientConfig::new("ACCOUNT", "PASSWORD", "an interesting hole", "");
    let mut log = Events::new(&config, &mut handler);
    let mut choice = WorldChoice::default();
    let asked = choice.list(shared_list(), &config, &mut log).unwrap();
    assert_eq!(asked, Some(&3));
    let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Another EQEmu Server", "");
    let mut log = Events::new(&config, &mut handler);
    let error = WorldChoice::default()
        .list(shared_list(), &config, &mut log)
        .unwrap_err();
    assert!(error.to_string().contains("hidden"), "{error}");
    // A stock EQEmu login plays on every world its login server lists.
    let mut config = config;
    config.protocol = crate::client::ServerProtocol::EqEmu;
    let mut log = Events::new(&config, &mut handler);
    let mut choice = WorldChoice::default();
    assert_eq!(
        choice.list(shared_list(), &config, &mut log).unwrap(),
        Some(&2)
    );
}

#[test]
fn a_p99_world_is_never_played_under_another_servers_rules() {
    use crate::client::ServerProtocol;
    for protocol in [
        ServerProtocol::EqEmu,
        ServerProtocol::Takp,
        ServerProtocol::Quarm,
    ] {
        // Named in the configuration: refused, saying what to do.
        let mut config =
            ClientConfig::for_protocol(protocol, "ACCOUNT", "PASSWORD", "an interesting hole", "");
        let mut handler = |_| Ok(());
        let mut log = Events::new(&config, &mut handler);
        let error = WorldChoice::default()
            .list(shared_list(), &config, &mut log)
            .unwrap_err()
            .to_string();
        assert!(error.contains("log in with Project 1999"), "{error}");
        // Left out of a shared list, and told.
        config.server.clear();
        let mut events = Vec::new();
        let mut handler = |event| {
            events.push(event);
            Ok(())
        };
        let mut log = Events::new(&config, &mut handler);
        let mut choice = WorldChoice::default();
        choice.list(shared_list(), &config, &mut log).unwrap();
        drop(log);
        assert_eq!(choice.listed.unwrap(), [0, 2]);
        let told = events
            .iter()
            .filter(
                |event| matches!(event, ClientEvent::Diagnostic(text) if text.contains("left out")),
            )
            .count();
        assert_eq!(told, 3);
        // A login server with nothing else to play on ends the login.
        let mut handler = |_| Ok(());
        let mut log = Events::new(&config, &mut handler);
        let only = vec![(0, world("Project 1999: Green (Velious, PvE)"))];
        assert!(WorldChoice::default()
            .list(only, &config, &mut log)
            .is_err());
    }
}

#[test]
fn login_complete_is_sequence_6_and_nothing_else() {
    assert_eq!(login_complete(), [6, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
}

#[test]
fn session_ready_puts_its_8_at_10_and_nowhere_else() {
    let ready = session_ready();
    assert_eq!(ready.len(), 12);
    assert_eq!(ready[0], 2);
    assert_eq!(ready[10], 8);
    assert!(ready
        .iter()
        .enumerate()
        .all(|(at, &byte)| at == 0 || at == 10 || byte == 0));
}

#[test]
fn valid_session_keys_and_malformed_responses_are_not_bad_passwords() {
    let mut clear = vec![0; 32];
    clear[0] = 1;
    clear[8..12].copy_from_slice(&12345u32.to_le_bytes());
    clear[12..22].copy_from_slice(b"EXAMPLEKEY");
    let mut body = vec![0; 10];
    body[0] = 3;
    body[5] = 2;
    body.extend(des_encrypt(&clear, DesKeyIv::default()));
    let credentials = login_credentials(&body).unwrap().unwrap();
    assert_eq!(credentials.account, "12345");
    assert_eq!(&credentials.key, b"EXAMPLEKEY");
    for length in [0, 10, 18, 26] {
        assert!(login_credentials(&body[..length]).is_err());
    }
}

#[test]
fn eqemus_refusal_reads_as_a_wrong_account_or_password() {
    // `SendFailedLogin`: everything zero but success false and string 105.
    let mut clear = vec![0; 32];
    clear[1..5].copy_from_slice(&105u32.to_le_bytes());
    let mut body = vec![0; 10];
    body[0] = 3;
    body[5] = 2;
    body.extend(des_encrypt(&clear, DesKeyIv::default()));
    assert!(matches!(
        login_credentials(&body),
        Ok(Err(LoginError::InvalidCredentials))
    ));
    // Another refusal is still only a rejection.
    clear[1..5].copy_from_slice(&106u32.to_le_bytes());
    body.truncate(10);
    body.extend(des_encrypt(&clear, DesKeyIv::default()));
    assert!(login_credentials(&body).is_err());
}

/// The server's side of the transport, for a login over a real socket.
pub(in crate::client::session) mod peer {
    use std::net::{SocketAddr, UdpSocket};

    pub(in crate::client::session) fn receive(socket: &UdpSocket) -> (Vec<u8>, SocketAddr) {
        let mut buffer = [0; 2048];
        let (length, address) = socket.recv_from(&mut buffer).unwrap();
        (buffer[..length].to_vec(), address)
    }

    /// Answers the client's session request with CRC key 1234.
    pub(in crate::client::session) fn negotiate(socket: &UdpSocket) -> (SocketAddr, Vec<u8>) {
        let (request, address) = receive(socket);
        assert_eq!(&request[..6], &[0, 1, 0, 0, 0, 2]);
        let id = request[6..10].to_vec();
        let mut response = vec![0, 2];
        response.extend(&id);
        response.extend(1234u32.to_be_bytes());
        response.extend([2, 0, 0]);
        response.extend(512u32.to_be_bytes());
        socket.send_to(&response, address).unwrap();
        (address, id)
    }

    pub(in crate::client::session) fn application(
        sequence: u16,
        opcode: u16,
        body: &[u8],
    ) -> Vec<u8> {
        let mut packet = vec![0, 9];
        packet.extend(sequence.to_be_bytes());
        packet.extend(opcode.to_le_bytes());
        packet.extend(body);
        let mut crc = crc32fast::Hasher::new();
        crc.update(&1234u32.to_le_bytes());
        crc.update(&packet);
        packet.extend(&crc.finalize().to_be_bytes()[2..]);
        packet
    }

    /// The client's next packet that starts with `prefix`, skipping
    /// acknowledgements and retransmissions.
    pub(in crate::client::session) fn next_starting(socket: &UdpSocket, prefix: &[u8]) -> Vec<u8> {
        loop {
            let (packet, _) = receive(socket);
            if packet.starts_with(prefix) {
                return packet;
            }
        }
    }
}

/// `EQEmu`'s accepted reply for account 12345 with key `EXAMPLEKEY`.
fn accepted_reply() -> Vec<u8> {
    let mut clear = vec![0; 32];
    clear[0] = 1;
    clear[8..12].copy_from_slice(&12345u32.to_le_bytes());
    clear[12..22].copy_from_slice(b"EXAMPLEKEY");
    let mut body = vec![0; 10];
    body[0] = 3;
    body[5] = 2;
    body.extend(des_encrypt(&clear, DesKeyIv::default()));
    body
}

/// A one-world list as `EQEmu`'s login server writes it.
fn one_world() -> Vec<u8> {
    let mut body = vec![0; 16];
    body.extend(1u32.to_le_bytes());
    body.extend(b"127.0.0.1\0");
    body.extend(1u32.to_le_bytes());
    body.extend(33u32.to_le_bytes());
    body.extend(b"Example Up\0us\0en\0");
    body.extend(0u32.to_le_bytes());
    body.extend(7u32.to_le_bytes());
    body
}

/// The login server says each thing twice and its answers early: the client
/// sends its credentials, its list request and its play request once each.
#[test]
fn a_repeated_or_early_login_message_is_counted_as_dropped() {
    use std::{net::UdpSocket, sync::mpsc, thread};
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut config = ClientConfig::for_protocol(
        crate::client::ServerProtocol::EqEmu,
        "ACCOUNT",
        "PASSWORD",
        "Example Up",
        "",
    );
    config.host = "127.0.0.1".into();
    config.port = socket.local_addr().unwrap().port();
    let (done, result) = mpsc::channel();
    let client = thread::spawn(move || {
        let mut gaps = Vec::new();
        let mut handler = |event| {
            if let ClientEvent::Gap(gap) = event {
                gaps.push(gap);
            }
            Ok(())
        };
        let mut log = Events::new(&config, &mut handler);
        let outcome = titanium(&config, &CancellationToken::default(), None, &mut log)
            .map(|(credentials, ip)| (credentials.account.clone(), ip));
        log.end_stage().unwrap();
        drop(log);
        done.send((outcome.map_err(|error| error.to_string()), gaps))
            .unwrap();
    });
    let (address, _) = peer::negotiate(&socket);
    let mut accepted = vec![0; 20];
    accepted[10] = 1;
    let (reply, list) = (accepted_reply(), one_world());
    let messages: [(u16, &[u8]); 9] = [
        // Nothing was asked for yet, and this reply can't be read.
        (0x17, &[]),
        (0x18, &list),
        (0x16, &[]),
        (0x16, &[]),
        (0x17, &reply),
        (0x17, &[]),
        (0x16, &[]),
        (0x18, &list),
        (0x21, &accepted),
    ];
    for (sequence, (opcode, body)) in (0..).zip(messages) {
        socket
            .send_to(&peer::application(sequence, opcode, body), address)
            .unwrap();
    }
    // Ready, credentials, list request, play request, complete.
    for (sequence, opcode) in (0..).zip([1, 2, 4, 0x0d, 3]) {
        peer::next_starting(&socket, &[0, 9, 0, sequence, opcode, 0]);
    }
    let (outcome, gaps) = result.recv_timeout(Duration::from_secs(3)).unwrap();
    client.join().unwrap();
    assert_eq!(
        outcome.unwrap(),
        ("12345".to_owned(), "127.0.0.1".to_owned())
    );
    for (opcode, times) in [(0x16, 2), (0x17, 2), (0x18, 1)] {
        let dropped: u64 = gaps
            .iter()
            .filter(|gap| gap.opcode == opcode && matches!(gap.kind, GapKind::Dropped { .. }))
            .map(|gap| gap.count)
            .sum();
        assert_eq!(dropped, times, "0x{opcode:04x} in {gaps:?}");
    }
    assert!(gaps.iter().all(|gap| gap.sample.is_none()));
}

#[cfg(feature = "rof2")]
#[test]
fn rof2_logs_in_through_its_own_login_server_opcodes() {
    use crate::client::ServerProtocol;
    use std::{net::UdpSocket, sync::mpsc, thread};
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut config = ClientConfig::for_protocol(
        ServerProtocol::EqEmuRof2,
        "ACCOUNT",
        "PASSWORD",
        "Example Up",
        "",
    );
    config.host = "127.0.0.1".into();
    config.port = socket.local_addr().unwrap().port();
    let (done, result) = mpsc::channel();
    let client = thread::spawn(move || {
        let mut diagnostics = Vec::new();
        let mut handler = |event| {
            if let ClientEvent::Diagnostic(message) = event {
                diagnostics.push(message);
            }
            Ok(())
        };
        let mut log = Events::new(&config, &mut handler);
        let outcome = rof2(&config, &CancellationToken::default(), None, &mut log)
            .map(|(credentials, ip)| (credentials.account.clone(), credentials.key, ip));
        drop(log);
        done.send((outcome.map_err(|error| error.to_string()), diagnostics))
            .unwrap();
    });
    let (address, _) = peer::negotiate(&socket);
    peer::next_starting(&socket, &[0, 9, 0, 0, 1, 0]);
    let send = |sequence, opcode, body: &[u8]| {
        socket
            .send_to(&peer::application(sequence, opcode, body), address)
            .unwrap();
    };
    // Titanium's ready is not RoF2's: the client waits for its own.
    send(0, 0x16, &[]);
    send(1, 0x17, &[]);
    peer::next_starting(&socket, &[0, 9, 0, 1, 2, 0]);
    send(2, 0x31, &[0; 12]);
    send(3, 0x18, &accepted_reply());
    peer::next_starting(&socket, &[0, 9, 0, 2, 4, 0]);
    send(4, 0x19, &one_world());
    let play = peer::next_starting(&socket, &[0, 9, 0, 3, 0x0d, 0]);
    assert_eq!(play[16..20], 33u32.to_le_bytes());
    let mut accepted = vec![0; 20];
    accepted[10] = 1;
    send(5, 0x22, &accepted);
    peer::next_starting(&socket, &[0, 9, 0, 4, 3, 0]);
    let (outcome, diagnostics) = result.recv_timeout(Duration::from_secs(3)).unwrap();
    client.join().unwrap();
    assert_eq!(
        outcome.unwrap(),
        ("12345".to_owned(), *b"EXAMPLEKEY", "127.0.0.1".to_owned())
    );
    assert!(
        diagnostics
            .iter()
            .any(|line| line.contains("(0x0016, 0 bytes), left unread")),
        "{diagnostics:?}"
    );
    assert!(
        diagnostics.iter().any(|line| line
            == "Login server sent its expansion list (0x0031, 12 bytes), which the client doesn't need"),
        "{diagnostics:?}"
    );
}

#[test]
fn titanium_and_rof2_read_each_others_login_opcodes_as_their_own_or_not_at_all() {
    let titanium = LoginOpcodes::of(GameDialect::Titanium).unwrap();
    let rof2 = LoginOpcodes::of(GameDialect::Rof2).unwrap();
    assert!(LoginOpcodes::of(GameDialect::EqMac).is_err());
    assert_eq!(titanium.read(0x16), LoginOpcode::Ready);
    assert_eq!(titanium.read(0x17), LoginOpcode::Accepted);
    assert_eq!(titanium.read(0x18), LoginOpcode::ServerList);
    assert_eq!(titanium.read(0x21), LoginOpcode::PlayResponse);
    assert_eq!(titanium.read(0x22), LoginOpcode::Unknown(0x22));
    assert_eq!(titanium.read(0x31), LoginOpcode::Unknown(0x31));
    assert_eq!(rof2.read(0x16), LoginOpcode::Unknown(0x16));
    assert_eq!(rof2.read(0x17), LoginOpcode::Ready);
    assert_eq!(rof2.read(0x18), LoginOpcode::Accepted);
    assert_eq!(rof2.read(0x19), LoginOpcode::ServerList);
    assert_eq!(rof2.read(0x21), LoginOpcode::Unknown(0x21));
    assert_eq!(rof2.read(0x22), LoginOpcode::PlayResponse);
    assert_eq!(rof2.read(0x31), LoginOpcode::Expansions);
}
