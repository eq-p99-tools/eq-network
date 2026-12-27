//! What differs between the servers a player can log in to.
//!
//! That is, beyond the packets their client generation speaks: one [`ServerRules`] value for
//! each server program, in a file of its own.
//!
//! Every rule says what it rests on ([`Basis`]), so a rule one server only
//! borrows from another is marked as such. A session is given its server's
//! value once, from the server the host chose, and hands it to the host with
//! [`WorldEvent::Entered`](crate::world::WorldEvent::Entered); code that acts
//! on a rule asks the value and never which server it is.
//!
//! To add a rule, give it a line in [`ServerRules`] and answer it for every
//! server. To add a server, name it in [`Server`] and answer every rule in a
//! new file beside the others: it doesn't build until all are answered.

use crate::{
    chat::LinkExpansion,
    inventory::{ItemRules, MoveRules},
    spell_tables::ProviderPolicy,
    GameDialect,
};
use serde::Serialize;
use std::time::Duration;

mod eqemu;
mod eqemu_rof2;
mod project1999;
mod quarm;
mod takp;

/// Declares the servers, so that none can be left out of [`Server::ALL`].
macro_rules! servers {
    ($($(#[$note:meta])* $name:ident,)+) => {
        /// A server program, by the rules it plays under.
        #[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
        #[serde(rename_all = "snake_case")]
        pub enum Server {
            $($(#[$note])* $name,)+
        }

        impl Server {
            /// Every server program.
            pub const ALL: [Self; [$(stringify!($name)),+].len()] = [$(Self::$name),+];
        }
    };
}

servers! {
    /// Project 1999.
    Project1999,
    /// A stock `EQEmu` server played with the Titanium client.
    EqEmu,
    /// A stock TAKP (`EQMacEmu`) server.
    Takp,
    /// Project Quarm.
    Quarm,
    /// A stock `EQEmu` server played with the `RoF2` client, a placeholder.
    EqEmuRof2,
}

impl Server {
    /// The server's rules.
    #[must_use]
    pub const fn rules(self) -> &'static ServerRules {
        match self {
            Self::Project1999 => &project1999::RULES,
            Self::EqEmu => &eqemu::RULES,
            Self::Takp => &takp::RULES,
            Self::Quarm => &quarm::RULES,
            Self::EqEmuRof2 => &eqemu_rof2::RULES,
        }
    }

    /// Whether the player is shown this world while playing on this server.
    /// A world another server names as its own never is: it would be played
    /// under the wrong rules.
    #[must_use]
    pub fn shows(self, world: &str) -> bool {
        self.rules().worlds.value.shows(world)
            && Self::owning(world).is_none_or(|owner| owner == self)
    }

    /// The server program a world is known to run, by its name.
    #[must_use]
    pub fn owning(world: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|server| match server.rules().worlds.value {
                Worlds::Every => false,
                named @ Worlds::StartingWith(_) => named.shows(world),
            })
    }

    /// The server's name, for a message to the player.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Project1999 => "Project 1999",
            Self::EqEmu => "EQEmu",
            Self::Takp => "TAKP",
            Self::Quarm => "Project Quarm",
            Self::EqEmuRof2 => "EQEmu with the RoF2 client",
        }
    }

    /// The client generation the server is played with.
    #[must_use]
    pub const fn dialect(self) -> GameDialect {
        match self {
            Self::Project1999 | Self::EqEmu => GameDialect::Titanium,
            Self::Takp | Self::Quarm => GameDialect::EqMac,
            Self::EqEmuRof2 => GameDialect::Rof2,
        }
    }
}

/// What a rule rests on, with the evidence in a few words.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Basis {
    /// The server's own source.
    ServerSource(&'static str),
    /// The client program played with the server, which decides it.
    ClientProgram(&'static str),
    /// Traffic or play watched on this server.
    Watched(&'static str),
    /// The project owner's choice.
    OwnerDecision(&'static str),
    /// Another server's answer or a guess, not checked on this one.
    Assumed(&'static str),
    /// Nothing asks for it on this server.
    Unused(&'static str),
}

impl Basis {
    /// The kind of evidence, in words for a reader.
    #[must_use]
    pub const fn kind(self) -> &'static str {
        match self {
            Self::ServerSource(_) => "server source",
            Self::ClientProgram(_) => "client program",
            Self::Watched(_) => "watched there",
            Self::OwnerDecision(_) => "owner's decision",
            Self::Assumed(_) => "assumed",
            Self::Unused(_) => "not used",
        }
    }

    /// The evidence.
    #[must_use]
    pub const fn evidence(self) -> &'static str {
        match self {
            Self::ServerSource(text)
            | Self::ClientProgram(text)
            | Self::Watched(text)
            | Self::OwnerDecision(text)
            | Self::Assumed(text)
            | Self::Unused(text) => text,
        }
    }
}

/// One rule as a server has it, and what that rests on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rule<T> {
    /// The server's answer.
    pub value: T,
    /// Why it is believed.
    pub basis: Basis,
}

/// A rule answered by the server's own source.
const fn source<T>(value: T, evidence: &'static str) -> Rule<T> {
    Rule {
        value,
        basis: Basis::ServerSource(evidence),
    }
}

/// A rule the client program decides.
const fn program<T>(value: T, evidence: &'static str) -> Rule<T> {
    Rule {
        value,
        basis: Basis::ClientProgram(evidence),
    }
}

/// A rule watched on the server itself.
const fn watched<T>(value: T, evidence: &'static str) -> Rule<T> {
    Rule {
        value,
        basis: Basis::Watched(evidence),
    }
}

/// A rule the project's owner chose.
const fn decided<T>(value: T, evidence: &'static str) -> Rule<T> {
    Rule {
        value,
        basis: Basis::OwnerDecision(evidence),
    }
}

/// A rule nobody has checked on this server.
const fn assumed<T>(value: T, evidence: &'static str) -> Rule<T> {
    Rule {
        value,
        basis: Basis::Assumed(evidence),
    }
}

/// A rule nothing asks for on this server.
const fn unused<T>(value: T, evidence: &'static str) -> Rule<T> {
    Rule {
        value,
        basis: Basis::Unused(evidence),
    }
}

/// One rule of a server, printed.
#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    /// The rule's name in [`ServerRules`].
    pub name: &'static str,
    /// What the rule answers.
    pub question: &'static str,
    /// The answer, as `Debug` prints it.
    pub value: String,
    /// What the answer rests on.
    pub basis: Basis,
}

/// Declares the rules, so that none can be left out of the printed list. The
/// first line of each is the question it answers; the rest is for the reader
/// of the code.
macro_rules! server_rules {
    ($(#[doc = $question:literal] $(#[doc = $note:literal])* $name:ident: $answer:ty,)+) => {
        /// How one server program plays, one answer to each question.
        #[derive(Clone, Debug, PartialEq)]
        pub struct ServerRules {
            /// The server whose rules these are.
            pub server: Server,
            $(#[doc = $question] $(#[doc = $note])* pub $name: Rule<$answer>,)+
        }

        impl ServerRules {
            /// Every rule in the order it is declared, printed.
            #[must_use]
            pub fn listed(&self) -> Vec<Listed> {
                vec![$(Listed {
                    name: stringify!($name),
                    question: $question.trim_ascii(),
                    value: format!("{:?}", self.$name.value),
                    basis: self.$name.basis,
                }),+]
            }
        }
    };
}

server_rules! {
    /// Which worlds of the login server's list the player is shown
    ///
    /// A login server shared with other servers lists worlds the player
    /// can't play on with this one. A world named as one server's own is
    /// never shown for another ([`Server::shows`]).
    worlds: Worlds,
    /// Which characters can be created
    ///
    /// None where the session creates none.
    creation: Option<crate::creation::Rules>,
    /// How a character is deleted
    ///
    /// A request only: whether it worked shows in the next list.
    deletion: Option<crate::deletion::Rules>,
    /// Whether the start zone is chosen right after creation
    ///
    /// The world then waits for the choice before the character enters.
    start_choice: bool,
    /// Whether the character list carries each character's look
    ///
    /// On `EQMac` its level and zone too. A front end draws a character at
    /// selection only where it does.
    character_preview: bool,
    /// A full turn in a saved profile's headings
    saved_heading_turn: f32,
    /// Whether the client reports the player's machine
    ///
    /// The original client's weekly report ([`crate::sysinfo`]), sent once
    /// after entering the world. It is identity traffic, so it goes only
    /// where the original client was watched sending it.
    system_info: bool,
    /// Whether the player can opt in to confirmation of list checks after any required input
    list_polls:bool,
    /// Whether the player can use item lists
    item_lists: bool,
    /// Where spell definitions come from
    spell_tables: ProviderPolicy,
    /// Whether a spell can be deleted from the spellbook
    spell_deletion: bool,
    /// Whether the spellbook reports changes in meditation
    report_meditation: bool,
    /// Whether options the original client lacks are offered
    ///
    /// Movement, memorization and casting faster or more permissive than the
    /// original client's
    /// ([`Capability::GameplayDepartures`](crate::world::Capability::GameplayDepartures)).
    /// Public servers need another look before a release.
    gameplay_departures: bool,
    /// Whether the client asks for a save after certain events
    event_saves: bool,
    /// What a close without a reason means
    peer_close: PeerClose,
    /// Whether an account stays taken after a logout until the zone closes
    ///
    /// The zone answers the logout first. Then it saves the character, tells
    /// the world server and closes the connection. The world server refuses
    /// the account for as long as it has not been told.
    held_until_close: bool,
    /// Whether a zone line inside the zone moves the player locally
    same_zone_line: bool,
    /// The zone number that stands for this zone when a bind move is approved
    ///
    /// None where the approval names the zone itself.
    same_zone_bind_reply: Option<u16>,
    /// Whether an unasked move to the bind point says the player died
    ///
    /// Before, or in place of, a death packet.
    bind_offer_means_death: bool,
    /// The effect flag that says a spell landed
    ///
    /// On the server's spell action, so that a front end can draw it.
    spell_landing_flag: Option<u8>,
    /// Whether an NPC's consider color is worked out from its level
    ///
    /// In place of the color the reply carries.
    considers_by_level: bool,
    /// How much the server grows an item link in chat
    ///
    /// Before its own limit on a message. None holds nothing back.
    chat_link_growth: Option<LinkExpansion>,
    /// What says an item in the Mac client's packets stacks
    ///
    /// It decides how an item is read, not what may be done with it.
    eqmac_item_records: ItemRules,
    /// Where items may go, and what silence after a move means
    ///
    /// The session checks moves by it and a front end plans them by it.
    inventory_moves: Option<MoveRules>,
    /// At how much food or drink the client eats or drinks by itself
    ///
    /// At that much or less. Only with the player's own option on.
    hungry_at: u32,
    /// Whether a split of coins is answered
    coin_split: CoinSplit,
    /// Whether looting needs an empty cursor
    loot_empty_cursor: bool,
    /// The least time between two item requests on a corpse
    ///
    /// The server ends the loot for one sent sooner.
    loot_item_pace: Option<Duration>,
    /// Which items may go into a world container
    station_items: StationItems,
    /// When a combine clears its container
    combine_clear: CombineClear,
    /// What a ranged attack needs to know of the skill
    ///
    /// None where the session offers no ranged attacks.
    ranged_rank: Option<RangedRank>,
    /// Whether the inventory waits for the bandage to leave it
    bandage_stock: BandageStock,
    /// How long Lay on Hands and Harm Touch take to come back
    ///
    /// Shown until the server says. None where the session has no such timer.
    knight_reuse: Option<Duration>,
    /// Whether a typed discipline is picked by name from the spell file
    ///
    /// Not from the list the server sends. The server then judges its use
    /// alone, and answers the bare command
    /// ([`CastCommand::AskDisciplineReuse`](crate::spells::CastCommand::AskDisciplineReuse)).
    disciplines_by_name: bool,
    /// Whether the server renames the start of some Luclin port spells
    luclin_port_begins: bool,
    /// What cancels a buff
    buff_cancel: BuffCancel,
    /// When a practice is paid for
    skill_training: SkillTraining,
    /// The hit points at which the client reports its own death
    ///
    /// None where the server names every death itself.
    own_death_report: Option<i32>,
    /// What a second consent does
    corpse_consent: CorpseConsent,
    /// Whether a dragged corpse can be dropped
    corpse_drop: bool,
    /// The least time between two corpse summons
    corpse_summon_pace: Option<Duration>,
    /// Which resurrection offers are shown
    resurrection_question: Questions,
    /// Who moves the player after a yes to a resurrection
    resurrection_yes: AfterYes,
    /// How long a resurrection offer waits
    ///
    /// The session then declines it.
    resurrection_wait: Duration,
    /// Which translocate offers are shown
    translocate_question: Questions,
    /// Who moves the player after a yes to a translocate
    translocate_yes: AfterYes,
    /// How long a translocate offer waits
    translocate_wait: Duration,
    /// How long a sacrifice offer waits
    ///
    /// None where the session takes no sacrifice offers.
    sacrifice_wait: Option<Duration>,
    /// How the answer to an assist is taken
    assist_answer: AssistAnswer,
    /// Which ends a roll may have
    roll_ends: RollEnds,
    /// How an emote's text is sent
    emote_text: EmoteText,
    /// What the client checks of a surname before asking
    ///
    /// None where every plain surname is asked for.
    surname_limits: Option<SurnameLimits>,
    /// When a change of anonymity counts
    anonymity_change: AnonymityChange,
    /// How group requests are sent
    group_requests: GroupRequests,
    /// Which pet orders are taken
    pet_orders: PetOrders,
    /// When a spell gem may be pressed again
    ///
    /// For the host, which paces its own presses; the session sends each.
    gem_press: GemPress,
}

/// How early a spell may be cast again after it was cast.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GemPress {
    /// Once the client program's own gem clocks have run out.
    WhenRefreshed,
    /// Earlier by the time the spell takes to cast, so that the cast ends as
    /// the spell is ready.
    WithinCastTime,
}

impl GemPress {
    /// Whether a press may go out before the spell is ready.
    #[must_use]
    pub const fn within_cast_time(self) -> bool {
        match self {
            Self::WithinCastTime => true,
            Self::WhenRefreshed => false,
        }
    }
}

/// The world containers and items the session combines with.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum StationItems {
    /// Every container, with whatever it takes.
    #[default]
    All,
    /// Ordinary stations, opened by a reply that matches their placement,
    /// with loose items whose every effect on the inventory is known.
    Ordinary,
}

impl StationItems {
    /// Whether only ordinary stations and ingredients are used.
    #[must_use]
    pub const fn ordinary_only(self) -> bool {
        match self {
            Self::Ordinary => true,
            Self::All => false,
        }
    }
}

/// When the server empties a world container it combined in, beside the reset
/// that ends the combine.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CombineClear {
    /// After the reset, so one may still come once the combine has ended.
    AfterReset,
    /// Before the reset, which leaves none to come.
    BeforeReset,
}

impl CombineClear {
    /// Whether the reset is the combine's last news.
    #[must_use]
    pub const fn reset_is_last(self) -> bool {
        match self {
            Self::BeforeReset => true,
            Self::AfterReset => false,
        }
    }
}

/// Whether the session follows the bandage out of the inventory.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BandageStock {
    /// The inventory waits until the bandage is seen to leave it, and a
    /// bandage must be known to be there.
    Followed,
    /// The server's own inventory updates say all there is to know.
    Unwatched,
}

impl BandageStock {
    /// Whether the inventory waits.
    #[must_use]
    pub const fn followed(self) -> bool {
        match self {
            Self::Followed => true,
            Self::Unwatched => false,
        }
    }
}

/// When a practice takes its point and its coins, and under whose checks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SkillTraining {
    /// As the player asks, under the Titanium program's own checks.
    AtPress,
    /// Once the server reports the higher skill.
    OnSkillUp,
    /// The same, priced by the guildmaster's scale, with languages under the
    /// Mac program's checks and paid as the player asks.
    OnSkillUpMac,
}

impl SkillTraining {
    /// Whether a skill's practice is paid as the player asks.
    #[must_use]
    pub const fn at_press(self) -> bool {
        match self {
            Self::AtPress => true,
            Self::OnSkillUp | Self::OnSkillUpMac => false,
        }
    }

    /// Whether the guildmaster's scale and the Mac program's checks apply.
    #[must_use]
    pub const fn mac(self) -> bool {
        match self {
            Self::OnSkillUpMac => true,
            Self::AtPress | Self::OnSkillUp => false,
        }
    }
}

/// How the session takes the answer to an assist, which names only the
/// target.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AssistAnswer {
    /// Any number of assists at a time, each answer taken as it comes.
    Applied,
    /// One assist at a time, and an answer only for one that waits.
    OneAtATime,
    /// The same, and only while the player's target, the one assisted and
    /// the target named are all still as they were.
    Guarded,
}

/// The numbers a player may roll between.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RollEnds {
    /// Any two, as given.
    Open,
    /// From 0 to 32000, the lower first.
    UpTo32000,
}

impl RollEnds {
    /// The highest number, where there is one.
    #[must_use]
    pub const fn highest(self) -> Option<u32> {
        match self {
            Self::Open => None,
            Self::UpTo32000 => Some(32_000),
        }
    }
}

/// How the text of an emote goes to the server.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EmoteText {
    /// As the player typed it.
    AsTyped,
    /// With the escapes of ordinary chat.
    Escaped,
}

impl EmoteText {
    /// Whether the text takes the escapes of ordinary chat.
    #[must_use]
    pub const fn escaped(self) -> bool {
        match self {
            Self::Escaped => true,
            Self::AsTyped => false,
        }
    }
}

/// What the client checks of a surname, beside its characters.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SurnameLimits {
    /// The lowest level that may take one.
    pub level: u8,
    /// The most characters it may have.
    pub longest: usize,
}

/// What the player's request to end a buff is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BuffCancel {
    /// The Titanium program's two packets, the fade and then the cleared slot.
    FadeThenClear,
    /// One Titanium record of the buff as it stands.
    OneRecord,
    /// The Mac program's 20-byte record.
    MacRecord,
}

/// What a consent to someone who already has it does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CorpseConsent {
    /// Nothing: a consent is given and taken back by requests of their own.
    GivenAndTaken,
    /// Takes it back, so there is no request to take one back.
    Toggles,
}

/// Which of the server's questions reach the player.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Questions {
    /// Those that name a spell and where it leads, and no repeat of one.
    Addressed,
    /// Every one.
    Any,
}

impl Questions {
    /// Whether a question must name its spell and where it leads.
    #[must_use]
    pub const fn addressed(self) -> bool {
        match self {
            Self::Addressed => true,
            Self::Any => false,
        }
    }
}

/// Who moves the player once they said yes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AfterYes {
    /// The server, as for any other move.
    ServerMoves,
    /// The client, once the server completes the offer the player took.
    ClientFollows,
}

impl AfterYes {
    /// Whether the session follows the completion of the offer taken.
    #[must_use]
    pub const fn client_follows(self) -> bool {
        match self {
            Self::ClientFollows => true,
            Self::ServerMoves => false,
        }
    }
}

/// When the player's new anonymity is told to the host as theirs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AnonymityChange {
    /// Once the server reports it, under the Titanium program's own rules for
    /// what may follow what.
    WhenReported,
    /// As soon as it is asked for.
    AtOnce,
}

/// The packets group requests go in.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GroupRequests {
    /// The Titanium program's own, once the server reported the membership.
    Native,
    /// Those stock `EQEmu`, TAKP and Quarm read, at any time.
    Stock,
}

/// What the server says after the player splits coins with the group.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CoinSplit {
    /// Only the player's own share, once it goes through. A refusal says
    /// nothing.
    Silent,
    /// A refusal, or what each kind of coin came to; one split at a time.
    Answered,
}

/// What must be known of a skill before a ranged attack is sent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RangedRank {
    /// Nothing: the server checks the cap of the class and level, which the
    /// profile does not carry. The rank it reports can be zero for a first
    /// use it allows.
    ServerCap,
    /// A positive rank in the profile.
    ReportedRank,
}

/// The pet orders a server takes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PetOrders {
    /// The classic ones
    /// ([`PetCommand::in_classic_order_set`](crate::pets::PetCommand::in_classic_order_set)).
    Classic,
    /// Every one.
    Expanded,
    /// Those TAKP and Quarm know
    /// ([`PetCommand::on_eqmac`](crate::pets::PetCommand::on_eqmac)).
    EqMac,
}

impl PetOrders {
    /// Whether the server takes the order.
    #[must_use]
    pub const fn allows(self, order: crate::pets::PetCommand) -> bool {
        match self {
            Self::Classic => order.in_classic_order_set(),
            Self::Expanded => true,
            Self::EqMac => order.on_eqmac(),
        }
    }
}

/// The worlds of a login server's list that belong to a server.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Worlds {
    /// Every world listed that isn't named as another server's.
    Every,
    /// Those whose lowercased name starts with one of these.
    StartingWith(&'static [&'static str]),
}

impl Worlds {
    /// Whether the world of this name is the server's.
    #[must_use]
    pub fn shows(self, name: &str) -> bool {
        match self {
            Self::Every => true,
            Self::StartingWith(starts) => {
                let name = name.to_lowercase();
                starts.iter().any(|start| name.starts_with(start))
            }
        }
    }
}

/// What it means that the server closed the connection without a reason.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PeerClose {
    /// The camp the player finished is done; any other time, a failure.
    CampDone,
    /// The connection failed.
    Failure,
}

#[cfg(test)]
mod tests;
