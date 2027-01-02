//! What stands in for the `RoF2` client's packets in a build without the
//! `rof2` feature: every reader the shared code calls, refusing. The enums
//! keep their `RoF2` variants in every build, so a decision by generation is
//! still made for it and no `match` differs between the two builds.

use crate::{
    characters::CharacterChoice,
    message::{Message, Part},
};
use anyhow::{bail, Result};

/// Why a configuration for the `RoF2` client is refused.
pub const ROF2_REFUSAL: &str =
    "this build leaves out the RoF2 client; build eq-network with its `rof2` feature";

/// The character list, refused.
pub(crate) fn decode(_body: &[u8]) -> Result<Vec<CharacterChoice>> {
    bail!(ROF2_REFUSAL)
}

/// Any zone packet, unreadable rather than silently empty.
#[must_use]
pub fn read(_opcode: u16, _body: &[u8]) -> Vec<Message> {
    vec![Message::Unreadable {
        part: Part::World,
        error: ROF2_REFUSAL.into(),
    }]
}

/// Its chat: no number is known, and its channel message is refused.
pub(crate) mod chat {
    use super::ROF2_REFUSAL;
    use crate::chat::{ChatEvent, CommunicationOpcode};
    use anyhow::{bail, Result};

    pub(crate) const fn opcode(value: u16) -> CommunicationOpcode {
        CommunicationOpcode::Unknown(value)
    }

    pub(crate) fn channel_message(_: u16, _: &[u8], _: bool) -> Result<ChatEvent> {
        bail!(ROF2_REFUSAL)
    }

    pub(crate) fn outbound(
        _: &crate::chat::OutboundChat,
        _: &str,
        _: crate::chat::Tongue,
    ) -> Result<Vec<u8>> {
        bail!(ROF2_REFUSAL)
    }
}

/// Its zone requests, refused.
pub(crate) mod requests {
    use super::ROF2_REFUSAL;
    use crate::command::EncodedCommand;
    use anyhow::{bail, Result};

    pub(crate) fn target(_: Option<u16>) -> Result<EncodedCommand> {
        bail!(ROF2_REFUSAL)
    }

    pub(crate) fn consider(_: u16, _: u16) -> Result<EncodedCommand> {
        bail!(ROF2_REFUSAL)
    }

    pub(crate) fn auto_attack(_: bool) -> Result<EncodedCommand> {
        bail!(ROF2_REFUSAL)
    }

    pub(crate) fn cast(_: u8, _: u32, _: u16) -> Result<EncodedCommand> {
        bail!(ROF2_REFUSAL)
    }
}
