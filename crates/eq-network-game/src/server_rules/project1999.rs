//! Project 1999, played with the Titanium client. Its server's source is not
//! public, so a rule here rests on the client program, on what was watched
//! there, or on a choice; what is only borrowed from stock `EQEmu` says so.

use super::{assumed, decided, eqemu, program, unused, watched, PeerClose, Server, ServerRules};
use super::{PetOrders, RangedRank, Worlds};
use crate::{inventory::ItemRules, spell_tables::ProviderPolicy};
use std::time::Duration;

/// Its rules come from these where nothing better is known.
const EQEMU: ServerRules = eqemu::RULES;

pub(super) const RULES: ServerRules = ServerRules {
    server: Server::Project1999,
    // Its login server is shared with every other public server. Not an
    // observation of the original client.
    worlds: decided(
        Worlds::StartingWith(&["project 1999", "an interesting"]),
        "the login server lists other servers' worlds too, which this client can't play on",
    ),
    creation: assumed(
        Some(crate::creation::Rules::Classic),
        "the classic era's races and classes, in the Titanium program's packets",
    ),
    deletion: program(
        EQEMU.deletion.value,
        "the Titanium program's request with the character's name",
    ),
    start_choice: assumed(EQEMU.start_choice.value, "as on EQEmu"),
    character_preview: watched(
        true,
        "recorded lists agree with the profiles and spawns that followed, worn looks and tints too",
    ),
    saved_heading_turn: watched(
        256.0,
        "a recorded profile agrees with the position that followed only on this scale",
    ),
    system_info: watched(true, "the original client sends the report once a week"),
    list_polls: decided(
        true,
        "only once the player turns it on; whether the server takes the reply is not checked",
    ),
    spell_tables: watched(
        ProviderPolicy::Project1999,
        "recorded registrations and replays; the order of a replay's two numbers is inferred",
    ),
    gameplay_departures: decided(true, "offered on every server while they are being tested"),
    event_saves: assumed(
        EQEMU.event_saves.value,
        "as on EQEmu; the Titanium program sends them",
    ),
    peer_close: watched(
        PeerClose::CampDone,
        "a finished camp ends in a close with no reason",
    ),
    same_zone_line: program(
        true,
        "the Titanium program moves the player itself (0x48aaa6)",
    ),
    same_zone_bind_reply: assumed(EQEMU.same_zone_bind_reply.value, "as on EQEmu"),
    bind_offer_means_death: assumed(EQEMU.bind_offer_means_death.value, "as on EQEmu"),
    spell_landing_flag: assumed(EQEMU.spell_landing_flag.value, "as on EQEmu"),
    considers_by_level: assumed(
        EQEMU.considers_by_level.value,
        "as on EQEmu: the reply carries the color",
    ),
    chat_link_growth: unused(
        None,
        "how its chat handler treats a link is not known, so nothing is held back",
    ),
    eqmac_item_records: unused(ItemRules::Takp, "only EQMac items are read by it"),
    inventory_moves: assumed(EQEMU.inventory_moves.value, "as on EQEmu"),
    coin_split: assumed(EQEMU.coin_split.value, "as on EQEmu"),
    loot_empty_cursor: assumed(EQEMU.loot_empty_cursor.value, "as on EQEmu"),
    loot_item_pace: assumed(EQEMU.loot_item_pace.value, "as on EQEmu"),
    ranged_rank: assumed(
        Some(RangedRank::ReportedRank),
        "whether a first use at rank zero is allowed there is not known, so none is sent",
    ),
    knight_reuse: assumed(
        Some(Duration::from_mins(72)),
        "once in a game day, as the classic abilities were (6.399)",
    ),
    luclin_port_begins: assumed(EQEMU.luclin_port_begins.value, "as on EQEmu"),
    own_death_report: unused(None, "the session makes no such report there"),
    pet_orders: assumed(
        PetOrders::Classic,
        "the classic orders; whether hold, feign, no cast and focus work there is not checked",
    ),
};
