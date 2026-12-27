# Old names of grouped commands and answers

[API contract](../../API-CONTRACT.md#stamped-command-groups-and-admitted-answers)

`GameCommand` and `WorldEvent` once held every command and answer as a flat
variant of their own. This page maps those names to the groups they moved to,
for a host updating from the published 0.1.x line. It is a record of the move:
commands and answers added since are in each enum's rustdoc, not here. The
diagnostic names, capabilities, refusals and wire behaviour did not change
with the names.

## Commands

A flat command was named for its group and its command, as `GuildInvite` for
`GuildCommand::Invite`, and `GameCommand::name()` still gives that name.

| Group | Sub-commands |
| --- | --- |
| `Raid(Stamped<raid::RaidCommand>)` | `Invite`, `Accept`, `Decline`, `Leave`, `Lock`, `Move`, `MakeLeader`, `Remove` |
| `Guild(Stamped<guild::GuildCommand>)` | `RequestMotd`, `AnswerInvite`, `Invite`, `Remove`, `SetMotd`, `MakeLeader`, `Demote` |
| `Group(Stamped<group::GroupCommand>)` | `Invite`, `Follow`, `Decline`, `Disband` |
| `Bandolier(Stamped<bandolier::BandolierCommand>)` | `Save`, `Clear`, `Swap`, `SetPotion`, `ClearPotion` |
| `Corpse(Stamped<corpses::CorpseCommand>)` | `SetAutoConsent`, `Consent`, `Summon`, `Drag`, `Drop` |
| `Spellbook(Stamped<spells::SpellbookCommand>)` | `Swap`, `Scribe`, `Delete`, `Forget`, `Memorize`, `Poll`, `SetOptions` |
| `Advancement(Stamped<alternate_advancement::AdvancementCommand>)` | `Train`, `Activate`, `SetSplit` |
| `Listing(Stamped<listing::ListingCommand>)` | `ToggleAway`, `ToggleAnonymous`, `ToggleRoleplay` |
| `Looting(Stamped<loot::LootCommand>)` | `Open`, `Take`, `End` |
| `Social(Stamped<socials::SocialCommand>)` | `Random`, `Emote`, `SocialEmote`, `Assist`, `YellForHelp`, `Animate`, `ToggleStance` |
| `Task(Stamped<tasks::TaskCommand>)` | `Accept`, `DeclineAll`, `Cancel`, `AskHistory`, `ListTimers` |
| `Report(Stamped<reports::ReportCommand>)` | `Petition`, `Bug`, `Feedback` |
| `Merchant(Stamped<merchant::MerchantCommand>)` | `Shop`, `Buy`, `Sell`, `Observed` |
| `Trade(Stamped<exchange::TradeCommand>)` | `SetPolicy`, `Offer`, `OfferObserved`, `Review`, `AcceptReviewed`, `Accept`, `Cancel` |
| `Coins(Stamped<money::CoinCommand>)` | `Move`, `Destroy`, `Change`, `Split`, `SetAutoSplit` |
| `Bazaar(Stamped<bazaar::BazaarCommand>)` | `Search`, `Welcome`, `Browse`, `EndBrowse` |
| `Duel(Stamped<confirmations::DuelCommand>)` | `Answer`, `Challenge`, `Decline` |
| `Inspect(Stamped<inspection::InspectCommand>)` | `Player`, `Spawn`, `SetNote` |
| `Who(Stamped<who::WhoCommand>)` | `Friends`, `All` |
| `Name(Stamped<names::NameCommand>)` | `RequestTitles`, `SetTitle`, `SetSurname` |
| `Casting(Stamped<spells::CastCommand>)` | `Spell`, `StopSong`, `Stop`, `Discipline`, `AskDisciplineReuse`, `KnightAbility`, `SetOptions` |
| `Container(Stamped<tradeskills::ContainerCommand>)` | `Open`, `Close`, `Combine` |
| `Poison(Stamped<poisons::PoisonCommand>)` | `Apply`, `Wait` |
| `Consent(Stamped<confirmations::ConsentCommand>)` | `Sacrifice`, `Translocate` |
| `Setting(Stamped<settings::SettingCommand>)` | `ServerFilters`, `ListPolls`, `ShowHelm`, `LookForGroup` |
| `Combat(Stamped<combat::CombatCommand>)` | `Consider`, `AutoAttack`, `Shield` |
| `Target(Stamped<targets::TargetCommand>)` | `Select`, `DepopLocalNpc` |
| `Posture(Stamped<command::PostureCommand>)` | `Set`, `Jump`, `FeignLanded` |
| `Zoning(Stamped<zoning::ZoningCommand>)` | `Arrival`, `CrossLine`, `FinishLocalPad` |
| `Leave(Stamped<zoning::LeaveCommand>)` | `Camp`, `AtOnce` |
| `Food(Stamped<food::FoodCommand>)` | `Consume`, `ConsumeObserved`, `AutoEat` |
| `Door(Stamped<doors::DoorCommand>)` | `Click`, `Radii` |
| `Motion(Stamped<movement::MotionCommand>)` | `Configure`, `Options`, `SpeedInputs`, `PacketSnapshot`, `ClimbReach` |
| `Chat(Stamped<chat::ChatCommand>)` | `Channel`, `InAdmission` |
| `Item(Stamped<items::ItemCommand>)` | `InspectLink`, `Read`, `PickUp` |
| `Vitals(Stamped<control::VitalsCommand>)` | `HitPoints`, `BledOut` |
| `Hazard(Stamped<hazards::HazardCommand>)` | `Environmental`, `Liquid` |
| `Skill(Stamped<abilities::SkillCommand>)` | `Use`, `Track`, `Train` |
| `Answer(Stamped<confirmations::AnswerCommand>)` | `Resurrection`, `Popup` |
| `Boat(Stamped<boats::BoatCommand>)` | `Control` |
| `Pet(Stamped<pets::PetRequest>)` | `Order` |
| `Purchase(Stamped<purchases::PurchaseCommand>)` | `Points` |
| `Buff(Stamped<buffs::BuffCommand>)` | `DropInvisibility` |

These had other names, and their request types (`ItemUse`, `BeltUse`,
`InventoryMove`, `InventoryDestroy`, `InventoryDrop`, `RangedAttack`,
`MovementRequest` and `buffs::cancel::Request`) lost their `session_id` and
`created` fields to the stamp:

| Group | Sub-commands | Was |
| --- | --- | --- |
| `Inventory(Stamped<inventory::InventoryCommand>)` | `Use`, `UseBelt`, `Move`, `Destroy`, `Drop` | `UseItem`, `UseBeltItem`, `MoveInventory`, `DestroyItem`, `DropItem` |
| `Combat(Stamped<combat::CombatCommand>)` | `Ranged` joins the group | `RangedAttack` |
| `Buff(Stamped<buffs::BuffCommand>)` | `Cancel` joins the group | `CancelBuff` |
| `Step(Stamped<movement::StepCommand>)` | `Move`, `Swim`, `Ground` | `Move`, `SwimFrame`, `GroundFrame` |

## Answers

The admission moved from each event's `session_id` field to the envelope.

| Group | Answers | Were |
| --- | --- | --- |
| `TaskAnswer(Admitted<tasks::TaskAnswer>)` | `Described`, `StepUpdated`, `Concluded`, `Removed`, `Completed`, `Offered`, `History`, `Refused` | `TaskDescribed`, `TaskStepUpdated`, `TaskConcluded`, `TaskRemoved`, `CompletedTasks`, `TasksOffered`, `TaskHistory`, `TaskRefused` |
| `TargetAnswer(Admitted<targets::TargetAnswer>)` | `Sent`, `Changed`, `Rejected` | `TargetSent`, `TargetChanged`, `TargetRejected` |
| `ReportAnswer(Admitted<reports::ReportAnswer>)` | `Sent`, `Refused` | `ReportSent`, `ReportRefused` |
| `MerchantAnswer(Admitted<merchant::MerchantAnswer>)` | `Refused`, `Unanswered` | `MerchantRefused`, `MerchantUnanswered` |
| `CorpseAnswer(Admitted<corpses::CorpseAnswer>)` | `AutoConsentSent`, `Refused` | `CorpseAutoConsentSent`, `CorpseRefused` |
| `ListingAnswer(Admitted<listing::ListingAnswer>)` | `Set`, `Requested`, `Refused` | `ListingSet`, `ListingRequested`, `ListingRefused` |
| `CastAnswer(Admitted<spells::CastAnswer>)` | `Memorization`, `Pending`, `RequestUnconfirmed`, `LateBegin`, `SongStopUnconfirmed`, `Singing`, `SongStopped`, `Rejected`, `Cleared` | `MemorizationProgress`, `CastPending`, `CastRequestUnconfirmed`, `CastLateBegin`, `SongStopUnconfirmed`, `Singing`, `SongStopped`, `CastRejected`, `CastCleared` |
| `ZoningAnswer(Admitted<zoning::ZoningAnswer>)` | `LineZones`, `LineRejected`, `LocalPadRefused`, `DeathBind`, `TransferRejected` | `ZoneLineZones`, `ZoneLineRejected`, `LocalPadRefused`, `DeathBind`, `ZoneTransferRejected` |
| `AdvancementAnswer(Admitted<alternate_advancement::AdvancementAnswer>)` | `Updated`, `Refused` | `AlternateAdvancement`, `AlternateAdvancementRefused` |
| `AbilityAnswer(Admitted<abilities::AbilityAnswer>)` | `Used`, `Refused` | `AbilityUsed`, `AbilityRefused` |
| `BoatAnswer(Admitted<boats::BoatAnswer>)` | `Arrival`, `ControlState` | `Arrival`, `BoatControlState` |
| `HazardAnswer(Admitted<hazards::HazardAnswer>)` | `LiquidRevision`, `Reported` | `LiquidHazardRevision`, `HazardReported` |
| `SightAnswer(Admitted<vision::SightAnswer>)` | `Observer` | `ObserverSight` |
| `InventoryAnswer(Admitted<inventory::InventoryAnswer>)` | `ItemUse`, `Action` | `ItemUseAction`, `InventoryAction` |
| `DoorAnswer(Admitted<doors::DoorAnswer>)` | `Action` | `DoorAction` |
| `ObjectAnswer(Admitted<objects::ObjectAnswer>)` | `Action` | `ObjectAction` |
| `MotionAnswer(Admitted<movement::MotionAnswer>)` | `SpeedInputsRequired`, `State`, `Sent`, `Swim`, `Refused`, `OptionsApplied`, `OptionsRefused`, `Encumbrance` | `SpeedInputsRequired`, `MotionState`, `MotionSent`, `SwimState`, `MotionRefused`, `MovementOptionsApplied`, `MovementOptionsRefused`, `Encumbrance` |
| `PopupAnswer(Admitted<popups::PopupAnswer>)` | `Closed` | `PopupClosed` |
| `BandolierAnswer(Admitted<bandolier::BandolierAnswer>)` | `Refused` | `BandolierRefused` |
| `BazaarAnswer(Admitted<bazaar::BazaarAnswer>)` | `Refused` | `BazaarRefused` |
| `CombatAnswer(Admitted<combat::CombatAnswer>)` | `Request` | `CombatRequest` |
| `CoinAnswer(Admitted<money::CoinAnswer>)` | `PurseUncertain`, `AutoSplitSet`, `Refused` | `PurseUncertain`, `AutoSplitSet`, `CoinsRefused` |
| `PurchaseAnswer(Admitted<purchases::PurchaseAnswer>)` | `Points` | `PointPurchases` |
| `GuildAnswer(Admitted<guild::GuildAnswer>)` | `Refused` | `GuildRefused` |
| `LootAnswer(Admitted<loot::LootAnswer>)` | `Request` | `LootRequest` |
| `TradeAnswer(Admitted<exchange::TradeAnswer>)` | `Refused` | `ExchangeRefused` |
| `FoodAnswer(Admitted<food::FoodAnswer>)` | `Refused`, `ManualSubmitted` | `ConsumeRefused`, new local submission notice |
| `PoisoningAnswer(Admitted<poisons::PoisoningAnswer>)` | `Started`, `Interrupted`, `Refused` | `PoisonStarted`, `PoisonInterrupted`, `ApplyPoisonRefused` |
| `BindAnswer(Admitted<binding::BindAnswer>)` | `Refused` | `BindRefused` |
| `ChatAnswer(Admitted<chat::ChatAnswer>)` | `Refused`, `ChannelRefused` | `ChatRefused`, `ChatChannelRefused` |
| `PetAnswer(Admitted<pets::PetAnswer>)` | `Own`, `Refused` | `OwnPet`, `PetRefused` |
| `TrainingAnswer(Admitted<training::TrainingAnswer>)` | `Refused` | `TrainingRefused` |
| `OfferAnswer(Admitted<confirmations::OfferAnswer>)` | `ResurrectionRefused`, `SacrificeRefused`, `TranslocateRefused`, `DuelRefused` | `ResurrectionRefused`, `SacrificeRefused`, `TranslocateRefused`, `DuelRefused` |
| `GroupAnswer(Admitted<group::GroupAnswer>)` | `Refused` | `GroupRefused` |
| `InspectionAnswer(Admitted<inspection::InspectionAnswer>)` | `InspectedBy`, `Refused` | `InspectedBy`, `PlayerInspectionRefused` |
| `SocialAnswer(Admitted<socials::SocialAnswer>)` | `Refused` | `SocialRefused` |
| `ReadAnswer(Admitted<books::ReadAnswer>)` | `Refused` | `ReadRefused` |
| `CombineAnswer(Admitted<tradeskills::CombineAnswer>)` | `Refused` | `CombineRefused` |
| `ControlAnswer(Admitted<control::ControlAnswer>)` | `Stun`, `Unconscious`, `StunSaved` | `OwnStun`, `OwnUnconscious`, `StunSaved` |
| `KnightAnswer(Admitted<knights::KnightAnswer>)` | `Reuse` | `KnightReuse` |
| `DisciplineAnswer(Admitted<disciplines::DisciplineAnswer>)` | `Admission` | `DisciplineAdmission` |
