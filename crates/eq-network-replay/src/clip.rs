//! The clip file: a short, labeled run of one session's application
//! packets, cut from a capture, small enough to keep in the repository.
//!
//! ```text
//! # comments start with a hash
//! label: zoning/felwithe-out
//! about: Running out of Felwithe through its zone line.
//! generation: titanium
//! stage: zone
//! source: p99-2026-12-17 session 4, 21:30:05-21:30:12Z
//! ---
//! 0.000 S 0920 0a0b0c
//! 0.120 C 0d0e -
//! ```
//!
//! Each packet line gives the seconds since the clip's first packet, the
//! direction (`S` from the server, `C` from the client), the opcode in hex
//! and the body in hex (`-` when empty).

use crate::capture::{Direction, Stage};
use anyhow::{bail, ensure, Context, Result};
use eq_network_game::GameDialect;
use std::fmt::Write as _;

/// One packet of a clip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipPacket {
    /// Milliseconds since the clip's first packet.
    pub millis: u64,
    /// Which way it went.
    pub direction: Direction,
    /// Its application opcode.
    pub opcode: u16,
    /// Its body, without the opcode.
    pub body: Vec<u8>,
}

/// A labeled clip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clip {
    /// What it shows, as a path: `area/what`, such as `zoning/felwithe-out`.
    pub label: String,
    /// One or two sentences on what happens in it.
    pub about: String,
    /// The client generation that spoke it.
    pub generation: GameDialect,
    /// The kind of server.
    pub stage: Stage,
    /// Which capture and session it came from, without names or addresses.
    pub source: String,
    /// Its packets, in order.
    pub packets: Vec<ClipPacket>,
}

/// The word a clip writes for a generation.
#[must_use]
pub const fn generation_word(generation: GameDialect) -> &'static str {
    match generation {
        GameDialect::Titanium => "titanium",
        GameDialect::EqMac => "eqmac",
        GameDialect::Rof2 => "rof2",
    }
}

/// The generation a clip's word names.
#[must_use]
pub fn generation_from_word(word: &str) -> Option<GameDialect> {
    [GameDialect::Titanium, GameDialect::EqMac, GameDialect::Rof2]
        .into_iter()
        .find(|generation| generation_word(*generation) == word)
}

impl Clip {
    /// Reads a clip file's text.
    ///
    /// # Errors
    /// Returns an error naming the line that is not a clip's.
    pub fn parse(text: &str) -> Result<Self> {
        let mut fields = std::collections::HashMap::new();
        let mut lines = text.lines().enumerate();
        for (number, line) in lines.by_ref() {
            let line = line.trim_end();
            if line == "---" {
                break;
            }
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (key, value) = line
                .split_once(':')
                .with_context(|| format!("line {}: expected `key: value`", number + 1))?;
            fields.insert(key.trim().to_owned(), value.trim().to_owned());
        }
        let field = |key: &str| {
            fields
                .get(key)
                .cloned()
                .with_context(|| format!("clip has no `{key}`"))
        };
        let generation = field("generation")?;
        let stage = field("stage")?;
        let mut packets = Vec::new();
        for (number, line) in lines {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            packets.push(
                packet_line(line).with_context(|| format!("line {}: bad packet", number + 1))?,
            );
        }
        Ok(Self {
            label: field("label")?,
            about: field("about")?,
            generation: generation_from_word(&generation)
                .with_context(|| format!("unknown generation `{generation}`"))?,
            stage: Stage::from_word(&stage).with_context(|| format!("unknown stage `{stage}`"))?,
            source: field("source")?,
            packets,
        })
    }

    /// The clip file's text.
    #[must_use]
    pub fn to_text(&self) -> String {
        let mut text =
            String::from("# An eq-network replay clip: see crates/eq-network-replay/README.md.\n");
        for (key, value) in [
            ("label", self.label.as_str()),
            ("about", self.about.as_str()),
            ("generation", generation_word(self.generation)),
            ("stage", self.stage.word()),
            ("source", self.source.as_str()),
        ] {
            let _ = writeln!(text, "{key}: {value}");
        }
        text.push_str("---\n");
        for packet in &self.packets {
            let body = if packet.body.is_empty() {
                "-".to_owned()
            } else {
                hex::encode(&packet.body)
            };
            let _ = writeln!(
                text,
                "{}.{:03} {} {:04x} {body}",
                packet.millis / 1000,
                packet.millis % 1000,
                packet.direction.letter(),
                packet.opcode
            );
        }
        text
    }
}

fn packet_line(line: &str) -> Result<ClipPacket> {
    let mut words = line.split_whitespace();
    let (Some(time), Some(direction), Some(opcode), Some(body), None) = (
        words.next(),
        words.next(),
        words.next(),
        words.next(),
        words.next(),
    ) else {
        bail!("expected `seconds direction opcode body`");
    };
    let (seconds, millis) = time.split_once('.').context("time needs milliseconds")?;
    ensure!(millis.len() == 3, "time needs three decimals");
    Ok(ClipPacket {
        millis: seconds.parse::<u64>()? * 1000 + millis.parse::<u64>()?,
        direction: match direction {
            "S" => Direction::Server,
            "C" => Direction::Client,
            other => bail!("unknown direction `{other}`"),
        },
        opcode: u16::from_str_radix(opcode, 16)?,
        body: if body == "-" {
            Vec::new()
        } else {
            hex::decode(body)?
        },
    })
}
