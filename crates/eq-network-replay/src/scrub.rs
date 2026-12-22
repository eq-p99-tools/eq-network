//! Taking people out of a clip before it is kept: every player's name
//! becomes a made-up name of the same length, what players say becomes
//! filler of the same length, and network addresses become loopback, so
//! every field keeps its size and the decoders read the same layout.

use crate::capture::{Direction, Stage};
use crate::clip::{generation_word, Clip, ClipPacket};
use anyhow::{bail, ensure, Context, Result};
use eq_network_game::guild::MOTD_REPLY_OPCODE;
use eq_network_game::spells::TITANIUM_FORMATTED_OPCODE;
use eq_network_game::{characters, chat, world, zoning, GameDialect};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

/// What the scrub changed and what it leaves for a person to check.
#[derive(Debug, Default)]
pub struct Report {
    /// Each name replaced, with its stand-in.
    pub names: BTreeMap<String, String>,
    /// How many player chat texts were replaced with filler.
    pub texts: usize,
    /// How many dotted network addresses were replaced.
    pub addresses: usize,
    /// How many item instance serial numbers were zeroed.
    pub serials: usize,
    /// How many checksums of a client's save or a player profile were zeroed.
    pub checksums: usize,
    /// Words of four or more letters, starting with a capital, still in the
    /// clip's bodies: NPC and zone names, mostly, but a person reads them
    /// before the clip is kept.
    pub words: BTreeSet<String>,
}

/// The Titanium player profile, sent as a character enters a zone.
const PROFILE_OPCODE: u16 = 0x75df;
/// A player's or the server's Titanium chat line.
const CHAT_OPCODE: u16 = 0x1004;
/// The Titanium packets that carry spawn records: a new spawn, the zone's
/// spawns, and the server's answer to a zone entry, the player's own.
const SPAWN_OPCODES: [u16; 3] = [0x1860, 0x2e78, ZONE_ENTRY_OPCODE];
/// The size of a Titanium spawn record.
const SPAWN_LENGTH: usize = 385;
const ZONE_ENTRY_OPCODE: u16 = 0x7213;
const ENTER_WORLD_OPCODE: u16 = 0x7cba;

/// The Titanium client packets a clip takes besides chat, each with its one
/// length. The first three carry a name, which [`name_fields`] finds. The others
/// carry none: they are numbers, once [`unwanted`] has cleared the two saves.
/// Nothing would notice a name in a packet that isn't here, so it stops the
/// scrub. Before adding one, check its whole layout, and give the bytes nobody
/// can account for to [`unwanted`]: the program sends leftover memory in some.
const CLIENT_PACKETS: [(u16, usize); 12] = [
    (ZONE_ENTRY_OPCODE, 68),
    (ENTER_WORLD_OPCODE, 72),
    (zoning::CHANGE_OPCODE, 88),
    (TRADE_ACCEPT_OPCODE, 8),
    (0x14cb, 36), // a movement report
    (zoning::SAVE_ON_ZONE_OPCODE, 192),
    (zoning::EVENT_SAVE_OPCODE, 192),
    (TRAINER_OPCODE, 448),
    (0x372f, 8),  // asking for a trade
    (0x420f, 12), // moving an item
    (0x45f9, 16), // opening a shop
    (0x55bc, 4),  // deleting a spawn
];
const TRADE_ACCEPT_OPCODE: u16 = 0x0065;
/// Asking a guildmaster for their skills.
const TRAINER_OPCODE: u16 = 0x238f;

/// Whether the scrub knows where a generation's packets at a stage carry
/// player names. Only such a clip can be cut: for any other, the names in
/// its spawns and character lists would stay in it unnoticed.
const fn knows_names(generation: GameDialect, stage: Stage) -> bool {
    match (generation, stage) {
        (GameDialect::Titanium, Stage::Zone | Stage::World) => true,
        (GameDialect::Titanium, Stage::Login)
        | (GameDialect::EqMac | GameDialect::Rof2, Stage::Login | Stage::World | Stage::Zone) => {
            false
        }
    }
}

/// Scrubs a clip in place. `names` are names to replace besides the
/// players the clip's own packets show: spawns, the character list and
/// chat senders.
///
/// # Errors
/// Returns an error, with the clip unchanged, when the scrub does not know
/// the names of the clip's generation and stage, when a packet that carries
/// names does not read, or when it does not know whether one of the client's
/// carries any.
pub fn scrub(clip: &mut Clip, names: &[String]) -> Result<Report> {
    ensure!(
        knows_names(clip.generation, clip.stage),
        "the scrub does not know where {} {} packets carry player names, so \
         such a clip can't be made safe to keep",
        generation_word(clip.generation),
        clip.stage.word()
    );
    let mut report = Report::default();
    let mut players: BTreeSet<String> = names.iter().cloned().collect();
    let mut npcs = BTreeSet::new();
    for (index, packet) in clip.packets.iter().enumerate() {
        ensure!(
            packet.direction == Direction::Server
                || packet.opcode == CHAT_OPCODE
                || CLIENT_PACKETS.contains(&(packet.opcode, packet.body.len())),
            "packet {index} of the clip ({:#06x}, {} bytes) is the client's, and the scrub does \
             not know whether it carries a name: cut with --server-only, or teach the scrub that \
             packet",
            packet.opcode,
            packet.body.len()
        );
        collect(packet, &mut players, &mut npcs).with_context(|| {
            format!(
                "packet {index} of the clip ({:#06x}) carries player names but does not read",
                packet.opcode
            )
        })?;
    }
    // Chat senders who are not NPCs the clip saw are players too.
    let mut texts = Vec::new();
    for (index, packet) in clip.packets.iter().enumerate() {
        let event = chat::parse_for(clip.generation, packet.opcode, &packet.body, true)
            .with_context(|| {
                format!(
                    "packet {index} of the clip ({:#06x}) carries what someone said but does \
                     not read",
                    packet.opcode
                )
            })?;
        if let Some(event) = event {
            let sender = event.sender.clone().unwrap_or_default();
            // The client need not fill in the sender: it is the player. An
            // emote names its player in its text, and a guild's message of
            // the day need not name who set it.
            let said_by_player = packet.direction == Direction::Client
                || [EMOTE_OPCODE, GUILD_MOTD_OPCODE, MOTD_REPLY_OPCODE].contains(&packet.opcode)
                || (!sender.is_empty() && !npcs.contains(&sender));
            if said_by_player {
                players.insert(sender);
                if let Some(target) = event.target.clone().filter(|t| !npcs.contains(t)) {
                    players.insert(target);
                }
                // The text's own bytes, which need not be ASCII or UTF-8.
                let text = event
                    .message
                    .and_then(|message| message.message_hex)
                    .and_then(|bytes| hex::decode(bytes).ok())
                    .unwrap_or_default();
                if !text.is_empty() {
                    texts.push(text);
                }
            }
        }
    }
    players.retain(|name| name.len() >= 3);
    for (index, name) in players.iter().enumerate() {
        report
            .names
            .insert(name.clone(), stand_in(index, name.len()));
    }
    report.texts = texts.len();
    // The longest first: a short one can be part of a longer one, which would
    // then no longer be found.
    texts.sort_by_key(|text| Reverse(text.len()));
    for packet in &mut clip.packets {
        let text_start = text_start(packet);
        for text in &texts {
            let filler = filler(text.len());
            if let Some(shown) = text_start.and_then(|at| packet.body.get_mut(at..)) {
                if text.len() >= 4 {
                    replace_all(shown, text, &filler);
                } else {
                    // A few letters are part of other words and links too.
                    for whole in shown.split_mut(|b| *b == 0).filter(|part| *part == text) {
                        whole.copy_from_slice(&filler);
                    }
                }
            } else if text.len() >= 8 || (text.len() >= 4 && is_text(text)) {
                // Anything else could be a number here.
                replace_all(&mut packet.body, text, &filler);
            }
        }
        for (name, fake) in &report.names {
            for (from, to) in [
                (name.clone(), fake.clone()),
                (name.to_lowercase(), fake.to_lowercase()),
                (name.to_uppercase(), fake.to_uppercase()),
            ] {
                replace_all(&mut packet.body, from.as_bytes(), to.as_bytes());
            }
        }
    }
    scrub_fields(clip, &mut report);
    for packet in &clip.packets {
        report.words.extend(words(&packet.body));
    }
    Ok(report)
}

/// The scrub's rules that need no names: network addresses, item serial
/// numbers, the checksums of client saves and player profiles, what else a
/// profile tells of its player, and the bytes left over after a text or that
/// no layout accounts for. Running them again on a kept clip changes nothing
/// they already changed, so `eq-clip rescrub` applies a new rule to old clips.
pub fn scrub_fields(clip: &mut Clip, report: &mut Report) {
    let scrub_titanium_fields = match clip.generation {
        GameDialect::Titanium => true,
        GameDialect::EqMac | GameDialect::Rof2 => false,
    };
    for packet in &mut clip.packets {
        report.addresses += scrub_addresses(&mut packet.body);
        if scrub_titanium_fields {
            report.serials += scrub_item_serials(&mut packet.body);
            for (at, width) in name_fields(packet).into_iter().chain(text_fields(packet)) {
                if let Some(field) = packet.body.get_mut(at..at + width) {
                    let end = field.iter().position(|b| *b == 0).unwrap_or(field.len());
                    field[end..].fill(0);
                }
            }
            for field in unwanted(packet) {
                if let Some(field) = packet.body.get_mut(field.clone()) {
                    field.fill(0);
                }
            }
            if matches!(
                (packet.direction, packet.opcode),
                (
                    Direction::Client,
                    zoning::SAVE_ON_ZONE_OPCODE | zoning::EVENT_SAVE_OPCODE
                ) | (Direction::Server, PROFILE_OPCODE)
            ) {
                // The checksum over the rest of the body. Nothing reads it
                // back. A save's hashes leftover memory, and a profile's
                // would confirm a guess at the names it was sent with.
                if let Some(checksum) = packet.body.get_mut(..4) {
                    if checksum.iter().any(|b| *b != 0) {
                        checksum.fill(0);
                        report.checksums += 1;
                    }
                }
            }
        }
    }
}

/// The names in one Titanium packet: players into `players`, the rest into
/// `npcs`. An error when a packet that carries names does not read. Which
/// server sent it is no matter: a session's stage can be given wrongly.
fn collect(
    packet: &ClipPacket,
    players: &mut BTreeSet<String>,
    npcs: &mut BTreeSet<String>,
) -> Result<()> {
    let body = &packet.body;
    match (packet.direction, packet.opcode) {
        (Direction::Server, opcode) if SPAWN_OPCODES.contains(&opcode) => {
            let batch = world::titanium_spawns(body)?;
            // A name in a record that did not read would stay unnoticed.
            if let Some(reason) = batch.unreadable.first() {
                bail!("{reason}");
            }
            for spawn in batch.spawns {
                // An encoded body can pass the decoder's few checks; its
                // name can't.
                ensure!(!spawn.name.is_empty(), "a spawn has no name");
                ensure!(is_text(spawn.name.as_bytes()), "a spawn's name is not text");
                let name = spawn.name.trim_end_matches(|c: char| c.is_ascii_digit());
                let name = name
                    .split("'s corpse")
                    .next()
                    .unwrap_or(name)
                    .replace('_', " ");
                if matches!(
                    spawn.kind,
                    world::SpawnKind::Player | world::SpawnKind::PlayerCorpse
                ) {
                    players.insert(name);
                    players.insert(spawn.name_parts.last_name.clone());
                } else {
                    npcs.insert(
                        spawn
                            .name
                            .trim_end_matches(|c: char| c.is_ascii_digit())
                            .to_owned(),
                    );
                    npcs.insert(name);
                }
            }
        }
        (Direction::Server, 0x4513) => {
            for choice in characters::decode(GameDialect::Titanium, body)? {
                players.insert(choice.name);
            }
        }
        (Direction::Client, CHAT_OPCODE) => {
            // `scrub` takes the names, since the target can be an NPC.
            chat::parse_for(GameDialect::Titanium, CHAT_OPCODE, body, false)?;
            for field in [0..64, 64..128] {
                read_name(body, field)?;
            }
        }
        (direction, opcode) => {
            if (direction, opcode) == (Direction::Server, PROFILE_OPCODE) {
                ensure!(
                    body.len() == PROFILE_LENGTH,
                    "a player profile of another length"
                );
                ensure!(
                    body.get(PROFILE_NAME).is_some_and(|own| *own != 0),
                    "a player profile has no name"
                );
            }
            for (at, width) in name_fields(packet) {
                players.insert(read_name(body, at..at + width)?);
            }
        }
    }
    Ok(())
}

/// The name in a field of a fixed width.
fn read_name(body: &[u8], field: Range<usize>) -> Result<String> {
    let field = body.get(field).context("a name's field is cut short")?;
    let end = field
        .iter()
        .position(|b| *b == 0)
        .context("a name has no end")?;
    let name = field.get(..end).unwrap_or_default();
    ensure!(is_text(name), "a name is not text");
    Ok(String::from_utf8_lossy(name).into_owned())
}

const PROFILE_LENGTH: usize = 19_592;
/// Where a profile keeps the player's own name.
const PROFILE_NAME: usize = 12_940;
/// What else a profile tells of its player: the names they gave their four
/// weapon sets, when the character was made, last played and for how long,
/// the account's age, and the player-against-player record, which names the
/// others in it.
const PROFILE_PRIVATE: [Range<usize>; 7] = [
    6_164..6_196,
    6_484..6_516,
    6_804..6_836,
    7_124..7_156,
    13_040..13_052,
    13_080..13_084,
    14_904..19_512,
];

/// The fields of a Titanium chat line, whose ends can leave something behind
/// them: its target, its sender and its text.
fn text_fields(packet: &ClipPacket) -> Vec<(usize, usize)> {
    match packet.opcode {
        CHAT_OPCODE => vec![
            (0, 64),
            (64, 64),
            (CHAT_TEXT, packet.body.len().saturating_sub(CHAT_TEXT)),
        ],
        _ => Vec::new(),
    }
}

/// Where a Titanium chat line's text starts.
const CHAT_TEXT: usize = 148;
const EMOTE_OPCODE: u16 = 0x547a;
const GUILD_MOTD_OPCODE: u16 = 0x475a;

/// Where the text of a Titanium packet starts that shows some, as
/// `chat::parse_for` reads them, or nothing for any other packet.
fn text_start(packet: &ClipPacket) -> Option<usize> {
    match packet.opcode {
        CHAT_OPCODE => Some(CHAT_TEXT),
        0x024d => Some(0),
        EMOTE_OPCODE | 0x0b2d => Some(4),
        TITANIUM_FORMATTED_OPCODE => Some(12),
        // The speaker's name, its end and twelve unused bytes come first.
        0x2372 => {
            let speaker = packet.body.get(11..)?.iter().position(|b| *b == 0)?;
            Some(11 + speaker + 13)
        }
        GUILD_MOTD_OPCODE | MOTD_REPLY_OPCODE => Some(136),
        _ => None,
    }
}

/// The bytes of a Titanium packet that no clip needs: what tells of the
/// player, and what no layout accounts for, where the program can send
/// leftover memory (`EQEmu`'s `titanium_structs.h`). In the saves that is all
/// after the heading, with the boat's name, which nothing here can tell from
/// other text (`zoning::titanium_save_on_zone`).
#[expect(
    clippy::single_range_in_vec_init,
    reason = "a list of ranges, some with one"
)]
fn unwanted(packet: &ClipPacket) -> &'static [Range<usize>] {
    match (packet.direction, packet.opcode) {
        (Direction::Server, PROFILE_OPCODE) => &PROFILE_PRIVATE,
        (_, CHAT_OPCODE) => &[136..144],
        (Direction::Client, zoning::SAVE_ON_ZONE_OPCODE | zoning::EVENT_SAVE_OPCODE) => {
            &[0x15..0xc0]
        }
        (Direction::Client, ZONE_ENTRY_OPCODE) => &[0..4],
        (Direction::Client, TRADE_ACCEPT_OPCODE) => &[4..8],
        (Direction::Client, TRAINER_OPCODE) => &[408..448],
        _ => &[],
    }
}

/// Where a Titanium packet keeps names in fields of a fixed width, each with
/// its end marked, as the field's start and width (`EQEmu`'s
/// `titanium_structs.h`).
fn name_fields(packet: &ClipPacket) -> Vec<(usize, usize)> {
    match (packet.direction, packet.opcode) {
        // The player's name and last name, the group's six members, its leader.
        (Direction::Server, PROFILE_OPCODE) => [(PROFILE_NAME, 64), (13_004, 32)]
            .into_iter()
            .chain((0..7).map(|place| (13_280 + 64 * place, 64)))
            .collect(),
        // Each spawn's name and last name.
        (Direction::Server, opcode) if SPAWN_OPCODES.contains(&opcode) => (0..packet.body.len()
            / SPAWN_LENGTH)
            .map(|record| record * SPAWN_LENGTH)
            .flat_map(|at| [(at + 7, 64), (at + 292, 32)])
            .collect(),
        (_, zoning::CHANGE_OPCODE) | (Direction::Client, ENTER_WORLD_OPCODE) => vec![(0, 64)],
        (Direction::Client, ZONE_ENTRY_OPCODE) => vec![(4, 64)],
        _ => Vec::new(),
    }
}

/// Whether bytes are plain text, as a name's are and an encoded packet's are
/// not.
fn is_text(bytes: &[u8]) -> bool {
    bytes.iter().all(|b| b.is_ascii_graphic() || *b == b' ')
}

/// A made-up name of `length` letters, different for each `index`.
fn stand_in(index: usize, length: usize) -> String {
    let mut letters = vec![b'a'; length];
    let mut rest = index;
    for (place, letter) in letters.iter_mut().enumerate() {
        let digit = u8::try_from(rest % 26).unwrap_or(0);
        *letter = if place == 0 {
            b'A' + digit
        } else {
            b'a' + digit
        };
        rest /= 26;
        if rest == 0 && place > 0 {
            break;
        }
    }
    // Names of the same length differ in their leading letters; the rest
    // reads as one made-up word.
    String::from_utf8(letters).unwrap_or_default()
}

/// Same-length filler for a line someone said.
fn filler(length: usize) -> Vec<u8> {
    b"lorem ipsum dolor sit amet "
        .iter()
        .copied()
        .cycle()
        .take(length)
        .collect()
}

/// Replaces every occurrence of `from` with `to` (the same length).
fn replace_all(body: &mut [u8], from: &[u8], to: &[u8]) -> usize {
    if from.is_empty() || from.len() != to.len() || from == to {
        return 0;
    }
    let mut count = 0;
    let mut at = 0;
    while at + from.len() <= body.len() {
        if body.get(at..at + from.len()) == Some(from) {
            if let Some(slot) = body.get_mut(at..at + from.len()) {
                slot.copy_from_slice(to);
            }
            count += 1;
            at += from.len();
        } else {
            at += 1;
        }
    }
    count
}

/// Replaces dotted IPv4 addresses written as text with `127.0.0.1`,
/// padded with zero bytes to the same length.
fn scrub_addresses(body: &mut [u8]) -> usize {
    let mut count = 0;
    let mut at = 0;
    while at < body.len() {
        let length = dotted_length(body.get(at..).unwrap_or_default());
        let starts_word = at == 0
            || !body
                .get(at - 1)
                .is_some_and(|b| b.is_ascii_digit() || *b == b'.');
        if length >= 7 && starts_word {
            let mut loopback = b"127.0.0.1".to_vec();
            loopback.resize(length.max(9), 0);
            if let Some(slot) = body.get_mut(at..at + length) {
                if length >= 9 {
                    slot.copy_from_slice(&loopback[..length]);
                } else {
                    slot.fill(b'0');
                }
            }
            count += 1;
            at += length;
        } else {
            at += 1;
        }
    }
    count
}

/// Zeroes the instance serial number of every Titanium item record: the
/// seventh `|` field of a record (`count|0|slot|price|merchant slot|scaled|
/// serial|...`), which a server gives one item it holds, whoever holds it.
/// A record starts where its text starts or after the `"` that opens a
/// contained item's.
fn scrub_item_serials(body: &mut [u8]) -> usize {
    let mut count = 0;
    for start in 0..body.len() {
        let opens = start == 0
            || body
                .get(start - 1)
                .is_some_and(|b| *b == b'"' || !(b.is_ascii_graphic() || *b == b' '));
        if !opens {
            continue;
        }
        let mut at = start;
        let mut fields = 0;
        while fields < 6 {
            let digits = field_length(body, at);
            if digits == 0 || body.get(at + digits) != Some(&b'|') {
                break;
            }
            at += digits + 1;
            fields += 1;
        }
        let serial = field_length(body, at);
        if fields == 6 && serial > 0 && body.get(at + serial) == Some(&b'|') {
            if let Some(digits) = body.get_mut(at..at + serial) {
                if digits.iter().any(|d| *d != b'0') {
                    digits.fill(b'0');
                    count += 1;
                }
            }
        }
    }
    count
}

/// The length of a signed decimal number at `at`, or 0.
fn field_length(body: &[u8], at: usize) -> usize {
    let sign = usize::from(body.get(at) == Some(&b'-'));
    let digits = body
        .get(at + sign..)
        .unwrap_or_default()
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .count();
    if digits == 0 {
        0
    } else {
        sign + digits
    }
}

/// The length of a dotted IPv4 address at the start of `bytes`, or 0.
fn dotted_length(bytes: &[u8]) -> usize {
    let mut at = 0;
    for part in 0..4 {
        let digits = bytes
            .get(at..)
            .unwrap_or_default()
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        if !(1..=3).contains(&digits) {
            return 0;
        }
        at += digits;
        if part < 3 {
            if bytes.get(at) != Some(&b'.') {
                return 0;
            }
            at += 1;
        }
    }
    if bytes
        .get(at)
        .is_some_and(|b| b.is_ascii_digit() || *b == b'.')
    {
        return 0;
    }
    at
}

/// Capitalized words of four or more letters in a body.
fn words(body: &[u8]) -> Vec<String> {
    body.split(|b| !b.is_ascii_alphabetic() && *b != b'_' && *b != b'\'')
        .filter(|word| word.len() >= 4 && word.first().is_some_and(u8::is_ascii_uppercase))
        .map(|word| String::from_utf8_lossy(word).into_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(generation: GameDialect, stage: Stage, opcode: u16, body: &[u8]) -> Clip {
        Clip {
            label: "made/one".into(),
            about: "One made packet.".into(),
            generation,
            stage,
            source: "made in a test".into(),
            packets: vec![ClipPacket {
                millis: 0,
                direction: Direction::Server,
                opcode,
                body: body.to_vec(),
            }],
        }
    }

    #[test]
    fn only_clips_whose_names_are_known_are_scrubbed() {
        for (generation, stage, scrubbed) in [
            (GameDialect::Titanium, Stage::Zone, true),
            (GameDialect::Titanium, Stage::World, true),
            (GameDialect::Titanium, Stage::Login, false),
            (GameDialect::EqMac, Stage::Zone, false),
            (GameDialect::EqMac, Stage::World, false),
            (GameDialect::Rof2, Stage::Zone, false),
            (GameDialect::Rof2, Stage::World, false),
        ] {
            let mut clip = clip(generation, stage, 0x0920, b"Examplar");
            let before = clip.clone();
            let result = scrub(&mut clip, &[]);
            assert_eq!(result.is_ok(), scrubbed, "{generation:?} {stage:?}");
            assert_eq!(clip, before);
        }
    }

    #[test]
    fn a_packet_whose_names_do_not_read_stops_the_scrub() {
        for (stage, opcode) in [
            (Stage::Zone, 0x2e78),
            (Stage::Zone, 0x1860),
            (Stage::Zone, 0x7213),
            (Stage::Zone, 0x75df),
            (Stage::World, 0x4513),
        ] {
            let mut clip = clip(GameDialect::Titanium, stage, opcode, b"Examplar");
            let before = clip.clone();
            let error = scrub(&mut clip, &["Examplar".to_owned()]).unwrap_err();
            assert!(error.to_string().contains("does not read"), "{error:#}");
            assert_eq!(clip, before);
        }
    }

    #[test]
    fn one_unreadable_spawn_among_others_stops_the_scrub() {
        let mut body = vec![0; 385 * 2];
        for record in body.as_chunks_mut::<385>().0 {
            record[7..15].copy_from_slice(b"Examplar");
            record[340] = 9;
        }
        let mut whole = clip(GameDialect::Titanium, Stage::Zone, 0x1860, &body);
        assert!(scrub(&mut whole, &[]).is_ok());
        // The second record has no spawn ID.
        body[385 + 340] = 0;
        let mut odd = clip(GameDialect::Titanium, Stage::Zone, 0x1860, &body);
        let before = odd.clone();
        let error = scrub(&mut odd, &[]).unwrap_err();
        assert!(error.to_string().contains("does not read"), "{error:#}");
        assert_eq!(odd, before);
    }

    #[test]
    fn an_encoded_spawn_stops_the_scrub() {
        let mut record = vec![0; 385];
        record[7..15].copy_from_slice(b"Examplar");
        record[340] = 9;
        let mut plain = clip(GameDialect::Titanium, Stage::Zone, 0x1860, &record);
        let report = scrub(&mut plain, &[]).unwrap();
        assert!(report.names.contains_key("Examplar"));

        for byte in &mut record[7..15] {
            *byte ^= 0xa5;
        }
        let mut encoded = clip(GameDialect::Titanium, Stage::Zone, 0x1860, &record);
        assert!(scrub(&mut encoded, &[]).is_err());
    }

    #[test]
    fn a_spawn_without_an_id_or_a_name_stops_the_scrub() {
        let mut record = vec![0; 385];
        let mut blank = clip(GameDialect::Titanium, Stage::Zone, 0x1860, &record);
        assert!(scrub(&mut blank, &[]).is_err());

        record[340] = 9;
        let mut nameless = clip(GameDialect::Titanium, Stage::Zone, 0x1860, &record);
        assert!(scrub(&mut nameless, &[]).is_err());
    }

    #[test]
    fn a_profile_alone_gives_its_names() {
        let mut profile = vec![0; 19_592];
        profile[..4].copy_from_slice(&[1, 2, 3, 4]);
        for (at, name) in [
            (12_940, "Examplar"),
            (13_004, "Surnamed"),
            (13_280, "Examplar"),
            (13_280 + 5 * 64, "Lastmember"),
            (13_664, "Groupleader"),
        ] {
            profile[at..at + name.len()].copy_from_slice(name.as_bytes());
        }
        let mut plain = clip(GameDialect::Titanium, Stage::Zone, 0x75df, &profile);
        let report = scrub(&mut plain, &[]).unwrap();
        assert_eq!(
            report.names.keys().collect::<Vec<_>>(),
            ["Examplar", "Groupleader", "Lastmember", "Surnamed"]
        );
        assert_eq!(report.checksums, 1);
        let body = &plain.packets[0].body;
        assert_eq!(body[..4], [0; 4]);
        for name in report.names.keys() {
            assert!(!body.windows(name.len()).any(|at| at == name.as_bytes()));
        }

        for byte in &mut profile {
            *byte ^= 0xa5;
        }
        let mut encoded = clip(GameDialect::Titanium, Stage::Zone, 0x75df, &profile);
        assert!(scrub(&mut encoded, &[]).is_err());
        let mut nameless = clip(GameDialect::Titanium, Stage::Zone, 0x75df, &vec![0; 19_592]);
        assert!(scrub(&mut nameless, &[]).is_err());
    }

    /// A field of `width` bytes with a name, its end, and leftover bytes.
    fn named(name: &str, width: usize) -> Vec<u8> {
        let mut field = vec![b'x'; width];
        field[..name.len()].copy_from_slice(name.as_bytes());
        field[name.len()] = 0;
        field
    }

    #[test]
    fn a_client_packets_name_is_read_or_the_packet_refused() {
        let client = |stage, opcode, body: &[u8]| {
            let mut clip = clip(GameDialect::Titanium, stage, opcode, body);
            clip.packets[0].direction = Direction::Client;
            clip
        };
        for (opcode, at, length) in [(0x7213, 4, 68), (0x7cba, 0, 72), (0x5dd8, 0, 88)] {
            let mut body = vec![0; length];
            body[..at].fill(7);
            body[at..at + 64].copy_from_slice(&named("Examplar", 64));
            for stage in [Stage::Zone, Stage::World] {
                let mut plain = client(stage, opcode, &body);
                scrub(&mut plain, &[]).unwrap();
                let scrubbed = &plain.packets[0].body;
                assert!(scrubbed[..at].iter().all(|b| *b == 0));
                assert_eq!(&scrubbed[at..at + 8], b"Aaaaaaaa");
                assert!(scrubbed[at + 8..at + 64].iter().all(|b| *b == 0));
            }
            let encoded: Vec<u8> = body.iter().map(|b| b ^ 0xa5).collect();
            assert!(scrub(&mut client(Stage::Zone, opcode, &encoded), &[]).is_err());
            assert!(scrub(&mut client(Stage::Zone, opcode, b"Examplar"), &[]).is_err());
        }
        assert!(scrub(&mut client(Stage::Zone, 0x14cb, &[0; 36]), &[]).is_ok());
        assert!(scrub(&mut client(Stage::Zone, 0x14cb, &[0; 40]), &[]).is_err());
        let error = scrub(&mut client(Stage::Zone, 0x4dd0, b"Examplar"), &[]).unwrap_err();
        assert!(error.to_string().contains("--server-only"), "{error:#}");
    }

    #[test]
    fn what_the_player_says_is_scrubbed_without_a_sender() {
        // In ASCII, in Latin-1, and as a lone byte that is not UTF-8.
        for text in [&b"meet me at dusk"[..], b"caf\xe9 au lait", b"\xff"] {
            let mut said = named("Targeted", 64);
            said.extend(named("", 64));
            said.extend([7; 20]);
            said.extend(text);
            said.extend(b"\0leftover");
            let mut clip = clip(GameDialect::Titanium, Stage::Zone, 0x1004, &said);
            clip.packets[0].direction = Direction::Client;
            let mut encoded = clip.clone();
            let mut cut_short = clip.clone();
            cut_short.packets[0].body.truncate(148 + text.len());
            assert!(scrub(&mut cut_short, &[]).is_err());
            let report = scrub(&mut clip, &[]).unwrap();
            assert!(report.names.contains_key("Targeted"));
            assert_eq!(report.texts, 1);
            let body = &clip.packets[0].body;
            assert_eq!(&body[..8], b"Aaaaaaaa");
            assert!(body[8..128].iter().all(|b| *b == 0));
            assert_eq!(body[128..136], [7; 8]);
            assert_eq!(body[136..144], [0; 8]);
            assert_eq!(body[144..148], [7; 4]);
            assert_eq!(body[148..148 + text.len()], filler(text.len()));
            assert!(body[148 + text.len()..].iter().all(|b| *b == 0));

            for byte in &mut encoded.packets[0].body[..128] {
                *byte ^= 0xa5;
            }
            assert!(scrub(&mut encoded, &[]).is_err());
        }
    }

    #[test]
    fn a_client_packets_leftover_bytes_are_cleared() {
        // Text in the boat's field, with no end.
        let save = [vec![7; 0x6d], vec![b'x'; 64], vec![7; 192 - 0xad]].concat();
        let mut saved = vec![7; 192];
        saved[..4].fill(0);
        saved[0x15..].fill(0);
        let mut trained = vec![7; 448];
        trained[408..].fill(0);
        for (opcode, body, kept) in [
            (0x1540, save.clone(), saved.clone()),
            (0x736b, save, saved),
            (0x238f, vec![7; 448], trained),
            (0x0065, vec![7; 8], vec![7, 7, 7, 7, 0, 0, 0, 0]),
        ] {
            let mut clip = clip(GameDialect::Titanium, Stage::Zone, opcode, &body);
            clip.packets[0].direction = Direction::Client;
            scrub(&mut clip, &[]).unwrap();
            assert_eq!(clip.packets[0].body, kept, "{opcode:#06x}");
        }
    }

    #[test]
    fn what_a_player_says_is_scrubbed_where_another_packet_repeats_it() {
        let player_said = |text: &[u8]| {
            let mut body = named("", 64);
            body.extend(named("Examplar", 64));
            body.extend([0; 20]);
            body.extend(text);
            body.push(0);
            body
        };
        let mut formatted = b"abc\xff".repeat(3);
        formatted.extend(b"caf\xe9 of which\0a\0hi\0");
        // It names no one who set it.
        let mut guild_motd = vec![0; 136];
        guild_motd.extend(b"raid at nine\0");
        let mut clip = clip(
            GameDialect::Titanium,
            Stage::Zone,
            0x1004,
            &player_said(b"hi"),
        );
        for (opcode, body) in [
            (0x1004, player_said(b"hi there")),
            (0x1004, player_said(b"caf\xe9")),
            (0x1004, player_said(b"a")),
            (0x5a48, formatted),
            // No text packet: only what can't be a number goes.
            (0x9999, b"a hi there caf\xe9 cr\xe8me br\xfbl\xe9e".to_vec()),
            (0x1004, player_said(b"cr\xe8me br\xfbl\xe9e")),
            // An emote, which names no sender.
            (0x547a, b"abc\xffSomeone waves\0".to_vec()),
            (0x475a, guild_motd.clone()),
            (0x3246, guild_motd),
        ] {
            let mut packet = clip.packets[0].clone();
            packet.opcode = opcode;
            packet.body = body;
            clip.packets.push(packet);
        }
        let report = scrub(&mut clip, &[]).unwrap();
        assert_eq!(report.texts, 8);
        assert_eq!(clip.packets[1].body[148..], *b"lorem ip\0");
        assert_eq!(clip.packets[4].body[..12], b"abc\xff".repeat(3));
        assert_eq!(clip.packets[4].body[12..], *b"lore of which\0l\0lo\0");
        assert_eq!(clip.packets[5].body, b"a lorem ip caf\xe9 lorem ipsum ");
        assert_eq!(clip.packets[7].body, b"abc\xfflorem ipsum d\0");
        assert_eq!(clip.packets[8].body[136..], *b"lorem ipsum \0");
        assert_eq!(clip.packets[9].body[136..], *b"lorem ipsum \0");
    }

    #[test]
    fn chat_from_the_server_that_does_not_read_is_refused() {
        let mut body = named("", 64);
        body.extend(named("Examplar", 64));
        body.extend([0; 20]);
        body.extend(b"with no end");
        let mut clip = clip(GameDialect::Titanium, Stage::Zone, 0x1004, &body);
        let error = scrub(&mut clip, &[]).unwrap_err();
        assert!(error.to_string().contains("0x1004"), "{error:#}");
    }

    #[test]
    fn every_field_lies_in_its_packet() {
        let sent = |direction, opcode, length| {
            let mut clip = clip(GameDialect::Titanium, Stage::Zone, opcode, &vec![0; length]);
            clip.packets[0].direction = direction;
            clip.packets.remove(0)
        };
        for packet in CLIENT_PACKETS
            .into_iter()
            .map(|(opcode, length)| sent(Direction::Client, opcode, length))
            .chain([
                sent(Direction::Client, CHAT_OPCODE, CHAT_TEXT + 1),
                sent(Direction::Server, PROFILE_OPCODE, PROFILE_LENGTH),
                sent(Direction::Server, SPAWN_OPCODES[0], SPAWN_LENGTH),
            ])
        {
            let ends = name_fields(&packet)
                .into_iter()
                .chain(text_fields(&packet))
                .map(|(at, width)| at + width)
                .chain(unwanted(&packet).iter().map(|range| range.end));
            for end in ends {
                assert!(end <= packet.body.len(), "{:#06x}: {end}", packet.opcode);
            }
        }
    }

    #[test]
    fn a_wrong_stage_hides_no_name() {
        let mut record = vec![0; 385];
        record[7..71].copy_from_slice(&named("Examplar", 64));
        record[292..324].copy_from_slice(&named("Surnamed", 32));
        record[340] = 9;
        for stage in [Stage::Zone, Stage::World] {
            let mut clip = clip(GameDialect::Titanium, stage, 0x1860, &record);
            let report = scrub(&mut clip, &[]).unwrap();
            assert_eq!(report.names.len(), 2);
            let body = &clip.packets[0].body;
            assert!(body[15..71].iter().chain(&body[300..324]).all(|b| *b == 0));
        }
    }

    #[test]
    fn a_profile_tells_nothing_else_of_its_player() {
        let mut profile = vec![1; PROFILE_LENGTH];
        for (at, width) in
            name_fields(&clip(GameDialect::Titanium, Stage::Zone, 0x75df, &[]).packets[0])
        {
            profile[at..at + width].copy_from_slice(&named("Examplar", width));
        }
        let mut clip = clip(GameDialect::Titanium, Stage::Zone, 0x75df, &profile);
        scrub(&mut clip, &[]).unwrap();
        let body = &clip.packets[0].body;
        assert!(!body.contains(&b'x'));
        for field in PROFILE_PRIVATE {
            assert!(body[field].iter().all(|b| *b == 0));
        }
        assert_eq!(body[6_196], 1);
    }

    #[test]
    fn stand_ins_keep_length_and_differ() {
        let names: BTreeSet<String> = (0..60).map(|i| stand_in(i, 6)).collect();
        assert_eq!(names.len(), 60);
        assert!(names.iter().all(|n| n.len() == 6));
        assert_eq!(stand_in(0, 3), "Aaa");
    }

    #[test]
    fn addresses_become_loopback() {
        let mut body = b"\x01192.168.10.200\x00x10.0.0.1\x00 1.2.3 v1.2.3.4.5".to_vec();
        assert_eq!(scrub_addresses(&mut body), 2);
        assert!(body.starts_with(b"\x01127.0.0.1\x00\x00\x00\x00\x00\x00x00000000\x00"));
        assert!(body.ends_with(b" 1.2.3 v1.2.3.4.5"));
    }

    #[test]
    fn item_serials_become_zeros() {
        let mut body =
            b"\x67\0\0\x000|0|9|0|1|0|424242|0|0|\"1|0|3|0|0|0|77|2|x\"|5|-1|2|3|4|5|6|7|".to_vec();
        let size = body.len();
        assert_eq!(scrub_item_serials(&mut body), 2);
        assert_eq!(body.len(), size);
        assert!(body.ends_with(b"0|0|9|0|1|0|000000|0|0|\"1|0|3|0|0|0|00|2|x\"|5|-1|2|3|4|5|6|7|"));
    }

    #[test]
    fn replacement_keeps_size() {
        let mut body = b"Tester says hi to tester and Tester".to_vec();
        assert_eq!(replace_all(&mut body, b"Tester", b"Aaaaaa"), 2);
        assert_eq!(body, b"Aaaaaa says hi to tester and Aaaaaa");
    }
}
