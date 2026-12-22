//! Taking people out of a clip before it is kept: every player's name
//! becomes a made-up name of the same length, what players say becomes
//! filler of the same length, and network addresses become loopback, so
//! every field keeps its size and the decoders read the same layout.

use crate::capture::{Direction, Stage};
use crate::clip::{generation_word, Clip};
use anyhow::{bail, ensure, Context, Result};
use eq_network_game::{characters, chat, world, zoning, GameDialect};
use std::collections::{BTreeMap, BTreeSet};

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
/// the names of the clip's generation and stage, or when a
/// packet that carries names does not read.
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
        if packet.direction == Direction::Server {
            collect(
                clip.generation,
                clip.stage,
                packet.opcode,
                &packet.body,
                &mut players,
                &mut npcs,
            )
            .with_context(|| {
                format!(
                    "packet {index} of the clip ({:#06x}) carries player names but does not read",
                    packet.opcode
                )
            })?;
        }
    }
    // Chat senders who are not NPCs the clip saw are players too.
    let mut texts = Vec::new();
    for packet in &clip.packets {
        if let Ok(Some(event)) = chat::parse_for(clip.generation, packet.opcode, &packet.body, true)
        {
            let sender = event.sender.clone().unwrap_or_default();
            let said_by_player = !sender.is_empty() && !npcs.contains(&sender);
            if said_by_player {
                players.insert(sender);
                if let Some(target) = event.target.clone().filter(|t| !t.is_empty()) {
                    players.insert(target);
                }
                if let Some(raw) = event.message.and_then(|m| m.message) {
                    if !raw.is_empty() && raw.is_ascii() {
                        texts.push(raw);
                    }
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
    for packet in &mut clip.packets {
        for text in &texts {
            report.texts += replace_all(&mut packet.body, text.as_bytes(), &filler(text.len()));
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
    report.texts = texts.len().min(report.texts);
    Ok(report)
}

/// The scrub's rules that need no names: network addresses, item serial
/// numbers and the checksums of client saves and player profiles. Running them again on a kept
/// clip changes nothing they already changed, so `eq-clip rescrub` applies
/// a new rule to old clips.
pub fn scrub_fields(clip: &mut Clip, report: &mut Report) {
    let scrub_titanium_fields = match clip.generation {
        GameDialect::Titanium => true,
        GameDialect::EqMac | GameDialect::Rof2 => false,
    };
    for packet in &mut clip.packets {
        report.addresses += scrub_addresses(&mut packet.body);
        if scrub_titanium_fields {
            report.serials += scrub_item_serials(&mut packet.body);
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

/// The names in one server packet: players into `players`, the rest into
/// `npcs`. An error when a packet that carries names does not read.
fn collect(
    generation: GameDialect,
    stage: Stage,
    opcode: u16,
    body: &[u8],
    players: &mut BTreeSet<String>,
    npcs: &mut BTreeSet<String>,
) -> Result<()> {
    match (generation, stage) {
        (GameDialect::Titanium, Stage::Zone) => {
            // New spawn, zone spawns, and the player's own zone entry.
            if matches!(opcode, 0x2e78 | 0x1860 | 0x7213) {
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
            } else if opcode == PROFILE_OPCODE {
                players.extend(profile_names(body)?);
            }
        }
        (GameDialect::Titanium, Stage::World) => {
            if opcode == 0x4513 {
                for choice in characters::decode(generation, body)? {
                    players.insert(choice.name);
                }
            }
        }
        // Refused by `knows_names` before any packet is read.
        (GameDialect::Titanium, Stage::Login)
        | (GameDialect::EqMac | GameDialect::Rof2, Stage::Login | Stage::World | Stage::Zone) => (),
    }
    Ok(())
}

/// The names in a Titanium player profile: the player's own and last name,
/// the group's six members and its leader (`EQEmu`'s `titanium_structs.h`
/// `PlayerProfile_Struct`). An encoded profile has the right length, but its
/// names are not text.
fn profile_names(body: &[u8]) -> Result<Vec<String>> {
    const GROUP: usize = 13_280;
    ensure!(body.len() == 19_592, "a player profile of another length");
    let fields = [(12_940, 64), (13_004, 32)]
        .into_iter()
        .chain((0..7).map(|place| (GROUP + 64 * place, 64)));
    let names = fields
        .map(|(at, width)| {
            let field = body.get(at..at + width).unwrap_or_default();
            let end = field
                .iter()
                .position(|b| *b == 0)
                .context("a name in a player profile has no end")?;
            let name = field.get(..end).unwrap_or_default();
            ensure!(is_text(name), "a name in a player profile is not text");
            Ok(String::from_utf8_lossy(name).into_owned())
        })
        .collect::<Result<Vec<_>>>()?;
    ensure!(
        names.first().is_some_and(|own| !own.is_empty()),
        "a player profile has no name"
    );
    Ok(names)
}

/// Whether a name's bytes can be a name's: what an encoded packet's are not.
fn is_text(name: &[u8]) -> bool {
    name.iter().all(|b| b.is_ascii_graphic() || *b == b' ')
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
    use crate::clip::ClipPacket;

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
