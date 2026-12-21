//! Stock TAKP (`EQMacEmu`), from its source at 44afcbf.

use super::{decided, program, source, unused, PeerClose, Server, ServerRules, Worlds};
use crate::{
    inventory::{ItemRules, MoveRules},
    spell_tables::ProviderPolicy,
};

pub(super) const RULES: ServerRules = ServerRules {
    server: Server::Takp,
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
    character_preview: source(
        true,
        "world/worlddb.cpp GetCharSelectInfo fills look, level and zone",
    ),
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
    spell_landing_flag: source(
        Some(0),
        "zone/spells.cpp sends 0 to everyone near as a spell lands, before its last checks",
    ),
    considers_by_level: source(false, "the reply carries the color"),
    chat_link_growth: unused(None, "how its chat handler treats a link is not read"),
    eqmac_item_records: source(
        ItemRules::Takp,
        "the item's type and charges say whether it stacks",
    ),
    inventory_moves: source(
        Some(MoveRules::Takp),
        "ItemInstance::IsSlotAllowed, and Client::SwapItemResync disconnects after a refused move",
    ),
};
