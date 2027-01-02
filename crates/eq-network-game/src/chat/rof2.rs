//! The `RoF2` client's chat, as stock `EQEmu` sends it (6.521).

use super::{
    channel_event, message_for, nonempty_text, text, ChannelParts, ChatEvent, CommunicationOpcode,
    Reading,
};
use crate::read::{between, word};
use anyhow::{ensure, Result};

/// The numbers `RoF2`'s chat reads (6.521), for the session's coverage
/// table.
pub const READS: [u16; 9] = [
    0x0c22, 0x2b2d, 0x373b, 0x0083, 0x1024, 0x213f, 0x3e13, 0x4f1f, 0x43af,
];

/// What stock `EQEmu` sends under each number
/// (`utils/patches/patch_RoF2.conf`; 6.521).
pub(super) const fn opcode(value: u16) -> CommunicationOpcode {
    match value {
        0x0c22 => CommunicationOpcode::Motd,
        0x2b2d => CommunicationOpcode::ChannelMessage,
        0x373b => CommunicationOpcode::Emote,
        0x0083 => CommunicationOpcode::SpecialMessage,
        0x1024 => CommunicationOpcode::FormattedMessage,
        0x213f => CommunicationOpcode::SimpleMessage,
        0x3e13 => CommunicationOpcode::GuildMotd,
        0x4f1f => CommunicationOpcode::GuildMotdReply,
        0x43af => CommunicationOpcode::ColoredText,
        value => CommunicationOpcode::Unknown(value),
    }
}

/// The longest name the server's 64-byte fields hold, its terminator aside.
const NAME_LIMIT: usize = 63;

/// A `RoF2` client's channel message as the server's decoder reads it
/// (`DECODE(OP_ChannelMessage)`, inferred from `EQEmu`'s source; the order
/// was also the one a live `RoF2` world answered): the sender and the
/// target, each ended by a NUL, a skipped word, the language, the channel, a
/// skipped word and byte, the skill, and the text ended by a NUL. The
/// server's fields hold 63 bytes of name; the text's limit is Titanium's,
/// inferred. Item links are written another way on this wire and are not
/// built, so a message carrying the link mark is refused rather than sent
/// as text.
///
/// # Errors
/// Refuses an empty or NUL-bearing text, text past the limit, a link, and
/// a sender or recipient that is empty, holds a NUL or does not fit.
pub(super) fn outbound(
    message: &super::OutboundChat,
    sender: &str,
    tongue: super::Tongue,
) -> Result<Vec<u8>> {
    let text = message.message();
    ensure!(!text.is_empty(), "chat message must not be empty");
    ensure!(!text.contains('\0'), "chat message must not contain NUL");
    ensure!(
        !text.contains('\u{12}'),
        "RoF2 item links are not built yet"
    );
    ensure!(
        text.len() <= super::outbound_text_limit(crate::GameDialect::Rof2),
        "chat message exceeds server field size"
    );
    let fits = |name: &str| !name.is_empty() && name.len() <= NAME_LIMIT && !name.contains('\0');
    ensure!(fits(sender), "sender exceeds protocol field size");
    let target = message.recipient().unwrap_or("");
    ensure!(
        message.recipient().is_none() || fits(target),
        "tell recipient exceeds protocol field size"
    );
    let mut body = Vec::with_capacity(sender.len() + target.len() + text.len() + 27);
    body.extend_from_slice(sender.as_bytes());
    body.push(0);
    body.extend_from_slice(target.as_bytes());
    body.push(0);
    body.extend_from_slice(&0u32.to_le_bytes());
    body.extend_from_slice(&u32::from(tongue.language).to_le_bytes());
    body.extend_from_slice(&u32::from(message.channel()).to_le_bytes());
    body.extend_from_slice(&0u32.to_le_bytes());
    body.push(0);
    body.extend_from_slice(&tongue.skill.to_le_bytes());
    body.extend_from_slice(text.as_bytes());
    body.push(0);
    Ok(body)
}

/// The bytes after a `RoF2` channel message's text: `ENCODE(OP_ChannelMessage)`
/// writes three words, a 16-bit word and a byte, all zero.
const CHANNEL_TAIL: usize = 15;

/// `RoF2`'s channel message, as `ENCODE(OP_ChannelMessage)` writes it
/// (6.521): the sender and the target, each ended by a NUL; a word the
/// encoder writes as 0, the language, the channel, another 0 word and a 0
/// byte; the skill; the text, ended by a NUL; and 15 zero bytes. The
/// encoder's zeros carry nothing from the server and are not read, the
/// tail's included: its length is checked, and a nonzero byte there is
/// ignored, as the encoder writes only zeros. Each
/// name comes from a 64-byte field of the server's, so one past 63 bytes
/// cannot come from it.
///
/// # Errors
/// Refuses a name or text that does not end inside the body, a name past 63
/// bytes, a cut field, and a body that is not exactly the text's end and
/// the 15-byte tail.
pub(super) fn channel_message(opcode: u16, body: &[u8], include_raw: bool) -> Result<ChatEvent> {
    let ended = |from: usize| -> Option<usize> {
        body.get(from..)?
            .iter()
            .position(|&byte| byte == 0)
            .map(|length| from + length)
    };
    let sender_end =
        ended(0).ok_or_else(|| anyhow::anyhow!("unterminated RoF2 channel message name"))?;
    let target_end = ended(sender_end + 1)
        .ok_or_else(|| anyhow::anyhow!("unterminated RoF2 channel message name"))?;
    ensure!(
        sender_end <= NAME_LIMIT && target_end - sender_end - 1 <= NAME_LIMIT,
        "RoF2 channel message name too long"
    );
    let fixed = target_end + 1;
    let text_start = fixed + 21;
    ensure!(body.len() > text_start, "truncated RoF2 channel message");
    let text_end = ended(text_start)
        .ok_or_else(|| anyhow::anyhow!("unterminated RoF2 channel message text"))?;
    ensure!(
        body.len() == text_end + 1 + CHANNEL_TAIL,
        "invalid RoF2 channel message length"
    );
    Ok(channel_event(
        ChannelParts {
            opcode,
            body,
            message: message_for(
                Reading::Rof2,
                between(body, text_start, text_end + 1)?,
                include_raw,
            ),
            channel: word(body, fixed + 8)?,
            sender: text(between(body, 0, sender_end)?),
            target: nonempty_text(between(body, sender_end + 1, target_end)?),
            language: word(body, fixed + 4)?,
            skill: word(body, fixed + 17)?,
        },
        include_raw,
    ))
}
