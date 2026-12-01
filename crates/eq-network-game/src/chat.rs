use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

use crate::read::{between, byte, half, rest, until_nul, word};
use crate::GameDialect;

const TITANIUM_CHANNEL_MESSAGE_HEADER: usize = 148;
const MAC_CHANNEL_MESSAGE_HEADER: usize = 136;
const MAX_OUTBOUND_MESSAGE: usize = 4095;
const MAX_MAC_OUTBOUND_MESSAGE: usize = 2043;
const STML_ENTITIES: &[(&[u8], char)] = &[
    (b"&AMP;", '&'),
    (b"&PCT;", '%'),
    (b"&LT;", '<'),
    (b"&GT;", '>'),
    (b"&QUOT;", '"'),
    (b"&NBSP;", ' '),
];

/// A server chat handler that rewrites each Titanium item-link body before
/// copying the message into its own fixed buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkExpansion {
    /// Bytes the server's rewrite adds to each link body.
    pub per_link: usize,
    /// The longest message, in bytes, the server's buffer holds after it.
    pub limit: usize,
}

impl LinkExpansion {
    /// Stock `EQEmu`: `TitaniumToServerSayLink` expands each 45-byte body to 56
    /// bytes, and `ChannelMessageReceived` copies into `char message[4096]`.
    pub const EQEMU_TITANIUM: Self = Self {
        per_link: 11,
        limit: 4095,
    };

    /// Whether a message of `wire_len` bytes carrying `links` item links still
    /// fits the server's buffer after the rewrite.
    #[must_use]
    pub const fn fits(self, wire_len: usize, links: usize) -> bool {
        wire_len.saturating_add(self.per_link.saturating_mul(links)) <= self.limit
    }
}

/// Stable names for communication channels emitted by the client.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ChannelName {
    /// Guild chat.
    #[serde(alias = "gu", alias = "/gu")]
    Guild,
    /// Group chat.
    Group,
    /// Zone-wide shout chat.
    Shout,
    /// Zone-wide auction chat.
    #[serde(alias = "auc", alias = "/auc")]
    Auction,
    /// Zone-wide out-of-character chat.
    #[serde(alias = "/ooc")]
    Ooc,
    /// Server broadcast.
    Broadcast,
    /// Direct tell.
    Tell,
    /// The server's echo of a tell the player sent: its sender is the
    /// player and its target the one told.
    TellEcho,
    /// Local say chat.
    Say,
    /// Game-master say message.
    GmSay,
    /// Raid chat.
    Raid,
    /// Emote text.
    Emote,
    /// Server message of the day.
    Motd,
    /// Formatted or special system message.
    System,
    /// Guild message of the day, as the server sends it at zone entry and
    /// when an officer changes it. The official client shows it only when
    /// its text differs from the one it showed last (`EQEmu`'s
    /// `Client::SendGuildMOTD`, `zone/guild.cpp`).
    GuildMotd,
    /// Guild message of the day as `/getguildmotd` asked for it, which the
    /// official client always shows.
    GuildMotdReply,
    /// Unrecognized channel identifier retained for forward compatibility.
    Unknown,
}

/// A chat message the logged-in character can send through the zone server.
/// The tongue it is spoken in travels beside it ([`Tongue`]); tells carry
/// their recipient explicitly.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum OutboundChat {
    /// Send text to guild chat.
    Guild(String),
    /// Send text to group chat.
    Group(String),
    /// Send text to zone-wide shout chat.
    Shout(String),
    /// Send text to zone-wide auction chat.
    Auction(String),
    /// Send text to zone-wide out-of-character chat.
    Ooc(String),
    /// Send a direct tell.
    Tell {
        /// Receiving character name.
        recipient: String,
        /// Message text.
        message: String,
    },
    /// Send text to nearby characters.
    Say(String),
    /// Send text to raid chat.
    Raid(String),
}

impl OutboundChat {
    const fn channel(&self) -> u16 {
        match self {
            Self::Guild(_) => 0,
            Self::Group(_) => 2,
            Self::Shout(_) => 3,
            Self::Auction(_) => 4,
            Self::Ooc(_) => 5,
            Self::Tell { .. } => 7,
            Self::Say(_) => 8,
            Self::Raid(_) => 15,
        }
    }

    fn message(&self) -> &str {
        match self {
            Self::Guild(message)
            | Self::Group(message)
            | Self::Shout(message)
            | Self::Auction(message)
            | Self::Ooc(message)
            | Self::Say(message)
            | Self::Raid(message)
            | Self::Tell { message, .. } => message,
        }
    }

    fn recipient(&self) -> Option<&str> {
        match self {
            Self::Tell { recipient, .. } => Some(recipient),
            _ => None,
        }
    }
}

/// The tongue a message is spoken in, by the servers' number for it (0 the
/// common tongue, 1 to 24 the others the profile lists), and the skill the
/// message carries in it.
///
/// What the Titanium program writes is read (R49-4b, 0x497be2 and
/// 0x5ed550): the speaker's skill byte less the intoxication shifted right
/// by two, never below 0; 100 for a game master, and -1 (all bits set) for a
/// game master when the world's log-server word 0 is nonzero. The same
/// language and skill go out on every channel. `EQEmu` and TAKP take the
/// language from the packet but ignore its skill, using the speaker's own
/// from their records, and both turn out-of-character, GM, broadcast and
/// petition chat back to the common tongue themselves
/// (`Client::ChannelMessageReceived`). The `EQMac` program is not read: its
/// field is written the same way, cut to 16 bits (inferred).
///
/// A tongue is only ever the common one or one the player's profile gives
/// them skill in ([`Tongue::spoken`]): no caller names a language or a
/// skill of its own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Tongue {
    /// The language, by the servers' number.
    language: u8,
    /// The skill the message carries, as the wire's word.
    skill: u32,
}

/// What the program knows of the speaker beyond the profile when it words a
/// tongue's skill (read R49-4b).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Speaker {
    /// The player's own spawn carries the GM flag (Titanium's spawn +0x256,
    /// as read R49-4 takes it).
    pub game_master: bool,
    /// The world's log-server word 0 is nonzero
    /// ([`crate::rules::WorldRules::language_zero_selector`]), which turns a
    /// game master's skill to -1.
    pub log_server_word_zero: bool,
}

impl Tongue {
    /// The common tongue at full skill, which every message was sent in
    /// before languages were chosen.
    pub const COMMON: Self = Self {
        language: 0,
        skill: 100,
    };

    /// The language, by the servers' number.
    #[must_use]
    pub const fn language(self) -> u8 {
        self.language
    }

    /// The skill the message carries, as the wire's word (`u32::MAX` for
    /// -1).
    #[must_use]
    pub const fn skill(self) -> u32 {
        self.skill
    }

    /// The tongue the player speaks a language in, as the program words it
    /// for a typed line: the profile's skill less the intoxication shifted
    /// right by two, floored at 0, or a game master's 100 or -1. Language 0
    /// is worded the same way. None when the profile has no languages,
    /// lacks this one, or holds no skill in it.
    #[must_use]
    pub fn spoken(
        player: &crate::world::PlayerState,
        language: u8,
        speaker: Speaker,
    ) -> Option<Self> {
        let drunk = player.intoxication.unwrap_or(0) >> 2;
        Self::worded(player, language, speaker, drunk)
    }

    /// The tongue the program's automatic away reply goes in: the profile's
    /// skill as it is, with no intoxication taken off, or a game master's
    /// 100 (read R49-4b). None as for [`Tongue::spoken`].
    #[must_use]
    pub fn unslurred(
        player: &crate::world::PlayerState,
        language: u8,
        game_master: bool,
    ) -> Option<Self> {
        let speaker = Speaker {
            game_master,
            log_server_word_zero: false,
        };
        Self::worded(player, language, speaker, 0)
    }

    fn worded(
        player: &crate::world::PlayerState,
        language: u8,
        speaker: Speaker,
        drunk: u32,
    ) -> Option<Self> {
        let skill = *player.languages.as_ref()?.get(usize::from(language))?;
        if skill == 0 {
            return None;
        }
        let skill = match speaker {
            Speaker {
                game_master: true,
                log_server_word_zero: true,
            } => u32::MAX,
            Speaker {
                game_master: true, ..
            } => 100,
            Speaker { .. } => u32::from(skill).saturating_sub(drunk),
        };
        Some(Self { language, skill })
    }
}

/// Escape literal percent signs as Titanium's command path does before chat
/// reaches the wire packet.
pub(crate) fn encode_chat_text(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for character in text.chars() {
        if character == '%' {
            encoded.push_str("&PCT;");
        } else {
            encoded.push(character);
        }
    }
    encoded
}

/// Return the encoded byte length of chat text for one game dialect.
///
/// This includes client-generation escaping within the message field, but not
/// the fixed channel-message header, terminator, or trailer.
#[must_use]
pub fn outbound_text_len(dialect: GameDialect, text: &str) -> usize {
    match dialect {
        GameDialect::Titanium => encode_chat_text(text).len(),
        // Titanium's, inferred for RoF2 (6.489).
        GameDialect::Rof2 => outbound_text_len(GameDialect::Titanium, text),
        GameDialect::EqMac => text.len(),
    }
}

/// Return the largest encoded chat-text field accepted by one game dialect.
#[must_use]
pub const fn outbound_text_limit(dialect: GameDialect) -> usize {
    match dialect {
        GameDialect::Titanium => MAX_OUTBOUND_MESSAGE,
        // Titanium's, inferred for RoF2 (6.489).
        GameDialect::Rof2 => outbound_text_limit(GameDialect::Titanium),
        // EQMac adds four bytes after the terminator; this keeps the complete
        // variable region within the server's 2048-byte bound.
        GameDialect::EqMac => MAX_MAC_OUTBOUND_MESSAGE,
    }
}

/// The chat packet layouts this module reads and writes, one for each client
/// generation that has them. A generation without one is refused here, before
/// any of its bytes are read or written.
#[derive(Clone, Copy)]
enum Layout {
    Titanium,
    EqMac,
}

impl Layout {
    fn of(generation: GameDialect) -> Result<Self> {
        match generation {
            GameDialect::Titanium => Ok(Self::Titanium),
            GameDialect::EqMac => Ok(Self::EqMac),
            GameDialect::Rof2 => anyhow::bail!("not built for RoF2 yet"),
        }
    }
}

/// The numbers `RoF2`'s chat reads (6.521), for the session's coverage
/// table.
pub const ROF2_READS: [u16; 9] = [
    0x0c22, 0x2b2d, 0x373b, 0x0083, 0x1024, 0x213f, 0x3e13, 0x4f1f, 0x43af,
];

/// The chat packet layouts this module reads, one for each client
/// generation. `RoF2`'s are stock `EQEmu`'s (6.521): its channel message is
/// its own, and its other lines keep Titanium's shape with links of 56
/// characters.
#[derive(Clone, Copy)]
enum Reading {
    Titanium,
    EqMac,
    Rof2,
}

impl Reading {
    const fn of(generation: GameDialect) -> Self {
        match generation {
            GameDialect::Titanium => Self::Titanium,
            GameDialect::EqMac => Self::EqMac,
            GameDialect::Rof2 => Self::Rof2,
        }
    }
}

/// Encode a client-to-zone `ChannelMessage_Struct` in the common tongue for
/// the selected client family.
///
/// # Errors
///
/// Returns an error when the sender, recipient, or message cannot be represented
/// by the selected client packet layout.
pub fn encode_outbound_for(
    protocol: GameDialect,
    message: &OutboundChat,
    sender: &str,
) -> Result<Vec<u8>> {
    encode_outbound_in(protocol, message, sender, Tongue::COMMON)
}

/// Encode a client-to-zone `ChannelMessage_Struct` spoken in `tongue` for
/// the selected client family. Which channels carry a chosen tongue is the
/// caller's choice; the servers turn the channels that take none back to the
/// common tongue themselves.
///
/// # Errors
///
/// Returns an error when the sender, recipient, or message cannot be represented
/// by the selected client packet layout.
#[expect(
    clippy::indexing_slicing,
    reason = "the buffer is sized from the text, and both names are checked against their 64-byte fields"
)]
pub fn encode_outbound_in(
    protocol: GameDialect,
    message: &OutboundChat,
    sender: &str,
    tongue: Tongue,
) -> Result<Vec<u8>> {
    let layout = Layout::of(protocol)?;
    let message_text = message.message();
    ensure!(!message_text.is_empty(), "chat message must not be empty");
    ensure!(
        !message_text.contains('\0'),
        "chat message must not contain NUL"
    );
    let wire_text = match layout {
        Layout::Titanium => encode_chat_text(message_text),
        Layout::EqMac => message_text.to_owned(),
    };
    ensure!(
        wire_text.len() <= outbound_text_limit(protocol),
        "chat message exceeds server field size"
    );
    ensure!(
        !sender.is_empty() && sender.len() < 64 && !sender.contains('\0'),
        "sender exceeds protocol field size"
    );

    let header = match layout {
        Layout::Titanium => TITANIUM_CHANNEL_MESSAGE_HEADER,
        Layout::EqMac => MAC_CHANNEL_MESSAGE_HEADER,
    };
    // The EQMac PC client includes four zero bytes after the message terminator.
    let trailer = match layout {
        Layout::Titanium => 0,
        Layout::EqMac => 4,
    };
    let mut body = vec![0; header + wire_text.len() + 1 + trailer];
    if let Some(recipient) = message.recipient() {
        ensure!(
            !recipient.is_empty() && recipient.len() < 64 && !recipient.contains('\0'),
            "tell recipient exceeds protocol field size"
        );
        body[..recipient.len()].copy_from_slice(recipient.as_bytes());
    }
    body[64..64 + sender.len()].copy_from_slice(sender.as_bytes());
    // The language, the channel, two unknown words left zero, then the skill.
    match layout {
        Layout::Titanium => {
            body[128..132].copy_from_slice(&u32::from(tongue.language).to_le_bytes());
            body[132..136].copy_from_slice(&u32::from(message.channel()).to_le_bytes());
            body[144..148].copy_from_slice(&tongue.skill.to_le_bytes());
        }
        Layout::EqMac => {
            body[128..130].copy_from_slice(&u16::from(tongue.language).to_le_bytes());
            body[130..132].copy_from_slice(&message.channel().to_le_bytes());
            // The EQMac field is 16 bits: the word cut to them (inferred).
            body[134..136].copy_from_slice(&tongue.skill.to_le_bytes()[..2]);
        }
    }
    body[header..header + wire_text.len()].copy_from_slice(wire_text.as_bytes());
    Ok(body)
}

/// Encode the established Titanium/P99 chat layout.
///
/// # Errors
///
/// Returns an error when the sender, recipient, or message cannot be represented
/// by the Titanium packet layout.
pub fn encode_outbound(message: &OutboundChat, sender: &str) -> Result<Vec<u8>> {
    encode_outbound_for(GameDialect::Titanium, message, sender)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CommunicationOpcode {
    Motd,
    ChannelMessage,
    Emote,
    SpecialMessage,
    FormattedMessage,
    SimpleMessage,
    GuildMotd,
    GuildMotdReply,
    ColoredText,
    MultiLineMessage,
    SpellText,
    SpellTextStringId,
    /// `EQMac`'s `OP_InterruptCast`, a line only when it says a discipline
    /// is ready ([`crate::spells::DISCIPLINE_READY`]); the spells reader
    /// takes every other.
    DisciplineReady,
    Unknown(u16),
}

impl CommunicationOpcode {
    const fn for_protocol(layout: Reading, value: u16) -> Self {
        match layout {
            Reading::Titanium => match value {
                0x024d => Self::Motd,
                0x1004 => Self::ChannelMessage,
                0x547a => Self::Emote,
                0x2372 => Self::SpecialMessage,
                0x5a48 => Self::FormattedMessage,
                0x673c => Self::SimpleMessage,
                0x475a => Self::GuildMotd,
                crate::guild::MOTD_REPLY_OPCODE => Self::GuildMotdReply,
                0x0b2d => Self::ColoredText,
                value => Self::Unknown(value),
            },
            Reading::EqMac => match value {
                0xdd41 => Self::Motd,
                0x0741 => Self::ChannelMessage,
                0x1540 => Self::Emote,
                0x8041 => Self::SpecialMessage,
                0x3642 => Self::FormattedMessage,
                0x0442 => Self::GuildMotd,
                0x1440 => Self::MultiLineMessage,
                0xd341 => Self::SpellText,
                0x4142 => Self::SpellTextStringId,
                crate::spells::EQMAC_INTERRUPT_OPCODE => Self::DisciplineReady,
                value => Self::Unknown(value),
            },
            // Stock `EQEmu`'s (`utils/patches/patch_RoF2.conf`; 6.521).
            Reading::Rof2 => match value {
                0x0c22 => Self::Motd,
                0x2b2d => Self::ChannelMessage,
                0x373b => Self::Emote,
                0x0083 => Self::SpecialMessage,
                0x1024 => Self::FormattedMessage,
                0x213f => Self::SimpleMessage,
                0x3e13 => Self::GuildMotd,
                0x4f1f => Self::GuildMotdReply,
                0x43af => Self::ColoredText,
                value => Self::Unknown(value),
            },
        }
    }
}

/// The channel a server echoes a tell the player sent on, so that it shows
/// on their own client: `EQEmu` on the Titanium wire, and TAKP on the
/// `EQMac` wire (`ChatChannel_TellEcho` in TAKP's `common/eq_constants.h`,
/// sent back through `ChannelMessageSend` in its `zone/worldserver.cpp`
/// once the tell is delivered).
const TELL_ECHO: u32 = 14;

/// Map a wire channel ID to its stable JSON name while preserving unknown IDs.
#[must_use]
pub const fn channel_name(id: u32) -> ChannelName {
    match id {
        0 => ChannelName::Guild,
        2 => ChannelName::Group,
        3 => ChannelName::Shout,
        4 => ChannelName::Auction,
        5 => ChannelName::Ooc,
        6 => ChannelName::Broadcast,
        7 => ChannelName::Tell,
        8 => ChannelName::Say,
        11 => ChannelName::GmSay,
        15 => ChannelName::Raid,
        22 => ChannelName::Emote,
        _ => ChannelName::Unknown,
    }
}

/// A Titanium special message: the speak mode, the journal mode and the
/// language, the message type, the spawn it is meant for, the speaker's name
/// (empty on a plain server line), twelve unused bytes, then the text.
fn titanium_special(
    layout: Reading,
    opcode: u16,
    body: &[u8],
    include_raw: bool,
) -> Result<ChatEvent> {
    ensure!(body.len() >= 24, "truncated SpecialMesg");
    let sender = cstr(rest(body, 11)?);
    let offset = 11 + sender.len() + 1 + 12;
    ensure!(offset < body.len(), "truncated SpecialMesg text");
    let mut event = ChatEvent::new(opcode, body, ChannelName::System, include_raw)
        .with_message(message_for(layout, rest(body, offset)?, include_raw));
    // A plain server line names no speaker.
    event.sender = (!sender.is_empty()).then(|| String::from_utf8_lossy(sender).into_owned());
    event.speak_mode = Some(SpeakMode::from_byte(byte(body, 0)?));
    event.journal_mode = Some(byte(body, 1)?);
    event.language = Some(byte(body, 2)?);
    event.message_type = Some(word(body, 3)?);
    event.target_spawn_id = Some(word(body, 7)?);
    Ok(event)
}

/// Titanium's coloured text (`ColoredText_Struct`): a colour, which is a
/// message type or, below 256, a consider colour, then NUL-terminated text
/// with the links and markup of any other line.
fn colored_text(layout: Reading, opcode: u16, body: &[u8], include_raw: bool) -> Result<ChatEvent> {
    ensure!(body.len() >= 5, "truncated ColoredText");
    ensure!(rest(body, 4)?.contains(&0), "unterminated ColoredText");
    let mut event = ChatEvent::new(opcode, body, ChannelName::System, include_raw)
        .with_message(message_for(layout, rest(body, 4)?, include_raw));
    event.message_type = Some(word(body, 0)?);
    Ok(event)
}

/// `EQMac`'s text from the world for one player, which the zone sizes to
/// the text with no NUL; one ends it if it comes. Nothing in TAKP's or
/// Quarm's world sends it today; the zones only relay it.
fn eqmac_world_text(opcode: u16, body: &[u8], include_raw: bool) -> ChatEvent {
    let text = message_for(Reading::EqMac, body, include_raw);
    ChatEvent::new(opcode, body, ChannelName::System, include_raw).with_message(text)
}

/// An `EQMac` spell line another client sent, which TAKP and Quarm pass on
/// as it came: the spawn it is about (16 bits), then the text.
fn eqmac_spell_text(opcode: u16, body: &[u8], include_raw: bool) -> Result<ChatEvent> {
    ensure!(body.len() > 2, "truncated SpellTextMessage");
    let mut event = ChatEvent::new(opcode, body, ChannelName::System, include_raw)
        .with_message(message_for(Reading::EqMac, rest(body, 2)?, include_raw));
    event.source_spawn_id = nonzero_spawn(half(body, 0)?);
    Ok(event)
}

/// TAKP's spell line by string number: the caster (16 bits), the string
/// (32), then its one argument, the caster's name, NUL-terminated.
fn eqmac_spell_text_by_number(opcode: u16, body: &[u8], include_raw: bool) -> Result<ChatEvent> {
    ensure!(body.len() > 6, "truncated SpellTextMessageStringID");
    ensure!(
        rest(body, 6)?.contains(&0),
        "unterminated SpellTextMessageStringID"
    );
    let caster_name = message_for(Reading::EqMac, rest(body, 6)?, include_raw);
    let mut event = ChatEvent::new(opcode, body, ChannelName::System, include_raw);
    event.string_id = Some(word(body, 2)?);
    event.arguments = Some(vec![caster_name]);
    event.source_spawn_id = nonzero_spawn(half(body, 0)?);
    Ok(event)
}

/// A spawn a line names, None for 0.
fn nonzero_spawn(spawn_id: u16) -> Option<u32> {
    (spawn_id != 0).then_some(u32::from(spawn_id))
}

fn cstr(bytes: &[u8]) -> &[u8] {
    until_nul(bytes)
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(cstr(bytes)).into_owned()
}

fn nonempty_text(bytes: &[u8]) -> Option<String> {
    match text(bytes) {
        value if value.is_empty() => None,
        value => Some(value),
    }
}

/// Decode the named entities used by `EverQuest`'s STML text in a single pass.
/// Unverified and incomplete entities remain unchanged.
fn display_text(bytes: &[u8]) -> String {
    let mut readable = String::new();
    let mut plain_start = 0;
    let mut position = 0;
    while position < bytes.len() {
        let entity = if bytes.get(position) == Some(&b'&') {
            STML_ENTITIES.iter().find_map(|&(entity, replacement)| {
                let end = position + entity.len();
                (bytes
                    .get(position..end)
                    .is_some_and(|candidate| candidate.eq_ignore_ascii_case(entity)))
                .then_some((end, replacement))
            })
        } else {
            None
        };

        if let Some((end, replacement)) = entity {
            readable.push_str(&String::from_utf8_lossy(
                bytes.get(plain_start..position).unwrap_or_default(),
            ));
            readable.push(replacement);
            position = end;
            plain_start = end;
        } else {
            position += 1;
        }
    }
    readable.push_str(&String::from_utf8_lossy(
        bytes.get(plain_start..).unwrap_or_default(),
    ));
    readable
}

fn hex_number(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0, |value, byte| {
        let digit = match byte {
            b'0'..=b'9' => byte - b'0',
            b'a'..=b'f' => byte - b'a' + 10,
            b'A'..=b'F' => byte - b'A' + 10,
            _ => 0,
        };
        value * 16 + u32::from(digit)
    })
}

fn item_id(layout: Reading, body: &[u8]) -> u32 {
    let digits = body.get(1..).unwrap_or_default();
    match layout {
        // `RoF2`'s 56-character body keeps the item at digits 1 to 5
        // (`common/say_link.cpp`).
        Reading::Titanium | Reading::Rof2 => hex_number(digits.get(..5).unwrap_or_default()),
        Reading::EqMac => std::str::from_utf8(digits)
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or_else(|| hex_number(digits)),
    }
}

/// One item link extracted from a decoded chat message.
#[derive(Clone, Debug, Serialize)]
pub struct ItemLink {
    /// Exact link body between the wire delimiters.
    pub body: String,
    /// Human-readable item label.
    pub text: String,
    /// Inclusive/exclusive offsets in the original wire bytes, including delimiters.
    pub start: usize,
    /// Exclusive byte offset after the link's closing wire delimiter.
    pub end: usize,
    /// Inclusive/exclusive UTF-8 byte offsets of the label in `Message::text`.
    pub text_start: usize,
    /// Exclusive UTF-8 byte offset of the label in `Message::text`.
    pub text_end: usize,
    /// Numeric item identifier decoded for the selected client generation.
    pub item_id: u32,
}

/// Decoded display text with optional raw representation and structured links.
#[derive(Clone, Debug, Serialize)]
pub struct Message {
    /// Lossy decoded wire text when raw output was requested.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Hex-encoded wire text when raw output was requested.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_hex: Option<String>,
    /// Readable display text with wire markup decoded.
    pub text: String,
    /// Structured links in display order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub item_links: Vec<ItemLink>,
}

/// What the speaker of a special message does, by which the official client
/// shows the line, as `EQEmu`'s `Journal::SpeakMode` numbers it on the
/// Titanium wire: a plain server line is `Raw`, and an NPC's quest dialogue
/// is `Say` by default. How the official client words each mode is inferred
/// from `EQEmu`'s notes, not checked.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum SpeakMode {
    /// The text as it is.
    Raw,
    /// The speaker says it.
    Say,
    /// The speaker shouts it.
    Shout,
    /// An emote shown as its text alone.
    EmoteAlt,
    /// An emote by the speaker.
    Emote,
    /// The speaker tells the group.
    Group,
    /// A mode this crate does not know, as sent.
    Other(u8),
}

impl SpeakMode {
    /// The mode a special message's first byte names.
    #[must_use]
    pub const fn from_byte(byte: u8) -> Self {
        match byte {
            0 => Self::Raw,
            1 => Self::Say,
            2 => Self::Shout,
            3 => Self::EmoteAlt,
            4 => Self::Emote,
            5 => Self::Group,
            other => Self::Other(other),
        }
    }
}

/// One decoded communication packet suitable for serialization or presentation.
#[derive(Clone, Debug, Serialize)]
pub struct ChatEvent {
    #[serde(rename = "type")]
    kind: &'static str,
    /// Raw game application opcode.
    pub opcode: u16,
    /// Hex-encoded packet body when raw output was requested.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payload_hex: Option<String>,
    /// Normalized communication channel.
    pub channel_name: ChannelName,
    /// Decoded message when the packet carries display text.
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub message: Option<Message>,
    /// Original numeric channel identifier when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<u32>,
    /// Sending character or server name when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sender: Option<String>,
    /// Receiving character or audience when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// String-table identifier for a formatted system message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub string_id: Option<u32>,
    /// Arguments supplied to a formatted string-table message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arguments: Option<Vec<Message>>,
    /// The message type the server gave a formatted, simple or special
    /// message (256 say, 257 tell, ... 335 system, as `EQEmu`'s `MT_*`
    /// numbers them), or coloured text's colour, below 256 for the consider
    /// colours, by which the official client colours the line; None for a
    /// channel message, whose channel says it, for `EQMac`'s spell and
    /// multi-line text, which carry none, and where a generation's layout
    /// is not checked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_type: Option<u32>,
    /// What a special message's speaker does, by which the official client
    /// shows it; None for every other message and where a generation's
    /// layout is not checked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speak_mode: Option<SpeakMode>,
    /// A special message's journal mode, as sent (`EQEmu`'s `Journal::Mode`:
    /// 0 none, 1 and 2 journalled); None elsewhere.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub journal_mode: Option<u8>,
    /// The language a channel or special message is spoken in, by the
    /// server's number for it (0 the common tongue; `EQEmu` sends 27 for one
    /// the listener knows too little of), as sent; a number past 254 reads
    /// 255. None elsewhere.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<u8>,
    /// The skill a channel message gives its language, as sent: `EQEmu`'s
    /// lower of the speaker's and the listener's, TAKP's the speaker's; a
    /// number past 254 reads 255. None elsewhere.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language_skill: Option<u8>,
    /// The spawn a special message is meant for, such as the player who
    /// hailed a quest NPC, or 0 for none; None elsewhere.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_spawn_id: Option<u32>,
    /// The spawn an `EQMac` spell line is about, as its sender names it: in
    /// TAKP's lines by string number, the caster interrupted or regaining
    /// concentration; in a line another player's client sent, the spawn
    /// that client names, which is not checked. None for 0 and for every
    /// other message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_spawn_id: Option<u32>,
}

impl ChatEvent {
    fn new(opcode: u16, payload: &[u8], channel_name: ChannelName, include_raw: bool) -> Self {
        Self {
            kind: "chat",
            opcode,
            payload_hex: include_raw.then(|| hex::encode(payload)),
            channel_name,
            message: None,
            channel: None,
            sender: None,
            target: None,
            string_id: None,
            arguments: None,
            message_type: None,
            speak_mode: None,
            journal_mode: None,
            language: None,
            language_skill: None,
            target_spawn_id: None,
            source_spawn_id: None,
        }
    }

    fn with_message(mut self, message: Message) -> Self {
        self.message = Some(message);
        self
    }

    pub(crate) fn local_emote(opcode: u16, name: &str, text: &str) -> Self {
        let mut event = Self::new(opcode, &[], ChannelName::Emote, false);
        event.kind = "local_emote";
        event.message_type = Some(314);
        event.with_message(Message {
            message: None,
            message_hex: None,
            text: format!("{name} {text}"),
            item_links: Vec::new(),
        })
    }
}

/// Extract readable text and complete item-link bodies from a wire message.
/// `start`/`end` retain wire byte offsets, including both 0x12 delimiters.
/// `text_start`/`text_end` address the decoded label after lossy UTF-8 conversion.
fn message_for(layout: Reading, bytes: &[u8], include_raw: bool) -> Message {
    let bytes = cstr(bytes);
    let mut links = Vec::new();
    let mut readable = String::new();
    let mut plain_start = 0;
    let mut pos = 0;
    while pos < bytes.len() {
        let body_size = match layout {
            Reading::Titanium => 45,
            Reading::EqMac => 7,
            Reading::Rof2 => 56,
        };
        if bytes.get(pos) == Some(&0x12) && pos + body_size + 1 < bytes.len() {
            let body = bytes.get(pos + 1..pos + 1 + body_size).unwrap_or_default();
            if body.iter().all(u8::is_ascii_hexdigit) {
                let label_start = pos + 1 + body_size;
                if let Some(tail) = bytes
                    .get(label_start..)
                    .unwrap_or_default()
                    .iter()
                    .position(|&b| b == 0x12)
                {
                    let end = label_start + tail;
                    let label = display_text(bytes.get(label_start..end).unwrap_or_default());
                    readable.push_str(&display_text(
                        bytes.get(plain_start..pos).unwrap_or_default(),
                    ));
                    let text_start = readable.len();
                    readable.push_str(&label);
                    let text_end = readable.len();
                    links.push(ItemLink {
                        body: String::from_utf8_lossy(body).into_owned(),
                        text: label,
                        start: pos,
                        end: end + 1,
                        text_start,
                        text_end,
                        item_id: item_id(layout, body),
                    });
                    pos = end + 1;
                    plain_start = pos;
                    continue;
                }
            }
        }
        pos += 1;
    }
    readable.push_str(&display_text(bytes.get(plain_start..).unwrap_or_default()));
    Message {
        message: include_raw.then(|| String::from_utf8_lossy(bytes).into_owned()),
        message_hex: include_raw.then(|| hex::encode(bytes)),
        text: readable,
        item_links: links,
    }
}

/// Extract Titanium/P99 item links and readable text from a wire message.
#[must_use]
pub fn message(bytes: &[u8], include_raw: bool) -> Message {
    message_for(Reading::Titanium, bytes, include_raw)
}

/// Decode every Titanium communication packet, without filtering channel IDs.
/// String-table messages retain their ID/arguments even without local eqstr.
///
/// # Errors
///
/// Returns an error when a recognized communication packet is malformed.
pub fn parse(opcode: u16, body: &[u8], include_raw: bool) -> Result<Option<ChatEvent>> {
    parse_for(GameDialect::Titanium, opcode, body, include_raw)
}

/// A guild's message of the day, as told or as asked for: the `EQMac`
/// record's setter then message at 68, Titanium's player, setter and
/// message at 4, 68 and 136.
fn guild_motd(
    layout: Reading,
    opcode: u16,
    body: &[u8],
    channel: ChannelName,
    include_raw: bool,
) -> Result<ChatEvent> {
    Ok(match layout {
        Reading::EqMac => {
            ensure!(body.len() > 68, "truncated guild MOTD");
            let mut event = ChatEvent::new(opcode, body, channel, include_raw)
                .with_message(message_for(layout, rest(body, 68)?, include_raw));
            event.sender = nonempty_text(between(body, 0, 64)?);
            event
        }
        // Neither generation has an encoder for it: the server's struct.
        Reading::Titanium | Reading::Rof2 => {
            ensure!(body.len() >= 137, "truncated guild MOTD");
            let mut event = ChatEvent::new(opcode, body, channel, include_raw)
                .with_message(message_for(layout, rest(body, 136)?, include_raw));
            event.sender = Some(text(between(body, 68, 132)?));
            event.target = nonempty_text(between(body, 4, 68)?);
            event
        }
    })
}

/// A channel message: the recipient, the sender, the language, the channel,
/// two unknown words and the skill, then the text; `RoF2`'s is its own
/// ([`rof2_channel_message`]).
fn channel_message(
    layout: Reading,
    opcode: u16,
    body: &[u8],
    include_raw: bool,
) -> Result<ChatEvent> {
    let checked = |header: usize| -> Result<usize> {
        ensure!(body.len() > header, "truncated ChannelMessage");
        ensure!(
            rest(body, header)?.contains(&0),
            "unterminated ChannelMessage"
        );
        Ok(header)
    };
    // As sent: `EQEmu` sends 27 for a tongue the listener barely
    // knows and the lower of the two skills; TAKP the speaker's.
    let (header, channel, language, skill) = match layout {
        Reading::Titanium => (
            checked(TITANIUM_CHANNEL_MESSAGE_HEADER)?,
            word(body, 132)?,
            word(body, 128)?,
            word(body, 144)?,
        ),
        Reading::EqMac => (
            checked(MAC_CHANNEL_MESSAGE_HEADER)?,
            u32::from(half(body, 130)?),
            u32::from(half(body, 128)?),
            u32::from(half(body, 134)?),
        ),
        Reading::Rof2 => return rof2_channel_message(opcode, body, include_raw),
    };
    Ok(channel_event(
        ChannelParts {
            opcode,
            body,
            message: message_for(layout, rest(body, header)?, include_raw),
            channel,
            sender: text(between(body, 64, 128)?),
            target: nonempty_text(between(body, 0, 64)?),
            language,
            skill,
        },
        include_raw,
    ))
}

/// What a channel message says, wherever its generation puts each part.
struct ChannelParts<'a> {
    opcode: u16,
    body: &'a [u8],
    message: Message,
    channel: u32,
    sender: String,
    target: Option<String>,
    language: u32,
    skill: u32,
}

/// The event a channel message gives, the same for every generation: the
/// channel's name, the tell echo told apart, and the language and skill as
/// sent, a number past 254 read as 255.
fn channel_event(parts: ChannelParts<'_>, include_raw: bool) -> ChatEvent {
    let name = match parts.channel {
        TELL_ECHO => ChannelName::TellEcho,
        _ => channel_name(parts.channel),
    };
    let mut event =
        ChatEvent::new(parts.opcode, parts.body, name, include_raw).with_message(parts.message);
    event.channel = Some(parts.channel);
    event.sender = Some(parts.sender);
    event.target = parts.target;
    event.language = Some(u8::try_from(parts.language).unwrap_or(u8::MAX));
    event.language_skill = Some(u8::try_from(parts.skill).unwrap_or(u8::MAX));
    event
}

/// The longest name the server's 64-byte fields hold, its terminator aside.
const ROF2_NAME_LIMIT: usize = 63;

/// The bytes after a `RoF2` channel message's text: `ENCODE(OP_ChannelMessage)`
/// writes three words, a 16-bit word and a byte, all zero.
const ROF2_CHANNEL_TAIL: usize = 15;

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
fn rof2_channel_message(opcode: u16, body: &[u8], include_raw: bool) -> Result<ChatEvent> {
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
        sender_end <= ROF2_NAME_LIMIT && target_end - sender_end - 1 <= ROF2_NAME_LIMIT,
        "RoF2 channel message name too long"
    );
    let fixed = target_end + 1;
    let text_start = fixed + 21;
    ensure!(body.len() > text_start, "truncated RoF2 channel message");
    let text_end = ended(text_start)
        .ok_or_else(|| anyhow::anyhow!("unterminated RoF2 channel message text"))?;
    ensure!(
        body.len() == text_end + 1 + ROF2_CHANNEL_TAIL,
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

/// Decode communication packets for the selected server protocol.
///
/// # Errors
///
/// Returns an error when a recognized communication packet is malformed.
pub fn parse_for(
    protocol: GameDialect,
    opcode: u16,
    body: &[u8],
    include_raw: bool,
) -> Result<Option<ChatEvent>> {
    let layout = Reading::of(protocol);
    let event = match CommunicationOpcode::for_protocol(layout, opcode) {
        CommunicationOpcode::Motd => ChatEvent::new(opcode, body, ChannelName::Motd, include_raw)
            .with_message(message_for(layout, body, include_raw)),
        CommunicationOpcode::ChannelMessage => channel_message(layout, opcode, body, include_raw)?,
        CommunicationOpcode::Emote => {
            let text_offset = match layout {
                Reading::Titanium | Reading::Rof2 => 4,
                Reading::EqMac => 2,
            };
            ensure!(body.len() > text_offset, "truncated Emote");
            ChatEvent::new(opcode, body, ChannelName::Emote, include_raw).with_message(message_for(
                layout,
                rest(body, text_offset)?,
                include_raw,
            ))
        }
        CommunicationOpcode::SpecialMessage => match layout {
            Reading::EqMac => {
                ensure!(body.len() > 4, "truncated SpecialMesg");
                ChatEvent::new(opcode, body, ChannelName::System, include_raw)
                    .with_message(message_for(layout, rest(body, 4)?, include_raw))
            }
            // `ENCODE(OP_SpecialMesg)` writes Titanium's shape for `RoF2`.
            Reading::Titanium | Reading::Rof2 => {
                titanium_special(layout, opcode, body, include_raw)?
            }
        },
        CommunicationOpcode::FormattedMessage => {
            // `ENCODE(OP_FormattedMessage)` writes Titanium's shape for
            // `RoF2`.
            let arguments_offset = match layout {
                Reading::Titanium | Reading::Rof2 => 12,
                Reading::EqMac => 6,
            };
            ensure!(body.len() >= arguments_offset, "truncated FormattedMessage");
            let arguments = rest(body, arguments_offset)?
                .split(|&b| b == 0)
                .take_while(|arg| !arg.is_empty())
                .map(|argument| message_for(layout, argument, include_raw))
                .collect();
            let mut event = ChatEvent::new(opcode, body, ChannelName::System, include_raw);
            event.string_id = Some(match layout {
                Reading::Titanium | Reading::Rof2 => word(body, 4)?,
                Reading::EqMac => u32::from(half(body, 2)?),
            });
            // EqMac's layout is left until it is checked on TAKP.
            event.message_type = match layout {
                Reading::Titanium | Reading::Rof2 => Some(word(body, 8)?),
                Reading::EqMac => None,
            };
            event.arguments = Some(arguments);
            event
        }
        CommunicationOpcode::SimpleMessage => {
            ensure!(body.len() >= 12, "truncated SimpleMessage");
            let mut event = ChatEvent::new(opcode, body, ChannelName::System, include_raw);
            event.string_id = Some(word(body, 0)?);
            event.message_type = Some(word(body, 4)?);
            event
        }
        CommunicationOpcode::GuildMotd => {
            guild_motd(layout, opcode, body, ChannelName::GuildMotd, include_raw)?
        }
        CommunicationOpcode::GuildMotdReply => guild_motd(
            layout,
            opcode,
            body,
            ChannelName::GuildMotdReply,
            include_raw,
        )?,
        CommunicationOpcode::ColoredText => colored_text(layout, opcode, body, include_raw)?,
        CommunicationOpcode::MultiLineMessage => eqmac_world_text(opcode, body, include_raw),
        CommunicationOpcode::SpellText => eqmac_spell_text(opcode, body, include_raw)?,
        CommunicationOpcode::SpellTextStringId => {
            eqmac_spell_text_by_number(opcode, body, include_raw)?
        }
        CommunicationOpcode::DisciplineReady => {
            // A malformed body is the spells reader's to log.
            match crate::spells::eqmac_token(body) {
                Ok((string_id, color)) if string_id == crate::spells::DISCIPLINE_READY => {
                    let mut event = ChatEvent::new(opcode, body, ChannelName::System, include_raw);
                    event.string_id = Some(u32::from(string_id));
                    event.message_type = Some(u32::from(color));
                    event
                }
                _ => return Ok(None),
            }
        }
        CommunicationOpcode::Unknown(_) => return Ok(None),
    };
    Ok(Some(event))
}

/// What the player says where a zone admission binds it. Each arrives
/// under one [`Stamp`](crate::stamp::Stamp) in a
/// [`Stamped`](crate::stamp::Stamped) envelope. A chat server command grows
/// stale with age; a message bound to its admission never does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatCommand {
    /// Send a command to the chat server's channels, as text it takes
    /// ([`crate::chat_server::command`]): `join a, b`, `leave a`, `list`,
    /// `2 hello` and the rest. Only while the link is up
    /// ([`crate::chat_server::ChannelLink`]); recording checklist 6.509.
    Channel {
        /// The command, as the chat server takes it.
        text: String,
    },
    /// Send chat only in the named admission, in the tongue the player
    /// speaks. This adds a local queue guard, with the same wire message
    /// and timing as ordinary chat.
    InAdmission {
        /// The ordinary message, including any local fixture command.
        message: OutboundChat,
        /// The tongue it is spoken in ([`Tongue::COMMON`] for none chosen).
        tongue: Tongue,
    },
}

impl ChatCommand {
    /// Whether the command grows stale with age. Every command is named, so
    /// a new one must choose.
    #[must_use]
    pub const fn expires(&self) -> bool {
        match self {
            Self::Channel { .. } => true,
            Self::InAdmission { .. } => false,
        }
    }

    /// The command's name, without any payload, for diagnostics.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Channel { .. } => "ChatChannel",
            Self::InAdmission { .. } => "SendChatInAdmission",
        }
    }
}

/// A chat line the session did not send, for one admission in an
/// [`Admitted`](crate::stamp::Admitted) envelope.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum ChatAnswer {
    /// A chat line was not sent, and is not kept for later: the session's
    /// pace for all chat held it (recording checklist 6.523).
    Refused {
        /// Why not, in this library's words, never the line itself.
        reason: String,
    },
    /// A chat channel command was not sent, and is not kept for later.
    ChannelRefused {
        /// Why not, in this library's words.
        reason: String,
    },
}

#[cfg(test)]
mod rof2_tests;

#[cfg(test)]
mod tests;
