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
use eq_network_game::abilities::AbilityAnswer;
use eq_network_game::abilities::SkillCommand;
use eq_network_game::alternate_advancement::AdvancementAnswer;
use eq_network_game::bandolier::BandolierAnswer;
use eq_network_game::bandolier::BandolierCommand;
use eq_network_game::bazaar::BazaarAnswer;
use eq_network_game::books::ReadAnswer;
use eq_network_game::buffs::BuffCommand;
use eq_network_game::chat::ChatAnswer;
use eq_network_game::chat::ChatCommand;
use eq_network_game::combat::CombatCommand;
use eq_network_game::confirmations::AnswerCommand;
use eq_network_game::confirmations::ConsentCommand;
use eq_network_game::confirmations::DuelCommand;
use eq_network_game::confirmations::OfferAnswer;
use eq_network_game::corpses::CorpseAnswer;
use eq_network_game::doors::DoorAnswer;
use eq_network_game::doors::DoorCommand;
use eq_network_game::exchange::TradeAnswer;
use eq_network_game::exchange::TradeCommand;
use eq_network_game::food::FoodAnswer;
use eq_network_game::food::FoodCommand;
use eq_network_game::group::GroupAnswer;
use eq_network_game::guild::GuildAnswer;
use eq_network_game::hazards::HazardCommand;
use eq_network_game::inspection::InspectCommand;
use eq_network_game::inspection::InspectionAnswer;
use eq_network_game::inventory::InventoryAnswer;
use eq_network_game::inventory::InventoryCommand;
use eq_network_game::items::ItemCommand;
use eq_network_game::listing::ListingAnswer;
use eq_network_game::loot::LootCommand;
use eq_network_game::merchant::MerchantAnswer;
use eq_network_game::merchant::MerchantCommand;
use eq_network_game::money::CoinAnswer;
use eq_network_game::money::CoinCommand;
use eq_network_game::movement::MotionAnswer;
use eq_network_game::movement::MotionCommand;
use eq_network_game::objects::ObjectAnswer;
use eq_network_game::pets::PetAnswer;
use eq_network_game::poisons::PoisonCommand;
use eq_network_game::poisons::PoisoningAnswer;
use eq_network_game::purchases::PurchaseAnswer;
use eq_network_game::purchases::PurchaseCommand;
use eq_network_game::reports::ReportAnswer;
use eq_network_game::reports::ReportCommand;
use eq_network_game::settings::SettingCommand;
use eq_network_game::socials::SocialAnswer;
use eq_network_game::spells::CastCommand;
use eq_network_game::spells::SpellbookCommand;
use eq_network_game::targets::TargetAnswer;
use eq_network_game::targets::TargetCommand;
use eq_network_game::tasks::TaskAnswer;
use eq_network_game::tradeskills::CombineAnswer;
use eq_network_game::tradeskills::ContainerCommand;
use eq_network_game::training::TrainingAnswer;
use eq_network_game::zoning::ZoningAnswer;
use eq_network_game::zoning::ZoningCommand;
use eq_network_game::{
    abilities::Ability,
    inventory::InventorySlot,
    raid::RaidRefusal,
    spells::BookActionStatus,
    stamp::Admitted,
    world::{CampStatus, WorldEvent},
};
use eq_network_game::{stamp::Stamp, stamp::Stamped};
use std::time::{Duration, Instant};

/// How long a command stays fresh after the host made it.
fn freshness(command: &ClientCommand) -> Duration {
    match command {
        // A zone line is crossed where the player stands now, and a movement
        // calibration belongs to the movement that follows it.
        ClientCommand::Zoning(Stamped {
            command: ZoningCommand::CrossLine { .. } | ZoningCommand::CheckUnderworld,
            ..
        })
        | ClientCommand::Motion(Stamped {
            command: MotionCommand::Configure { .. },
            ..
        })
        | ClientCommand::Hazard(Stamped {
            command: HazardCommand::Liquid { .. },
            ..
        }) => Duration::from_millis(250),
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
        ClientCommand::Step(_)
            | ClientCommand::Zoning(Stamped {
                command: ZoningCommand::FinishLocalPad { .. },
                ..
            })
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
    /// Optional local restrictions while an ordinary cast is held. Enabling
    /// the explicit departure releases only these, never another resource.
    CastingCourtesy,
    /// Memorization that would sit the player during an ordinary cast.
    MemorizeCourtesy,
    /// Scribing that would sit the player during an ordinary cast.
    ScribeCourtesy,
    /// A Bard's own song in flight, under the Titanium program's rules
    /// (read R49-21d): it holds only what a command waiting on `Casting` or `CastingCourtesy`
    /// still waits for during a song (`goes_during_song`).
    Song,
    /// A cast request the server hasn't acknowledged yet: the Titanium
    /// program's pending action ([0x9248d0], read R49-34 d). Only a gem's
    /// forget waits on it without waiting on `Casting` too.
    PendingCast,
    /// A Begging or Pick Pockets request awaiting its server reply.
    PendingAsk,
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
        Self(
            cast_guard
                .hold()
                .into_iter()
                .flat_map(|hold| [hold, (Resource::CastingCourtesy, hold.1)])
                .collect(),
        )
    }

    /// The reason a command must wait, if it needs anything held.
    pub(super) fn conflict(&self, command: &ClientCommand) -> Option<&'static str> {
        let needs = needs(command);
        self.0
            .iter()
            .find(|(resource, _)| match resource {
                Resource::CursorAndStation => touches_cursor_or_station(command),
                Resource::Song => {
                    (needs.contains(&Resource::Casting)
                        || needs.contains(&Resource::CastingCourtesy))
                        && !goes_during_song(command)
                }
                _ => needs.contains(resource),
            })
            .map(|(_, reason)| *reason)
    }
}

/// What goes out at once while a Bard's song is kept, though it waits for
/// any other cast. Most of the Titanium program's gates test for a spell held
/// that isn't a song (read R49-21d). The rest still wait during a song: an
/// item's click effect because the program refuses it too (0x51a2f5, with
/// string 12082 for a Bard), the others because its side of them is unread.
fn goes_during_song(command: &ClientCommand) -> bool {
    match command {
        // The strike gate 0x47c9c6 lets class 8 through.
        ClientCommand::Skill(Stamped { command: SkillCommand::Use { ability, .. }, .. }) => ability.strikes(),
        // Left-click moves (0x519356); a cursor move needs no cast anyway.
        // [I] A belt item starts its cast alongside the song, which 0x411f3d's
        // item path allows a Bard; the belt's own gate is unread.
        ClientCommand::Inventory(Stamped { command: InventoryCommand::UseBelt(_) | InventoryCommand::Move(_), .. })
        // [I] A ranged attack is taken as a strike; its gate is unread.
        | ClientCommand::Combat(Stamped { command: CombatCommand::Ranged(_), .. })
        // A gem click while singing stops the song and casts nothing
        // (0x4ecb56): the casting feature does that, so it must reach it.
        | ClientCommand::Casting(Stamped { command: CastCommand::Spell { .. }, .. })
        // [I] The answer leaves the song alone; the request's own gate is
        // unread (R49-48 a, 6.542). A forget waits on no cast at all, only
        // on a pending request (R49-34 d).
        | ClientCommand::Spellbook(Stamped { command: SpellbookCommand::Memorize { .. }, .. })
        => true,
        _ => false,
    }
}

fn touches_cursor_or_station(command: &ClientCommand) -> bool {
    let touches = |slot: InventorySlot| {
        slot == InventorySlot::CURSOR || slot.is_in_cursor_bag() || slot.is_world()
    };
    match command {
        ClientCommand::Inventory(Stamped {
            command: InventoryCommand::Move(request),
            ..
        }) => touches(request.from) || touches(request.to),
        ClientCommand::Merchant(Stamped {
            command: MerchantCommand::Sell { slot, .. },
            ..
        }) => touches(InventorySlot(*slot)),
        ClientCommand::Food(Stamped {
            command: FoodCommand::Consume { slot, .. } | FoodCommand::ConsumeObserved { slot, .. },
            ..
        })
        | ClientCommand::Poison(Stamped {
            command: PoisonCommand::Apply { slot, .. },
            ..
        }) => touches(*slot),
        ClientCommand::Inventory(Stamped {
            command: InventoryCommand::Destroy(_) | InventoryCommand::Drop(_),
            ..
        })
        | ClientCommand::Item(Stamped {
            command: ItemCommand::PickUp { .. },
            ..
        })
        | ClientCommand::Bandolier(Stamped {
            command: BandolierCommand::Swap { .. },
            ..
        })
        | ClientCommand::Spellbook(Stamped {
            command: SpellbookCommand::Scribe { .. },
            ..
        })
        | ClientCommand::Looting(Stamped {
            command: LootCommand::Take { .. },
            ..
        })
        | ClientCommand::Merchant(Stamped {
            command: MerchantCommand::Buy { .. } | MerchantCommand::Observed(_),
            ..
        })
        | ClientCommand::Trade(Stamped {
            command:
                TradeCommand::Accept
                | TradeCommand::Review { .. }
                | TradeCommand::AcceptReviewed { .. }
                | TradeCommand::OfferObserved(_),
            ..
        })
        | ClientCommand::Container(Stamped {
            command: ContainerCommand::Combine { .. },
            ..
        }) => true,
        _ => false,
    }
}

/// What a command needs exclusively. Every command is named, so a new one is
/// a decision here.
#[allow(clippy::too_many_lines)] // Keep the exhaustive resource table together.
pub(super) fn needs(command: &ClientCommand) -> &'static [Resource] {
    use Resource::{
        Casting, CastingCourtesy, CursorAndStation, GroundPickup, Inventory, MemorizeCourtesy,
        PendingAsk, PendingCast, ScribeCourtesy, Shopping, Spellbook,
    };
    match command {
        ClientCommand::Merchant(Stamped { command: MerchantCommand::Shop { open: true, .. }, .. }) => &[Shopping],
        ClientCommand::Casting(Stamped { command: CastCommand::Spell { .. }, .. }) => &[Casting, PendingAsk],
        ClientCommand::Casting(Stamped { command: CastCommand::Discipline { .. }, .. }) => &[Casting],
        // `EQEmu` ignores a strike during a cast. A Bard's song holds
        // `Song` instead, which a strike passes (R49-21d).
        ClientCommand::Skill(Stamped { command: SkillCommand::Use { ability, .. }, .. }) => match ability {
            // Input-specific cast restrictions run in the host before this
            // common request; a direct skill button has no cast veto.
            Ability::BindWound => &[Inventory],
            ability if ability.strikes() => &[Casting],
            _ => &[],
        },
        ClientCommand::Inventory(Stamped { command: InventoryCommand::Use(_) | InventoryCommand::UseBelt(_), .. }) => &[Casting, Inventory, PendingAsk],
        ClientCommand::Combat(Stamped { command: CombatCommand::Ranged(_), .. }) => &[Casting, Inventory],
        // The program tests for no cast before a swap, only that no request
        // is pending ([0x9248d0], in 0x4bf5ba), and `EQEmu` for neither. The
        // session works out every item it moves, so those must be known.
        ClientCommand::Bandolier(Stamped { command: BandolierCommand::Swap { .. }, .. }) => &[PendingCast, PendingAsk, Inventory, CursorAndStation, Shopping],
        ClientCommand::Spellbook(Stamped { command: SpellbookCommand::Scribe { .. }, .. }) => &[CastingCourtesy, ScribeCourtesy, Spellbook, Inventory, PendingAsk],
        // A right click forgets a filled gem at once, even mid-cast, while
        // no request is pending (0x4eccc6, read R49-34 d: Titanium's; the
        // Mac-era and RoF2 programs are taken to match, inferred).
        ClientCommand::Spellbook(Stamped { command: SpellbookCommand::Forget { .. }, .. }) => &[PendingCast, Spellbook, PendingAsk],
        ClientCommand::Spellbook(Stamped { command: SpellbookCommand::Memorize { .. }, .. }) => &[CastingCourtesy, MemorizeCourtesy, Spellbook, PendingAsk],
        ClientCommand::Spellbook(Stamped { command: SpellbookCommand::Delete { .. } | SpellbookCommand::Swap { .. }, .. }) => &[Spellbook],
        // `EQEmu` and TAKP disconnect a player who moves an item from anywhere
        // but the cursor during a cast that is not a bard song
        // (`Client::Handle_OP_MoveItem`, "Inventory desync"). A Bard's song
        // holds `Song` instead, which a move passes (R49-21d). That the
        // official client refuses such a move during another cast, rather
        // than interrupting it, is inferred.
        ClientCommand::Inventory(Stamped { command: InventoryCommand::Move(request), .. }) if request.from != InventorySlot::CURSOR => {
            &[Casting, Inventory, PendingAsk]
        }
        // A pickup needs the cursor and its own duplicate-request gate.
        ClientCommand::Item(Stamped { command: ItemCommand::PickUp { .. }, .. }) => &[Inventory, GroundPickup],
        ClientCommand::Inventory(Stamped { command: InventoryCommand::Drop(_), .. }) => &[CastingCourtesy, Inventory, GroundPickup],
        ClientCommand::Inventory(Stamped { command: InventoryCommand::Move(_), .. })
        | ClientCommand::Merchant(Stamped { command: MerchantCommand::Buy { .. } | MerchantCommand::Sell { .. } | MerchantCommand::Observed(_), .. })
        | ClientCommand::Food(Stamped { command: FoodCommand::Consume { .. } | FoodCommand::ConsumeObserved { .. }, .. })
        // A poison put on is taken from the inventory by the server's record.
        | ClientCommand::Poison(Stamped { command: PoisonCommand::Apply { .. }, .. })
        => &[Inventory, PendingAsk],
        ClientCommand::Inventory(Stamped { command: InventoryCommand::Destroy(_), .. })
        | ClientCommand::Trade(Stamped { command: TradeCommand::Accept | TradeCommand::Review{..} | TradeCommand::AcceptReviewed{..} | TradeCommand::OfferObserved(_), .. })
        // A bandolier save keeps what is worn, cast or no cast (0x4bec4e).
        | ClientCommand::Bandolier(Stamped { command: BandolierCommand::Save { .. }, .. })
        // A combine takes the container's contents and puts what was made
        // on the cursor.
        | ClientCommand::Container(Stamped { command: ContainerCommand::Combine { .. }, .. }) => &[Inventory],
        // The SDK cannot distinguish left, right and automatic loot inputs.
        // Input-origin courtesy checks belong to the host, like Raid targets.
        ClientCommand::Looting(Stamped { command: LootCommand::Open { .. } | LootCommand::Take { .. }, .. })
        | ClientCommand::Coins(Stamped { command: CoinCommand::Split { .. }, .. })
        // A knight's special meets a cast in flight in its own order, after
        // its button's timer (`Casting::knight`).
        | ClientCommand::Casting(Stamped { command: CastCommand::KnightAbility { .. }, .. }) => &[PendingAsk],
        ClientCommand::SelectServer { .. }
        | ClientCommand::SelectCharacter { .. }
        | ClientCommand::GenerateName { .. }
        | ClientCommand::DeleteCharacter(_)
        | ClientCommand::CreateCharacter { .. }
        | ClientCommand::Door(_)
        | ClientCommand::Zoning(_)
        | ClientCommand::Posture(_)
        | ClientCommand::Vitals(_)
        | ClientCommand::SendChat(_)
        | ClientCommand::Chat(_)
        // The chat server's link is its own connection.
        | ClientCommand::Target(_)
        | ClientCommand::Item(_)
        | ClientCommand::Combat(_)
        | ClientCommand::Leave(_)
        // A death holds nothing: whatever was under way ends with it.
        | ClientCommand::Looting(_)
        | ClientCommand::Merchant(Stamped { command: MerchantCommand::Shop { .. }, .. })
        // Asking holds nothing, and closing a window must always be possible;
        // coins are not items.
        | ClientCommand::Trade(Stamped { command: TradeCommand::Offer { .. } | TradeCommand::Cancel | TradeCommand::SetPolicy { .. }, .. })
        | ClientCommand::Coins(_)
        // Damage done holds nothing back.
        | ClientCommand::Hazard(_)
        // Nor does cancelling a buff, or dropping invisibility, which goes
        // before the cast.
        | ClientCommand::Buff(_)
        // Stopping a cast must work during one, and asking about a
        // discipline's reuse holds nothing: the server answers it.
        | ClientCommand::Casting(Stamped { command: CastCommand::SetOptions { .. } | CastCommand::StopSong | CastCommand::Stop | CastCommand::AskDisciplineReuse, .. })
        // A yell holds nothing.
        | ClientCommand::Social(_)
        // Nor does a shield: the server keeps its recast.
        // Nor does a weapon stance, one state bit.
        // Nor do the journal's requests: the journal paces its own.
        | ClientCommand::Task(_)
        // A challenge holds nothing; the duel feature paces it.
        | ClientCommand::Duel(_)
        // A report to the staff holds nothing back either.
        | ClientCommand::Report(_)
        | ClientCommand::Who(_)
        | ClientCommand::Pet(_)
        | ClientCommand::Skill(_)
        | ClientCommand::Answer(_)
        | ClientCommand::Consent(_)
        | ClientCommand::Inspect(_)
        | ClientCommand::Group(_)
        | ClientCommand::Listing(_)
        | ClientCommand::ItemList(_)
        | ClientCommand::Setting(_)
        | ClientCommand::Name(_)
        // The server judges an activation's cast in flight itself; the
        // program's own check is read R49-39b.
        | ClientCommand::Advancement(_)
        | ClientCommand::Bazaar(_)
        | ClientCommand::Bandolier(Stamped { command: BandolierCommand::Clear { .. } | BandolierCommand::SetPotion { .. } | BandolierCommand::ClearPotion { .. }, .. })
        | ClientCommand::Guild(_)
        | ClientCommand::Raid(_)
        // Opening a container holds nothing, and closing one must always be
        // possible.
        | ClientCommand::Container(Stamped { command: ContainerCommand::Open { .. } | ContainerCommand::Close { .. }, .. })
        | ClientCommand::Purchase(_)
        | ClientCommand::Corpse(_)
        | ClientCommand::Motion(_)
        | ClientCommand::Food(Stamped { command: FoodCommand::AutoEat { .. }, .. })
        | ClientCommand::Poison(Stamped { command: PoisonCommand::Wait { .. }, .. })
        | ClientCommand::ChooseServerFilters { .. }
        | ClientCommand::Spellbook(Stamped { command: SpellbookCommand::SetOptions { .. } | SpellbookCommand::Meditate { .. } | SpellbookCommand::Poll | SpellbookCommand::Close, .. })
        | ClientCommand::Boat(_)
        | ClientCommand::Step(_) => &[],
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
        if let WorldEvent::RaidRefused(Admitted {
            event: RaidRefusal { arguments, .. },
            ..
        })
        | WorldEvent::TrainingAnswer(Admitted {
            event: TrainingAnswer::Refused { arguments, .. },
            ..
        }) = &mut event
        {
            arguments.extend_from_slice(names);
        }
        if let WorldEvent::FoodAnswer(Admitted {
            event: FoodAnswer::Refused { string_id, .. },
            ..
        })
        | WorldEvent::PoisoningAnswer(Admitted {
            event: PoisoningAnswer::Refused { string_id, .. },
            ..
        })
        | WorldEvent::BandolierAnswer(Admitted {
            event: BandolierAnswer::Refused { string_id, .. },
            ..
        })
        | WorldEvent::CorpseAnswer(Admitted {
            event: CorpseAnswer::Refused { string_id, .. },
            ..
        })
        | WorldEvent::PetAnswer(Admitted {
            event: PetAnswer::Refused { string_id, .. },
            ..
        })
        | WorldEvent::CombineAnswer(Admitted {
            event: CombineAnswer::Refused { string_id, .. },
            ..
        })
        | WorldEvent::GroupAnswer(Admitted {
            event: GroupAnswer::Refused { string_id, .. },
            ..
        })
        | WorldEvent::GuildAnswer(Admitted {
            event: GuildAnswer::Refused { string_id, .. },
            ..
        })
        | WorldEvent::CoinAnswer(Admitted {
            event: CoinAnswer::Refused { string_id, .. },
            ..
        })
        | WorldEvent::ListingAnswer(Admitted {
            event: ListingAnswer::Refused { string_id, .. },
            ..
        })
        | WorldEvent::SocialAnswer(Admitted {
            event: SocialAnswer::Refused { string_id, .. },
            ..
        })
        | WorldEvent::RaidRefused(Admitted {
            event: RaidRefusal { string_id, .. },
            ..
        })
        | WorldEvent::AbilityAnswer(Admitted {
            event: AbilityAnswer::Refused { string_id, .. },
            ..
        })
        | WorldEvent::TrainingAnswer(Admitted {
            event: TrainingAnswer::Refused { string_id, .. },
            ..
        }) = &mut event
        {
            *string_id = official;
        }
        log.send(ClientEvent::World(event))?;
    }
    casting::producer::refused(command, reason, log)?;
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
        ClientCommand::ItemList(Stamped { stamp, command }) => WorldEvent::ItemList(Admitted{
           session_id:stamp.session_id,
           event:eq_network_game::item_list::ItemListEvent::Refused { prompt_id: command.prompt_id(), reason:reason.into() },
        }),
        ClientCommand::Spellbook(Stamped { stamp, command: SpellbookCommand::Meditate { request_id, enabled } }) => WorldEvent::SpellbookAnswer(Admitted {
            session_id: stamp.session_id,
            event: eq_network_game::spells::SpellbookAnswer::MeditationRefused { request_id: *request_id, enabled: *enabled, reason: reason.into() },
        }),
        ClientCommand::Spellbook(Stamped { stamp, command: SpellbookCommand::SetOptions { request_id, .. } }) => WorldEvent::SpellbookAnswer(Admitted {
            session_id: stamp.session_id,
            event: eq_network_game::spells::SpellbookAnswer::OptionsRefused { request_id: *request_id, reason: reason.into() },
        }),
        ClientCommand::Casting(Stamped { stamp, command: CastCommand::SetOptions { request_id, .. } }) => WorldEvent::CastAnswer(Admitted {
            session_id: stamp.session_id,
            event: eq_network_game::spells::CastAnswer::OptionsRefused { request_id: *request_id, reason: reason.into() },
        }),
        ClientCommand::Zoning(Stamped { stamp: Stamp { session_id, .. }, command: ZoningCommand::FinishLocalPad { revision, .. } }) => WorldEvent::ZoningAnswer(Admitted { session_id: *session_id, event: ZoningAnswer::LocalPadRefused { revision: *revision, reason: reason.into() } }),
        ClientCommand::Step(stamped) => crate::client::motion_refused(stamped.stamp, reason),
        ClientCommand::DeleteCharacter(request) => WorldEvent::CharacterDeletion(eq_network_game::deletion::Update {
            request: request.clone(),
            progress: eq_network_game::deletion::Progress::NotSent(eq_network_game::deletion::Refusal::NotAtSelection),
        }),
        ClientCommand::Buff(Stamped { stamp, command: BuffCommand::Cancel(request) }) => WorldEvent::BuffCancellation(request.update(stamp.session_id, eq_network_game::buffs::cancel::Progress::Refused(reason.into()))),
        ClientCommand::ChooseServerFilters { .. } => WorldEvent::ServerFiltersRefused {
            session_id: None,
            reason: reason.into(),
        },
        ClientCommand::Setting(Stamped { stamp: Stamp { session_id, .. }, command: SettingCommand::ServerFilters { .. } }) => WorldEvent::ServerFiltersRefused {
            session_id: Some(*session_id),
            reason: reason.into(),
        },
        ClientCommand::Casting(Stamped { command: CastCommand::Spell { .. } | CastCommand::KnightAbility { .. } | CastCommand::Discipline { .. }, .. }) => {
            return casting::rejected(command, reason);
        }
        ClientCommand::Combat(Stamped { command: CombatCommand::Consider { .. } | CombatCommand::AutoAttack { .. } | CombatCommand::Ranged(_), .. }) => {
            return super::combat::rejected(command, reason);
        }
        ClientCommand::Looting(_) => return super::looting::rejected(command, reason),
        ClientCommand::Inventory(Stamped { stamp: Stamp { session_id, .. }, command: InventoryCommand::Use(request) }) => WorldEvent::InventoryAnswer(Admitted { session_id: *session_id, event: InventoryAnswer::ItemUse { request_id: request.request_id, error, string_id: None } }),
        ClientCommand::Inventory(Stamped { stamp: Stamp { session_id, .. }, command: InventoryCommand::UseBelt(request) }) => WorldEvent::InventoryAnswer(Admitted { session_id: *session_id, event: InventoryAnswer::ItemUse { request_id: request.request_id, error, string_id: None } }),
        ClientCommand::Inventory(Stamped { stamp: Stamp { session_id, .. }, command: InventoryCommand::Destroy(request) }) => WorldEvent::InventoryAnswer(Admitted { session_id: *session_id, event: InventoryAnswer::Action { revision: request.revision, sequence: None, update: None, error } }),
        ClientCommand::Inventory(Stamped { stamp: Stamp { session_id, .. }, command: InventoryCommand::Drop(request) }) => WorldEvent::InventoryAnswer(Admitted { session_id: *session_id, event: InventoryAnswer::Action { revision: request.revision, sequence: None, update: None, error } }),
        ClientCommand::Inventory(Stamped { stamp: Stamp { session_id, .. }, command: InventoryCommand::Move(request) }) => WorldEvent::InventoryAnswer(Admitted { session_id: *session_id, event: InventoryAnswer::Action { revision: request.revision, sequence: request.sequence, update: None, error } }),
        ClientCommand::Merchant(Stamped { stamp: Stamp { session_id, .. }, command: MerchantCommand::Buy { .. } | MerchantCommand::Sell { .. } | MerchantCommand::Observed(_) })
        | ClientCommand::Trade(Stamped { stamp: Stamp { session_id, .. }, command: TradeCommand::Offer { .. } | TradeCommand::Accept | TradeCommand::Review{..} | TradeCommand::AcceptReviewed{..} | TradeCommand::OfferObserved(_) })
        | ClientCommand::Coins(Stamped { stamp: Stamp { session_id, .. }, .. })
        | ClientCommand::Food(Stamped { stamp: Stamp { session_id, .. }, command: FoodCommand::Consume { .. } | FoodCommand::ConsumeObserved { .. } })
        | ClientCommand::Poison(Stamped { stamp: Stamp { session_id, .. }, command: PoisonCommand::Apply { .. } })
        | ClientCommand::Chat(Stamped { stamp: Stamp { session_id, .. }, command: ChatCommand::Channel { .. } })
        | ClientCommand::Skill(Stamped { stamp: Stamp { session_id, .. }, command: SkillCommand::Use { .. } | SkillCommand::Train { .. } })
        | ClientCommand::Pet(Stamped { stamp: Stamp { session_id, .. }, .. })
        | ClientCommand::Answer(Stamped { stamp: Stamp { session_id, .. }, .. })
        | ClientCommand::Consent(Stamped { stamp: Stamp { session_id, .. }, .. })
        | ClientCommand::Duel(Stamped { stamp: Stamp { session_id, .. }, .. })
        | ClientCommand::Inspect(Stamped { stamp: Stamp { session_id, .. }, .. })
        | ClientCommand::Group(Stamped { stamp: Stamp { session_id, .. }, .. })
        | ClientCommand::Listing(Stamped { stamp: Stamp { session_id, .. }, .. })
        | ClientCommand::Setting(Stamped { stamp: Stamp { session_id, .. }, command: SettingCommand::LookForGroup { .. } | SettingCommand::ShowHelm { .. } | SettingCommand::TellArmor { .. } })
        | ClientCommand::Social(Stamped { stamp: Stamp { session_id, .. }, .. })
        | ClientCommand::Name(Stamped { stamp: Stamp { session_id, .. }, .. })
        | ClientCommand::Advancement(Stamped { stamp: Stamp { session_id, .. }, .. })
        | ClientCommand::Bazaar(Stamped { stamp: Stamp { session_id, .. }, .. })
        | ClientCommand::Bandolier(Stamped { stamp: Stamp { session_id, .. }, .. })
        | ClientCommand::Combat(Stamped { stamp: Stamp { session_id, .. }, command: CombatCommand::Shield { .. } })
        | ClientCommand::Casting(Stamped { stamp: Stamp { session_id, .. }, command: CastCommand::AskDisciplineReuse })
        | ClientCommand::Task(Stamped { stamp: Stamp { session_id, .. }, .. })
        | ClientCommand::Report(Stamped { stamp: Stamp { session_id, .. }, .. })
        | ClientCommand::Guild(Stamped { stamp: Stamp { session_id, .. }, .. })
        | ClientCommand::Item(Stamped { stamp: Stamp { session_id, .. }, command: ItemCommand::Read { .. } })
        | ClientCommand::Container(Stamped { stamp: Stamp { session_id, .. }, command: ContainerCommand::Combine { .. } })
        | ClientCommand::Purchase(Stamped { stamp: Stamp { session_id, .. }, .. })
        | ClientCommand::Corpse(Stamped { stamp: Stamp { session_id, .. }, .. })
        | ClientCommand::Zoning(Stamped { stamp: Stamp { session_id, .. }, command: ZoningCommand::CrossLine { .. } })
        => {
            return reasoned(command, *session_id, reason.into());
        }
        ClientCommand::Zoning(Stamped { stamp, command: ZoningCommand::CheckUnderworld }) =>
            WorldEvent::ZoningAnswer(Admitted { session_id: stamp.session_id, event: ZoningAnswer::UnderworldRefused }),
        ClientCommand::Raid(stamped) => {
            return reasoned(command, stamped.stamp.session_id, reason.into());
        }
        ClientCommand::Item(Stamped { stamp: Stamp { session_id, .. }, command: ItemCommand::PickUp { drop_id, .. } })
        | ClientCommand::Container(Stamped { stamp: Stamp { session_id, .. }, command: ContainerCommand::Open { drop_id, .. } }) => WorldEvent::ObjectAnswer(Admitted { session_id: *session_id, event: ObjectAnswer::Action { drop_id: *drop_id, error } }),
        ClientCommand::Door(Stamped { stamp: Stamp { session_id, .. }, command: DoorCommand::Click { door_id, .. } }) => WorldEvent::DoorAnswer(Admitted { session_id: *session_id, event: DoorAnswer::Action { door_id: *door_id, error, string_id: None } }),
        ClientCommand::Motion(Stamped { stamp: Stamp { session_id, .. }, command: MotionCommand::Options { request_id, .. } }) => WorldEvent::MotionAnswer(Admitted { session_id: *session_id, event: MotionAnswer::OptionsRefused { request_id: *request_id, reason: reason.into() } }),
        ClientCommand::Leave(_) => WorldEvent::Camp(CampStatus::Rejected(reason.into())),
        ClientCommand::Target(Stamped { stamp: Stamp { session_id, .. }, command: TargetCommand::Select { request_id, spawn_id, .. } }) => WorldEvent::TargetAnswer(Admitted { session_id: *session_id, event: TargetAnswer::Rejected { request_id: *request_id, spawn_id: *spawn_id, state: None, reason: reason.into() } }),
        ClientCommand::Spellbook(Stamped { command: SpellbookCommand::Scribe { .. } | SpellbookCommand::Memorize { .. } | SpellbookCommand::Forget { .. } | SpellbookCommand::Delete { .. } | SpellbookCommand::Swap { .. }, .. }) => {
            WorldEvent::BookAction(BookActionStatus::Rejected(reason.into()))
        }
        ClientCommand::SelectServer { .. }
        | ClientCommand::SelectCharacter { .. }
        | ClientCommand::GenerateName { .. }
        | ClientCommand::CreateCharacter { .. }
        | ClientCommand::Boat(_)
        | ClientCommand::Zoning(Stamped { command: ZoningCommand::Arrival { .. }, .. })
        | ClientCommand::Posture(_)
        // The host reports the player's life and death on its own; nobody
        // waits on either.
        | ClientCommand::Vitals(_)
        | ClientCommand::SendChat(_)
        | ClientCommand::Chat(Stamped { command: ChatCommand::InAdmission { .. }, .. })
        | ClientCommand::Target(Stamped { command: TargetCommand::DepopLocalNpc { .. }, .. })
        | ClientCommand::Item(Stamped { command: ItemCommand::InspectLink { .. }, .. })
        | ClientCommand::Merchant(Stamped { command: MerchantCommand::Shop { .. }, .. })
        | ClientCommand::Trade(Stamped { command: TradeCommand::Cancel | TradeCommand::SetPolicy { .. }, .. })
        | ClientCommand::Hazard(_)
        | ClientCommand::Buff(Stamped { command: BuffCommand::DropInvisibility { .. }, .. })
        | ClientCommand::Casting(Stamped { command: CastCommand::StopSong | CastCommand::Stop, .. })
        | ClientCommand::Who(_)
        | ClientCommand::Skill(Stamped { command: SkillCommand::Track { .. }, .. })
        | ClientCommand::Motion(Stamped { command: MotionCommand::Configure { .. } | MotionCommand::SpeedInputs { .. } | MotionCommand::AtRest { .. } | MotionCommand::ClimbReach { .. } | MotionCommand::PacketSnapshot { .. }, .. })
        | ClientCommand::Door(Stamped { command: DoorCommand::Radii { .. }, .. })
        | ClientCommand::Food(Stamped { command: FoodCommand::AutoEat { .. }, .. })
        | ClientCommand::Poison(Stamped { command: PoisonCommand::Wait { .. }, .. })
        | ClientCommand::Setting(Stamped{command:SettingCommand::ListPolls{..},..})
        | ClientCommand::Spellbook(Stamped { command: SpellbookCommand::Poll | SpellbookCommand::Close, .. })
        | ClientCommand::Container(Stamped { command: ContainerCommand::Close { .. }, .. }) => return None,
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
        ClientCommand::Merchant(Stamped {
            command: MerchantCommand::Sell { merchant_id, .. },
            ..
        }) if reason == eq_network_game::abilities::PENDING_ASK_REASON => {
            WorldEvent::MerchantAnswer(Admitted {
                session_id,
                event: MerchantAnswer::SaleHeldForSkillReply {
                    merchant_id: *merchant_id,
                },
            })
        }
        ClientCommand::Merchant(Stamped {
            command:
                MerchantCommand::Buy { .. }
                | MerchantCommand::Sell { .. }
                | MerchantCommand::Observed(_),
            ..
        }) => WorldEvent::MerchantAnswer(Admitted {
            session_id,
            event: MerchantAnswer::Refused { reason },
        }),
        ClientCommand::Trade(Stamped {
            command: TradeCommand::Review { .. } | TradeCommand::AcceptReviewed { .. },
            ..
        }) => WorldEvent::TradeAnswer(Admitted {
            session_id,
            event: TradeAnswer::ReviewRefused { reason },
        }),
        ClientCommand::Trade(Stamped {
            command:
                TradeCommand::Offer { .. } | TradeCommand::Accept | TradeCommand::OfferObserved(_),
            ..
        }) => WorldEvent::TradeAnswer(Admitted {
            session_id,
            event: TradeAnswer::Refused { reason },
        }),
        ClientCommand::Coins(_) => WorldEvent::CoinAnswer(Admitted {
            session_id,
            event: CoinAnswer::Refused {
                reason,
                string_id: None,
            },
        }),
        ClientCommand::Guild(_) => WorldEvent::GuildAnswer(Admitted {
            session_id,
            event: GuildAnswer::Refused {
                reason,
                string_id: None,
            },
        }),
        ClientCommand::Food(Stamped {
            command: FoodCommand::Consume { .. } | FoodCommand::ConsumeObserved { .. },
            ..
        }) => WorldEvent::FoodAnswer(Admitted {
            session_id,
            event: FoodAnswer::Refused {
                reason,
                string_id: None,
            },
        }),
        ClientCommand::Poison(Stamped {
            command: PoisonCommand::Apply { .. },
            ..
        }) => WorldEvent::PoisoningAnswer(Admitted {
            session_id,
            event: PoisoningAnswer::Refused {
                reason,
                string_id: None,
            },
        }),
        ClientCommand::Chat(Stamped {
            command: ChatCommand::Channel { .. },
            ..
        }) => WorldEvent::ChatAnswer(Admitted {
            session_id,
            event: ChatAnswer::ChannelRefused { reason },
        }),
        ClientCommand::Skill(Stamped {
            command: SkillCommand::Use { .. },
            ..
        }) => WorldEvent::AbilityAnswer(Admitted {
            session_id,
            event: AbilityAnswer::Refused {
                reason,
                string_id: None,
                arguments: Vec::new(),
            },
        }),
        ClientCommand::Pet(_) => WorldEvent::PetAnswer(Admitted {
            session_id,
            event: PetAnswer::Refused {
                reason,
                string_id: None,
            },
        }),
        ClientCommand::Skill(Stamped {
            command: SkillCommand::Train { .. },
            ..
        }) => WorldEvent::TrainingAnswer(Admitted {
            session_id,
            event: TrainingAnswer::Refused {
                reason,
                string_id: None,
                arguments: Vec::new(),
            },
        }),
        ClientCommand::Answer(Stamped {
            command: AnswerCommand::Resurrection { offer_id, .. },
            ..
        }) => WorldEvent::OfferAnswer(Admitted {
            session_id,
            event: OfferAnswer::ResurrectionRefused {
                offer_id: *offer_id,
                reason,
            },
        }),
        ClientCommand::Consent(Stamped {
            command: ConsentCommand::Sacrifice { offer_id, .. },
            ..
        }) => WorldEvent::OfferAnswer(Admitted {
            session_id,
            event: OfferAnswer::SacrificeRefused {
                offer_id: *offer_id,
                reason,
            },
        }),
        ClientCommand::Consent(Stamped {
            command: ConsentCommand::Translocate { offer_id, .. },
            ..
        }) => WorldEvent::OfferAnswer(Admitted {
            session_id,
            event: OfferAnswer::TranslocateRefused {
                offer_id: *offer_id,
                reason,
            },
        }),
        ClientCommand::Duel(Stamped {
            command: DuelCommand::Answer { offer_id, .. },
            ..
        }) => WorldEvent::OfferAnswer(Admitted {
            session_id,
            event: OfferAnswer::DuelRefused {
                offer_id: *offer_id,
                reason,
            },
        }),
        ClientCommand::Inspect(Stamped {
            command: InspectCommand::Player { .. } | InspectCommand::Spawn { .. },
            ..
        }) => WorldEvent::InspectionAnswer(Admitted {
            session_id,
            event: InspectionAnswer::Refused { reason },
        }),
        ClientCommand::Group(_) => WorldEvent::GroupAnswer(Admitted {
            session_id,
            event: GroupAnswer::Refused {
                reason,
                string_id: None,
            },
        }),
        ClientCommand::Listing(_)
        | ClientCommand::Setting(Stamped {
            command:
                SettingCommand::LookForGroup { .. }
                | SettingCommand::ShowHelm { .. }
                | SettingCommand::TellArmor { .. },
            ..
        }) => WorldEvent::ListingAnswer(Admitted {
            session_id,
            event: ListingAnswer::Refused {
                reason,
                string_id: None,
            },
        }),
        ClientCommand::Report(Stamped {
            command: ReportCommand::Petition { .. },
            ..
        }) => WorldEvent::ReportAnswer(Admitted {
            session_id,
            event: ReportAnswer::Refused {
                report: eq_network_game::reports::ReportKind::Petition,
                reason,
            },
        }),
        ClientCommand::Report(Stamped {
            command: ReportCommand::Bug { .. },
            ..
        }) => WorldEvent::ReportAnswer(Admitted {
            session_id,
            event: ReportAnswer::Refused {
                report: eq_network_game::reports::ReportKind::Bug,
                reason,
            },
        }),
        ClientCommand::Report(Stamped {
            command: ReportCommand::Feedback { .. },
            ..
        }) => WorldEvent::ReportAnswer(Admitted {
            session_id,
            event: ReportAnswer::Refused {
                report: eq_network_game::reports::ReportKind::Feedback,
                reason,
            },
        }),
        ClientCommand::Report(Stamped {
            command: ReportCommand::ViewPetition | ReportCommand::DeletePetition,
            ..
        }) => WorldEvent::ReportAnswer(Admitted {
            session_id,
            event: ReportAnswer::Refused {
                report: eq_network_game::reports::ReportKind::PetitionQueue,
                reason,
            },
        }),
        ClientCommand::Social(_)
        | ClientCommand::Name(_)
        | ClientCommand::Combat(Stamped {
            command: CombatCommand::Shield { .. },
            ..
        })
        | ClientCommand::Casting(Stamped {
            command: CastCommand::AskDisciplineReuse,
            ..
        })
        | ClientCommand::Duel(Stamped {
            command: DuelCommand::Challenge { .. } | DuelCommand::Decline,
            ..
        }) => WorldEvent::SocialAnswer(Admitted {
            session_id,
            event: SocialAnswer::Refused {
                reason,
                string_id: None,
            },
        }),
        ClientCommand::Raid(_) => WorldEvent::RaidRefused(Admitted {
            session_id,
            event: RaidRefusal {
                reason,
                string_id: None,
                arguments: Vec::new(),
            },
        }),
        ClientCommand::Item(Stamped {
            command: ItemCommand::Read { .. },
            ..
        }) => WorldEvent::ReadAnswer(Admitted {
            session_id,
            event: ReadAnswer::Refused { reason },
        }),
        ClientCommand::Advancement(_) => WorldEvent::AdvancementAnswer(Admitted {
            session_id,
            event: AdvancementAnswer::Refused {
                reason,
                refusal: None,
            },
        }),
        ClientCommand::Bazaar(_) => WorldEvent::BazaarAnswer(Admitted {
            session_id,
            event: BazaarAnswer::Refused { reason },
        }),
        ClientCommand::Bandolier(_) => WorldEvent::BandolierAnswer(Admitted {
            session_id,
            event: BandolierAnswer::Refused {
                reason,
                string_id: None,
            },
        }),
        ClientCommand::Task(_) => WorldEvent::TaskAnswer(Admitted {
            session_id,
            event: TaskAnswer::Refused { reason },
        }),
        ClientCommand::Container(Stamped {
            command: ContainerCommand::Combine { .. },
            ..
        }) => WorldEvent::CombineAnswer(Admitted {
            session_id,
            event: CombineAnswer::Refused {
                reason,
                string_id: None,
            },
        }),
        ClientCommand::Purchase(Stamped {
            command: PurchaseCommand::Points { action, .. },
            ..
        }) => WorldEvent::PurchaseAnswer(Admitted {
            session_id,
            event: PurchaseAnswer::Points {
                update: eq_network_game::purchases::Update::Refused(*action, reason),
            },
        }),
        ClientCommand::Corpse(_) => WorldEvent::CorpseAnswer(Admitted {
            session_id,
            event: CorpseAnswer::Refused {
                reason,
                string_id: None,
            },
        }),
        ClientCommand::Zoning(Stamped {
            command: ZoningCommand::CrossLine { .. },
            ..
        }) => WorldEvent::ZoningAnswer(Admitted {
            session_id,
            event: ZoningAnswer::LineRejected { reason },
        }),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use casting::CastGuard;
    use eq_network_game::command::PostureCommand;
    use eq_network_game::zoning::LeaveCommand;

    #[test]
    fn a_sale_held_for_a_skill_reply_preserves_its_merchant() {
        let sale = ClientCommand::Merchant(Stamp::now(5).on(MerchantCommand::Sell {
            merchant_id: 42,
            own_id: 7,
            slot: 22,
            quantity: 1,
        }));
        assert!(matches!(
            refusal(&sale, eq_network_game::abilities::PENDING_ASK_REASON),
            Some(WorldEvent::MerchantAnswer(Admitted {
                session_id: 5,
                event: MerchantAnswer::SaleHeldForSkillReply { merchant_id: 42 },
            }))
        ));
        assert!(matches!(
            refusal(&sale, "another reason"),
            Some(WorldEvent::MerchantAnswer(Admitted {
                event: MerchantAnswer::Refused { .. },
                ..
            }))
        ));
    }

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
                ClientCommand::Item(Stamp::now(123_456_789).on(ItemCommand::InspectLink {
                    link_body: "SyntheticLinkBody".into(),
                })),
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
        let command = ClientCommand::Door(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(DoorCommand::Click {
                door_id: 3,
                point: None,
            }),
        );
        let outcome = testing::run(|out| refuse(&command, "Not available on this server", out.log));
        outcome.result.unwrap();
        assert_eq!(outcome.sent, []);
        assert!(matches!(outcome.events.as_slice(), [
            ClientEvent::World(WorldEvent::DoorAnswer(Admitted { session_id: 5, event: DoorAnswer::Action { door_id: 3, error: Some(reason), .. } })),
            ClientEvent::Diagnostic(message),
        ] if reason == "Not available on this server" && message == "Rejected ClickDoor command: Not available on this server"));
    }

    #[test]
    fn commands_for_an_earlier_admission_or_made_too_long_ago_are_stale() {
        let now = Instant::now();
        let ago = |millis| now.checked_sub(Duration::from_millis(millis)).unwrap();
        let camp = |session_id, created| {
            ClientCommand::Leave(
                Stamp {
                    session_id,
                    created,
                }
                .on(LeaveCommand::Camp),
            )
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
        let cross = |created| {
            ClientCommand::Zoning(
                Stamp {
                    session_id: 1,
                    created,
                }
                .on(ZoningCommand::CrossLine {
                    destination: eq_network_game::zoning::ZoneLineDestination::Reference(1),
                    position: eq_network_game::world::Position::default(),
                }),
            )
        };
        assert_eq!(stale(&cross(ago(249)), 1, now), None);
        assert!(stale(&cross(ago(250)), 1, now).is_some());
        // A command that may wait only has to name this admission.
        let close = |session_id| {
            ClientCommand::Looting(Stamp::now(session_id).on(LootCommand::End { corpse_id: 7 }))
        };
        assert_eq!(stale(&close(1), 1, now), None);
        assert!(stale(&close(2), 1, now).is_some());
    }

    #[test]
    fn refusals_answer_through_the_event_each_command_waits_for() {
        let now = Instant::now();
        let door = ClientCommand::Door(
            Stamp {
                session_id: 1,
                created: now,
            }
            .on(DoorCommand::Click {
                door_id: 4,
                point: None,
            }),
        );
        assert!(matches!(
            refusal(&door, "No"),
            Some(WorldEvent::DoorAnswer(Admitted { event: DoorAnswer::Action { door_id: 4, error: Some(error), .. }, .. })) if error == "No"
        ));
        assert!(matches!(
            refusal(&memorize(), "No"),
            Some(WorldEvent::BookAction(BookActionStatus::Rejected(_)))
        ));
        let jump = ClientCommand::Posture(
            Stamp {
                session_id: 1,
                created: now,
            }
            .on(PostureCommand::Jump {
                posture: eq_network_game::command::JumpPosture::Keep,
            }),
        );
        assert!(refusal(&jump, "No").is_none());
    }

    fn cast() -> ClientCommand {
        ClientCommand::Casting(
            Stamp {
                session_id: 1,
                created: Instant::now(),
            }
            .on(CastCommand::Spell {
                request_id: 1,
                gem: 0,
                spell_id: 42,
                target_id: 7,
            }),
        )
    }

    fn memorize() -> ClientCommand {
        ClientCommand::Spellbook(
            Stamp {
                session_id: 1,
                created: Instant::now(),
            }
            .on(SpellbookCommand::Memorize {
                preparation: None,
                gem: 0,
                spell_id: 42,
            }),
        )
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
            casting.conflict(&ClientCommand::Target(Stamp::now(1).on(
                TargetCommand::Select {
                    request_id: 1,
                    spawn_id: Some(7),
                    expected_pet: None
                }
            ))),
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
        ClientCommand::Inventory(Stamp::now(1).on(InventoryCommand::Move(
            eq_network_game::inventory::InventoryMove {
                sequence: None,
                revision: 1,
                from: InventorySlot(from),
                to: InventorySlot(to),
                quantity: eq_network_game::inventory::MoveQuantity::Whole,
            },
        )))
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
