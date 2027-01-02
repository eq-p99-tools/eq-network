//! Typed client actions and their dialect-specific packet encoding.

use crate::abilities::SkillCommand;
use crate::bandolier::BandolierCommand;
use crate::bazaar::BazaarCommand;
use crate::buffs::BuffCommand;
use crate::chat::ChatCommand;
use crate::combat::CombatCommand;
use crate::confirmations::AnswerCommand;
use crate::confirmations::ConsentCommand;
use crate::confirmations::DuelCommand;
use crate::control::VitalsCommand;
use crate::corpses::CorpseCommand;
use crate::hazards::HazardCommand;
use crate::inspection::InspectCommand;
use crate::inventory::InventoryCommand;
use crate::items::ItemCommand;
use crate::loot::LootCommand;
use crate::merchant::MerchantCommand;
use crate::money::CoinCommand;
use crate::movement::MotionCommand;
use crate::names::NameCommand;
use crate::reports::ReportCommand;
#[cfg(not(feature = "rof2"))]
use crate::rof2_off::requests as rof2;
#[cfg(feature = "rof2")]
use crate::rof2_requests as rof2;
use crate::settings::SettingCommand;
use crate::socials::SocialCommand;
use crate::spells::CastCommand;
use crate::spells::SpellbookCommand;
use crate::targets::TargetCommand;
use crate::tradeskills::ContainerCommand;
use crate::who::WhoCommand;
use crate::zoning::ZoningCommand;
use crate::{chat, chat::OutboundChat, GameDialect};
use crate::{guild::GuildCommand, stamp::Stamp, stamp::Stamped};
use anyhow::Result;

/// Player posture values used by Titanium appearance updates.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Posture {
    /// Standing and ready to move.
    Standing,
    /// Sitting for recovery or spellbook use.
    Sitting,
    /// Ducking, which also interrupts casting.
    Ducking,
}

/// The geometry-owning host's answer to the stand attempt at jump launch.
///
/// Both programs try to stand a ducking player through their clearance-tested
/// posture routine, then jump whether that stand succeeded or not (Titanium
/// 0x4aba14, Mac 0x53df6e; ducked move/jump read 2026-11-24). The session has
/// no geometry and never chooses this answer for the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum JumpPosture {
    /// Keep the current posture, including ducking after a refused stand.
    Keep,
    /// The host found room to stand: send that posture before the jump if
    /// the player is still ducking. Other postures are not changed here.
    StandIfDucked,
}

impl Posture {
    /// The appearance parameter for this persistent stance, the same in
    /// Titanium and `EQMac`.
    pub(crate) const fn appearance(self) -> u32 {
        match self {
            Self::Standing => 100,
            Self::Sitting => 110,
            Self::Ducking => 111,
        }
    }
}

/// An action requested by an application after zone admission.
///
/// Future movement, zoning, inventory, group, and character actions belong
/// here so application code never needs to carry raw opcodes or packet bytes.
///
/// Exhaustive on purpose: a new command is a decision for every table that
/// says what a command needs, which feature carries it out and how it is
/// refused, and each of those names it.
#[derive(Clone, Debug, PartialEq)]
pub enum GameCommand {
    /// Play on one world of the login server's current list.
    SelectServer {
        /// Identity supplied with the list.
        selection_id: u64,
        /// The world's place in the list, from zero.
        index: usize,
    },
    /// Enter one occupied slot from the current world-server character list.
    SelectCharacter {
        /// Identity supplied with the character list.
        selection_id: u64,
        /// Server slot to enter.
        slot: u8,
        /// The selected character's incoming player trade policy.
        player_trade: crate::exchange::PlayerTrade,
    },
    /// The server filters for the character entered next from the current
    /// character list: its first zone-in sends them, on every server type.
    /// A later return to the list forgets them again.
    ChooseServerFilters {
        /// Identity supplied with the character list.
        selection_id: u64,
        /// The character's filters.
        filters: crate::filters::ServerFilters,
    },
    /// Create a character from the current character-selection screen.
    CreateCharacter {
        /// Identity supplied with the character list.
        selection_id: u64,
        /// Requested name, race, class, deity, start zone and stats.
        character: crate::creation::NewCharacter,
    },
    /// Delete an explicitly named and confirmed identity from the current list.
    DeleteCharacter(crate::deletion::Request),
    /// Ask the world for a character name suggestion (Titanium).
    GenerateName {
        /// Identity supplied with the character list.
        selection_id: u64,
        /// Frontend identity, returned with the answer.
        request_id: u64,
        /// Player race.
        race: u32,
        /// Male (0) or female (1).
        gender: u32,
    },
    /// What the player asks of this feature, under one stamp.
    Spellbook(crate::stamp::Stamped<crate::spells::SpellbookCommand>),
    /// What the player asks of this feature, under one stamp.
    Inventory(crate::stamp::Stamped<crate::inventory::InventoryCommand>),
    /// What the player asks of this feature, under one stamp.
    Boat(crate::stamp::Stamped<crate::boats::BoatCommand>),
    /// What the player asks of this feature, under one stamp.
    Zoning(crate::stamp::Stamped<crate::zoning::ZoningCommand>),
    /// What the player asks of this feature, under one stamp.
    Door(crate::stamp::Stamped<crate::doors::DoorCommand>),
    /// What the player asks of this feature, under one stamp.
    Item(crate::stamp::Stamped<crate::items::ItemCommand>),
    /// What the player asks of this feature, under one stamp.
    Container(crate::stamp::Stamped<crate::tradeskills::ContainerCommand>),
    /// What the player asks of this feature, under one stamp.
    Casting(crate::stamp::Stamped<crate::spells::CastCommand>),
    /// What the player asks of this feature, under one stamp.
    Social(crate::stamp::Stamped<crate::socials::SocialCommand>),
    /// What the player asks of this feature, under one stamp.
    Report(crate::stamp::Stamped<crate::reports::ReportCommand>),
    /// What the player asks of this feature, under one stamp.
    Posture(crate::stamp::Stamped<PostureCommand>),
    /// What the player asks of this feature, under one stamp.
    Vitals(crate::stamp::Stamped<crate::control::VitalsCommand>),
    /// Send one chat message in the common tongue.
    SendChat(OutboundChat),
    /// What the player asks of this feature, under one stamp.
    Chat(crate::stamp::Stamped<crate::chat::ChatCommand>),
    /// What the player asks of this feature, under one stamp.
    Target(crate::stamp::Stamped<crate::targets::TargetCommand>),
    /// What the player asks of this feature, under one stamp.
    Combat(crate::stamp::Stamped<crate::combat::CombatCommand>),
    /// What the player asks of this feature, under one stamp.
    Leave(crate::stamp::Stamped<crate::zoning::LeaveCommand>),
    /// What the player asks of this feature, under one stamp.
    Looting(crate::stamp::Stamped<crate::loot::LootCommand>),
    /// What the player asks of this feature, under one stamp.
    Merchant(crate::stamp::Stamped<crate::merchant::MerchantCommand>),
    /// What the player asks of this feature, under one stamp.
    Trade(crate::stamp::Stamped<crate::exchange::TradeCommand>),
    /// What the player asks of this feature, under one stamp.
    Coins(crate::stamp::Stamped<crate::money::CoinCommand>),
    /// What the player asks of this feature, under one stamp.
    Hazard(crate::stamp::Stamped<crate::hazards::HazardCommand>),
    /// What the player asks of this feature, under one stamp.
    Food(crate::stamp::Stamped<crate::food::FoodCommand>),
    /// What the player asks of this feature, under one stamp.
    Poison(crate::stamp::Stamped<crate::poisons::PoisonCommand>),
    /// What the player asks of this feature, under one stamp.
    Motion(crate::stamp::Stamped<crate::movement::MotionCommand>),
    /// What the player asks of this feature, under one stamp.
    Setting(crate::stamp::Stamped<crate::settings::SettingCommand>),
    /// An item list request or a response from the player.
    ItemList(crate::stamp::Stamped<crate::item_list::ItemListCommand>),
    /// What the player asks of this feature, under one stamp.
    Skill(crate::stamp::Stamped<crate::abilities::SkillCommand>),
    /// What the player asks of this feature, under one stamp.
    Purchase(crate::stamp::Stamped<crate::purchases::PurchaseCommand>),
    /// What the player asks of this feature, under one stamp.
    Corpse(crate::stamp::Stamped<crate::corpses::CorpseCommand>),
    /// What the player asks of this feature, under one stamp.
    Pet(crate::stamp::Stamped<crate::pets::PetRequest>),
    /// What the player asks of this feature, under one stamp.
    Answer(crate::stamp::Stamped<crate::confirmations::AnswerCommand>),
    /// What the player asks of this feature, under one stamp.
    Consent(crate::stamp::Stamped<crate::confirmations::ConsentCommand>),
    /// What the player asks of this feature, under one stamp.
    Duel(crate::stamp::Stamped<crate::confirmations::DuelCommand>),
    /// What the player asks of this feature, under one stamp.
    Inspect(crate::stamp::Stamped<crate::inspection::InspectCommand>),
    /// What the player asks of this feature, under one stamp.
    Buff(crate::stamp::Stamped<crate::buffs::BuffCommand>),
    /// What the player asks of this feature, under one stamp.
    Group(crate::stamp::Stamped<crate::group::GroupCommand>),
    /// What the player asks of this feature, under one stamp.
    Listing(crate::stamp::Stamped<crate::listing::ListingCommand>),
    /// What the player asks of this feature, under one stamp.
    Name(crate::stamp::Stamped<crate::names::NameCommand>),
    /// What the player asks of this feature, under one stamp.
    Advancement(crate::stamp::Stamped<crate::alternate_advancement::AdvancementCommand>),
    /// What the player asks of this feature, under one stamp.
    Bazaar(crate::stamp::Stamped<crate::bazaar::BazaarCommand>),
    /// What the player asks of this feature, under one stamp.
    Bandolier(crate::stamp::Stamped<crate::bandolier::BandolierCommand>),
    /// A raid command: inviting, answering an invitation, leaving, and the
    /// raid leader's own; see [`RaidCommand`](crate::raid::RaidCommand).
    Raid(crate::stamp::Stamped<crate::raid::RaidCommand>),
    /// What the player asks of this feature, under one stamp.
    Who(crate::stamp::Stamped<crate::who::WhoCommand>),
    /// What the player asks of this feature, under one stamp.
    Guild(crate::stamp::Stamped<crate::guild::GuildCommand>),
    /// What the player asks of this feature, under one stamp.
    Task(crate::stamp::Stamped<crate::tasks::TaskCommand>),
    /// One sample of the player's own motion, under one stamp: a proposed
    /// move, a water step or a ground frame; see
    /// [`StepCommand`](crate::movement::StepCommand).
    Step(crate::stamp::Stamped<crate::movement::StepCommand>),
}

/// When a stamped command was made, if it is one that grows stale.
const fn stale(expires: bool, stamp: Stamp) -> Option<std::time::Instant> {
    if expires {
        Some(stamp.created)
    } else {
        None
    }
}

impl GameCommand {
    /// The command variant's name, without any payload, for diagnostics.
    /// Exhaustive so new commands cannot silently lose their diagnostic identity.
    #[must_use]
    #[allow(
        clippy::too_many_lines,
        reason = "every kind of command named, so that a new one is a decision here"
    )]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::SelectServer { .. } => "SelectServer",
            Self::SelectCharacter { .. } => "SelectCharacter",
            Self::ChooseServerFilters { .. } => "ChooseServerFilters",
            Self::ItemList(_) => "ItemList",
            Self::Setting(stamped) => stamped.command.name(),
            Self::DeleteCharacter(_) => "DeleteCharacter",
            Self::CreateCharacter { .. } => "CreateCharacter",
            Self::GenerateName { .. } => "GenerateName",
            Self::Spellbook(stamped) => stamped.command.name(),
            Self::Inventory(stamped) => stamped.command.name(),
            Self::Door(stamped) => stamped.command.name(),
            Self::Boat(stamped) => stamped.command.name(),
            Self::Zoning(stamped) => stamped.command.name(),
            Self::Item(stamped) => stamped.command.name(),
            Self::Container(stamped) => stamped.command.name(),
            Self::Casting(stamped) => stamped.command.name(),
            Self::Social(stamped) => stamped.command.name(),
            Self::Report(stamped) => stamped.command.name(),
            Self::Posture(stamped) => stamped.command.name(),
            Self::Vitals(stamped) => stamped.command.name(),
            Self::SendChat(..) => "SendChat",
            Self::Chat(stamped) => stamped.command.name(),
            Self::Target(stamped) => stamped.command.name(),
            Self::Combat(stamped) => stamped.command.name(),
            Self::Leave(stamped) => stamped.command.name(),
            Self::Looting(stamped) => stamped.command.name(),
            Self::Merchant(stamped) => stamped.command.name(),
            Self::Trade(stamped) => stamped.command.name(),
            Self::Coins(stamped) => stamped.command.name(),
            Self::Hazard(stamped) => stamped.command.name(),
            Self::Food(stamped) => stamped.command.name(),
            Self::Poison(stamped) => stamped.command.name(),
            Self::Motion(stamped) => stamped.command.name(),
            Self::Skill(stamped) => stamped.command.name(),
            Self::Task(stamped) => stamped.command.name(),
            Self::Purchase(stamped) => stamped.command.name(),
            Self::Corpse(stamped) => stamped.command.name(),
            Self::Pet(stamped) => stamped.command.name(),
            Self::Answer(stamped) => stamped.command.name(),
            Self::Consent(stamped) => stamped.command.name(),
            Self::Duel(stamped) => stamped.command.name(),
            Self::Inspect(stamped) => stamped.command.name(),
            Self::Buff(stamped) => stamped.command.name(),
            Self::Group(stamped) => stamped.command.name(),
            Self::Listing(stamped) => stamped.command.name(),
            Self::Name(stamped) => stamped.command.name(),
            Self::Advancement(stamped) => stamped.command.name(),
            Self::Bazaar(stamped) => stamped.command.name(),
            Self::Bandolier(stamped) => stamped.command.name(),
            Self::Raid(stamped) => stamped.command.name(),
            Self::Who(stamped) => stamped.command.name(),
            Self::Guild(stamped) => stamped.command.name(),
            Self::Step(stamped) => stamped.command.name(),
        }
    }

    /// The zone admission the command was made for, if it names one.
    #[must_use]
    #[allow(
        clippy::too_many_lines,
        reason = "every kind of command named, so that a new one is a decision here"
    )]
    pub const fn session_id(&self) -> Option<u64> {
        match self {
            Self::SelectServer { .. }
            | Self::SelectCharacter { .. }
            | Self::ChooseServerFilters { .. }
            | Self::GenerateName { .. }
            | Self::DeleteCharacter(_)
            | Self::CreateCharacter { .. }
            | Self::SendChat(_) => None,
            Self::Raid(stamped) => Some(stamped.stamp.session_id),
            Self::Inventory(stamped) => Some(stamped.stamp.session_id),
            Self::Step(stamped) => Some(stamped.stamp.session_id),
            Self::Spellbook(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Chat(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Boat(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Zoning(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Door(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Item(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Container(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Casting(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Posture(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Vitals(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Combat(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Leave(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Looting(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Merchant(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Trade(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Coins(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Hazard(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Food(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Poison(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::ItemList(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Setting(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Motion(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Skill(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Social(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Task(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Who(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Pet(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Answer(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Consent(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Duel(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Inspect(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Buff(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Report(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Group(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Listing(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Name(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Advancement(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Bazaar(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Bandolier(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Guild(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Purchase(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Corpse(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            })
            | Self::Target(Stamped {
                stamp: Stamp { session_id, .. },
                ..
            }) => Some(*session_id),
        }
    }

    /// What the zone session must let the player do for this command; None
    /// for the world server's commands, which come before any zone session.
    /// A front end greys out a command whose capability the session lacks.
    #[must_use]
    #[allow(
        clippy::too_many_lines,
        reason = "every kind of command named, so that a new one is a decision here"
    )]
    pub const fn capability(&self) -> Option<crate::world::Capability> {
        use crate::world::Capability;
        Some(match self {
            Self::SelectServer { .. }
            | Self::SelectCharacter { .. }
            | Self::ChooseServerFilters { .. }
            | Self::GenerateName { .. }
            | Self::DeleteCharacter(_)
            | Self::CreateCharacter { .. } => return None,
            Self::Spellbook(Stamped {
                command:
                    SpellbookCommand::Scribe { .. }
                    | SpellbookCommand::Forget { .. }
                    | SpellbookCommand::Memorize { .. }
                    | SpellbookCommand::Poll
                    | SpellbookCommand::Close,
                ..
            }) => Capability::Spellbook,
            Self::Spellbook(Stamped {
                command: SpellbookCommand::Meditate { .. },
                ..
            }) => Capability::Meditation,
            // Explicit departures from the official client's behaviour are
            // offered only where the server type permits them.
            Self::Motion(Stamped {
                command: MotionCommand::Options { .. },
                ..
            })
            | Self::Casting(Stamped {
                command: CastCommand::SetOptions { .. },
                ..
            })
            | Self::Spellbook(Stamped {
                command: SpellbookCommand::SetOptions { .. },
                ..
            })
            | Self::Leave(Stamped {
                command: crate::zoning::LeaveCommand::CampKeepingSeat,
                ..
            }) => Capability::GameplayDepartures,
            Self::Buff(Stamped {
                command: BuffCommand::Cancel(_),
                ..
            }) => Capability::CancellingBuffs,
            Self::Combat(Stamped {
                command: CombatCommand::Ranged(_),
                ..
            }) => Capability::RangedCombat,
            Self::Casting(Stamped {
                command: CastCommand::StopSong,
                ..
            }) => Capability::StoppingSongs,
            Self::Casting(Stamped {
                command: CastCommand::Stop,
                ..
            }) => Capability::StoppingCasts,
            Self::Social(Stamped {
                command: SocialCommand::YellForHelp,
                ..
            }) => Capability::Yelling,
            Self::Report(Stamped {
                command: ReportCommand::Petition { .. },
                ..
            }) => Capability::Petitioning,
            Self::Report(Stamped {
                command: ReportCommand::Bug { .. },
                ..
            }) => Capability::ReportingBugs,
            Self::Report(Stamped {
                command: ReportCommand::Feedback { .. },
                ..
            }) => Capability::SendingFeedback,
            Self::Spellbook(Stamped {
                command: SpellbookCommand::Delete { .. },
                ..
            }) => Capability::DeletingSpells,
            Self::Spellbook(Stamped {
                command: SpellbookCommand::Swap { .. },
                ..
            }) => Capability::MovingSpells,
            // An item's click effect is a cast.
            Self::Casting(Stamped {
                command: CastCommand::Spell { .. },
                ..
            })
            | Self::Inventory(Stamped {
                command: InventoryCommand::Use(_),
                ..
            })
            | Self::Buff(Stamped {
                command: BuffCommand::DropInvisibility { .. },
                ..
            }) => Capability::Casting,
            Self::Inventory(Stamped {
                command: InventoryCommand::UseBelt(_),
                ..
            }) => Capability::UsingPotionBelt,
            Self::Boat(_) => Capability::BoatControl,
            Self::Zoning(Stamped {
                command: ZoningCommand::Arrival { .. },
                ..
            }) => Capability::BoatRiding,
            Self::Door(_) => Capability::Doors,
            Self::Item(Stamped {
                command: ItemCommand::PickUp { .. },
                ..
            }) => Capability::GroundItems,
            Self::Zoning(Stamped {
                command:
                    ZoningCommand::CrossLine { .. }
                    | ZoningCommand::FinishLocalPad { .. }
                    | ZoningCommand::CheckUnderworld,
                ..
            }) => Capability::Zoning,
            Self::Posture(Stamped {
                command: PostureCommand::Set { .. } | PostureCommand::FeignLanded { .. },
                ..
            })
            | Self::Vitals(Stamped {
                command: VitalsCommand::HitPoints { .. },
                ..
            }) => Capability::Posture,
            Self::Step(_)
            | Self::Motion(Stamped {
                command:
                    MotionCommand::Configure { .. }
                    | MotionCommand::SpeedInputs { .. }
                    | MotionCommand::AtRest { .. }
                    | MotionCommand::ClimbReach { .. }
                    | MotionCommand::PacketSnapshot { .. },
                ..
            }) => Capability::Moving,
            // Only a server that takes falls from the client lets the player jump.
            Self::Posture(Stamped {
                command: PostureCommand::Jump { .. },
                ..
            }) => Capability::Jumping,
            Self::Hazard(Stamped {
                command: HazardCommand::Environmental { .. },
                ..
            }) => Capability::EnvironmentalDamage,
            Self::Hazard(Stamped {
                command: HazardCommand::Liquid { hazard, .. },
                ..
            }) => match hazard {
                crate::hazards::LiquidHazard::Drowning => Capability::Drowning,
                crate::hazards::LiquidHazard::Lava | crate::hazards::LiquidHazard::ZoneHeat => {
                    Capability::LavaHeat
                }
                crate::hazards::LiquidHazard::Cold => Capability::ColdWater,
            },
            Self::Inventory(Stamped {
                command: InventoryCommand::Move(_) | InventoryCommand::Destroy(_),
                ..
            }) => Capability::Inventory,
            Self::Inventory(Stamped {
                command: InventoryCommand::Drop(_),
                ..
            }) => Capability::GroundDropping,
            Self::Food(_) => Capability::Meals,
            Self::Poison(_) => Capability::ApplyingPoison,
            Self::Chat(Stamped {
                command: ChatCommand::Channel { .. },
                ..
            }) => Capability::ChatChannels,
            Self::Setting(Stamped {
                command: SettingCommand::ListPolls { .. },
                ..
            }) => Capability::AnsweringListPolls,
            Self::ItemList(_) => Capability::ItemLists,
            Self::Setting(Stamped {
                command: SettingCommand::ServerFilters { .. },
                ..
            }) => Capability::ServerFilters,
            Self::SendChat(_)
            | Self::Chat(Stamped {
                command: ChatCommand::InAdmission { .. },
                ..
            })
            | Self::Item(Stamped {
                command: ItemCommand::InspectLink { .. },
                ..
            })
            | Self::Target(Stamped {
                command: TargetCommand::DepopLocalNpc { .. },
                ..
            }) => Capability::Talking,
            Self::Combat(Stamped {
                command: CombatCommand::Consider { .. } | CombatCommand::AutoAttack { .. },
                ..
            }) => Capability::Combat,
            Self::Leave(_) => Capability::Camping,
            Self::Vitals(Stamped {
                command: VitalsCommand::BledOut,
                ..
            }) => Capability::BleedingOut,
            Self::Looting(_) => Capability::Looting,
            Self::Merchant(_) => Capability::Trading,
            Self::Trade(_) => Capability::Giving,
            // Coins go into a trade window only where the player can give.
            Self::Coins(Stamped {
                command: CoinCommand::Move { transfer, .. },
                ..
            }) => {
                if matches!(transfer.from, crate::money::CoinPlace::Trade)
                    || matches!(transfer.to, crate::money::CoinPlace::Trade)
                {
                    Capability::Giving
                } else {
                    Capability::Inventory
                }
            }
            Self::Coins(Stamped {
                command: CoinCommand::Destroy { .. },
                ..
            }) => Capability::DestroyingCoins,
            Self::Target(Stamped {
                command: TargetCommand::Select { .. },
                ..
            }) => Capability::Targeting,
            Self::Skill(Stamped {
                command: SkillCommand::Use { .. },
                ..
            }) => Capability::Abilities,
            Self::Casting(Stamped {
                command: CastCommand::KnightAbility { .. },
                ..
            }) => Capability::KnightAbilities,
            Self::Combat(Stamped {
                command: CombatCommand::Shield { .. },
                ..
            }) => Capability::Shielding,
            Self::Casting(Stamped {
                command: CastCommand::AskDisciplineReuse,
                ..
            }) => Capability::DisciplineReuse,
            Self::Social(Stamped {
                command: SocialCommand::ToggleStance { .. },
                ..
            }) => Capability::WeaponStances,
            Self::Social(Stamped {
                command: SocialCommand::Rewind,
                ..
            }) => Capability::Rewinding,
            Self::Social(Stamped {
                command: SocialCommand::MoveLog | SocialCommand::WebUpdate,
                ..
            }) => Capability::ServerReports,
            Self::Social(Stamped {
                command: SocialCommand::SpellScribe,
                ..
            }) => Capability::SpellScribeUtility,
            Self::Guild(Stamped {
                command: GuildCommand::DeclareWar { .. } | GuildCommand::MakePeace { .. },
                ..
            }) => Capability::GuildWars,
            Self::Report(Stamped {
                command: ReportCommand::ViewPetition | ReportCommand::DeletePetition,
                ..
            }) => Capability::PetitionQueue,
            Self::Task(_) => Capability::Tasks,
            Self::Casting(Stamped {
                command: CastCommand::Discipline { .. },
                ..
            }) => Capability::UsingDisciplines,
            Self::Who(Stamped {
                command: WhoCommand::All { .. },
                ..
            }) => Capability::Who,
            Self::Who(Stamped {
                command: WhoCommand::Friends { .. },
                ..
            }) => Capability::FriendsWho,
            Self::Coins(Stamped {
                command: CoinCommand::Change,
                ..
            }) => Capability::BankerChange,
            Self::Skill(Stamped {
                command: SkillCommand::Track { .. },
                ..
            }) => Capability::Tracking,
            Self::Coins(Stamped {
                command: CoinCommand::Split { .. } | CoinCommand::SetAutoSplit { .. },
                ..
            }) => Capability::Splitting,
            Self::Guild(Stamped {
                command: GuildCommand::RequestMotd | GuildCommand::AnswerInvite { .. },
                ..
            }) => Capability::GuildRoster,
            Self::Guild(Stamped {
                command:
                    GuildCommand::Invite { .. }
                    | GuildCommand::Remove { .. }
                    | GuildCommand::SetMotd { .. }
                    | GuildCommand::MakeLeader { .. }
                    | GuildCommand::SetPublicNote { .. }
                    | GuildCommand::Demote { .. }
                    | GuildCommand::Disband,
                ..
            }) => Capability::GuildManagement,
            Self::Pet(_) => Capability::Pets,
            Self::Skill(Stamped {
                command: SkillCommand::Train { .. },
                ..
            }) => Capability::Training,
            Self::Answer(Stamped {
                command: AnswerCommand::Resurrection { .. },
                ..
            }) => Capability::Resurrection,
            Self::Consent(Stamped {
                command: ConsentCommand::Sacrifice { .. },
                ..
            }) => Capability::Sacrifice,
            Self::Consent(Stamped {
                command: ConsentCommand::Translocate { .. },
                ..
            }) => Capability::Translocate,
            Self::Duel(Stamped {
                command: DuelCommand::Answer { .. } | DuelCommand::Challenge { .. },
                ..
            }) => Capability::Dueling,
            Self::Duel(Stamped {
                command: DuelCommand::Decline,
                ..
            }) => Capability::DecliningDuels,
            Self::Answer(Stamped {
                command: AnswerCommand::Popup { .. },
                ..
            }) => Capability::ServerDialogs,
            Self::Inspect(Stamped {
                command: InspectCommand::Player { .. } | InspectCommand::Spawn { .. },
                ..
            }) => Capability::PlayerInspection,
            Self::Inspect(Stamped {
                command: InspectCommand::SetNote { .. },
                ..
            }) => Capability::InspectAnswer,
            Self::Group(_) => Capability::Grouping,
            Self::Listing(_) => Capability::Listing,
            Self::Setting(Stamped {
                command: SettingCommand::LookForGroup { .. },
                ..
            }) => Capability::LookingForGroup,
            Self::Setting(Stamped {
                command: SettingCommand::ShowHelm { .. },
                ..
            }) => Capability::ShowingHelm,
            Self::Setting(Stamped {
                command: SettingCommand::TellArmor { .. },
                ..
            }) => Capability::TellingGear,
            Self::Social(Stamped {
                command: SocialCommand::Random { .. },
                ..
            }) => Capability::Rolling,
            Self::Name(Stamped {
                command: NameCommand::SetSurname { .. },
                ..
            }) => Capability::Surnaming,
            Self::Name(Stamped {
                command: NameCommand::RequestTitles | NameCommand::SetTitle { .. },
                ..
            }) => Capability::Titling,
            Self::Advancement(_) => Capability::AlternateAdvancement,
            Self::Bazaar(Stamped {
                command: BazaarCommand::Search { .. } | BazaarCommand::Welcome,
                ..
            }) => Capability::BazaarSearching,
            Self::Bazaar(Stamped {
                command: BazaarCommand::Browse { .. } | BazaarCommand::EndBrowse,
                ..
            }) => Capability::BazaarBrowsing,
            Self::Bandolier(Stamped {
                command: BandolierCommand::Save { .. } | BandolierCommand::Clear { .. },
                ..
            }) => Capability::Bandoliers,
            Self::Bandolier(Stamped {
                command: BandolierCommand::Swap { .. },
                ..
            }) => Capability::BandolierSwap,
            Self::Bandolier(Stamped {
                command: BandolierCommand::SetPotion { .. } | BandolierCommand::ClearPotion { .. },
                ..
            }) => Capability::PotionBelt,
            Self::Social(Stamped {
                command:
                    SocialCommand::Emote { .. }
                    | SocialCommand::SocialEmote { .. }
                    | SocialCommand::Animate { .. },
                ..
            }) => Capability::Emoting,
            Self::Social(Stamped {
                command: SocialCommand::Assist { .. },
                ..
            }) => Capability::Assisting,
            Self::Raid(_) => Capability::Raiding,
            Self::Item(Stamped {
                command: ItemCommand::Read { .. },
                ..
            }) => Capability::Reading,
            Self::Container(Stamped {
                command: ContainerCommand::Combine { container, .. },
                ..
            }) => crate::tradeskills::combine_capability(*container),
            Self::Container(Stamped {
                command: ContainerCommand::Open { .. } | ContainerCommand::Close { .. },
                ..
            }) => Capability::WorldContainers,
            Self::Purchase(_) => Capability::PointPurchases,
            Self::Corpse(Stamped {
                command: CorpseCommand::SetAutoConsent { .. },
                ..
            }) => Capability::CorpseAutoConsent,
            Self::Corpse(Stamped {
                command:
                    CorpseCommand::Consent { .. }
                    | CorpseCommand::Summon { .. }
                    | CorpseCommand::Drag { .. }
                    | CorpseCommand::Drop { .. },
                ..
            }) => Capability::Corpses,
        })
    }

    /// When the host made the command, if it says; commands that may wait,
    /// such as closing a loot window, do not.
    #[must_use]
    #[allow(
        clippy::too_many_lines,
        reason = "every kind of command named, so that a new one is a decision here"
    )]
    pub const fn created(&self) -> Option<std::time::Instant> {
        match self {
            Self::Pet(stamped) => Some(stamped.stamp.created),
            Self::Boat(stamped) => Some(stamped.stamp.created),
            Self::Answer(stamped) => stale(stamped.command.expires(), stamped.stamp),
            Self::Skill(stamped) => stale(stamped.command.expires(), stamped.stamp),
            Self::Vitals(stamped) => Some(stamped.stamp.created),
            Self::Item(stamped) => stale(stamped.command.expires(), stamped.stamp),
            Self::Chat(stamped) => stale(stamped.command.expires(), stamped.stamp),
            Self::Motion(stamped) => stale(stamped.command.expires(), stamped.stamp),
            Self::Door(stamped) => stale(stamped.command.expires(), stamped.stamp),
            Self::Food(stamped) => stale(stamped.command.expires(), stamped.stamp),
            Self::Leave(stamped) => Some(stamped.stamp.created),
            Self::Zoning(stamped) => Some(stamped.stamp.created),
            Self::Posture(stamped) => Some(stamped.stamp.created),
            Self::Target(stamped) => stale(stamped.command.expires(), stamped.stamp),
            Self::Combat(stamped) => Some(stamped.stamp.created),
            Self::Poison(stamped) => stale(stamped.command.expires(), stamped.stamp),
            Self::Container(stamped) => Some(stamped.stamp.created),
            Self::Casting(stamped) => stale(stamped.command.expires(), stamped.stamp),
            Self::Inspect(stamped) => stale(stamped.command.expires(), stamped.stamp),
            Self::Duel(stamped) => stale(stamped.command.expires(), stamped.stamp),
            Self::Coins(stamped) => stale(stamped.command.expires(), stamped.stamp),
            Self::Trade(stamped) => stale(stamped.command.expires(), stamped.stamp),
            Self::Merchant(stamped) => Some(stamped.stamp.created),
            Self::Report(stamped) => Some(stamped.stamp.created),
            Self::Task(stamped) => stale(stamped.command.expires(), stamped.stamp),
            Self::Social(stamped) => stale(stamped.command.expires(), stamped.stamp),
            Self::Looting(stamped) => stale(stamped.command.expires(), stamped.stamp),
            Self::Hazard(Stamped {
                command: HazardCommand::Liquid { observation, .. },
                ..
            }) => Some(observation.sampled_at),
            Self::SelectServer { .. }
            | Self::SelectCharacter { .. }
            | Self::ChooseServerFilters { .. }
            | Self::GenerateName { .. }
            | Self::DeleteCharacter(_)
            | Self::CreateCharacter { .. }
            | Self::SendChat(_)
            | Self::ItemList(_)
            | Self::Setting(_)
            | Self::Hazard(Stamped {
                command: HazardCommand::Environmental { .. },
                ..
            })
            | Self::Who(_)
            | Self::Consent(_)
            | Self::Group(_)
            | Self::Listing(_)
            | Self::Name(_)
            | Self::Advancement(_)
            | Self::Bazaar(_)
            | Self::Bandolier(_)
            | Self::Guild(_)
            | Self::Raid(_)
            | Self::Purchase(_)
            | Self::Corpse(_) => None,
            Self::Buff(stamped) => stale(stamped.command.expires(), stamped.stamp),
            Self::Inventory(stamped) => Some(stamped.stamp.created),
            Self::Step(stamped) => Some(stamped.stamp.created),
            Self::Spellbook(stamped) => stale(stamped.command.expires(), stamped.stamp),
        }
    }
}

/// A command encoded as one game application packet.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct EncodedCommand {
    /// Little-endian application opcode understood by the selected dialect.
    pub opcode: u16,
    /// Application body without the opcode or reliable-UDP framing.
    pub body: Vec<u8>,
}

/// `OP_CastSpell`: a memorized gem's spell at a target. Titanium's is five
/// 32-bit words: the gem, the spell, no item, the target and 0. Its target
/// is 0 where the player has none (0x413605, read R48b a).
/// `EQMac`'s is TAKP's packed `CastSpell_Struct`
/// ([`crate::spells::eqmac_cast`]), which still needs a target here, as the
/// Mac-era program's cast without one is unread.
fn encode_cast(
    dialect: GameDialect,
    gem: u8,
    spell_id: u32,
    target_id: u16,
) -> Result<EncodedCommand> {
    anyhow::ensure!(
        gem < 8 && spell_id != 0 && spell_id != u32::MAX,
        "invalid spell cast"
    );
    match dialect {
        GameDialect::Titanium => Ok(crate::spells::titanium_cast(gem, spell_id, target_id)),
        GameDialect::EqMac => crate::spells::eqmac_cast(gem, spell_id, target_id),
        GameDialect::Rof2 => rof2::cast(gem, spell_id, target_id),
    }
}

/// `EQMac`'s corpse and merchant requests, in the generation's layouts.
fn encode_eqmac_trade(command: &GameCommand) -> Result<EncodedCommand> {
    let (opcode, body) = match command {
        GameCommand::Looting(Stamped {
            command: LootCommand::Open { corpse_id, .. },
            ..
        }) => (
            crate::loot::eqmac::REQUEST_OPCODE,
            crate::loot::eqmac::request(*corpse_id)?.to_vec(),
        ),
        GameCommand::Looting(Stamped {
            command:
                LootCommand::Take {
                    corpse_id,
                    own_id,
                    place,
                    auto,
                    ..
                },
            ..
        }) => (
            crate::loot::eqmac::ITEM_OPCODE,
            crate::loot::eqmac::item_request(*corpse_id, *own_id, *place, *auto)?.to_vec(),
        ),
        GameCommand::Looting(Stamped {
            command: LootCommand::End { corpse_id, .. },
            ..
        }) => (
            crate::loot::eqmac::END_OPCODE,
            crate::loot::eqmac::request(*corpse_id)?.to_vec(),
        ),
        GameCommand::Merchant(Stamped {
            command:
                MerchantCommand::Shop {
                    merchant_id,
                    own_id,
                    open: true,
                    ..
                },
            ..
        }) => (
            crate::merchant::EQMAC_REQUEST_OPCODE,
            crate::merchant::eqmac_request(*merchant_id, *own_id)?.to_vec(),
        ),
        GameCommand::Merchant(Stamped {
            command:
                MerchantCommand::Shop {
                    merchant_id,
                    own_id,
                    ..
                },
            ..
        }) => (
            crate::merchant::EQMAC_END_OPCODE,
            crate::merchant::eqmac_end(*merchant_id, *own_id)?.to_vec(),
        ),
        GameCommand::Merchant(Stamped {
            command:
                MerchantCommand::Buy {
                    merchant_id,
                    own_id,
                    slot,
                    quantity,
                    ..
                },
            ..
        }) => (
            crate::merchant::EQMAC_BUY_OPCODE,
            crate::merchant::eqmac_buy(*merchant_id, *own_id, *slot, *quantity)?.to_vec(),
        ),
        GameCommand::Merchant(Stamped {
            command:
                MerchantCommand::Sell {
                    merchant_id,
                    own_id,
                    slot,
                    quantity,
                    ..
                },
            ..
        }) => (
            crate::merchant::EQMAC_SELL_OPCODE,
            crate::merchant::eqmac_sell(*merchant_id, *own_id, *slot, *quantity)?.to_vec(),
        ),
        _ => anyhow::bail!("not an EQMac corpse or merchant command"),
    };
    Ok(EncodedCommand { opcode, body })
}

/// Encode a typed client action for one game dialect.
///
/// `character` supplies the active character name for packet layouts that
/// repeat the sender identity.
///
/// # Errors
///
/// Returns an error when a command contains values that cannot be represented
/// by the selected dialect.
#[allow(
    clippy::too_many_lines,
    reason = "every kind of command named, so that a new one is a decision here"
)]
pub fn encode(
    dialect: GameDialect,
    command: &GameCommand,
    character: &str,
) -> Result<EncodedCommand> {
    match command {
        GameCommand::SelectServer { .. } => {
            anyhow::bail!("choosing a world requires the login controller")
        }
        GameCommand::SelectCharacter { .. }
        | GameCommand::ChooseServerFilters { .. }
        | GameCommand::DeleteCharacter(_)
        | GameCommand::CreateCharacter { .. }
        | GameCommand::GenerateName { .. } => {
            anyhow::bail!("character selection requires the world controller")
        }
        GameCommand::Buff(Stamped {
            command: BuffCommand::Cancel(_),
            ..
        }) => {
            anyhow::bail!("buff cancellation requires the admitted buff-slot owner")
        }
        GameCommand::Combat(Stamped {
            command: CombatCommand::Ranged(_),
            ..
        }) => {
            anyhow::bail!("a ranged attack requires the admitted target and loadout")
        }
        GameCommand::Target(Stamped {
            command: TargetCommand::DepopLocalNpc { .. },
            ..
        }) => {
            anyhow::bail!("local fixture cleanup requires the admitted target")
        }
        GameCommand::Casting(Stamped {
            command:
                CastCommand::Spell {
                    gem,
                    spell_id,
                    target_id,
                    ..
                },
            ..
        }) => encode_cast(dialect, *gem, *spell_id, *target_id),
        GameCommand::Posture(Stamped {
            command: PostureCommand::Set {
                spawn_id, posture, ..
            },
            ..
        }) => encode_posture(dialect, *spawn_id, *posture),
        GameCommand::Item(Stamped {
            command: ItemCommand::InspectLink { link_body, .. },
            ..
        }) => Ok(match dialect {
            GameDialect::Titanium => EncodedCommand {
                opcode: 0x53e5,
                body: crate::items::request(link_body)?.to_vec(),
            },
            GameDialect::EqMac => EncodedCommand {
                opcode: crate::items::EQMAC_LINK_OPCODE,
                body: crate::items::eqmac_request(link_body)?.to_vec(),
            },
            GameDialect::Rof2 => anyhow::bail!("not built for RoF2 yet"),
        }),
        GameCommand::Target(Stamped {
            command: TargetCommand::Select { spawn_id, .. },
            ..
        }) => encode_target(dialect, *spawn_id),
        GameCommand::Combat(Stamped {
            command: CombatCommand::Consider { .. } | CombatCommand::AutoAttack { .. },
            ..
        }) => encode_combat(dialect, command),
        GameCommand::Looting(_) | GameCommand::Merchant(_) => encode_trade(dialect, command),
        // What these send depends on the admitted session's state.
        GameCommand::Inventory(_)
        | GameCommand::Boat(_)
        | GameCommand::Zoning(_)
        | GameCommand::Door(_)
        | GameCommand::Item(Stamped {
            command: ItemCommand::PickUp { .. } | ItemCommand::Read { .. },
            ..
        })
        | GameCommand::Container(_)
        | GameCommand::Trade(_)
        | GameCommand::Coins(_)
        | GameCommand::Step(_)
        | GameCommand::Posture(Stamped {
            command: PostureCommand::Jump { .. } | PostureCommand::FeignLanded { .. },
            ..
        })
        | GameCommand::Hazard(_)
        | GameCommand::Motion(_)
        | GameCommand::Vitals(_)
        | GameCommand::Food(_)
        | GameCommand::Poison(_)
        | GameCommand::Chat(Stamped {
            command: ChatCommand::Channel { .. },
            ..
        })
        | GameCommand::ItemList(_)
        | GameCommand::Setting(_)
        | GameCommand::Spellbook(_)
        | GameCommand::Leave(_)
        | GameCommand::Skill(_)
        | GameCommand::Casting(Stamped {
            command:
                CastCommand::KnightAbility { .. }
                | CastCommand::SetOptions { .. }
                | CastCommand::AskDisciplineReuse
                | CastCommand::Discipline { .. }
                | CastCommand::StopSong
                | CastCommand::Stop,
            ..
        })
        | GameCommand::Combat(Stamped {
            command: CombatCommand::Shield { .. },
            ..
        })
        | GameCommand::Social(_)
        | GameCommand::Task(_)
        | GameCommand::Who(_)
        | GameCommand::Pet(_)
        | GameCommand::Answer(_)
        | GameCommand::Consent(_)
        | GameCommand::Duel(_)
        | GameCommand::Inspect(_)
        | GameCommand::Buff(Stamped {
            command: BuffCommand::DropInvisibility { .. },
            ..
        })
        | GameCommand::Report(_)
        | GameCommand::Group(_)
        | GameCommand::Listing(_)
        | GameCommand::Name(_)
        | GameCommand::Advancement(_)
        | GameCommand::Bazaar(_)
        | GameCommand::Bandolier(_)
        | GameCommand::Guild(_)
        | GameCommand::Raid(_)
        | GameCommand::Purchase(_)
        | GameCommand::Corpse(_) => {
            anyhow::bail!("this command requires the admitted session controller")
        }
        GameCommand::SendChat(message) => {
            encode_chat(dialect, message, character, chat::Tongue::COMMON)
        }
        GameCommand::Chat(Stamped {
            command: ChatCommand::InAdmission {
                message, tongue, ..
            },
            ..
        }) => encode_chat(dialect, message, character, *tongue),
    }
}

/// `OP_ChannelMessage`: a chat message in a tongue.
fn encode_chat(
    dialect: GameDialect,
    message: &OutboundChat,
    character: &str,
    tongue: chat::Tongue,
) -> Result<EncodedCommand> {
    Ok(EncodedCommand {
        opcode: match dialect {
            GameDialect::Titanium => 0x1004,
            GameDialect::EqMac => 0x0741,
            // `OP_ChannelMessage` (`utils/patches/patch_RoF2.conf`; inferred).
            GameDialect::Rof2 => 0x2b2d,
        },
        body: chat::encode_outbound_in(dialect, message, character, tongue)?,
    })
}

/// `OP_TargetMouse`: the player's target, or none.
fn encode_target(dialect: GameDialect, spawn_id: Option<u16>) -> Result<EncodedCommand> {
    anyhow::ensure!(
        spawn_id != Some(0),
        "zero is reserved for clearing a target"
    );
    let target = spawn_id.unwrap_or(0);
    Ok(match dialect {
        GameDialect::Titanium => EncodedCommand {
            opcode: 0x6c47,
            body: u32::from(target).to_le_bytes().to_vec(),
        },
        // TAKP's ClientTarget_Struct holds a 16-bit spawn ID.
        GameDialect::EqMac => EncodedCommand {
            opcode: 0x6241,
            body: target.to_le_bytes().to_vec(),
        },
        GameDialect::Rof2 => rof2::target(spawn_id)?,
    })
}

/// The Titanium appearance packet that sets the own spawn's posture.
///
/// # Errors
/// Rejects a zero spawn ID.
pub fn titanium_posture(spawn_id: u16, posture: Posture) -> Result<EncodedCommand> {
    encode_posture(GameDialect::Titanium, spawn_id, posture)
}

/// Titanium `OP_Camp`, which starts the server's own camp timer.
#[must_use]
pub fn titanium_camp() -> EncodedCommand {
    EncodedCommand {
        opcode: 0x78c1,
        body: vec![0; 4],
    }
}

/// Titanium `OP_Logout`, sent once the client's camp timer completes.
#[must_use]
pub fn titanium_logout() -> EncodedCommand {
    EncodedCommand {
        opcode: 0x61ff,
        body: Vec::new(),
    }
}

fn encode_posture(dialect: GameDialect, spawn_id: u16, posture: Posture) -> Result<EncodedCommand> {
    match dialect {
        GameDialect::Titanium => {}
        GameDialect::EqMac => anyhow::bail!("posture is not implemented for this dialect"),
        GameDialect::Rof2 => anyhow::bail!("not built for RoF2 yet"),
    }
    titanium_stance(spawn_id, posture.appearance())
}

pub(crate) fn titanium_stance(spawn_id: u16, appearance: u32) -> Result<EncodedCommand> {
    anyhow::ensure!(spawn_id != 0, "posture requires an own-spawn ID");
    let mut body = spawn_id.to_le_bytes().to_vec();
    body.extend_from_slice(&14u16.to_le_bytes());
    body.extend_from_slice(&appearance.to_le_bytes());
    Ok(EncodedCommand {
        opcode: 0x7c32,
        body,
    })
}

/// `RoF2`'s corpse requests, in its layouts; its merchant requests are not
/// built.
#[cfg(feature = "rof2")]
fn encode_rof2_trade(command: &GameCommand) -> Result<EncodedCommand> {
    use crate::rof2_loot as loot;
    use crate::rof2_merchant as shop;
    let (opcode, body) = match command {
        GameCommand::Looting(Stamped {
            command: LootCommand::Open { corpse_id, .. },
            ..
        }) => (loot::REQUEST_OPCODE, loot::request(*corpse_id)?.to_vec()),
        GameCommand::Looting(Stamped {
            command:
                LootCommand::Take {
                    corpse_id,
                    own_id,
                    place,
                    auto,
                    ..
                },
            ..
        }) => (
            loot::ITEM_OPCODE,
            loot::item_request(*corpse_id, *own_id, *place, *auto)?.to_vec(),
        ),
        GameCommand::Looting(Stamped {
            command: LootCommand::End { corpse_id, .. },
            ..
        }) => (loot::END_OPCODE, loot::end(*corpse_id)?.to_vec()),
        GameCommand::Merchant(Stamped {
            command:
                MerchantCommand::Shop {
                    merchant_id,
                    own_id,
                    open,
                    ..
                },
            ..
        }) if *open => (
            shop::REQUEST_OPCODE,
            shop::request(*merchant_id, *own_id, true)?.to_vec(),
        ),
        GameCommand::Merchant(Stamped {
            command:
                MerchantCommand::Shop {
                    merchant_id,
                    own_id,
                    ..
                },
            ..
        }) => (shop::END_OPCODE, shop::end(*merchant_id, *own_id)?.to_vec()),
        GameCommand::Merchant(Stamped {
            command:
                MerchantCommand::Buy {
                    merchant_id,
                    own_id,
                    slot,
                    quantity,
                    ..
                },
            ..
        }) => (
            shop::BUY_OPCODE,
            shop::buy(*merchant_id, *own_id, *slot, *quantity)?.to_vec(),
        ),
        GameCommand::Merchant(Stamped {
            command:
                MerchantCommand::Sell {
                    merchant_id,
                    slot,
                    quantity,
                    ..
                },
            ..
        }) => (
            shop::SELL_OPCODE,
            shop::sell(*merchant_id, *slot, *quantity)?.to_vec(),
        ),
        _ => anyhow::bail!("not built for RoF2 yet"),
    };
    Ok(EncodedCommand { opcode, body })
}

/// Without the feature, the wire keeps its refusal.
#[cfg(not(feature = "rof2"))]
fn encode_rof2_trade(_command: &GameCommand) -> Result<EncodedCommand> {
    anyhow::bail!("not built for RoF2 yet")
}

/// Corpse and merchant requests in Titanium's layouts, and merchant
/// requests in `EQMac`'s.
fn encode_trade(dialect: GameDialect, command: &GameCommand) -> Result<EncodedCommand> {
    match dialect {
        GameDialect::Titanium => {}
        GameDialect::EqMac => return encode_eqmac_trade(command),
        GameDialect::Rof2 => return encode_rof2_trade(command),
    }
    let (opcode, body) = match command {
        GameCommand::Looting(Stamped {
            command: LootCommand::Open { corpse_id, .. },
            ..
        }) => (
            crate::loot::REQUEST_OPCODE,
            crate::loot::request(*corpse_id)?.to_vec(),
        ),
        GameCommand::Looting(Stamped {
            command:
                LootCommand::Take {
                    corpse_id,
                    own_id,
                    place,
                    auto,
                    ..
                },
            ..
        }) => (
            crate::loot::ITEM_OPCODE,
            crate::loot::item_request(*corpse_id, *own_id, *place, *auto)?.to_vec(),
        ),
        GameCommand::Looting(Stamped {
            command: LootCommand::End { corpse_id, .. },
            ..
        }) => (
            crate::loot::END_OPCODE,
            crate::loot::end(*corpse_id)?.to_vec(),
        ),
        GameCommand::Merchant(Stamped {
            command:
                MerchantCommand::Shop {
                    merchant_id,
                    own_id,
                    open: true,
                    ..
                },
            ..
        }) => (
            crate::merchant::REQUEST_OPCODE,
            crate::merchant::request(*merchant_id, *own_id, true)?.to_vec(),
        ),
        GameCommand::Merchant(Stamped {
            command:
                MerchantCommand::Shop {
                    merchant_id,
                    own_id,
                    ..
                },
            ..
        }) => (
            crate::merchant::END_OPCODE,
            crate::merchant::end(*merchant_id, *own_id)?.to_vec(),
        ),
        GameCommand::Merchant(Stamped {
            command:
                MerchantCommand::Buy {
                    merchant_id,
                    own_id,
                    slot,
                    quantity,
                    ..
                },
            ..
        }) => (
            crate::merchant::BUY_OPCODE,
            crate::merchant::buy(*merchant_id, *own_id, *slot, *quantity)?.to_vec(),
        ),
        GameCommand::Merchant(Stamped {
            command:
                MerchantCommand::Sell {
                    merchant_id,
                    slot,
                    quantity,
                    ..
                },
            ..
        }) => (
            crate::merchant::SELL_OPCODE,
            crate::merchant::sell(*merchant_id, *slot, *quantity)?.to_vec(),
        ),
        _ => anyhow::bail!("not a corpse or merchant action"),
    };
    Ok(EncodedCommand { opcode, body })
}

/// Consider and auto-attack requests, in each generation's layout.
fn encode_combat(dialect: GameDialect, command: &GameCommand) -> Result<EncodedCommand> {
    use crate::combat;
    match (dialect, command) {
        (
            dialect,
            GameCommand::Combat(Stamped {
                command:
                    CombatCommand::Consider {
                        own_id, target_id, ..
                    },
                ..
            }),
        ) => Ok(match dialect {
            GameDialect::Titanium => EncodedCommand {
                opcode: combat::CONSIDER_OPCODE,
                body: combat::consider_request(*own_id, *target_id)?.to_vec(),
            },
            GameDialect::EqMac => EncodedCommand {
                opcode: combat::EQMAC_CONSIDER_OPCODE,
                body: combat::eqmac_consider_request(*own_id, *target_id)?.to_vec(),
            },
            GameDialect::Rof2 => rof2::consider(*own_id, *target_id)?,
        }),
        (
            dialect,
            GameCommand::Combat(Stamped {
                command: CombatCommand::AutoAttack { enabled, .. },
                ..
            }),
        ) => Ok(match dialect {
            GameDialect::Titanium => EncodedCommand {
                opcode: combat::AUTO_ATTACK_OPCODE,
                body: combat::auto_attack(*enabled).to_vec(),
            },
            GameDialect::EqMac => EncodedCommand {
                opcode: combat::EQMAC_AUTO_ATTACK_OPCODE,
                body: combat::auto_attack(*enabled).to_vec(),
            },
            GameDialect::Rof2 => rof2::auto_attack(*enabled)?,
        }),
        _ => anyhow::bail!("not a combat action"),
    }
}

/// What the player does with their body where they stand. Each arrives
/// under one [`Stamp`] in a [`Stamped`] envelope, and each grows stale with
/// age.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PostureCommand {
    /// Change the active player's posture.
    Set {
        /// Own spawn identifier from this admission.
        spawn_id: u16,
        /// Requested posture.
        posture: Posture,
    },
    /// Announce a jump the client is simulating; only sessions that accept falls
    /// send it.
    Jump {
        /// The host's clearance-tested posture decision for this launch.
        posture: JumpPosture,
    },
    /// The host's statement that a spell with the feign effect (74) landed
    /// on the player, which the generation's program lies them down for.
    /// Only the host holds the spell data, so only it can tell. Send it only
    /// for a [`crate::buffs::SpellEffect`] on the player's own spawn that
    /// [took hold](crate::buffs::SpellEffect::took_hold) and whose spell
    /// carries effect 74, where [`crate::GameDialect::spell_feign_lies`]
    /// holds.
    /// The session does the posture alone, as Titanium's landing does (read
    /// R21: 0x414913's effect loop calls 0x40db88, the posture routine with
    /// 115): one lying report, or none when the player already lies, and
    /// the movement in hand stopped; no feign request and no auto attack
    /// change. With [`crate::movement::PostureOptions::feign_standing`] on,
    /// it sends nothing, owes the next stand and reports the feign held
    /// ([`crate::world::WorldEvent::FeignHeld`]). Another spawn's id is
    /// refused.
    FeignLanded {
        /// Own spawn identifier from this admission.
        spawn_id: u16,
    },
}

impl PostureCommand {
    /// The command's name, without any payload, for diagnostics.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Set { .. } => "SetPosture",
            Self::Jump { .. } => "Jump",
            Self::FeignLanded { .. } => "FeignLanded",
        }
    }
}

#[cfg(test)]
mod contract_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spell_cast_preserves_full_inventory_sentinel_and_rejects_invalid_gems() {
        let mut cast = GameCommand::Casting(
            Stamp {
                session_id: 7,
                created: std::time::Instant::now(),
            }
            .on(CastCommand::Spell {
                request_id: 1,
                gem: 2,
                spell_id: 42,
                target_id: 19,
            }),
        );
        let packet = encode(GameDialect::Titanium, &cast, "Example").unwrap();
        assert_eq!(packet.opcode, 0x304b);
        assert_eq!(packet.body.len(), 20);
        assert_eq!(&packet.body[8..12], &[255; 4]);
        assert_eq!(&packet.body[16..], &[0; 4]);
        // EQMac's: the gem, the spell, no item and the target in 16 bits,
        // then a CRC of 0.
        let packet = encode(GameDialect::EqMac, &cast, "Example").unwrap();
        assert_eq!(packet.opcode, 0x7e41);
        assert_eq!(packet.body, [2, 0, 42, 0, 255, 255, 19, 0, 0, 0, 0, 0]);
        // With nothing targeted Titanium's names no target (0x413605, read
        // R48b a). The Mac-era program's is unread, so none is built.
        let aim = |cast: &mut GameCommand, target: u16| {
            if let GameCommand::Casting(Stamped {
                command: CastCommand::Spell { target_id, .. },
                ..
            }) = cast
            {
                *target_id = target;
            }
        };
        aim(&mut cast, 0);
        let packet = encode(GameDialect::Titanium, &cast, "Example").unwrap();
        assert_eq!(&packet.body[..8], &[2, 0, 0, 0, 42, 0, 0, 0]);
        assert_eq!(&packet.body[12..], &[0; 8]);
        assert!(encode(GameDialect::EqMac, &cast, "Example").is_err());
        aim(&mut cast, 19);
        if let GameCommand::Casting(Stamped {
            command: CastCommand::Spell { gem, .. },
            ..
        }) = &mut cast
        {
            *gem = 8;
        }
        assert!(encode(GameDialect::Titanium, &cast, "Example").is_err());
        assert!(encode(GameDialect::EqMac, &cast, "Example").is_err());
    }

    #[test]
    fn each_generation_asks_about_a_linked_item_in_its_own_packet() {
        let inspect = |link_body: &str| {
            GameCommand::Item(Stamp::now(7).on(ItemCommand::InspectLink {
                link_body: link_body.into(),
            }))
        };
        let titanium = format!("0{:05X}{}", 42, "0".repeat(39));
        let packet = encode(GameDialect::Titanium, &inspect(&titanium), "Example").unwrap();
        assert_eq!((packet.opcode, packet.body.len()), (0x53e5, 44));
        let packet = encode(GameDialect::EqMac, &inspect("0000042"), "Example").unwrap();
        assert_eq!((packet.opcode, packet.body.len()), (0x6442, 66));
        assert_eq!(&packet.body[..2], &[42, 0]);
        // Each reads only its own links, and never a say link.
        assert!(encode(GameDialect::EqMac, &inspect(&titanium), "Example").is_err());
        assert!(encode(GameDialect::Titanium, &inspect("0000042"), "Example").is_err());
        assert!(encode(GameDialect::EqMac, &inspect("0032769"), "Example").is_err());
    }

    #[test]
    fn posture_uses_own_spawn_and_appearance_type() {
        for (posture, value) in [
            (Posture::Standing, 100u32),
            (Posture::Sitting, 110),
            (Posture::Ducking, 111),
        ] {
            let command = GameCommand::Posture(
                Stamp {
                    session_id: 7,
                    created: std::time::Instant::now(),
                }
                .on(PostureCommand::Set {
                    spawn_id: 19,
                    posture,
                }),
            );
            let packet = encode(GameDialect::Titanium, &command, "Example").unwrap();
            assert_eq!(packet.opcode, 0x7c32);
            assert_eq!(&packet.body[..4], &[19, 0, 14, 0]);
            assert_eq!(&packet.body[4..], &value.to_le_bytes());
            assert!(encode(GameDialect::EqMac, &command, "Example").is_err());
        }
    }

    #[test]
    fn targeting_uses_each_generations_mouse_target_and_id_width() {
        let command = GameCommand::Target(Stamp::now(9).on(TargetCommand::Select {
            request_id: 1,
            spawn_id: Some(513),
            expected_pet: None,
        }));
        let packet = encode(GameDialect::Titanium, &command, "Example").unwrap();
        assert_eq!(packet.opcode, 0x6c47);
        assert_eq!(packet.body, vec![1, 2, 0, 0]);
        let packet = encode(GameDialect::EqMac, &command, "Example").unwrap();
        assert_eq!((packet.opcode, packet.body), (0x6241, vec![1, 2]));
        let clear = GameCommand::Target(Stamp::now(9).on(TargetCommand::Select {
            request_id: 1,
            spawn_id: None,
            expected_pet: None,
        }));
        assert_eq!(
            encode(GameDialect::Titanium, &clear, "Example")
                .unwrap()
                .body,
            vec![0; 4]
        );
    }

    #[test]
    fn consider_and_auto_attack_use_each_generations_combat_packets() {
        let created = std::time::Instant::now();
        let consider = GameCommand::Combat(
            Stamp {
                session_id: 1,
                created,
            }
            .on(CombatCommand::Consider {
                own_id: 7,
                target_id: 9,
            }),
        );
        let packet = encode(GameDialect::Titanium, &consider, "Example").unwrap();
        assert_eq!((packet.opcode, packet.body.len()), (0x65ca, 28));
        assert_eq!(&packet.body[4..8], &[9, 0, 0, 0]);
        let packet = encode(GameDialect::EqMac, &consider, "Example").unwrap();
        assert_eq!((packet.opcode, packet.body.len()), (0x3741, 24));
        assert_eq!(&packet.body[..4], &[7, 0, 9, 0]);
        let attack = GameCommand::Combat(
            Stamp {
                session_id: 1,
                created,
            }
            .on(CombatCommand::AutoAttack { enabled: true }),
        );
        let packet = encode(GameDialect::Titanium, &attack, "Example").unwrap();
        assert_eq!((packet.opcode, packet.body), (0x5e55, vec![1, 0, 0, 0]));
        let packet = encode(GameDialect::EqMac, &attack, "Example").unwrap();
        assert_eq!((packet.opcode, packet.body), (0x5141, vec![1, 0, 0, 0]));
    }

    #[test]
    fn corpse_and_merchant_commands_use_each_generations_opcodes() {
        let created = std::time::Instant::now();
        let stamp = Stamp {
            session_id: 1,
            created,
        };
        // Each generation's corpse and merchant opcodes and lengths.
        let eqmac = [
            Some((0x4e40, 2)),
            Some((0xa040, 12)),
            Some((0x4f40, 2)),
            Some((0x0b40, 12)),
            Some((0x3740, 4)),
            Some((0x3540, 16)),
            Some((0x2740, 16)),
        ];
        for ((command, opcode, length), eqmac) in [
            (
                GameCommand::Looting(stamp.on(LootCommand::Open { corpse_id: 9 })),
                0x6f90,
                4,
            ),
            (
                GameCommand::Looting(stamp.on(LootCommand::Take {
                    corpse_id: 9,
                    own_id: 7,
                    place: 0,
                    auto: true,
                })),
                0x7081,
                16,
            ),
            (
                GameCommand::Looting(stamp.on(LootCommand::End { corpse_id: 9 })),
                0x2316,
                4,
            ),
            (
                GameCommand::Merchant(stamp.on(MerchantCommand::Shop {
                    merchant_id: 9,
                    own_id: 7,
                    open: true,
                })),
                0x45f9,
                16,
            ),
            (
                GameCommand::Merchant(stamp.on(MerchantCommand::Shop {
                    merchant_id: 9,
                    own_id: 7,
                    open: false,
                })),
                0x7e03,
                8,
            ),
            (
                GameCommand::Merchant(stamp.on(MerchantCommand::Buy {
                    merchant_id: 9,
                    own_id: 7,
                    slot: 2,
                    quantity: 1,
                })),
                0x221e,
                24,
            ),
            (
                GameCommand::Merchant(stamp.on(MerchantCommand::Sell {
                    merchant_id: 9,
                    own_id: 7,
                    slot: 23,
                    quantity: 1,
                })),
                0x0e13,
                16,
            ),
        ]
        .into_iter()
        .zip(eqmac)
        {
            let packet = encode(GameDialect::Titanium, &command, "Example").unwrap();
            assert_eq!((packet.opcode, packet.body.len()), (opcode, length));
            assert_eq!(
                encode(GameDialect::EqMac, &command, "Example")
                    .ok()
                    .map(|packet| (packet.opcode, packet.body.len())),
                eqmac
            );
        }
    }

    #[test]
    fn chat_command_selects_each_dialects_opcode_and_layout() {
        let command = GameCommand::SendChat(OutboundChat::Say("ok".into()));
        let titanium = encode(GameDialect::Titanium, &command, "Example").unwrap();
        let eqmac = encode(GameDialect::EqMac, &command, "Example").unwrap();

        assert_eq!(titanium.opcode, 0x1004);
        assert_eq!(eqmac.opcode, 0x0741);
        assert_ne!(titanium.body, eqmac.body);
    }

    #[test]
    fn admission_scoped_chat_keeps_ordinary_wire_bytes_and_timing() {
        let message = OutboundChat::Say("synthetic words".into());
        let scoped = GameCommand::Chat(Stamp::now(7).on(ChatCommand::InAdmission {
            message: message.clone(),
            tongue: chat::Tongue::COMMON,
        }));
        let ordinary = GameCommand::SendChat(message);
        assert_eq!(scoped.session_id(), Some(7));
        assert_eq!(ordinary.session_id(), None);
        assert_eq!(scoped.created(), None);
        assert_eq!(scoped.capability(), ordinary.capability());
        for dialect in [GameDialect::Titanium, GameDialect::EqMac] {
            assert_eq!(
                encode(dialect, &scoped, "Example").unwrap(),
                encode(dialect, &ordinary, "Example").unwrap()
            );
        }
    }
}
