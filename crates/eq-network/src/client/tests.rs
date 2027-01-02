use super::*;
use crate::chat;
use eq_network_game::{stamp::Stamp, zoning::LeaveCommand};

#[test]
fn timestamps_preserve_unix_seconds_and_millisecond_utc_records() {
    for (input, seconds, record) in [
        ("1970-01-01T00:00:00Z", 0, "1970-01-01T00:00:00.000Z"),
        (
            "1970-01-01T00:00:00.999999999Z",
            0,
            "1970-01-01T00:00:00.999Z",
        ),
        (
            "1969-12-31T23:59:59.999999999Z",
            -1,
            "1969-12-31T23:59:59.999Z",
        ),
        ("1969-12-31T23:59:59Z", -1, "1969-12-31T23:59:59.000Z"),
        (
            "1969-12-31T23:59:58.999999999Z",
            -2,
            "1969-12-31T23:59:58.999Z",
        ),
        (
            "2024-02-29T23:59:59.987654321Z",
            1_709_251_199,
            "2024-02-29T23:59:59.987Z",
        ),
        (
            "2024-03-01T08:59:59.987654321+09:00",
            1_709_251_199,
            "2024-02-29T23:59:59.987Z",
        ),
    ] {
        let at = input.parse::<jiff::Timestamp>().unwrap();
        assert_eq!(unix_seconds(at), seconds, "{input}");
        assert_eq!(RECORD_TIMESTAMP.timestamp_to_string(&at), record, "{input}");
    }
    // Whole-second flooring is valid even at the library's range limits.
    for at in [jiff::Timestamp::MIN, jiff::Timestamp::MAX] {
        assert_eq!(unix_seconds(at), at.as_second());
    }
}

#[test]
fn timestamp_fields_keep_their_public_json_types() {
    let status = SessionStatus::new(ConnectionState::Connecting, "synthetic").with_timestamp(-1);
    assert_eq!(serde_json::to_value(status).unwrap()["timestamp"], -1);
    let record = Record::new(
        "Test Server",
        "ExampleCharacter",
        "testzone",
        "synthetic",
        1,
        RecordEvent::Chat(chat(4)),
    );
    let timestamp = &record.timestamp;
    assert_eq!(timestamp.len(), "2026-10-03T17:42:05.000Z".len());
    assert!(timestamp.ends_with('Z'));
    assert!(timestamp.parse::<jiff::Timestamp>().is_ok());
    assert_eq!(
        serde_json::to_value(&record).unwrap()["timestamp"],
        *timestamp
    );
    // Imported strings stay verbatim, as before.
    let record = record.with_timestamp("2024-03-01T08:59:59.987+09:00");
    assert_eq!(
        serde_json::to_value(record).unwrap()["timestamp"],
        "2024-03-01T08:59:59.987+09:00",
    );
}

#[test]
fn installed_files_use_the_checksum_cache_on_every_server() {
    // Building a client opens no connection; nothing here reaches a server.
    for protocol in [
        ServerProtocol::Project1999,
        ServerProtocol::Quarm,
        ServerProtocol::EqEmu,
        ServerProtocol::Takp,
    ] {
        for local_only in [false, true] {
            crate::assets::cache_rows(&|directory, settings| {
                let mut config =
                    ClientConfig::for_protocol(protocol, "ACCOUNT", "PASSWORD", "Server", "");
                config.host = "127.0.0.1".into();
                config.local_only = local_only;
                Client::new(config, ClientIdentity::new("host", "user"))
                    .unwrap()
                    .with_installed_assets(directory.into(), Some(settings))
                    .assets
            });
        }
    }
}

#[test]
fn local_only_includes_shared_space_but_stops_at_both_edges() {
    for (host, allowed) in [
        ("127.0.0.1", true),
        ("10.0.0.1", true),
        ("172.31.255.255", true),
        ("192.168.1.1", true),
        ("169.254.1.2", true),
        ("100.63.255.255", false),
        ("100.64.0.0", true),
        ("100.100.50.20", true),
        ("100.127.255.255", true),
        ("100.128.0.0", false),
        ("8.8.8.8", false),
    ] {
        assert_eq!(is_local(host.parse().unwrap()), allowed, "{host}");
    }
}

#[test]
fn local_only_sessions_refuse_public_servers() {
    assert!(endpoint("127.0.0.1", 5998, true, None).is_ok());
    assert!(endpoint("172.19.88.182", 5998, true, None).is_ok());
    assert!(endpoint("192.168.1.20", 9000, true, None).is_ok());
    let public = endpoint("8.8.8.8", 5998, true, None)
        .unwrap_err()
        .to_string();
    assert!(public.contains("local-only"), "{public}");
    assert!(endpoint("8.8.8.8", 5998, false, None).is_ok());
}

#[test]
fn local_only_logs_the_rejected_endpoint_once_and_says_nothing_on_success() {
    let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "Tester");
    let mut diagnostics = Vec::new();
    let mut handler = |event| {
        if let ClientEvent::Diagnostic(message) = event {
            diagnostics.push(message);
        }
        Ok(())
    };
    let mut log = Events::new(&config, &mut handler);
    assert!(endpoint("100.64.0.1", 9000, true, Some(&mut log)).is_ok());
    assert!(endpoint("8.8.8.8", 9000, false, Some(&mut log)).is_ok());
    let error = endpoint("8.8.8.8", 9000, true, Some(&mut log)).unwrap_err();
    assert_eq!(
        diagnostics,
        ["local-only session refused the non-local server 8.8.8.8:9000"]
    );
    assert_eq!(error.to_string(), diagnostics[0]);
}

#[test]
fn protocol_names_are_stable_and_p99_aliases_remain_readable() {
    assert_eq!(
        serde_json::to_string(&ServerProtocol::Project1999).unwrap(),
        r#""project1999""#
    );
    for name in [r#""project1999""#, r#""p99""#, r#""project_1999""#] {
        assert_eq!(
            serde_json::from_str::<ServerProtocol>(name).unwrap(),
            ServerProtocol::Project1999
        );
    }
    assert_eq!(
        "QUARM".parse::<ServerProtocol>().unwrap(),
        ServerProtocol::Quarm
    );
}

#[test]
fn configured_server_filters_must_fit_the_generations_packet() {
    use eq_network_game::filters::{FilterCategory, FilterMode};
    let mut config = ClientConfig::for_protocol(ServerProtocol::EqEmu, "u", "p", "", "");
    assert!(config.validate().is_ok());
    config
        .server_filters
        .set(FilterCategory::MeleeCrits, FilterMode::GroupOnly);
    assert!(config.validate().is_err());
    // EQMac has no damage-over-time word, so any mode for it is left out.
    let mut config = ClientConfig::for_protocol(ServerProtocol::Quarm, "u", "p", "", "");
    config
        .server_filters
        .set(FilterCategory::DamageOverTime, FilterMode::Show);
    assert!(config.validate().is_ok());
}

const ROF2_NAMES: [&str; 5] = [
    "eqemu-rof2",
    "eqemu_rof2",
    "eq_emu_rof2",
    "EqEmuRof2",
    "rof2",
];

#[cfg(not(feature = "rof2"))]
#[test]
fn without_the_feature_the_rof2_client_has_no_name_to_choose_it_by() {
    for name in ROF2_NAMES {
        let refused = name.parse::<ServerProtocol>().unwrap_err();
        assert!(
            refused.to_string().starts_with("unknown server protocol"),
            "{name}: {refused}"
        );
    }
}

#[cfg(feature = "rof2")]
#[test]
fn with_the_feature_the_rof2_client_is_chosen_by_its_names() {
    for name in ROF2_NAMES {
        let chosen = name.parse::<ServerProtocol>();
        // Only the two spellings a setting writes are names; the rest stay unknown.
        let expected = matches!(name, "eqemu_rof2" | "rof2");
        assert_eq!(chosen.is_ok(), expected, "{name}");
        if expected {
            assert_eq!(chosen.unwrap(), ServerProtocol::EqEmuRof2, "{name}");
        }
    }
}

#[test]
fn the_rof2_protocol_keeps_its_serde_name_dialect_and_endpoint() {
    let rof2 = ServerProtocol::EqEmuRof2;
    // Its serde name only round-trips what the crate itself writes.
    let written = serde_json::to_string(&rof2).unwrap();
    assert_eq!(written, r#""eq_emu_rof2""#);
    assert_eq!(
        serde_json::from_str::<ServerProtocol>(&written).unwrap(),
        rof2
    );
    assert!(serde_json::from_str::<ServerProtocol>(r#""eqemu_rof2""#).is_err());
    assert_eq!(GameDialect::from(rof2), GameDialect::Rof2);
    assert_eq!(rof2.default_endpoint(), ("127.0.0.1", 5999));
    assert!(rof2.is_stock());
}

/// Builds a client for `protocol` aimed at a local socket, returning the
/// socket so a test can see whether anything was sent.
fn configured_against_a_local_socket(
    protocol: ServerProtocol,
) -> (std::net::UdpSocket, anyhow::Result<Client>) {
    let server = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    server
        .set_read_timeout(Some(Duration::from_millis(300)))
        .unwrap();
    let port = server.local_addr().unwrap().port();
    let mut config = ClientConfig::for_protocol(protocol, "ACCOUNT", "PASSWORD", "Server", "");
    config.host = "127.0.0.1".into();
    config.port = port;
    let client = Client::new(config, ClientIdentity::new("host", "user"));
    (server, client)
}

#[test]
fn a_rof2_configuration_sends_nothing_when_it_is_built() {
    let (server, _client) = configured_against_a_local_socket(ServerProtocol::EqEmuRof2);
    let mut datagram = [0; 512];
    let received = server.recv_from(&mut datagram).unwrap_err();
    assert!(
        matches!(
            received.kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
        ),
        "{received}"
    );
}

#[cfg(not(feature = "rof2"))]
#[test]
fn without_the_feature_a_rof2_configuration_is_refused() {
    let (_server, ok) = configured_against_a_local_socket(ServerProtocol::EqEmu);
    assert!(ok.is_ok());
    let (_server, refused) = configured_against_a_local_socket(ServerProtocol::EqEmuRof2);
    assert_eq!(
        refused.err().unwrap().to_string(),
        eq_network_game::ROF2_REFUSAL
    );
}

#[cfg(feature = "rof2")]
#[test]
fn with_the_feature_a_rof2_configuration_is_accepted() {
    let (_server, accepted) = configured_against_a_local_socket(ServerProtocol::EqEmuRof2);
    assert!(accepted.is_ok(), "{:?}", accepted.err());
}

fn chat(channel: u32) -> ChatEvent {
    let mut packet = vec![0; 148];
    packet[64..70].copy_from_slice(b"Sender");
    packet[132..136].copy_from_slice(&channel.to_le_bytes());
    packet.extend(b"Example message\0");
    chat::parse(0x1004, &packet, false).unwrap().unwrap()
}

#[test]
fn reconnects_stop_at_the_cap_and_count_again_only_after_a_settled_stay() {
    let delay = Duration::from_secs(30);
    let options = RunOptions::default();
    assert_eq!(options.reconnect_attempts, 5);
    // Five in a row, numbered from 1, then the run ends.
    let mut attempt = 0;
    let mut told = Vec::new();
    while let Some(next) = next_attempt(attempt, &options, None, delay, false) {
        told.push(next);
        attempt = next;
    }
    assert_eq!(told, [1, 2, 3, 4, 5]);
    // A zone that admitted and dropped before the delay does not reset.
    assert_eq!(
        next_attempt(5, &options, Some(Duration::from_secs(29)), delay, false),
        None
    );
    // One that stayed for the delay starts the count again.
    assert_eq!(
        next_attempt(5, &options, Some(delay), delay, false),
        Some(1)
    );
    // A confirmed rejection, reconnect off, or no attempts: none.
    assert_eq!(next_attempt(0, &options, None, delay, true), None);
    let off = RunOptions {
        reconnect: false,
        ..RunOptions::default()
    };
    assert_eq!(next_attempt(0, &off, None, delay, false), None);
    let none = RunOptions {
        reconnect_attempts: 0,
        ..RunOptions::default()
    };
    assert_eq!(next_attempt(0, &none, Some(delay), delay, false), None);
}

#[test]
fn a_recorded_stay_in_a_zone_counts_as_a_played_one_does() {
    let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "Tester");
    let mut handler = |_| Ok(());
    let mut events = Events::new(&config, &mut handler);
    for (stage, stays) in [
        (ConnectionStage::ConnectingZone, false),
        (ConnectionStage::Ready, true),
        (ConnectionStage::Recording, true),
    ] {
        events.reset();
        events.send(ClientEvent::Progress(stage)).unwrap();
        assert_eq!(events.ready.is_some(), stays, "{stage:?}");
    }
}

#[test]
fn commands_queued_before_a_fresh_login_are_dropped_and_told_by_kind_only() {
    use crate::chat::OutboundChat;
    let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "Tester");
    let (queue, commands) = std::sync::mpsc::sync_channel(8);
    for command in [
        ClientCommand::SendChat(OutboundChat::Tell {
            recipient: "Someone".into(),
            message: "a secret".into(),
        }),
        ClientCommand::SelectCharacter {
            selection_id: 1,
            slot: 0,
            player_trade: eq_network_game::exchange::PlayerTrade::Everyone,
        },
        ClientCommand::Leave(
            Stamp {
                session_id: 3,
                created: Instant::now(),
            }
            .on(LeaveCommand::Camp),
        ),
    ] {
        queue.send(command).unwrap();
    }
    let mut dropped = Vec::new();
    let mut handler = |event| {
        if let ClientEvent::CommandDropped { command, reason } = event {
            dropped.push((command, reason));
        }
        Ok(())
    };
    let mut events = Events::new(&config, &mut handler);
    drop_queued(Some(&commands), &mut events).unwrap();
    // Each once, by kind, and nothing of what it said or to whom.
    assert_eq!(
        dropped
            .iter()
            .map(|(command, _)| *command)
            .collect::<Vec<_>>(),
        ["SendChat", "SelectCharacter", "Camp"]
    );
    for (_, reason) in &dropped {
        assert!(!reason.contains("secret") && !reason.contains("Someone"));
        assert!(!reason.contains("Tester"));
    }
    assert!(commands.try_recv().is_err());
    // A command sent after the drain is the next login's to read.
    queue
        .send(ClientCommand::SendChat(OutboundChat::Say("ok".into())))
        .unwrap();
    assert!(commands.try_recv().is_ok());
}

#[test]
fn a_gap_names_only_the_zone_that_named_itself_in_its_stage() {
    let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "Tester");
    let mut zones = Vec::new();
    let mut handler = |event| {
        if let ClientEvent::Gap(gap) = event {
            zones.push((gap.stage, gap.zone));
        }
        Ok(())
    };
    let mut events = Events::new(&config, &mut handler);
    events.reset();
    let unlisted = || GapKind::Unlisted;
    events.begin_stage(GapStage::Zone).unwrap();
    events.gap(1, None, &[], unlisted()).unwrap();
    events.name_zone("qeynos");
    events.gap(2, None, &[], unlisted()).unwrap();
    events.begin_stage(GapStage::World).unwrap();
    events.gap(3, None, &[], unlisted()).unwrap();
    events.begin_stage(GapStage::Zone).unwrap();
    events.gap(4, None, &[], unlisted()).unwrap();
    events.name_zone("misty");
    events.gap(5, None, &[], unlisted()).unwrap();
    events.end_stage().unwrap();
    drop(events);
    assert_eq!(
        zones,
        [
            (GapStage::Zone, String::new()),
            (GapStage::Zone, "qeynos".to_owned()),
            (GapStage::World, String::new()),
            (GapStage::Zone, String::new()),
            (GapStage::Zone, "misty".to_owned()),
        ]
    );
}

#[test]
fn records_preserve_flat_json_filtering_and_per_session_ids() {
    let mut config = ClientConfig::new(
        "EXAMPLE_ACCOUNT",
        "EXAMPLE_PASSWORD",
        "Test Server",
        "ExampleCharacter",
    );
    config.channels = Some(HashSet::from([ChannelName::Auction]));
    let mut received = Vec::new();
    let mut handler = |event| {
        received.push(event);
        Ok(())
    };
    let mut events = Events::new(&config, &mut handler);
    events.reset();
    events
        .record("testzone", RecordEvent::Chat(chat(8)))
        .unwrap();
    events
        .record("testzone", RecordEvent::Chat(chat(4)))
        .unwrap();
    events
        .record(
            "testzone",
            RecordEvent::DecodeError(DecodeError {
                kind: "decode_error",
                opcode: 0x1004,
                payload_hex: "00".into(),
                error: "synthetic truncation".into(),
            }),
        )
        .unwrap();
    assert_eq!(events.messages, 2);
    events.reset();
    events
        .record("testzone", RecordEvent::Chat(chat(4)))
        .unwrap();

    let records: Vec<_> = received
        .into_iter()
        .map(|event| match event {
            ClientEvent::Record(record) => serde_json::to_value(record).unwrap(),
            _ => panic!("unexpected event"),
        })
        .collect();
    assert_eq!(records.len(), 3);
    let record = &records[0];
    assert_eq!(record["type"], "chat");
    assert_eq!(record["channel_name"], "auction");
    assert_eq!(record["channel"], 4);
    assert_eq!(record["text"], "Example message");
    assert_eq!(record["sender"], "Sender");
    assert_eq!(record["server"], "Test Server");
    assert_eq!(record["character"], "ExampleCharacter");
    assert_eq!(record["zone"], "testzone");
    assert_eq!(record["message_id"], 1);
    assert!(record.get("event").is_none() && record.get("payload_hex").is_none());
    let timestamp = record["timestamp"].as_str().unwrap();
    assert!(timestamp.parse::<jiff::Timestamp>().is_ok());
    assert_eq!(timestamp.len(), "2026-10-03T17:42:05.000Z".len());
    assert!(timestamp.ends_with('Z'));
    assert_eq!(records[1]["type"], "decode_error");
    assert_eq!(records[1]["message_id"], 2);
    assert_eq!(records[1]["payload_hex"], "00");
    assert_eq!(records[1]["session_id"], record["session_id"]);
    assert_eq!(records[2]["message_id"], 1);
    assert_ne!(records[2]["session_id"], record["session_id"]);
    let serialized = serde_json::to_string(&records).unwrap();
    assert!(!serialized.contains("EXAMPLE_ACCOUNT") && !serialized.contains("EXAMPLE_PASSWORD"));
}

#[test]
fn default_channels_include_unknown_and_empty_filter_suppresses_chat() {
    let mut config = ClientConfig::new(
        "EXAMPLE_ACCOUNT",
        "EXAMPLE_PASSWORD",
        "Test Server",
        "ExampleCharacter",
    );
    assert!(config.logs(&chat(999)));
    config.channels = Some(HashSet::new());
    assert!(!config.logs(&chat(999)) && !config.logs(&chat(4)));
}
