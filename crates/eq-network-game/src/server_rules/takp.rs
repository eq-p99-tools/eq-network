//! Stock TAKP (`EQMacEmu`), from its source at 44afcbf.

use super::{
    assumed, decided, program, source, unused, watched, AfterYes, AnonymityChange, AssistAnswer,
    BandageStock, BuffCancel, CoinSplit, CombineClear, CorpseConsent, EmoteText, GemPress,
    GroupRequests, PeerClose, PetOrders, Questions, RollEnds, Server, ServerRules, SkillTraining,
    StationItems, SurnameLimits, Worlds,
};
use crate::{
    food,
    inventory::{ItemRules, MoveRules},
    spell_tables::ProviderPolicy,
};
use std::time::Duration;

/// How long a question may wait: the hour the server gives the client's
/// dialogs (`PendingConfirmationTimeoutMs`).
pub(super) const QUESTION: Duration = Duration::from_hours(1);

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
        "Client::Logout answers, then FinishDisconnect saves, tells the world and closes; the world refuses until told",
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
    hungry_at: source(
        food::TAKP_HUNGRY,
        "Client::Hungry, whose comment has its client eat below 3000",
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
    disciplines_by_name: source(
        false,
        "Client::Handle_OP_Discipline takes a number for the class, and no list is sent",
    ),
    luclin_port_begins: source(true, "Mob::DoCastSpell reports them as 2935"),
    buff_cancel: source(BuffCancel::MacRecord, "Client::Handle_OP_Buff"),
    own_death_report: source(
        Some(-11),
        "zone/attack.cpp Mob::HasDied takes below -10 as dead; no report goes out yet",
    ),
    corpse_consent: source(CorpseConsent::Toggles, "Client::Handle_OP_Consent"),
    corpse_drop: source(false, "the server has no such request"),
    corpse_summon_pace: assumed(
        Some(Duration::from_millis(250)),
        "this client's own pace (6.591c)",
    ),
    resurrection_question: assumed(Questions::Any, "every offer read so far named the player"),
    resurrection_yes: source(
        AfterYes::ClientFollows,
        "Client::Handle_OP_RezzAnswer sends its kept offer again on OP_RezzComplete",
    ),
    resurrection_wait: source(
        QUESTION,
        "PendingConfirmationTimeoutMs, an hour for the dialog",
    ),
    translocate_question: assumed(Questions::Any, "every offer read so far named the player"),
    translocate_yes: source(
        AfterYes::ServerMoves,
        "Client::Handle_OP_Translocate sends the offer back, which is read as the server's move",
    ),
    translocate_wait: source(
        QUESTION,
        "PendingConfirmationTimeoutMs, an hour for the dialog",
    ),
    sacrifice_wait: source(
        Some(QUESTION),
        "PendingConfirmationTimeoutMs, an hour for the dialog",
    ),
    anonymity_change: source(AnonymityChange::AtOnce, "Client::Handle_OP_SpawnAppearance"),
    group_requests: watched(
        GroupRequests::Stock,
        "checked on a local server with two characters",
    ),
    pet_orders: source(PetOrders::EqMac, "Handle_OP_PetCommands and zone/pets.h"),
    station_items: source(
        StationItems::All,
        "Object::HandleCombine takes what the container holds",
    ),
    combine_clear: source(
        CombineClear::BeforeReset,
        "Object::HandleCombine sends the clear and then the reset",
    ),
    bandage_stock: assumed(
        BandageStock::Unwatched,
        "the server's own inventory updates are taken to be enough",
    ),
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
        Some(SurnameLimits {
            level: 20,
            longest: 19,
        }),
        "Client::Handle_OP_Surname refuses the rest, and says the client does so first",
    ),
    gem_press: assumed(
        GemPress::WhenRefreshed,
        "this client's own clocks; the Mac program's are not read",
    ),
};
