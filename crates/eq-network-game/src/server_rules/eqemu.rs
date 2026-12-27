//! Stock `EQEmu`, played with the Titanium client. File names are the
//! server's own.

use super::{
    assumed, decided, program, source, unused, watched, AfterYes, AnonymityChange, AssistAnswer,
    BandageStock, BuffCancel, CoinSplit, CombineClear, CorpseConsent, EmoteText, GemPress,
    GroupRequests, PeerClose, PetOrders, Questions, RangedRank, RollEnds, Server, ServerRules,
    SkillTraining, StationItems, Worlds,
};
use crate::{
    chat::LinkExpansion,
    food,
    inventory::{ItemRules, MoveRules},
    spell_tables::ProviderPolicy,
};
use std::time::Duration;

/// How long the Titanium program leaves a question open.
const TITANIUM_QUESTION: Duration = Duration::from_mins(5);

pub(super) const RULES: ServerRules = ServerRules {
    server: Server::EqEmu,
    worlds: decided(Worlds::Every, "the player picks any world listed that is not named as another server's"),
    creation: program(
        Some(crate::creation::Rules::Titanium),
        "the Titanium program's own choices, Frogloks and Berserkers among them",
    ),
    deletion: program(
        Some(crate::deletion::Rules::Titanium),
        "the Titanium program's request with the character's name",
    ),
    start_choice: source(true, "the world expects the choice before the new character enters"),
    character_preview: source(true, "world/worlddb.cpp GetCharSelectInfo fills the worn looks"),
    saved_heading_turn: source(512.0, "the saved profile keeps the 512-unit heading"),
    system_info: unused(
        false,
        "the Titanium program can send it, but it was never watched leaving for a stock server",
    ),
    list_polls:unused(false,"only Project 1999 offers item list checks"),
    item_lists: unused(false, "only P99 is known to send list notices"),
    spell_tables: source(ProviderPolicy::Installed, "a stock server sends no spell definitions"),
    spell_deletion: source(true, "Client::Handle_OP_DeleteSpell"),
    report_meditation: decided(false, "offer the meditation report only on Project 1999"),
    gameplay_departures: decided(true, "offered on every server while they are being tested"),
    event_saves: source(true, "zone/client_packet.cpp saves on any OP_Save"),
    peer_close: source(PeerClose::Failure, "the server answers a logout, and that reply ends the camp"),
    held_until_close: source(
        false,
        "world/client.cpp HandleSendLoginInfoPacket lets the account in at once",
    ),
    same_zone_line: program(true, "the Titanium program moves the player itself (0x48aaa6)"),
    same_zone_bind_reply: assumed(None, "no other number was ever read or seen"),
    bind_offer_means_death: assumed(
        false,
        "a death is named by its own packet; what else moves a player home is not read",
    ),
    spell_landing_flag: source(Some(4), "Mob::SpellOnTarget sends 4 for each target it lands on"),
    considers_by_level: source(false, "the reply carries the color"),
    chat_link_growth: source(
        Some(LinkExpansion::EQEMU_TITANIUM),
        "TitaniumToServerSayLink grows each link, and ChannelMessageReceived has a 4,096-byte buffer",
    ),
    eqmac_item_records: unused(ItemRules::Takp, "only EQMac items are read by it"),
    inventory_moves: source(Some(MoveRules::EqEmu), "Client::SwapItem"),
    hungry_at: source(food::HUNGRY, "Client::Hungry"),
    coin_split: source(CoinSplit::Silent, "Client::Handle_OP_Split and Group::SplitMoney"),
    loot_empty_cursor: source(
        true,
        "the rule Character:CheckCursorEmptyWhenLooting defaults to true; Corpse::LootCorpseItem ends the loot",
    ),
    loot_item_pace: source(
        Some(Duration::from_millis(10)),
        "zone/corpse.cpp m_loot_cooldown_timer; Corpse::LootCorpseItem ends the loot for one sooner",
    ),
    ranged_rank: source(
        Some(RangedRank::ServerCap),
        "the server checks the skill's cap for the class and level",
    ),
    knight_reuse: source(
        Some(Duration::from_secs(4300)),
        "common/features.h LayOnHandsReuseTime and HarmTouchReuseTime",
    ),
    disciplines_by_name: source(
        false,
        "Client::SendDisciplineUpdate lists the ones the player knows",
    ),
    luclin_port_begins: assumed(false, "no renamed start was ever seen"),
    buff_cancel: source(BuffCancel::OneRecord, "Client::Handle_OP_Buff"),
    own_death_report: unused(None, "the session makes no such report there"),
    corpse_consent: source(CorpseConsent::GivenAndTaken, "Client::Handle_OP_Consent"),
    corpse_drop: source(true, "Client::Handle_OP_CorpseDrop"),
    corpse_summon_pace: source(None, "Client::Handle_OP_GMSummon"),
    resurrection_question: assumed(Questions::Any, "every offer read so far named the player"),
    resurrection_yes: source(AfterYes::ServerMoves, "Client::Handle_OP_RezzAnswer"),
    resurrection_wait: program(TITANIUM_QUESTION, "the Titanium program's dialog (0x459b61, 0x547f0a)"),
    translocate_question: assumed(Questions::Any, "every offer read so far named the player"),
    translocate_yes: source(AfterYes::ServerMoves, "Client::Handle_OP_Translocate"),
    translocate_wait: program(TITANIUM_QUESTION, "the Titanium program's dialog (0x4561bd, 0x547f0a)"),
    sacrifice_wait: program(
        Some(Duration::from_hours(1)),
        "the Titanium program's dialog (0x453062)",
    ),
    anonymity_change: watched(
        AnonymityChange::AtOnce,
        "checked on a local server with two characters",
    ),
    group_requests: watched(
        GroupRequests::Stock,
        "checked on a local server with two characters",
    ),
    pet_orders: source(PetOrders::Expanded, "Client::Handle_OP_PetCommands"),
    station_items: source(StationItems::All, "Object::HandleCombine takes what the container holds"),
    combine_clear: source(CombineClear::AfterReset, "Object::HandleCombine"),
    bandage_stock: assumed(BandageStock::Unwatched, "the server's own inventory updates are taken to be enough"),
    skill_training: source(SkillTraining::OnSkillUp, "Client::OPGMTrainSkill"),
    assist_answer: watched(AssistAnswer::Applied, "checked on a local server with two characters"),
    roll_ends: watched(RollEnds::Open, "checked on a local server with two characters"),
    emote_text: watched(EmoteText::AsTyped, "checked on a local server with two characters"),
    surname_limits: source(None, "Client::Handle_OP_Surname answers every refusal itself"),
    gem_press: program(GemPress::WhenRefreshed, "the Titanium program's own gem clocks"),
};
