//! A capture made here, byte by byte, read back into a session's packets
//! and cut into a scrubbed clip: compression, CRCs, a combined datagram out
//! of order, a fragmented packet and a corrupted datagram all on the way.

use eq_network_game::GameDialect;
use eq_network_replay::capture::{conversations, Conversation, Direction, Stage};
use eq_network_replay::clip::{Clip, ClipPacket};
use eq_network_replay::{decode, pcap, scrub};
use eq_network_transport::{crc::append_crc, fragment::build_fragments};

const KEY: u32 = 0x1234_5678;
const CLIENT: ([u8; 4], u16) = ([10, 0, 0, 2], 50_000);
const SERVER: ([u8; 4], u16) = ([10, 0, 0, 1], 7_000);

/// A session's datagram as a compressing server with two-byte CRCs sends it.
fn seal(packet: &[u8], compress: bool) -> Vec<u8> {
    let mut out = packet[..2].to_vec();
    if compress {
        out.push(0x5a);
        out.extend(miniz_oxide::deflate::compress_to_vec_zlib(&packet[2..], 6));
    } else {
        out.push(0xa5);
        out.extend_from_slice(&packet[2..]);
    }
    append_crc(&out, KEY, 2)
}

fn reliable(sequence: u16, opcode: u16, body: &[u8]) -> Vec<u8> {
    let mut packet = vec![0, 9];
    packet.extend_from_slice(&sequence.to_be_bytes());
    packet.extend_from_slice(&opcode.to_le_bytes());
    packet.extend_from_slice(body);
    packet
}

fn chat(sender: &str, text: &str) -> Vec<u8> {
    let mut body = vec![0; 148];
    body[64..64 + sender.len()].copy_from_slice(sender.as_bytes());
    body[132..136].copy_from_slice(&5u32.to_le_bytes());
    body.extend_from_slice(text.as_bytes());
    body.push(0);
    body
}

fn frame(from: ([u8; 4], u16), to: ([u8; 4], u16), payload: &[u8]) -> Vec<u8> {
    let mut frame = vec![0; 12];
    frame.extend_from_slice(&0x0800u16.to_be_bytes());
    let total = u16::try_from(20 + 8 + payload.len()).unwrap();
    frame.extend_from_slice(&[0x45, 0]);
    frame.extend_from_slice(&total.to_be_bytes());
    frame.extend_from_slice(&[0, 0, 0x40, 0, 64, 17, 0, 0]);
    frame.extend_from_slice(&from.0);
    frame.extend_from_slice(&to.0);
    frame.extend_from_slice(&from.1.to_be_bytes());
    frame.extend_from_slice(&to.1.to_be_bytes());
    frame.extend_from_slice(&u16::try_from(8 + payload.len()).unwrap().to_be_bytes());
    frame.extend_from_slice(&[0, 0]);
    frame.extend_from_slice(payload);
    frame
}

fn block(kind: u32, body: &[u8]) -> Vec<u8> {
    let mut padded = body.to_vec();
    padded.resize(body.len().next_multiple_of(4), 0);
    let length = u32::try_from(12 + padded.len()).unwrap();
    let mut out = kind.to_le_bytes().to_vec();
    out.extend_from_slice(&length.to_le_bytes());
    out.extend_from_slice(&padded);
    out.extend_from_slice(&length.to_le_bytes());
    out
}

/// A pcapng file of Ethernet frames, one per millisecond.
fn pcapng(frames: &[Vec<u8>]) -> Vec<u8> {
    let mut file = block(
        0x0a0d_0d0a,
        &[
            0x4d, 0x3c, 0x2b, 0x1a, 1, 0, 0, 0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        ],
    );
    file.extend(block(1, &[1, 0, 0, 0, 0, 0, 0, 0]));
    for (index, frame) in frames.iter().enumerate() {
        let stamp = 1_800_000_000_000_000u64 + 1000 * index as u64;
        let mut body = 0u32.to_le_bytes().to_vec();
        body.extend_from_slice(&u32::try_from(stamp >> 32).unwrap().to_le_bytes());
        body.extend_from_slice(&u32::try_from(stamp & 0xffff_ffff).unwrap().to_le_bytes());
        let length = u32::try_from(frame.len()).unwrap().to_le_bytes();
        body.extend_from_slice(&length);
        body.extend_from_slice(&length);
        body.extend_from_slice(frame);
        file.extend(block(6, &body));
    }
    file
}

/// The negotiation every capture here starts with: the client sends the
/// server's response back.
fn negotiation() -> Vec<Vec<u8>> {
    let mut request = vec![0, 1, 0, 0, 0, 2];
    request.extend_from_slice(&0xabcd_0001u32.to_be_bytes());
    request.extend_from_slice(&512u32.to_be_bytes());
    let mut response = vec![0, 2];
    response.extend_from_slice(&0xabcd_0001u32.to_be_bytes());
    response.extend_from_slice(&KEY.to_be_bytes());
    response.extend_from_slice(&[2, 1, 0]);
    response.extend_from_slice(&512u32.to_be_bytes());
    vec![
        frame(CLIENT, SERVER, &request),
        frame(SERVER, CLIENT, &response),
        frame(CLIENT, SERVER, &response),
    ]
}

fn capture() -> Vec<u8> {
    let said = chat("Examplar", "meet me at 192.168.1.20 tonight");
    let mut combined = vec![0, 3];
    // The combined datagram carries sequence 2 before sequence 1.
    for part in [
        reliable(2, 0x0920, &[7; 4]),
        reliable(1, 0x4444, b"Examplar\0"),
    ] {
        combined.push(u8::try_from(part.len()).unwrap());
        combined.extend(part);
    }
    let mut large = 0x5555u16.to_le_bytes().to_vec();
    large.extend((0..1500u32).map(|i| u8::try_from(i % 251).unwrap()));
    let fragments = build_fragments(&large, 3, 500).unwrap();
    let mut corrupt = seal(&reliable(9, 0x6666, &[1]), false);
    *corrupt.last_mut().unwrap() ^= 0xff;

    let mut frames = negotiation();
    frames.extend([
        frame(SERVER, CLIENT, &seal(&reliable(0, 0x1004, &said), true)),
        frame(SERVER, CLIENT, &seal(&combined, true)),
        frame(CLIENT, SERVER, &seal(&reliable(0, 0x372f, &[9; 8]), false)),
        frame(SERVER, CLIENT, &corrupt),
    ]);
    frames.extend(
        fragments
            .iter()
            .map(|f| frame(SERVER, CLIENT, &seal(f, false))),
    );
    pcapng(&frames)
}

#[test]
fn a_capture_reads_back_into_its_packets() {
    let datagrams = pcap::datagrams(&capture()).unwrap();
    assert!(datagrams.len() > 7, "{}", datagrams.len());
    let sessions = conversations(&datagrams);
    assert_eq!(sessions.len(), 1);
    let session = &sessions[0];
    assert_eq!(session.ended, None);
    assert_eq!(session.unreadable, 1, "the corrupted datagram");
    assert_eq!(session.stage(), Stage::Zone);
    let read: Vec<_> = session
        .packets
        .iter()
        .map(|p| (p.direction, p.opcode, p.body.len()))
        .collect();
    assert_eq!(
        read,
        [
            (Direction::Server, 0x1004, 148 + 32),
            (Direction::Server, 0x4444, 9),
            (Direction::Server, 0x0920, 4),
            (Direction::Client, 0x372f, 8),
            (Direction::Server, 0x5555, 1500),
        ]
    );
    assert_eq!(
        session.packets[4].body[1499],
        u8::try_from(1499 % 251).unwrap()
    );
}

/// The session a capture of these records from the server reads as.
fn session_of(records: &[Vec<u8>]) -> Conversation {
    let mut frames = negotiation();
    frames.extend(records.iter().map(|r| frame(SERVER, CLIENT, r)));
    conversations(&pcap::datagrams(&pcapng(&frames)).unwrap()).remove(0)
}

#[test]
fn datagrams_joined_into_one_record_are_read_one_by_one() {
    // One packet too long for a datagram, then a short one: equal datagrams
    // and a shorter last, as a capture joins them.
    let mut large = 0x5555u16.to_le_bytes().to_vec();
    large.extend((0..3000u32).map(|i| u8::try_from(i % 251).unwrap()));
    let mut datagrams: Vec<_> = build_fragments(&large, 0, 500)
        .unwrap()
        .iter()
        .map(|fragment| seal(fragment, false))
        .collect();
    let next = u16::try_from(datagrams.len()).unwrap();
    let after = seal(&reliable(next, 0x0920, &[7; 4]), false);

    let mut apart = datagrams.clone();
    apart.push(after.clone());
    let joined = [datagrams.concat(), after.clone()];
    let read = |session: &Conversation| {
        let packets = session.packets.iter();
        packets
            .map(|p| (p.opcode, p.body.clone()))
            .collect::<Vec<_>>()
    };
    let whole = session_of(&joined);
    assert_eq!((whole.missing(), &whole.ended), (None, &None));
    assert_eq!(whole.packets.len(), 2);
    assert_eq!(read(&whole), read(&session_of(&apart)));

    // One byte wrong anywhere in the record, and none of it is trusted.
    *datagrams[1].last_mut().unwrap() ^= 0xff;
    let damaged = session_of(&[datagrams.concat(), after]);
    assert_eq!((damaged.unreadable, damaged.held), (1, 1));
    assert_eq!(
        damaged.missing().as_deref(),
        Some("unreadable records: 1, packets unread behind a gap: 1")
    );
    assert_eq!(damaged.packets, []);
}

#[test]
fn a_cut_clip_loses_names_words_and_addresses() {
    let session = conversations(&pcap::datagrams(&capture()).unwrap()).remove(0);
    let start = session.packets[0].micros;
    let mut clip = Clip {
        label: "made/pipeline".into(),
        about: "Made by tests/capture_pipeline.rs, not captured: a player's chat, a combined datagram out of order, a fragmented packet.".into(),
        generation: GameDialect::Titanium,
        stage: Stage::Zone,
        source: "made byte by byte in tests/capture_pipeline.rs".into(),
        packets: session
            .packets
            .iter()
            .map(|p| ClipPacket {
                millis: (p.micros - start) / 1000,
                direction: p.direction,
                opcode: p.opcode,
                body: p.body.clone(),
            })
            .collect(),
    };
    let sizes: Vec<_> = clip.packets.iter().map(|p| p.body.len()).collect();
    let report = scrub::scrub(&mut clip, &[]).unwrap();
    assert_eq!(
        report.names.get("Examplar").map(String::as_str),
        Some("Aaaaaaaa")
    );
    assert_eq!(report.texts, 1);
    let text = clip.to_text();
    assert!(!text.contains(&hex_of("Examplar")));
    assert!(!text.contains(&hex_of("192.168")));
    assert!(!text.contains(&hex_of("tonight")));
    assert_eq!(
        clip.packets
            .iter()
            .map(|p| p.body.len())
            .collect::<Vec<_>>(),
        sizes
    );
    let reparsed = Clip::parse(&text).unwrap();
    assert_eq!(reparsed, clip);
    let replay = decode::replay(&reparsed);
    assert!(replay.contains("sender: Some(\"Aaaaaaaa\")"), "{replay}");
    assert!(replay.contains("lorem ipsum"), "{replay}");
    // The kept clip `made/pipeline` is this one, so the replay test reads a
    // clip even where no capture has been cut yet.
    let kept = eq_network_replay::clips_folder().join("titanium/made/pipeline.clip");
    if std::env::var_os("BLESS").is_some() {
        std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
        std::fs::write(&kept, &text).unwrap();
    }
    let kept = std::fs::read_to_string(&kept).unwrap_or_else(|e| panic!("{}: {e}", kept.display()));
    assert_eq!(
        kept.replace("\r\n", "\n"),
        text,
        "BLESS=1 rewrites the kept clip"
    );
}

fn hex_of(text: &str) -> String {
    hex::encode(text)
}
