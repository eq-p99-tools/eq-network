//! Project Quarm, from its source at fc75fcf.

use super::{
    assumed, decided, program, source, takp, unused, AfterYes, AnonymityChange, AssistAnswer,
    BandageStock, BuffCancel, CoinSplit, CombineClear, CorpseConsent, EmoteText, GemPress,
    GroupRequests, PeerClose, PetOrders, Questions, RollEnds, Server, ServerRules, SkillTraining,
    StationItems, SurnameLimits, Worlds,
};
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
    list_polls:unused(false,"only Project 1999 offers item list checks"),
    item_lists: unused(false, "only P99 is known to send list notices"),
    spell_tables: source(
        ProviderPolicy::Installed,
        "the server sends no spell definitions",
    ),
    spell_deletion: source(true, "Client::Handle_OP_DeleteSpell"),
    report_meditation: decided(false, "offer the meditation report only on Project 1999"),
    gameplay_departures: decided(true, "offered on every server while they are being tested"),
    event_saves: unused(
        false,
        "whether the EQMac program saves on events is not read",
    ),
    peer_close: source(
        PeerClose::Failure,
        "the server answers a logout, and that reply ends the camp",
    ),
    held_until_close: source(
        true,
        "Handle_OP_Logout answers, then ~Client tells the world, saves and closes; the world refuses until told",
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
    hungry_at: assumed(takp::RULES.hungry_at.value, "as on TAKP"),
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
    disciplines_by_name: source(
        false,
        "Client::Handle_OP_Discipline takes a number for the class, and no list is sent",
    ),
    luclin_port_begins: assumed(false, "not read there, though TAKP's server does it"),
    buff_cancel: source(BuffCancel::MacRecord, "Client::Handle_OP_Buff"),
    own_death_report: unused(None, "whether it leaves deaths to the client is not read"),
    corpse_consent: source(CorpseConsent::Toggles, "Client::Handle_OP_Consent"),
    corpse_drop: source(true, "the server's own opcode 0x1337"),
    corpse_summon_pace: assumed(
        Some(Duration::from_millis(250)),
        "this client's own pace (6.591c)",
    ),
    resurrection_question: assumed(Questions::Any, "every offer read so far named the player"),
    resurrection_yes: assumed(
        AfterYes::ClientFollows,
        "Client::Handle_OP_RezzAnswer moves the player itself; a completion is followed if one comes",
    ),
    resurrection_wait: assumed(
        takp::QUESTION,
        "TAKP's hour; the server keeps an offer with no limit (6.596a)",
    ),
    translocate_question: assumed(Questions::Any, "every offer read so far named the player"),
    translocate_yes: source(AfterYes::ServerMoves, "Client::Handle_OP_Translocate"),
    translocate_wait: assumed(takp::QUESTION, "TAKP's hour; the server's own limit is none"),
    sacrifice_wait: assumed(Some(takp::QUESTION), "TAKP's hour"),
    anonymity_change: source(
        AnonymityChange::AtOnce,
        "Client::Handle_OP_SpawnAppearance",
    ),
    group_requests: source(GroupRequests::Stock, "Client::Handle_OP_GroupInvite2 and its neighbours"),
    pet_orders: source(PetOrders::EqMac, "Handle_OP_PetCommands and zone/pets.h"),
    station_items: source(StationItems::All, "Object::HandleCombine takes what the container holds"),
    combine_clear: source(
        CombineClear::BeforeReset,
        "Object::HandleCombine sends the clear and then the reset",
    ),
    bandage_stock: assumed(BandageStock::Unwatched, "the server's own inventory updates are taken to be enough"),
    skill_training: source(
        SkillTraining::OnSkillUpMac,
        "Client::OPGMTraining and Client::OPGMTrainSkill",
    ),
    assist_answer: assumed(
        AssistAnswer::OneAtATime,
        "this client's own pace; the Mac program's is not read (6.585c)",
    ),
    roll_ends: assumed(
        RollEnds::UpTo32000,
        "this client's own bounds; the Mac program's are not read (6.585b)",
    ),
    emote_text: source(EmoteText::AsTyped, "Client::Handle_OP_Emote"),
    surname_limits: source(
        Some(SurnameLimits { level: 20, longest: 19 }),
        "Client::Handle_OP_Surname refuses the rest, and says the client does so first",
    ),
    gem_press: assumed(GemPress::WhenRefreshed, "this client's own clocks; the Mac program's are not read"),
};
