//! What a packet nothing took leaves behind: each kind of drop goes through
//! the whole receive loop and must end as a gap record.
use super::*;
use crate::client::Gap;

/// The gaps one zone visit records, as (opcode, kind key, count), with
/// `before` arriving ahead of the zone's last experience report, which
/// admits the player, and `after` behind it.
fn gaps(protocol: ServerProtocol, before: &[(u16, Vec<u8>)], after: &[(u16, Vec<u8>)]) -> Vec<Gap> {
    let config = ClientConfig {
        protocol,
        ..config()
    };
    let identity = ClientIdentity::new("example-host", "example-user");
    let credentials = credentials();
    let stop = CancellationToken::default();
    let (_sender, commands) = mpsc::channel();
    let context = context(&config, &identity, &credentials, &stop, Some(&commands));
    let mut script = Script::titanium(1.0);
    let last = script.incoming.pop_back().unwrap();
    for (opcode, body) in before {
        script.packet(*opcode, body.clone());
    }
    script.incoming.push_back(last);
    for (opcode, body) in after {
        script.packet(*opcode, body.clone());
    }
    script.stop_when_drained = Some(stop.clone());
    let mut gaps = Vec::new();
    let mut handler = |event| {
        if let ClientEvent::Gap(gap) = event {
            gaps.push(*gap);
        }
        Ok(())
    };
    let mut log = Events::new(&config, &mut handler);
    log.begin_stage(crate::client::GapStage::Zone).unwrap();
    run_script(&context, &mut script, &mut log).unwrap();
    log.end_stage().unwrap();
    drop(log);
    gaps
}

/// The kinds of gap recorded for an opcode.
fn kinds(gaps: &[Gap], opcode: u16) -> Vec<String> {
    gaps.iter()
        .filter(|gap| gap.opcode == opcode)
        .map(|gap| gap.kind.key())
        .collect()
}

fn words(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

#[test]
fn a_p99_message_on_another_server_leaves_a_gap() {
    let found = gaps(
        ServerProtocol::EqEmu,
        &[],
        &[(0x1234, vec![0; 8]), (0x1253, vec![0; 5])],
    );
    for opcode in [0x1234, 0x1253] {
        assert_eq!(kinds(&found, opcode).len(), 1, "0x{opcode:04x}: {found:?}");
    }
}

#[test]
fn a_message_no_feature_of_the_server_type_hears_leaves_a_gap() {
    // P99 offers no task journal: an empty list of completed tasks.
    let found = gaps(ServerProtocol::Project1999, &[], &[(0x76a2, words(&[0]))]);
    assert_eq!(kinds(&found, 0x76a2).len(), 1, "{found:?}");
}

#[test]
fn a_handshake_message_after_the_handshake_leaves_a_gap() {
    let found = gaps(
        ServerProtocol::EqEmu,
        &[],
        &[
            (0x7213, vec![0; 385]),
            (0x0587, Vec::new()),
            (0x1252, Vec::new()),
        ],
    );
    for opcode in [0x7213, 0x0587, 0x1252] {
        assert_eq!(kinds(&found, opcode).len(), 1, "0x{opcode:04x}: {found:?}");
    }
}

#[test]
fn news_before_the_admission_that_no_feature_stages_leaves_a_gap() {
    // The guild name table, which only the world stage keeps.
    let names = vec![0; 96_064];
    let found = gaps(ServerProtocol::EqEmu, &[(0x6957, names.clone())], &[]);
    assert_eq!(kinds(&found, 0x6957).len(), 1, "{found:?}");
    // Once admitted, the host hears it.
    let found = gaps(ServerProtocol::EqEmu, &[], &[(0x6957, names)]);
    assert!(kinds(&found, 0x6957).is_empty(), "{found:?}");
}

#[test]
fn a_kind_the_decoder_passes_over_leaves_a_gap() {
    let mut picked = vec![0; 16];
    picked[12] = 0xff;
    let found = gaps(
        ServerProtocol::EqEmu,
        &[],
        &[(0x3397, words(&[0x6c, 0])), (0x2ad8, picked)],
    );
    assert_eq!(kinds(&found, 0x3397), ["unknown_kind:108"], "{found:?}");
    assert_eq!(kinds(&found, 0x2ad8).len(), 1, "{found:?}");
}

#[test]
fn an_answer_to_nothing_asked_leaves_a_gap() {
    // P99's guildmaster refusing the player, who asked for no training.
    let mut refusal = words(&[9, 7]);
    refusal.resize(448, 0);
    let found = gaps(ServerProtocol::Project1999, &[], &[(0x238f, refusal)]);
    assert_eq!(kinds(&found, 0x238f).len(), 1, "{found:?}");
}

#[test]
fn a_repeated_offer_the_player_was_asked_already_leaves_a_gap() {
    let mut body = vec![0; 228];
    body[4..6].copy_from_slice(&8u16.to_le_bytes());
    body[24..30].copy_from_slice(b"Tester");
    body[92..98].copy_from_slice(b"Helper");
    body[156..160].copy_from_slice(&392u32.to_le_bytes());
    body[160..173].copy_from_slice(b"Tester's body");
    let opcode = eq_network_game::resurrection::OFFER_OPCODE;
    let offer = (opcode, body);
    let once = gaps(
        ServerProtocol::Project1999,
        &[],
        std::slice::from_ref(&offer),
    );
    assert!(kinds(&once, opcode).is_empty(), "{once:?}");
    let twice = gaps(ServerProtocol::Project1999, &[], &[offer.clone(), offer]);
    assert_eq!(
        kinds(&twice, opcode),
        ["dropped:an offer already open, sent again"]
    );
    // The record keeps nothing of the names the offer carries.
    let gap = twice.iter().find(|gap| gap.opcode == opcode).unwrap();
    assert_eq!((gap.count, gap.sample.as_ref()), (1, None));
}

#[test]
fn what_the_zone_ordinarily_says_leaves_no_gap() {
    // Another spawn's removal, a leadership clear and an empty list of
    // completed tasks: each is heard, by the host or a
    // feature, so none is a gap, and no row says part of it is unread.
    let found = gaps(
        ServerProtocol::EqEmu,
        &[],
        &[
            (0x55bc, words(&[9])),
            (0x7416, Vec::new()),
            (0x76a2, words(&[0])),
        ],
    );
    for opcode in [0x55bc, 0x7416, 0x76a2] {
        assert!(
            kinds(&found, opcode).is_empty(),
            "0x{opcode:04x}: {found:?}"
        );
    }
}

#[test]
fn item_list_invalid_and_pre_admission_messages_are_recorded_as_gaps() {
    let op = eq_network_game::item_list::OPCODE;
    for packet in [vec![], vec![1, 7, 0, 0], vec![3, 0, 0, 0, 0]] {
        let recorded = gaps(ServerProtocol::Project1999, &[], &[(op, packet)]);
        assert_eq!(kinds(&recorded, op).len(), 1, "{recorded:?}");
    }
    let premature = gaps(ServerProtocol::Project1999, &[(op, vec![2])], &[]);
    assert_eq!(kinds(&premature, op).len(), 1, "{premature:?}");
    let offered = gaps(
        ServerProtocol::Project1999,
        &[],
        &[(op, vec![1, 7, 0, 0, 0, 255]), (op, vec![2])],
    );
    assert!(kinds(&offered, op).is_empty(), "{offered:?}");
}
