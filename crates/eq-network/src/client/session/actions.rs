//! One table of what in-flight actions hold and what new commands need, and
//! one check that a command is still fresh.
//!
//! Controllers still decide when their own action starts and ends (a cast begins
//! and is interrupted, a book edit is answered, a scribe consumes its scroll). This
//! module only turns their current state into held resources and refuses any
//! command that needs one of them, or that was made for an earlier admission or
//! too long ago, so these are decided in one place instead of by per-action guards.
use super::{casting, ClientCommand, ClientEvent, Events};
use anyhow::Result;
use eq_network_game::{
    abilities::Ability,
    inventory::InventorySlot,
    spells::BookActionStatus,
    world::{CampStatus, WorldEvent},
};
use std::time::{Duration, Instant};

/// How long a command stays fresh after the host made it.
fn freshness(command: &ClientCommand) -> Duration {
    match command {
        // A zone line is crossed where the player stands now, and a movement
        // calibration belongs to the movement that follows it.
        ClientCommand::CrossZoneLine { .. }
        | ClientCommand::ConfigureMotion { .. }
        | ClientCommand::LiquidDamage { .. } => Duration::from_millis(250),
        _ => Duration::from_secs(1),
    }
}

/// Why a command can no longer be carried out: it names an earlier admission
/// or is no longer fresh. A current-admission move's freshness is the
/// movement guard's to judge.
pub(super) fn stale(
    command: &ClientCommand,
    session_id: u64,
    now: Instant,
) -> Option<&'static str> {
    if command
        .session_id()
        .is_some_and(|requested| requested != session_id)
    {
        return Some("That was meant for an earlier zone visit");
    }
    // A pad completion is fresh for exactly its pending revision, even if
    // the host frame stalled. Corrections and admission changes cancel it.
    if matches!(
        command,
        ClientCommand::Move(_)
            | ClientCommand::GroundFrame { .. }
            | ClientCommand::SwimFrame { .. }
            | ClientCommand::FinishLocalPad { .. }
    ) {
        return None;
    }
    let created = command.created()?;
    (created > now || now.duration_since(created) >= freshness(command))
        .then_some("The request expired")
}

/// Game state an in-flight action may hold exclusively.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Resource {
    /// Casting a spell or item click effect.
    Casting,
    /// A Bard's own song in flight, under the Titanium program's rules
    /// (read R49-21d): it holds only what a command waiting on `Casting`
    /// still waits for during a song (`goes_during_song`).
    Song,
    /// A cast request the server hasn't acknowledged yet: the Titanium
    /// program's pending action ([0x9248d0], read R49-34 d). Only a gem's
    /// forget waits on it without waiting on `Casting` too.
    PendingCast,
    /// The spellbook and memorized gems.
    Spellbook,
    /// Inventory contents, including the cursor.
    Inventory,
    /// Item placement on the cursor or in an open station.
    CursorAndStation,
    /// Another request to pick an item up from the ground.
    GroundPickup,
    /// A merchant's or a trader's window, whose lists come in the same
    /// packets: one at a time.
    Shopping,
}

/// Resources held right now, each with the reason shown to a refused command.
pub(super) struct Held(Vec<(Resource, &'static str)>);

impl Held {
    /// The holds of every action in flight, the features' first.
    pub(super) fn new(holds: Vec<(Resource, &'static str)>) -> Self {
        Self(holds)
    }

    /// The hold of a cast in flight.
    #[cfg(test)]
    fn casting(cast_guard: &casting::CastGuard) -> Self {
        Self(cast_guard.hold().into_iter().collect())
    }

    /// The reason a command must wait, if it needs anything held.
    pub(super) fn conflict(&self, command: &ClientCommand) -> Option<&'static str> {
        let needs = needs(command);
        self.0
            .iter()
            .find(|(resource, _)| match resource {
                Resource::CursorAndStation => touches_cursor_or_station(command),
                Resource::Song => needs.contains(&Resource::Casting) && !goes_during_song(command),
                _ => needs.contains(resource),
            })
            .map(|(_, reason)| *reason)
    }
}

/// What goes out at once while a Bard's song is kept, though it waits for
/// any other cast. The Titanium program holds nothing because of a song:
/// each of its gates tests for a spell held that isn't a song (read
/// R49-21d). The rest still wait during a song: the program's side of
/// them is unread.
fn goes_during_song(command: &ClientCommand) -> bool {
    match command {
        // The strike gate 0x47c9c6 lets class 8 through.
        ClientCommand::UseAbility { ability, .. } => ability.strikes(),
        // Right-click use (0x519da6) and an item's click-cast (0x411f3d's
        // item path, which starts the item cast alongside the song). The
        // belt uses the same click path.
        ClientCommand::UseItem(_)
        | ClientCommand::UseBeltItem(_)
        // Left-click moves (0x519356); a cursor move needs no cast anyway.
        | ClientCommand::MoveInventory(_)
        // [I] A ranged attack is taken as a strike; its gate is unread.
        | ClientCommand::RangedAttack(_)
        // A gem click while singing stops the song and casts nothing
        // (0x4ecb56): the casting feature does that, so it must reach it.
        | ClientCommand::CastSpell { .. }
        // [I] The answer leaves the song alone; the request's own gate is
        // unread (R49-48 a, 6.542). A forget waits on no cast at all, only
        // on a pending request (R49-34 d).
        | ClientCommand::MemorizeSpell { .. } => true,
        _ => false,
    }
}

fn touches_cursor_or_station(command: &ClientCommand) -> bool {
    let touches = |slot: InventorySlot| {
        slot == InventorySlot::CURSOR || slot.is_in_cursor_bag() || slot.is_world()
    };
    match command {
        ClientCommand::MoveInventory(request) => touches(request.from) || touches(request.to),
        ClientCommand::Sell { slot, .. } => touches(InventorySlot(*slot)),
        ClientCommand::Consume { slot, .. } | ClientCommand::ApplyPoison { slot, .. } => {
            touches(*slot)
        }
        ClientCommand::DestroyItem(_)
        | ClientCommand::DropItem(_)
        | ClientCommand::PickUp { .. }
        | ClientCommand::ScribeSpell { .. }
        | ClientCommand::LootItem { .. }
        | ClientCommand::Buy { .. }
        | ClientCommand::AcceptTrade { .. }
        | ClientCommand::Combine { .. } => true,
        _ => false,
    }
}

/// What a command needs exclusively. Every command is named, so a new one is
/// a decision here.
#[allow(clippy::too_many_lines)] // Keep the exhaustive resource table together.
pub(super) fn needs(command: &ClientCommand) -> &'static [Resource] {
    use Resource::{
        Casting, CursorAndStation, GroundPickup, Inventory, PendingCast, Shopping, Spellbook,
    };
    match command {
        ClientCommand::Shop { open: true, .. } => &[Shopping],
        ClientCommand::CastSpell { .. }
        | ClientCommand::UseKnightAbility { .. }
        | ClientCommand::UseDiscipline { .. } => &[Casting],
        // `EQEmu` ignores a strike during a cast. A Bard's song holds
        // `Song` instead, which a strike passes (R49-21d).
        ClientCommand::UseAbility { ability, .. } => match ability {
            Ability::BindWound => &[Casting, Inventory],
            ability if ability.strikes() => &[Casting],
            _ => &[],
        },
        // The server copies what is worn as a bandolier save arrives, so the
        // save waits for a cast (6.564 E2, inferred until R49-45 b) and for
        // a move in flight, which would change what the session copies.
        ClientCommand::UseItem(_)
        | ClientCommand::UseBeltItem(_)
        | ClientCommand::RangedAttack(_)
        | ClientCommand::SaveBandolier { .. } => &[Casting, Inventory],
        // A swap moves what the server never confirms: it waits for a
        // cast, a station and a trader's window as well (6.566, inferred
        // until R49-45 b).
        ClientCommand::SwapBandolier { .. } => &[Casting, Inventory, CursorAndStation, Shopping],
        ClientCommand::ScribeSpell { .. } => &[Casting, Spellbook, Inventory],
        // A right click forgets a filled gem at once, even mid-cast, while
        // no request is pending (0x4eccc6, read R49-34 d: Titanium's; the
        // Mac-era and RoF2 programs are taken to match, inferred).
        ClientCommand::ForgetSpell { .. } => &[PendingCast, Spellbook],
        ClientCommand::MemorizeSpell { .. }
        | ClientCommand::DeleteSpell { .. }
        | ClientCommand::SwapSpell { .. } => &[Casting, Spellbook],
        // `EQEmu` and TAKP disconnect a player who moves an item from anywhere
        // but the cursor during a cast that is not a bard song
        // (`Client::Handle_OP_MoveItem`, "Inventory desync"). A Bard's song
        // holds `Song` instead, which a move passes (R49-21d). That the
        // official client refuses such a move during another cast, rather
        // than interrupting it, is inferred.
        ClientCommand::MoveInventory(request) if request.from != InventorySlot::CURSOR => {
            &[Casting, Inventory]
        }
        // A pickup needs the cursor and its own duplicate-request gate.
        ClientCommand::PickUp { .. } => &[Inventory, GroundPickup],
        ClientCommand::DropItem(_) => &[Casting, Inventory, GroundPickup],
        // Give hands the trade slots over.
        ClientCommand::MoveInventory(_)
        | ClientCommand::DestroyItem(_)
        | ClientCommand::Buy { .. }
        | ClientCommand::Sell { .. }
        | ClientCommand::Consume { .. }
        // A poison put on is taken from the inventory by the server's record.
        | ClientCommand::ApplyPoison { .. }
        | ClientCommand::AcceptTrade { .. }
        // A combine takes the container's contents and puts what was made
        // on the cursor.
        | ClientCommand::Combine { .. } => &[Inventory],
        ClientCommand::CancelBuff(_)
        | ClientCommand::SelectServer { .. }
        | ClientCommand::SelectCharacter { .. }
        | ClientCommand::GenerateName { .. }
        | ClientCommand::DeleteCharacter(_)
        | ClientCommand::CreateCharacter { .. }
        | ClientCommand::ClickDoor { .. }
        | ClientCommand::CrossZoneLine { .. }
        | ClientCommand::FinishLocalPad { .. }
        | ClientCommand::SetPosture { .. }
        | ClientCommand::FeignLanded { .. }
        | ClientCommand::OwnHitPoints { .. }
        | ClientCommand::SendChat(_)
        | ClientCommand::SendChatInAdmission { .. }
        // The chat server's link is its own connection.
        | ClientCommand::ChatChannel { .. }
        | ClientCommand::DepopLocalNpc { .. }
        | ClientCommand::InspectItem { .. }
        | ClientCommand::Consider { .. }
        | ClientCommand::Camp { .. }
        | ClientCommand::ExitAtOnce { .. }
        // A death holds nothing: whatever was under way ends with it.
        | ClientCommand::BledOut { .. }
        | ClientCommand::Loot { .. }
        | ClientCommand::LootItem { .. }
        | ClientCommand::EndLoot { .. }
        | ClientCommand::Shop { .. }
        // Asking holds nothing, and closing a window must always be possible;
        // coins are not items.
        | ClientCommand::OfferTrade { .. }
        | ClientCommand::CancelTrade { .. }
        | ClientCommand::SetPlayerTrade { .. }
        | ClientCommand::MoveCoins { .. }
        | ClientCommand::DestroyCoins { .. }
        | ClientCommand::Jump { .. }
        // Damage done holds nothing back.
        | ClientCommand::EnvironmentalDamage { .. }
        | ClientCommand::LiquidDamage { .. }
        // Nor does dropping invisibility, which goes before the cast.
        | ClientCommand::DropInvisibility { .. }
        | ClientCommand::StopSong { .. }
        // Stopping a cast must work during one; a yell holds nothing.
        | ClientCommand::StopCasting { .. }
        | ClientCommand::YellForHelp { .. }
        // Nor does a shield: the server keeps its recast. Nor does asking
        // about a discipline's reuse, which the server answers.
        | ClientCommand::Shield { .. }
        | ClientCommand::AskDisciplineReuse { .. }
        // Nor does a weapon stance, one state bit.
        | ClientCommand::ToggleStance { .. }
        // Nor do the journal's requests: the journal paces its own.
        | ClientCommand::AcceptTask { .. }
        | ClientCommand::DeclineTasks { .. }
        | ClientCommand::CancelTask { .. }
        | ClientCommand::AskTaskHistory { .. }
        | ClientCommand::ListTaskTimers { .. }
        // A challenge holds nothing; the duel feature paces it.
        | ClientCommand::ChallengeDuel { .. }
        | ClientCommand::DeclineDuel { .. }
        // A report to the staff holds nothing back either.
        | ClientCommand::SendPetition { .. }
        | ClientCommand::ReportBug { .. }
        | ClientCommand::SendFeedback { .. }
        | ClientCommand::EmoteAnimation { .. }
        | ClientCommand::AutoAttack { .. }
        | ClientCommand::SelectTarget { .. }
        | ClientCommand::WhoAll { .. }
        | ClientCommand::Pet { .. }
        | ClientCommand::Training { .. }
        | ClientCommand::AnswerResurrection { .. }
        | ClientCommand::AnswerSacrifice { .. }
        | ClientCommand::AnswerTranslocate { .. }
        | ClientCommand::AnswerDuel { .. }
        | ClientCommand::RespondToPopup { .. }
        | ClientCommand::InspectPlayer { .. }
        | ClientCommand::InspectSpawn { .. }
        | ClientCommand::SetInspectNote { .. }
        | ClientCommand::InviteToGroup { .. }
        | ClientCommand::FollowGroup { .. }
        | ClientCommand::DeclineGroup { .. }
        | ClientCommand::Disband { .. }
        | ClientCommand::ToggleAway { .. }
        | ClientCommand::LookForGroup { .. }
        | ClientCommand::ToggleAnonymous { .. }
        | ClientCommand::ToggleRoleplay { .. }
        | ClientCommand::ShowHelm { .. }
        | ClientCommand::Random { .. }
        | ClientCommand::Surname { .. }
        | ClientCommand::RequestTitles { .. }
        | ClientCommand::SetTitle { .. }
        | ClientCommand::TrainAlternateAdvancement { .. }
        | ClientCommand::SetAlternateAdvancementSplit { .. }
        // The server judges a cast in flight itself; the program's own
        // check is read R49-39b.
        | ClientCommand::ActivateAlternateAdvancement { .. }
        | ClientCommand::BazaarSearch { .. }
        | ClientCommand::BazaarWelcome { .. }
        | ClientCommand::BrowseTrader { .. }
        | ClientCommand::EndBrowse { .. }
        | ClientCommand::ClearBandolier { .. }
        | ClientCommand::SetPotionBelt { .. }
        | ClientCommand::ClearPotionBelt { .. }
        | ClientCommand::Emote { .. }
        | ClientCommand::SocialEmote { .. }
        | ClientCommand::Assist { .. }
        | ClientCommand::WhoFriends { .. }
        | ClientCommand::Track { .. }
        | ClientCommand::ChangeCoins { .. }
        | ClientCommand::SplitCoins { .. }
        | ClientCommand::SetAutoSplit { .. }
        | ClientCommand::RequestGuildMotd { .. }
        | ClientCommand::AnswerGuildInvite { .. }
        | ClientCommand::GuildInvite { .. }
        | ClientCommand::GuildRemove { .. }
        | ClientCommand::SetGuildMotd { .. }
        | ClientCommand::GuildMakeLeader { .. }
        | ClientCommand::GuildDemote { .. }
        | ClientCommand::RaidInvite { .. }
        | ClientCommand::RaidAccept { .. }
        | ClientCommand::RaidDecline { .. }
        | ClientCommand::RaidLeave { .. }
        | ClientCommand::RaidLock { .. }
        | ClientCommand::RaidMove { .. }
        | ClientCommand::RaidMakeLeader { .. }
        | ClientCommand::RaidRemove { .. }
        | ClientCommand::ReadItem { .. }
        // Opening a container holds nothing, and closing one must always be
        // possible.
        | ClientCommand::OpenContainer { .. }
        | ClientCommand::CloseContainer { .. }
        | ClientCommand::PointPurchase { .. }
        | ClientCommand::SetCorpseAutoConsent { .. }
        | ClientCommand::Consent { .. }
        | ClientCommand::SummonCorpse { .. }
        | ClientCommand::DragCorpse { .. }
        | ClientCommand::DropCorpse { .. }
        | ClientCommand::ConfigureMotion { .. }
        | ClientCommand::SpeedInputs { .. }
        | ClientCommand::ClimbReach { .. }
        | ClientCommand::MovementPacketSnapshot { .. }
        | ClientCommand::DoorRadii { .. }
        | ClientCommand::AutoEat { .. }
        | ClientCommand::PoisonWait { .. }
        | ClientCommand::AnswerListPolls { .. }
        | ClientCommand::ChooseServerFilters { .. }
        | ClientCommand::SetServerFilters { .. }
        | ClientCommand::SetMovementOptions { .. }
        | ClientCommand::SetBookOptions { .. }
        | ClientCommand::PollSpellbook { .. }
        | ClientCommand::BoatControl { .. }
        | ClientCommand::ArrivalPlacement { .. }
        | ClientCommand::Move(_) | ClientCommand::GroundFrame { .. } | ClientCommand::SwimFrame { .. } => &[],
    }
}

/// Reports a refused command through the result event its caller waits for;
/// a command nobody waits on is only noted.
pub(super) fn refuse(command: &ClientCommand, reason: &str, log: &mut Events<'_>) -> Result<()> {
    refuse_officially(command, (reason, None), log)
}

/// Reports a refused command as [`refuse`] does, naming the official
/// client's string (`eqstr_us.txt`) for it where its result event has room.
pub(super) fn refuse_officially(
    command: &ClientCommand,
    official: (&str, Option<u32>),
    log: &mut Events<'_>,
) -> Result<()> {
    refuse_naming(command, official, &[], log)
}

/// Reports a refused command as [`refuse_officially`] does, with what the
/// official string names, in its order, where its result event has room
/// for that too.
pub(super) fn refuse_naming(
    command: &ClientCommand,
    (reason, official): (&str, Option<u32>),
    names: &[String],
    log: &mut Events<'_>,
) -> Result<()> {
    if let Some(mut event) = refusal(command, reason) {
        if let WorldEvent::RaidRefused { arguments, .. }
        | WorldEvent::TrainingRefused { arguments, .. } = &mut event
        {
            arguments.extend_from_slice(names);
        }
        if let WorldEvent::ConsumeRefused { string_id, .. }
        | WorldEvent::ApplyPoisonRefused { string_id, .. }
        | WorldEvent::CorpseRefused { string_id, .. }
        | WorldEvent::PetRefused { string_id, .. }
        | WorldEvent::CombineRefused { string_id, .. }
        | WorldEvent::GroupRefused { string_id, .. }
        | WorldEvent::GuildRefused { string_id, .. }
        | WorldEvent::CoinsRefused { string_id, .. }
        | WorldEvent::ListingRefused { string_id, .. }
        | WorldEvent::SocialRefused { string_id, .. }
        | WorldEvent::RaidRefused { string_id, .. }
        | WorldEvent::AbilityRefused { string_id, .. }
        | WorldEvent::TrainingRefused { string_id, .. } = &mut event
        {
            *string_id = official;
        }
        log.send(ClientEvent::World(event))?;
    }
    log.diagnostic(format!("Rejected {} command: {reason}", command.name()))
}

/// The result event that tells the host a command was refused; None for a
/// command whose caller waits on no result. Every command is named, so a new
/// one is a decision here.
#[allow(
    clippy::too_many_lines,
    reason = "every kind of command named, so that a new one is a decision here"
)]
fn refusal(command: &ClientCommand, reason: &str) -> Option<WorldEvent> {
    let error = Some(reason.to_owned());
    Some(match command {
        ClientCommand::FinishLocalPad { session_id, revision, .. } => WorldEvent::LocalPadRefused {
            session_id: *session_id, revision: *revision, reason: reason.into(),
        },
        ClientCommand::Move(request) | ClientCommand::GroundFrame { request, .. } | ClientCommand::SwimFrame { request, .. } => crate::client::motion_refused(request, reason),
        ClientCommand::DeleteCharacter(request) => WorldEvent::CharacterDeletion(eq_network_game::deletion::Update {
            request: request.clone(),
            progress: eq_network_game::deletion::Progress::NotSent(eq_network_game::deletion::Refusal::NotAtSelection),
        }),
        ClientCommand::CancelBuff(request) => WorldEvent::BuffCancellation(request.update(eq_network_game::buffs::cancel::Progress::Refused(reason.into()))),
        ClientCommand::ChooseServerFilters { .. } => WorldEvent::ServerFiltersRefused {
            session_id: None,
            reason: reason.into(),
        },
        ClientCommand::SetServerFilters { session_id, .. } => WorldEvent::ServerFiltersRefused {
            session_id: Some(*session_id),
            reason: reason.into(),
        },
        ClientCommand::CastSpell { .. }
        | ClientCommand::UseKnightAbility { .. }
        | ClientCommand::UseDiscipline { .. } => {
            return casting::rejected(command, reason);
        }
        ClientCommand::Consider { .. }
        | ClientCommand::AutoAttack { .. }
        | ClientCommand::RangedAttack(_) => {
            return super::combat::rejected(command, reason);
        }
        ClientCommand::Loot { .. }
        | ClientCommand::LootItem { .. }
        | ClientCommand::EndLoot { .. } => return super::looting::rejected(command, reason),
        ClientCommand::UseItem(request) => WorldEvent::ItemUseAction {
            session_id: request.session_id,
            request_id: request.request_id,
            error,
            string_id: None,
        },
        ClientCommand::UseBeltItem(request) => WorldEvent::ItemUseAction {
            session_id: request.session_id,
            request_id: request.request_id,
            error,
            string_id: None,
        },
        ClientCommand::DestroyItem(request) => WorldEvent::InventoryAction {
            session_id: request.session_id,
            revision: request.revision,
            sequence: None,
            update: None,
            error,
        },
        ClientCommand::DropItem(request) => WorldEvent::InventoryAction {
            session_id: request.session_id,
            revision: request.revision,
            sequence: None,
            update: None,
            error,
        },
        ClientCommand::MoveInventory(request) => WorldEvent::InventoryAction {
            session_id: request.session_id,
            revision: request.revision,
            sequence: request.sequence,
            update: None,
            error,
        },
        ClientCommand::Buy { session_id, .. }
        | ClientCommand::Sell { session_id, .. }
        | ClientCommand::OfferTrade { session_id, .. }
        | ClientCommand::AcceptTrade { session_id, .. }
        | ClientCommand::MoveCoins { session_id, .. }
        | ClientCommand::DestroyCoins { session_id, .. }
        | ClientCommand::Consume { session_id, .. }
        | ClientCommand::ApplyPoison { session_id, .. }
        | ClientCommand::ChatChannel { session_id, .. }
        | ClientCommand::UseAbility { session_id, .. }
        | ClientCommand::Pet { session_id, .. }
        | ClientCommand::Training { session_id, .. }
        | ClientCommand::AnswerResurrection { session_id, .. }
        | ClientCommand::AnswerSacrifice { session_id, .. }
        | ClientCommand::AnswerTranslocate { session_id, .. }
        | ClientCommand::AnswerDuel { session_id, .. }
        | ClientCommand::RespondToPopup { session_id, .. }
        | ClientCommand::InspectPlayer { session_id, .. }
        | ClientCommand::InspectSpawn { session_id, .. }
        | ClientCommand::SetInspectNote { session_id, .. }
        | ClientCommand::InviteToGroup { session_id, .. }
        | ClientCommand::FollowGroup { session_id, .. }
        | ClientCommand::DeclineGroup { session_id, .. }
        | ClientCommand::Disband { session_id }
        | ClientCommand::ToggleAway { session_id }
        | ClientCommand::LookForGroup { session_id, .. }
        | ClientCommand::ToggleAnonymous { session_id }
        | ClientCommand::ToggleRoleplay { session_id }
        | ClientCommand::ShowHelm { session_id, .. }
        | ClientCommand::Random { session_id, .. }
        | ClientCommand::Surname { session_id, .. }
        | ClientCommand::RequestTitles { session_id }
        | ClientCommand::SetTitle { session_id, .. }
        | ClientCommand::TrainAlternateAdvancement { session_id, .. }
        | ClientCommand::ActivateAlternateAdvancement { session_id, .. }
        | ClientCommand::SetAlternateAdvancementSplit { session_id, .. }
        | ClientCommand::BazaarSearch { session_id, .. }
        | ClientCommand::BazaarWelcome { session_id }
        | ClientCommand::BrowseTrader { session_id, .. }
        | ClientCommand::EndBrowse { session_id }
        | ClientCommand::SaveBandolier { session_id, .. }
        | ClientCommand::ClearBandolier { session_id, .. }
        | ClientCommand::SwapBandolier { session_id, .. }
        | ClientCommand::SetPotionBelt { session_id, .. }
        | ClientCommand::ClearPotionBelt { session_id, .. }
        | ClientCommand::YellForHelp { session_id, .. }
        | ClientCommand::Shield { session_id, .. }
        | ClientCommand::AskDisciplineReuse { session_id, .. }
        | ClientCommand::ToggleStance { session_id, .. }
        | ClientCommand::AcceptTask { session_id, .. }
        | ClientCommand::DeclineTasks { session_id }
        | ClientCommand::CancelTask { session_id, .. }
        | ClientCommand::AskTaskHistory { session_id, .. }
        | ClientCommand::ListTaskTimers { session_id, .. }
        | ClientCommand::ChallengeDuel { session_id, .. }
        | ClientCommand::DeclineDuel { session_id, .. }
        | ClientCommand::SendPetition { session_id, .. }
        | ClientCommand::ReportBug { session_id, .. }
        | ClientCommand::SendFeedback { session_id, .. }
        | ClientCommand::EmoteAnimation { session_id, .. }
        | ClientCommand::Emote { session_id, .. }
        | ClientCommand::SocialEmote { session_id, .. }
        | ClientCommand::Assist { session_id, .. }
        | ClientCommand::ChangeCoins { session_id, .. }
        | ClientCommand::SplitCoins { session_id, .. }
        | ClientCommand::SetAutoSplit { session_id, .. }
        | ClientCommand::RequestGuildMotd { session_id, .. }
        | ClientCommand::AnswerGuildInvite { session_id, .. }
        | ClientCommand::GuildInvite { session_id, .. }
        | ClientCommand::GuildRemove { session_id, .. }
        | ClientCommand::SetGuildMotd { session_id, .. }
        | ClientCommand::GuildMakeLeader { session_id, .. }
        | ClientCommand::GuildDemote { session_id, .. }
        | ClientCommand::RaidInvite { session_id, .. }
        | ClientCommand::RaidAccept { session_id }
        | ClientCommand::RaidDecline { session_id }
        | ClientCommand::RaidLeave { session_id }
        | ClientCommand::RaidLock { session_id, .. }
        | ClientCommand::RaidMove { session_id, .. }
        | ClientCommand::RaidMakeLeader { session_id, .. }
        | ClientCommand::RaidRemove { session_id, .. }
        | ClientCommand::ReadItem { session_id, .. }
        | ClientCommand::Combine { session_id, .. }
        | ClientCommand::PointPurchase { session_id, .. }
        | ClientCommand::SetCorpseAutoConsent { session_id, .. }
        | ClientCommand::Consent { session_id, .. }
        | ClientCommand::SummonCorpse { session_id, .. }
        | ClientCommand::DragCorpse { session_id, .. }
        | ClientCommand::DropCorpse { session_id, .. }
        | ClientCommand::CrossZoneLine { session_id, .. }
        => {
            return reasoned(command, *session_id, reason.into());
        }
        ClientCommand::PickUp {
            session_id,
            drop_id,
            ..
        }
        | ClientCommand::OpenContainer {
            session_id,
            drop_id,
            ..
        } => WorldEvent::ObjectAction {
            session_id: *session_id,
            drop_id: *drop_id,
            error,
        },
        ClientCommand::ClickDoor {
            session_id,
            door_id,
            ..
        } => WorldEvent::DoorAction {
            session_id: *session_id,
            door_id: *door_id,
            error,
            string_id: None,
        },
        ClientCommand::SetMovementOptions { session_id, request_id, .. } => WorldEvent::MovementOptionsRefused {
            session_id: *session_id,
            request_id: *request_id,
            reason: reason.into(),
        },
        ClientCommand::Camp { .. } | ClientCommand::ExitAtOnce { .. } => WorldEvent::Camp(CampStatus::Rejected(reason.into())),
        ClientCommand::SelectTarget {
            session_id,
            request_id,
            spawn_id,
            ..
        } => WorldEvent::TargetRejected {
            session_id: *session_id,
            request_id: *request_id,
            spawn_id: *spawn_id,
            state: None,
            reason: reason.into(),
        },
        ClientCommand::ScribeSpell { .. }
        | ClientCommand::MemorizeSpell { .. }
        | ClientCommand::ForgetSpell { .. }
        | ClientCommand::DeleteSpell { .. }
        | ClientCommand::SwapSpell { .. } => {
            WorldEvent::BookAction(BookActionStatus::Rejected(reason.into()))
        }
        ClientCommand::SelectServer { .. }
        | ClientCommand::SelectCharacter { .. }
        | ClientCommand::GenerateName { .. }
        | ClientCommand::CreateCharacter { .. }
        | ClientCommand::BoatControl { .. }
        | ClientCommand::ArrivalPlacement { .. }
        | ClientCommand::SetPosture { .. }
        | ClientCommand::FeignLanded { .. }
        | ClientCommand::OwnHitPoints { .. }
        | ClientCommand::SendChat(_)
        | ClientCommand::SendChatInAdmission { .. }
        | ClientCommand::DepopLocalNpc { .. }
        | ClientCommand::InspectItem { .. }
        | ClientCommand::Shop { .. }
        | ClientCommand::CancelTrade { .. }
        | ClientCommand::SetPlayerTrade { .. }
        | ClientCommand::Jump { .. }
        | ClientCommand::EnvironmentalDamage { .. }
        | ClientCommand::LiquidDamage { .. }
        | ClientCommand::DropInvisibility { .. }
        | ClientCommand::StopSong { .. }
        | ClientCommand::StopCasting { .. }
        | ClientCommand::WhoAll { .. }
        | ClientCommand::WhoFriends { .. }
        | ClientCommand::Track { .. }
        | ClientCommand::ConfigureMotion { .. }
        | ClientCommand::SpeedInputs { .. }
        | ClientCommand::ClimbReach { .. }
        | ClientCommand::MovementPacketSnapshot { .. }
        | ClientCommand::DoorRadii { .. }
        | ClientCommand::AutoEat { .. }
        | ClientCommand::PoisonWait { .. }
        | ClientCommand::AnswerListPolls { .. }
        | ClientCommand::SetBookOptions { .. }
        | ClientCommand::PollSpellbook { .. }
        | ClientCommand::CloseContainer { .. }
        // The host sends a death report on its own; nobody waits on it.
        | ClientCommand::BledOut { .. } => return None,
    })
}

/// The refusal that is only a reason, for the admission that asked: what a
/// merchant, a trade, coins, food, an ability, a pet, a guildmaster, a
/// corpse or a zone line would not do.
#[allow(
    clippy::too_many_lines,
    reason = "one arm for each family of result events"
)]
fn reasoned(command: &ClientCommand, session_id: u64, reason: String) -> Option<WorldEvent> {
    Some(match command {
        ClientCommand::Buy { .. } | ClientCommand::Sell { .. } => {
            WorldEvent::MerchantRefused { session_id, reason }
        }
        ClientCommand::OfferTrade { .. } | ClientCommand::AcceptTrade { .. } => {
            WorldEvent::ExchangeRefused { session_id, reason }
        }
        ClientCommand::MoveCoins { .. }
        | ClientCommand::DestroyCoins { .. }
        | ClientCommand::ChangeCoins { .. }
        | ClientCommand::SplitCoins { .. }
        | ClientCommand::SetAutoSplit { .. } => WorldEvent::CoinsRefused {
            session_id,
            reason,
            string_id: None,
        },
        ClientCommand::RequestGuildMotd { .. }
        | ClientCommand::AnswerGuildInvite { .. }
        | ClientCommand::GuildInvite { .. }
        | ClientCommand::GuildRemove { .. }
        | ClientCommand::SetGuildMotd { .. }
        | ClientCommand::GuildMakeLeader { .. }
        | ClientCommand::GuildDemote { .. } => WorldEvent::GuildRefused {
            session_id,
            reason,
            string_id: None,
        },
        ClientCommand::Consume { .. } => WorldEvent::ConsumeRefused {
            session_id,
            reason,
            string_id: None,
        },
        ClientCommand::ApplyPoison { .. } => WorldEvent::ApplyPoisonRefused {
            session_id,
            reason,
            string_id: None,
        },
        ClientCommand::ChatChannel { .. } => WorldEvent::ChatChannelRefused { session_id, reason },
        ClientCommand::UseAbility { .. } => WorldEvent::AbilityRefused {
            session_id,
            reason,
            string_id: None,
            arguments: Vec::new(),
        },
        ClientCommand::Pet { .. } => WorldEvent::PetRefused {
            session_id,
            reason,
            string_id: None,
        },
        ClientCommand::Training { .. } => WorldEvent::TrainingRefused {
            session_id,
            reason,
            string_id: None,
            arguments: Vec::new(),
        },
        ClientCommand::AnswerResurrection { offer_id, .. } => WorldEvent::ResurrectionRefused {
            offer_id: *offer_id,
            session_id,
            reason,
        },
        ClientCommand::AnswerSacrifice { .. } => {
            WorldEvent::SacrificeRefused { session_id, reason }
        }
        ClientCommand::AnswerTranslocate { offer_id, .. } => WorldEvent::TranslocateRefused {
            offer_id: *offer_id,
            session_id,
            reason,
        },
        ClientCommand::AnswerDuel { offer_id, .. } => WorldEvent::DuelRefused {
            offer_id: *offer_id,
            session_id,
            reason,
        },
        ClientCommand::InspectPlayer { .. } | ClientCommand::InspectSpawn { .. } => {
            WorldEvent::PlayerInspectionRefused { session_id, reason }
        }
        ClientCommand::InviteToGroup { .. }
        | ClientCommand::FollowGroup { .. }
        | ClientCommand::DeclineGroup { .. }
        | ClientCommand::Disband { .. } => WorldEvent::GroupRefused {
            session_id,
            reason,
            string_id: None,
        },
        ClientCommand::ToggleAway { .. }
        | ClientCommand::LookForGroup { .. }
        | ClientCommand::ToggleAnonymous { .. }
        | ClientCommand::ToggleRoleplay { .. }
        | ClientCommand::ShowHelm { .. } => WorldEvent::ListingRefused {
            session_id,
            reason,
            string_id: None,
        },
        ClientCommand::SendPetition { .. } => WorldEvent::ReportRefused {
            session_id,
            report: eq_network_game::reports::ReportKind::Petition,
            reason,
        },
        ClientCommand::ReportBug { .. } => WorldEvent::ReportRefused {
            session_id,
            report: eq_network_game::reports::ReportKind::Bug,
            reason,
        },
        ClientCommand::SendFeedback { .. } => WorldEvent::ReportRefused {
            session_id,
            report: eq_network_game::reports::ReportKind::Feedback,
            reason,
        },
        ClientCommand::Random { .. }
        | ClientCommand::Surname { .. }
        | ClientCommand::RequestTitles { .. }
        | ClientCommand::SetTitle { .. }
        | ClientCommand::YellForHelp { .. }
        | ClientCommand::Shield { .. }
        | ClientCommand::AskDisciplineReuse { .. }
        | ClientCommand::ToggleStance { .. }
        | ClientCommand::ChallengeDuel { .. }
        | ClientCommand::DeclineDuel { .. }
        | ClientCommand::EmoteAnimation { .. }
        | ClientCommand::Emote { .. }
        | ClientCommand::SocialEmote { .. }
        | ClientCommand::Assist { .. } => WorldEvent::SocialRefused {
            session_id,
            reason,
            string_id: None,
        },
        ClientCommand::RaidInvite { .. }
        | ClientCommand::RaidAccept { .. }
        | ClientCommand::RaidDecline { .. }
        | ClientCommand::RaidLeave { .. }
        | ClientCommand::RaidLock { .. }
        | ClientCommand::RaidMove { .. }
        | ClientCommand::RaidMakeLeader { .. }
        | ClientCommand::RaidRemove { .. } => WorldEvent::RaidRefused {
            session_id,
            reason,
            string_id: None,
            arguments: Vec::new(),
        },
        ClientCommand::ReadItem { .. } => WorldEvent::ReadRefused { session_id, reason },
        ClientCommand::TrainAlternateAdvancement { .. }
        | ClientCommand::ActivateAlternateAdvancement { .. }
        | ClientCommand::SetAlternateAdvancementSplit { .. } => {
            WorldEvent::AlternateAdvancementRefused {
                session_id,
                reason,
                refusal: None,
            }
        }
        ClientCommand::BazaarSearch { .. }
        | ClientCommand::BazaarWelcome { .. }
        | ClientCommand::BrowseTrader { .. }
        | ClientCommand::EndBrowse { .. } => WorldEvent::BazaarRefused { session_id, reason },
        ClientCommand::SaveBandolier { .. }
        | ClientCommand::ClearBandolier { .. }
        | ClientCommand::SwapBandolier { .. }
        | ClientCommand::SetPotionBelt { .. }
        | ClientCommand::ClearPotionBelt { .. } => {
            WorldEvent::BandolierRefused { session_id, reason }
        }
        ClientCommand::AcceptTask { .. }
        | ClientCommand::DeclineTasks { .. }
        | ClientCommand::CancelTask { .. }
        | ClientCommand::AskTaskHistory { .. }
        | ClientCommand::ListTaskTimers { .. } => WorldEvent::TaskRefused { session_id, reason },
        ClientCommand::Combine { .. } => WorldEvent::CombineRefused {
            session_id,
            reason,
            string_id: None,
        },
        ClientCommand::PointPurchase { .. } => WorldEvent::PointPurchases {
            session_id: command.session_id().unwrap_or_default(),
            update: eq_network_game::purchases::Update::Refused(reason.to_owned()),
        },
        ClientCommand::SetCorpseAutoConsent { .. }
        | ClientCommand::Consent { .. }
        | ClientCommand::SummonCorpse { .. }
        | ClientCommand::DragCorpse { .. }
        | ClientCommand::DropCorpse { .. } => WorldEvent::CorpseRefused {
            session_id,
            reason,
            string_id: None,
        },
        ClientCommand::CrossZoneLine { .. } => WorldEvent::ZoneLineRejected { session_id, reason },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use casting::CastGuard;

    #[test]
    fn refusal_diagnostics_name_commands_without_their_payloads() {
        use super::super::feature::testing;
        use eq_network_game::chat::OutboundChat;
        for (command, expected) in [
            (
                ClientCommand::SendChat(OutboundChat::Tell {
                    recipient: "SyntheticRecipient".into(),
                    message: "Synthetic message body".into(),
                }),
                "Rejected SendChat command: Not available on this server",
            ),
            (
                ClientCommand::InspectItem {
                    session_id: 123_456_789,
                    link_body: "SyntheticLinkBody".into(),
                },
                "Rejected InspectItem command: Not available on this server",
            ),
        ] {
            let outcome =
                testing::run(|out| refuse(&command, "Not available on this server", out.log));
            outcome.result.unwrap();
            assert_eq!(outcome.sent, []);
            let [ClientEvent::Diagnostic(message)] = outcome.events.as_slice() else {
                panic!("a fire-and-forget refusal should emit one diagnostic");
            };
            assert_eq!(message, expected);
            for payload in [
                "SyntheticRecipient",
                "Synthetic message body",
                "SyntheticLinkBody",
                "123456789",
            ] {
                assert!(!message.contains(payload));
            }
        }
        let command = ClientCommand::ClickDoor {
            session_id: 5,
            door_id: 3,
            point: None,
            created: Instant::now(),
        };
        let outcome = testing::run(|out| refuse(&command, "Not available on this server", out.log));
        outcome.result.unwrap();
        assert_eq!(outcome.sent, []);
        assert!(matches!(outcome.events.as_slice(), [
            ClientEvent::World(WorldEvent::DoorAction { session_id: 5, door_id: 3, error: Some(reason), .. }),
            ClientEvent::Diagnostic(message),
        ] if reason == "Not available on this server" && message == "Rejected ClickDoor command: Not available on this server"));
    }

    #[test]
    fn commands_for_an_earlier_admission_or_made_too_long_ago_are_stale() {
        let now = Instant::now();
        let ago = |millis| now.checked_sub(Duration::from_millis(millis)).unwrap();
        let camp = |session_id, created| ClientCommand::Camp {
            session_id,
            created,
        };
        assert_eq!(stale(&camp(1, now), 1, now), None);
        assert_eq!(stale(&camp(1, ago(999)), 1, now), None);
        assert_eq!(
            stale(&camp(1, ago(1000)), 1, now),
            Some("The request expired")
        );
        assert_eq!(
            stale(&camp(1, now + Duration::from_millis(1)), 1, now),
            Some("The request expired")
        );
        assert_eq!(
            stale(&camp(2, now), 1, now),
            Some("That was meant for an earlier zone visit")
        );
        let cross = |created| ClientCommand::CrossZoneLine {
            session_id: 1,
            destination: eq_network_game::zoning::ZoneLineDestination::Reference(1),
            position: eq_network_game::world::Position::default(),
            created,
        };
        assert_eq!(stale(&cross(ago(249)), 1, now), None);
        assert!(stale(&cross(ago(250)), 1, now).is_some());
        // A command that may wait only has to name this admission.
        let close = |session_id| ClientCommand::EndLoot {
            session_id,
            corpse_id: 7,
        };
        assert_eq!(stale(&close(1), 1, now), None);
        assert!(stale(&close(2), 1, now).is_some());
    }

    #[test]
    fn refusals_answer_through_the_event_each_command_waits_for() {
        let now = Instant::now();
        let door = ClientCommand::ClickDoor {
            session_id: 1,
            door_id: 4,
            point: None,
            created: now,
        };
        assert!(matches!(
            refusal(&door, "No"),
            Some(WorldEvent::DoorAction { door_id: 4, error: Some(error), .. }) if error == "No"
        ));
        assert!(matches!(
            refusal(&memorize(), "No"),
            Some(WorldEvent::BookAction(BookActionStatus::Rejected(_)))
        ));
        let jump = ClientCommand::Jump {
            session_id: 1,
            posture: eq_network_game::command::JumpPosture::Keep,
            created: now,
        };
        assert!(refusal(&jump, "No").is_none());
    }

    fn cast() -> ClientCommand {
        ClientCommand::CastSpell {
            session_id: 1,
            gem: 0,
            spell_id: 42,
            target_id: 7,
            created: Instant::now(),
        }
    }

    fn memorize() -> ClientCommand {
        ClientCommand::MemorizeSpell {
            preparation: None,
            session_id: 1,
            gem: 0,
            spell_id: 42,
            created: Instant::now(),
        }
    }

    #[test]
    fn holds_refuse_only_commands_that_need_them() {
        let idle = Held::casting(&CastGuard::default());
        assert_eq!(idle.conflict(&cast()), None);
        assert_eq!(idle.conflict(&memorize()), None);

        let mut guard = CastGuard::default();
        guard.submitted(42, None, Instant::now());
        let casting = Held::casting(&guard);
        assert!(casting.conflict(&cast()).is_some());
        assert!(casting.conflict(&memorize()).is_some());
        assert_eq!(
            casting.conflict(&ClientCommand::SelectTarget {
                request_id: 1,
                session_id: 1,
                spawn_id: Some(7),
                expected_pet: None,
            }),
            None
        );

        // The first hold a command needs gives the reason.
        let held = Held::new(vec![
            (Resource::Spellbook, "Wait for the current spellbook change"),
            (Resource::Casting, "Wait for the current cast"),
        ]);
        assert_eq!(held.conflict(&cast()), Some("Wait for the current cast"));
        assert_eq!(
            held.conflict(&memorize()),
            Some("Wait for the current spellbook change")
        );
    }

    fn moving(from: i32, to: i32) -> ClientCommand {
        ClientCommand::MoveInventory(eq_network_game::inventory::InventoryMove {
            sequence: None,
            session_id: 1,
            revision: 1,
            from: InventorySlot(from),
            to: InventorySlot(to),
            quantity: eq_network_game::inventory::MoveQuantity::Whole,
            created: Instant::now(),
        })
    }

    #[test]
    fn items_move_during_a_cast_only_from_the_cursor() {
        let mut guard = CastGuard::default();
        guard.submitted(42, None, Instant::now());
        let casting = Held::casting(&guard);
        // Worn, carried, in a bag, in a bag on the cursor, banked, and in a
        // world container.
        for slot in [0, 13, 23, 251, 331, 2000, 2031, 4000] {
            assert!(casting.conflict(&moving(slot, 30)).is_some(), "{slot}");
        }
        // The cursor alone, not the numbers next to it.
        for slot in [31, 39] {
            assert!(casting.conflict(&moving(slot, 30)).is_some(), "{slot}");
        }
        for to in [22, 3000, 4000] {
            assert_eq!(casting.conflict(&moving(30, to)), None, "{to}");
        }
    }
}
