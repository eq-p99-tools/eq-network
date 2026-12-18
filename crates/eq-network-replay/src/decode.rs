//! What eq-network's decoders read from each packet, as text that a replay
//! test compares with what it read before.

use crate::capture::{Direction, Stage};
use crate::clip::{generation_word, Clip};
use eq_network_game::{channels, characters, chat, message, rules, world, GameDialect};
use std::fmt::Write as _;

/// What the decoders of a generation and stage read from one server
/// packet: one line per thing read. Empty when no decoder reads it.
#[must_use]
pub fn server_packet(
    generation: GameDialect,
    stage: Stage,
    opcode: u16,
    body: &[u8],
) -> Vec<String> {
    let mut read = Vec::new();
    match (generation, stage) {
        (GameDialect::Titanium, Stage::World) => titanium_world(opcode, body, &mut read),
        // Login packets are never kept; other generations' world packets
        // are not read here yet.
        (_, Stage::Login | Stage::World) => (),
        (GameDialect::Titanium, Stage::Zone) => {
            read.extend(
                message::titanium(opcode, body)
                    .iter()
                    .map(|m| format!("{m:?}")),
            );
        }
        (GameDialect::EqMac, Stage::Zone) => {
            read.extend(
                message::eqmac(opcode, body)
                    .iter()
                    .map(|m| format!("{m:?}")),
            );
        }
        (GameDialect::Rof2, Stage::Zone) => {
            read.extend(message::rof2(opcode, body).iter().map(|m| format!("{m:?}")));
        }
    }
    if stage != Stage::Login {
        match chat::parse_for(generation, opcode, body, false) {
            Ok(Some(event)) => read.push(format!("chat {event:?}")),
            Ok(None) => (),
            Err(error) => read.push(format!("chat error: {error:#}")),
        }
    }
    read
}

/// The world server's packets the Titanium session reads.
fn titanium_world(opcode: u16, body: &[u8], read: &mut Vec<String>) {
    let mut tell = |what: &str, text: String| read.push(format!("{what} {text}"));
    match opcode {
        0x4513 => tell(
            "characters",
            format!("{:?}", characters::decode(GameDialect::Titanium, body)),
        ),
        rules::TITANIUM_LOG_SERVER_OPCODE => {
            tell(
                "world name",
                format!("{:?}", world::titanium_world_name(body)),
            );
            tell("rules", format!("{:?}", rules::titanium_rules(body)));
        }
        rules::TITANIUM_EXPANSIONS_OPCODE => {
            tell("expansions", format!("{:?}", rules::expansions(body)));
        }
        _ => {
            if let Some(offer) = channels::titanium(opcode, body).transpose() {
                tell("chat server", format!("{offer:?}"));
            }
        }
    }
}

/// The replay text of a clip: for each server packet, its place, time,
/// opcode and size, then what the decoders read from it.
#[must_use]
pub fn replay(clip: &Clip) -> String {
    let mut text = format!(
        "# What eq-network reads from {} ({} {}). Regenerate with\n\
         # `BLESS=1 cargo test -p eq-network-replay` and review the diff.\n",
        clip.label,
        generation_word(clip.generation),
        clip.stage.word()
    );
    for (index, packet) in clip.packets.iter().enumerate() {
        if packet.direction != Direction::Server {
            let _ = writeln!(
                text,
                "[{index}] {}.{:03} C {:#06x}, {} bytes (sent, not read)",
                packet.millis / 1000,
                packet.millis % 1000,
                packet.opcode,
                packet.body.len()
            );
            continue;
        }
        let _ = writeln!(
            text,
            "[{index}] {}.{:03} S {:#06x}, {} bytes",
            packet.millis / 1000,
            packet.millis % 1000,
            packet.opcode,
            packet.body.len()
        );
        let read = server_packet(clip.generation, clip.stage, packet.opcode, &packet.body);
        if read.is_empty() {
            text.push_str("  (nothing read)\n");
        }
        for line in read {
            let _ = writeln!(text, "  {line}");
        }
    }
    text
}
