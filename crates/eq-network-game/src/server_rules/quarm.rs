//! Project Quarm, from its source at fc75fcf.

use super::{assumed, decided, program, source, takp, unused, PeerClose, Server, ServerRules};
use super::{CoinSplit, PetOrders, Worlds};
use crate::{
    inventory::{ItemRules, MoveRules},
    spell_tables::ProviderPolicy,
};
use std::time::Duration;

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
    same_zone_bind_reply: source(
        Some(185),
        "zone/worldserver.cpp puts zone 185 in the approval of a bind move within the zone",
    ),
    bind_offer_means_death: source(
        true,
        "its only unasked move to the bind point is the one a death makes",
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
    coin_split: source(
        CoinSplit::Answered,
        "Client::Handle_OP_Split: a refusal's line, then four additions to the purse",
    ),
    loot_empty_cursor: source(
        true,
        "the rule CheckCursorEmptyWhenLooting defaults to true",
    ),
    loot_item_pace: source(
        Some(Duration::from_millis(10)),
        "zone/corpse.cpp loot_cooldown_timer; Corpse::LootCorpseItem ends the loot for one sooner",
    ),
    ranged_rank: unused(None, "ranged attacks are not offered there yet"),
    knight_reuse: unused(None, "the session has no such timer there"),
    luclin_port_begins: assumed(false, "not read there, though TAKP's server does it"),
    own_death_report: unused(None, "whether it leaves deaths to the client is not read"),
    pet_orders: source(PetOrders::EqMac, "Handle_OP_PetCommands and zone/pets.h"),
};
