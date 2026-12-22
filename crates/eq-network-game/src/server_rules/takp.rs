//! Stock TAKP (`EQMacEmu`), from its source at 44afcbf.

use super::{
    assumed, decided, program, source, unused, CoinSplit, PeerClose, PetOrders, Server,
    ServerRules, Worlds,
};
use crate::{
    inventory::{ItemRules, MoveRules},
    spell_tables::ProviderPolicy,
};
use std::time::Duration;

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
    same_zone_bind_reply: assumed(
        None,
        "not read; Quarm's stand-in was read in its own source only",
    ),
    bind_offer_means_death: assumed(false, "not read; a death packet is waited for"),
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
    luclin_port_begins: source(true, "Mob::DoCastSpell reports them as 2935"),
    own_death_report: source(
        Some(-11),
        "zone/attack.cpp Mob::HasDied takes below -10 as dead; no report goes out yet",
    ),
    pet_orders: source(PetOrders::EqMac, "Handle_OP_PetCommands and zone/pets.h"),
};
