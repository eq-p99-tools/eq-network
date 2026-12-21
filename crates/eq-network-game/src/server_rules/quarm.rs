//! Project Quarm, from its source at fc75fcf.

use super::Worlds;
use super::{assumed, decided, program, source, takp, unused, PeerClose, Server, ServerRules};
use crate::{
    inventory::{ItemRules, MoveRules},
    spell_tables::ProviderPolicy,
};

pub(super) const RULES: ServerRules = ServerRules {
    server: Server::Quarm,
    worlds: decided(
        Worlds::Every,
        "the player picks any world listed that is not named as another server's",
    ),
    creation: program(
        Some(crate::creation::Rules::EqMac),
        "the EQMac program's own choices, through Luclin",
    ),
    deletion: program(
        Some(crate::deletion::Rules::EqMac),
        "the EQMac program's request with the character's name",
    ),
    start_choice: program(
        false,
        "the EQMac program's creation request already names the start zone",
    ),
    character_preview: source(true, "GetCharSelectInfo fills look, level and zone"),
    saved_heading_turn: unused(
        512.0,
        "the EQMac admission does not scale the profile's heading",
    ),
    system_info: unused(false, "never seen from the EQMac program"),
    list_polls: unused(false, "only P99 is known to send list notices"),
    spell_tables: source(
        ProviderPolicy::Installed,
        "the server sends no spell definitions",
    ),
    gameplay_departures: decided(true, "offered on every server while they are being tested"),
    event_saves: unused(
        false,
        "whether the EQMac program saves on events is not read",
    ),
    peer_close: source(
        PeerClose::Failure,
        "the server answers a logout, and that reply ends the camp",
    ),
    same_zone_line: unused(
        false,
        "what the EQMac program does there is not read, so it is refused",
    ),
    spell_landing_flag: assumed(
        takp::RULES.spell_landing_flag.value,
        "as on TAKP, whose server this one comes from",
    ),
    considers_by_level: source(false, "the reply carries the color"),
    chat_link_growth: unused(None, "how its chat handler treats a link is not read"),
    eqmac_item_records: source(
        ItemRules::Quarm,
        "byte 276 of the item says whether it stacks",
    ),
    inventory_moves: source(Some(MoveRules::Quarm), "its own SwapItem checks"),
};
