use super::*;
use crate::chat;
use crate::client::ClientConfig;
use crate::p99::{self, WorldCodec};

#[test]
fn unprotected_handoff_never_requests_installation_checksums() {
    let source = crate::assets::InstalledAssets::new(std::path::PathBuf::from(
        "missing-unused-installation",
    ));
    let config = ClientConfig::new("SYNTHETIC", "SYNTHETIC", "", "");
    let mut handler = |_| Ok(());
    let mut log = Events::new(&config, &mut handler);
    let mut handoff = vec![0; 130];
    handoff[..9].copy_from_slice(b"127.0.0.1");
    handoff[128..130].copy_from_slice(&7000_u16.to_le_bytes());
    assert_eq!(
        decode_destination(None, &handoff, &source, &mut log).unwrap(),
        ("127.0.0.1".into(), 7000, Vec::new())
    );
}

#[test]
fn zoning_handoff_uses_fresh_login_key_without_world_manifest_state() {
    // Synthetic zoning admission: no approval or world manifest precedes the
    // handoff. Neither the previous world key nor its rolling state can help.
    let assets: Assets = serde_json::from_str(
        r#"{"client":"test","files":{"example.s3d":{"crc32":1234,"size":5678}}}"#,
    )
    .unwrap();
    let config = ClientConfig::new("EXAMPLE_ACCOUNT", "EXAMPLE_PASSWORD", "Test", "Example");
    let mut handler = |_| Ok(());
    let mut log = Events::new(&config, &mut handler);
    let manifest = b"\x11\x00\x01example.s3d\0";
    let expected = assets.file_response(manifest).unwrap().body;
    for marker in [1, 2] {
        let mut login = [0; 464];
        login[0] = marker;
        login[188] = 1;
        let mut codec = WorldCodec::new(&login).unwrap();
        let mut handoff = vec![0; 130 + manifest.len()];
        handoff[..9].copy_from_slice(b"192.0.2.1");
        handoff[128..130].copy_from_slice(&7000u16.to_le_bytes());
        let seed = p99::packet_digest(0x61b6, &handoff).unwrap();
        let mut encoded = manifest.to_vec();
        p99::encode(&mut encoded, &md5::compute(login).0, &seed);
        handoff[130..].copy_from_slice(&encoded);
        let (host, port, mut checksums) =
            decode_destination(Some(&codec), &handoff, &assets, &mut log).unwrap();
        assert_eq!((host.as_str(), port), ("192.0.2.1", 7000));
        assert_eq!(checksums, expected);

        let mut entry = [0; 68];
        entry[4..11].copy_from_slice(b"Example");
        codec.zone_entry(&entry).unwrap();
        assert!(codec.file_response(&mut checksums).is_err());
        let spawn = [marker; 385];
        codec.zone_spawn(&spawn).unwrap();
        codec.file_response(&mut checksums).unwrap();
        p99::decode(
            &mut checksums,
            &md5::compute(entry).0,
            &p99::packet_digest(0x7213, &spawn).unwrap(),
        );
        assert_eq!(checksums, expected);
    }
}

#[test]
fn unknown_asset_warning_reaches_the_host_without_aborting_the_response() {
    let assets: Assets =
        serde_json::from_str(r#"{"client":"test","files":{"absent.eqg":null}}"#).unwrap();
    let config = ClientConfig::new(
        "EXAMPLE_ACCOUNT",
        "EXAMPLE_PASSWORD",
        "Test Server",
        "ExampleCharacter",
    );
    let mut received = Vec::new();
    let mut handler = |event| {
        received.push(event);
        Ok(())
    };
    let mut log = Events::new(&config, &mut handler);
    let manifest = b"\x11\x00\x01unknown.eqg\0\x12\x00\x01absent.eqg\0";
    let response = file_response(&assets, manifest, &mut log).unwrap();
    let mut expected = crc32fast::hash(manifest).to_le_bytes().to_vec();
    expected.extend(b"\x11\x00\x00\x00\x00\x00\x12\x00\x00\x00\x00\x00");
    assert_eq!(response, expected);
    assert_eq!(received.len(), 1);
    let super::super::ClientEvent::Diagnostic(message) = &received[0] else {
        panic!("expected diagnostic event");
    };
    assert!(message.contains("unknown.eqg") && message.contains("checksum 0"));
    assert!(!message.contains("absent.eqg"));
}

#[test]
fn the_world_owes_its_machine_account_once_a_week_and_only_to_p99() {
    use crate::client::{CancellationToken, ServerProtocol};
    use eq_network_game::sysinfo::{Machine, SysInfo, OPCODE, RECORD_BYTES};
    use eq_network_transport::{Application, Transport};

    /// A connection that remembers what the client sent, body and all.
    #[derive(Default)]
    struct Sent(Vec<(u16, Vec<u8>)>);

    impl Transport for Sent {
        fn send(&mut self, opcode: u16, body: &[u8]) -> Result<()> {
            self.0.push((opcode, body.to_vec()));
            Ok(())
        }

        fn receive(&mut self) -> Result<Option<Application>> {
            Ok(None)
        }

        fn close(&mut self) -> Result<()> {
            Ok(())
        }

        fn last_received_seconds(&self) -> u64 {
            0
        }
    }

    /// A machine never reported from, measured as a test machine.
    #[derive(Debug)]
    struct Fresh;

    impl Machine for Fresh {
        fn last_reported(&self) -> u64 {
            0
        }

        fn measure(&self) -> SysInfo {
            SysInfo {
                cpu: "Test CPU".into(),
                adapter: "Test Card".into(),
                physical_mb: 1024,
                virtual_mb: 2048,
                ..SysInfo::default()
            }
        }
    }

    let mut config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "Tester");
    config.sysinfo = Some(std::sync::Arc::new(Fresh));
    let mut quiet = config.clone();
    quiet.sysinfo = None;
    let identity = ClientIdentity::new("example-device", "example-user");
    let credentials = Credentials {
        account: "ACCOUNT".into(),
        key: *b"0123456789",
    };
    let stop = CancellationToken::default();
    let context_for = |config: &ClientConfig| CharacterSession {
        config: config.clone(),
        identity: &identity,
        credentials: &credentials,
        stop: &stop,
        duration: None,
        commands: None,
        sysinfo_reported_at: std::cell::Cell::new(0),
        answer_list_polls: std::cell::Cell::new(false),
        player_trade: std::rc::Rc::default(),
        server_filters: std::cell::RefCell::default(),
        riding: std::sync::Arc::default(),
        guild_roster: crate::client::session::guilds::RosterTransfer::default(),
        chat: std::sync::Arc::default(),
        chat_pace: std::sync::Arc::default(),
        world_ruleset: std::cell::Cell::new(None),
        spell_scribe_selector: std::cell::Cell::new(None),
        meditation: std::rc::Rc::default(),
    };
    let mut received = Vec::new();
    let mut handler = |event| {
        received.push(event);
        Ok(())
    };
    let mut log = Events::new(&config, &mut handler);
    let p99 = servers::server_type(ServerProtocol::Project1999);
    let mut wire = Sent::default();

    // The official weekly report, owed: it goes out on the world
    // connection as the 344-byte record the capture shows, once.
    let entering = context_for(&config);
    report_the_machine(&mut wire, p99, &entering, &mut log).unwrap();
    // Back through the world inside the same week — the stamp on disk
    // has not moved, the session's own memory has — stays quiet.
    report_the_machine(&mut wire, p99, &entering, &mut log).unwrap();
    // A server type never watched taking the report hears nothing,
    // however due; and a host with nothing to say about its machine
    // says nothing even to P99.
    report_the_machine(
        &mut wire,
        servers::server_type(ServerProtocol::EqEmu),
        &context_for(&config),
        &mut log,
    )
    .unwrap();
    report_the_machine(&mut wire, p99, &context_for(&quiet), &mut log).unwrap();

    assert_eq!(wire.0.len(), 1, "one report, then the week's silence");
    assert_eq!(wire.0[0].0, OPCODE);
    assert_eq!(wire.0[0].1.len(), RECORD_BYTES);
    assert_eq!(received.len(), 1);
    assert!(matches!(
        received[0],
        ClientEvent::World(WorldEvent::SystemInfoReported { at }) if at > 1_700_000_000
    ));
}

#[test]
fn validation_uses_host_metadata_and_the_current_session_key() {
    let assets: Assets = serde_json::from_str(
        r#"{"client":"test","files":{"spells_us.txt":{"crc32":1234,"size":5678}}}"#,
    )
    .unwrap();
    let identity = ClientIdentity {
        hostname: "TEST-DEVICE".into(),
        username: "test-user".into(),
    };
    let ip = "192.0.2.10".parse().unwrap();
    let first = crc1(&assets, ip, &identity, Vec::new(), b"0123456789").unwrap();
    let mut second = crc1(&assets, ip, &identity, Vec::new(), b"abcdefghij").unwrap();
    assert_ne!(first, second);
    p99::session_xor(&mut second[..2048], b"abcdefghij").unwrap();
    assert_eq!(second.len(), 2056);
    assert_eq!(&second[..4], &(!1234u32).to_le_bytes());
    assert_eq!(&second[4..8], &5678u32.to_le_bytes());
    assert_eq!(cstr(&second[50..66]), b"TEST-DEVICE");
    assert_eq!(cstr(&second[66..82]), b"test-user");
    assert_eq!(&second[82..90], &[127, 0, 0, 1, 192, 0, 2, 10]);
}

fn login_record(addresses: Vec<std::net::Ipv4Addr>) -> Vec<u8> {
    let assets: Assets = serde_json::from_str(
        r#"{"client":"test","files":{"spells_us.txt":{"crc32":1234,"size":5678}}}"#,
    )
    .unwrap();
    let identity = ClientIdentity::new("EXAMPLE", "EXAMPLE");
    let mut bytes = crc1(
        &assets,
        "10.0.0.2".parse().unwrap(),
        &identity,
        addresses,
        b"0123456789",
    )
    .unwrap();
    p99::session_xor(&mut bytes[..2048], b"0123456789").unwrap();
    bytes
}

#[test]
fn login_orders_nonzero_host_addresses_in_network_order() {
    let bytes = login_record(vec![
        [192, 168, 1, 1].into(),
        [172, 16, 1, 2].into(),
        [127, 0, 0, 1].into(),
        [0; 4].into(),
        [100, 64, 0, 7].into(),
        [10, 0, 0, 9].into(),
        [10, 0, 0, 9].into(),
    ]);
    assert_eq!(
        &bytes[82..106],
        &[10, 0, 0, 9, 10, 0, 0, 9, 100, 64, 0, 7, 127, 0, 0, 1, 172, 16, 1, 2, 192, 168, 1, 1]
    );
    assert!(bytes[106..].iter().all(|&b| b == 0));
}

#[test]
fn login_keeps_the_first_493_addresses_after_sorting() {
    let bytes = login_record((1..=494_u32).rev().map(std::net::Ipv4Addr::from).collect());
    assert_eq!(bytes.len(), 2056);
    assert_eq!(&bytes[82..86], &1_u32.to_be_bytes());
    assert_eq!(&bytes[2050..2054], &493_u32.to_be_bytes());
    assert_eq!(&bytes[2054..], &[0; 2]);
}

#[test]
fn login_without_usable_addresses_keeps_loopback_then_connection() {
    let bytes = login_record(Vec::new());
    assert_eq!(&bytes[82..90], &[127, 0, 0, 1, 10, 0, 0, 2]);
    assert!(bytes[90..].iter().all(|&b| b == 0));
    assert_eq!(login_record(vec![[0; 4].into()]), bytes);
}

#[test]
fn requested_measurements_preserve_full_crc1_and_manifest_response_bytes() {
    let directory = std::env::temp_dir().join(format!(
        "integrity-reference-{:016x}",
        rand::random::<u64>()
    ));
    std::fs::create_dir(&directory).unwrap();
    std::fs::write(
        directory.join("spells_us.txt"),
        b"current synthetic spell bytes",
    )
    .unwrap();
    std::fs::write(directory.join("zone.s3d"), b"current synthetic zone bytes").unwrap();
    let fresh = Assets::scan_all(&directory).unwrap();
    let source = crate::assets::InstalledAssets::new(directory.clone());
    let manifest = b"\x11\x00\x01zone.s3d\0\x12\x00\x02ignored.eqg\0";
    let config = ClientConfig::new("SYNTHETIC", "SYNTHETIC", "", "");
    let mut handler = |_| Ok(());
    let mut log = Events::new(&config, &mut handler);
    let (measured, _) = files::measure(
        &source,
        manifest,
        true,
        &crate::client::CancellationToken::default(),
        || {
            std::thread::sleep(Duration::from_millis(1));
            Ok(())
        },
        &mut log,
    )
    .unwrap();
    let identity = ClientIdentity::new("SYNTHETIC-HOST", "SYNTHETIC-USER");
    let ip = "127.0.0.1".parse().unwrap();
    assert_eq!(
        crc1(&measured, ip, &identity, Vec::new(), b"0123456789").unwrap(),
        crc1(&fresh, ip, &identity, Vec::new(), b"0123456789").unwrap()
    );
    assert_eq!(
        measured.file_response(manifest).unwrap(),
        fresh.file_response(manifest).unwrap()
    );
    std::fs::remove_dir_all(directory).unwrap();
}
/// A connection that keeps what the client sent.
#[derive(Default)]
struct Kept(Vec<(u16, Vec<u8>)>);

impl eq_network_transport::Transport for Kept {
    fn send(&mut self, opcode: u16, body: &[u8]) -> Result<()> {
        self.0.push((opcode, body.to_vec()));
        Ok(())
    }

    fn receive(&mut self) -> Result<Option<crate::transport::Application>> {
        Ok(None)
    }

    fn close(&mut self) -> Result<()> {
        Ok(())
    }

    fn last_received_seconds(&self) -> u64 {
        0
    }
}

#[test]
fn the_world_login_carries_the_account_and_key_and_starts_p99s_protection() {
    let credentials = Credentials {
        account: "12345".into(),
        key: *b"0123456789",
    };
    for (protocol, zoning) in [
        (crate::client::ServerProtocol::Project1999, false),
        (crate::client::ServerProtocol::EqEmu, true),
    ] {
        let mut kept = Kept::default();
        let shield = open_world(
            &mut kept,
            servers::server_type(protocol),
            &credentials,
            zoning,
        )
        .unwrap();
        // Only P99 protects its worlds.
        assert_eq!(
            shield.is_some(),
            protocol == crate::client::ServerProtocol::Project1999
        );
        let (opcode, body) = &kept.0[0];
        assert_eq!(*opcode, 0x4dd0);
        assert_eq!(body.len(), 464);
        assert_eq!(&body[..5], b"12345");
        assert_eq!(&body[6..16], b"0123456789");
        assert_eq!((body[188], body[192]), (u8::from(zoning), 0xcc));
    }
}

/// What a host hears while `run` tells it things.
pub(super) fn heard(run: impl FnOnce(&mut Events<'_>)) -> Vec<ClientEvent> {
    let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "Tester");
    let mut received = Vec::new();
    let mut handler = |event| {
        received.push(event);
        Ok(())
    };
    let mut log = Events::new(&config, &mut handler);
    log.begin_stage(crate::client::GapStage::World).unwrap();
    run(&mut log);
    drop(log);
    received
}

/// Whether `gap` is the world's, unsampled, for `opcode`, and could not
/// be read for this reason.
pub(super) fn unreadable_at_world(gap: &crate::client::Gap, opcode: u16, error: &str) -> bool {
    gap.stage == crate::client::GapStage::World
        && gap.opcode == opcode
        && gap.count == 1
        && gap.sample.is_none()
        && matches!(&gap.kind, crate::client::GapKind::Unreadable { error: said, .. } if said == error)
}

#[test]
fn an_unreadable_character_list_leaves_a_gap_without_a_name() {
    let mut body = vec![0; 1700];
    body[..7].copy_from_slice(b"Example");
    let mut failed = None;
    let events = heard(|log| {
        failed = Some(
            character_list(
                servers::server_type(crate::client::ServerProtocol::EqEmu),
                eq_network_game::GameDialect::Titanium,
                (0x4513, &body),
                log,
            )
            .unwrap_err()
            .to_string(),
        );
    });
    assert_eq!(
        failed.as_deref(),
        Some("invalid Titanium character list length")
    );
    assert!(matches!(
        &events[..],
        [ClientEvent::Gap(gap)]
            if unreadable_at_world(gap, 0x4513, "invalid Titanium character list length")
                && gap.name == Some("the character list")
    ));
    let json = serde_json::to_string(&events).unwrap();
    assert!(!json.contains("Example") && !json.contains("Tester"));
}

#[test]
fn a_titanium_world_tells_its_name_rules_expansions_and_chat_server() {
    use eq_network_game::{
        channels::{ChatServer, ChatService},
        rules::Expansions,
    };
    let mut settings = [0_u8; 264];
    settings[..4].copy_from_slice(&0x8000_0000_u32.to_le_bytes());
    settings[8] = 1;
    settings[32..41].copy_from_slice(b"testworld");
    let events = heard(|log| {
        news(0x0fa6, &settings, log).unwrap();
        news(0x04ec, &15_u32.to_le_bytes(), log).unwrap();
        news(
            0x6536,
            b"chat.example.test,7778,testworld.Tester,b0123ABCD\0",
            log,
        )
        .unwrap();
        assert!(news(0x00d7, b"garbled\0", log).unwrap());
        // Anything else says nothing of the world.
        assert!(!news(0x4513, &[0; 8], log).unwrap());
    });
    assert!(matches!(
        &events[..],
        [
            ClientEvent::World(WorldEvent::WorldName { short_name }),
            ClientEvent::World(WorldEvent::Rules(rules)),
            ClientEvent::World(WorldEvent::Expansions(Expansions(15))),
            ClientEvent::World(WorldEvent::ChatServer(ChatServer {
                service: ChatService::Mail,
                port: 7778,
                ..
            })),
            ClientEvent::Gap(gap),
            ClientEvent::Diagnostic(unreadable),
        ] if short_name == "testworld"
            && unreadable_at_world(gap, 0x00d7, "incomplete chat server offer")
            && rules.no_drop_trades
            && rules.language_zero_selector == Some(eq_network_game::rules::LanguageZeroSelector(0x8000_0000))
            && unreadable == "Chat server offer unreadable: incomplete chat server offer"
    ));
}

#[test]
fn extended_titanium_rules_preserve_settings_and_sample_only_the_unread_tail() {
    let mut settings = vec![0_u8; 266];
    settings[..4].copy_from_slice(&0x8000_0000_u32.to_le_bytes());
    settings[8] = 1;
    settings[32..45].copy_from_slice(b"private-world");
    settings[96..111].copy_from_slice(b"private-report!");
    settings[264..].copy_from_slice(&[0xab, 0xcd]);
    let events = heard(|log| {
        assert!(news(0x0fa6, &settings, log).unwrap());
    });
    assert!(matches!(
        &events[..],
        [
            ClientEvent::World(WorldEvent::WorldName { .. }),
            ClientEvent::World(WorldEvent::Rules(rules)),
            ClientEvent::Gap(gap),
            ClientEvent::Diagnostic(message),
        ] if rules.no_drop_trades
            && rules.language_zero_selector == Some(eq_network_game::rules::LanguageZeroSelector(0x8000_0000))
            && gap.stage == crate::client::GapStage::World
            && gap.opcode == 0x0fa6 && gap.min_length == 266 && gap.max_length == 266
            && gap.sample.is_none()
            && matches!(&gap.kind, GapKind::PartlyRead { parts } if parts == &["uninterpreted bytes after the 264-byte Titanium rules prefix"])
            && message == "World rules unread tail: offset=264 length=2 sample_bytes=2 sample_hex=abcd"
    ));
    let diagnostics: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::Gap(gap) => Some(serde_json::to_string(gap).unwrap()),
            ClientEvent::Diagnostic(message) => Some(message.clone()),
            _ => None,
        })
        .collect();
    let diagnostics = diagnostics.join("\n");
    for secret in [
        "private-world",
        "private-report!",
        &hex::encode(&settings[..264]),
    ] {
        assert!(!diagnostics.contains(secret));
    }
}

#[test]
fn titanium_rules_tail_samples_are_bounded_even_for_a_long_extension() {
    let mut settings = vec![0_u8; 264 + crate::client::SAMPLE_BYTES + 100];
    settings[32..41].copy_from_slice(b"testworld");
    settings[264..264 + crate::client::SAMPLE_BYTES].fill(0xab);
    settings[264 + crate::client::SAMPLE_BYTES..].fill(0xcd);
    let events = heard(|log| {
        news(0x0fa6, &settings, log).unwrap();
    });
    let diagnostic = events
        .iter()
        .find_map(|event| match event {
            ClientEvent::Diagnostic(message) => Some(message),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        diagnostic,
        &format!(
            "World rules unread tail: offset=264 length=356 sample_bytes=256 sample_hex={}",
            "ab".repeat(crate::client::SAMPLE_BYTES),
        )
    );
    assert!(!diagnostic.contains("cd"));
}

#[test]
fn titanium_rules_tail_counts_repeats_but_samples_once_until_attempt_reset() {
    let mut settings = vec![0_u8; 266];
    settings[32..41].copy_from_slice(b"testworld");
    settings[264..].fill(0xab);
    let events = heard(|log| {
        news(0x0fa6, &settings, log).unwrap();
        news(0x0fa6, &settings, log).unwrap();
        log.end_stage().unwrap();
        assert!(log.rules_tail_sampled);
        log.reset();
        assert!(!log.rules_tail_sampled);
        log.begin_stage(crate::client::GapStage::World).unwrap();
        news(0x0fa6, &settings, log).unwrap();
    });
    let diagnostics = events
        .iter()
        .filter(|event| matches!(event, ClientEvent::Diagnostic(_)))
        .count();
    assert_eq!(diagnostics, 2);
    let gaps: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::Gap(gap) => Some(gap),
            _ => None,
        })
        .collect();
    assert_eq!(gaps.iter().map(|gap| gap.count).sum::<u64>(), 3);
    assert!(gaps.iter().all(|gap| gap.sample.is_none()));
}

#[test]
fn short_titanium_rules_remain_unreadable_and_never_get_a_tail_sample() {
    let mut settings = vec![0xab; 263];
    settings[32..64].fill(0);
    settings[32..41].copy_from_slice(b"testworld");
    let events = heard(|log| {
        news(0x0fa6, &settings, log).unwrap();
        assert!(!log.rules_tail_sampled);
    });
    assert!(matches!(
        &events[..],
        [
            ClientEvent::World(WorldEvent::WorldName { .. }),
            ClientEvent::Gap(gap),
            ClientEvent::Diagnostic(message),
        ] if unreadable_at_world(gap, 0x0fa6, "invalid log-server settings length")
            && message == "World rules unreadable: invalid log-server settings length"
    ));
}

#[test]
fn an_unavailable_zone_ends_the_attempt_at_once_with_its_name() {
    let mut body = [0_u8; 24];
    body[..5].copy_from_slice(b"misty");
    let mut error = None;
    let events = heard(|log| error = Some(unavailable(&body, log).unwrap()));
    assert_eq!(
        error.take().unwrap().to_string(),
        "zone misty is unavailable"
    );
    assert!(matches!(
        &events[..],
        [ClientEvent::World(WorldEvent::ZoneUnavailable { zone: Some(zone), restored_selection: None })] if zone == "misty"
    ));
    // A garbled one still ends the attempt, with no zone named.
    let events = heard(|log| error = Some(unavailable(&[0; 3], log).unwrap()));
    assert_eq!(error.unwrap().to_string(), "the zone is unavailable");
    assert!(matches!(
        &events[..],
        [
            ClientEvent::Diagnostic(_),
            ClientEvent::World(WorldEvent::ZoneUnavailable {
                zone: None,
                restored_selection: None
            })
        ]
    ));
}

#[test]
fn zone_unavailable_tutorial_retries_are_paced_bounded_and_use_the_selected_zone() {
    let now = Instant::now();
    let mut retry = TutorialRetry::default();
    for zone in [None, Some(0), Some(33), Some(345)] {
        assert!(!retry.schedule(zone, now));
    }
    for zone in [188, 0x0003_00bd] {
        let mut retry = TutorialRetry::default();
        let mut now = now;
        for _ in 0..20 {
            assert!(retry.schedule(Some(zone), now));
            assert!(retry.schedule(Some(zone), now + Duration::from_millis(250)));
            assert!(!retry.due(now + Duration::from_millis(499)));
            now += Duration::from_millis(500);
            assert!(retry.due(now));
            assert!(!retry.due(now));
        }
        assert!(!retry.schedule(Some(zone), now));
    }
}

#[test]
fn zone_unavailable_reopens_same_connection_for_fresh_manual_character_choice() {
    use crate::client::selection::{Choice, Selection};
    use eq_network_game::characters::CharacterChoice;
    let character = CharacterChoice {
        slot: 3,
        name: "Example".into(),
        level: None,
        look: None,
        zone_id: Some(33),
    };
    let events = heard(|log| {
        let (mut list, configured) =
            Selection::new(vec![character.clone()], "Example", None, 17, None, log).unwrap();
        assert_eq!(configured.as_deref(), Some("Example"));
        let old = list.scope();
        assert_eq!(
            list.entry_for("exAmple").and_then(|row| row.zone_id),
            Some(33)
        );
        log.character = "Example".into();
        list.reopen(None, log).unwrap();
        assert_eq!(log.character, "");
        let new = list.scope();
        assert_eq!(old.connection_id, new.connection_id);
        assert_ne!(old.selection_id, new.selection_id);
        let (send, recv) = std::sync::mpsc::channel();
        let select = |id| crate::client::ClientCommand::SelectCharacter {
            selection_id: id,
            slot: 3,
            player_trade: eq_network_game::exchange::PlayerTrade::Everyone,
        };
        send.send(select(old.selection_id)).unwrap();
        assert!(list.poll(Some(&recv), None, log).unwrap().is_none());
        send.send(select(new.selection_id)).unwrap();
        assert!(
            matches!(list.poll(Some(&recv), None, log).unwrap(), Some(Choice::Enter(name, _)) if name == "Example")
        );
    });
    assert!(matches!(events.as_slice(), [
        ClientEvent::World(WorldEvent::CharacterSelection { .. }),
        ClientEvent::Progress(ConnectionStage::SelectingCharacter),
        ClientEvent::World(WorldEvent::CharacterSelection { connection_id: 17, characters, .. }),
        ClientEvent::CommandDropped { command: "SelectCharacter", .. },
    ] if characters == &[character]));
}

#[test]
fn between_zones_the_world_must_name_the_character_in_play() {
    let events = heard(|log| {
        named(b"tester\0", "Tester", true, log).unwrap();
        named(b"\0", "Tester", true, log).unwrap();
        named(&[], "Tester", true, log).unwrap();
        assert_eq!(
            named(b"Other\0", "Tester", true, log)
                .unwrap_err()
                .to_string(),
            "the world named another character between zones"
        );
        // From the list, a name is EQEmu's automatic login: told, and
        // left to the session's own choice.
        named(b"\0", "Tester", false, log).unwrap();
        named(b"Other\0", "Tester", false, log).unwrap();
    });
    assert!(matches!(
        &events[..],
        [ClientEvent::Diagnostic(line)] if line.starts_with("The world would enter Other by itself")
    ));
}

#[test]
fn entering_names_the_character_in_its_72_byte_field() {
    let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "Tester");
    let mut handler = |_| Ok(());
    let mut log = Events::new(&config, &mut handler);
    let mut kept = Kept::default();
    enter_character(&mut kept, "Tester", &mut log).unwrap();
    let (opcode, body) = &kept.0[0];
    assert_eq!(*opcode, 0x7cba);
    assert_eq!(body.len(), 72);
    assert_eq!(cstr(&body[..64]), b"Tester");
    assert_eq!(log.character, "Tester");
}

#[test]
fn titanium_message_of_the_day_is_chat_and_only_the_handoff_names_a_zone_endpoint() {
    let mut body = [b'x'; 307];
    body[306] = 0;
    let event = chat::parse(0x024d, &body, false).unwrap().unwrap();
    assert!(matches!(event.channel_name, chat::ChannelName::Motd));
    assert_eq!(
        WorldOpcode::from(event.opcode),
        WorldOpcode::Unknown(0x024d)
    );
    assert_eq!(WorldOpcode::from(0x61b6), WorldOpcode::ZoneHandoff);
}

#[test]
fn unread_world_messages_report_each_opcode_and_length_without_logging_the_body() {
    let events = heard(|log| {
        let wire = servers::server_type(crate::client::ServerProtocol::Project1999).wire();
        for _ in 0..2 {
            unheard(wire, 0xffff, b"PRIVATE", log).unwrap();
        }
    });
    let lines: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::Diagnostic(line) => Some(line.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(lines.as_slice(), &["World gap: unread 0xffff (7 bytes)"; 2]);
    assert!(events
        .iter()
        .any(|event| matches!(event, ClientEvent::Gap(gap)
        if gap.stage == crate::client::GapStage::World && gap.opcode == 0xffff)));
}

/// Titanium's world stage against a synthetic `EQEmu` world on loopback.
mod phases {
    use super::*;
    use crate::client::{
        session::login::{tests::peer, Credentials},
        CancellationToken, ServerProtocol,
    };
    use std::{collections::BTreeMap, net::UdpSocket, sync::mpsc, thread};

    const MANIFEST: &[u8] = b"\x11\x00\x01example.s3d\0";

    /// Use the same synthetic measurements and record exactly which files
    /// the next login must read again.
    struct CheckedFiles {
        measurements: Assets,
        doubted: std::sync::Mutex<Vec<Vec<String>>>,
    }

    impl AssetSource for CheckedFiles {
        fn measure(
            &self,
            names: &[String],
            stop: &CancellationToken,
        ) -> Result<crate::assets::AssetJob> {
            self.measurements.measure(names, stop)
        }

        fn refused(&self, names: &[String]) -> Result<()> {
            self.doubted.lock().unwrap().push(names.to_vec());
            Ok(())
        }
    }

    fn checked_files() -> CheckedFiles {
        let assets: Assets = serde_json::from_str(
            r#"{"client":"test","files":{
                    "spells_us.txt":{"crc32":1234,"size":5678},
                    "example.s3d":{"crc32":4321,"size":8765}}}"#,
        )
        .unwrap();
        CheckedFiles {
            measurements: assets,
            doubted: std::sync::Mutex::default(),
        }
    }

    /// What the stage ended with, the diagnostics it gave, the messages it
    /// could not read and every message the client sent, in order.
    struct Ended {
        outcome: Result<Option<(String, u16)>, String>,
        diagnostics: Vec<String>,
        unreadable: Vec<u16>,
        warnings: Vec<Vec<String>>,
        doubted: Vec<Vec<String>>,
        sent: Vec<u16>,
    }

    impl Ended {
        fn unread(&self, opcode: u16) -> usize {
            let gap = format!("World gap: unread 0x{opcode:04x} ");
            self.diagnostics
                .iter()
                .filter(|line| line.starts_with(&gap))
                .count()
        }
    }

    /// The opcodes of the messages in the client's reliable packets, by
    /// sequence number: whole ones, and those cut into fragments.
    fn opcodes(packets: &BTreeMap<u16, Vec<u8>>) -> Vec<u16> {
        let mut opcodes = Vec::new();
        let mut owed = 0;
        for packet in packets.values() {
            let body = &packet[4..packet.len() - 2];
            if packet[1] == 9 {
                opcodes.push(u16::from_le_bytes([body[0], body[1]]));
            } else if owed == 0 {
                let length = u32::from_be_bytes(body[..4].try_into().unwrap()) as usize;
                opcodes.push(u16::from_le_bytes([body[4], body[5]]));
                owed = length - (body.len() - 4);
            } else {
                owed -= body.len();
            }
        }
        opcodes
    }

    /// Runs the stage for the character "Tester" while the world sends
    /// `messages`, in order and at once.
    fn run(zoning: bool, messages: &[(u16, &[u8])]) -> Ended {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let server = socket.local_addr().unwrap();
        let (done, result) = mpsc::channel();
        thread::spawn(move || {
            let config = ClientConfig::for_protocol(
                ServerProtocol::EqEmu,
                "ACCOUNT",
                "PASSWORD",
                "Example Up",
                "Tester",
            );
            let identity = ClientIdentity::new("example-device", "example-user");
            let credentials = Credentials {
                account: "12345".into(),
                key: *b"EXAMPLEKEY",
            };
            let stop = CancellationToken::default();
            let context = CharacterSession {
                config: config.clone(),
                identity: &identity,
                credentials: &credentials,
                stop: &stop,
                duration: None,
                commands: None,
                sysinfo_reported_at: std::cell::Cell::new(0),
                answer_list_polls: std::cell::Cell::new(false),
                player_trade: std::rc::Rc::default(),
                server_filters: std::cell::RefCell::default(),
                riding: std::sync::Arc::default(),
                guild_roster: crate::client::session::guilds::RosterTransfer::default(),
                chat: std::sync::Arc::default(),
                chat_pace: std::sync::Arc::default(),
                world_ruleset: std::cell::Cell::new(None),
                spell_scribe_selector: std::cell::Cell::new(None),
                meditation: std::rc::Rc::default(),
            };
            let assets = checked_files();
            let mut diagnostics = Vec::new();
            let mut unreadable = Vec::new();
            let mut warnings = Vec::new();
            let mut handler = |event| {
                match event {
                    ClientEvent::Diagnostic(message) => diagnostics.push(message),
                    ClientEvent::FilesOutdated { files } => warnings.push(files),
                    ClientEvent::Gap(gap) if matches!(gap.kind, GapKind::Unreadable { .. }) => {
                        unreadable.push(gap.opcode);
                    }
                    _ => (),
                }
                Ok(())
            };
            let mut log = Events::new(&config, &mut handler);
            let outcome = titanium_at(&context, &assets, server, (false, zoning), &mut log)
                .map(|zone| zone.map(|zone| (zone.host, zone.port)))
                .map_err(|error| error.to_string());
            drop(log);
            done.send(Ended {
                outcome,
                diagnostics,
                unreadable,
                warnings,
                doubted: assets.doubted.into_inner().unwrap(),
                sent: Vec::new(),
            })
            .unwrap();
        });
        let (address, _) = peer::negotiate(&socket);
        for (sequence, (opcode, body)) in (0..).zip(messages) {
            socket
                .send_to(&peer::application(sequence, *opcode, body), address)
                .unwrap();
        }
        let mut packets = BTreeMap::new();
        let mut ended = loop {
            let (packet, _) = peer::receive(&socket);
            match packet[1] {
                9 | 13 => {
                    let sequence = [packet[2], packet[3]];
                    packets.insert(u16::from_be_bytes(sequence), packet);
                    // Everything up to here arrived.
                    let through = (0..=u16::MAX)
                        .take_while(|next| packets.contains_key(next))
                        .last();
                    if let Some(through) = through {
                        socket.send_to(&acknowledgement(through), address).unwrap();
                    }
                }
                5 => break result.recv_timeout(Duration::from_secs(3)).unwrap(),
                _ => (),
            }
        };
        ended.sent = opcodes(&packets);
        ended
    }

    fn acknowledgement(sequence: u16) -> Vec<u8> {
        let mut packet = vec![0, 21];
        packet.extend(sequence.to_be_bytes());
        let mut crc = crc32fast::Hasher::new();
        crc.update(&1234u32.to_le_bytes());
        crc.update(&packet);
        packet.extend(&crc.finalize().to_be_bytes()[2..]);
        packet
    }

    /// A Titanium list of one character, named Tester.
    fn list() -> Vec<u8> {
        let mut body = vec![0; 1704];
        body[1024..1030].copy_from_slice(b"Tester");
        body
    }

    fn handoff() -> Vec<u8> {
        let mut body = vec![0; 130];
        body[..9].copy_from_slice(b"127.0.0.1");
        body[128..].copy_from_slice(&7000_u16.to_le_bytes());
        body
    }

    #[test]
    fn a_login_answers_each_world_message_once_and_in_order() {
        let ended = run(
            false,
            &[
                // Too early: no file was answered for yet.
                (0x1251, &[0]),
                (0x52a4, MANIFEST),
                (0x52a4, MANIFEST),
                (0x3c25, &[0; 8]),
                (0x1251, &[0]),
                (0x1251, &[0]),
                (0x52a4, &[]),
                (0x52a4, MANIFEST),
                (0x4513, &list()),
                (0x52a4, &[]),
                (0x61b6, &handoff()),
            ],
        );
        assert_eq!(ended.outcome, Ok(Some(("127.0.0.1".into(), 7000))));
        assert_eq!(
            ended.sent[1..],
            [0x5072, 0x1251, 0x7752, 0x5e99, 0x7cba, 0x509d]
        );
        assert_eq!(ended.unread(0x1251), 2);
        assert_eq!(ended.unread(0x3c25), 1);
        assert_eq!(ended.unread(0x52a4), 4);
    }

    #[test]
    fn a_list_before_the_file_notice_is_kept_for_it() {
        let list = list();
        let handoff = handoff();
        let ended = run(false, &[(0x4513, &list), (0x52a4, &[]), (0x61b6, &handoff)]);
        assert_eq!(ended.outcome, Ok(Some(("127.0.0.1".into(), 7000))));
        assert_eq!(ended.sent[1..], [0x7752, 0x5e99, 0x7cba, 0x509d]);
        assert_eq!(ended.unread(0x4513), 0);
        // A world that checks files sends its list again when asked, and
        // that one alone is entered from.
        let ended = run(
            false,
            &[
                (0x4513, &[]),
                (0x52a4, MANIFEST),
                (0x1251, &[0]),
                (0x4513, &list),
                (0x61b6, &handoff),
            ],
        );
        assert_eq!(ended.outcome, Ok(Some(("127.0.0.1".into(), 7000))));
        assert_eq!(
            ended.sent[1..],
            [0x5072, 0x1251, 0x7752, 0x5e99, 0x7cba, 0x509d]
        );
    }

    #[test]
    fn an_unreadable_communication_does_not_end_the_login() {
        let ended = run(
            false,
            &[
                // Too short for a channel message.
                (0x1004, &[0; 4]),
                (0x4513, &list()),
                (0x52a4, &[]),
                (0x61b6, &handoff()),
            ],
        );
        assert_eq!(ended.outcome, Ok(Some(("127.0.0.1".into(), 7000))));
        assert_eq!(ended.unreadable, [0x1004]);
    }

    #[test]
    fn between_zones_a_repeated_file_notice_enters_once() {
        let ended = run(
            true,
            &[
                (0x3c25, &[0; 8]),
                (0x3c25, &[0; 8]),
                (0x52a4, &[]),
                (0x52a4, &[]),
                (0x52a4, MANIFEST),
                (0x61b6, &handoff()),
            ],
        );
        assert_eq!(ended.outcome, Ok(Some(("127.0.0.1".into(), 7000))));
        assert_eq!(ended.sent[1..], [0x7cba, 0x509d]);
        assert_eq!(ended.unread(0x3c25), 1);
        assert_eq!(ended.unread(0x52a4), 2);
    }

    #[test]
    fn a_file_warning_goes_on_to_the_characters() {
        let ended = run(
            false,
            &[
                (0x52a4, MANIFEST),
                (0x1251, &[0, 0x11, 0]),
                (0x4513, &list()),
                (0x61b6, &handoff()),
            ],
        );
        assert_eq!(ended.outcome, Ok(Some(("127.0.0.1".into(), 7000))));
        assert!(ended
            .diagnostics
            .iter()
            .any(|line| line.ends_with("don't match its own: example.s3d")));
        assert!(ended
            .diagnostics
            .iter()
            .any(|line| line == "The world's acceptance was 001100"));
        let ended = run(false, &[(0x52a4, MANIFEST), (0x1251, &[1, 0x11, 0])]);
        assert_eq!(
            ended.outcome,
            Err("world client validation returned 011100: these game files don't match the server's: example.s3d".into())
        );
    }

    fn through_file_answer(body: &[u8]) -> Ended {
        let ended = run(
            false,
            &[
                (0x52a4, b"\x11\x00\x09example.s3d\0"),
                (0x1251, body),
                (0x4513, &list()),
                (0x61b6, &handoff()),
            ],
        );
        assert_eq!(ended.outcome, Ok(Some(("127.0.0.1".into(), 7000))));
        assert_eq!(
            ended.sent[1..],
            [0x5072, 0x1251, 0x7752, 0x5e99, 0x7cba, 0x509d]
        );
        ended
    }

    #[test]
    fn the_world_can_accept_even_when_it_names_a_required_file() {
        let plain = through_file_answer(&[0]);
        assert_eq!(plain.warnings, [] as [Vec<String>; 0]);
        assert_eq!(plain.doubted, [] as [Vec<String>; 0]);
        let named = through_file_answer(&[0, 0x11, 0]);
        assert_eq!(named.warnings, [["example.s3d"]]);
        assert_eq!(named.doubted, named.warnings);
    }

    #[test]
    fn a_warning_names_only_the_files_to_read_again() {
        for status in [2, 255] {
            let ended = through_file_answer(&[status, 0x11, 0]);
            assert_eq!(ended.warnings, [["example.s3d"]]);
            assert_eq!(ended.doubted, ended.warnings);
        }
    }

    #[test]
    fn a_warning_without_a_known_file_doubts_every_operand() {
        for status in [2, 255] {
            for answer in [&[status][..], &[status, 0xff, 0xff]] {
                let ended = through_file_answer(answer);
                assert_eq!(ended.warnings, [Vec::<String>::new()]);
                assert_eq!(ended.doubted, [["example.s3d", "spells_us.txt"]]);
                assert!(ended
                    .diagnostics
                    .iter()
                    .any(|line| line == "The world says some game files don't match its own"));
            }
        }
    }

    #[test]
    fn warnings_only_advance_the_world_when_an_answer_is_due() {
        let ended = run(
            false,
            &[
                (0x1251, &[2]),
                (0x52a4, MANIFEST),
                (0x1251, &[0]),
                (0x1251, &[255, 0x11, 0]),
                (0x4513, &list()),
                (0x1251, &[2]),
                (0x61b6, &handoff()),
            ],
        );
        assert_eq!(ended.outcome, Ok(Some(("127.0.0.1".into(), 7000))));
        assert_eq!(
            ended.sent[1..],
            [0x5072, 0x1251, 0x7752, 0x5e99, 0x7cba, 0x509d]
        );
        assert_eq!(ended.warnings, [vec![], vec!["example.s3d"], vec![]]);
        assert_eq!(
            ended.doubted,
            [vec!["example.s3d"], vec!["example.s3d", "spells_us.txt"]]
        );
    }

    #[test]
    fn a_refused_validation_ends_the_attempt_in_any_phase() {
        for before in [
            &[][..],
            &[(0x52a4, MANIFEST)],
            &[(0x52a4, MANIFEST), (0x1251, &[0][..])],
        ] {
            let mut messages = before.to_vec();
            messages.push((0x1251, &[1]));
            let ended = run(false, &messages);
            assert_eq!(
                ended.outcome,
                Err("world client validation returned 01".into())
            );
        }
    }

    #[test]
    fn an_empty_or_negative_answer_ends_even_a_late_attempt() {
        let list = list();
        let steps = [
            (0x3c25, &[0; 8][..]),
            (0x52a4, MANIFEST),
            (0x1251, &[0]),
            (0x4513, &list),
        ];
        for phase in 0..=steps.len() {
            for refusal in [&[1][..], &[]] {
                let mut messages = steps[..phase].to_vec();
                messages.push((0x1251, refusal));
                let ended = run(false, &messages);
                assert_eq!(
                    ended.outcome,
                    Err(format!(
                        "world client validation returned {}",
                        hex::encode(refusal)
                    ))
                );
                assert_eq!(ended.warnings, [] as [Vec<String>; 0]);
                if phase >= 2 {
                    assert_eq!(ended.doubted, [["example.s3d", "spells_us.txt"]]);
                } else {
                    assert_eq!(ended.doubted, [] as [Vec<String>; 0]);
                }
            }
        }
    }

    #[test]
    fn a_refusal_after_an_unnamed_warning_still_doubts_all_the_files() {
        let ended = run(false, &[(0x52a4, MANIFEST), (0x1251, &[2]), (0x1251, &[1])]);
        assert_eq!(
            ended.outcome,
            Err("world client validation returned 01".into())
        );
        assert_eq!(ended.warnings, [Vec::<String>::new()]);
        assert_eq!(ended.doubted, [["example.s3d", "spells_us.txt"]; 2]);
    }
}
