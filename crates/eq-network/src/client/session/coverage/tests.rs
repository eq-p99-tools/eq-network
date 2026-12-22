use super::*;
use crate::client::{session::wire::Titanium, ClientConfig, ClientEvent};

/// Has `unheard` judge one packet, which something in the session took or not.
fn judge(unheard: &mut Unheard, opcode: u16, taken: bool, body: &[u8], log: &mut Events<'_>) {
    log.open_packet(opcode, None, body.len());
    if taken {
        log.take_packet();
    }
    unheard.tell(&Titanium, opcode, body, log).unwrap();
}

#[test]
fn every_listed_message_is_named_and_says_what_reads_it() {
    for (generation, table) in [
        ("Titanium", titanium as fn(u16) -> Option<ServerMessage>),
        ("EQMac", eqmac),
        #[cfg(feature = "rof2")]
        ("RoF2", rof2),
    ] {
        for opcode in 0..=u16::MAX {
            let Some(message) = table(opcode) else {
                continue;
            };
            let row = format!("{generation} 0x{opcode:04x}");
            assert!(!message.name.is_empty(), "{row}");
            match message.reading {
                Reading::Read(readers) => assert!(!readers.is_empty(), "{row}"),
                Reading::Partly(readers, parts) => {
                    assert!(!readers.is_empty() && !parts.is_empty(), "{row}");
                }
                Reading::Unread(_) => (),
            }
        }
    }
}

#[test]
fn spellscribe_profile_transition_counts_the_unread_body_once_without_a_sample() {
    use crate::client::{Gap, GapStage};
    let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "Tester");
    let mut gaps: Vec<Gap> = Vec::new();
    let mut handler = |event| {
        if let ClientEvent::Gap(gap) = event {
            gaps.push(*gap);
        }
        Ok(())
    };
    let mut log = Events::new(&config, &mut handler);
    log.begin_stage(GapStage::Zone).unwrap();
    let mut unheard = Unheard::new(Stage::Zone);
    let mut body = vec![0xab; 389];
    body[..4].copy_from_slice(&7_u32.to_le_bytes());
    let opcode = eq_network_game::spell_scribe::TITANIUM_PROFILE_TRANSITION_OPCODE;
    for _ in 0..2 {
        judge(&mut unheard, opcode, true, &body, &mut log);
    }
    log.end_stage().unwrap();
    drop(log);
    assert_eq!(gaps.iter().map(|gap| gap.count).sum::<u64>(), 1);
    assert!(gaps.iter().all(|gap| gap.opcode == opcode
        && gap.sample.is_none()
        && matches!(gap.kind, GapKind::PartlyRead { .. })));
}

#[test]
fn every_arrival_the_zone_leaves_unread_is_counted_as_a_gap_of_its_kind() {
    use crate::client::{Gap, GapStage};
    let find = |test: &dyn Fn(&ServerMessage) -> bool| {
        (0..=u16::MAX)
            .find(|&opcode| titanium(opcode).is_some_and(|message| test(&message)))
            .unwrap()
    };
    let planned = find(&|message| matches!(message.reading, Reading::Unread(Reason::Planned(_))));
    let needless = find(&|message| matches!(message.reading, Reading::Unread(Reason::Needless(_))));
    let partly = find(&|message| {
        !message.private
            && matches!(message.reading, Reading::Partly(readers, parts)
            if readers.iter().any(|reader| reader.at(Stage::Zone))
                && parts.iter().any(Part::is_gap))
    });
    let login_only = find(
        &|message| matches!(message.reading, Reading::Read(readers) if readers == [Reader::Login]),
    );
    let read = find(
        &|message| matches!(message.reading, Reading::Read(readers) if readers.contains(&Reader::Zone)),
    );
    let unlisted = (1..=u16::MAX)
        .find(|&opcode| titanium(opcode).is_none())
        .unwrap();
    let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "Tester");
    let mut gaps: Vec<Gap> = Vec::new();
    let mut handler = |event| {
        if let ClientEvent::Gap(gap) = event {
            gaps.push(*gap);
        }
        Ok(())
    };
    let mut log = Events::new(&config, &mut handler);
    log.begin_stage(GapStage::Zone).unwrap();
    let mut unheard = Unheard::new(Stage::Zone);
    // Each with whether something takes it, and the arrivals counted: every
    // arrival leaves the same parts unread, so one record says it all.
    let arriving = [
        (planned, false, 2),
        (needless, false, 2),
        (partly, true, 1),
        (login_only, false, 2),
        (read, true, 0),
        (unlisted, false, 2),
    ];
    for (opcode, taken, _) in arriving.iter().chain(&arriving) {
        judge(&mut unheard, *opcode, *taken, &[1, 2, 3], &mut log);
    }
    let unreadable = Message::Unreadable {
        part: eq_network_game::message::Part::World,
        error: "too short".into(),
    };
    let kept = unheard
        .sift(
            &Titanium,
            (0x497c, &[9]),
            vec![Message::UnknownKind(8), unreadable],
            &mut log,
        )
        .unwrap();
    assert!(matches!(kept[..], [Message::Unreadable { .. }]));
    log.end_stage().unwrap();
    drop(log);
    let first: Vec<_> = gaps
        .iter()
        .filter(|gap| gap.sample.is_some())
        .map(|gap| (gap.opcode, gap.kind.key()))
        .collect();
    assert_eq!(
        first,
        [
            (planned, "unread".to_owned()),
            (needless, "skipped".to_owned()),
            (partly, "partly_read".to_owned()),
            (login_only, "read_elsewhere".to_owned()),
            (unlisted, "unlisted".to_owned()),
            (0x497c, "unknown_kind:8".to_owned()),
            (
                0x497c,
                format!("unreadable:{}", eq_network_game::message::Part::World)
            ),
        ]
    );
    for (opcode, _, arrivals) in arriving {
        let counted: u64 = gaps
            .iter()
            .filter(|gap| gap.opcode == opcode)
            .map(|gap| gap.count)
            .sum();
        assert_eq!(counted, arrivals, "0x{opcode:04x}");
    }
    assert!(gaps.iter().filter(|gap| gap.sample.is_some()).all(
        |gap| gap.sample.as_deref() == Some(if gap.opcode == 0x497c { "09" } else { "010203" })
    ));
    assert!(gaps
        .iter()
        .all(|gap| gap.stage == GapStage::Zone && gap.server == ServerProtocol::Project1999));
    let parts = gaps.iter().find_map(|gap| match &gap.kind {
        GapKind::PartlyRead { parts } => Some(parts.clone()),
        _ => None,
    });
    assert!(parts.is_some_and(|parts| !parts.is_empty()));
}

/// Quarm sends an empty `OP_TradeReset` (0x1040) after the cancel echo
/// on an NPC's give window (Quarm fc75fcf `Handle_OP_CancelTrade`,
/// `Handle_OP_TradeRequest`), as TAKP's server does. Nothing reads it
/// yet: it is the planned gap, never an unreadable message or an error
/// (checklist 6.576).
#[test]
fn quarms_empty_trade_reset_is_the_planned_gap_never_an_error() {
    use crate::client::{session::wire::EqMac, Gap, GapStage};
    let wire: &dyn Wire = &EqMac;
    let messages = wire.messages(0x1040, &[], eq_network_game::inventory::ItemRules::Quarm);
    assert!(messages.is_empty(), "read as {messages:?}");
    let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "Tester");
    let mut gaps: Vec<Gap> = Vec::new();
    let mut handler = |event| {
        if let ClientEvent::Gap(gap) = event {
            gaps.push(*gap);
        }
        Ok(())
    };
    let mut log = Events::new(&config, &mut handler);
    log.begin_stage(GapStage::Zone).unwrap();
    let mut unheard = Unheard::new(Stage::Zone);
    unheard.tell(wire, 0x1040, &[], &mut log).unwrap();
    let kept = unheard
        .sift(wire, (0x1040, &[]), messages, &mut log)
        .unwrap();
    assert!(kept.is_empty());
    log.end_stage().unwrap();
    drop(log);
    assert_eq!(gaps.len(), 1);
    assert_eq!(
        (gaps[0].opcode, gaps[0].name, gaps[0].kind.key()),
        (0x1040, Some("OP_TradeReset"), "unread".to_owned())
    );
    assert!(matches!(
        &gaps[0].kind,
        GapKind::Unread { reason } if reason == "planned with EQMac's catch-up on exchanges"
    ));
}

#[test]
fn the_bazaars_and_traders_gaps_keep_no_sample() {
    use crate::client::{Gap, GapStage};
    let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "Tester");
    let mut gaps: Vec<Gap> = Vec::new();
    let mut handler = |event| {
        if let ClientEvent::Gap(gap) = event {
            gaps.push(*gap);
        }
        Ok(())
    };
    let mut log = Events::new(&config, &mut handler);
    log.begin_stage(GapStage::Zone).unwrap();
    let mut unheard = Unheard::new(Stage::Zone);
    // The trader messages, still planned; a trader's sign that could
    // not be read; and the search's unknown kind and unreadable rows.
    unheard
        .tell(&Titanium, 0x524e, &[1, 2, 3], &mut log)
        .unwrap();
    let sign = Message::Unreadable {
        part: eq_network_game::message::Part::World,
        error: "trader sign of another length".into(),
    };
    unheard
        .sift(&Titanium, (0x2844, &[1, 2, 3]), vec![sign], &mut log)
        .unwrap();
    let unreadable = Message::Unreadable {
        part: eq_network_game::message::Part::World,
        error: "bazaar results not whole rows".into(),
    };
    unheard
        .sift(
            &Titanium,
            (0x1ee9, &[7; 95]),
            vec![Message::UnknownKind(22), unreadable],
            &mut log,
        )
        .unwrap();
    // The search itself, read but for its needless part, is no gap.
    judge(&mut unheard, 0x1ee9, true, &[7; 96], &mut log);
    log.end_stage().unwrap();
    drop(log);
    let told: Vec<_> = gaps
        .iter()
        .map(|gap| (gap.opcode, gap.min_length, gap.sample.is_none()))
        .collect();
    assert_eq!(
        told,
        [
            (0x524e, 3, true),
            (0x2844, 3, true),
            (0x1ee9, 95, true),
            (0x1ee9, 95, true)
        ]
    );
}

#[test]
fn eqemus_stat_record_is_a_gap_with_its_length_and_the_programs_is_read() {
    use crate::client::{Gap, GapKind, GapStage};
    let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "Tester");
    let mut gaps: Vec<Gap> = Vec::new();
    let mut handler = |event| {
        if let ClientEvent::Gap(gap) = event {
            gaps.push(*gap);
        }
        Ok(())
    };
    let mut log = Events::new(&config, &mut handler);
    log.begin_stage(GapStage::Zone).unwrap();
    let mut unheard = Unheard::new(Stage::Zone);
    let program: Vec<u8> = [7u32, 1, 5]
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect();
    for body in [vec![0; 141], program] {
        let messages = eq_network_game::message::titanium(0x5b7b, &body);
        unheard
            .sift(&Titanium, (0x5b7b, &body), messages, &mut log)
            .unwrap();
        judge(&mut unheard, 0x5b7b, true, &body, &mut log);
    }
    log.end_stage().unwrap();
    drop(log);
    assert_eq!(gaps.len(), 1, "{gaps:?}");
    assert_eq!((gaps[0].opcode, gaps[0].min_length), (0x5b7b, 141));
    assert!(
        matches!(&gaps[0].kind, GapKind::Unreadable { error, .. } if error.contains("141-byte"))
    );
}

#[test]
fn the_login_tells_once_of_each_message_it_leaves_unread() {
    use crate::client::session::wire::EqMac;
    let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "Tester");
    let mut said = Vec::new();
    let mut handler = |event| {
        if let ClientEvent::Diagnostic(line) = event {
            said.push(line);
        }
        Ok(())
    };
    let mut log = Events::new(&config, &mut handler);
    let mut unheard = Unheard::new(Stage::Login);
    // The login server's ready message, which comes here only once the
    // exchange is past it; its banner, which answers what eq-network never
    // asks; a zone's position update; and an opcode no server is listed as
    // sending: each arriving twice.
    for opcode in [
        0x5900, 0x5200, 0xf340, 0x0001, 0x5900, 0x5200, 0xf340, 0x0001,
    ] {
        unheard.tell(&EqMac, opcode, &[0; 4], &mut log).unwrap();
    }
    drop(log);
    assert_eq!(
        said,
        [
            "Login sent OP_SessionReady (0x5900, 4 bytes), dropped: nothing in the session took it",
            "Login sent OP_ClientUpdate (0xf340, 4 bytes), left unread: the session reads \
                 it only after the login",
            "Login sent an unlisted message (0x0001, 4 bytes), left unread: no server is \
                 listed as sending it",
        ]
    );
}

/// A peer chooses the kinds it sends, so what is told of them is bounded.
#[test]
fn the_zone_tells_of_at_most_so_many_kinds() {
    let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "Tester");
    let mut said = 0;
    let mut handler = |event| {
        if matches!(event, ClientEvent::Diagnostic(_)) {
            said += 1;
        }
        Ok(())
    };
    let mut log = Events::new(&config, &mut handler);
    let mut unheard = Unheard::new(Stage::Zone);
    let kinds = 0..u32::try_from(MOST_KINDS + 100).unwrap();
    unheard
        .sift(
            &Titanium,
            (0x497c, &[]),
            kinds.map(Message::UnknownKind).collect(),
            &mut log,
        )
        .unwrap();
    assert_eq!(unheard.kinds.len(), MOST_KINDS);
    drop(log);
    assert_eq!(said, MOST_KINDS);
}

#[test]
fn the_zone_tells_once_of_each_kind_nothing_reads() {
    let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "Tester");
    let mut said = Vec::new();
    let mut handler = |event| {
        if let ClientEvent::Diagnostic(line) = event {
            said.push(line);
        }
        Ok(())
    };
    let mut log = Events::new(&config, &mut handler);
    let mut unheard = Unheard::new(Stage::Zone);
    // Two actions of kind 8, one of kind 30, and the spin, which is read.
    for kind in [8, 30, 8] {
        let kept = unheard
            .sift(
                &Titanium,
                (0x497c, &[]),
                vec![Message::UnknownKind(kind)],
                &mut log,
            )
            .unwrap();
        assert!(kept.is_empty());
    }
    let spun = vec![Message::Event(eq_network_game::world::WorldEvent::Spun)];
    let kept = unheard
        .sift(&Titanium, (0x497c, &[]), spun, &mut log)
        .unwrap();
    assert!(matches!(
        kept[..],
        [Message::Event(eq_network_game::world::WorldEvent::Spun)]
    ));
    drop(log);
    assert_eq!(
        said,
        [
            "Zone sent OP_Action (0x497c) of kind 8, left unread: nothing reads that \
                 kind",
            "Zone sent OP_Action (0x497c) of kind 30, left unread: nothing reads that \
                 kind",
        ]
    );
}

#[test]
fn empty_3464_is_counted_quietly_without_training_news() {
    use crate::client::{Gap, GapKind, GapStage};
    let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "Tester");
    let mut gaps: Vec<Gap> = Vec::new();
    let mut diagnostics = Vec::new();
    let mut handler = |event| {
        if let ClientEvent::Gap(gap) = event {
            gaps.push(*gap);
        } else if let ClientEvent::Diagnostic(line) = event {
            diagnostics.push(line);
        }
        Ok(())
    };
    let mut log = Events::new(&config, &mut handler);
    log.begin_stage(GapStage::Zone).unwrap();
    let mut unheard = Unheard::new(Stage::Zone);
    for _ in 0..2 {
        unheard.tell(&Titanium, 0x3464, &[], &mut log).unwrap();
        let decoded = eq_network_game::message::titanium(0x3464, &[]);
        let kept = unheard
            .sift(&Titanium, (0x3464, &[]), decoded, &mut log)
            .unwrap();
        assert!(
            matches!(kept.as_slice(), []),
            "no training or other state news"
        );
    }
    log.end_stage().unwrap();
    drop(log);
    assert_eq!(gaps.iter().map(|gap| gap.count).sum::<u64>(), 2);
    assert!(gaps.iter().all(|gap| gap.opcode == 0x3464
        && gap.min_length == 0
        && gap.max_length == 0
        && matches!(gap.kind, GapKind::Skipped { .. })));
    assert_eq!(diagnostics, Vec::<String>::new());
}

#[test]
fn the_zone_tells_once_of_each_message_it_leaves_unread() {
    let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "Tester");
    let mut said = Vec::new();
    let mut handler = |event| {
        if let ClientEvent::Diagnostic(line) = event {
            said.push(line);
        }
        Ok(())
    };
    let mut log = Events::new(&config, &mut handler);
    let mut unheard = Unheard::new(Stage::Zone);
    // A position, read; an adventure merchant's sale, left unread; the
    // character list, read only from the world; an opcode no server is
    // listed as sending; and the empty AA stats, which carry nothing:
    // each arriving twice.
    for opcode in [
        0x14cb, 0x0097, 0x4513, 0x0001, 0x5996, 0x14cb, 0x0097, 0x4513, 0x0001, 0x5996,
    ] {
        judge(&mut unheard, opcode, opcode == 0x14cb, &[0; 8], &mut log);
    }
    drop(log);
    assert_eq!(
        said,
        [
            "Zone sent OP_AdventureMerchantSell (0x0097, 8 bytes), left unread: planned \
                 with later and rarely used systems",
            "Zone sent OP_SendCharInfo (0x4513, 8 bytes), left unread: the session reads \
                 it only before the zone",
            "Zone sent an unlisted message (0x0001, 8 bytes), left unread: no server is \
                 listed as sending it",
        ]
    );
}

#[test]
fn the_zone_tells_once_of_an_unmapped_message_with_a_body_and_never_of_an_empty_one() {
    let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "Tester");
    let mut said = Vec::new();
    let mut handler = |event| {
        if let ClientEvent::Diagnostic(line) = event {
            said.push(line);
        }
        Ok(())
    };
    let mut log = Events::new(&config, &mut handler);
    let mut unheard = Unheard::new(Stage::Zone);
    // The empty OP_FinishWindow pair after a container closes, then an
    // unmapped message with a body, twice, then the pair again.
    for length in [0, 0, 5, 5, 0, 0] {
        unheard
            .tell(&Titanium, 0x0000, &vec![0; length], &mut log)
            .unwrap();
    }
    drop(log);
    assert_eq!(
        said,
        [
            "Zone sent an unmapped message (0x0000, 5 bytes), left unread: EQEmu sends each \
              message the client has no opcode for under 0"
        ]
    );
}

/// The world stage explains what it left as every other stage does: a
/// message it reads that it took nothing of was dropped, and one only
/// another stage reads came to the wrong place.
#[test]
fn a_world_message_the_world_took_nothing_of_was_dropped() {
    let at_world = |reader| {
        (0..=u16::MAX)
            .find(|opcode| {
                titanium(*opcode).is_some_and(
                    |message| matches!(message.reading, Reading::Read(readers) if readers == [reader]),
                )
            })
            .map(|opcode| world_gap(&Titanium, opcode, 4).1)
    };
    assert_eq!(
        at_world(Reader::World),
        Some(GapKind::Dropped {
            reason: NOTHING_TOOK_IT.to_owned()
        })
    );
    assert_eq!(at_world(Reader::Zone), Some(GapKind::ReadElsewhere));
}
