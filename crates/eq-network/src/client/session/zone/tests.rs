use super::*;
use eq_network_game::abilities::SkillCommand;
use eq_network_game::alternate_advancement::AdvancementCommand;
use eq_network_game::bandolier::BandolierCommand;
use eq_network_game::bazaar::BazaarCommand;
use eq_network_game::boats::BoatCommand;
use eq_network_game::buffs::BuffCommand;
use eq_network_game::combat::CombatCommand;
use eq_network_game::command::PostureCommand;
use eq_network_game::confirmations::AnswerCommand;
use eq_network_game::confirmations::ConsentCommand;
use eq_network_game::confirmations::DuelCommand;
use eq_network_game::control::VitalsCommand;
use eq_network_game::corpses::CorpseCommand;
use eq_network_game::doors::DoorAnswer;
use eq_network_game::doors::DoorCommand;
use eq_network_game::exchange::TradeCommand;
use eq_network_game::food::FoodCommand;
use eq_network_game::group::GroupAnswer;
use eq_network_game::group::GroupCommand;
use eq_network_game::hazards::HazardAnswer;
use eq_network_game::hazards::HazardCommand;
use eq_network_game::inspection::InspectCommand;
use eq_network_game::inventory::InventoryCommand;
use eq_network_game::items::ItemCommand;
use eq_network_game::listing::ListingCommand;
use eq_network_game::loot::LootCommand;
use eq_network_game::merchant::MerchantCommand;
use eq_network_game::money::CoinCommand;
use eq_network_game::movement::MotionAnswer;
use eq_network_game::names::NameCommand;
use eq_network_game::pets::PetRequest;
use eq_network_game::poisons::PoisonCommand;
use eq_network_game::purchases::PurchaseCommand;
use eq_network_game::reports::ReportCommand;
use eq_network_game::settings::SettingCommand;
use eq_network_game::socials::SocialCommand;
use eq_network_game::spells::{CastCommand, CastProducerKey, CastProducerOutcome};
use eq_network_game::targets::TargetCommand;
use eq_network_game::tasks::TaskCommand;
use eq_network_game::tradeskills::ContainerCommand;
use eq_network_game::who::WhoCommand;
use eq_network_game::zoning::LeaveCommand;
use eq_network_game::zoning::ZoningCommand;
use eq_network_game::{
    chat::OutboundChat,
    inventory::{InventoryMove, InventorySlot, ItemUse, MoveQuantity},
    movement::{DiagonalRates, MotionCalibration, MovementMode, MovementRequest, StepCommand},
};
use eq_network_game::{guild::GuildCommand, stamp::Stamp, stamp::Stamped};
use eq_network_game::{spells::CastAnswer, stamp::Admitted};

/// How many kinds of command there are.
const KINDS: usize = 194;

/// The kinds the login and world servers take, before any zone session.
const BEFORE_ZONES: [usize; 5] = [0, 1, 70, 75, 113];

#[test]
fn raid_invitation_zone_delivery_preserves_first_prompt_and_admission() {
    use super::super::feature::testing;
    use eq_network_game::raid::{self, RaidCommand, RaidUpdate};
    let server = servers::server_type(crate::client::ServerProtocol::EqEmu);
    let mut features = Features::new(server, "Tester", eq_network_game::food::AutoEat::default());
    let mut world = World::new(5);
    world.player.admit(testing::player(7));
    *world.admitted.write(&OWNER) = Some(Instant::now());
    let output = testing::run(|out| -> Result<()> {
        let messages = ["First", "Second"].map(|name| {
            Message::Event(WorldEvent::Raid(RaidUpdate::Invited {
                inviter: name.into(),
            }))
        });
        hear(messages.into(), &mut features, &mut world, out, true)?;
        testing::step(out);
        let stale = ClientCommand::Raid(Stamp::now(4).on(RaidCommand::Accept));
        apply_commands(&[stale], &mut features, &mut world, out, true)?;
        testing::step(out);
        let accept = ClientCommand::Raid(Stamp::now(5).on(RaidCommand::Accept));
        testing::step(out);
        apply_commands(
            &[accept.clone(), accept],
            &mut features,
            &mut world,
            out,
            true,
        )?;
        Ok(())
    });
    output.result.unwrap();
    let invitations: Vec<_> = output
        .events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::World(WorldEvent::Raid(RaidUpdate::Invited { inviter })) => {
                Some(inviter.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(invitations, ["First"]);
    assert_eq!(output.sent.len(), 2);
    let refusal = &output.sent[0];
    assert_eq!(refusal.opcode, raid::COMMAND_OPCODE);
    assert_eq!(refusal.body.len(), 136);
    assert_eq!(&refusal.body[..4], &31_u32.to_le_bytes());
    assert_eq!(&refusal.body[4..11], b"Second\0");
    assert_eq!(&refusal.body[68..75], b"Tester\0");
    assert_eq!(&refusal.body[132..], &5066_u32.to_le_bytes());
    assert_eq!(output.sent[1], raid::accept("First", "Tester").unwrap());
}

#[test]
fn raid_invitation_unready_and_p99_commands_do_not_answer() {
    use super::super::feature::testing;
    use eq_network_game::raid::{RaidCommand, RaidUpdate};
    for protocol in [
        crate::client::ServerProtocol::EqEmu,
        crate::client::ServerProtocol::Project1999,
    ] {
        let server = servers::server_type(protocol);
        let mut features =
            Features::new(server, "Tester", eq_network_game::food::AutoEat::default());
        let mut world = World::new(5);
        let output = testing::run(|out| -> Result<()> {
            hear(
                vec![Message::Event(WorldEvent::Raid(RaidUpdate::Invited {
                    inviter: "Old".into(),
                }))],
                &mut features,
                &mut world,
                out,
                true,
            )?;
            world.player.admit(testing::player(7));
            *world.admitted.write(&OWNER) = Some(Instant::now());
            let accept = ClientCommand::Raid(Stamp::now(5).on(RaidCommand::Accept));
            testing::step(out);
            apply_commands(&[accept], &mut features, &mut world, out, true)?;
            Ok(())
        });
        output.result.unwrap();
        assert_eq!(output.sent, []);
        assert!(!output.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::Raid(
                RaidUpdate::Invited { .. } | RaidUpdate::Accepting { .. }
            ))
        )));
    }
}

/// Which kind of command this is. A new command is a compile error here
/// until it has a number, and then a test failure until the list below
/// has one of it, so no command can go without an owner unnoticed.
#[allow(clippy::too_many_lines, reason = "one number for each kind of command")]
fn kind(command: &ClientCommand) -> usize {
    match command {
        // The world server's, before any zone session.
        ClientCommand::SelectCharacter { .. } => 0,
        ClientCommand::ChooseServerFilters { .. } => 113,
        ClientCommand::Setting(Stamped {
            command: SettingCommand::ServerFilters { .. },
            ..
        }) => 114,
        ClientCommand::DeleteCharacter(_) => 75,
        ClientCommand::CreateCharacter { .. } | ClientCommand::GenerateName { .. } => 1,
        ClientCommand::Spellbook(Stamped {
            command: SpellbookCommand::Swap { .. },
            ..
        }) => 2,
        ClientCommand::Inventory(Stamped {
            command: InventoryCommand::Use(_),
            ..
        }) => 3,
        ClientCommand::Door(Stamped {
            command: DoorCommand::Click { .. },
            ..
        }) => 4,
        ClientCommand::Item(Stamped {
            command: ItemCommand::PickUp { .. },
            ..
        }) => 5,
        ClientCommand::Zoning(Stamped {
            command: ZoningCommand::CrossLine { .. },
            ..
        }) => 6,
        ClientCommand::Zoning(Stamped {
            command: ZoningCommand::FinishLocalPad { .. },
            ..
        }) => 151,
        ClientCommand::Zoning(Stamped {
            command: ZoningCommand::CheckUnderworld,
            ..
        }) => 160,
        ClientCommand::Spellbook(Stamped {
            command: SpellbookCommand::Scribe { .. },
            ..
        }) => 7,
        ClientCommand::Spellbook(Stamped {
            command: SpellbookCommand::Delete { .. },
            ..
        }) => 8,
        ClientCommand::Spellbook(Stamped {
            command: SpellbookCommand::Forget { .. },
            ..
        }) => 9,
        ClientCommand::Spellbook(Stamped {
            command: SpellbookCommand::Memorize { .. },
            ..
        }) => 10,
        ClientCommand::Spellbook(Stamped {
            command: SpellbookCommand::Poll,
            ..
        }) => 154,
        ClientCommand::Spellbook(Stamped {
            command: SpellbookCommand::Close,
            ..
        }) => 162,
        ClientCommand::Casting(Stamped {
            command: CastCommand::Spell { .. },
            ..
        }) => 11,
        ClientCommand::Casting(Stamped {
            command: CastCommand::KnightAbility { .. },
            ..
        }) => 87,
        ClientCommand::Casting(Stamped {
            command: CastCommand::Discipline { .. },
            ..
        }) => 88,
        ClientCommand::Buff(Stamped {
            command: BuffCommand::Cancel(_),
            ..
        }) => 81,
        ClientCommand::Combat(Stamped {
            command: CombatCommand::Ranged(_),
            ..
        }) => 82,
        ClientCommand::Casting(Stamped {
            command: CastCommand::StopSong,
            ..
        }) => 83,
        ClientCommand::Casting(Stamped {
            command: CastCommand::Stop,
            ..
        }) => 108,
        ClientCommand::Social(Stamped {
            command: SocialCommand::YellForHelp,
            ..
        }) => 109,
        ClientCommand::Social(Stamped {
            command: SocialCommand::Animate { .. },
            ..
        }) => 110,
        ClientCommand::Social(Stamped {
            command: SocialCommand::SocialEmote { .. },
            ..
        }) => 111,
        ClientCommand::Poison(Stamped {
            command: PoisonCommand::Apply { .. },
            ..
        }) => 112,
        ClientCommand::Chat(Stamped {
            command: ChatCommand::Channel { .. },
            ..
        }) => 121,
        ClientCommand::Setting(Stamped {
            command: SettingCommand::LookForGroup { .. },
            ..
        }) => 123,
        ClientCommand::Target(Stamped {
            command: TargetCommand::DepopLocalNpc { .. },
            ..
        }) => 84,
        ClientCommand::Posture(Stamped {
            command: PostureCommand::Set { .. },
            ..
        }) => 12,
        ClientCommand::Posture(Stamped {
            command: PostureCommand::FeignLanded { .. },
            ..
        }) => 104,
        ClientCommand::Vitals(Stamped {
            command: VitalsCommand::HitPoints { .. },
            ..
        }) => 155,
        ClientCommand::Inventory(Stamped {
            command: InventoryCommand::Move(_),
            ..
        }) => 13,
        ClientCommand::Inventory(Stamped {
            command: InventoryCommand::Destroy(_),
            ..
        }) => 80,
        ClientCommand::Inventory(Stamped {
            command: InventoryCommand::Drop(_),
            ..
        }) => 86,
        ClientCommand::SendChat(_) => 14,
        ClientCommand::Chat(Stamped {
            command: ChatCommand::InAdmission { .. },
            ..
        }) => 105,
        ClientCommand::Item(Stamped {
            command: ItemCommand::InspectLink { .. },
            ..
        }) => 15,
        ClientCommand::Combat(Stamped {
            command: CombatCommand::Consider { .. },
            ..
        }) => 16,
        ClientCommand::Leave(Stamped {
            command: LeaveCommand::Camp,
            ..
        }) => 17,
        ClientCommand::Leave(Stamped {
            command: LeaveCommand::CampKeepingSeat,
            ..
        }) => 161,
        ClientCommand::Looting(Stamped {
            command: LootCommand::Open { .. },
            ..
        }) => 18,
        ClientCommand::Looting(Stamped {
            command: LootCommand::Take { .. },
            ..
        }) => 19,
        ClientCommand::Looting(Stamped {
            command: LootCommand::End { .. },
            ..
        }) => 20,
        ClientCommand::Merchant(Stamped {
            command: MerchantCommand::Observed(_),
            ..
        }) => 188,
        ClientCommand::Food(Stamped {
            command: FoodCommand::ConsumeObserved { .. },
            ..
        }) => 189,
        ClientCommand::Merchant(Stamped {
            command: MerchantCommand::Shop { .. },
            ..
        }) => 21,
        ClientCommand::Merchant(Stamped {
            command: MerchantCommand::Buy { .. },
            ..
        }) => 22,
        ClientCommand::Merchant(Stamped {
            command: MerchantCommand::Sell { .. },
            ..
        }) => 23,
        ClientCommand::Posture(Stamped {
            command: PostureCommand::Jump { .. },
            ..
        }) => 24,
        ClientCommand::Combat(Stamped {
            command: CombatCommand::AutoAttack { .. },
            ..
        }) => 25,
        ClientCommand::Target(Stamped {
            command: TargetCommand::Select { .. },
            ..
        }) => 26,
        ClientCommand::Motion(Stamped {
            command: MotionCommand::Configure { .. },
            ..
        }) => 27,
        ClientCommand::Boat(_) => 106,
        ClientCommand::Zoning(Stamped {
            command: ZoningCommand::Arrival { .. },
            ..
        }) => 107,
        ClientCommand::Step(Stamped {
            command: StepCommand::Move(_),
            ..
        }) => 28,
        ClientCommand::Step(Stamped {
            command: StepCommand::Ground { .. },
            ..
        }) => 152,
        ClientCommand::Step(Stamped {
            command: StepCommand::Swim { .. },
            ..
        }) => 156,
        ClientCommand::Step(Stamped {
            command: StepCommand::Turn { .. },
            ..
        }) => 180,
        ClientCommand::Trade(Stamped {
            command: TradeCommand::Review { .. },
            ..
        }) => 190,
        ClientCommand::Trade(Stamped {
            command: TradeCommand::AcceptReviewed { .. },
            ..
        }) => 191,
        ClientCommand::Trade(Stamped {
            command: TradeCommand::OfferObserved(_),
            ..
        }) => 192,
        ClientCommand::Trade(Stamped {
            command: TradeCommand::Offer { .. },
            ..
        }) => 29,
        ClientCommand::Trade(Stamped {
            command: TradeCommand::SetPolicy { .. },
            ..
        }) => 157,
        ClientCommand::Trade(Stamped {
            command: TradeCommand::Accept,
            ..
        }) => 30,
        ClientCommand::Trade(Stamped {
            command: TradeCommand::Cancel,
            ..
        }) => 31,
        ClientCommand::Coins(Stamped {
            command: CoinCommand::Move { .. },
            ..
        }) => 32,
        ClientCommand::Coins(Stamped {
            command: CoinCommand::Destroy { .. },
            ..
        }) => 122,
        ClientCommand::Combat(Stamped {
            command: CombatCommand::Shield { .. },
            ..
        }) => 124,
        ClientCommand::Name(Stamped {
            command: NameCommand::RequestTitles,
            ..
        }) => 125,
        ClientCommand::Name(Stamped {
            command: NameCommand::SetTitle { .. },
            ..
        }) => 126,
        ClientCommand::Bazaar(Stamped {
            command: BazaarCommand::Search { .. },
            ..
        }) => 127,
        ClientCommand::Bazaar(Stamped {
            command: BazaarCommand::Welcome,
            ..
        }) => 128,
        ClientCommand::Task(Stamped {
            command: TaskCommand::Accept { .. },
            ..
        }) => 129,
        ClientCommand::Task(Stamped {
            command: TaskCommand::DeclineAll { .. },
            ..
        }) => 130,
        ClientCommand::Task(Stamped {
            command: TaskCommand::Cancel { .. },
            ..
        }) => 131,
        ClientCommand::Task(Stamped {
            command: TaskCommand::AskHistory { .. },
            ..
        }) => 132,
        ClientCommand::Task(Stamped {
            command: TaskCommand::ListTimers,
            ..
        }) => 133,
        ClientCommand::Advancement(Stamped {
            command: AdvancementCommand::Train { .. },
            ..
        }) => 134,
        ClientCommand::Advancement(Stamped {
            command: AdvancementCommand::Activate { .. },
            ..
        }) => 135,
        ClientCommand::Advancement(Stamped {
            command: AdvancementCommand::SetSplit { .. },
            ..
        }) => 136,
        ClientCommand::Bazaar(Stamped {
            command: BazaarCommand::Browse { .. },
            ..
        }) => 137,
        ClientCommand::Bazaar(Stamped {
            command: BazaarCommand::EndBrowse,
            ..
        }) => 138,
        ClientCommand::Bandolier(Stamped {
            command: BandolierCommand::Save { .. },
            ..
        }) => 139,
        ClientCommand::Bandolier(Stamped {
            command: BandolierCommand::Clear { .. },
            ..
        }) => 140,
        ClientCommand::Bandolier(Stamped {
            command: BandolierCommand::SetPotion { .. },
            ..
        }) => 141,
        ClientCommand::Bandolier(Stamped {
            command: BandolierCommand::ClearPotion { .. },
            ..
        }) => 142,
        ClientCommand::Bandolier(Stamped {
            command: BandolierCommand::Swap { .. },
            ..
        }) => 143,
        ClientCommand::Inventory(Stamped {
            command: InventoryCommand::UseBelt(_),
            ..
        }) => 144,
        ClientCommand::Casting(Stamped {
            command: CastCommand::AskDisciplineReuse,
            ..
        }) => 145,
        ClientCommand::Casting(Stamped {
            command: CastCommand::SetOptions { .. },
            ..
        }) => 181,
        ClientCommand::Social(Stamped {
            command: SocialCommand::ToggleStance { .. },
            ..
        }) => 146,
        ClientCommand::Social(Stamped {
            command: SocialCommand::Rewind,
            ..
        }) => 164,
        ClientCommand::Social(Stamped {
            command: SocialCommand::MoveLog,
            ..
        }) => 170,
        ClientCommand::Social(Stamped {
            command: SocialCommand::WebUpdate,
            ..
        }) => 171,
        ClientCommand::Social(Stamped {
            command: SocialCommand::SpellScribe,
            ..
        }) => 176,
        ClientCommand::Skill(Stamped {
            command: SkillCommand::Use { .. },
            ..
        }) => 33,
        ClientCommand::Food(Stamped {
            command: FoodCommand::Consume { .. },
            ..
        }) => 34,
        ClientCommand::Who(Stamped {
            command: WhoCommand::All { .. },
            ..
        }) => 35,
        ClientCommand::Corpse(Stamped {
            command: CorpseCommand::Consent { .. },
            ..
        }) => 36,
        ClientCommand::Corpse(Stamped {
            command: CorpseCommand::SetAutoConsent { .. },
            ..
        }) => 158,
        ClientCommand::Purchase(_) => 159,
        ClientCommand::Corpse(Stamped {
            command: CorpseCommand::Summon { .. },
            ..
        }) => 37,
        ClientCommand::Corpse(Stamped {
            command: CorpseCommand::Drag { .. },
            ..
        }) => 38,
        ClientCommand::Corpse(Stamped {
            command: CorpseCommand::Drop { .. },
            ..
        }) => 39,
        ClientCommand::Pet(_) => 40,
        ClientCommand::Food(Stamped {
            command: FoodCommand::AutoEat { .. },
            ..
        }) => 41,
        ClientCommand::Poison(Stamped {
            command: PoisonCommand::Wait { .. },
            ..
        }) => 147,
        ClientCommand::Setting(Stamped {
            command: SettingCommand::ListPolls { .. },
            ..
        }) => 187,
        ClientCommand::ItemList(Stamped { command, .. }) => match command {
            eq_network_game::item_list::ItemListCommand::Status => 76,
            eq_network_game::item_list::ItemListCommand::Join { .. } => 184,
            eq_network_game::item_list::ItemListCommand::Answer { .. } => 185,
            eq_network_game::item_list::ItemListCommand::Confirm { .. } => 186,
        },
        ClientCommand::Motion(Stamped {
            command: MotionCommand::Options { .. },
            ..
        }) => 77,
        ClientCommand::Spellbook(Stamped {
            command: SpellbookCommand::Meditate { .. },
            ..
        }) => 183,
        ClientCommand::Spellbook(Stamped {
            command: SpellbookCommand::SetOptions { .. },
            ..
        }) => 78,
        ClientCommand::Leave(Stamped {
            command: LeaveCommand::AtOnce,
            ..
        }) => 79,
        ClientCommand::Skill(Stamped {
            command: SkillCommand::Train { .. },
            ..
        }) => 42,
        ClientCommand::Answer(Stamped {
            command: AnswerCommand::Resurrection { .. },
            ..
        }) => 43,
        ClientCommand::Item(Stamped {
            command: ItemCommand::Read { .. },
            ..
        }) => 44,
        ClientCommand::Container(Stamped {
            command: ContainerCommand::Combine { .. },
            ..
        }) => 45,
        ClientCommand::Container(Stamped {
            command: ContainerCommand::Open { .. },
            ..
        }) => 46,
        ClientCommand::Container(Stamped {
            command: ContainerCommand::Close { .. },
            ..
        }) => 47,
        ClientCommand::Group(Stamped {
            command: GroupCommand::Invite { .. },
            ..
        }) => 48,
        ClientCommand::Group(Stamped {
            command: GroupCommand::Follow { .. },
            ..
        }) => 49,
        ClientCommand::Group(Stamped {
            command: GroupCommand::Decline { .. },
            ..
        }) => 50,
        ClientCommand::Group(Stamped {
            command: GroupCommand::Disband,
            ..
        }) => 51,
        ClientCommand::Listing(Stamped {
            command: ListingCommand::ToggleAway,
            ..
        }) => 52,
        ClientCommand::Listing(Stamped {
            command: ListingCommand::ToggleAnonymous,
            ..
        }) => 53,
        ClientCommand::Listing(Stamped {
            command: ListingCommand::ToggleRoleplay,
            ..
        }) => 54,
        ClientCommand::Social(Stamped {
            command: SocialCommand::Random { .. },
            ..
        }) => 55,
        ClientCommand::Social(Stamped {
            command: SocialCommand::Emote { .. },
            ..
        }) => 56,
        ClientCommand::Social(Stamped {
            command: SocialCommand::Assist { .. },
            ..
        }) => 57,
        ClientCommand::Raid(stamped) => {
            use eq_network_game::raid::RaidCommand;
            match stamped.command {
                RaidCommand::Invite { .. } => 58,
                RaidCommand::Accept => 59,
                RaidCommand::Decline => 60,
                RaidCommand::Leave => 61,
                RaidCommand::Lock { .. } => 62,
                RaidCommand::Move { .. } => 63,
                RaidCommand::MakeLeader { .. } => 64,
                RaidCommand::Remove { .. } => 65,
                RaidCommand::SetLootType { .. } => 172,
                RaidCommand::SetLooter { .. } => 173,
                RaidCommand::SetMotd { .. } => 174,
                RaidCommand::SetNote { .. } => 175,
                RaidCommand::FindPc { .. } => 179,
                RaidCommand::Delegate {
                    role: eq_network_game::raid::delegation::Role::MainAssist,
                    ..
                } => 177,
                RaidCommand::Delegate {
                    role: eq_network_game::raid::delegation::Role::MarkNpc,
                    ..
                } => 178,
            }
        }
        ClientCommand::Hazard(Stamped {
            command: HazardCommand::Environmental { .. },
            ..
        }) => 66,
        ClientCommand::Vitals(Stamped {
            command: VitalsCommand::BledOut,
            ..
        }) => 67,
        ClientCommand::Consent(Stamped {
            command: ConsentCommand::Sacrifice { .. },
            ..
        }) => 68,
        ClientCommand::Consent(Stamped {
            command: ConsentCommand::Translocate { .. },
            ..
        }) => 69,
        ClientCommand::Duel(Stamped {
            command: DuelCommand::Answer { .. },
            ..
        }) => 115,
        ClientCommand::Report(Stamped {
            command: ReportCommand::Petition { .. },
            ..
        }) => 117,
        ClientCommand::Report(Stamped {
            command: ReportCommand::Bug { .. },
            ..
        }) => 118,
        ClientCommand::Report(Stamped {
            command: ReportCommand::Feedback { .. },
            ..
        }) => 119,
        ClientCommand::Report(Stamped {
            command: ReportCommand::ViewPetition,
            ..
        }) => 165,
        ClientCommand::Report(Stamped {
            command: ReportCommand::DeletePetition,
            ..
        }) => 166,
        ClientCommand::Duel(Stamped {
            command: DuelCommand::Challenge { .. },
            ..
        }) => 120,
        ClientCommand::Duel(Stamped {
            command: DuelCommand::Decline,
            ..
        }) => 148,
        // The login server's, before the world.
        ClientCommand::SelectServer { .. } => 70,
        ClientCommand::Buff(Stamped {
            command: BuffCommand::DropInvisibility { .. },
            ..
        }) => 71,
        ClientCommand::Motion(Stamped {
            command: MotionCommand::SpeedInputs { .. },
            ..
        }) => 72,
        ClientCommand::Setting(Stamped {
            command: SettingCommand::ShowHelm { .. },
            ..
        }) => 73,
        ClientCommand::Setting(Stamped {
            command: SettingCommand::TellArmor { .. },
            ..
        }) => 182,
        ClientCommand::Motion(Stamped {
            command: MotionCommand::ClimbReach { .. },
            ..
        }) => 74,
        ClientCommand::Motion(Stamped {
            command: MotionCommand::AtRest { .. },
            ..
        }) => 193,
        ClientCommand::Motion(Stamped {
            command: MotionCommand::PacketSnapshot { .. },
            ..
        }) => 153,
        ClientCommand::Door(Stamped {
            command: DoorCommand::Radii { .. },
            ..
        }) => 150,
        ClientCommand::Hazard(Stamped {
            command: HazardCommand::Liquid { .. },
            ..
        }) => 85,
        ClientCommand::Answer(Stamped {
            command: AnswerCommand::Popup { .. },
            ..
        }) => 89,
        ClientCommand::Inspect(Stamped {
            command: InspectCommand::Player { .. },
            ..
        }) => 90,
        ClientCommand::Inspect(Stamped {
            command: InspectCommand::Spawn { .. },
            ..
        }) => 149,
        ClientCommand::Who(Stamped {
            command: WhoCommand::Friends { .. },
            ..
        }) => 92,
        ClientCommand::Skill(Stamped {
            command: SkillCommand::Track { .. },
            ..
        }) => 103,
        ClientCommand::Coins(Stamped {
            command: CoinCommand::Change,
            ..
        }) => 93,
        ClientCommand::Coins(Stamped {
            command: CoinCommand::Split { .. },
            ..
        }) => 94,
        ClientCommand::Coins(Stamped {
            command: CoinCommand::SetAutoSplit { .. },
            ..
        }) => 95,
        ClientCommand::Guild(Stamped {
            command: GuildCommand::RequestMotd,
            ..
        }) => 96,
        ClientCommand::Guild(Stamped {
            command: GuildCommand::AnswerInvite { .. },
            ..
        }) => 97,
        ClientCommand::Guild(Stamped {
            command: GuildCommand::Invite { .. },
            ..
        }) => 98,
        ClientCommand::Guild(Stamped {
            command: GuildCommand::Remove { .. },
            ..
        }) => 99,
        ClientCommand::Guild(Stamped {
            command: GuildCommand::SetMotd { .. },
            ..
        }) => 100,
        ClientCommand::Guild(Stamped {
            command: GuildCommand::MakeLeader { .. },
            ..
        }) => 101,
        ClientCommand::Guild(Stamped {
            command: GuildCommand::SetPublicNote { .. },
            ..
        }) => 163,
        ClientCommand::Guild(Stamped {
            command: GuildCommand::Demote { .. },
            ..
        }) => 102,
        ClientCommand::Guild(Stamped {
            command: GuildCommand::DeclareWar { .. },
            ..
        }) => 167,
        ClientCommand::Guild(Stamped {
            command: GuildCommand::MakePeace { .. },
            ..
        }) => 168,
        ClientCommand::Guild(Stamped {
            command: GuildCommand::Disband,
            ..
        }) => 169,
        ClientCommand::Inspect(Stamped {
            command: InspectCommand::SetNote { .. },
            ..
        }) => 91,
        ClientCommand::Name(Stamped {
            command: NameCommand::SetSurname { .. },
            ..
        }) => 116,
    }
}

/// One of every command a zone session takes.
#[allow(
    clippy::too_many_lines,
    reason = "one literal for each kind of command"
)]
pub(super) fn zone_commands() -> Vec<ClientCommand> {
    use eq_network_game::raid::RaidCommand;
    let (session_id, created) = (1, Instant::now());
    let stamp = eq_network_game::stamp::Stamp {
        session_id,
        created,
    };
    let raid = |command| ClientCommand::Raid(stamp.on(command));
    let position = crate::world::Position::default();
    let inventory = super::super::combat::test_ranged_inventory(
        eq_network_game::combat::ranged::RangedKind::Archery,
    );
    let mut note = super::super::feature::testing::item(23);
    note.book = Some(eq_network_game::books::Book {
        kind: 0,
        file: "SyntheticText".into(),
    });
    let mut reading_inventory = eq_network_game::inventory::Inventory::default();
    reading_inventory.apply(eq_network_game::inventory::InventoryUpdate::Snapshot(vec![
        note,
    ]));
    let mut swimmer =
        eq_network_game::movement::MotionSession::new(session_id, 7, position, created)
            .unwrap()
            .with_swimming(true)
            .with_heading_snapshots(true);
    swimmer
        .calibrate(
            eq_network_game::movement::MotionCalibration {
                units_per_second: 7.,
                velocity_scale: 1.,
                animation: 1,
                backward: None,
                walk: None,
                strafe: None,
                diagonal: eq_network_game::movement::DiagonalRates::default(),
                swim_backward_units_per_second: Some(0.),
                swim: None,
            },
            created,
        )
        .unwrap();
    let controls = eq_network_game::movement::SwimControls::new(
        swimmer.swim_basis().unwrap(),
        vec![eq_network_game::movement::SwimControl::new(
            Duration::from_millis(100),
            0.,
            eq_network_game::movement::water::WetKind::Normal,
            eq_network_game::movement::SwimInput::Idle,
        )
        .unwrap()],
    )
    .unwrap();
    vec![
        ClientCommand::Step(
            Stamp {
                session_id,
                created,
            }
            .on(MovementRequest::new(MovementMode::Swim, position))
            .map(|request| StepCommand::Swim {
                request,
                controls: Box::new(controls),
            }),
        ),
        ClientCommand::Casting(
            Stamp {
                session_id,
                created,
            }
            .on(CastCommand::StopSong),
        ),
        ClientCommand::Casting(
            Stamp {
                session_id,
                created,
            }
            .on(CastCommand::Stop),
        ),
        ClientCommand::Social(
            Stamp {
                session_id,
                created,
            }
            .on(SocialCommand::YellForHelp),
        ),
        ClientCommand::Report(
            Stamp {
                session_id,
                created,
            }
            .on(ReportCommand::Petition {
                text: "A synthetic petition.".into(),
            }),
        ),
        ClientCommand::Report(
            Stamp {
                session_id,
                created,
            }
            .on(ReportCommand::Bug {
                report: eq_network_game::reports::BugReport {
                    category: eq_network_game::reports::BugCategory::Other,
                    text: "A synthetic report.".into(),
                    place: None,
                    target: None,
                    repeatable: false,
                    crash: false,
                    character_flags: false,
                },
            }),
        ),
        ClientCommand::Report(
            Stamp {
                session_id,
                created,
            }
            .on(ReportCommand::Feedback {
                text: "Synthetic feedback.".into(),
                place: None,
            }),
        ),
        ClientCommand::Report(
            Stamp {
                session_id,
                created,
            }
            .on(ReportCommand::ViewPetition),
        ),
        ClientCommand::Report(
            Stamp {
                session_id,
                created,
            }
            .on(ReportCommand::DeletePetition),
        ),
        ClientCommand::Combat(
            Stamp {
                session_id,
                created,
            }
            .on(CombatCommand::Ranged(
                eq_network_game::combat::ranged::RangedAttack {
                    target: eq_network_game::targets::TargetState::default(),
                    loadout: eq_network_game::combat::ranged::RangedLoadout::current(&inventory)
                        .unwrap(),
                },
            )),
        ),
        ClientCommand::Buff(
            Stamp {
                session_id,
                created,
            }
            .on(BuffCommand::Cancel(
                eq_network_game::buffs::cancel::Request {
                    revision: 1,
                    slot: 3,
                    spell_id: 42,
                    beneficial: Some(true),
                    cancellable: Some(true),
                    placement: eq_network_game::buffs::cancel::Placement::Received,
                },
            )),
        ),
        ClientCommand::Spellbook(
            Stamp {
                session_id,
                created,
            }
            .on(SpellbookCommand::Swap {
                from: 0,
                to: 1,
                from_spell: 202,
                to_spell: None,
            }),
        ),
        ClientCommand::Inventory(
            Stamp {
                session_id,
                created,
            }
            .on(InventoryCommand::Use(ItemUse {
                installed_class_spell: None,
                request_id: 1,
                revision: 1,
                slot: InventorySlot(22),
                target_id: 7,
            })),
        ),
        ClientCommand::Boat(
            Stamp {
                session_id,
                created,
            }
            .on(BoatCommand::Control {
                request: eq_network_game::boats::Request::Release,
            }),
        ),
        ClientCommand::Zoning(
            Stamp {
                session_id,
                created,
            }
            .on(ZoningCommand::CheckUnderworld),
        ),
        ClientCommand::Zoning(
            Stamp {
                session_id,
                created,
            }
            .on(ZoningCommand::Arrival { position: None }),
        ),
        ClientCommand::Door(
            Stamp {
                session_id,
                created,
            }
            .on(DoorCommand::Click {
                door_id: 1,
                point: None,
            }),
        ),
        ClientCommand::Item(
            Stamp {
                session_id,
                created,
            }
            .on(ItemCommand::PickUp { drop_id: 1 }),
        ),
        ClientCommand::Zoning(
            Stamp {
                session_id,
                created,
            }
            .on(ZoningCommand::CrossLine {
                destination: eq_network_game::zoning::ZoneLineDestination::Reference(1),
                position,
            }),
        ),
        ClientCommand::Zoning(
            Stamp {
                session_id,
                created,
            }
            .on(ZoningCommand::FinishLocalPad {
                revision: 1,
                step: eq_network_game::zoning::PadArrivalStep {
                    floor: None,
                    stand_height: 3.75,
                    vertical_speed: 0.0,
                },
            }),
        ),
        ClientCommand::Spellbook(
            Stamp {
                session_id,
                created,
            }
            .on(SpellbookCommand::Scribe {
                revision: 1,
                slot: 0,
                spell_id: 202,
            }),
        ),
        ClientCommand::Spellbook(
            Stamp {
                session_id,
                created,
            }
            .on(SpellbookCommand::Delete {
                slot: 0,
                spell_id: 202,
            }),
        ),
        ClientCommand::Spellbook(
            Stamp {
                session_id,
                created,
            }
            .on(SpellbookCommand::Forget {
                gem: 0,
                spell_id: 202,
            }),
        ),
        ClientCommand::Spellbook(
            Stamp {
                session_id,
                created,
            }
            .on(SpellbookCommand::Memorize {
                preparation: None,
                gem: 0,
                spell_id: 202,
            }),
        ),
        ClientCommand::Spellbook(
            Stamp {
                session_id,
                created,
            }
            .on(SpellbookCommand::Poll),
        ),
        ClientCommand::Spellbook(stamp.on(SpellbookCommand::Close)),
        ClientCommand::Casting(
            Stamp {
                session_id,
                created,
            }
            .on(CastCommand::Discipline {
                request_id: 1,
                spell_id: 4503,
                timer: 1,
                target_id: 7,
                timed_self: true,
            }),
        ),
        ClientCommand::Social(
            Stamp {
                session_id,
                created,
            }
            .on(SocialCommand::Animate { animation: 0x4d }),
        ),
        ClientCommand::Social(Stamp::now(session_id).on(SocialCommand::SocialEmote {
            text: " smiles.".into(),
        })),
        ClientCommand::Casting(
            Stamp {
                session_id,
                created,
            }
            .on(CastCommand::KnightAbility {
                request_id: 1,
                ability: eq_network_game::knights::KnightAbility::HarmTouch,
                target: eq_network_game::targets::TargetState {
                    revision: 1,
                    spawn_id: Some(7),
                    available: true,
                },
            }),
        ),
        ClientCommand::Casting(
            Stamp {
                session_id,
                created,
            }
            .on(CastCommand::Spell {
                request_id: 1,
                gem: 0,
                spell_id: 202,
                target_id: 7,
            }),
        ),
        ClientCommand::Posture(
            Stamp {
                session_id,
                created,
            }
            .on(PostureCommand::Set {
                spawn_id: 7,
                posture: eq_network_game::command::Posture::Sitting,
            }),
        ),
        ClientCommand::Posture(
            Stamp {
                session_id,
                created,
            }
            .on(PostureCommand::FeignLanded { spawn_id: 7 }),
        ),
        ClientCommand::Vitals(
            Stamp {
                session_id,
                created,
            }
            .on(VitalsCommand::HitPoints {
                basis: eq_network_game::control::HitPointBasis {
                    reported_current: 100,
                    reported_maximum: 100,
                    item_hit_points: 0,
                    inventory_revision: 0,
                    local_damage: 0,
                    local_base: None,
                    damage_floor: None,
                },
            }),
        ),
        ClientCommand::Inventory(
            Stamp {
                session_id,
                created,
            }
            .on(InventoryCommand::Move(InventoryMove {
                sequence: None,
                revision: 1,
                from: InventorySlot(22),
                to: InventorySlot(30),
                quantity: MoveQuantity::Whole,
            })),
        ),
        ClientCommand::Inventory(
            Stamp {
                session_id,
                created,
            }
            .on(InventoryCommand::Destroy(Box::new(
                eq_network_game::inventory::InventoryDestroy {
                    revision: 1,
                    item: super::super::feature::testing::item(30),
                },
            ))),
        ),
        ClientCommand::Inventory(
            Stamp {
                session_id,
                created,
            }
            .on(InventoryCommand::Drop(Box::new(
                eq_network_game::inventory::InventoryDrop {
                    own_id: 7,
                    revision: 1,
                    item: super::super::feature::testing::item(30),
                },
            ))),
        ),
        ClientCommand::SendChat(OutboundChat::Say("Hail".into())),
        ClientCommand::Chat(Stamp::now(session_id).on(ChatCommand::InAdmission {
            message: OutboundChat::Say("Hail".into()),
            tongue: eq_network_game::chat::Tongue::COMMON,
        })),
        ClientCommand::Target(
            Stamp {
                session_id,
                created,
            }
            .on(TargetCommand::DepopLocalNpc {
                target: eq_network_game::targets::TargetState::default(),
            }),
        ),
        ClientCommand::Item(Stamp::now(session_id).on(ItemCommand::InspectLink {
            link_body: String::new(),
        })),
        ClientCommand::Combat(
            Stamp {
                session_id,
                created,
            }
            .on(CombatCommand::Consider {
                own_id: 7,
                target_id: 8,
            }),
        ),
        ClientCommand::Leave(
            Stamp {
                session_id,
                created,
            }
            .on(LeaveCommand::Camp),
        ),
        ClientCommand::Leave(
            Stamp {
                session_id,
                created,
            }
            .on(LeaveCommand::CampKeepingSeat),
        ),
        ClientCommand::Vitals(
            Stamp {
                session_id,
                created,
            }
            .on(VitalsCommand::BledOut),
        ),
        ClientCommand::Looting(
            Stamp {
                session_id,
                created,
            }
            .on(LootCommand::Open { corpse_id: 8 }),
        ),
        ClientCommand::Looting(
            Stamp {
                session_id,
                created,
            }
            .on(LootCommand::Take {
                corpse_id: 8,
                own_id: 7,
                place: 0,
                auto: true,
            }),
        ),
        ClientCommand::Looting(Stamp::now(session_id).on(LootCommand::End { corpse_id: 8 })),
        ClientCommand::Merchant(
            Stamp {
                session_id,
                created,
            }
            .on(MerchantCommand::Shop {
                merchant_id: 9,
                own_id: 7,
                open: true,
            }),
        ),
        ClientCommand::Merchant(
            Stamp {
                session_id,
                created,
            }
            .on(MerchantCommand::Buy {
                merchant_id: 9,
                own_id: 7,
                slot: 0,
                quantity: 1,
            }),
        ),
        ClientCommand::Merchant(
            Stamp {
                session_id,
                created,
            }
            .on(MerchantCommand::Sell {
                merchant_id: 9,
                own_id: 7,
                slot: 22,
                quantity: 1,
            }),
        ),
        ClientCommand::Posture(
            Stamp {
                session_id,
                created,
            }
            .on(PostureCommand::Jump {
                posture: eq_network_game::command::JumpPosture::Keep,
            }),
        ),
        ClientCommand::Combat(
            Stamp {
                session_id,
                created,
            }
            .on(CombatCommand::AutoAttack { enabled: true }),
        ),
        ClientCommand::Target(Stamp::now(session_id).on(TargetCommand::Select {
            request_id: 1,
            spawn_id: None,
            expected_pet: None,
        })),
        ClientCommand::Motion(
            Stamp {
                session_id,
                created,
            }
            .on(MotionCommand::Configure {
                calibration: MotionCalibration {
                    swim_backward_units_per_second: None,
                    swim: None,
                    diagonal: DiagonalRates::default(),
                    units_per_second: 6.0,
                    velocity_scale: 0.05,
                    animation: 12,
                    backward: None,
                    walk: None,
                    strafe: None,
                },
            }),
        ),
        ClientCommand::Motion(Stamp::now(session_id).on(MotionCommand::SpeedInputs {
            revision: 1,
            report_id: 1,
            state: eq_network_game::movement::SpeedInputState::Ready(
                eq_network_game::movement::SpeedInputs {
                    eqmac_fatigue: None,
                    rate: 0,
                    weight: 0,
                    capacity: 100,
                },
            ),
        })),
        ClientCommand::Step(
            Stamp {
                session_id,
                created,
            }
            .on(StepCommand::Move(MovementRequest {
                mode: MovementMode::Forward,
                heading: eq_network_game::movement::HeadingUpdate::Rate,
                position,
                support: None,
                vertical_speed: None,
                history: None,
                asked: true,
                deflected: false,
            })),
        ),
        ClientCommand::Step(
            Stamp {
                session_id,
                created,
            }
            .on(MovementRequest::new(MovementMode::Forward, position))
            .map(|request| StepCommand::Ground {
                request,
                state: eq_network_game::movement::GroundState::new([0.0; 2], false).unwrap(),
            }),
        ),
        ClientCommand::Step(
            Stamp {
                session_id,
                created,
            }
            .on(StepCommand::Turn {
                heading: position.heading,
                update: eq_network_game::movement::HeadingUpdate::Rate,
            }),
        ),
        ClientCommand::Trade(Stamp::now(session_id).on(TradeCommand::SetPolicy {
            policy: eq_network_game::exchange::PlayerTrade::PartyOnly,
        })),
        ClientCommand::Trade(
            Stamp {
                session_id,
                created,
            }
            .on(TradeCommand::Offer { with_id: 9 }),
        ),
        ClientCommand::Trade(
            Stamp {
                session_id,
                created,
            }
            .on(TradeCommand::Accept),
        ),
        ClientCommand::Trade(stamp.on(TradeCommand::Review { with_id: 9 })),
        ClientCommand::Trade(stamp.on(TradeCommand::AcceptReviewed {
            with_id: 9,
            review_id: 1,
        })),
        ClientCommand::Trade(stamp.on(TradeCommand::OfferObserved(
            eq_network_game::exchange::ObservedOffer {
                with_id: 9,
                partner: eq_network_game::exchange::Partner::Npc,
                name: "Example".into(),
                worker_revision: 1,
                cursor: None,
                coins: eq_network_game::world::Coins::from_copper(5),
            },
        ))),
        ClientCommand::Trade(Stamp::now(session_id).on(TradeCommand::Cancel)),
        ClientCommand::Coins(
            Stamp {
                session_id,
                created,
            }
            .on(CoinCommand::Move {
                transfer: eq_network_game::money::CoinTransfer {
                    from: eq_network_game::money::CoinPlace::Purse,
                    to: eq_network_game::money::CoinPlace::Cursor,
                    coin: eq_network_game::money::Coin::Gold,
                    into: eq_network_game::money::Coin::Gold,
                    amount: 2,
                },
            }),
        ),
        ClientCommand::Coins(
            Stamp {
                session_id,
                created,
            }
            .on(CoinCommand::Destroy {
                destroy: eq_network_game::money::CoinDestroy {
                    coin: eq_network_game::money::Coin::Gold,
                    amount: 2,
                },
            }),
        ),
        ClientCommand::Combat(
            Stamp {
                session_id,
                created,
            }
            .on(CombatCommand::Shield { spawn_id: 9 }),
        ),
        ClientCommand::Casting(
            Stamp {
                session_id,
                created,
            }
            .on(CastCommand::AskDisciplineReuse),
        ),
        ClientCommand::Casting(
            Stamp {
                session_id,
                created,
            }
            .on(CastCommand::SetOptions {
                request_id: 1,
                act_while_casting: false,
            }),
        ),
        ClientCommand::Social(
            Stamp {
                session_id,
                created,
            }
            .on(SocialCommand::ToggleStance {
                stance: eq_network_game::appearance::Stance::Sheathed,
            }),
        ),
        ClientCommand::Social(
            Stamp {
                session_id,
                created,
            }
            .on(SocialCommand::Rewind),
        ),
        ClientCommand::Social(Stamp::now(session_id).on(SocialCommand::MoveLog)),
        ClientCommand::Social(Stamp::now(session_id).on(SocialCommand::WebUpdate)),
        ClientCommand::Social(Stamp::now(session_id).on(SocialCommand::SpellScribe)),
        ClientCommand::Task(
            Stamp {
                session_id,
                created,
            }
            .on(TaskCommand::Accept {
                generation: 1,
                task_id: 9,
            }),
        ),
        ClientCommand::Task(Stamp::now(session_id).on(TaskCommand::DeclineAll { generation: 1 })),
        ClientCommand::Task(
            Stamp {
                session_id,
                created,
            }
            .on(TaskCommand::Cancel {
                generation: 1,
                at: eq_network_game::tasks::TaskSlot {
                    kind: eq_network_game::tasks::TaskKind::Quest,
                    slot: 0,
                },
            }),
        ),
        ClientCommand::Task(
            Stamp {
                session_id,
                created,
            }
            .on(TaskCommand::AskHistory { index: 0 }),
        ),
        ClientCommand::Task(
            Stamp {
                session_id,
                created,
            }
            .on(TaskCommand::ListTimers),
        ),
        ClientCommand::Skill(
            Stamp {
                session_id,
                created,
            }
            .on(SkillCommand::Use {
                in_liquid: false,
                target: None,
                ability: eq_network_game::abilities::Ability::Kick,
            }),
        ),
        ClientCommand::Food(
            Stamp {
                session_id,
                created,
            }
            .on(FoodCommand::Consume {
                slot: InventorySlot(22),
            }),
        ),
        ClientCommand::Poison(
            Stamp {
                session_id,
                created,
            }
            .on(PoisonCommand::Apply {
                slot: InventorySlot(23),
            }),
        ),
        ClientCommand::Chat(
            Stamp {
                session_id,
                created,
            }
            .on(ChatCommand::Channel {
                text: "/list".into(),
            }),
        ),
        ClientCommand::ItemList(
            Stamp::now(session_id).on(eq_network_game::item_list::ItemListCommand::Status),
        ),
        ClientCommand::Setting(
            Stamp::now(session_id).on(SettingCommand::ListPolls { enabled: false }),
        ),
        ClientCommand::ItemList(Stamp::now(session_id).on(
            eq_network_game::item_list::ItemListCommand::Join {
                prompt_id: 1,
                accept: true,
            },
        )),
        ClientCommand::ItemList(Stamp::now(session_id).on(
            eq_network_game::item_list::ItemListCommand::Answer {
                prompt_id: 2,
                number: 4321,
            },
        )),
        ClientCommand::ItemList(
            Stamp::now(session_id)
                .on(eq_network_game::item_list::ItemListCommand::Confirm { prompt_id: 2 }),
        ),
        ClientCommand::Setting(Stamp::now(session_id).on(SettingCommand::ServerFilters {
            filters: eq_network_game::filters::ServerFilters::default(),
        })),
        ClientCommand::Motion(
            Stamp {
                session_id,
                created,
            }
            .on(MotionCommand::Options {
                request_id: 1,
                options: eq_network_game::movement::MovementOptions::default(),
            }),
        ),
        ClientCommand::Spellbook(stamp.on(SpellbookCommand::Meditate {
            request_id: 1,
            enabled: true,
        })),
        ClientCommand::Spellbook(Stamp::now(session_id).on(SpellbookCommand::SetOptions {
            request_id: 1,
            memorize_without_sitting: false,
        })),
        ClientCommand::Leave(
            Stamp {
                session_id,
                created,
            }
            .on(LeaveCommand::AtOnce),
        ),
        ClientCommand::Food(Stamp::now(session_id).on(FoodCommand::AutoEat {
            auto_eat: eq_network_game::food::AutoEat::Anything,
        })),
        ClientCommand::Poison(Stamp::now(session_id).on(PoisonCommand::Wait {
            total_ms: Some(5000),
        })),
        ClientCommand::Who(Stamp::now(session_id).on(WhoCommand::All {
            filter: eq_network_game::who::WhoFilter::default(),
        })),
        ClientCommand::Corpse(Stamp::now(session_id).on(CorpseCommand::SetAutoConsent {
            audience: eq_network_game::corpses::ConsentAudience::Group,
            enabled: true,
        })),
        ClientCommand::Purchase(Stamp::now(session_id).on(PurchaseCommand::Points {
            action: eq_network_game::purchases::Action::OpenAdventure { merchant: 4 },
        })),
        ClientCommand::Corpse(Stamp::now(session_id).on(CorpseCommand::Consent {
            name: "Helper".into(),
            given: true,
        })),
        ClientCommand::Corpse(Stamp::now(session_id).on(CorpseCommand::Summon { spawn_id: 4 })),
        ClientCommand::Corpse(Stamp::now(session_id).on(CorpseCommand::Drag { spawn_id: 4 })),
        ClientCommand::Corpse(Stamp::now(session_id).on(CorpseCommand::Drop { spawn_id: None })),
        ClientCommand::Pet(
            Stamp {
                session_id,
                created,
            }
            .on(PetRequest::Order {
                command: eq_network_game::pets::PetCommand::Follow,
                pet: None,
                target: None,
            }),
        ),
        ClientCommand::Skill(
            Stamp {
                session_id,
                created,
            }
            .on(SkillCommand::Train {
                request: eq_network_game::training::TrainingRequest::End,
            }),
        ),
        ClientCommand::Answer(Stamp::now(session_id).on(AnswerCommand::Resurrection {
            offer_id: eq_network_game::confirmations::ConsentId {
                session_id,
                kind: eq_network_game::confirmations::ConsentKind::Resurrection,
                sequence: 1,
            },
            accept: true,
        })),
        ClientCommand::Consent(Stamp::now(session_id).on(ConsentCommand::Sacrifice {
            offer_id: eq_network_game::confirmations::ConsentId {
                session_id,
                kind: eq_network_game::confirmations::ConsentKind::Sacrifice,
                sequence: 1,
            },
            accept: false,
        })),
        ClientCommand::Consent(Stamp::now(session_id).on(ConsentCommand::Translocate {
            offer_id: eq_network_game::confirmations::ConsentId {
                session_id,
                kind: eq_network_game::confirmations::ConsentKind::Translocate,
                sequence: 1,
            },
            accept: true,
        })),
        ClientCommand::Duel(Stamp::now(session_id).on(DuelCommand::Answer {
            offer_id: eq_network_game::confirmations::ConsentId {
                session_id,
                kind: eq_network_game::confirmations::ConsentKind::Duel,
                sequence: 1,
            },
            accept: true,
        })),
        ClientCommand::Duel(
            Stamp {
                session_id,
                created: Instant::now(),
            }
            .on(DuelCommand::Challenge { target: 2 }),
        ),
        ClientCommand::Duel(
            Stamp {
                session_id,
                created: Instant::now(),
            }
            .on(DuelCommand::Decline),
        ),
        ClientCommand::Buff(Stamp::now(session_id).on(BuffCommand::DropInvisibility {
            steps: vec![eq_network_game::buffs::InvisibilityStep::State(0)],
        })),
        ClientCommand::Group(Stamp::now(session_id).on(GroupCommand::Invite {
            name: "Friend".into(),
        })),
        ClientCommand::Group(Stamp::now(session_id).on(GroupCommand::Follow {
            inviter: "Leader".into(),
            invitation_id: eq_network_game::group::InvitationId::new(1),
        })),
        ClientCommand::Group(Stamp::now(session_id).on(GroupCommand::Decline {
            inviter: "Leader".into(),
            invitation_id: eq_network_game::group::InvitationId::new(1),
        })),
        ClientCommand::Group(Stamp::now(session_id).on(GroupCommand::Disband)),
        ClientCommand::Listing(Stamp::now(session_id).on(ListingCommand::ToggleAway)),
        ClientCommand::Setting(
            Stamp::now(session_id).on(SettingCommand::LookForGroup { on: None }),
        ),
        ClientCommand::Listing(Stamp::now(session_id).on(ListingCommand::ToggleAnonymous)),
        ClientCommand::Listing(Stamp::now(session_id).on(ListingCommand::ToggleRoleplay)),
        ClientCommand::Setting(Stamp::now(session_id).on(SettingCommand::ShowHelm { show: true })),
        ClientCommand::Setting(Stamp::now(session_id).on(SettingCommand::TellArmor { on: true })),
        ClientCommand::Motion(Stamp::now(session_id).on(MotionCommand::AtRest { position })),
        ClientCommand::Motion(
            Stamp::now(session_id).on(MotionCommand::ClimbReach { per_step: 3.15 }),
        ),
        ClientCommand::Motion(
            Stamp::now(session_id).on(MotionCommand::PacketSnapshot { request_id: 1 }),
        ),
        ClientCommand::Door(Stamp::now(session_id).on(DoorCommand::Radii { radii: Vec::new() })),
        ClientCommand::Social(Stamp::now(session_id).on(SocialCommand::Random { low: 1, high: 6 })),
        ClientCommand::Name(Stamp::now(session_id).on(NameCommand::SetSurname {
            surname: "Exemplum".into(),
        })),
        ClientCommand::Name(Stamp::now(session_id).on(NameCommand::RequestTitles)),
        ClientCommand::Name(Stamp::now(session_id).on(NameCommand::SetTitle {
            title_id: 7,
            suffix: false,
        })),
        ClientCommand::Advancement(
            Stamp::now(session_id).on(AdvancementCommand::Train { rank_id: 9 }),
        ),
        ClientCommand::Advancement(Stamp::now(session_id).on(AdvancementCommand::Activate {
            rank_id: 9,
            target: Some(300),
        })),
        ClientCommand::Advancement(
            Stamp::now(session_id).on(AdvancementCommand::SetSplit { percentage: 50 }),
        ),
        ClientCommand::Bazaar(Stamp::now(session_id).on(BazaarCommand::Search {
            criteria: eq_network_game::bazaar::BazaarCriteria::default(),
        })),
        ClientCommand::Bazaar(Stamp::now(session_id).on(BazaarCommand::Welcome)),
        ClientCommand::Bazaar(Stamp::now(session_id).on(BazaarCommand::Browse { trader: 40 })),
        ClientCommand::Bazaar(Stamp::now(session_id).on(BazaarCommand::EndBrowse)),
        ClientCommand::Bandolier(Stamp::now(session_id).on(BandolierCommand::Save {
            set: 0,
            name: "Tank".into(),
        })),
        ClientCommand::Bandolier(Stamp::now(session_id).on(BandolierCommand::Clear { set: 0 })),
        ClientCommand::Bandolier(Stamp::now(session_id).on(BandolierCommand::Swap { set: 0 })),
        ClientCommand::Inventory(
            Stamp {
                session_id,
                created,
            }
            .on(InventoryCommand::UseBelt(
                eq_network_game::bandolier::BeltUse {
                    request_id: 1,
                    belt_slot: 0,
                    target_id: 7,
                    installed_class_spell: None,
                },
            )),
        ),
        ClientCommand::Bandolier(Stamp::now(session_id).on(BandolierCommand::SetPotion {
            slot: 0,
            item_id: 1,
        })),
        ClientCommand::Bandolier(
            Stamp::now(session_id).on(BandolierCommand::ClearPotion { slot: 0 }),
        ),
        ClientCommand::Social(Stamp::now(session_id).on(SocialCommand::Emote {
            text: "waves.".into(),
        })),
        ClientCommand::Social(Stamp::now(session_id).on(SocialCommand::Assist { spawn_id: 300 })),
        raid(RaidCommand::Invite {
            name: "Friend".into(),
        }),
        raid(RaidCommand::Accept),
        raid(RaidCommand::Decline),
        raid(RaidCommand::Leave),
        raid(RaidCommand::Lock { locked: true }),
        raid(RaidCommand::Move {
            name: "Friend".into(),
            group: Some(0),
        }),
        raid(RaidCommand::MakeLeader {
            name: "Friend".into(),
        }),
        raid(RaidCommand::Remove {
            name: "Friend".into(),
        }),
        raid(RaidCommand::Delegate {
            role: eq_network_game::raid::delegation::Role::MainAssist,
            name: "Friend".into(),
        }),
        raid(RaidCommand::Delegate {
            role: eq_network_game::raid::delegation::Role::MarkNpc,
            name: "Friend".into(),
        }),
        raid(RaidCommand::FindPc {
            name: "Friend".into(),
            spawn_id: 8,
        }),
        raid(RaidCommand::SetLootType {
            choice: eq_network_game::raid::LootType::Selected,
        }),
        raid(RaidCommand::SetLooter {
            name: "Friend".into(),
            allowed: true,
        }),
        raid(RaidCommand::SetMotd {
            text: "Meet at the bank".into(),
        }),
        raid(RaidCommand::SetNote {
            name: "Friend".into(),
            text: "Group healer".into(),
        }),
        ClientCommand::Item(
            Stamp {
                session_id,
                created,
            }
            .on(ItemCommand::Read {
                revision: reading_inventory.revision(),
                selection: Box::new(
                    eq_network_game::books::ReadSelection::capture(
                        &reading_inventory,
                        InventorySlot(23),
                    )
                    .unwrap(),
                ),
            }),
        ),
        ClientCommand::Container(
            Stamp {
                session_id,
                created,
            }
            .on(ContainerCommand::Combine {
                container: InventorySlot(23),
            }),
        ),
        ClientCommand::Container(
            Stamp {
                session_id,
                created,
            }
            .on(ContainerCommand::Open { drop_id: 9 }),
        ),
        ClientCommand::Container(
            Stamp {
                session_id,
                created,
            }
            .on(ContainerCommand::Close { drop_id: 5 }),
        ),
        ClientCommand::Hazard(Stamp::now(session_id).on(HazardCommand::Environmental {
            hazard: eq_network_game::hazards::Hazard::Falling,
            amount: 160,
            safe_fall: false,
        })),
        ClientCommand::Hazard(Stamp::now(session_id).on(HazardCommand::Liquid {
            hazard: eq_network_game::hazards::LiquidHazard::Drowning,
            amount: 13,
            observation: eq_network_game::hazards::LiquidObservation {
                revision: 0,
                position: eq_network_game::world::Position::default(),
                sampled_at: created,
            },
        })),
        ClientCommand::Answer(
            Stamp {
                session_id,
                created,
            }
            .on(AnswerCommand::Popup {
                serial: 1,
                action: eq_network_game::popups::PopupAction::Positive,
            }),
        ),
        ClientCommand::Inspect(
            Stamp {
                session_id,
                created,
            }
            .on(InspectCommand::Player {
                target: eq_network_game::targets::TargetState::default(),
            }),
        ),
        ClientCommand::Inspect(
            Stamp {
                session_id,
                created,
            }
            .on(InspectCommand::Spawn { spawn_id: 1 }),
        ),
        ClientCommand::Who(Stamp::now(session_id).on(WhoCommand::Friends {
            names: vec!["Friend".into()],
        })),
        ClientCommand::Skill(Stamp::now(session_id).on(SkillCommand::Track {
            action: eq_network_game::tracking::TrackAction::Stop,
        })),
        ClientCommand::Coins(Stamp::now(session_id).on(CoinCommand::Change)),
        ClientCommand::Coins(Stamp::now(session_id).on(CoinCommand::Split {
            coins: eq_network_game::world::Coins {
                platinum: 1,
                ..eq_network_game::world::Coins::default()
            },
        })),
        ClientCommand::Coins(Stamp::now(session_id).on(CoinCommand::SetAutoSplit { on: true })),
        ClientCommand::Guild(Stamp::now(session_id).on(GuildCommand::RequestMotd)),
        ClientCommand::Guild(Stamp::now(session_id).on(GuildCommand::AnswerInvite {
            inviter: "Friend".into(),
            answer: eq_network_game::guild::InviteAnswer::Accept,
        })),
        ClientCommand::Guild(Stamp::now(session_id).on(GuildCommand::Invite {
            name: "Friend".into(),
            officer: false,
        })),
        ClientCommand::Guild(Stamp::now(session_id).on(GuildCommand::Remove {
            name: "Friend".into(),
        })),
        ClientCommand::Guild(Stamp::now(session_id).on(GuildCommand::SetMotd {
            motd: "Hello".into(),
        })),
        ClientCommand::Guild(Stamp::now(session_id).on(GuildCommand::MakeLeader {
            name: "Friend".into(),
        })),
        ClientCommand::Guild(Stamp::now(session_id).on(GuildCommand::SetPublicNote {
            guild_id: 3,
            name: "Friend".into(),
            note: "New note".into(),
        })),
        ClientCommand::Guild(Stamp::now(session_id).on(GuildCommand::Demote {
            name: "Friend".into(),
        })),
        ClientCommand::Guild(Stamp::now(session_id).on(GuildCommand::DeclareWar {
            name: "Leader".into(),
            days: 3,
        })),
        ClientCommand::Guild(Stamp::now(session_id).on(GuildCommand::MakePeace {
            name: "Leader".into(),
        })),
        ClientCommand::Merchant(stamp.on(MerchantCommand::Observed(
            eq_network_game::merchant::ObservedTrade {
                merchant_id: 9,
                own_id: 7,
                worker_revision: 1,
                purse_copper: 1000,
                item_id: 42,
                quantity: 1,
                rate_bits: 1.0_f32.to_bits(),
                selection: eq_network_game::merchant::Selection::Buy {
                    slot: 3,
                    unit_copper: 25,
                },
            },
        ))),
        ClientCommand::Food(stamp.on(FoodCommand::ConsumeObserved {
            slot: eq_network_game::inventory::InventorySlot(22),
            item_id: 42,
            worker_revision: 1,
        })),
        ClientCommand::Guild(Stamp::now(session_id).on(GuildCommand::Disband)),
        ClientCommand::Inspect(Stamp::now(session_id).on(InspectCommand::SetNote { note: None })),
    ]
}

#[test]
fn the_list_has_one_of_every_command_a_zone_takes() {
    let commands = zone_commands();
    let kinds: std::collections::BTreeSet<_> = commands.iter().map(kind).collect();
    assert_eq!(kinds.len(), commands.len(), "one of each");
    assert_eq!(
        kinds,
        (0..KINDS)
            .filter(|kind| !BEFORE_ZONES.contains(kind))
            .collect()
    );
}

#[test]
fn every_titanium_server_takes_liquid_damage_and_the_mac_era_ones_do_not() {
    use super::super::feature::testing;
    use crate::client::{ClientConfig, ServerProtocol};
    use eq_network_game::hazards::{self, Hazard, LiquidHazard, LiquidObservation};
    use eq_network_game::world::Capability;

    for (protocol, local_only, taken) in [
        (ServerProtocol::Project1999, false, true),
        (ServerProtocol::EqEmu, false, true),
        (ServerProtocol::EqEmu, true, true),
        (ServerProtocol::Quarm, false, false),
        (ServerProtocol::Takp, false, false),
        (ServerProtocol::Quarm, true, false),
        (ServerProtocol::Takp, true, false),
    ] {
        let mut config = ClientConfig::new("Example", "Fixture", "Server", "Tester");
        config.protocol = protocol;
        config.local_only = local_only;
        let mut world = World::for_zone(5, &config);
        let player = testing::player(7);
        let position = player.position;
        *world.own_spawn = Some(7);
        world.body.own(7);
        world.body.place(position);
        world.player.admit(player.clone());
        *world.admitted.write(&OWNER) = Some(Instant::now());
        let setup = servers::Setup::new("Tester", config.auto_eat);
        let server = servers::server_type(protocol);
        let mut features = Features::from_setup(server, &setup);
        let capabilities = features.capabilities();
        assert_eq!(capabilities.contains(&Capability::Drowning), taken);
        assert_eq!(capabilities.contains(&Capability::LavaHeat), taken);
        assert_eq!(capabilities.contains(&Capability::ColdWater), taken);
        let outcome = testing::run_on(server.wire(), |out| -> Result<()> {
            out.log.send(ClientEvent::World(WorldEvent::Entered {
                capabilities,
                choices: Vec::new(),
                session_id: 5,
                zone: "example".to_owned(),
                player: Box::new(player),
                far_clip: None,
                server: eq_network_game::server_rules::Server::EqEmu,
                zone_id: 0,
            }))?;
            let commands = [LiquidHazard::Drowning, LiquidHazard::Lava].map(|hazard| {
                ClientCommand::Hazard(Stamp::now(5).on(HazardCommand::Liquid {
                    hazard,
                    amount: 13,
                    observation: LiquidObservation {
                        revision: 0,
                        position,
                        sampled_at: Instant::now(),
                    },
                }))
            });
            assert!(apply_commands_now(&commands, &mut features, &mut world, out, true)?.is_none());
            Ok(())
        });
        outcome.result.unwrap();
        let sent: Vec<_> = if taken {
            [Hazard::Drowning, Hazard::Lava]
                .into_iter()
                .flat_map(|hazard| {
                    [
                        hazards::titanium_damage(7, hazard, 13).unwrap(),
                        hazards::titanium_damage_record(7, hazard, 13).unwrap(),
                    ]
                })
                .collect()
        } else {
            Vec::new()
        };
        assert_eq!(outcome.sent, sent, "{protocol:?} local {local_only}");
        assert!(outcome.unreliable.is_empty(), "{protocol:?}");
    }
}

#[test]
fn liquid_ticks_follow_current_worker_inputs_and_completed_falls_survive_corrections() {
    use super::super::feature::testing;
    use crate::client::{ClientConfig, ServerProtocol};
    use eq_network_game::hazards::{Hazard, LiquidHazard, LiquidObservation};

    let mut config = ClientConfig::new("Example", "Fixture", "Local", "Tester");
    config.local_only = true;
    config.protocol = ServerProtocol::EqEmu;
    let mut world = World::for_zone(5, &config);
    let player = testing::player(7);
    let origin = player.position;
    *world.own_spawn = Some(7);
    world.body.own(7);
    world.body.place(origin);
    world.player.admit(player.clone());
    *world.admitted.write(&OWNER) = Some(Instant::now());
    let setup = servers::Setup::new("Tester", config.auto_eat);
    let mut features = Features::from_setup(servers::server_type(config.protocol), &setup);

    let outcome = testing::run(|out| -> Result<bool> {
        out.log.send(ClientEvent::World(WorldEvent::Entered {
            capabilities: features.capabilities(),
            choices: Vec::new(),
            session_id: 5,
            zone: "example".to_owned(),
            player: Box::new(player),
            far_clip: None,
            server: eq_network_game::server_rules::Server::EqEmu,
            zone_id: 0,
        }))?;
        let liquid = |hazard, revision, position, sampled_at| {
            ClientCommand::Hazard(Stamp::now(5).on(HazardCommand::Liquid {
                hazard,
                amount: 13,
                observation: LiquidObservation {
                    revision,
                    position,
                    sampled_at,
                },
            }))
        };
        let drown = LiquidHazard::Drowning;
        let lava = LiquidHazard::Lava;
        let first = liquid(drown, 0, origin, Instant::now());
        assert!(apply_commands_now(&[first], &mut features, &mut world, out, true)?.is_none());
        let corrected = eq_network_game::world::Position {
            z: origin.z + 25.0,
            ..origin
        };
        hear(
            vec![Message::Event(WorldEvent::Position {
                spawn_id: 7,
                position: corrected,
                velocity: [0.0; 3],
                forward: 0.0,
                turn: 0.0,
            })],
            &mut features,
            &mut world,
            out,
            true,
        )?;
        // Buff news supersedes samples even when their position is current.
        hear(
            vec![Message::Event(WorldEvent::BuffSnapshot(vec![Some(
                eq_network_game::buffs::Buff {
                    spell_id: 86,
                    caster_level: 20,
                    effect_type: 2,
                    bard_modifier: 10,
                    duration_ticks: 5,
                    counters: 0,
                    caster_id: 7,
                },
            )]))],
            &mut features,
            &mut world,
            out,
            true,
        )?;
        let now = Instant::now();
        let expired = now.checked_sub(Duration::from_secs(2));
        if let Some(expired) = expired {
            let tick = liquid(drown, 2, corrected, expired);
            assert!(apply_commands_now(&[tick], &mut features, &mut world, out, true)?.is_none());
        }
        let current = liquid(lava, 2, corrected, now);
        let commands = [
            liquid(drown, 0, origin, now),
            liquid(drown, 1, corrected, now),
            liquid(lava, 2, origin, now),
            current.clone(),
            current,
            ClientCommand::Hazard(Stamp::now(5).on(HazardCommand::Environmental {
                hazard: Hazard::Falling,
                amount: 160,
                safe_fall: false,
            })),
        ];
        assert!(apply_commands_now(&commands, &mut features, &mut world, out, true)?.is_none());
        Ok(expired.is_some())
    });
    assert_liquid_tick_outcome(outcome);
}

fn assert_liquid_tick_outcome(outcome: super::super::feature::testing::Outcome<Result<bool>>) {
    use eq_network_game::hazards::{self, Hazard};

    let expiry_covered = outcome.result.unwrap();
    assert_eq!(
        outcome.sent,
        [
            hazards::titanium_damage(7, Hazard::Drowning, 13).unwrap(),
            hazards::titanium_damage_record(7, Hazard::Drowning, 13).unwrap(),
            hazards::titanium_damage(7, Hazard::Lava, 13).unwrap(),
            hazards::titanium_damage_record(7, Hazard::Lava, 13).unwrap(),
            hazards::titanium_damage(7, Hazard::Falling, 160).unwrap(),
            hazards::titanium_damage_record(7, Hazard::Falling, 160).unwrap(),
        ]
    );
    assert_eq!(outcome.unreliable, []);
    let rejected: Vec<_> = outcome
        .events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::Diagnostic(line) => line.strip_prefix("Rejected LiquidDamage command: "),
            _ => None,
        })
        .collect();
    let mut expected = vec!["The liquid observation is no longer current"; 3];
    expected.push("The liquid tick has no new damage");
    if expiry_covered {
        expected.insert(0, "The request expired");
    }
    assert_eq!(rejected, expected);
    let buffs = outcome
        .events
        .iter()
        .position(|event| matches!(event, ClientEvent::World(WorldEvent::BuffSnapshot(_))))
        .unwrap();
    assert!(matches!(
        outcome.events.get(buffs + 1),
        Some(ClientEvent::World(WorldEvent::HazardAnswer(Admitted {
            session_id: 5,
            event: HazardAnswer::LiquidRevision { revision: 2 }
        })))
    ));
}

#[test]
fn discarded_moves_reply_to_the_original_request_without_publishing_a_position() {
    use super::super::feature::testing;
    use crate::client::ServerProtocol;
    use eq_network_game::{food::AutoEat, world::Position};

    let server = servers::server_type(ServerProtocol::EqEmu);
    let mut features =
        Features::from_setup(server, &servers::Setup::new("Tester", AutoEat::default()));
    let mut world = World::new(5);
    let created = Instant::now();
    for (ready, session_id, reason) in [
        (false, 5, "The player is between zones"),
        (true, 4, "That was meant for an earlier zone visit"),
        (true, 5, "The player cannot move yet"),
    ] {
        *world.admitted.write(&OWNER) = ready.then_some(created);
        let command = ClientCommand::Step(
            Stamp {
                session_id,
                created,
            }
            .on(StepCommand::Move(MovementRequest::new(
                MovementMode::Forward,
                Position::default(),
            ))),
        );
        let outcome = testing::run_on(server.wire(), |out| {
            apply_commands_now(&[command], &mut features, &mut world, out, true)
        });
        assert!(outcome.result.unwrap().is_none());
        assert_eq!(outcome.sent, []);
        assert_eq!(outcome.unreliable, []);
        assert!(matches!(
            &outcome.events[..],
            [
                ClientEvent::World(WorldEvent::MotionAnswer(Admitted { session_id: requested, event: MotionAnswer::Refused { created: stamp, reason: refusal } })),
                ClientEvent::Diagnostic(diagnostic),
            ] if *requested == session_id && *stamp == created
                && refusal == reason && diagnostic.contains(reason)
        ));
    }
}

/// Whether the session owns the command itself, before the gameplay
/// feature gates, checking that it does where it should.
fn owned_before_the_gates(command: &ClientCommand, servers: &[Features]) -> bool {
    let ClientCommand::Setting(Stamped { command, .. }) = command else {
        return false;
    };
    match command {
        // The session keeps the filters itself on every server type.
        SettingCommand::ServerFilters { .. } => {
            assert!(servers.iter().all(|features| {
                features
                    .capabilities()
                    .contains(&crate::world::Capability::ServerFilters)
            }));
            true
        }
        SettingCommand::ListPolls { .. }
        | SettingCommand::ShowHelm { .. }
        | SettingCommand::TellArmor { .. }
        | SettingCommand::LookForGroup { .. } => false,
    }
}

#[test]
fn exactly_one_feature_owns_each_command_a_zone_takes() {
    // Every server type, so that each command has an owner somewhere:
    // EQEmu has every feature but the bleed-out report, which TAKP has,
    // and chat channels, which it has while the world opened a link.
    let servers: Vec<_> = [
        crate::client::ServerProtocol::EqEmu,
        crate::client::ServerProtocol::Project1999,
        crate::client::ServerProtocol::Quarm,
        crate::client::ServerProtocol::Takp,
    ]
    .into_iter()
    .map(|protocol| {
        let mut setup = servers::Setup::new("Tester", eq_network_game::food::AutoEat::default());
        // A zone offers chat channels only while the world opened a link.
        setup.chat =
            (protocol == crate::client::ServerProtocol::EqEmu).then(std::sync::Arc::default);
        Features::from_setup(servers::server_type(protocol), &setup)
    })
    .collect();
    for command in zone_commands() {
        if owned_before_the_gates(&command, &servers) {
            continue;
        }
        // Built and tested, and listed by no server type until each
        // one's own live check: browsing a trader
        // (6.558a), and the potion belt's slots (6.564) and use (6.568). AAs are listed on EQEmu
        // (6.581), so they take the owner check below, as does the
        // Mac-era Bazaar search, offered on TAKP and Quarm (6.580).
        if let Some(unlisted) = command.capability().filter(|capability| {
            [
                crate::world::Capability::BazaarBrowsing,
                crate::world::Capability::PotionBelt,
                crate::world::Capability::UsingPotionBelt,
            ]
            .contains(capability)
        }) {
            assert!(!servers
                .iter()
                .any(|features| features.capabilities().contains(&unlisted)));
            continue;
        }
        if Features::is_departure(&command) {
            // Departures are gated by the server type before their owner.
            assert!(servers.iter().any(|features| features.gameplay_departures));
            continue;
        }
        let needed = command
            .capability()
            .expect("a zone command needs a capability");
        // A feature may own an optional command without offering it.
        let mut offered = false;
        for features in &servers {
            let owners: Vec<_> = features
                .provided
                .iter()
                .filter(|feature| feature.owns(&command))
                .collect();
            assert!(owners.len() <= 1, "{command:?}");
            offered |= owners
                .first()
                .is_some_and(|owner| owner.capabilities().contains(&needed));
        }
        assert!(
            offered,
            "{command:?} needs {needed:?}, which no server type's owner offers"
        );
    }
    for selection in [
        ClientCommand::DeleteCharacter(
            eq_network_game::deletion::Request::new(
                eq_network_game::deletion::Scope {
                    connection_id: 1,
                    selection_id: 1,
                },
                1,
                "Disposable",
                "Disposable",
            )
            .unwrap(),
        ),
        ClientCommand::SelectServer {
            selection_id: 1,
            index: 0,
        },
        ClientCommand::SelectCharacter {
            selection_id: 1,
            slot: 0,
            player_trade: eq_network_game::exchange::PlayerTrade::Everyone,
        },
    ] {
        for features in &servers {
            assert!(!features
                .provided
                .iter()
                .any(|feature| feature.owns(&selection)));
        }
    }
}

#[test]
fn immediate_exit_and_option_requests_keep_life_session_and_freshness_gates() {
    use super::super::feature::testing;
    let features = Features::new(
        servers::server_type(crate::client::ServerProtocol::EqEmu),
        "Tester",
        eq_network_game::food::AutoEat::default(),
    );
    let now = Instant::now();
    let mut world = World::new(5);
    world.player.admit(testing::player(7));
    *world.own_spawn = Some(7);
    *world.admitted.write(&OWNER) = Some(now);
    let exit = ClientCommand::Leave(
        Stamp {
            session_id: 5,
            created: now,
        }
        .on(LeaveCommand::AtOnce),
    );
    assert_eq!(features.refusal(&exit, &world, now), None);
    assert!(features
        .refusal(&exit, &world, now + Duration::from_secs(1))
        .is_some());
    let foreign = ClientCommand::Leave(
        Stamp {
            session_id: 6,
            created: now,
        }
        .on(LeaveCommand::AtOnce),
    );
    assert!(features.refusal(&foreign, &world, now).is_some());
    world.lifecycle.mark_dead();
    assert!(features.refusal(&exit, &world, now).is_some());
    let options = ClientCommand::Motion(
        Stamp {
            session_id: 5,
            created: now,
        }
        .on(MotionCommand::Options {
            request_id: 7,
            options: eq_network_game::movement::MovementOptions::default(),
        }),
    );
    let reason = features.refusal(&options, &world, now).unwrap();
    let output = testing::run(|out| actions::refuse(&options, reason, out.log));
    output.result.unwrap();
    assert_eq!(output.sent, []);
    assert!(matches!(
        output.events.first(),
        Some(ClientEvent::World(crate::world::WorldEvent::MotionAnswer(
            Admitted {
                session_id: 5,
                event: MotionAnswer::OptionsRefused { request_id: 7, .. }
            }
        )))
    ));
}

#[test]
fn the_explicit_gameplay_departures_are_gated_by_the_server_type() {
    use super::super::feature::testing;
    use crate::world::Capability;
    let now = Instant::now();
    let mut world = World::new(5);
    world.player.admit(testing::player(7));
    *world.own_spawn = Some(7);
    *world.admitted.write(&OWNER) = Some(now);
    let options = ClientCommand::Motion(
        Stamp {
            session_id: 5,
            created: now,
        }
        .on(MotionCommand::Options {
            request_id: 7,
            options: eq_network_game::movement::MovementOptions::default(),
        }),
    );
    let book = ClientCommand::Spellbook(Stamp::now(5).on(SpellbookCommand::SetOptions {
        request_id: 1,
        memorize_without_sitting: true,
    }));
    assert_eq!(options.capability(), Some(Capability::GameplayDepartures));
    assert_eq!(book.capability(), Some(Capability::GameplayDepartures));
    let stamp = Stamp {
        session_id: 5,
        created: now,
    };
    let camp = ClientCommand::Leave(stamp.on(LeaveCommand::Camp));
    let keep_seat = ClientCommand::Leave(stamp.on(LeaveCommand::CampKeepingSeat));
    assert_eq!(camp.capability(), Some(Capability::Camping));
    assert_eq!(keep_seat.capability(), Some(Capability::GameplayDepartures));
    // Every checked server type offers them while the owner tests them.
    for protocol in [
        crate::client::ServerProtocol::EqEmu,
        crate::client::ServerProtocol::Project1999,
        crate::client::ServerProtocol::Quarm,
        crate::client::ServerProtocol::Takp,
    ] {
        let features = Features::new(
            servers::server_type(protocol),
            "Tester",
            eq_network_game::food::AutoEat::default(),
        );
        assert!(
            features
                .capabilities()
                .contains(&Capability::GameplayDepartures),
            "{protocol:?}"
        );
        assert_eq!(
            features.refusal(&options, &world, now),
            None,
            "{protocol:?}"
        );
        assert_eq!(features.refusal(&book, &world, now), None, "{protocol:?}");
        assert_eq!(
            features.refusal(&keep_seat, &world, now),
            None,
            "{protocol:?}"
        );
    }
    // A server type that withholds them refuses the option commands
    // before any owner sees them, and ordinary movement stays ungated.
    let mut withheld = Features::new(
        servers::server_type(crate::client::ServerProtocol::Project1999),
        "Tester",
        eq_network_game::food::AutoEat::default(),
    );
    withheld.gameplay_departures = false;
    assert!(!withheld
        .capabilities()
        .contains(&Capability::GameplayDepartures));
    assert_eq!(withheld.refusal(&camp, &world, now), None);
    for command in [&options, &book, &keep_seat] {
        let reason = withheld
            .refusal(command, &world, now)
            .unwrap_or_else(|| panic!("takes {command:?}"));
        assert!(reason.contains("not offered"), "{reason}");
    }
    let jump = ClientCommand::Posture(
        Stamp {
            session_id: 5,
            created: now,
        }
        .on(PostureCommand::Jump {
            posture: eq_network_game::command::JumpPosture::Keep,
        }),
    );
    assert_eq!(withheld.refusal(&jump, &world, now), None);
}

#[test]
fn each_zone_hands_the_wire_the_players_new_spawn() {
    use crate::client::session::feature::testing;
    use eq_network_game::{
        command::{titanium_posture, Posture},
        request::Request,
    };
    let zone = super::super::admission::Zone {
        name: "qeynos".into(),
        far_clip: None,
        sky: None,
        description: None,
    };
    // The player zones twice, and each zone gives them a different spawn.
    for spawn_id in [7u16, 9] {
        let mut world = World::new(5);
        let mut features = Features::new(
            servers::server_type(crate::client::ServerProtocol::EqEmu),
            "Tester",
            eq_network_game::food::AutoEat::default(),
        );
        let outcome = testing::run(|out| {
            // Before admission the session speaks for no spawn.
            out.sender = sender("Tester", &world);
            assert_eq!(out.sender.spawn_id, None);
            admit(
                testing::player(spawn_id),
                &zone,
                &mut features,
                &mut world,
                out,
            )?;
            // The admission turn itself, and every turn built after it,
            // speak for the spawn this zone gave the player.
            assert_eq!(out.sender.spawn_id, Some(spawn_id));
            assert_eq!(sender("Tester", &world).spawn_id, Some(spawn_id));
            out.request(&Request::Posture(Posture::Sitting))
        });
        outcome.result.unwrap();
        assert_eq!(
            outcome.sent.last(),
            Some(&titanium_posture(spawn_id, Posture::Sitting).unwrap())
        );
    }
}

#[test]
fn the_admission_tells_the_zone_then_its_sky_then_its_description() {
    use crate::client::session::feature::testing;
    use crate::world::WorldEvent;
    let mut header = vec![0; 700];
    header[96..103].copy_from_slice(b"Example");
    let zone = super::super::admission::Zone {
        name: "qeynos".into(),
        far_clip: Some(450.0),
        sky: eq_network_game::clock::titanium_zone_sky(&header),
        description: eq_network_game::zones::titanium_description(&header).ok(),
    };
    let mut world = World::new(5);
    let mut features = Features::new(
        servers::server_type(crate::client::ServerProtocol::EqEmu),
        "Tester",
        eq_network_game::food::AutoEat::default(),
    );
    let outcome =
        testing::run(|out| admit(testing::player(7), &zone, &mut features, &mut world, out));
    outcome.result.unwrap();
    let told: Vec<String> = outcome
        .events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::World(WorldEvent::Entered { far_clip, .. }) => {
                Some(format!("entered, far clip {far_clip:?}"))
            }
            ClientEvent::World(WorldEvent::Sky(_)) => Some("sky".into()),
            ClientEvent::World(WorldEvent::ZoneDescription(description)) => {
                Some(description.long_name.clone())
            }
            _ => None,
        })
        .collect();
    assert_eq!(told, ["entered, far clip Some(450.0)", "sky", "Example"]);
}

/// Admits the player, spawn 7, with these features on the `EQMac` wire,
/// the profile naming the bind point first; tells the session it knows
/// the player's items, as the inventory feature would; hears the server
/// put the player at -11 HP; and asks, as a host would, that the player
/// bled out. Then the session hears its own news, and the death pause
/// of a dead player runs out.
fn bleed_out(
    mut features: Features,
) -> (
    World,
    crate::client::session::feature::testing::Outcome<Result<()>>,
) {
    use crate::client::session::{feature::testing, wire};
    use crate::world::{ItemHitPoints, WorldEvent};
    use eq_network_game::inventory::{Inventory, InventoryUpdate};
    let zone = super::super::admission::Zone {
        name: "qeynos".into(),
        far_clip: None,
        sky: None,
        description: None,
    };
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    let bind = eq_network_game::zoning::BindPoint {
        zone_id: 2,
        position: crate::world::Position::default(),
    };
    let outcome = testing::run(|out| -> Result<()> {
        out.wire = &wire::EqMac;
        assert!(hear(
            vec![Message::Bind(bind)],
            &mut features,
            &mut world,
            out,
            true
        )?
        .is_none());
        admit(testing::player(7), &zone, &mut features, &mut world, out)?;
        let mut inventory = Inventory::default();
        inventory.apply(InventoryUpdate::Snapshot(Vec::new()));
        *world.inventory = inventory.into();
        let report = Message::Event(WorldEvent::HitPoints {
            spawn_id: 7,
            current: -11,
            maximum: 100,
            items: ItemHitPoints::LeftOutOfCurrent,
        });
        assert!(hear(vec![report], &mut features, &mut world, out, true)?.is_none());
        let bled_out = ClientCommand::Vitals(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(VitalsCommand::BledOut),
        );
        assert!(features.handle(&bled_out, &mut world, out)?);
        assert!(settle(&mut features, &mut world, out, true)?.is_none());
        if world.lifecycle.is_dead() {
            features.tick(Instant::now(), &mut world, out)?;
        }
        Ok(())
    });
    (world, outcome)
}

#[test]
fn a_bleed_out_report_is_the_players_death_to_every_feature_and_the_host() {
    use crate::client::session::{
        bleeding::BleedingOut,
        transfers::{Home, Transfers},
    };
    use crate::world::WorldEvent;
    use eq_network_game::quarm;
    /// A count that finds the player's items add nothing.
    #[allow(clippy::unnecessary_wraps, reason = "the signature every count has")]
    const fn naked(_world: &World) -> Result<i32, &'static str> {
        Ok(0)
    }
    let features = Features {
        provided: vec![
            Box::new(Transfers::new("Tester", Home::Asked)),
            Box::new(BleedingOut::new(-11, Some(naked))),
        ],
        choices: Vec::new(),
        server: eq_network_game::server_rules::Server::EqEmu,
        dialect: eq_network_game::GameDialect::Titanium,
        server_filters_at_once: false,
        gameplay_departures: false,
    };
    let (world, outcome) = bleed_out(features);
    outcome.result.unwrap();
    // Transfers heard the death the session made happen, and once the
    // death pause was over, the player asked their way home.
    assert!(world.lifecycle.is_dead());
    let level = world.player.as_ref().unwrap().level;
    assert_eq!(outcome.sent[0], quarm::bled_out(7, level).unwrap());
    assert_eq!(outcome.sent[1].opcode, quarm::ZONE_CHANGE);
    assert_eq!(outcome.sent.len(), 2);
    // The host heard the threshold at admission, and then the death, as
    // it hears the server's.
    let threshold = outcome
        .events
        .iter()
        .position(|event| matches!(event, ClientEvent::World(WorldEvent::DeathThreshold(-11))));
    let death = outcome.events.iter().position(|event| {
        matches!(event, ClientEvent::World(WorldEvent::Death(death)) if death.spawn_id == 7)
    });
    assert!(threshold.unwrap() < death.unwrap());
}

#[test]
fn takp_takes_no_bleed_out_report_until_it_counts_what_the_items_add() {
    let (world, outcome) = bleed_out(Features::new(
        servers::server_type(crate::client::ServerProtocol::Takp),
        "Tester",
        eq_network_game::food::AutoEat::default(),
    ));
    outcome.result.unwrap();
    // Knowing the items is not enough: TAKP's -11 leaves out what they
    // add, so the player may well be alive. The host heard no threshold,
    // so it asks for nothing.
    assert_eq!(outcome.sent, []);
    assert!(!world.lifecycle.is_dead());
    assert!(!outcome.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(crate::world::WorldEvent::DeathThreshold(_))
    )));
    assert!(outcome.events.iter().any(|event| matches!(
        event,
        ClientEvent::Diagnostic(said) if said.contains("cannot count")
    )));
}

#[test]
fn a_forget_waits_only_on_a_pending_cast_request_as_the_programs_right_click() {
    use super::super::{casting::Casting, feature::testing};
    use eq_network_game::spells::SpellUpdate;

    let mut features = Features {
        provided: vec![Box::new(Casting::default())],
        choices: Vec::new(),
        server: eq_network_game::server_rules::Server::EqEmu,
        dialect: eq_network_game::GameDialect::Titanium,
        server_filters_at_once: false,
        gameplay_departures: false,
    };
    let mut world = World::new(5);
    *world.admitted.write(&OWNER) = Some(Instant::now());
    *world.own_spawn = Some(7);
    let mut player = testing::player(7);
    player.memorized_spells[0] = Some(202);
    player.memorized_spells[1] = Some(203);
    world.player.admit(player);
    let cast = ClientCommand::Casting(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(CastCommand::Spell {
            request_id: 1,
            gem: 0,
            spell_id: 202,
            target_id: 7,
        }),
    );
    let forget = ClientCommand::Spellbook(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(SpellbookCommand::Forget {
            gem: 1,
            spell_id: 203,
        }),
    );
    let memorize = ClientCommand::Spellbook(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(SpellbookCommand::Memorize {
            preparation: None,
            gem: 2,
            spell_id: 204,
        }),
    );
    let outcome = testing::run(|out| -> Result<()> {
        assert_eq!(features.refusal(&forget, &world, Instant::now()), None);
        apply_commands_now(
            std::slice::from_ref(&cast),
            &mut features,
            &mut world,
            out,
            true,
        )?;
        // While the request is pending, the program's right click does
        // nothing (0x4eccc6's [0x9248d0] test, read R49-34 d).
        assert_eq!(
            features.refusal(&forget, &world, Instant::now()),
            Some("Wait for the server to acknowledge the cast")
        );
        hear(
            vec![Message::Event(WorldEvent::Spell(SpellUpdate::Began {
                caster_id: 7,
                spell_id: 202,
                duration_ms: 3000,
            }))],
            &mut features,
            &mut world,
            out,
            true,
        )?;
        // Mid-cast it forgets at once; a memorize still waits.
        assert_eq!(features.refusal(&forget, &world, Instant::now()), None);
        assert_eq!(
            features.refusal(&memorize, &world, Instant::now()),
            Some("Wait for the current cast to finish or interrupt it")
        );
        Ok(())
    });
    outcome.result.unwrap();
}

#[test]
fn an_unconfirmed_cast_precedes_the_same_spell_retry_and_its_begin() {
    use super::super::{casting::Casting, feature::testing};
    use eq_network_game::spells::SpellUpdate;

    let mut features = Features {
        provided: vec![Box::new(Casting::default())],
        choices: Vec::new(),
        server: eq_network_game::server_rules::Server::EqEmu,
        dialect: eq_network_game::GameDialect::Titanium,
        server_filters_at_once: false,
        gameplay_departures: false,
    };
    let mut world = World::new(5);
    *world.admitted.write(&OWNER) = Some(Instant::now());
    *world.own_spawn = Some(7);
    let mut player = testing::player(7);
    player.memorized_spells[0] = Some(202);
    world.player.admit(player);
    let cast = |request_id| {
        ClientCommand::Casting(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(CastCommand::Spell {
                request_id,
                gem: 0,
                spell_id: 202,
                target_id: 7,
            }),
        )
    };
    let began = WorldEvent::Spell(SpellUpdate::Began {
        caster_id: 7,
        spell_id: 2935,
        duration_ms: 3000,
    });
    let outcome = testing::run(|out| -> Result<()> {
        apply_commands_now(&[cast(1)], &mut features, &mut world, out, true)?;
        assert_eq!(
            features.refusal(&cast(3), &world, Instant::now()),
            Some("Wait for the current cast to finish or interrupt it")
        );
        let timeout = Instant::now() + Duration::from_secs(5);
        features.tick(timeout, &mut world, out)?;
        features.tick(timeout, &mut world, out)?;
        apply_commands_now(&[cast(2)], &mut features, &mut world, out, true)?;
        hear(
            vec![Message::Event(began.clone())],
            &mut features,
            &mut world,
            out,
            true,
        )?;
        assert_eq!(
            features.refusal(&cast(3), &world, Instant::now()),
            Some("Wait for the current cast to finish or interrupt it")
        );
        Ok(())
    });
    outcome.result.unwrap();
    assert_eq!(outcome.sent.len(), 2);
    assert!(matches!(
        outcome.events.as_slice(),
        [
            ClientEvent::World(WorldEvent::CastAnswer(Admitted { session_id: 5, event: CastAnswer::Pending { gem: Some(0), spell_id: Some(202) } })),
            ClientEvent::World(WorldEvent::CastAnswer(Admitted { session_id: 5, event: CastAnswer::RequestUnconfirmed { spell_id: 202 } })),
            ClientEvent::World(WorldEvent::CastAnswer(Admitted { session_id: 5, event: CastAnswer::ProducerSettled {
                producer: CastProducerKey::Gem { request_id: 1 }, outcome: CastProducerOutcome::Unconfirmed,
            } })),
            ClientEvent::Diagnostic(reason),
            ClientEvent::World(WorldEvent::CastAnswer(Admitted { session_id: 5, event: CastAnswer::Pending { gem: Some(0), spell_id: Some(202) } })),
            ClientEvent::World(WorldEvent::CastAnswer(Admitted { session_id: 5, event: CastAnswer::Pending { gem: None, spell_id: None } })),
            ClientEvent::World(update),
            ClientEvent::World(WorldEvent::CastAnswer(Admitted { session_id: 5, event: CastAnswer::ProducerSettled {
                producer: CastProducerKey::Gem { request_id: 2 }, outcome: CastProducerOutcome::StatePublished,
            } }))
        ] if reason == "Cast acknowledgement timed out; a manual retry is available"
            && update == &began
    ));
}

#[test]
#[allow(clippy::too_many_lines, reason = "assert the full ordered cast stream")]
fn a_late_begin_keeps_its_request_and_gem_through_the_zone_stream() {
    use super::super::{casting::Casting, feature::testing};
    use eq_network_game::spells::SpellUpdate;

    let mut features = Features {
        provided: vec![Box::new(Casting::default())],
        choices: Vec::new(),
        server: eq_network_game::server_rules::Server::EqEmu,
        dialect: eq_network_game::GameDialect::Titanium,
        server_filters_at_once: false,
        gameplay_departures: false,
    };
    let mut world = World::new(5);
    *world.admitted.write(&OWNER) = Some(Instant::now());
    *world.own_spawn = Some(7);
    let mut player = testing::player(7);
    player.memorized_spells[2] = Some(202);
    world.player.admit(player);
    let cast = |request_id| {
        ClientCommand::Casting(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(CastCommand::Spell {
                request_id,
                gem: 2,
                spell_id: 202,
                target_id: 7,
            }),
        )
    };
    let began = |caster_id| {
        WorldEvent::Spell(SpellUpdate::Began {
            caster_id,
            spell_id: 202,
            duration_ms: 3000,
        })
    };
    let refresh = |slot| {
        WorldEvent::Spell(SpellUpdate::BarRefresh {
            slot,
            spell_id: 202,
            reduction_ms: 0,
        })
    };
    let outcome = testing::run(|out| -> Result<()> {
        apply_commands_now(&[cast(1)], &mut features, &mut world, out, true)?;
        features.tick(Instant::now() + Duration::from_secs(5), &mut world, out)?;
        assert_eq!(features.refusal(&cast(3), &world, Instant::now()), None);

        for event in [began(8), refresh(1)] {
            hear(
                vec![Message::Event(event)],
                &mut features,
                &mut world,
                out,
                true,
            )?;
            assert_eq!(features.refusal(&cast(3), &world, Instant::now()), None);
        }
        for event in [began(7), began(7), refresh(1)] {
            hear(
                vec![Message::Event(event)],
                &mut features,
                &mut world,
                out,
                true,
            )?;
            assert_eq!(
                features.refusal(&cast(3), &world, Instant::now()),
                Some("Wait for the current cast to finish or interrupt it")
            );
        }
        hear(
            vec![Message::Event(refresh(2))],
            &mut features,
            &mut world,
            out,
            true,
        )?;
        assert_eq!(features.refusal(&cast(3), &world, Instant::now()), None);
        apply_commands_now(&[cast(2)], &mut features, &mut world, out, true)?;
        Ok(())
    });
    outcome.result.unwrap();
    assert_eq!(outcome.sent.len(), 2);
    let updates: Vec<_> = outcome
        .events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::World(event) => Some(event.clone()),
            _ => None,
        })
        .collect();
    let pending = WorldEvent::CastAnswer(Admitted {
        session_id: 5,
        event: CastAnswer::Pending {
            gem: Some(2),
            spell_id: Some(202),
        },
    });
    assert_eq!(
        updates,
        [
            pending.clone(),
            WorldEvent::CastAnswer(Admitted {
                session_id: 5,
                event: CastAnswer::RequestUnconfirmed { spell_id: 202 }
            }),
            // The original wait expired before either caster's start.
            // A late own start still gets its alias but no second receipt.
            WorldEvent::CastAnswer(Admitted {
                session_id: 5,
                event: CastAnswer::ProducerSettled {
                    producer: CastProducerKey::Gem { request_id: 1 },
                    outcome: CastProducerOutcome::Unconfirmed,
                },
            }),
            began(8),
            refresh(1),
            WorldEvent::CastAnswer(Admitted {
                session_id: 5,
                event: CastAnswer::LateBegin {
                    requested_spell: 202
                }
            }),
            began(7),
            began(7),
            refresh(1),
            refresh(2),
            pending,
        ]
    );
}

#[test]
fn news_that_never_settles_ends_the_session() {
    use crate::client::session::feature::{testing, Feature};
    /// A feature that answers every message with another.
    struct Echo;
    impl Feature for Echo {
        fn observe(
            &mut self,
            _message: &Message,
            world: &mut World,
            _out: &mut Out<'_, '_>,
        ) -> Result<()> {
            world.happened(Message::Withheld);
            Ok(())
        }
    }
    let mut features = Features {
        provided: vec![Box::new(Echo)],
        choices: Vec::new(),
        server: eq_network_game::server_rules::Server::EqEmu,
        dialect: eq_network_game::GameDialect::Titanium,
        server_filters_at_once: false,
        gameplay_departures: false,
    };
    let mut world = World::new(5);
    *world.admitted.write(&OWNER) = Some(Instant::now());
    let outcome = testing::run(|out| {
        hear(
            vec![Message::Withheld],
            &mut features,
            &mut world,
            out,
            true,
        )
    });
    let Err(error) = outcome.result else {
        panic!("news that never settles must end the session");
    };
    assert_eq!(error.to_string(), "the session's own news did not settle");
}

#[test]
fn meal_capability_matches_the_owner_that_accepts_configuration() {
    use crate::client::{session::feature::testing, ServerProtocol};
    use eq_network_game::{food::AutoEat, world::Capability};
    for (protocol, meals) in [
        (ServerProtocol::Quarm, true),
        (ServerProtocol::Takp, true),
        (ServerProtocol::EqEmu, true),
        (ServerProtocol::Project1999, true),
    ] {
        let server = servers::server_type(protocol);
        let mut features = Features::new(server, "Tester", AutoEat::default());
        assert!(features.capabilities().contains(&Capability::Inventory));
        assert_eq!(features.capabilities().contains(&Capability::Meals), meals);
        let command = ClientCommand::Food(Stamp::now(5).on(FoodCommand::AutoEat {
            auto_eat: AutoEat::Anything,
        }));
        let consume = ClientCommand::Food(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(FoodCommand::Consume {
                slot: eq_network_game::inventory::InventorySlot(22),
            }),
        );
        assert_eq!(command.capability(), Some(Capability::Meals));
        assert_eq!(consume.capability(), Some(Capability::Meals));
        assert_eq!(
            features
                .provided
                .iter()
                .any(|feature| feature.owns(&consume)),
            meals
        );
        let mut world = World::new(5);
        let outcome = testing::run_on(server.wire(), |out| {
            let handled = features.handle(&command, &mut world, out)?;
            assert_eq!(handled, meals);
            if !handled {
                unoffered(&command, out.log)?;
            }
            Ok::<_, anyhow::Error>(())
        });
        outcome.result.unwrap();
        assert!(
            outcome.sent.is_empty(),
            "changing the preference sends no packet"
        );
        if meals {
            assert!(outcome.events.is_empty());
        } else {
            assert!(
                matches!(outcome.events.as_slice(), [ClientEvent::Diagnostic(message)]
                if message == "Rejected AutoEat command: Not available on this server")
            );
        }
    }
}

#[test]
fn combined_quarm_inventory_capabilities_keep_one_owner_with_giving() {
    use crate::client::ServerProtocol;
    use eq_network_game::{food::AutoEat, inventory::InventorySlot, world::Capability};
    let server = servers::server_type(ServerProtocol::Quarm);
    let features = Features::new(server, "Tester", AutoEat::default());
    let capabilities = features.capabilities();
    for capability in [
        Capability::Inventory,
        Capability::Meals,
        Capability::Trading,
        Capability::Reading,
        // Quarm's own trade handlers (6.576).
        Capability::Giving,
    ] {
        assert!(capabilities.contains(&capability), "{capability:?}");
    }
    for command in [
        ClientCommand::Food(Stamp::now(5).on(FoodCommand::AutoEat {
            auto_eat: AutoEat::Anything,
        })),
        ClientCommand::Food(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(FoodCommand::Consume {
                slot: InventorySlot(22),
            }),
        ),
        ClientCommand::Merchant(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(MerchantCommand::Buy {
                merchant_id: 9,
                own_id: 7,
                slot: 0,
                quantity: 1,
            }),
        ),
    ] {
        assert_eq!(
            features
                .provided
                .iter()
                .filter(|feature| feature.owns(&command))
                .count(),
            1
        );
    }
}

#[test]
fn ordinary_eqmac_doors_compose_with_reading_and_inventory_features() {
    use crate::client::ServerProtocol;
    use eq_network_game::{food::AutoEat, world::Capability};
    for protocol in [ServerProtocol::Quarm, ServerProtocol::Takp] {
        let features = Features::new(servers::server_type(protocol), "Tester", AutoEat::default());
        for capability in [
            Capability::Doors,
            Capability::Reading,
            Capability::Inventory,
            Capability::Trading,
            Capability::Meals,
        ] {
            assert!(
                features.capabilities().contains(&capability),
                "{protocol:?} {capability:?}"
            );
        }
        let click = ClientCommand::Door(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(DoorCommand::Click {
                door_id: 3,
                point: None,
            }),
        );
        assert_eq!(
            features
                .provided
                .iter()
                .filter(|feature| feature.owns(&click))
                .count(),
            1
        );
    }
}

#[test]
fn a_command_no_feature_takes_is_refused_as_unavailable() {
    use crate::client::session::feature::testing;
    // No owner is installed in this fixture, independently of server offers.
    let mut features = Features {
        provided: Vec::new(),
        choices: Vec::new(),
        server: eq_network_game::server_rules::Server::EqEmu,
        dialect: eq_network_game::GameDialect::Titanium,
        server_filters_at_once: false,
        gameplay_departures: false,
    };
    let click = ClientCommand::Door(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(DoorCommand::Click {
            door_id: 3,
            point: None,
        }),
    );
    let mut world = World::new(5);
    let outcome = testing::run(|out| {
        let handled = features.handle(&click, &mut world, out)?;
        assert!(!handled);
        unoffered(&click, out.log)
    });
    outcome.result.unwrap();
    assert!(matches!(
        &outcome.events[..],
        [ClientEvent::World(crate::world::WorldEvent::DoorAnswer(Admitted { session_id: 5, event: DoorAnswer::Action { door_id: 3, error: Some(reason), .. } })), ..] if reason == UNOFFERED
    ));
}

#[test]
fn only_the_offering_server_turns_a_wire_record_into_answerable_consent() {
    use crate::client::{session::feature::testing, ServerProtocol};
    use eq_network_game::confirmations::{ConsentClosure, TRANSLOCATE_OPCODE};

    let mut body = vec![0; 92];
    body[..4].copy_from_slice(&4u32.to_le_bytes());
    body[12..18].copy_from_slice(b"Helper");
    let offer = eq_network_game::confirmations::titanium_translocate(&body).unwrap();
    for protocol in [ServerProtocol::EqEmu, ServerProtocol::Project1999] {
        let server = servers::server_type(protocol);
        let mut features =
            Features::new(server, "Tester", eq_network_game::food::AutoEat::default());
        let mut world = World::new(5);
        *world.admitted.write(&OWNER) = Some(Instant::now());
        let result = testing::run(|out| {
            hear(
                read_messages(
                    server.wire(),
                    TRANSLOCATE_OPCODE,
                    &body,
                    eq_network_game::inventory::ItemRules::Takp,
                ),
                &mut features,
                &mut world,
                out,
                true,
            )
        });
        assert!(result.result.unwrap().is_none());
        assert_eq!(
            result.sent,
            [] as [eq_network_game::command::EncodedCommand; 0]
        );
        if protocol == ServerProtocol::Project1999 {
            assert!(result.events.is_empty());
            continue;
        }
        let [ClientEvent::World(WorldEvent::TranslocateOffer(question))] = result.events.as_slice()
        else {
            panic!("expected a scoped consent offer");
        };
        let commands = [ClientCommand::Consent(Stamp::now(5).on(
            ConsentCommand::Translocate {
                offer_id: question.id,
                accept: true,
            },
        ))];
        let answered =
            testing::run(|out| apply_commands_now(&commands, &mut features, &mut world, out, true));
        assert!(answered.result.unwrap().is_none());
        assert_eq!(
            answered.sent,
            [eq_network_game::confirmations::titanium_translocate_answer(
                &offer, true
            )]
        );
        assert!(matches!(
            answered.events.as_slice(),
            [ClientEvent::World(WorldEvent::ConsentClosed { id, closure: ConsentClosure::AnswerSent { accept: true } })]
                if *id == question.id
        ));
        assert!(!world.lifecycle.blocks_motion());
    }
}

#[test]
fn yelling_and_stopping_casts_are_offered_on_both_titanium_policies() {
    use crate::{client::ServerProtocol, world::Capability};
    let offered = |protocol| {
        Features::new(
            servers::server_type(protocol),
            "Tester",
            eq_network_game::food::AutoEat::default(),
        )
        .capabilities()
    };
    let (eqemu, p99) = (
        offered(ServerProtocol::EqEmu),
        offered(ServerProtocol::Project1999),
    );
    assert!(eqemu.contains(&Capability::Yelling));
    assert!(p99.contains(&Capability::Yelling));
    assert!(eqemu.contains(&Capability::StoppingCasts));
    assert!(p99.contains(&Capability::StoppingCasts));
    // Both Mac servers take an empty yell (6.604 E2).
    for protocol in [ServerProtocol::Quarm, ServerProtocol::Takp] {
        let mac = offered(protocol);
        assert!(mac.contains(&Capability::Yelling), "{protocol:?}");
        assert!(!mac.contains(&Capability::StoppingCasts), "{protocol:?}");
    }
}

#[test]
fn every_generation_emotes_and_has_its_disciplines() {
    use crate::{client::ServerProtocol, world::Capability};
    let offered = |protocol| {
        Features::new(
            servers::server_type(protocol),
            "Tester",
            eq_network_game::food::AutoEat::default(),
        )
        .capabilities()
    };
    for (protocol, by_name) in [
        (ServerProtocol::EqEmu, false),
        (ServerProtocol::Project1999, true),
    ] {
        let titanium = offered(protocol);
        assert!(titanium.contains(&Capability::Emoting), "{protocol:?}");
        assert!(
            titanium.contains(&Capability::UsingDisciplines),
            "{protocol:?}"
        );
        assert_eq!(
            titanium.contains(&Capability::DisciplineReuse),
            by_name,
            "{protocol:?}"
        );
    }
    // TAKP's and Quarm's `/disc` by number, and the bare `/disc`
    // (6.603 G1).
    for protocol in [ServerProtocol::Quarm, ServerProtocol::Takp] {
        let mac = offered(protocol);
        // Mac emotes are words only (6.604 E1); animations stay Titanium.
        assert!(mac.contains(&Capability::Emoting), "{protocol:?}");
        assert!(mac.contains(&Capability::UsingDisciplines), "{protocol:?}");
        assert!(mac.contains(&Capability::DisciplineReuse), "{protocol:?}");
    }
}

#[test]
#[allow(clippy::too_many_lines)] // One list of every offer, read top to bottom.
fn a_titanium_zone_reports_everything_its_features_offer() {
    use crate::world::Capability;
    let features = |protocol| {
        Features::new(
            servers::server_type(protocol),
            "Tester",
            eq_network_game::food::AutoEat::default(),
        )
    };
    let p99 = features(crate::client::ServerProtocol::Project1999);
    // P99 leaves the map to the player, which is not offered until then.
    assert_eq!(p99.choices(), [Capability::Map]);
    let p99 = p99.capabilities();
    assert!(!p99.contains(&Capability::Map));
    for capability in [
        Capability::Casting,
        Capability::Spellbook,
        Capability::Inventory,
        Capability::Trading,
        Capability::Giving,
        Capability::Moving,
        Capability::Targeting,
        Capability::Combat,
        Capability::RangedCombat,
        Capability::Looting,
        Capability::Talking,
        Capability::Camping,
        Capability::Doors,
        Capability::GroundItems,
        Capability::Zoning,
        Capability::Abilities,
        Capability::Who,
        Capability::Corpses,
        Capability::Pets,
    ] {
        assert!(p99.contains(&capability), "{capability:?}");
    }
    assert!(p99.contains(&Capability::Falling));
    assert!(p99.contains(&Capability::Jumping));
    assert!(p99.contains(&Capability::GroundDropping));
    let eqemu = features(crate::client::ServerProtocol::EqEmu).capabilities();
    assert!(eqemu.contains(&Capability::Falling));
    assert!(eqemu.contains(&Capability::WorldContainers));
    assert!(p99.contains(&Capability::WorldContainers));
    assert!(eqemu.contains(&Capability::Map));
    assert!(eqemu.contains(&Capability::DeletingSpells));
    assert!(!p99.contains(&Capability::DeletingSpells));
    assert!(eqemu.contains(&Capability::MerchantOffers));
    assert!(p99.contains(&Capability::MerchantOffers));
    for capability in [
        Capability::Raiding,
        Capability::ServerTicks,
        Capability::ShowingHelm,
        Capability::TellingGear,
    ] {
        assert!(eqemu.contains(&capability));
        assert!(p99.contains(&capability));
    }
    assert!(eqemu.contains(&Capability::Sacrifice));
    assert!(!p99.contains(&Capability::Sacrifice));
    assert!(eqemu.contains(&Capability::StoppingSongs));
    assert!(p99.contains(&Capability::StoppingSongs));
    for capability in [
        Capability::Listing,
        Capability::Rolling,
        Capability::Emoting,
        Capability::Assisting,
        Capability::Training,
        Capability::Resurrection,
        Capability::Translocate,
        Capability::CancellingBuffs,
        Capability::KnightAbilities,
        Capability::UsingDisciplines,
        Capability::ServerDialogs,
        Capability::PlayerInspection,
        Capability::Reading,
        Capability::Tradeskills,
        Capability::MovingSpells,
        Capability::Grouping,
        Capability::GameplayDepartures,
    ] {
        assert!(p99.contains(&capability), "{capability:?}");
        assert!(eqemu.contains(&capability), "{capability:?}");
    }
    assert!(p99.contains(&Capability::EnvironmentalDamage));
    assert!(eqemu.contains(&Capability::GroundDropping));
    for liquid in [
        Capability::Drowning,
        Capability::LavaHeat,
        Capability::ColdWater,
    ] {
        assert!(p99.contains(&liquid));
        assert!(eqemu.contains(&liquid));
    }
    assert!(p99.contains(&Capability::AnsweringListPolls));
    assert!(!eqemu.contains(&Capability::AnsweringListPolls));
    assert!(p99.contains(&Capability::ItemLists));
    assert!(!eqemu.contains(&Capability::ItemLists));
    assert!(eqemu.contains(&Capability::Swimming));
    assert!(p99.contains(&Capability::Swimming));
}

#[test]
fn every_zone_keeps_the_filters_and_titanium_sends_a_change_at_once() {
    use crate::world::Capability;
    for (protocol, at_once) in [
        (crate::client::ServerProtocol::EqEmu, true),
        (crate::client::ServerProtocol::Project1999, true),
        (crate::client::ServerProtocol::Quarm, false),
        (crate::client::ServerProtocol::Takp, false),
    ] {
        let offered = Features::new(
            servers::server_type(protocol),
            "Tester",
            eq_network_game::food::AutoEat::default(),
        )
        .capabilities();
        assert!(offered.contains(&Capability::ServerFilters), "{protocol:?}");
        assert_eq!(
            offered.contains(&Capability::ServerFiltersAtOnce),
            at_once,
            "{protocol:?}"
        );
    }
}

#[test]
fn an_eqmac_zone_reports_everything_its_features_offer() {
    use crate::world::Capability;
    let features = |protocol| {
        Features::new(
            servers::server_type(protocol),
            "Tester",
            eq_network_game::food::AutoEat::default(),
        )
        .capabilities()
    };
    // Both EQMac policies move, jump, fall, zone, camp, cast spells and
    // move inventory, read, shop, eat, give, group, list and answer a
    // translocate (Quarm from its own handlers, 6.576). TAKP also offers
    // the bleed-out report checked there, and its AAs.
    assert_eq!(
        features(crate::client::ServerProtocol::Quarm),
        [
            Capability::Casting,
            Capability::Spellbook,
            Capability::Inventory,
            Capability::Trading,
            Capability::Giving,
            Capability::Moving,
            Capability::Falling,
            Capability::Targeting,
            Capability::Combat,
            Capability::Looting,
            Capability::Talking,
            Capability::Camping,
            Capability::Doors,
            Capability::GroundItems,
            Capability::Zoning,
            Capability::Abilities,
            Capability::Who,
            Capability::Corpses,
            Capability::Pets,
            Capability::Training,
            Capability::Resurrection,
            Capability::Reading,
            Capability::Tradeskills,
            Capability::DeletingSpells,
            Capability::MovingSpells,
            Capability::Grouping,
            Capability::Listing,
            Capability::Rolling,
            Capability::Emoting,
            Capability::Assisting,
            Capability::EnvironmentalDamage,
            Capability::Sacrifice,
            Capability::Translocate,
            Capability::Jumping,
            Capability::Posture,
            Capability::Meals,
            Capability::WorldContainers,
            Capability::CancellingBuffs,
            Capability::GameplayDepartures,
            Capability::UsingDisciplines,
            Capability::FriendsWho,
            Capability::Splitting,
            Capability::Yelling,
            Capability::ApplyingPoison,
            Capability::ServerFilters,
            Capability::Dueling,
            Capability::Surnaming,
            Capability::Petitioning,
            Capability::ReportingBugs,
            Capability::Shielding,
            Capability::BazaarSearching,
            Capability::DisciplineReuse,
            Capability::InspectAnswer,
            Capability::DecliningDuels
        ]
    );
    let mut expected = features(crate::client::ServerProtocol::Quarm);
    let at = expected
        .iter()
        .position(|offered| *offered == Capability::EnvironmentalDamage)
        .unwrap();
    expected.insert(at + 1, Capability::BleedingOut);
    let at = expected
        .iter()
        .position(|offered| *offered == Capability::DisciplineReuse)
        .unwrap();
    expected.insert(at, Capability::AlternateAdvancement);
    assert_eq!(features(crate::client::ServerProtocol::Takp), expected);
}

#[test]
fn quarm_can_sit_camp_and_return_to_selection_without_locomotion() {
    use super::super::feature::testing;
    use eq_network_game::{command::Posture, quarm, world::Capability};
    let server = servers::server_type(crate::client::ServerProtocol::Quarm);
    let mut features = Features::new(server, "Tester", eq_network_game::food::AutoEat::default());
    // Keep proving that posture and camping do not depend on movement,
    // even though the full Quarm policy now provides movement too.
    features
        .provided
        .retain(|feature| !feature.capabilities().contains(&Capability::Moving));
    assert!(!features.capabilities().contains(&Capability::Moving));
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    world.player.admit(testing::player(7));
    *world.admitted.write(&OWNER) = Some(Instant::now());
    let sit = ClientCommand::Posture(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(PostureCommand::Set {
            spawn_id: 7,
            posture: Posture::Sitting,
        }),
    );
    let camp = ClientCommand::Leave(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(LeaveCommand::Camp),
    );
    let before = Instant::now();
    let output = testing::run_on(server.wire(), |out| -> Result<()> {
        features.admitted(&mut world, out)?;
        assert!(features.handle(&sit, &mut world, out)?);
        assert!(features.handle(&camp, &mut world, out)?);
        // A duplicate request cannot reset the countdown or send twice.
        assert!(features.handle(&camp, &mut world, out)?);
        features.tick(before + Duration::from_secs(29), &mut world, out)
    });
    output.result.unwrap();
    assert_eq!(
        output.sent,
        [quarm::posture(7, Posture::Sitting).unwrap(), quarm::camp()]
    );
    assert_eq!(
        output.unreliable,
        Vec::<eq_network_game::command::EncodedCommand>::new()
    );
    assert!(world.body.position().is_none());
    let output = testing::run_on(server.wire(), |out| {
        features.tick(Instant::now() + Duration::from_secs(31), &mut world, out)
    });
    output.result.unwrap();
    assert_eq!(output.sent, [quarm::logout()]);
    let output = testing::run_on(server.wire(), |out| {
        features.observe(&Message::LoggedOut, &mut world, out)
    });
    output.result.unwrap();
    assert!(matches!(world.exit(), Some(ZoneExit::CharacterSelect)));
}

#[test]
fn quarm_standing_cancels_camp() {
    use super::super::feature::testing;
    use eq_network_game::{
        command::Posture,
        quarm,
        world::{CampStatus, WorldEvent},
    };
    let server = servers::server_type(crate::client::ServerProtocol::Quarm);
    let mut features = Features::new(server, "Tester", eq_network_game::food::AutoEat::default());
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    world.player.admit(testing::player(7));
    *world.admitted.write(&OWNER) = Some(Instant::now());
    let output = testing::run_on(server.wire(), |out| -> Result<()> {
        features.admitted(&mut world, out)?;
        features.handle(
            &ClientCommand::Leave(
                Stamp {
                    session_id: 5,
                    created: Instant::now(),
                }
                .on(LeaveCommand::Camp),
            ),
            &mut world,
            out,
        )?;
        features.handle(
            &ClientCommand::Posture(
                Stamp {
                    session_id: 5,
                    created: Instant::now(),
                }
                .on(PostureCommand::Set {
                    spawn_id: 7,
                    posture: Posture::Standing,
                }),
            ),
            &mut world,
            out,
        )?;
        features.tick(Instant::now() + Duration::from_secs(40), &mut world, out)
    });
    output.result.unwrap();
    assert_eq!(
        output.sent,
        [quarm::camp(), quarm::posture(7, Posture::Standing).unwrap()]
    );
    assert!(output.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::Camp(CampStatus::Abandoned { .. }))
    )));
    assert!(world.exit().is_none());
}
#[test]
#[allow(clippy::too_many_lines)] // One policy/decode/consent/admission regression flow.
fn p99_group_policy_dispatch_preserves_consent_admission_and_native_modes() {
    use super::super::feature::testing;
    use crate::client::ServerProtocol;
    use eq_network_game::{
        group::{self, GroupUpdate},
        world::{Capability, WorldEvent},
    };
    let server = servers::server_type(ServerProtocol::Project1999);
    let mut features = Features::new(server, "Tester", eq_network_game::food::AutoEat::default());
    assert!(features.capabilities().contains(&Capability::Grouping));
    let mut world = World::new(5);
    let mut player = testing::player(7);
    player.name = "Tester".into();
    world.player.admit(player);
    *world.admitted.write(&OWNER) = Some(Instant::now());
    let invite_packet = group::invite("Tester", "Leader").unwrap();
    let offered = testing::run_on(server.wire(), |out| {
        hear(
            server
                .wire()
                .messages(0x12d6, &invite_packet.body, server.item_rules()),
            &mut features,
            &mut world,
            out,
            true,
        )
    });
    offered.result.unwrap();
    assert_eq!(offered.sent, []);
    let invitation_id = offered.events.iter().find_map(|event| match event {
        ClientEvent::World(WorldEvent::Group(GroupUpdate::Invited { id, .. })) => *id,
        _ => None,
    });
    assert!(invitation_id.is_some());
    let accept = ClientCommand::Group(Stamp::now(5).on(GroupCommand::Follow {
        inviter: "Leader".into(),
        invitation_id,
    }));
    assert_eq!(
        features
            .provided
            .iter()
            .filter(|feature| feature.owns(&accept))
            .count(),
        1
    );
    let stale = ClientCommand::Group(Stamp::now(4).on(GroupCommand::Follow {
        inviter: "Leader".into(),
        invitation_id,
    }));
    let stale_out = testing::run_on(server.wire(), |out| {
        let reason = features
            .refusal(&stale, &world, Instant::now())
            .expect("old admission is refused");
        actions::refuse(&stale, reason, out.log)
    });
    stale_out.result.unwrap();
    assert_eq!(stale_out.sent, []);
    assert_eq!(features.refusal(&accept, &world, Instant::now()), None);
    let answered = testing::run_on(server.wire(), |out| {
        features.handle(&accept, &mut world, out)
    });
    assert!(answered.result.unwrap());
    assert_eq!(answered.sent.len(), 1);
    assert_eq!(answered.sent[0].opcode, 0x42c9);
    assert!(!answered.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::Group(
            GroupUpdate::Members { .. } | GroupUpdate::Formed { .. }
        ))
    )));
    let mut roster = vec![0; 452];
    roster[..4].copy_from_slice(&7u32.to_le_bytes());
    roster[4..10].copy_from_slice(b"Tester");
    roster[68..74].copy_from_slice(b"Leader");
    roster[388..394].copy_from_slice(b"Leader");
    let members = testing::run_on(server.wire(), |out| {
        hear(
            server.wire().messages(0x2dd6, &roster, server.item_rules()),
            &mut features,
            &mut world,
            out,
            true,
        )
    });
    members.result.unwrap();
    assert_eq!(members.sent, []);
    let invite = ClientCommand::Group(Stamp::now(5).on(GroupCommand::Invite {
        name: "Other".into(),
    }));
    let nonleader = testing::run_on(server.wire(), |out| {
        features.handle(&invite, &mut world, out)
    });
    assert!(nonleader.result.unwrap());
    assert_eq!(nonleader.sent, []);
    assert!(nonleader.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::GroupAnswer(Admitted {
            event: GroupAnswer::Refused {
                string_id: Some(12267),
                ..
            },
            ..
        }))
    )));
    // A new admission builds a new owner; old consent cannot carry over.
    let mut next = Features::new(server, "Tester", eq_network_game::food::AutoEat::default());
    let mut next_world = World::new(6);
    let mut player = testing::player(8);
    player.name = "Tester".into();
    next_world.player.admit(player);
    *next_world.admitted = Some(Instant::now());
    assert!(next.refusal(&accept, &next_world, Instant::now()).is_some());
    let unassigned = ClientCommand::Group(Stamp::now(6).on(GroupCommand::Follow {
        inviter: "Leader".into(),
        invitation_id: None,
    }));
    let no_offer = testing::run_on(server.wire(), |out| {
        next.handle(&unassigned, &mut next_world, out)
    });
    assert!(no_offer.result.unwrap());
    assert_eq!(no_offer.sent, []);
    assert!(no_offer
        .events
        .iter()
        .any(|event| matches!(event, ClientEvent::World(WorldEvent::GroupAnswer(_)))));
    let malformed = testing::run_on(server.wire(), |out| {
        hear(
            server
                .wire()
                .messages(0x1b48, &[0; 128], server.item_rules()),
            &mut next,
            &mut next_world,
            out,
            true,
        )
    });
    malformed.result.unwrap();
    assert_eq!(malformed.sent, []);
}

#[test]
fn a_mac_silent_skill_update_is_the_player_s_only_for_their_spawn() {
    use eq_network_game::training::{SpawnSkill, EQMAC_SKILL_OPCODE};
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    let mut own = eq_network_game::message::eqmac(
        EQMAC_SKILL_OPCODE,
        &[7, 0, 0, 0, 30, 0, 0, 0, 51, 0, 0, 0],
    )
    .remove(0);
    assert!(matches!(
        own,
        Message::SpawnSkill(SpawnSkill {
            spawn_id: 7,
            skill_id: 30,
            value: 51
        })
    ));
    own_skill(&mut own, &world);
    assert!(matches!(
        own,
        Message::Event(WorldEvent::Skill {
            skill_id: 30,
            value: 51
        })
    ));
    let mut other = Message::SpawnSkill(SpawnSkill {
        spawn_id: 8,
        skill_id: 30,
        value: 51,
    });
    own_skill(&mut other, &world);
    assert!(matches!(other, Message::Unreadable { .. }));
}
#[test]
fn movement_counter_snapshot_is_not_a_gameplay_notice_or_after_command() {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    struct Hooks(Arc<AtomicUsize>);
    impl Feature for Hooks {
        fn notice(&mut self, _: &ClientCommand, _: &mut World, _: &mut Out<'_, '_>) -> Result<()> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }
        fn after_command(&mut self, _: &World) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
    let called = Arc::new(AtomicUsize::new(0));
    let mut features = Features {
        provided: vec![
            Box::new(Hooks(Arc::clone(&called))),
            Box::new(super::super::motion::Motion::new(true, false, None)),
        ],
        choices: vec![],
        server: eq_network_game::server_rules::Server::EqEmu,
        dialect: eq_network_game::GameDialect::Titanium,
        server_filters_at_once: false,
        gameplay_departures: false,
    };
    let mut world = World::new(5);
    *world.admitted.write(&OWNER) = Some(Instant::now());
    let output = super::super::feature::testing::run(|out| {
        features.handle(
            &ClientCommand::Motion(
                Stamp::now(5).on(MotionCommand::PacketSnapshot { request_id: 7 }),
            ),
            &mut world,
            out,
        )
    });
    assert!(output.result.unwrap());
    assert_eq!(called.load(Ordering::Relaxed), 0);
    assert_eq!(
        output.sent,
        Vec::<eq_network_game::command::EncodedCommand>::new()
    );
    assert_eq!(
        output.unreliable,
        Vec::<eq_network_game::command::EncodedCommand>::new()
    );
    assert!(matches!(
        output.events.as_slice(),
        [ClientEvent::MovementPacketSnapshot {
            session_id: 5,
            request_id: 7,
            sent: 0,
            ..
        }]
    ));
}

#[test]
fn sacrifice_wire_offer_only_becomes_answerable_on_the_offering_protocol() {
    use crate::client::{session::feature::testing, ServerProtocol};
    use eq_network_game::confirmations::{ConsentId, ConsentKind, SACRIFICE_OPCODE};

    let body: Vec<u8> = [581_u32, 7, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    for protocol in [ServerProtocol::EqEmu, ServerProtocol::Project1999] {
        let server = servers::server_type(protocol);
        let mut features =
            Features::new(server, "Tester", eq_network_game::food::AutoEat::default());
        let mut world = World::new(5);
        *world.admitted.write(&OWNER) = Some(Instant::now());
        let offered = testing::run(|out| {
            hear(
                read_messages(
                    server.wire(),
                    SACRIFICE_OPCODE,
                    &body,
                    eq_network_game::inventory::ItemRules::Takp,
                ),
                &mut features,
                &mut world,
                out,
                true,
            )
        });
        assert!(offered.result.unwrap().is_none());
        assert_eq!(
            offered.sent,
            [] as [eq_network_game::command::EncodedCommand; 0]
        );
        let question = offered.events.iter().find_map(|event| match event {
            ClientEvent::World(WorldEvent::SacrificeQuestion(question)) => Some(question),
            _ => None,
        });
        let id = if protocol == ServerProtocol::Project1999 {
            assert!(
                question.is_none(),
                "P99 policy must not issue an answerable question"
            );
            ConsentId {
                session_id: 5,
                kind: ConsentKind::Sacrifice,
                sequence: 1,
            }
        } else {
            question.expect("EQEmu must issue a scoped question").id
        };
        let commands = [ClientCommand::Consent(Stamp::now(5).on(
            ConsentCommand::Sacrifice {
                offer_id: id,
                accept: true,
            },
        ))];
        let answer =
            testing::run(|out| apply_commands_now(&commands, &mut features, &mut world, out, true));
        assert!(answer.result.unwrap().is_none());
        if protocol == ServerProtocol::Project1999 {
            assert_eq!(
                answer.sent,
                [] as [eq_network_game::command::EncodedCommand; 0]
            );
        } else {
            assert_eq!(answer.sent.len(), 1);
            assert_eq!(answer.sent[0].opcode, SACRIFICE_OPCODE);
            assert_eq!(
                answer.sent[0].body,
                [581_u32, 7, 1]
                    .into_iter()
                    .flat_map(u32::to_le_bytes)
                    .collect::<Vec<_>>()
            );
        }
    }
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one ordered receive and request fixture with its negative controls"
)]
fn raid_delegation_zone_delivery_preserves_server_roles_and_admission_on_both_titanium_policies() {
    use super::super::feature::testing;
    use eq_network_game::raid::{
        self,
        delegation::{Ranks, Role},
        RaidCommand, RaidMember, RaidUpdate,
    };
    for protocol in [
        crate::client::ServerProtocol::EqEmu,
        crate::client::ServerProtocol::Project1999,
    ] {
        let server = servers::server_type(protocol);
        let mut features =
            Features::new(server, "Tester", eq_network_game::food::AutoEat::default());
        let mut world = World::new(5);
        world.player.admit(testing::player(7));
        *world.admitted.write(&OWNER) = Some(Instant::now());
        let output = testing::run(|out| -> Result<()> {
            let mut setup = vec![RaidUpdate::Created {
                leader: "Tester".into(),
            }];
            for index in 0..18 {
                setup.push(RaidUpdate::Added(RaidMember {
                    name: if index == 0 {
                        "Tester".into()
                    } else {
                        format!("Member{index}")
                    },
                    group: None,
                    class: 2,
                    level: 30,
                    group_leader: false,
                }));
            }
            setup.extend([
                RaidUpdate::DelegationExpansion {
                    enabled: Some(true),
                },
                RaidUpdate::Leadership {
                    ranks: Some(Ranks {
                        main_assist: 1,
                        mark_npc: 1,
                    }),
                },
            ]);
            hear(
                setup
                    .into_iter()
                    .map(|update| Message::Event(WorldEvent::Raid(update)))
                    .collect(),
                &mut features,
                &mut world,
                out,
                true,
            )?;
            let command = |session_id| {
                ClientCommand::Raid(Stamp::now(session_id).on(RaidCommand::Delegate {
                    role: Role::MainAssist,
                    name: "member1".into(),
                }))
            };
            let wrong = command(4);
            testing::step(out);
            apply_commands(&[wrong], &mut features, &mut world, out, true)?;
            let future = ClientCommand::Raid(
                Stamp {
                    session_id: 5,
                    created: Instant::now() + Duration::from_secs(1),
                }
                .on(RaidCommand::Delegate {
                    role: Role::MainAssist,
                    name: "Member1".into(),
                }),
            );
            testing::step(out);
            apply_commands(&[future], &mut features, &mut world, out, true)?;
            let request = command(5);
            testing::step(out);
            apply_commands(
                &[request.clone(), request],
                &mut features,
                &mut world,
                out,
                true,
            )?;
            // Only a real incoming packet establishes the received role.
            let mut response = raid::delegation::request(Role::MainAssist, "Member1")?.body;
            response[20..24].copy_from_slice(&88u32.to_le_bytes());
            testing::step(out);
            hear(
                eq_network_game::message::titanium(raid::delegation::OPCODE, &response),
                &mut features,
                &mut world,
                out,
                true,
            )?;
            Ok(())
        });
        output.result.unwrap();
        assert_eq!(
            output.sent,
            [raid::delegation::request(Role::MainAssist, "Member1").unwrap()]
        );
        assert_eq!(
            output
                .events
                .iter()
                .filter(|event| matches!(
                    event,
                    ClientEvent::World(WorldEvent::Raid(RaidUpdate::Delegation(_)))
                ))
                .count(),
            1
        );
    }
}
/// Received Raid and entity setup for the ordinary feature-owner path.
fn raid_find_setup() -> Vec<Message> {
    use super::super::feature::testing;
    use eq_network_game::raid::{RaidMember, RaidUpdate};
    let mut messages = vec![Message::Event(WorldEvent::Raid(RaidUpdate::Created {
        leader: "Other".into(),
    }))];
    for index in 0..18 {
        messages.push(Message::Event(WorldEvent::Raid(RaidUpdate::Added(
            RaidMember {
                name: if index == 0 {
                    "Tester".into()
                } else {
                    format!("Member{index}")
                },
                group: None,
                class: 2,
                level: 30,
                group_leader: false,
            },
        ))));
    }
    messages.push(Message::Event(WorldEvent::Raid(
        RaidUpdate::DelegationExpansion {
            enabled: Some(true),
        },
    )));
    let mut bank = vec![0; 388];
    bank[0..4].copy_from_slice(&14u32.to_le_bytes());
    bank[244..248].copy_from_slice(&1u32.to_le_bytes());
    messages.extend(eq_network_game::message::titanium(
        eq_network_game::raid::UPDATE_OPCODE,
        &bank,
    ));
    let mut member = testing::spawn(8, eq_network_game::world::SpawnKind::Player);
    member.name = "Member1".into();
    member.hp_percent = Some(100);
    messages.push(Message::Event(WorldEvent::Spawns(vec![member])));
    messages
}

#[test]
fn raid_find_pc_zone_delivery_checks_queue_identity_on_both_titanium_policies() {
    use super::super::feature::testing;
    use eq_network_game::raid::{find_pc, RaidCommand};
    for protocol in [
        crate::client::ServerProtocol::EqEmu,
        crate::client::ServerProtocol::Project1999,
    ] {
        let server = servers::server_type(protocol);
        let mut features =
            Features::new(server, "Tester", eq_network_game::food::AutoEat::default());
        let mut world = World::new(5);
        world.player.admit(testing::player(7));
        *world.admitted.write(&OWNER) = Some(Instant::now());
        let before = world.player.as_ref().unwrap().position;
        let output = testing::run_on(server.wire(), |out| -> Result<()> {
            hear(raid_find_setup(), &mut features, &mut world, out, true)?;
            let command = |stamp: Stamp| {
                ClientCommand::Raid(stamp.on(RaidCommand::FindPc {
                    name: "member1".into(),
                    spawn_id: 8,
                }))
            };
            let wrong = command(Stamp::now(4));
            let future = command(Stamp {
                session_id: 5,
                created: Instant::now() + Duration::from_secs(1),
            });
            testing::step(out);
            apply_commands(&[wrong, future], &mut features, &mut world, out, true)?;
            let request = command(Stamp::now(5));
            testing::step(out);
            apply_commands(
                &[request.clone(), request],
                &mut features,
                &mut world,
                out,
                true,
            )?;
            Ok(())
        });
        output.result.unwrap();
        assert_eq!(
            output.sent,
            [find_pc::request(8, find_pc::Point::from_eq_position(before)).unwrap()]
        );
        assert_eq!(output.unreliable, []);
        assert_eq!(world.player.as_ref().unwrap().position, before);
        assert!(output
            .events
            .iter()
            .all(|event| !matches!(event, ClientEvent::World(WorldEvent::FindGeometry(_)))));
    }
}

#[test]
fn raid_find_pc_zone_geometry_is_received_only_in_current_admission_without_a_request() {
    use super::super::feature::testing;
    use eq_network_game::raid::find_pc::{self, Geometry};
    let body: Vec<_> = [1.0_f32, -2.0, 3.0, 4.0, 5.0, -6.0]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect();
    for protocol in [
        crate::client::ServerProtocol::EqEmu,
        crate::client::ServerProtocol::Project1999,
    ] {
        let server = servers::server_type(protocol);
        let mut features =
            Features::new(server, "Tester", eq_network_game::food::AutoEat::default());
        let mut world = World::new(5);
        let receive = |features: &mut Features, world: &mut World| {
            testing::run_on(server.wire(), |out| {
                hear(
                    read_messages(
                        server.wire(),
                        find_pc::REPLY_OPCODE,
                        &body,
                        eq_network_game::inventory::ItemRules::Takp,
                    ),
                    features,
                    world,
                    out,
                    true,
                )
            })
        };
        let unready = receive(&mut features, &mut world);
        assert!(unready.result.unwrap().is_none());
        assert!(unready
            .events
            .iter()
            .all(|event| !matches!(event, ClientEvent::World(WorldEvent::FindGeometry(_)))));
        world.player.admit(testing::player(7));
        *world.admitted.write(&OWNER) = Some(Instant::now());
        let admission = testing::run_on(server.wire(), |out| features.admitted(&mut world, out));
        admission.result.unwrap();
        assert!(admission
            .events
            .iter()
            .all(|event| !matches!(event, ClientEvent::World(WorldEvent::FindGeometry(_)))));
        let output = receive(&mut features, &mut world);
        assert!(output.result.unwrap().is_none());
        let geometries: Vec<_> = output
            .events
            .iter()
            .filter_map(|event| match event {
                ClientEvent::World(WorldEvent::FindGeometry(geometry)) => Some(geometry),
                _ => None,
            })
            .collect();
        assert!(matches!(
            geometries.as_slice(),
            [Admitted {
                session_id: 5,
                event: Geometry::Path { .. }
            }]
        ));
        assert_eq!(geometries[0].event, find_pc::decode(&body).unwrap());
        assert_eq!(output.sent, []);
        assert_eq!(output.unreliable, []);
    }
}

#[test]
fn raid_find_pc_zone_unready_command_cannot_send_or_move() {
    use super::super::feature::testing;
    use eq_network_game::raid::RaidCommand;
    let server = servers::server_type(crate::client::ServerProtocol::EqEmu);
    let mut features = Features::new(server, "Tester", eq_network_game::food::AutoEat::default());
    let mut world = World::new(5);
    let output = testing::run(|out| -> Result<()> {
        hear(raid_find_setup(), &mut features, &mut world, out, true)?;
        let command = ClientCommand::Raid(Stamp::now(5).on(RaidCommand::FindPc {
            name: "Member1".into(),
            spawn_id: 8,
        }));
        testing::step(out);
        apply_commands(&[command], &mut features, &mut world, out, true)?;
        Ok(())
    });
    output.result.unwrap();
    assert_eq!(output.sent, []);
    assert_eq!(output.unreliable, []);
    assert!(!world.ready());
}

fn leadership_body(opcode: u16, action: u32, len: usize, slot: usize) -> Vec<u8> {
    use eq_network_game::group;
    let mut body = vec![0; len];
    body[..4].copy_from_slice(&action.to_le_bytes());
    body[4..10].copy_from_slice(b"Tester");
    if opcode == group::UPDATE_OPCODE {
        body[68..74].copy_from_slice(if action == 1 { b"Tester" } else { b"Leader" });
        if action == 7 {
            body[388..394].copy_from_slice(b"Leader");
        }
    }
    if slot > 0 {
        body[slot] = 1;
    }
    body
}

#[test]
fn targets_target_rank_follows_rosters_during_admission_and_live_delivery() {
    use super::super::feature::testing;
    use eq_network_game::{
        group::{self, GroupUpdate},
        raid::{self, RaidUpdate},
        world::WorldEvent,
    };

    let server = servers::server_type(crate::client::ServerProtocol::EqEmu);
    for staged in [false, true] {
        let mut features =
            Features::new(server, "Tester", eq_network_game::food::AutoEat::default());
        let mut world = World::new(5);
        let mut player = testing::player(7);
        player.name = "Tester".into();
        *world.own_spawn = Some(7);
        world.player.admit(player);
        let ready = |features: &mut Features, world: &mut World, out: &mut Out<'_, '_>| {
            *world.admitted.write(&OWNER) = Some(Instant::now());
            features.admitted(world, out)
        };
        let output = testing::run_on(server.wire(), |out| -> Result<()> {
            if !staged {
                ready(&mut features, &mut world, out)?;
            }
            for (opcode, action, len, slot) in [
                (group::UPDATE_OPCODE, 10u32, 452, 188),
                (raid::UPDATE_OPCODE, 14, 388, 248),
                (group::UPDATE_OPCODE, 7, 772, 508),
                (raid::UPDATE_OPCODE, 8, 72, 0),
                (raid::UPDATE_OPCODE, 14, 388, 248),
                (group::UPDATE_OPCODE, 10, 452, 0),
                (group::UPDATE_OPCODE, 1, 452, 188),
                (group::UPDATE_OPCODE, 10, 452, 188),
            ] {
                let body = leadership_body(opcode, action, len, slot);
                hear(
                    server.wire().messages(opcode, &body, server.item_rules()),
                    &mut features,
                    &mut world,
                    out,
                    true,
                )?;
            }
            if staged {
                ready(&mut features, &mut world, out)?;
            }
            Ok(())
        });
        output.result.unwrap();
        let group: Vec<_> = output
            .events
            .iter()
            .filter_map(|e| match e {
                ClientEvent::World(WorldEvent::Group(u)) => Some(u),
                _ => None,
            })
            .collect();
        assert!(
            matches!(
                group.as_slice(),
                [
                    GroupUpdate::Members { .. },
                    GroupUpdate::TargetsTargetRank { rank: Some(1) },
                    GroupUpdate::TargetsTargetRank { rank: Some(0) },
                    GroupUpdate::Left { member },
                ] if member == "Tester"
            ),
            "staged={staged} {group:?}"
        );
        let raid: Vec<_> = output
            .events
            .iter()
            .filter_map(|e| match e {
                ClientEvent::World(WorldEvent::Raid(u)) => Some(u),
                _ => None,
            })
            .collect();
        assert!(
            matches!(
                raid.as_slice(),
                [
                    RaidUpdate::Created { .. },
                    RaidUpdate::Leadership { ranks: Some(_) },
                    RaidUpdate::FindPcRank { rank: Some(0) },
                    RaidUpdate::TargetsTargetRank { rank: Some(1) },
                ]
            ),
            "staged={staged} {raid:?}"
        );
    }
}
