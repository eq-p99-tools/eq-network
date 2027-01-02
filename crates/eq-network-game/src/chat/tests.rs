use super::*;

#[test]
fn all_channel_ids_are_logged_including_unknown() {
    for channel in [0, 2, 3, 4, 5, 6, 7, 8, 11, 15, 22, 999] {
        let mut body = vec![0; 148];
        body[64..70].copy_from_slice(b"Trader");
        body[132..136].copy_from_slice(&u32::to_le_bytes(channel));
        body.extend_from_slice(b"hello\0");
        let event = parse(0x1004, &body, false).unwrap().unwrap();
        assert_eq!(event.channel, Some(channel));
        assert_eq!(event.sender.as_deref(), Some("Trader"));
        assert_eq!(event.message.as_ref().unwrap().text, "hello");
        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(json["text"], "hello");
        for field in [
            "payload_hex",
            "message",
            "message_hex",
            "item_links",
            "target",
        ] {
            assert!(json.get(field).is_none());
        }
        // A channel message always names its tongue and skill, as sent.
        assert_eq!(json["language"], 0);
        assert_eq!(json["language_skill"], 0);
    }
    assert!(parse(0xffff, &[], false).unwrap().is_none());
}

#[test]
fn a_tell_the_player_sent_comes_back_as_its_echo() {
    let mut body = vec![0; 148];
    body[..7].copy_from_slice(b"Example");
    body[64..72].copy_from_slice(b"Examplar");
    body[132..136].copy_from_slice(&u32::to_le_bytes(14));
    body.extend_from_slice(b"inc\0");
    let event = parse(0x1004, &body, false).unwrap().unwrap();
    assert_eq!(event.channel_name, ChannelName::TellEcho);
    assert_eq!(event.sender.as_deref(), Some("Examplar"));
    assert_eq!(event.target.as_deref(), Some("Example"));
    assert_eq!(
        serde_json::to_value(ChannelName::TellEcho).unwrap(),
        "tell_echo"
    );
    // TAKP echoes a tell on the same channel of the EQMac wire.
    let mut body = vec![0; MAC_CHANNEL_MESSAGE_HEADER];
    body[..7].copy_from_slice(b"Example");
    body[64..72].copy_from_slice(b"Examplar");
    body[130..132].copy_from_slice(&14u16.to_le_bytes());
    body.extend_from_slice(b"inc\0");
    let event = parse_for(GameDialect::EqMac, 0x0741, &body, false)
        .unwrap()
        .unwrap();
    assert_eq!(event.channel_name, ChannelName::TellEcho);
    assert_eq!(event.sender.as_deref(), Some("Examplar"));
    assert_eq!(event.target.as_deref(), Some("Example"));
}

#[test]
fn outbound_chat_matches_the_titanium_channel_message_layout() {
    let cases = [
        (OutboundChat::Guild("guild".into()), 0, None),
        (OutboundChat::Group("group".into()), 2, None),
        (OutboundChat::Shout("shout".into()), 3, None),
        (OutboundChat::Auction("auction".into()), 4, None),
        (OutboundChat::Ooc("ooc".into()), 5, None),
        (
            OutboundChat::Tell {
                recipient: "Recipient".into(),
                message: "tell".into(),
            },
            7,
            Some("Recipient"),
        ),
        (OutboundChat::Say("say".into()), 8, None),
        (OutboundChat::Raid("raid".into()), 15, None),
    ];

    for (message, channel, recipient) in cases {
        let expected_message = message.message().as_bytes().to_vec();
        let body = encode_outbound(&message, "ExampleCharacter").unwrap();
        assert_eq!(
            body.len(),
            TITANIUM_CHANNEL_MESSAGE_HEADER + expected_message.len() + 1
        );
        assert_eq!(text(&body[..64]), recipient.unwrap_or_default());
        assert_eq!(text(&body[64..128]), "ExampleCharacter");
        assert_eq!(word(&body, 128).unwrap(), 0);
        assert_eq!(word(&body, 132).unwrap(), channel);
        assert_eq!(&body[136..144], &[0; 8]);
        assert_eq!(word(&body, 144).unwrap(), 100);
        assert_eq!(
            &body[TITANIUM_CHANNEL_MESSAGE_HEADER..body.len() - 1],
            expected_message
        );
        assert_eq!(body.last(), Some(&0));
    }
}

#[test]
fn a_chosen_tongue_goes_in_the_language_and_skill_fields_of_both_layouts() {
    let elvish = Tongue {
        language: 3,
        skill: 47,
    };
    for message in [
        OutboundChat::Say("mae govannen".into()),
        OutboundChat::Group("mae govannen".into()),
        OutboundChat::Ooc("mae govannen".into()),
    ] {
        let body = encode_outbound_in(GameDialect::Titanium, &message, "Example", elvish).unwrap();
        assert_eq!(word(&body, 128).unwrap(), 3);
        assert_eq!(word(&body, 132).unwrap(), u32::from(message.channel()));
        assert_eq!(&body[136..144], &[0; 8]);
        assert_eq!(word(&body, 144).unwrap(), 47);
        let body = encode_outbound_in(GameDialect::EqMac, &message, "Example", elvish).unwrap();
        assert_eq!(half(&body, 128).unwrap(), 3);
        assert_eq!(half(&body, 130).unwrap(), message.channel());
        assert_eq!(half(&body, 132).unwrap(), 0);
        assert_eq!(half(&body, 134).unwrap(), 47);
    }
    // The common tongue is what the plain encoder writes.
    let say = OutboundChat::Say("hail".into());
    for dialect in [GameDialect::Titanium, GameDialect::EqMac] {
        assert_eq!(
            encode_outbound_in(dialect, &say, "Example", Tongue::COMMON).unwrap(),
            encode_outbound_for(dialect, &say, "Example").unwrap()
        );
    }
    // RoF2's is written in the feature build (`chat::rof2_tests`) and refused
    // without it.
    #[cfg(not(feature = "rof2"))]
    assert!(encode_outbound_in(GameDialect::Rof2, &say, "Example", elvish).is_err());
    #[cfg(feature = "rof2")]
    assert!(encode_outbound_in(GameDialect::Rof2, &say, "Example", elvish).is_ok());
}

#[test]
fn a_heard_channel_message_keeps_its_language_and_skill_as_sent() {
    let mut body = vec![0; TITANIUM_CHANNEL_MESSAGE_HEADER];
    body[64..70].copy_from_slice(b"Trader");
    body[128..132].copy_from_slice(&27u32.to_le_bytes());
    body[132..136].copy_from_slice(&8u32.to_le_bytes());
    body[144..148].copy_from_slice(&12u32.to_le_bytes());
    body.extend_from_slice(b"hello\0");
    let event = parse(0x1004, &body, false).unwrap().unwrap();
    assert_eq!(event.language, Some(27));
    assert_eq!(event.language_skill, Some(12));
    body[128..132].copy_from_slice(&300u32.to_le_bytes());
    body[144..148].copy_from_slice(&u32::MAX.to_le_bytes());
    let event = parse(0x1004, &body, false).unwrap().unwrap();
    assert_eq!(event.language, Some(u8::MAX));
    assert_eq!(event.language_skill, Some(u8::MAX));

    let mut body = vec![0; MAC_CHANNEL_MESSAGE_HEADER];
    body[64..70].copy_from_slice(b"Trader");
    body[128..130].copy_from_slice(&4u16.to_le_bytes());
    body[130..132].copy_from_slice(&2u16.to_le_bytes());
    body[134..136].copy_from_slice(&66u16.to_le_bytes());
    body.extend_from_slice(b"hello\0");
    let event = parse_for(GameDialect::EqMac, 0x0741, &body, false)
        .unwrap()
        .unwrap();
    assert_eq!(event.channel_name, ChannelName::Group);
    assert_eq!(event.language, Some(4));
    assert_eq!(event.language_skill, Some(66));
}

#[test]
fn the_player_speaks_only_a_tongue_the_profile_gives_them_skill_in() {
    let mut spawn = vec![0; 385];
    spawn[340..344].copy_from_slice(&7u32.to_le_bytes());
    spawn[0x57] = 100;
    let mut player = crate::world::titanium_player(&vec![0; 19592], &spawn, 256.0).unwrap();
    player.languages = Some(vec![100, 0, 0, 25]);
    let sober = Speaker::default();
    assert_eq!(Tongue::spoken(&player, 0, sober), Some(Tongue::COMMON));
    assert_eq!(
        Tongue::spoken(&player, 3, sober),
        Some(Tongue {
            language: 3,
            skill: 25
        })
    );
    assert_eq!(Tongue::spoken(&player, 1, sober), None);
    assert_eq!(Tongue::spoken(&player, 9, sober), None);
    player.languages = None;
    assert_eq!(Tongue::spoken(&player, 0, sober), None);
}

#[test]
fn a_spoken_tongue_is_worded_as_the_program_words_it() {
    let mut spawn = vec![0; 385];
    spawn[340..344].copy_from_slice(&7u32.to_le_bytes());
    let mut player = crate::world::titanium_player(&vec![0; 19592], &spawn, 256.0).unwrap();
    player.languages = Some(vec![100, 0, 0, 25]);
    let skill = |player: &crate::world::PlayerState, language, speaker| {
        Tongue::spoken(player, language, speaker).unwrap().skill()
    };
    let sober = Speaker::default();
    // Intoxication 9 takes 9 >> 2 = 2 off, language 0 included.
    player.intoxication = Some(9);
    assert_eq!(skill(&player, 3, sober), 23);
    assert_eq!(skill(&player, 0, sober), 98);
    // Never below 0.
    player.intoxication = Some(400);
    assert_eq!(skill(&player, 3, sober), 0);
    // The away reply takes none off.
    assert_eq!(Tongue::unslurred(&player, 3, false).unwrap().skill(), 25);
    assert_eq!(Tongue::unslurred(&player, 3, true).unwrap().skill(), 100);
    // A game master speaks at 100, or -1 under log-server word 0.
    let gm = Speaker {
        game_master: true,
        log_server_word_zero: false,
    };
    assert_eq!(skill(&player, 3, gm), 100);
    let gm_zero = Speaker {
        game_master: true,
        log_server_word_zero: true,
    };
    assert_eq!(skill(&player, 3, gm_zero), u32::MAX);
    // Word 0 alone changes nothing.
    let zero = Speaker {
        game_master: false,
        log_server_word_zero: true,
    };
    assert_eq!(skill(&player, 3, zero), 0);
    let say = OutboundChat::Say("hail".into());
    let tongue = Tongue::spoken(&player, 3, gm_zero).unwrap();
    let body = encode_outbound_in(GameDialect::Titanium, &say, "Example", tongue).unwrap();
    assert_eq!(word(&body, 144).unwrap(), u32::MAX);
    let body = encode_outbound_in(GameDialect::EqMac, &say, "Example", tongue).unwrap();
    assert_eq!(half(&body, 134).unwrap(), u16::MAX);
}

#[test]
fn outbound_chat_uses_titanium_percent_escaping() {
    let input = "95% & < > \" a  b Épée";
    let body = encode_outbound(&OutboundChat::Say(input.into()), "ExampleCharacter").unwrap();
    let wire_text = &body[TITANIUM_CHANNEL_MESSAGE_HEADER..body.len() - 1];
    assert_eq!(wire_text, b"95&PCT; & < > \" a  b \xC3\x89p\xC3\xA9e");
    assert_eq!(display_text(wire_text), input);

    let maximum = encode_outbound(
        &OutboundChat::Say("%".repeat(MAX_OUTBOUND_MESSAGE / b"&PCT;".len())),
        "ExampleCharacter",
    )
    .unwrap();
    assert_eq!(
        maximum.len(),
        TITANIUM_CHANNEL_MESSAGE_HEADER + MAX_OUTBOUND_MESSAGE + 1
    );
    assert!(encode_outbound(
        &OutboundChat::Say("%".repeat(MAX_OUTBOUND_MESSAGE / b"&PCT;".len() + 1)),
        "ExampleCharacter",
    )
    .is_err());
}

#[test]
fn quarm_channel_messages_use_the_eqmac_layout() {
    let mut body = vec![0; MAC_CHANNEL_MESSAGE_HEADER];
    body[..9].copy_from_slice(b"Recipient");
    body[64..70].copy_from_slice(b"Trader");
    body[128..130].copy_from_slice(&1u16.to_le_bytes());
    body[130..132].copy_from_slice(&4u16.to_le_bytes());
    body[134..136].copy_from_slice(&100u16.to_le_bytes());
    body.extend_from_slice(b"WTS \x121000042Bronze Sword\x12\0");

    let event = parse_for(GameDialect::EqMac, 0x0741, &body, false)
        .unwrap()
        .unwrap();
    assert_eq!(event.channel_name, ChannelName::Auction);
    assert_eq!(event.channel, Some(4));
    assert_eq!(event.sender.as_deref(), Some("Trader"));
    assert_eq!(event.target.as_deref(), Some("Recipient"));
    let message = event.message.unwrap();
    assert_eq!(message.text, "WTS Bronze Sword");
    assert_eq!(message.item_links.len(), 1);
    assert_eq!(message.item_links[0].body, "1000042");
    assert_eq!(message.item_links[0].item_id, 42);
}

#[test]
fn quarm_outbound_chat_keeps_percent_text_and_adds_the_eqmac_trailer() {
    let message = OutboundChat::Tell {
        recipient: "Recipient".into(),
        message: "95% ready".into(),
    };
    let body = encode_outbound_for(GameDialect::EqMac, &message, "ExampleCharacter").unwrap();
    assert_eq!(body.len(), MAC_CHANNEL_MESSAGE_HEADER + 9 + 5);
    assert_eq!(text(&body[..64]), "Recipient");
    assert_eq!(text(&body[64..128]), "ExampleCharacter");
    assert_eq!(half(&body, 128).unwrap(), 0);
    assert_eq!(half(&body, 130).unwrap(), 7);
    assert_eq!(half(&body, 132).unwrap(), 0);
    assert_eq!(half(&body, 134).unwrap(), 100);
    assert_eq!(
        &body[MAC_CHANNEL_MESSAGE_HEADER..MAC_CHANNEL_MESSAGE_HEADER + 9],
        b"95% ready"
    );
    assert_eq!(&body[body.len() - 5..], &[0; 5]);
    assert!(encode_outbound_for(
        GameDialect::EqMac,
        &OutboundChat::Say("x".repeat(MAX_MAC_OUTBOUND_MESSAGE + 1)),
        "ExampleCharacter"
    )
    .is_err());
}

#[test]
fn titanium_server_messages_keep_their_message_type() {
    // FormattedMessage: unknown, string id, type, then the arguments.
    let mut formatted = Vec::new();
    for word in [0u32, 1234, 289] {
        formatted.extend_from_slice(&word.to_le_bytes());
    }
    formatted.extend_from_slice(b"Sword\0\0");
    let event = parse_for(GameDialect::Titanium, 0x5a48, &formatted, false)
        .unwrap()
        .unwrap();
    assert_eq!(
        (event.string_id, event.message_type),
        (Some(1234), Some(289))
    );
    // SimpleMessage: string id, type, unknown.
    let mut simple = Vec::new();
    for word in [5678u32, 335, 0] {
        simple.extend_from_slice(&word.to_le_bytes());
    }
    let event = parse_for(GameDialect::Titanium, 0x673c, &simple, false)
        .unwrap()
        .unwrap();
    assert_eq!(
        (event.string_id, event.message_type),
        (Some(5678), Some(335))
    );
    // SpecialMesg: speak mode, journal mode, language, type, target,
    // then the sender, twelve bytes and the text.
    let mut special = vec![0, 0, 0];
    special.extend_from_slice(&256u32.to_le_bytes());
    special.extend_from_slice(&0u32.to_le_bytes());
    special.extend_from_slice(b"Synthetic sayer\0");
    special.extend_from_slice(&[0; 12]);
    special.extend_from_slice(b"Hello there\0");
    let event = parse_for(GameDialect::Titanium, 0x2372, &special, false)
        .unwrap()
        .unwrap();
    assert_eq!(event.message_type, Some(256));
    assert_eq!(event.sender.as_deref(), Some("Synthetic sayer"));
    assert_eq!(event.message.unwrap().text, "Hello there");
}

#[test]
fn titanium_special_messages_say_how_their_speaker_speaks() {
    let special = |header: [u8; 3], kind: u32, target: u32, sayer: &[u8], text: &[u8]| {
        let mut body = header.to_vec();
        body.extend_from_slice(&kind.to_le_bytes());
        body.extend_from_slice(&target.to_le_bytes());
        body.extend_from_slice(sayer);
        body.push(0);
        body.extend_from_slice(&[0; 12]);
        body.extend_from_slice(text);
        body.push(0);
        parse_for(GameDialect::Titanium, 0x2372, &body, false)
            .unwrap()
            .unwrap()
    };
    // A quest NPC's journalled say to the player who hailed it, in an
    // unusual tongue.
    let said = special([1, 2, 4], 10, 77, b"Quest giver", b"Welcome, traveler.");
    assert_eq!(
        (
            said.speak_mode,
            said.journal_mode,
            said.language,
            said.target_spawn_id,
            said.message_type
        ),
        (Some(SpeakMode::Say), Some(2), Some(4), Some(77), Some(10))
    );
    assert_eq!(said.sender.as_deref(), Some("Quest giver"));
    assert_eq!(said.message.unwrap().text, "Welcome, traveler.");
    // A plain server line names no speaker.
    let plain = special([0, 0, 0], 15, 0, b"", b"You feel refreshed.");
    assert_eq!(plain.speak_mode, Some(SpeakMode::Raw));
    assert_eq!(plain.sender, None);
    assert_eq!(plain.message.unwrap().text, "You feel refreshed.");
    // Every mode keeps its number, a new one too.
    assert_eq!(
        [0, 1, 2, 3, 4, 5, 9].map(SpeakMode::from_byte),
        [
            SpeakMode::Raw,
            SpeakMode::Say,
            SpeakMode::Shout,
            SpeakMode::EmoteAlt,
            SpeakMode::Emote,
            SpeakMode::Group,
            SpeakMode::Other(9)
        ]
    );
}

#[test]
fn quarm_communication_structs_use_eqmac_offsets() {
    let mut formatted = vec![0; 6];
    formatted[2..4].copy_from_slice(&1234u16.to_le_bytes());
    formatted.extend_from_slice(b"Sword\0Target\0\0");
    let event = parse_for(GameDialect::EqMac, 0x3642, &formatted, false)
        .unwrap()
        .unwrap();
    assert_eq!(event.string_id, Some(1234));
    assert_eq!(event.arguments.unwrap()[0].text, "Sword");
    // The type waits for a check on TAKP.
    assert_eq!(event.message_type, None);

    let mut special = 7u32.to_le_bytes().to_vec();
    special.extend_from_slice(b"System text\0");
    let event = parse_for(GameDialect::EqMac, 0x8041, &special, false)
        .unwrap()
        .unwrap();
    assert_eq!(event.message.unwrap().text, "System text");
    assert_eq!(event.sender, None);
    // Its header waits for a check on TAKP.
    assert_eq!(event.speak_mode, None);

    let mut motd = vec![0; 68];
    motd[..6].copy_from_slice(b"Leader");
    motd.extend_from_slice(b"Welcome\0");
    let event = parse_for(GameDialect::EqMac, 0x0442, &motd, false)
        .unwrap()
        .unwrap();
    assert_eq!(event.sender.as_deref(), Some("Leader"));
    assert_eq!(event.message.unwrap().text, "Welcome");
}

#[test]
fn colored_system_text_is_not_silently_dropped() {
    let mut body = 335_u32.to_le_bytes().to_vec();
    body.extend_from_slice(b"A synthetic notification.\0");
    let event = parse(0x0b2d, &body, false).unwrap().expect("colored text");
    assert_eq!(event.channel_name, ChannelName::System);
    assert_eq!(event.message_type, Some(335));
    assert_eq!(event.message.unwrap().text, "A synthetic notification.");
}

#[test]
fn colored_text_preserves_unknown_colors_and_item_links() {
    let mut body = u32::MAX.to_le_bytes().to_vec();
    body.extend_from_slice(b"Found \x12");
    body.extend_from_slice(&[b'0'; 45]);
    body.extend_from_slice(b"Test Item\x12\0");
    let event = parse(0x0b2d, &body, false).unwrap().unwrap();
    assert_eq!(event.message_type, Some(u32::MAX));
    let message = event.message.unwrap();
    assert_eq!(message.text, "Found Test Item");
    assert_eq!(message.item_links.len(), 1);
    assert!(message.message_hex.is_none());
    for length in 0..5 {
        assert!(parse(0x0b2d, &body[..length], false).is_err());
    }
    assert!(parse(0x0b2d, &body[..body.len() - 1], false).is_err());
    assert!(parse_for(GameDialect::EqMac, 0x0b2d, &body, false)
        .unwrap()
        .is_none());
    let empty = parse(0x0b2d, &[0; 5], false).unwrap().unwrap();
    assert_eq!(empty.message.unwrap().text, "");
}

#[test]
fn eqmac_world_and_spell_lines_read_as_system_text() {
    let eqmac = |opcode: u16, body: &[u8]| parse_for(GameDialect::EqMac, opcode, body, false);
    // The world's text for one player comes with no NUL, and ends at
    // one if it comes.
    let event = eqmac(0x1440, b"First line\nSecond line").unwrap().unwrap();
    assert_eq!(event.channel_name, ChannelName::System);
    assert_eq!((event.message_type, event.source_spawn_id), (None, None));
    assert_eq!(event.message.unwrap().text, "First line\nSecond line");
    let event = eqmac(0x1440, b"Ended\0").unwrap().unwrap();
    assert_eq!(event.message.unwrap().text, "Ended");
    let event = eqmac(0x1440, b"").unwrap().unwrap();
    assert_eq!(event.message.unwrap().text, "");

    // Another client's spell line: the spawn it is about, then the
    // text.
    let mut spell = 300_u16.to_le_bytes().to_vec();
    spell.extend_from_slice(b"A synthetic spell line.\0");
    let event = eqmac(0xd341, &spell).unwrap().unwrap();
    assert_eq!(event.channel_name, ChannelName::System);
    assert_eq!(
        (event.source_spawn_id, event.message_type),
        (Some(300), None)
    );
    assert_eq!(event.message.unwrap().text, "A synthetic spell line.");
    spell[..2].copy_from_slice(&[0, 0]);
    assert_eq!(
        eqmac(0xd341, &spell).unwrap().unwrap().source_spawn_id,
        None
    );
    for length in 0..3 {
        assert!(eqmac(0xd341, &spell[..length]).is_err());
    }

    // TAKP's spell line by string number: the caster, the string, then
    // the caster's name as its argument.
    let mut by_number = 300_u16.to_le_bytes().to_vec();
    by_number.extend_from_slice(&1234_u32.to_le_bytes());
    by_number.extend_from_slice(b"Caster\0");
    let event = eqmac(0x4142, &by_number).unwrap().unwrap();
    assert_eq!(event.channel_name, ChannelName::System);
    assert_eq!(
        (event.source_spawn_id, event.string_id, event.message_type),
        (Some(300), Some(1234), None)
    );
    let arguments = event.arguments.unwrap();
    assert_eq!(arguments.len(), 1);
    assert_eq!(arguments[0].text, "Caster");
    assert!(event.message.is_none());
    for length in 0..7 {
        assert!(eqmac(0x4142, &by_number[..length]).is_err());
    }
    assert!(eqmac(0x4142, &by_number[..by_number.len() - 1]).is_err());

    // Titanium reads none of them.
    for opcode in [0x1440, 0xd341, 0x4142] {
        assert!(parse(opcode, &by_number, false).unwrap().is_none());
    }
}

#[test]
fn eqmac_discipline_ready_is_a_line_and_other_interruptions_are_not() {
    let eqmac = |body: &[u8]| parse_for(GameDialect::EqMac, 0x3542, body, false);
    // Quarm's four bytes and TAKP's six: string 393 in the color sent.
    for body in [&[0x89, 0x01, 15, 0][..], &[0x89, 0x01, 15, 0, 0, 0]] {
        let event = eqmac(body).unwrap().unwrap();
        assert_eq!(event.channel_name, ChannelName::System);
        assert_eq!(
            (event.string_id, event.message_type, event.message.is_none()),
            (Some(393), Some(15), true)
        );
    }
    // A cast's interruption is the spells reader's, and a malformed
    // body is its to log.
    for body in [
        &[173, 0, 13, 0][..],
        &[173, 0, 13, 0, 0, 0],
        &[0x89, 0x01, 15, 0, 1, 0],
        &[0x89, 0x01, 15],
    ] {
        assert!(eqmac(body).unwrap().is_none());
    }
    // Titanium's 0x3542 is not this.
    assert!(parse(0x3542, &[0x89, 0x01, 15, 0], false)
        .unwrap()
        .is_none());
}

#[test]
fn outbound_chat_rejects_values_the_wire_or_server_cannot_represent() {
    for message in [
        OutboundChat::Say(String::new()),
        OutboundChat::Say("bad\0message".into()),
        OutboundChat::Say("x".repeat(MAX_OUTBOUND_MESSAGE + 1)),
        OutboundChat::Tell {
            recipient: String::new(),
            message: "hello".into(),
        },
        OutboundChat::Tell {
            recipient: "x".repeat(64),
            message: "hello".into(),
        },
    ] {
        assert!(encode_outbound(&message, "ExampleCharacter").is_err());
    }
    assert!(encode_outbound(&OutboundChat::Say("hello".into()), "x".repeat(64).as_str()).is_err());
}

#[test]
fn links_keep_their_body_and_wire_offsets() {
    let link = b"00002A0000000000000000000000000000000ABCDEF12";
    assert_eq!(link.len(), 45);
    let mut input = b"WTS \x12".to_vec();
    input.extend(link);
    input.extend_from_slice(b"Item\x12 \xff");
    let event = message(&input, false);
    assert_eq!(event.message, None);
    assert_eq!(event.message_hex, None);
    assert_eq!(event.text, "WTS Item �");
    assert_eq!(event.item_links[0].item_id, 42);
    assert_eq!(event.item_links[0].start, 4);
    assert_eq!(event.item_links[0].end, 55);
    assert_eq!(event.item_links[0].text_start, 4);
    assert_eq!(event.item_links[0].text_end, 8);
    assert_eq!(event.item_links[0].body, std::str::from_utf8(link).unwrap());
    let json = serde_json::to_value(&event).unwrap();
    for field in ["action_id", "hash", "augment_ids", "is_evolving"] {
        assert!(json["item_links"][0].get(field).is_none());
    }
    assert!(message(b"bad \x12short\x12", false).item_links.is_empty());
}

#[test]
fn stml_entities_decode_only_in_display_text() {
    let input = b"95&PCT; &AMP; &LT; &GT; &QUOT; a&NBSP;&nbsp;b &pct; &amp; &lt; &gt; &quot; &AMP;PCT; &AMP;&PCT; &apos; &#37; &PCT";
    let decoded = message(input, true);
    assert_eq!(
        decoded.text,
        "95% & < > \" a  b % & < > \" &PCT; &% &apos; &#37; &PCT"
    );
    assert_eq!(decoded.message.as_deref(), std::str::from_utf8(input).ok());
    assert_eq!(
        decoded.message_hex.as_deref(),
        Some(hex::encode(input).as_str())
    );
}

#[test]
fn percent_entities_preserve_link_wire_offsets_and_update_display_ranges() {
    let body = b"00002A0000000000000000000000000000000ABCDEF12";
    let mut input = "é&PCT; ".as_bytes().to_vec();
    for (label, suffix) in [
        (b"Sword&PCT;".as_slice(), b" &pct; ".as_slice()),
        ("Épée".as_bytes(), b" &PCT;".as_slice()),
    ] {
        input.push(0x12);
        input.extend(body);
        input.extend(label);
        input.push(0x12);
        input.extend(suffix);
    }

    let decoded = message(&input, true);
    assert_eq!(decoded.text, "é% Sword% % Épée %");
    assert_eq!(decoded.message.as_deref(), std::str::from_utf8(&input).ok());
    assert_eq!(
        decoded.message_hex.as_deref(),
        Some(hex::encode(&input).as_str())
    );
    assert_eq!(decoded.item_links.len(), 2);
    assert_eq!(decoded.item_links[0].text, "Sword%");
    assert_eq!(decoded.item_links[1].text, "Épée");
    for link in &decoded.item_links {
        assert_eq!(&decoded.text[link.text_start..link.text_end], link.text);
        assert_eq!(input[link.start], 0x12);
        assert_eq!(input[link.end - 1], 0x12);
        assert_eq!(link.body, std::str::from_utf8(body).unwrap());
    }
}

#[test]
fn display_ranges_address_decoded_text_with_unicode_and_replacement_characters() {
    let body = b"00002A0000000000000000000000000000000ABCDEF12";
    let mut input = "é 🗡 unlinked Item ".as_bytes().to_vec();
    input.push(0xff);
    for label in [b"Item".as_slice(), "Épée".as_bytes(), b"I\xfftem"] {
        input.push(b' ');
        input.push(0x12);
        input.extend(body);
        input.extend(label);
        input.push(0x12);
    }
    input.extend(b" end");
    let decoded = message(&input, false);
    assert_eq!(decoded.text, "é 🗡 unlinked Item � Item Épée I�tem end");
    assert_eq!(decoded.item_links.len(), 3);
    let mut previous_end = 0;
    for link in &decoded.item_links {
        assert_eq!(&decoded.text[link.text_start..link.text_end], link.text);
        assert!(link.text_start >= previous_end);
        assert_eq!(input[link.start], 0x12);
        assert_eq!(input[link.end - 1], 0x12);
        previous_end = link.text_end;
    }
    let json = serde_json::to_value(decoded).unwrap();
    assert!(json["item_links"][0]["text_start"].is_u64());
    assert!(json.get("message_hex").is_none());
}

#[test]
fn raw_mode_preserves_packet_and_message_bytes() {
    let mut body = vec![0; 148];
    body[64..70].copy_from_slice(b"Trader");
    body[132..136].copy_from_slice(&4_u32.to_le_bytes());
    body.extend_from_slice(b"hello\0");
    let event = parse(0x1004, &body, true).unwrap().unwrap();
    let message = event.message.as_ref().unwrap();
    assert_eq!(event.payload_hex, Some(hex::encode(&body)));
    assert_eq!(message.message.as_deref(), Some("hello"));
    assert_eq!(message.message_hex.as_deref(), Some("68656c6c6f"));
}
