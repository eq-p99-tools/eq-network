//! Taking people out of a clip before it is kept: every player's name
//! becomes a made-up name of the same length, what players say becomes
//! filler of the same length, and network addresses become loopback, so
//! every field keeps its size and the decoders read the same layout.

use crate::capture::{Direction, Stage};
use crate::clip::Clip;
use eq_network_game::{characters, chat, world, GameDialect};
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
    /// Words of four or more letters, starting with a capital, still in the
    /// clip's bodies: NPC and zone names, mostly, but a person reads them
    /// before the clip is kept.
    pub words: BTreeSet<String>,
}

/// Scrubs a clip in place. `names` are names to replace besides the
/// players the clip's own packets show: spawns, the character list and
/// chat senders.
pub fn scrub(clip: &mut Clip, names: &[String]) -> Report {
    let mut report = Report::default();
    let mut players: BTreeSet<String> = names.iter().cloned().collect();
    let mut npcs = BTreeSet::new();
    for packet in clip
        .packets
        .iter()
        .filter(|p| p.direction == Direction::Server)
    {
        collect(
            clip.generation,
            clip.stage,
            packet.opcode,
            &packet.body,
            &mut players,
            &mut npcs,
        );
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
        report.addresses += scrub_addresses(&mut packet.body);
    }
    for packet in &clip.packets {
        report.words.extend(words(&packet.body));
    }
    report.texts = texts.len().min(report.texts);
    report
}

/// The names in one server packet: players into `players`, the rest into
/// `npcs`.
fn collect(
    generation: GameDialect,
    stage: Stage,
    opcode: u16,
    body: &[u8],
    players: &mut BTreeSet<String>,
    npcs: &mut BTreeSet<String>,
) {
    match (generation, stage) {
        (GameDialect::Titanium, Stage::Zone) => {
            // New spawn, zone spawns, and the player's own zone entry.
            if matches!(opcode, 0x2e78 | 0x1860 | 0x7213) {
                for spawn in world::titanium_spawns(body).unwrap_or_default() {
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
        }
        (_, Stage::World) if opcode == 0x4513 => {
            for choice in characters::decode(generation, body).unwrap_or_default() {
                players.insert(choice.name);
            }
        }
        _ => (),
    }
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
    fn replacement_keeps_size() {
        let mut body = b"Tester says hi to tester and Tester".to_vec();
        assert_eq!(replace_all(&mut body, b"Tester", b"Aaaaaa"), 2);
        assert_eq!(body, b"Aaaaaa says hi to tester and Aaaaaa");
    }
}
