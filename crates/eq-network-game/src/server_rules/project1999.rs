//! Project 1999, played with the Titanium client. Its server's source is not
//! public, so a rule here rests on the client program, on what was watched
//! there, or on a choice; what is only borrowed from stock `EQEmu` says so.

use super::{
    assumed, decided, eqemu, program, unused, watched, AfterYes, AnonymityChange, AssistAnswer,
    BandageStock, BuffCancel, EmoteText, GemPress, GroupRequests, PeerClose, PetOrders, Questions,
    RangedRank, RollEnds, Server, ServerRules, SkillTraining, StationItems, Worlds,
};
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
        "the player may choose confirmation of list checks after any required input",
    ),
    item_lists: program(
        true,
        "the player requests a list, chooses whether to join and answers presence checks",
    ),
    spell_tables: watched(
        ProviderPolicy::Project1999,
        "recorded registrations and replays; the order of a replay's two numbers is inferred",
    ),
    spell_deletion: watched(
        false,
        "the official client could move a spell there but not delete one, 2026-10-03",
    ),
    report_meditation: decided(true, "report the player's Meditate choice on Project 1999"),
    gameplay_departures: decided(true, "offered on every server while they are being tested"),
    event_saves: assumed(
        EQEMU.event_saves.value,
        "as on EQEmu; the Titanium program sends them",
    ),
    peer_close: watched(
        PeerClose::CampDone,
        "a finished camp ends in a close with no reason",
    ),
    held_until_close: unused(false, "the close itself ends a camp there"),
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
    hungry_at: assumed(EQEMU.hungry_at.value, "as on EQEmu"),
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
    disciplines_by_name: assumed(
        true,
        "the first spell of the name that costs no mana, cast on oneself; not yet watched there",
    ),
    luclin_port_begins: assumed(EQEMU.luclin_port_begins.value, "as on EQEmu"),
    buff_cancel: program(
        BuffCancel::FadeThenClear,
        "the Titanium program sends both; what the server makes of them is not checked",
    ),
    own_death_report: unused(None, "the session makes no such report there"),
    corpse_consent: assumed(EQEMU.corpse_consent.value, "as on EQEmu"),
    corpse_drop: assumed(EQEMU.corpse_drop.value, "as on EQEmu"),
    corpse_summon_pace: assumed(EQEMU.corpse_summon_pace.value, "as on EQEmu"),
    resurrection_question: assumed(
        Questions::Addressed,
        "stricter than EQEmu until an offer is seen there",
    ),
    resurrection_yes: assumed(EQEMU.resurrection_yes.value, "as on EQEmu"),
    resurrection_wait: program(
        EQEMU.resurrection_wait.value,
        "the Titanium program's dialog (0x459b61, 0x547f0a)",
    ),
    translocate_question: assumed(
        Questions::Addressed,
        "stricter than EQEmu until an offer is seen there",
    ),
    translocate_yes: assumed(
        AfterYes::ClientFollows,
        "from the Titanium program, which takes a completion; whether one comes is not checked",
    ),
    translocate_wait: program(
        EQEMU.translocate_wait.value,
        "the Titanium program's dialog (0x4561bd, 0x547f0a)",
    ),
    sacrifice_wait: unused(None, "sacrifice offers are not taken there"),
    anonymity_change: program(
        AnonymityChange::WhenReported,
        "the Titanium program's slash commands (0x472546, 0x46a302)",
    ),
    group_requests: program(
        GroupRequests::Native,
        "the Titanium program's senders (0x49d3cc, 0x49d654, 0x49d7b6, 0x49d8bd)",
    ),
    pet_orders: assumed(
        PetOrders::Classic,
        "the classic orders; whether hold, feign, no cast and focus work there is not checked",
    ),
    station_items: assumed(
        StationItems::Ordinary,
        "stricter than EQEmu until a combine in a station is seen there",
    ),
    combine_clear: assumed(EQEMU.combine_clear.value, "as on EQEmu"),
    bandage_stock: assumed(
        BandageStock::Followed,
        "stricter than EQEmu until a bandage is seen to leave the inventory there",
    ),
    skill_training: program(
        SkillTraining::AtPress,
        "the Titanium program pays at the press (0x56b48e)",
    ),
    assist_answer: assumed(
        AssistAnswer::Guarded,
        "stricter than EQEmu until an answer is seen there",
    ),
    roll_ends: program(
        RollEnds::UpTo32000,
        "the Titanium program's random command (0x4669ab)",
    ),
    emote_text: assumed(
        EmoteText::Escaped,
        "from the escapes of ordinary chat there; whether an emote takes them is not checked",
    ),
    surname_limits: assumed(EQEMU.surname_limits.value, "as on EQEmu"),
    gem_press: assumed(
        GemPress::WithinCastTime,
        "a press goes out early; whether the server always takes it is not checked",
    ),
};
