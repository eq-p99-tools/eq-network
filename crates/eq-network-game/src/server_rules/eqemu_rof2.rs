//! Stock `EQEmu` played with the `RoF2` client: a placeholder nobody can log
//! in to. Its answers are the refusing ones, not stock `EQEmu`'s, so that
//! work on it starts by answering each.

use super::{
    unused, AfterYes, AnonymityChange, AssistAnswer, BandageStock, BuffCancel, CoinSplit,
    CombineClear, CorpseConsent, EmoteText, GemPress, GroupRequests, PeerClose, PetOrders,
    Questions, RollEnds, Server, ServerRules, SkillTraining, StationItems, Worlds,
};
use crate::{inventory::ItemRules, spell_tables::ProviderPolicy};
use std::time::Duration;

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
    list_polls: unused(false, "only Project 1999 offers item list checks"),
    item_lists: unused(false, PLACEHOLDER),
    spell_tables: unused(ProviderPolicy::Installed, PLACEHOLDER),
    spell_deletion: unused(false, PLACEHOLDER),
    report_meditation: unused(false, PLACEHOLDER),
    gameplay_departures: unused(false, PLACEHOLDER),
    event_saves: unused(false, PLACEHOLDER),
    peer_close: unused(PeerClose::Failure, PLACEHOLDER),
    held_until_close: unused(false, PLACEHOLDER),
    same_zone_line: unused(false, PLACEHOLDER),
    same_zone_bind_reply: unused(None, PLACEHOLDER),
    bind_offer_means_death: unused(false, PLACEHOLDER),
    spell_landing_flag: unused(None, PLACEHOLDER),
    considers_by_level: unused(false, PLACEHOLDER),
    chat_link_growth: unused(None, PLACEHOLDER),
    eqmac_item_records: unused(ItemRules::Takp, PLACEHOLDER),
    inventory_moves: unused(None, PLACEHOLDER),
    hungry_at: unused(0, PLACEHOLDER),
    coin_split: unused(CoinSplit::Silent, PLACEHOLDER),
    loot_empty_cursor: unused(false, PLACEHOLDER),
    loot_item_pace: unused(None, PLACEHOLDER),
    ranged_rank: unused(None, PLACEHOLDER),
    knight_reuse: unused(None, PLACEHOLDER),
    disciplines_by_name: unused(false, PLACEHOLDER),
    luclin_port_begins: unused(false, PLACEHOLDER),
    buff_cancel: unused(BuffCancel::OneRecord, PLACEHOLDER),
    own_death_report: unused(None, PLACEHOLDER),
    corpse_consent: unused(CorpseConsent::GivenAndTaken, PLACEHOLDER),
    corpse_drop: unused(false, PLACEHOLDER),
    corpse_summon_pace: unused(None, PLACEHOLDER),
    resurrection_question: unused(Questions::Any, PLACEHOLDER),
    resurrection_yes: unused(AfterYes::ServerMoves, PLACEHOLDER),
    resurrection_wait: unused(Duration::ZERO, PLACEHOLDER),
    translocate_question: unused(Questions::Any, PLACEHOLDER),
    translocate_yes: unused(AfterYes::ServerMoves, PLACEHOLDER),
    translocate_wait: unused(Duration::ZERO, PLACEHOLDER),
    sacrifice_wait: unused(None, PLACEHOLDER),
    anonymity_change: unused(AnonymityChange::AtOnce, PLACEHOLDER),
    group_requests: unused(GroupRequests::Stock, PLACEHOLDER),
    pet_orders: unused(PetOrders::Classic, PLACEHOLDER),
    station_items: unused(StationItems::All, PLACEHOLDER),
    combine_clear: unused(CombineClear::AfterReset, PLACEHOLDER),
    bandage_stock: unused(BandageStock::Unwatched, PLACEHOLDER),
    skill_training: unused(SkillTraining::OnSkillUp, PLACEHOLDER),
    assist_answer: unused(AssistAnswer::Applied, PLACEHOLDER),
    roll_ends: unused(RollEnds::Open, PLACEHOLDER),
    emote_text: unused(EmoteText::AsTyped, PLACEHOLDER),
    surname_limits: unused(None, PLACEHOLDER),
    gem_press: unused(GemPress::WhenRefreshed, PLACEHOLDER),
};
