//! Stock `EQEmu` played with the `RoF2` client: a placeholder nobody can log
//! in to. Its answers are the refusing ones, not stock `EQEmu`'s, so that
//! work on it starts by answering each.

use super::{unused, CoinSplit, PeerClose, PetOrders, Server, ServerRules, Worlds};
use crate::{inventory::ItemRules, spell_tables::ProviderPolicy};

/// Why nothing here is answered.
const PLACEHOLDER: &str = "no RoF2 session can start yet";

pub(super) const RULES: ServerRules = ServerRules {
    server: Server::EqEmuRof2,
    worlds: unused(Worlds::Every, PLACEHOLDER),
    creation: unused(None, PLACEHOLDER),
    deletion: unused(None, PLACEHOLDER),
    start_choice: unused(false, PLACEHOLDER),
    character_preview: unused(false, PLACEHOLDER),
    saved_heading_turn: unused(512.0, PLACEHOLDER),
    system_info: unused(false, PLACEHOLDER),
    list_polls: unused(false, PLACEHOLDER),
    spell_tables: unused(ProviderPolicy::Installed, PLACEHOLDER),
    gameplay_departures: unused(false, PLACEHOLDER),
    event_saves: unused(false, PLACEHOLDER),
    peer_close: unused(PeerClose::Failure, PLACEHOLDER),
    same_zone_line: unused(false, PLACEHOLDER),
    same_zone_bind_reply: unused(None, PLACEHOLDER),
    bind_offer_means_death: unused(false, PLACEHOLDER),
    spell_landing_flag: unused(None, PLACEHOLDER),
    considers_by_level: unused(false, PLACEHOLDER),
    chat_link_growth: unused(None, PLACEHOLDER),
    eqmac_item_records: unused(ItemRules::Takp, PLACEHOLDER),
    inventory_moves: unused(None, PLACEHOLDER),
    coin_split: unused(CoinSplit::Silent, PLACEHOLDER),
    loot_empty_cursor: unused(false, PLACEHOLDER),
    loot_item_pace: unused(None, PLACEHOLDER),
    ranged_rank: unused(None, PLACEHOLDER),
    knight_reuse: unused(None, PLACEHOLDER),
    luclin_port_begins: unused(false, PLACEHOLDER),
    own_death_report: unused(None, PLACEHOLDER),
    pet_orders: unused(PetOrders::Classic, PLACEHOLDER),
};
