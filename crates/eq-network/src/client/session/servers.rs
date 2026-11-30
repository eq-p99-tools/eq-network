//! What each server type offers in the zone, and what differs between servers
//! that speak the same client generation.
//!
//! Every part of the game is a feature a [`ServerType`] may have, each absent
//! unless the server type implements it. The zone session builds only the
//! features its server type provides, so a new server type starts as an empty
//! implementation with every feature off, and gains them one at a time. Each
//! server type also names the client generation's [`Wire`] it speaks, which
//! its features sit on: P99 and `EQEmu` share Titanium's yet differ in their
//! features.
//!
//! A server type offers each feature it provides, or leaves it to the
//! player where its own client keeps the feature off ([`leave_to_player`]):
//! the session then lists what the feature lets the player do among the
//! player's choices, and a front end offers it only once the player turns it
//! on.

use anyhow::Result;

use super::{
    abilities::Abilities,
    bandolier::Bandolier,
    bleeding::{BleedingOut, ItemCount},
    buffs::Buffs,
    camp::Camp,
    casting::Casting,
    character::Character,
    clock::Clock,
    combat::Combat,
    confirmations::{Sacrifice, Translocate},
    control::Stuns,
    corpses::Corpses,
    creation::{self, Creation},
    dialogs::Dialogs,
    doors::Doors,
    entities::Entities,
    exchange::Exchanges,
    feature::Feature,
    groups::Groups,
    guilds::Guilds,
    hazards::Hazards,
    hiding::HideAnswer,
    inventory::{Allowances, Belongings},
    listing::{Helm, Listing, Looking},
    looting::Looting,
    map::Map,
    motion::Motion,
    objects::GroundObjects,
    offers::MerchantOffers,
    pets::{PetOrderSet, Pets},
    posture::Stances,
    raids::Raids,
    reading::Reading,
    resurrection::Resurrection,
    shielding::Shielding,
    socials::{Socials, Surnames, Titles},
    spellbook::{Edits, Spellbook},
    talk::Talk,
    targeting::Targeting,
    ticks::{Marks, Regeneration, Ticks},
    tracking::Tracking,
    tradeskills::Tradeskills,
    training::Training,
    transfers::{Home, Transfers},
    who::{FriendsWho, PacedWho, Who},
    wire::{EqMac, Rof2, Titanium, Wire},
    CharacterSession, Events, ServerProtocol, ZoneExit,
};
use crate::p99::{self, WorldCodec};
use eq_network_game::{
    abilities::Ability,
    chat::LinkExpansion,
    hazards::Hazard,
    inventory::{ItemRules, MoveRules},
    merchant::Quotes,
    GameDialect,
};

/// What a zone session builds its features with.
pub(super) struct Setup<'a> {
    /// The player's name, which the transfers feature reads the server's
    /// answers by.
    pub(super) character: &'a str,
    /// What the session may eat and drink on its own.
    pub(super) auto_eat: eq_network_game::food::AutoEat,
    /// The connection is constrained to local endpoints.
    pub(super) local_only: bool,
    /// The character's chat server link, where the zone session has one.
    pub(super) chat: Option<std::sync::Arc<super::chat_link::ChatLink>>,
    /// The character's one pace for all chat, kept across zones
    /// (recording checklist 6.523).
    pub(super) chat_pace: super::chat_pace::SharedPace,
    /// Received guild names bound to this character's offered destination.
    pub(super) guild_roster: super::guilds::RosterTransfer,
}

impl<'a> Setup<'a> {
    /// The setup for a zone session of this character.
    pub(super) fn new(character: &'a str, auto_eat: eq_network_game::food::AutoEat) -> Self {
        Self {
            character,
            auto_eat,
            local_only: false,
            chat: None,
            chat_pace: super::chat_pace::SharedPace::default(),
            guild_roster: super::guilds::RosterTransfer::default(),
        }
    }
}

/// A feature as a server type provides it, ready for the zone session.
pub(super) type Provided = Option<Provision>;

/// A feature a server type provides, and how the session lists it.
pub(super) struct Provision {
    /// The feature.
    pub(super) feature: Box<dyn Feature>,
    /// Whether the server type leaves it to the player rather than offering
    /// it.
    pub(super) choice: bool,
}

/// A feature the server type offers.
#[allow(
    clippy::unnecessary_wraps,
    reason = "a server type's accessors return it as it is"
)]
fn offer(feature: Box<dyn Feature>) -> Provided {
    Some(Provision {
        feature,
        choice: false,
    })
}

/// A feature the server type leaves to the player, as its own client keeps
/// it off: the session lists what it lets the player do among the player's
/// choices, and runs it all the same.
///
/// Only for a feature that sends and hears nothing, such as the map: the
/// session never hears whether the player turned it on, so it would take a
/// left feature's commands either way (eq-network#86).
#[allow(
    clippy::unnecessary_wraps,
    reason = "a server type's accessors return it as it is"
)]
fn leave_to_player(feature: Box<dyn Feature>) -> Provided {
    Some(Provision {
        feature,
        choice: true,
    })
}

/// A server type: the client generation it speaks, what differs from other
/// servers that speak it, and the features it offers, each absent unless it
/// implements them.
pub(super) trait ServerType: Sync {
    /// The client generation's packets the server speaks.
    fn wire(&self) -> &'static dyn Wire;

    /// Enable a classic level estimate in place of the received NPC color.
    /// Each server needs its own evidence for selecting this estimate.
    fn consider_npcs_by_level(&self) -> bool {
        false
    }

    /// How the server's chat handler grows Titanium item links before its own
    /// buffer limit, where that is known. None adds no host-side budget.
    fn titanium_chat_link_expansion(&self) -> Option<LinkExpansion> {
        None
    }

    /// Placement rules shared by worker validation and host projections.
    /// An unconfigured server type offers no inventory movement policy.
    fn inventory_move_rules(&self) -> Option<MoveRules> {
        None
    }

    /// How the server interprets shared `EQMac` inventory records. This
    /// affects decoding only; offering inventory actions is independent.
    fn item_rules(&self) -> ItemRules {
        ItemRules::Takp
    }

    /// Spell-ID registration and replay, if this server sends them. This
    /// policy delivers facts only; installed snapshots remain host-owned.
    fn spell_tables(&self) -> Option<&'static dyn super::spell_tables::Policy> {
        None
    }

    /// Protects a world connection, from the login body sent to it: P99's
    /// world approval, encrypted file manifests and checksum answers, and
    /// spawns encrypted with the login session key.
    ///
    /// # Errors
    /// Returns an error when the login body cannot key the protection.
    fn protect(&self, _login_info: &[u8]) -> Result<Option<Box<dyn Shield>>> {
        Ok(None)
    }

    /// Whether the server type plays on a world its login server lists, by
    /// the world's name: a login server shared with other servers lists
    /// worlds the player can't play on with this server type, which the
    /// player isn't shown.
    fn plays_on(&self, _world: &str) -> bool {
        true
    }

    /// A full turn in the headings a saved profile carries.
    fn profile_turn(&self) -> f32 {
        512.0
    }

    /// Whether the world expects the start-zone choice right after a
    /// character is created, before the character enters.
    fn start_choice(&self) -> bool {
        false
    }

    /// How the world creates characters, if it creates them for this
    /// server type.
    fn creation(&self) -> Option<&'static dyn Creation> {
        None
    }

    /// Native deletion request offered before zone admission; outcomes are list observations.
    fn deletion(&self) -> Option<eq_network_game::deletion::Rules> {
        None
    }

    /// Whether the world's character list is checked to carry each
    /// character's look, and on `EQMac` its level and zone, as the client
    /// generation's list lays them out; a front end draws a character at
    /// select only where it does. False until checked for this server type.
    fn character_preview(&self) -> bool {
        false
    }

    /// The effect flag of the spell action that says a spell landed on its
    /// target, so a front end can draw the landing; None until it is checked
    /// for this server type.
    fn spell_landing_flag(&self) -> Option<u8> {
        None
    }

    /// Whether the session tells this world what machine the player
    /// entered it on, the official client's weekly report
    /// ([`eq_network_game::sysinfo`]) sent once after entering the world.
    /// False until it is checked for this server type: the message is
    /// identity traffic, and a server type joins the list only when its
    /// official client has been watched sending it.
    ///
    /// [`eq_network_game::sysinfo`]: eq_network_game::sysinfo::SysInfo
    fn sends_system_info(&self) -> bool {
        false
    }

    /// Whether the session sends a server filter change at once
    /// ([`crate::world::Capability::ServerFiltersAtOnce`]): where the
    /// generation's official client sends it again on every change
    /// ([`eq_network_game::filters::sent_on_every_change`]), whatever the
    /// server. Elsewhere a change waits for the next zone-in.
    fn server_filters_at_once(&self) -> bool {
        eq_network_game::filters::sent_on_every_change(self.wire().dialect())
    }

    /// Whether this server policy recognizes P99 list notices and supports
    /// the separately opted-in presence reply. Recognition is source-backed;
    /// deployed server acceptance remains unverified.
    fn answers_list_polls(&self) -> bool {
        false
    }

    /// Whether this server policy offers the explicit gameplay departures
    /// ([`crate::world::Capability::GameplayDepartures`]: movement and memorization
    /// options the official client never takes). Every checked server type
    /// offers them while the owner tests them (2026-11-06); a departure on a
    /// public server is faster or more permissive than the official client,
    /// so narrowing this to the player's own servers is one override here,
    /// and a server type that does not offer them refuses the option
    /// commands.
    fn offers_gameplay_departures(&self) -> bool {
        true
    }

    /// Runs the character's stay in a zone: the shared zone session, with
    /// the features this server type provides.
    ///
    /// # Errors
    /// Returns an error when the zone connection or admission fails.
    fn zone(
        &self,
        context: &CharacterSession<'_>,
        shield: &mut Option<Box<dyn Shield>>,
        (host, port): (&str, u16),
        checksums: Vec<u8>,
        log: &mut Events<'_>,
    ) -> Result<ZoneExit> {
        super::zone::run(context, shield, host, port, checksums, log)
    }

    /// Casting memorized spells and using items' effects.
    fn casting(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Explicit cancellation, separate from casting and disabled by default.
    fn buff_cancellation(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Memorizing, scribing and forgetting spells.
    fn spellbook(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// The inventory, the bank, coins, merchants, and food and drink.
    fn inventory(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// How the player moves: walking, running, and on some
    /// servers jumps and falls.
    fn motion(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Own-player stun semantics, only where the native handler is verified.
    fn control(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Vessel acquire/release; absent where the server contract is unverified.
    fn boats(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Titanium's riding wire: naming the boat underfoot, zoning with a boat
    /// the server carries on, and arriving aboard it.
    fn riders(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Sitting, standing and ducking, separate from walking.
    fn posture(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// The player's own record: level, experience, vitals and the like.
    fn character(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// The zone's spawns.
    fn entities(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Choosing a target.
    fn targeting(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Considering and attacking.
    fn combat(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Looting corpses.
    fn looting(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Giving items to NPCs and trading with players.
    fn exchange(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Skills used from the Actions window, such as kick or hide.
    fn abilities(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Answering the server's end of the player's hiding, where the server
    /// keeps the player hidden until the client answers.
    fn hide_answer(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Speaking on the chat channels.
    fn talk(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Camping out to the character list.
    fn camp(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Opening doors.
    fn doors(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Items on the ground and the containers fixed in the zone.
    fn ground_items(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Zone lines, death and other transfers the server directs.
    fn transfers(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Reporting that the player bled out, where the server leaves such
    /// deaths to the client, at the HP it takes as death.
    fn bleeding_out(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// The time of day in Norrath.
    fn clock(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Asking the world who is online.
    fn who(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Consenting to, summoning and dragging corpses.
    fn corpses(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Commanding the player's pet.
    fn pets(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Training skills at a guildmaster.
    fn training(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Accepting or declining a resurrection.
    fn resurrection(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Accepting or declining a sacrifice.
    fn sacrifice(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Accepting or declining a translocate.
    fn translocate(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Accepting or declining another player's challenge to a duel.
    fn duel(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Reading books and notes.
    fn reading(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Combining in the player's own tradeskill containers.
    fn tradeskills(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// The in-game map.
    fn map(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// What a merchant pays for an item sold to them, offered where the
    /// server type's rule for it has been checked against the purse.
    fn merchant_offers(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Groups: invitations, joining, leaving and disbanding.
    fn groups(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Away, anonymous and roleplaying: how `/who` lists the player.
    fn listing(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Rolling dice, emoting and assisting.
    fn socials(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Asking for a last name: `/surname`.
    fn surnames(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// A Warrior's `/shield` of another player.
    fn shielding(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Asking for the titles the player may choose, and choosing one.
    fn titles(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Searching the Bazaar, read only. P99's era has no Bazaar, and
    /// `RoF2`'s search is unread. TAKP and Quarm offer the Mac-era search
    /// from their source (6.580, [`shared::eqmac_bazaar`]), not live yet:
    /// its row 6.580a stays open, and its first use on either server is
    /// attended. Stock `EQEmu` offers `offer(Box::new(Bazaar::titanium()))`
    /// once its local live row passes (6.550a).
    fn bazaar(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Browsing a trader's wares in the Bazaar, read only. It comes before
    /// the inventory, which takes a merchant's list from the same packets.
    /// Stock `EQEmu` alone has it on Titanium, as [`ServerType::bazaar`].
    /// No server offers it until the local live row passes (6.558a); then
    /// stock `EQEmu` offers `offer(Box::<Browsing>::default())`.
    fn trader_browsing(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// The profile's bandolier sets and potion belt, told at admission on
    /// Titanium, and saving and clearing them. No server takes the four
    /// commands until their local live rows pass (6.564 rows 1 to 5); then
    /// stock `EQEmu` alone offers `Bandolier::sending`, the swap once read
    /// R49-45 d too (6.566), and P99, whose era
    /// has no bandolier, never does.
    fn bandolier(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Raids: invitations, joining, declining and leaving.
    fn raids(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Reporting the damage the world does to the player, which the client
    /// works out: falls, and drowning, lava and freezing.
    fn hazards(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Read-only environmental AA facts; absent unless the server opts in.
    fn environmental_aa(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Admission-scoped point purchases, where the wire and backend are known.
    fn purchases(&self) -> Provided {
        None
    }

    /// The server's regeneration tick, learned from the packets the server
    /// sends at it, for a front end to show.
    fn ticks(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Showing or hiding the player's helm, where the client generation has
    /// the option.
    fn helm(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Saying the player looks for a group, `/lfg` (checklist 6.515).
    fn looking(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// The task journal stock `EQEmu` keeps (gap list section 5, checklist
    /// 6.546). P99, TAKP and Quarm have no tasks.
    fn journal(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Petitions, bug reports and feedback to the server's staff. A server
    /// type lists them only after its own live check, since a person reads
    /// each one (recording checklist 6.511).
    fn reports(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    fn dialogs(&self) -> Provided {
        None
    }

    /// Whether the server type opens a chat server link from the world's
    /// Titanium chat-channel offer (recording checklist 6.509).
    fn chat_channels(&self) -> bool {
        false
    }

    /// The chat server's channels, where the server type opens a link.
    fn channels(&self, setup: &Setup<'_>) -> Provided {
        setup
            .chat
            .clone()
            .filter(|_| self.chat_channels())
            .and_then(|link| {
                offer(Box::new(super::chat_link::Channels::new(
                    link,
                    std::sync::Arc::clone(&setup.chat_pace),
                )))
            })
    }

    /// Asking which of the player's friends are online.
    fn friends_who(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// The player's guild: its message of the day, invitations, and its
    /// officers' and leader's requests.
    fn guilds(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Tracking's window and following a spawn from it.
    fn tracking(&self, _setup: &Setup<'_>) -> Provided {
        None
    }

    /// Every feature the server type provides, in the order the zone session
    /// offers them each command, packet and timer.
    fn features(&self, setup: &Setup<'_>) -> Vec<Provision> {
        [
            self.control(setup),
            self.casting(setup),
            self.buff_cancellation(setup),
            self.spellbook(setup),
            self.trader_browsing(setup),
            self.inventory(setup),
            self.motion(setup),
            self.posture(setup),
            self.character(setup),
            self.entities(setup),
            self.boats(setup),
            self.riders(setup),
            self.targeting(setup),
            self.combat(setup),
            self.looting(setup),
            self.exchange(setup),
            self.abilities(setup),
            self.hide_answer(setup),
            self.talk(setup),
            self.camp(setup),
            self.doors(setup),
            self.ground_items(setup),
            self.transfers(setup),
            self.bleeding_out(setup),
            self.clock(setup),
            self.who(setup),
            self.friends_who(setup),
            self.guilds(setup),
            self.tracking(setup),
            self.corpses(setup),
            self.pets(setup),
            self.training(setup),
            self.resurrection(setup),
            self.sacrifice(setup),
            self.translocate(setup),
            self.duel(setup),
            self.reading(setup),
            self.tradeskills(setup),
            self.map(setup),
            self.merchant_offers(setup),
            self.groups(setup),
            self.listing(setup),
            self.socials(setup),
            self.surnames(setup),
            self.shielding(setup),
            self.titles(setup),
            self.bazaar(setup),
            self.bandolier(setup),
            self.raids(setup),
            self.hazards(setup),
            self.environmental_aa(setup),
            self.purchases(),
            self.ticks(setup),
            self.helm(setup),
            self.looking(setup),
            self.journal(setup),
            self.reports(setup),
            self.dialogs(),
            self.channels(setup),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

/// One protected connection's encryption and checks, keyed per world and
/// rekeyed per zone.
pub(in crate::client) trait Shield {
    /// Answers the world's approval challenge.
    ///
    /// # Errors
    /// Returns an error when the challenge is malformed.
    fn approve(&mut self, challenge: &[u8]) -> Result<Vec<u8>>;

    /// Decrypts a file manifest in place.
    ///
    /// # Errors
    /// Returns an error when the manifest is malformed.
    fn manifest(&mut self, body: &mut [u8]) -> Result<()>;

    /// Encrypts a file checksum answer in place.
    ///
    /// # Errors
    /// Returns an error when no manifest keyed the answer yet.
    fn answer(&self, body: &mut [u8]) -> Result<()>;

    /// Decrypts the file manifest a zone handoff carries.
    ///
    /// # Errors
    /// Returns an error when the handoff has no manifest.
    fn zone_manifest(&self, handoff: &[u8]) -> Result<Vec<u8>>;

    /// Rekeys for a zone from the zone entry sent to it.
    ///
    /// # Errors
    /// Returns an error when the entry is malformed.
    fn zone_entry(&mut self, entry: &[u8]) -> Result<()>;

    /// Decrypts the player's spawn and keys the zone's checksum answer from it.
    ///
    /// # Errors
    /// Returns an error when the spawn is malformed.
    fn player_spawn(&mut self, body: &mut [u8], session_key: &[u8]) -> Result<()>;

    /// Decrypts other spawns in place: `opcode` says whether the packet
    /// carries them.
    ///
    /// # Errors
    /// Returns an error without a session key.
    fn spawns(&self, opcode: u16, body: &mut [u8], session_key: &[u8]) -> Result<()>;
}

/// P99's V62 protection over Titanium.
impl Shield for WorldCodec {
    fn approve(&mut self, challenge: &[u8]) -> Result<Vec<u8>> {
        Self::approve(self, challenge)
    }

    fn manifest(&mut self, body: &mut [u8]) -> Result<()> {
        Self::manifest(self, body)
    }

    fn answer(&self, body: &mut [u8]) -> Result<()> {
        self.file_response(body)
    }

    fn zone_manifest(&self, handoff: &[u8]) -> Result<Vec<u8>> {
        Self::zone_manifest(self, handoff)
    }

    fn zone_entry(&mut self, entry: &[u8]) -> Result<()> {
        Self::zone_entry(self, entry)
    }

    fn player_spawn(&mut self, body: &mut [u8], session_key: &[u8]) -> Result<()> {
        p99::session_xor(body, session_key)?;
        self.zone_spawn(body)
    }

    fn spawns(&self, opcode: u16, body: &mut [u8], session_key: &[u8]) -> Result<()> {
        // New spawns and zone spawn batches; the XOR runs continuously over
        // the full batch, not per spawn.
        if matches!(opcode, 0x2e78 | 0x1860) {
            p99::session_xor(body, session_key)?;
        }
        Ok(())
    }
}

/// The features as built today, shared by the server types that provide
/// them; each server type still lists the ones it provides.
mod shared {
    use super::{
        Abilities, Ability, Allowances, Belongings, BleedingOut, Camp, Character, Clock, Combat,
        Corpses, Doors, Edits, Entities, Exchanges, Feature, GameDialect, GroundObjects, Groups,
        Hazard, Hazards, Helm, HideAnswer, Home, ItemCount, Listing, Looking, Looting, Map, Marks,
        MerchantOffers, Motion, MoveRules, PetOrderSet, Pets, Quotes, Raids, Reading, Resurrection,
        Sacrifice, ServerProtocol, Setup, Socials, Spellbook, Talk, Targeting, Ticks, Tradeskills,
        Training, Transfers, Translocate, Who,
    };

    pub(super) fn spellbook(edits: Edits) -> Box<dyn Feature> {
        Box::new(Spellbook::new(edits))
    }

    /// The inventory, whose items the player moves under the server type's
    /// rules, with what else it allows, and merchant packets priced as
    /// `quotes` says; the session eats as the player chose.
    pub(super) fn inventory_under(
        rules: MoveRules,
        quotes: Quotes,
        allows: Allowances,
        setup: &Setup<'_>,
    ) -> Box<dyn Feature> {
        Box::new(Belongings::under(rules, quotes, allows, setup.auto_eat))
    }

    /// Moving, with or without the falls the server takes, and jumps where
    /// it takes falls and the generation's notice of a jump is known;
    /// `spell_landing` is the server type's
    /// [`spell_landing_flag`](ServerType::spell_landing_flag), on which the
    /// player's speed inputs are asked for again.
    pub(super) fn motion(falls: bool, jumps: bool, spell_landing: Option<u8>) -> Box<dyn Feature> {
        Box::new(Motion::new(falls, jumps, spell_landing))
    }

    pub(super) fn character() -> Box<dyn Feature> {
        Box::<Character>::default()
    }

    pub(super) fn entities(dialect: GameDialect) -> Box<dyn Feature> {
        Box::new(Entities::new(dialect))
    }

    pub(super) fn targeting() -> Box<dyn Feature> {
        Box::new(Targeting)
    }

    /// Considering and attacking, with a notice before each change of the
    /// attack toggle where the client generation sends one.
    pub(super) fn combat(protocol: ServerProtocol) -> Box<dyn Feature> {
        Box::new(Combat::new(protocol))
    }

    pub(super) fn looting() -> Box<dyn Feature> {
        Box::<Looting>::default()
    }

    pub(super) fn exchange() -> Box<dyn Feature> {
        Box::<Exchanges>::default()
    }

    pub(super) fn titanium_exchange() -> Box<dyn Feature> {
        Box::new(Exchanges::titanium())
    }

    pub(super) fn abilities(listed: &'static [Ability]) -> Box<dyn Feature> {
        Box::new(Abilities::new(listed))
    }

    pub(super) fn abilities_with_self_bandage(listed: &'static [Ability]) -> Box<dyn Feature> {
        Box::new(Abilities::with_self_bandage(listed))
    }

    pub(super) fn hide_answer() -> Box<dyn Feature> {
        Box::new(HideAnswer)
    }

    pub(super) fn talk(setup: &Setup<'_>) -> Box<dyn Feature> {
        Box::new(Talk::new(std::sync::Arc::clone(&setup.chat_pace)))
    }

    pub(super) fn camp() -> Box<dyn Feature> {
        Box::<Camp>::default()
    }

    pub(super) fn doors() -> Box<dyn Feature> {
        Box::<Doors>::default()
    }

    pub(super) fn ground_items() -> Box<dyn Feature> {
        Box::<GroundObjects>::default()
    }

    /// The Mac-era Bazaar search, source-derived and not live (6.580):
    /// TAKP's and Quarm's `Client::Handle_OP_BazaarSearch` and
    /// `Client::SendBazaarResults` are the same.
    pub(super) fn eqmac_bazaar() -> Box<dyn Feature> {
        Box::new(super::super::bazaar::Bazaar::eqmac())
    }

    pub(super) fn eqmac_doors() -> Box<dyn Feature> {
        Box::new(Doors::eqmac())
    }

    pub(super) fn eqmac_ground_items() -> Box<dyn Feature> {
        Box::new(GroundObjects::for_generation(GameDialect::EqMac))
    }

    pub(super) fn transfers(setup: &Setup<'_>, home: Home) -> Box<dyn Feature> {
        Box::new(Transfers::new(setup.character, home))
    }

    /// Reporting a bleed-out at the HP the server takes as death, counting
    /// what the player's items add as the server does; with no count, no
    /// report goes out.
    pub(super) fn bleeding_out(threshold: i32, items: Option<ItemCount>) -> Box<dyn Feature> {
        Box::new(BleedingOut::new(threshold, items))
    }

    pub(super) fn clock() -> Box<dyn Feature> {
        Box::<Clock>::default()
    }

    pub(super) fn who() -> Box<dyn Feature> {
        Box::new(Who)
    }

    pub(super) fn corpses() -> Box<dyn Feature> {
        Box::<Corpses>::default()
    }

    pub(super) fn pets(orders: PetOrderSet) -> Box<dyn Feature> {
        Box::new(Pets::new(orders))
    }

    pub(super) fn training() -> Box<dyn Feature> {
        Box::<Training>::default()
    }

    pub(super) fn resurrection() -> Box<dyn Feature> {
        Box::<Resurrection>::default()
    }

    pub(super) fn sacrifice() -> Box<dyn Feature> {
        Box::<Sacrifice>::default()
    }

    pub(super) fn translocate(timeout: std::time::Duration) -> Box<dyn Feature> {
        Box::new(Translocate::new(timeout))
    }

    pub(super) fn reading() -> Box<dyn Feature> {
        Box::new(Reading)
    }

    pub(super) fn tradeskills() -> Box<dyn Feature> {
        Box::<Tradeskills>::default()
    }

    pub(super) fn forge_combines() -> Box<dyn Feature> {
        Box::new(Tradeskills::forge())
    }

    /// TAKP's and Quarm's combines and world containers, from both servers'
    /// `Object::HandleCombine` and `Object::HandleClick` (6.598).
    pub(super) fn eqmac_tradeskills() -> Box<dyn Feature> {
        Box::new(Tradeskills::eqmac())
    }

    pub(super) fn map() -> Box<dyn Feature> {
        Box::new(Map)
    }

    pub(super) fn merchant_offers() -> Box<dyn Feature> {
        Box::new(MerchantOffers)
    }

    pub(super) fn groups() -> Box<dyn Feature> {
        Box::<Groups>::default()
    }

    /// Away (where its update is known), anonymous and roleplaying.
    pub(super) fn listing(away_known: bool) -> Box<dyn Feature> {
        Box::new(Listing::new(away_known))
    }

    pub(super) fn socials() -> Box<dyn Feature> {
        Box::<Socials>::default()
    }

    pub(super) fn helm() -> Box<dyn Feature> {
        Box::new(Helm)
    }

    pub(super) fn looking() -> Box<dyn Feature> {
        Box::<Looking>::default()
    }

    pub(super) fn raids() -> Box<dyn Feature> {
        Box::<Raids>::default()
    }

    /// Reporting the hazards the server type takes from the client, each
    /// after a notice where the client generation sends one.
    pub(super) fn hazards(taken: &'static [Hazard], notice: bool) -> Box<dyn Feature> {
        Box::new(Hazards::new(taken, notice))
    }

    /// The tick, as the server type's marks show it.
    pub(super) fn ticks(marks: Box<dyn Marks>) -> Box<dyn Feature> {
        Box::new(Ticks::new(marks))
    }
}

/// The hazards the Titanium program reports itself, on any server it plays
/// on: falls, drowning and lava. It works a fall's damage out (0x420dec) and
/// reports it as `OP_EnvDamage` type 252 from the player's own spawn
/// (sitting 6, T2; R-s); 0x4bdb3c and 0x41d4ba build drowning (251) and
/// lava (250), and 0x41c905 sends each as a 31-byte `OP_EnvDamage` (R25).
/// `EQEmu` lowers a fall by the player's fall damage reductions and takes
/// drowning and lava as sent (`Client::Handle_OP_EnvDamage`).
///
/// The liquid amounts and their timing are the program's (read R49-3); the
/// host works them out. Inferred: that P99's server takes our reports, and
/// the damage record after each liquid one, as it takes the official
/// client's, since its own module hooks the fall routine and is not read
/// (recording checklist 6.332 for falls, 6.491 for drowning and lava; its
/// first use there is the attended liquid row). R25's door contact report
/// is not sent (6.491).
const TITANIUM_HAZARDS: [Hazard; 5] = [
    Hazard::Falling,
    Hazard::Drowning,
    Hazard::Lava,
    Hazard::ZoneHeat,
    // Velious water's cold, type 246, by the lava tick (reads R49-3 b and
    // R49-26; checklist 6.491d). `EQEmu` applies 246 like any other type.
    Hazard::Freezing,
];

/// The hazards TAKP takes from the client so far: falls. The `EQMac`
/// program reports one as `OP_EnvDamage` and then `OP_Damage` (from the
/// program, TAKP Batch 1 R3); `EQMacEmu`'s `Handle_OP_EnvDamage` does
/// nothing, and `Handle_OP_Damage` takes the amount once, cuts a fall by
/// the Acrobatics AA and multiplies it by the server's rule
/// (`zone/client_packet.cpp`, Settle results S1). Drowning waits for
/// swimming, and lava for its builder's read.
const TAKP_HAZARDS: [Hazard; 1] = [Hazard::Falling];

/// The starts of the lowercased names of the worlds P99 plays on, as Adam's
/// SSO login proxy keeps them.
const P99_WORLD_PREFIXES: [&str; 2] = ["project 1999", "an interesting"];

/// Project 1999: Titanium with V62 protection and 256-unit saved headings.
/// Falls and jumps follow the Titanium program; recorded P99 jump notices
/// match its empty packet (see `docs/public-server-gaps.md`).
struct Project1999;

impl ServerType for Project1999 {
    fn dialogs(&self) -> Provided {
        offer(Box::<Dialogs>::default())
    }

    /// The same Titanium program rides boats on P99; its riding wire is the
    /// program's own, not a server choice (reads R36, R36b).
    fn riders(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::<super::riders::Riders>::default())
    }

    fn resurrection(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Resurrection::project1999()))
    }

    fn translocate(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Translocate::project1999()))
    }

    fn training(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Training::project1999()))
    }

    /// The native fade and clear are a single explicit player action.
    fn buff_cancellation(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Buffs::project1999()))
    }

    /// Ordinary Titanium group senders and explicit consent (native
    /// 0x49d3cc/0x49d654/0x49d7b6/0x49d8bd), with roster state from
    /// 0x458738. Public P99 partner compatibility remains a separate check.
    fn groups(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Groups::titanium()))
    }

    /// Titanium's native inventory read path and a recorded P99 note exchange
    /// agree on window 0xff, kind and NUL-terminated item-derived text name.
    fn reading(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::reading())
    }

    fn tradeskills(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::forge_combines())
    }

    fn inventory_move_rules(&self) -> Option<MoveRules> {
        Some(MoveRules::EqEmu)
    }

    fn spell_tables(&self) -> Option<&'static dyn super::spell_tables::Policy> {
        Some(&super::spell_tables::P99)
    }

    fn posture(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Stances))
    }

    fn wire(&self) -> &'static dyn Wire {
        &Titanium
    }

    fn protect(&self, login_info: &[u8]) -> Result<Option<Box<dyn Shield>>> {
        Ok(Some(Box::new(WorldCodec::new(login_info)?)))
    }

    /// P99 logs in through `EQEmu`'s public login server, which lists every
    /// `EQEmu` world. By Adam's choice (2026-10-19), matching his SSO login
    /// proxy, P99 is shown only the worlds whose name, lowercased, starts
    /// with "project 1999" (each of P99's own worlds, whatever its color or
    /// rules) or "an interesting" ("An Interesting Hole", a test world that
    /// takes P99's client). Not an observation of the official client.
    fn plays_on(&self, world: &str) -> bool {
        let world = world.to_lowercase();
        P99_WORLD_PREFIXES
            .iter()
            .any(|prefix| world.starts_with(prefix))
    }

    fn profile_turn(&self) -> f32 {
        256.0
    }

    /// The official P99 client tells the world what machine it entered
    /// the world on: the 344-byte report, its wire form and the week's
    /// gate were all watched entering Green (2026-10-30), including the
    /// stamp landing in the installed `eqclient.ini`. The same gatherer
    /// sits in the program `EQEmu` worlds take, but no report has been
    /// watched leaving for them yet, so `EQEmu` keeps the default until
    /// one is; the `EQMac` types never showed it under wine.
    fn sends_system_info(&self) -> bool {
        true
    }

    fn answers_list_polls(&self) -> bool {
        true
    }

    fn creation(&self) -> Option<&'static dyn Creation> {
        Some(&creation::Classic)
    }

    fn deletion(&self) -> Option<eq_network_game::deletion::Rules> {
        Some(eq_network_game::deletion::Rules::Titanium)
    }

    /// Recorded Titanium lists agree with the following profiles and own
    /// spawns, including worn materials and tints. See the parity evidence.
    fn character_preview(&self) -> bool {
        true
    }

    /// A Bard's `/stopsong` sends what the Titanium program sends (read R16).
    fn casting(&self, _setup: &Setup<'_>) -> Provided {
        // Inferred local estimate (recording checklist 6.399) from the classic once-per-game-day reuse.
        // `/melody` is offered on P99 by Adam's word (11-23).
        offer(Box::new(
            Casting::with_titanium_combat(true, std::time::Duration::from_mins(72)).with_melody(),
        ))
    }

    /// Moving the book's spells works on P99 as on `EQEmu` (checked with the
    /// official client, 2026-10-03); deleting one does not there, so it
    /// stays off.
    fn spellbook(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::spellbook(Edits {
            deleting: false,
            moving: true,
        }))
    }

    /// Splitting and a banker's change send what the Titanium program sends
    /// (program read R6: 0x4848 from `/split`, 0x6a5b from the bank window's
    /// Change button); the server decides what it allows.
    fn inventory(&self, setup: &Setup<'_>) -> Provided {
        offer(shared::inventory_under(
            self.inventory_move_rules()?,
            Quotes::WithRate,
            Allowances {
                splitting: true,
                banker_change: true,
                ..Allowances::STANDARD
            },
            setup,
        ))
    }

    /// Asking which friends are online sends the Titanium program's request
    /// (program read R8, `/who all friends`).
    fn friends_who(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(FriendsWho))
    }

    /// The Titanium guild requests and answers the program sends (program
    /// read R11); the server checks who may do what.
    fn guilds(&self, setup: &Setup<'_>) -> Provided {
        offer(Box::new(Guilds::new(setup.guild_roster.clone())))
    }

    /// The Titanium program's track window and following (program reads
    /// R14, R15a); the server decides who is listed.
    fn tracking(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::<Tracking>::default())
    }

    /// The Titanium program's floor is whatever surface lies under the
    /// player, at any angle, and a step its floor drops away from falls
    /// (0x48a0fc, 0x48a2f4, 0x48b6c5; R-s), so P99 takes falls with the
    /// program's rules (sittings 6, 8g-8i; P99's own module present, not
    /// read). Eight recorded official P99 jumps use the existing empty
    /// notice and position updates. Their timing does not independently
    /// establish the arc: the shared client-derived physics remains an
    /// inference until a custom-client jump is checked there.
    fn motion(&self, _setup: &Setup<'_>) -> Provided {
        // Titanium packs wet and dry movement through the same position
        // sender (0x465244, 0x48aaa6). P99's client module passes 0x14cb,
        // which is observed in official P99 traffic. The bound is local;
        // wet animation, exact tuning and live swim acceptance remain open.
        offer(Box::new(
            Motion::new(true, true, self.spell_landing_flag()).with_swimming(),
        ))
    }

    /// Falls, drowning and lava, as the Titanium program reports them
    /// (6.332, 6.491).
    fn hazards(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::hazards(&TITANIUM_HAZARDS, false))
    }

    /// The AA facts the air counter reads, as on `EQEmu`. That P99's
    /// profile carries its AA bytes as `EQEmu`'s does is inferred (6.491);
    /// a selection whose definition never comes leaves the counter
    /// unworked, so nothing is reported from it.
    fn environmental_aa(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::<super::alternate_advancement::AlternateAdvancement>::default())
    }

    fn control(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Stuns))
    }

    fn character(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::character())
    }

    fn entities(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::entities(GameDialect::Titanium))
    }

    fn targeting(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::targeting())
    }

    fn combat(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::combat(ServerProtocol::Project1999))
    }

    fn looting(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::looting())
    }

    fn exchange(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::titanium_exchange())
    }

    fn abilities(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::abilities_with_self_bandage(&Ability::ALL))
    }

    fn talk(&self, setup: &Setup<'_>) -> Provided {
        offer(shared::talk(setup))
    }

    fn camp(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::camp())
    }

    fn doors(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::doors())
    }

    fn ground_items(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::ground_items())
    }

    fn transfers(&self, setup: &Setup<'_>) -> Provided {
        offer(shared::transfers(setup, Home::Offered))
    }

    fn clock(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::clock())
    }

    fn who(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::who())
    }

    /// Ordinary Titanium requests and received dice/assist/emote paths
    /// (6.404). The session guards the untagged assist answer.
    fn socials(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Socials::project1999()))
    }

    /// The Titanium AFK and anonymity appearance types (6.404).
    fn listing(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Listing::project1999()))
    }

    fn corpses(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::corpses())
    }

    fn pets(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::pets(PetOrderSet::Classic))
    }

    /// P99's own client keeps the in-game map off, which is right for P99;
    /// the player may still turn it on (Adam, 2026-10-02).
    fn map(&self, _setup: &Setup<'_>) -> Provided {
        leave_to_player(shared::map())
    }

    /// The Titanium profile's copy, told and never sent (6.559): P99's era
    /// has no bandolier, and its bytes there are unverified.
    fn bandolier(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Bandolier::reading()))
    }
}

/// A stock `EQEmu` server speaking Titanium, which takes the player's jumps
/// and falls.
struct EqEmu;

impl ServerType for EqEmu {
    fn purchases(&self) -> Provided {
        offer(Box::<super::purchases::Purchases>::default())
    }

    /// `EQEmu`'s world offers its chat server (`ucs`) when one runs. Project
    /// 1999 keeps the default, no link: withheld until Adam has attended a
    /// session there (his choice, 11-23), and it is not known to offer one.
    fn chat_channels(&self) -> bool {
        true
    }

    /// The AA requests, local only until the local live rows pass (6.547,
    /// 6.556; checklist 6.581); then a one-line follow-up lists them on
    /// every stock `EQEmu` session. Every session reads the facts, unlisted,
    /// so that the air counter works drowning out as on any Titanium server
    /// ([`TITANIUM_HAZARDS`], 6.491).
    fn environmental_aa(&self, setup: &Setup<'_>) -> Provided {
        if setup.local_only {
            offer(Box::new(
                super::alternate_advancement::AlternateAdvancement::listed(),
            ))
        } else {
            offer(Box::<super::alternate_advancement::AlternateAdvancement>::default())
        }
    }

    fn dialogs(&self) -> Provided {
        offer(Box::<Dialogs>::default())
    }

    fn buff_cancellation(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::<Buffs>::default())
    }

    fn titanium_chat_link_expansion(&self) -> Option<LinkExpansion> {
        Some(LinkExpansion::EQEMU_TITANIUM)
    }

    fn inventory_move_rules(&self) -> Option<MoveRules> {
        Some(MoveRules::EqEmu)
    }

    fn posture(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Stances))
    }

    fn wire(&self) -> &'static dyn Wire {
        &Titanium
    }

    /// `EQEmu` sends the spell action at a cast's completion with flag 0,
    /// and again for each target the spell lands on with flag 4
    /// (`Mob::SpellOnTarget`, its "success flag").
    fn spell_landing_flag(&self) -> Option<u8> {
        Some(4)
    }

    fn start_choice(&self) -> bool {
        true
    }

    /// Its list fills each character's look from the character's worn
    /// items (world/worlddb.cpp `GetCharSelectInfo`).
    fn character_preview(&self) -> bool {
        true
    }

    fn creation(&self) -> Option<&'static dyn Creation> {
        Some(&creation::Titanium)
    }

    fn deletion(&self) -> Option<eq_network_game::deletion::Rules> {
        Some(eq_network_game::deletion::Rules::Titanium)
    }

    fn casting(&self, _setup: &Setup<'_>) -> Provided {
        // EQEmu common/features.h: LayOnHandsReuseTime and HarmTouchReuseTime.
        // `/stopcast` is offered here only (held off P99 until checked there).
        offer(Box::new(
            Casting::with_titanium_combat(true, std::time::Duration::from_secs(4300))
                .with_cast_stop()
                .with_melody(),
        ))
    }

    fn spellbook(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::spellbook(Edits {
            deleting: true,
            moving: true,
        }))
    }

    fn inventory(&self, setup: &Setup<'_>) -> Provided {
        offer(shared::inventory_under(
            self.inventory_move_rules()?,
            Quotes::WithRate,
            Allowances {
                ground_drop: setup.local_only,
                splitting: true,
                banker_change: true,
                // `Client::OPMoveCoin`'s slot -1 (checklist 6.512); other
                // server types list it after their own live check.
                destroying_coins: true,
                ..Allowances::STANDARD
            },
            setup,
        ))
    }

    fn motion(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(
            Motion::new(true, true, self.spell_landing_flag()).with_swimming(),
        ))
    }

    /// `Client::Stun` sends Titanium's four-byte duration to the same native
    /// handler used on P99; zero retains that handler's minimum/overlap rules.
    fn control(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Stuns))
    }

    fn boats(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(super::boats::Boats::default()))
    }

    fn riders(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::<super::riders::Riders>::default())
    }

    fn character(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::character())
    }

    fn entities(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::entities(GameDialect::Titanium))
    }

    fn targeting(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::targeting())
    }

    fn combat(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::combat(ServerProtocol::EqEmu))
    }

    fn looting(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::looting())
    }

    fn exchange(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::titanium_exchange())
    }

    fn abilities(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::abilities(&Ability::ALL))
    }

    /// `EQEmu` keeps a player whose hiding it ended hidden until the
    /// Titanium client answers (`Client::CancelSneakHide`).
    fn hide_answer(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::hide_answer())
    }

    fn talk(&self, setup: &Setup<'_>) -> Provided {
        offer(shared::talk(setup))
    }

    fn camp(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::camp())
    }

    fn doors(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::doors())
    }

    fn ground_items(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::ground_items())
    }

    fn transfers(&self, setup: &Setup<'_>) -> Provided {
        offer(shared::transfers(setup, Home::Offered))
    }

    fn clock(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::clock())
    }

    fn who(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::who())
    }

    fn corpses(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Corpses::titanium_eqemu()))
    }

    fn pets(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::pets(PetOrderSet::Expanded))
    }

    fn training(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::training())
    }

    fn resurrection(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::resurrection())
    }

    /// Answered only on the player's word: a yes takes their life.
    fn sacrifice(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::sacrifice())
    }

    /// A player answer or the Titanium timeout closes the question. On a yes
    /// `EQEmu` moves the player itself (`Client::Handle_OP_Translocate`).
    fn translocate(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::translocate(super::confirmations::TITANIUM_TIMEOUT))
    }

    /// The Titanium program's duel (R49-6 a, e, h), from the read; not
    /// yet checked live (checklist 6.492). P99 waits for an attended row.
    fn duel(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::<super::duel::ProgramDuel>::default())
    }

    fn reading(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::reading())
    }

    fn tradeskills(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::tradeskills())
    }

    fn map(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::map())
    }

    /// `EQEmu`'s merchants pay the price times how many are sold (a charged
    /// item counts as one), times the merchant's modifier (one at neutral
    /// standing; 1 / (0.95 x the rate it opened with)), then times 0.95,
    /// each product cut to whole copper and never rounded up, as its
    /// `Handle_OP_ShopPlayerSell` stores each into a whole number. Three
    /// sales were checked at a neutral merchant.
    fn merchant_offers(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::merchant_offers())
    }

    /// Checked live on `EQEmu` with two characters.
    fn groups(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::groups())
    }

    /// Checked live on `EQEmu` with two characters.
    fn listing(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::listing(true))
    }

    /// The Titanium client's show-helm option (sitting 8f, read); `EQEmu`
    /// takes appearance type 43 from the player's own spawn
    /// (`Client::Handle_OP_SpawnAppearance`), not yet checked live.
    fn helm(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::helm())
    }

    /// Titanium's `OP_LFGCommand` as `Client::Handle_OP_LFGCommand` reads
    /// it, from source; not yet checked live (checklist 6.515). P99, TAKP
    /// and Quarm wait for their own checks.
    fn looking(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::looking())
    }
    /// The task journal as `TaskManager::SendActiveTaskToClient` and the
    /// senders around it build it, from source; not yet checked live
    /// (checklist 6.546).
    ///
    /// The player's task requests (checklist 6.555) only on a local
    /// session until the live row passes: a wrong acceptance can bring
    /// down a zone other players share.
    fn journal(&self, setup: &Setup<'_>) -> Provided {
        offer(Box::new(if setup.local_only {
            super::journal::Journal::with_requests()
        } else {
            super::journal::Journal::default()
        }))
    }

    /// Stock `EQEmu`'s `Handle_OP_Petition` and `Handle_OP_Bug`; feedback has
    /// no handler there and is dropped, as the official program's is.
    fn reports(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(super::reports::Reports::new(
            super::reports::Listed::EQEMU,
        )))
    }

    /// Checked live on `EQEmu` with two characters.
    fn socials(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::socials())
    }

    /// Asked and answered as `Client::Handle_OP_Surname` reads it, from
    /// source; not yet checked live (checklist 6.507). P99 waits for an
    /// attended check, and TAKP and Quarm for theirs: their encoder and
    /// answer are built and listed by no server type.
    fn surnames(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::<Surnames>::default())
    }

    /// Sent as `Client::Handle_OP_Shielding` reads it, from source; not
    /// yet checked live (checklist 6.517). P99 waits for an attended check.
    /// TAKP and Quarm send their own 2-byte shield (6.603 G2).
    fn shielding(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::<Shielding>::default())
    }

    /// Asked and chosen as `Client::Handle_OP_RequestTitles` and
    /// `Handle_OP_SetTitle` read them, from source; not yet checked live.
    /// P99, TAKP and Quarm have no title list.
    fn titles(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::<Titles>::default())
    }

    /// The Titanium profile's copy, told at admission (6.559). The saves
    /// and the belt, from source, wait for their live rows (6.564).
    fn bandolier(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Bandolier::reading()))
    }

    /// Checked live on `EQEmu` with two characters.
    fn raids(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::raids())
    }

    /// `Client::Handle_OP_FriendsWho` hands the list to the world, which
    /// answers with an ordinary who listing (`ClientList::SendFriendsWho`).
    fn friends_who(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(FriendsWho))
    }

    /// The Titanium guild requests `EQEmu`'s `zone/client_packet.cpp`
    /// handlers take; the server checks who may do what.
    fn guilds(&self, setup: &Setup<'_>) -> Provided {
        offer(Box::new(Guilds::new(setup.guild_roster.clone())))
    }

    /// `Client::Handle_OP_Track` answers with the list, `Handle_OP_TrackTarget`
    /// records the spawn followed, and `Handle_OP_TrackUnknown` ignores the
    /// press's second message.
    fn tracking(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::<Tracking>::default())
    }

    fn hazards(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::hazards(&TITANIUM_HAZARDS, false))
    }

    /// `EQEmu` regenerates the player's HP, mana and endurance on the tick
    /// and reports each as it changes, so the tick shows while any of them
    /// regenerates.
    fn ticks(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::ticks(Box::<Regeneration>::default()))
    }
}

/// Project Quarm, which speaks `EQMac`. Its features come as they are
/// checked, first on TAKP and then on Quarm.
struct Quarm;

impl ServerType for Quarm {
    /// The `EQMac` program answers an inspection itself, with its worn
    /// items; the server passes it on unread (6.621, source-derived: TAKP
    /// 44afcbf and Quarm fc75fcf `Client::Handle_OP_InspectAnswer`).
    fn dialogs(&self) -> Provided {
        offer(Box::<super::inspect_answer::MacInspectAnswer>::default())
    }

    /// The native request and Quarm's `ReadBook` handler share `EQMac`'s layout.
    fn reading(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::reading())
    }

    /// Source-derived, not live (6.580a open; first use attended).
    fn bazaar(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::eqmac_bazaar())
    }

    fn inventory_move_rules(&self) -> Option<MoveRules> {
        Some(MoveRules::Quarm)
    }

    /// Quarm's own source establishes definitions/actions, separately from
    /// click support. No Doors capability or click sender is offered yet.
    fn doors(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::eqmac_doors())
    }

    /// Ground placement/click layouts and cursor delivery were checked in
    /// Quarm's own source. Server restrictions remain authoritative; no live
    /// compatibility is inferred from the shared generation.
    fn ground_items(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::eqmac_ground_items())
    }

    /// Quarm handles normal attack toggles and consideration with the shared
    /// `EQMac` layouts; only server records report combat outcomes.
    fn combat(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::combat(ServerProtocol::Quarm))
    }

    /// `/who all` and friends in the `EQMac` program's packets
    /// ([`eq_network_game::who::eqmac`], [`eq_network_game::friends::eqmac_request`]),
    /// from Quarm's own handlers at SecretsOTheP/EQMacEmu fc75fcf: `Handle_OP_WhoAllRequest`
    /// drops a body other than the 140-byte `Who_All_Struct`, and
    /// `Handle_OP_FriendsWho` takes the comma list ending in NUL. The world's
    /// `ClientList::SendWhoAll` and `SendFriendsWho` answer in one
    /// `OP_WhoAllResponse`, or the zone sends string 5029 when nobody
    /// matched. Quarm puts its challenge-mode
    /// flags before a name (`[SF] Name`), searches those modes by the words
    /// "solo", "selffound" and "hardcore", lets anyone look a zone up by
    /// name, and gives zones its client's numbers (`GetClientZoneID`).
    /// One query at a time, at least a second apart, a pace
    /// of the session's own ([`PacedWho`]). Source-derived, not live (6.583).
    fn who(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(PacedWho::default()))
    }

    /// Rolls and assists in the `EQMac` program's packets
    /// ([`eq_network_game::socials::eqmac_random`],
    /// [`eq_network_game::socials::eqmac_assist`]), from Quarm's own
    /// `Handle_OP_RandomReq` and `Handle_OP_Assist` at SecretsOTheP/EQMacEmu fc75fcf: an 8-byte
    /// roll, answered by a 76-byte `OP_RandomReply` to the players within
    /// 400, and a 2-byte assist, always answered on the same opcode with the
    /// assistee's target, or the player's own spawn when it has none or
    /// stands past 250. Ends of 0 to 32000, in order, and one assist at a
    /// time for 5 s are the session's own ([`Socials::eqmac`]; 6.585b,
    /// 6.585c), and emotes and yells from their own `Handle_OP_Emote` and
    /// `Handle_OP_YellForHelp` (6.604 E1, E2). Source-derived, not live
    /// (6.585, 6.604).
    fn socials(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Socials::eqmac()))
    }

    /// Cancelling a beneficial buff in the 20-byte `OP_Buff` its own
    /// `Handle_OP_Buff` reads (6.604 E3), source-derived, not live.
    fn buff_cancellation(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Buffs::eqmac()))
    }

    /// Asked and answered as its own `Handle_OP_Surname` reads it
    /// (6.604 E5), source-derived, not live.
    fn surnames(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Surnames::eqmac()))
    }

    /// Petitions and bug reports as its own `Handle_OP_Petition` and
    /// `Handle_OP_Bug` read them (6.604 E6), source-derived, not live.
    fn reports(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(super::reports::Reports::new(
            super::reports::Listed::EQMAC,
        )))
    }

    /// Corpses in the `EQMac` program's packets
    /// ([`eq_network_game::corpses`]), from Quarm's own `Handle_OP_Consent`,
    /// `Handle_OP_GMSummon` and `Handle_OP_CorpseDrag` at SecretsOTheP/EQMacEmu fc75fcf: a consent
    /// of the name and its NUL, which toggles (so `/deny` is refused, 6.591a),
    /// and the 152-byte summon and drag records. Quarm alone takes `/corpsedrop`, on an opcode of its own (0x1337 on
    /// its wire, [`eq_network_game::corpses::quarm_drop`]), labelled as Quarm's,
    /// not the program's.
    /// `/corpse` goes only for a player's corpse in the zone, at most every
    /// 250 ms (ours, 6.591c; its Mac opcode is row 6.591b). Source-derived,
    /// not live (6.591).
    fn corpses(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Corpses::eqmac(true)))
    }

    /// Pet commands in the `EQMac` program's packets
    /// ([`eq_network_game::pets::eqmac_command`]), from Quarm's own
    /// `Handle_OP_PetCommands` at SecretsOTheP/EQMacEmu fc75fcf: the 8-byte command and target,
    /// whose numbers are Titanium's for each command it knows; taunt on, no
    /// cast and focus fall to its default and are refused
    /// ([`PetOrderSet::EqMac`]). Hold and feign go as asked, and the server
    /// decides by the player's AAs. A spawn's owner comes from its record
    /// (`petOwnerId`) and from charm.
    /// Quarm refuses every command but get lost while the player is
    /// invisible or hidden, with the pet's own line; the session sends the
    /// command and lets it answer. No pace (6.595a). Source-derived, not
    /// live (6.595).
    fn pets(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::pets(PetOrderSet::EqMac))
    }

    /// Resurrection in the `EQMac` program's packets
    /// ([`eq_network_game::resurrection::eqmac_offer`]), from Quarm's own
    /// handlers at SecretsOTheP/EQMacEmu fc75fcf: `Handle_OP_RezzAnswer`
    /// takes the 228-byte offer back, every byte as it came but the answer,
    /// and takes the zone and place from it. On a yes Quarm moves the player
    /// itself (`MovePCGuildID`). Quarm keeps an offer with no limit and
    /// refuses any other while one waits; the session declines after an
    /// hour, as the `EQMac` program's dialog is said to (inferred, 6.596a).
    /// Source-derived, not live (6.596).
    fn resurrection(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Resurrection::eqmac(EQMAC_CONSENT_WINDOW)))
    }

    /// `Handle_OP_Sacrifice` at fc75fcf takes the 12-byte offer back, and
    /// any answer but 0 gives the player's life; answered only on the
    /// player's word. Source-derived, not live (6.596).
    fn sacrifice(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::sacrifice())
    }

    /// Training at a guildmaster in the `EQMac` program's packets
    /// ([`eq_network_game::training::eqmac_open`]), from Quarm's own handlers
    /// at SecretsOTheP/EQMacEmu fc75fcf: `Client::OPGMTraining` answers the
    /// 244-byte request with each skill's most, its price scale and whether
    /// faction admits the player; `OPGMTrainSkill` raises a skill by the
    /// 12-byte practice and says so with a silent skill update, and takes
    /// the scaled cost and a point without a word, which the session
    /// projects as the server takes them. A language practice runs the
    /// `EQMac` program's own gate and is resolved at once, as the program
    /// does, since `IncreaseLanguageSkill` answers with only string 449;
    /// without the installed program's language table it stays shut.
    /// Source-derived, not live (6.597); the first public use is attended.
    fn training(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Training::eqmac()))
    }

    /// Combines in a carried kit or an open world container, and opening and
    /// closing a world container such as a forge, from Quarm's own
    /// `Object::HandleCombine`, `Object::HandleClick` and
    /// `Handle_OP_ClickObjectAction` at SecretsOTheP/EQMacEmu fc75fcf. A close
    /// leaves the container's items in it. Moves into and out of it follow
    /// Quarm's `SwapItem`: in from the cursor, out onto the empty cursor.
    /// Source-derived, not live (6.598).
    fn tradeskills(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::eqmac_tradeskills())
    }

    /// Quarm's source-derived corpse flow uses the existing inventory owner
    /// for delivery and coins, with item requests paced to its 10 ms
    /// `loot_cooldown_timer` ([`super::looting::EQMAC_ITEM_PACE`], fc75fcf).
    /// Public-server validation remains pending.
    fn looting(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(
            Looting::requiring_empty_cursor().with_item_pace(super::looting::EQMAC_ITEM_PACE),
        ))
    }

    fn item_rules(&self) -> ItemRules {
        ItemRules::Quarm
    }

    /// Quarm's cast handler reads the shared 12-byte `EQMac` request and
    /// answers through its spell bar and interruption messages. Its own
    /// class, zone and expansion restrictions remain authoritative. `/disc`
    /// goes by number as Quarm's own `Handle_OP_Discipline` at fc75fcf reads
    /// it (6.603 G1), source-derived, not yet checked live.
    fn casting(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Casting::default().with_eqmac_disciplines()))
    }

    /// Sent as Quarm's own `Handle_OP_Shielding` at fc75fcf reads it, in 2
    /// bytes (6.603 G2), source-derived, not yet checked live.
    fn shielding(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::<Shielding>::default())
    }

    /// Quarm's `OPMemorizeSpell` handles scribing, memorizing and forgetting
    /// with the shared book packet. Moving and deleting book entries follow
    /// Quarm's own `Handle_OP_SwapSpell` and `Handle_OP_DeleteSpell`
    /// (6.604 E4): each waits for the echo, and a deletion changes the book
    /// only on success 1. The server leaves the live profile holding a
    /// deleted spell until the next load (a gap fact).
    fn spellbook(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::spellbook(Edits {
            deleting: true,
            moving: true,
        }))
    }

    /// Source-backed `EQMac` abilities, with Frenzy and unfinished exchanges excluded.
    fn abilities(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::abilities(
            &eq_network_game::abilities::eqmac::SUPPORTED,
        ))
    }

    /// Quarm's `Handle_OP_TargetMouse` uses the shared two-byte target ID
    /// and echoes clears; `TargetCommand` reports server picks/refusals.
    fn targeting(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::targeting())
    }

    /// Quarm's own move handlers accept the shared `EQMac` item/coin layouts.
    /// Keep the same inventory owner used for movement, with placement and
    /// banker checks, independent of merchants, meals and exchanges.
    /// `/split` and `/autosplit` follow Quarm's own `Handle_OP_Split` and
    /// appearance type 28 at fc75fcf
    /// ([`eq_network_game::split::eqmac_split`]); the purse after a split is
    /// known only as the server's take and four additions prove it, and a
    /// self-found splitter, whom Quarm pays nothing, is left unknown.
    /// Source-derived, not live (6.585).
    fn inventory(&self, setup: &Setup<'_>) -> Provided {
        offer(shared::inventory_under(
            self.inventory_move_rules()?,
            Quotes::of(GameDialect::EqMac),
            Allowances {
                items: true,
                ground_drop: false,
                coins: true,
                merchants: true,
                meals: true,
                splitting: true,
                banker_change: false,
                destroying_coins: false,
            },
            setup,
        ))
    }

    /// Quarm reads the same `EQMac` position/jump packets as TAKP. Speeds,
    /// collision and airborne rules remain the generation's existing rules.
    fn motion(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::motion(true, true, self.spell_landing_flag()))
    }

    /// Quarm's damage handler takes falling damage after the `EQMac` notice.
    fn hazards(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::hazards(&TAKP_HAZARDS, true))
    }

    /// Client-requested boundaries and bind entry use Quarm's `EQMac` world
    /// re-entry, with the same offer/refusal/correction lifecycle as TAKP.
    fn transfers(&self, setup: &Setup<'_>) -> Provided {
        // Quarm zone/worldserver.cpp substitutes 185 for a same-zone bind
        // approval. TAKP and ordinary zone-line replies retain exact identity.
        offer(Box::new(
            Transfers::new(setup.character, Home::Asked).with_same_zone_bind_reply(185),
        ))
    }

    /// Quarm handles camp and logout using the shared `EQMac` packets.
    /// The timer/cancellation flow is tested offline; public validation is pending.
    fn camp(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::camp())
    }

    fn posture(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Stances))
    }

    // Quarm's HandleNameApprovalPacket and HandleCharacterCreatePacket use
    // the same EQMac bodies and replies as TAKP. Source-derived; not a live test.
    fn creation(&self) -> Option<&'static dyn Creation> {
        Some(&creation::EqMac)
    }

    fn deletion(&self) -> Option<eq_network_game::deletion::Rules> {
        Some(eq_network_game::deletion::Rules::EqMac)
    }

    /// Quarm's `GetCharSelectInfo` fills the shared 1,620-byte character
    /// list, including level, zone and equipment. Source-derived; no live
    /// preview certification is implied (see `docs/public-server-gaps.md`).
    fn character_preview(&self) -> bool {
        true
    }

    fn wire(&self) -> &'static dyn Wire {
        &EqMac
    }

    /// As on TAKP, whose server Quarm's comes from ([`Takp`]).
    fn spell_landing_flag(&self) -> Option<u8> {
        Some(0)
    }

    fn character(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Character::eqmac()))
    }

    fn entities(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::entities(GameDialect::EqMac))
    }

    fn talk(&self, setup: &Setup<'_>) -> Provided {
        offer(shared::talk(setup))
    }

    /// Giving items to NPCs and trading with players. Source-derived, not
    /// live (6.576): Quarm's `Handle_OP_TradeRequest`, `TradeRequestAck`,
    /// `TradeAcceptClick`, `CancelTrade` and `TradeRefused`
    /// (SecretsOTheP/EQMacEmu fc75fcf, `zone/client_packet.cpp`) take the
    /// 4-byte request and acknowledgement {to u16, from u16}, which they
    /// check names the player, and the 6-byte refusal, as
    /// [`eq_network_game::exchange::eqmac`] sends them. Quarm adds its own
    /// refusals (self-found, Iksar zones, GM checks, an engaged NPC) and
    /// paces requests itself; its `OP_TradeReset` before an NPC's
    /// acknowledgement stays an unread planned gap.
    fn exchange(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::exchange())
    }

    /// Groups. Source-derived, not live (6.576): Quarm's
    /// `Handle_OP_GroupInvite2`, `GroupFollow`, `GroupCancelInvite` and
    /// `GroupDisband` (fc75fcf) check the same 193-, 128-, 129- and 128-byte
    /// records as TAKP, and add their own refusals (solo and challenge
    /// modes, GM checks).
    fn groups(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::groups())
    }

    /// Anonymous and roleplaying. Source-derived, not live (6.576):
    /// Quarm's `Handle_OP_SpawnAppearance` (fc75fcf) takes the 8-byte
    /// appearance update and its anonymous type 0, 1 or 2, paced by its own
    /// toggle timer. The away update stays refused, as on TAKP.
    fn listing(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::listing(false))
    }

    /// Answered only on the player's word. Source-derived, not live
    /// (6.576): Quarm's `Handle_OP_Translocate` (fc75fcf) takes the 92-byte
    /// offer back with `Complete` 1 for a yes. Unlike TAKP it sends no
    /// second offer: it moves the player itself (`MovePCGuildID`, or
    /// `GoToBind` for a bind port in the bind zone), which reaches the
    /// session as its zone change. Quarm's own time limit is a rule, 0 (none)
    /// by default; the session's hour is ours, as on TAKP.
    fn translocate(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::translocate(EQMAC_CONSENT_WINDOW))
    }

    /// The `EQMac` program's duel (TAKP program reads 11g and 11h, 6.622),
    /// source-derived, not live. Quarm's own handlers (fc75fcf) keep the
    /// duel themselves: `Handle_OP_RequestDuel` swaps the two ids and
    /// passes a new challenge on, `Handle_OP_DuelResponse2` starts it and
    /// sends the challenger the accepter's `OP_RequestDuel`, and
    /// `Handle_OP_DuelResponse` ends both sides and tells the challenger
    /// with a line. The duel-won word 0x415e has no handler there.
    fn duel(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(super::duel::ProgramDuel::eqmac()))
    }
}

/// How long the session leaves a Mac server's question open before it
/// declines: the hour TAKP gives the `EQMac` program's dialogs
/// (`PendingConfirmationTimeoutMs`, "client dialogs expire after one hour").
const EQMAC_CONSENT_WINDOW: std::time::Duration = std::time::Duration::from_secs(3600);

/// The HP at which TAKP takes a player as dead: below -10 (`zone/attack.cpp`
/// `Mob::HasDied`).
const TAKP_DEATH_THRESHOLD: i32 = -11;

/// A stock TAKP (`EQMacEmu`) server speaking `EQMac`, where the `EQMac`
/// features are checked first.
struct Takp;

impl ServerType for Takp {
    /// The `EQMac` program answers an inspection itself, with its worn
    /// items; the server passes it on unread (6.621, source-derived: TAKP
    /// 44afcbf and Quarm fc75fcf `Client::Handle_OP_InspectAnswer`).
    fn dialogs(&self) -> Provided {
        offer(Box::<super::inspect_answer::MacInspectAnswer>::default())
    }

    /// TAKP answers a kind and server-owned text, without a window byte.
    fn reading(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::reading())
    }

    /// Source-derived, not live (6.580a open; first use attended).
    fn bazaar(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::eqmac_bazaar())
    }

    /// TAKP's AA ranks, points, experience and timers (checklist 6.548),
    /// and the split request (6.562), local only until a local TAKP row
    /// passes; Train and Activate stay refused on the Mac client until
    /// R49-41b (checklist 6.581). Quarm shares the decoding "assumed as
    /// TAKP" but isn't offered it until its own attended row.
    fn environmental_aa(&self, setup: &Setup<'_>) -> Provided {
        if setup.local_only {
            offer(Box::new(
                super::alternate_advancement::AlternateAdvancement::listed(),
            ))
        } else {
            None
        }
    }

    fn inventory_move_rules(&self) -> Option<MoveRules> {
        Some(MoveRules::Takp)
    }

    /// Definitions/actions from TAKP's door producer; unverified interaction
    /// remains unavailable while admission still replays the server state.
    fn doors(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::eqmac_doors())
    }

    /// Ground pickups using TAKP's own placement/click layouts, with item
    /// delivery applied solely by the existing inventory feature.
    fn ground_items(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::eqmac_ground_items())
    }

    /// The same verified packets and eligibility as Quarm; no blanket ALL grant.
    fn abilities(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::abilities(
            &eq_network_game::abilities::eqmac::SUPPORTED,
        ))
    }

    fn posture(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Stances))
    }

    fn wire(&self) -> &'static dyn Wire {
        &EqMac
    }

    /// TAKP's server sends the spell action with flag 0 as a spell lands, to
    /// the target, the caster and everyone near (`EQMacEmu`
    /// `zone/spells.cpp`:2755-2801, the flag at :2786), and flag 4 to the
    /// target and the caster alone once it takes hold: a buff once it has a
    /// slot (`zone/buffstacking.cpp`:820-830), any other spell after its
    /// effects (`zone/spells.cpp`:3194-3210). The 0 goes out before the
    /// server's region and stacking checks, so a landing can be drawn for a
    /// spell that then fails to take hold. Inferred: whether the official
    /// client draws the target's stage on the 0 or waits for the 4 is unread
    /// (checklist 6.286).
    fn spell_landing_flag(&self) -> Option<u8> {
        Some(0)
    }

    fn creation(&self) -> Option<&'static dyn Creation> {
        Some(&creation::EqMac)
    }

    fn deletion(&self) -> Option<eq_network_game::deletion::Rules> {
        Some(eq_network_game::deletion::Rules::EqMac)
    }

    /// Its list fills each character's look, level and zone
    /// (world/worlddb.cpp `GetCharSelectInfo`).
    fn character_preview(&self) -> bool {
        true
    }

    /// Casting from the gems and items' click effects, in `EQMac`'s cast
    /// request; the cast is held until TAKP brings the spell bar back or
    /// interrupts it. `/disc` goes by number as TAKP's own
    /// `Handle_OP_Discipline` at 44afcbf reads it (6.603 G1),
    /// source-derived, not yet checked live.
    fn casting(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(
            Casting::with_luclin_port_begins().with_eqmac_disciplines(),
        ))
    }

    /// Sent as TAKP's own `Handle_OP_Shielding` at 44afcbf reads it, in 2
    /// bytes (6.603 G2), source-derived, not yet checked live.
    fn shielding(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::<Shielding>::default())
    }

    /// Memorizing, forgetting and scribing spells in TAKP's 256-slot book.
    /// Moving and deleting book entries follow TAKP's own
    /// `Handle_OP_SwapSpell` and `Handle_OP_DeleteSpell` at 44afcbf
    /// (6.604 E4): each waits for the echo, and a deletion changes the book
    /// only on success 1, which TAKP sends only for a slot that held a
    /// spell. The server leaves the live profile holding a deleted spell
    /// until the next load (a gap fact).
    fn spellbook(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::spellbook(Edits {
            deleting: true,
            moving: true,
        }))
    }

    fn character(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Character::eqmac()))
    }

    /// What TAKP's item packets say the player holds, item moves under
    /// TAKP's rules, which disconnect a player whose move they refuse, coin
    /// moves, which TAKP answers no more than `EQEmu` does, merchants, whose
    /// lists TAKP quotes before their rate, and eating and drinking when
    /// TAKP's own client would. `/split` and `/autosplit` follow TAKP's own
    /// `Handle_OP_Split` and appearance type 28 at 44afcbf
    /// ([`eq_network_game::split::eqmac_split`]); the purse after a split is
    /// known only as the server's take and four additions prove it.
    /// Source-derived, not live (6.585).
    fn inventory(&self, setup: &Setup<'_>) -> Provided {
        offer(shared::inventory_under(
            self.inventory_move_rules()?,
            Quotes::of(GameDialect::EqMac),
            Allowances {
                splitting: true,
                ..Allowances::STANDARD
            },
            setup,
        ))
    }

    fn entities(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::entities(GameDialect::EqMac))
    }

    fn talk(&self, setup: &Setup<'_>) -> Provided {
        offer(shared::talk(setup))
    }

    fn camp(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::camp())
    }

    /// TAKP takes falls from the client, which the `EQMac` program works out
    /// under its own gravity (from the program, TAKP Batch 1 R3; checklist
    /// 6.161) and reports as damage ([`Self::hazards`]), and jumps by the
    /// program's notice (TAKP sitting 2).
    fn motion(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::motion(true, true, self.spell_landing_flag()))
    }

    /// Falls, which TAKP takes from the client as the program reports them
    /// ([`TAKP_HAZARDS`]).
    fn hazards(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::hazards(&TAKP_HAZARDS, true))
    }

    /// The time of day, which TAKP sends as the zone admits the player
    /// (`zone/client_packet.cpp`) and whenever it changes.
    fn clock(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::clock())
    }

    /// Anonymous and roleplaying, on the `EQMac` program's appearance update
    /// (TAKP, read 10-31), not yet checked live. The away update is unread
    /// on this client, so `/afk` is refused.
    fn listing(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::listing(false))
    }

    /// Answered only on the player's word. On a yes TAKP sends the offer
    /// again with the answer 1 and the client moves itself, which the
    /// session reads as the server's offer to move the player
    /// ([`eq_network_game::confirmations`]); the client asks as the `EQMac`
    /// program does (TAKP Batch 1 R8). Not yet checked live.
    fn translocate(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::translocate(EQMAC_CONSENT_WINDOW))
    }

    /// The `EQMac` program's duel (TAKP program reads 11g and 11h, 6.622),
    /// source-derived, not live. TAKP's own handlers (44afcbf) relay the
    /// clients' packets: `Handle_OP_RequestDuel` and
    /// `Handle_OP_DuelResponse` pass them to the other player, and
    /// `Handle_OP_DuelAccept` starts the duel. The duel-won word 0x415e has
    /// no handler there.
    fn duel(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(super::duel::ProgramDuel::eqmac()))
    }

    /// `/who all` and friends in the `EQMac` program's packets
    /// ([`eq_network_game::who::eqmac`], [`eq_network_game::friends::eqmac_request`]),
    /// from TAKP's own handlers at EQMacEmu/Server 44afcbf: `Handle_OP_WhoAllRequest`
    /// drops a body other than the 140-byte `Who_All_Struct`, and
    /// `Handle_OP_FriendsWho` takes the comma list ending in NUL. The world's
    /// `ClientList::SendWhoAll` and `SendFriendsWho` answer in one
    /// `OP_WhoAllResponse`, or the zone sends string 5029 when nobody
    /// matched. TAKP lets only a game master look a
    /// zone up by name. One query at a time, at least a second apart, a pace
    /// of the session's own ([`PacedWho`]). Source-derived, not live (6.583).
    fn who(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(PacedWho::default()))
    }

    /// Rolls and assists in the `EQMac` program's packets
    /// ([`eq_network_game::socials::eqmac_random`],
    /// [`eq_network_game::socials::eqmac_assist`]), from TAKP's own
    /// `Handle_OP_RandomReq` and `Handle_OP_Assist` at EQMacEmu/Server 44afcbf: an 8-byte
    /// roll, answered by a 76-byte `OP_RandomReply` to the players within
    /// 400, and a 2-byte assist, always answered on the same opcode with the
    /// assistee's target, or the player's own spawn when it has none or
    /// stands past 250. Ends of 0 to 32000, in order, and one assist at a
    /// time for 5 s are the session's own ([`Socials::eqmac`]; 6.585b,
    /// 6.585c), and emotes and yells from their own `Handle_OP_Emote` and
    /// `Handle_OP_YellForHelp` (6.604 E1, E2). Source-derived, not live
    /// (6.585, 6.604).
    fn socials(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Socials::eqmac()))
    }

    /// Cancelling a beneficial buff in the 20-byte `OP_Buff` its own
    /// `Handle_OP_Buff` reads (6.604 E3), source-derived, not live.
    fn buff_cancellation(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Buffs::eqmac()))
    }

    /// Asked and answered as its own `Handle_OP_Surname` reads it
    /// (6.604 E5), source-derived, not live.
    fn surnames(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Surnames::eqmac()))
    }

    /// Petitions and bug reports as its own `Handle_OP_Petition` and
    /// `Handle_OP_Bug` read them (6.604 E6), source-derived, not live.
    fn reports(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(super::reports::Reports::new(
            super::reports::Listed::EQMAC,
        )))
    }

    /// Corpses in the `EQMac` program's packets
    /// ([`eq_network_game::corpses`]), from TAKP's own `Handle_OP_Consent`,
    /// `Handle_OP_GMSummon` and `Handle_OP_CorpseDrag` at EQMacEmu/Server 44afcbf: a consent
    /// of the name and its NUL, which toggles (so `/deny` is refused, 6.591a),
    /// and the 152-byte summon and drag records. TAKP has no `/corpsedrop`, which is refused.
    /// `/corpse` goes only for a player's corpse in the zone, at most every
    /// 250 ms (ours, 6.591c; its Mac opcode is row 6.591b). Source-derived,
    /// not live (6.591).
    fn corpses(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Corpses::eqmac(false)))
    }

    /// Pet commands in the `EQMac` program's packets
    /// ([`eq_network_game::pets::eqmac_command`]), from TAKP's own
    /// `Handle_OP_PetCommands` at EQMacEmu/Server 44afcbf: the 8-byte command and target,
    /// whose numbers are Titanium's for each command it knows; taunt on, no
    /// cast and focus fall to its default and are refused
    /// ([`PetOrderSet::EqMac`]). Hold and feign go as asked, and the server
    /// decides by the player's AAs. A spawn's owner comes from its record
    /// (`petOwnerId`) and from charm. No pace (6.595a). Source-derived, not
    /// live (6.595).
    fn pets(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::pets(PetOrderSet::EqMac))
    }

    /// Resurrection in the `EQMac` program's packets
    /// ([`eq_network_game::resurrection::eqmac_offer`]), from TAKP's own
    /// handlers at EQMacEmu/Server 44afcbf: `Handle_OP_RezzAnswer` takes the
    /// 228-byte offer back, and on a yes TAKP sends its kept offer again on
    /// `OP_RezzComplete` for the client to move itself, which the session
    /// follows only for the offer it accepted in this admission. TAKP's own
    /// rez effect, which the `EQMac` program applies itself, is not shown
    /// (6.596b). TAKP keeps an offer 3,610 s; the session declines after an
    /// hour (inferred, 6.596a). Source-derived, not live (6.596).
    fn resurrection(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Resurrection::eqmac(EQMAC_CONSENT_WINDOW)))
    }

    /// `Handle_OP_Sacrifice` at 44afcbf takes the 12-byte offer back while
    /// it is pending (3,610 s), and any answer but 0 gives the player's life
    /// if the caster is still the same; answered only on the player's word.
    /// Source-derived, not live (6.596).
    fn sacrifice(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::sacrifice())
    }

    /// Training at a guildmaster in the `EQMac` program's packets
    /// ([`eq_network_game::training::eqmac_open`]), from TAKP's own handlers
    /// at EQMacEmu/Server 44afcbf, which match Quarm's: the 244-byte
    /// request and answer, the 12-byte practice answered by a silent skill
    /// update, the scaled cost and the point taken without a word, and the
    /// 4-byte goodbye. Languages train as on Quarm, through the `EQMac`
    /// program's gate and its at-once resolve (TAKP 44afcbf
    /// `IncreaseLanguageSkill`). Source-derived, not live (6.597); the first
    /// public use is attended.
    fn training(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Training::eqmac()))
    }

    /// Combines in a carried kit or an open world container, and opening and
    /// closing a world container such as a forge, from TAKP's own
    /// `Object::HandleCombine`, `Object::HandleClick` and
    /// `Handle_OP_ClickObjectAction` at EQMacEmu/Server 44afcbf. A close
    /// leaves the container's items in it. Moves keep to Quarm's stricter
    /// rule, which TAKP also accepts. Source-derived, not live (6.598).
    fn tradeskills(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::eqmac_tradeskills())
    }

    /// Corpse looting in the `EQMac` program's packets
    /// ([`eq_network_game::loot::eqmac`]), from TAKP's own handlers at
    /// EQMacEmu/Server 44afcbf: `Handle_OP_LootRequest` and
    /// `Handle_OP_EndLootRequest` take a 2-byte corpse ID,
    /// `Handle_OP_LootItem` the 12-byte item request, and
    /// `Corpse::LootCorpseItem` echoes the request before its checks.
    /// TAKP's `CheckCursorEmptyWhenLooting` defaults true
    /// (`common/ruletypes.h`), so an item request waits for an empty
    /// cursor, as on Quarm. Its `loot_cooldown_timer` is 10 ms, as Quarm's,
    /// so item requests are paced ([`super::looting::EQMAC_ITEM_PACE`]).
    /// Delivery and coins stay with the inventory owner. Source-derived, not
    /// live (6.577).
    fn looting(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(
            Looting::requiring_empty_cursor().with_item_pace(super::looting::EQMAC_ITEM_PACE),
        ))
    }

    /// Giving items to NPCs and trading with players, in the `EQMac`
    /// program's packets ([`eq_network_game::exchange::eqmac`], TAKP program
    /// read N4); not yet checked live, and the player half waits for a
    /// two-character check.
    fn exchange(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::exchange())
    }

    /// Groups, with `EQMac`'s opcodes for Titanium's layouts (TAKP
    /// `zone/client_packet.cpp` `Handle_OP_GroupInvite2`, `GroupFollow`,
    /// `GroupCancelInvite`, `GroupDisband`), checked live there with two
    /// characters.
    fn groups(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::groups())
    }

    /// Zone lines and the server's moves, with `EQMac`'s zone change and the
    /// world's re-entry between zones; a dead player asks for their bind
    /// point, as TAKP waits for.
    fn transfers(&self, setup: &Setup<'_>) -> Provided {
        offer(shared::transfers(setup, Home::Asked))
    }

    /// TAKP announces no death to a player who bleeds out, nor to one
    /// killed by a tick of damage or by their own hand, and waits for the
    /// client's own report, as the official client sends.
    ///
    /// There is no count of what the player's items add yet, so the session
    /// holds every report back and names no threshold. TAKP adds more than
    /// the items' own HP: their worn effects, the first food the player
    /// carries, and for a GM the items below the level they ask for
    /// (`zone/bonuses.cpp` `Client::CalcItemBonuses`, `AddItemBonuses`,
    /// `CalcEdibleBonuses`). Its count comes with the `EQMac` inventory,
    /// checked live against the server's HP; knowing the items alone opens
    /// nothing.
    fn bleeding_out(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::bleeding_out(TAKP_DEATH_THRESHOLD, None))
    }

    fn targeting(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::targeting())
    }

    fn combat(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::combat(ServerProtocol::Takp))
    }
}

/// A stock `EQEmu` server played with the `RoF2` client: a placeholder that
/// offers no features. It shares stock `EQEmu`'s server rules through
/// [`shared`] as each feature is checked on a live server of this type.
struct EqEmuRof2;

impl ServerType for EqEmuRof2 {
    fn wire(&self) -> &'static dyn Wire {
        &Rof2
    }

    /// Stock `EQEmu` saves the 512-unit heading itself
    /// ([`eq_network_game::world::profile_heading`]), and the `RoF2` encoder
    /// writes it as saved (`rof2.cpp`, `ENCODE(OP_PlayerProfile)`; inferred,
    /// 6.502).
    fn profile_turn(&self) -> f32 {
        512.0
    }

    /// Nothing the player does moves or memorizes yet, so there is nothing
    /// to depart from.
    fn offers_gameplay_departures(&self) -> bool {
        false
    }
}

/// The server type of a server protocol.
pub(super) fn server_type(protocol: ServerProtocol) -> &'static dyn ServerType {
    match protocol {
        ServerProtocol::Project1999 => &Project1999,
        ServerProtocol::EqEmu => &EqEmu,
        ServerProtocol::Quarm => &Quarm,
        ServerProtocol::Takp => &Takp,
        ServerProtocol::EqEmuRof2 => &EqEmuRof2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::Capability;
    use eq_network_game::movement::MotionCommand;
    use eq_network_game::{
        command::titanium_camp,
        food::AutoEat,
        request::{Request, Sender},
    };
    use eq_network_game::{command::PostureCommand, stamp::Stamp};

    /// A player with a spawn.
    const SENDER: Sender<'static> = Sender {
        name: "Tester",
        spawn_id: Some(7),
    };

    /// A server type that implements nothing but the wire it speaks.
    struct Empty;

    impl ServerType for Empty {
        fn wire(&self) -> &'static dyn Wire {
            &Titanium
        }
    }

    #[test]
    fn aa_facts_are_read_on_every_titanium_session_and_requests_listed_only_locally() {
        let mut setup = Setup::new("Tester", AutoEat::default());
        // The air counter needs the facts on every Titanium server (6.491);
        // TAKP reads them only locally, and Quarm and RoF2 not at all.
        for local_only in [false, true] {
            setup.local_only = local_only;
            for protocol in [ServerProtocol::EqEmu, ServerProtocol::Project1999] {
                assert!(
                    server_type(protocol).environmental_aa(&setup).is_some(),
                    "{protocol:?} local {local_only}"
                );
            }
            assert_eq!(Takp.environmental_aa(&setup).is_some(), local_only);
            for protocol in [ServerProtocol::Quarm, ServerProtocol::EqEmuRof2] {
                assert!(server_type(protocol).environmental_aa(&setup).is_none());
            }
        }
        // The AA requests share the facts' gate (6.581): listed only on
        // local `EQEmu` and local TAKP, never on public sessions, P99,
        // Quarm or RoF2, local or not.
        for local_only in [false, true] {
            setup.local_only = local_only;
            for protocol in [
                ServerProtocol::EqEmu,
                ServerProtocol::Project1999,
                ServerProtocol::Takp,
                ServerProtocol::Quarm,
                ServerProtocol::EqEmuRof2,
            ] {
                let lists = server_type(protocol)
                    .features(&setup)
                    .iter()
                    .flat_map(|provided| provided.feature.capabilities())
                    .any(|capability| capability == Capability::AlternateAdvancement);
                let expected =
                    local_only && matches!(protocol, ServerProtocol::EqEmu | ServerProtocol::Takp);
                assert_eq!(lists, expected, "{protocol:?} local {local_only}");
            }
        }
    }

    /// The hazards a server type's policy takes reports of, with the
    /// session on the local network or not.
    fn hazard_capabilities(protocol: ServerProtocol, local_only: bool) -> Vec<Capability> {
        let mut setup = Setup::new("Tester", AutoEat::default());
        setup.local_only = local_only;
        server_type(protocol)
            .hazards(&setup)
            .map(|provided| provided.feature.capabilities())
            .unwrap_or_default()
    }

    #[test]
    fn every_titanium_server_takes_falls_drowning_and_lava_as_the_program_reports_them() {
        for local_only in [false, true] {
            for protocol in [ServerProtocol::EqEmu, ServerProtocol::Project1999] {
                assert_eq!(
                    hazard_capabilities(protocol, local_only),
                    [
                        Capability::EnvironmentalDamage,
                        Capability::Drowning,
                        Capability::LavaHeat,
                        Capability::ColdWater
                    ],
                    "{protocol:?} local {local_only}"
                );
            }
            // The Mac-era program's liquid reports are not read.
            for protocol in [ServerProtocol::Quarm, ServerProtocol::Takp] {
                assert_eq!(
                    hazard_capabilities(protocol, local_only),
                    [Capability::EnvironmentalDamage],
                    "{protocol:?} local {local_only}"
                );
            }
        }
    }

    #[test]
    fn only_verified_titanium_policies_enable_own_stun_interpretation() {
        let setup = Setup::new("Tester", AutoEat::default());
        for protocol in [ServerProtocol::Project1999, ServerProtocol::EqEmu] {
            assert!(server_type(protocol).control(&setup).is_some());
        }
        for protocol in [ServerProtocol::Takp, ServerProtocol::Quarm] {
            assert!(server_type(protocol).control(&setup).is_none());
        }
        assert!(Empty.control(&setup).is_none());
    }

    /// What a server type's features let the player do, each once: what it
    /// offers, or else what it leaves to the player.
    fn listed(server: &dyn ServerType, choices: bool) -> Vec<Capability> {
        let setup = Setup::new("Tester", AutoEat::default());
        let mut capabilities: Vec<_> = server
            .features(&setup)
            .iter()
            .filter(|provided| provided.choice == choices)
            .flat_map(|provided| provided.feature.capabilities())
            .collect();
        capabilities.sort_unstable();
        capabilities.dedup();
        capabilities
    }

    /// What a server type offers, each once.
    fn offers(server: &dyn ServerType) -> Vec<Capability> {
        listed(server, false)
    }

    #[test]
    fn only_stock_eqemu_keeps_a_task_journal() {
        use crate::client::ServerProtocol;
        let setup = Setup::new("Tester", AutoEat::default());
        for protocol in [
            ServerProtocol::Project1999,
            ServerProtocol::EqEmu,
            ServerProtocol::Quarm,
            ServerProtocol::Takp,
            ServerProtocol::EqEmuRof2,
        ] {
            let keeps = match protocol {
                ServerProtocol::EqEmu => true,
                ServerProtocol::Project1999
                | ServerProtocol::Quarm
                | ServerProtocol::Takp
                | ServerProtocol::EqEmuRof2 => false,
            };
            assert_eq!(
                server_type(protocol).journal(&setup).is_some(),
                keeps,
                "{protocol:?}"
            );
        }
    }

    #[test]
    fn only_a_local_stock_eqemu_session_takes_task_requests() {
        use crate::client::ServerProtocol;
        use crate::world::Capability;
        let mut setup = Setup::new("Tester", AutoEat::default());
        for local in [false, true] {
            setup.local_only = local;
            for protocol in [
                ServerProtocol::Project1999,
                ServerProtocol::EqEmu,
                ServerProtocol::Quarm,
                ServerProtocol::Takp,
                ServerProtocol::EqEmuRof2,
            ] {
                let takes = match protocol {
                    ServerProtocol::EqEmu => local,
                    ServerProtocol::Project1999
                    | ServerProtocol::Quarm
                    | ServerProtocol::Takp
                    | ServerProtocol::EqEmuRof2 => false,
                };
                let offered = server_type(protocol)
                    .journal(&setup)
                    .is_some_and(|journal| {
                        journal.feature.capabilities().contains(&Capability::Tasks)
                    });
                assert_eq!(offered, takes, "{protocol:?} local {local}");
            }
        }
    }

    #[test]
    fn deletion_is_explicit_for_each_checked_native_generation() {
        use crate::client::ServerProtocol;
        use eq_network_game::deletion::Rules;
        for (protocol, expected) in [
            (ServerProtocol::Project1999, Rules::Titanium),
            (ServerProtocol::EqEmu, Rules::Titanium),
            (ServerProtocol::Takp, Rules::EqMac),
            (ServerProtocol::Quarm, Rules::EqMac),
        ] {
            assert_eq!(server_type(protocol).deletion(), Some(expected));
        }
    }

    #[test]
    fn a_new_server_type_starts_with_every_feature_off() {
        let empty: &dyn ServerType = &Empty;
        let setup = Setup::new("Tester", AutoEat::default());
        assert!(empty.features(&setup).is_empty());
        assert_eq!(empty.inventory_move_rules(), None);
        assert!(!empty.consider_npcs_by_level());
        assert!(empty.protect(&[0; 464]).unwrap().is_none());
        assert!((empty.profile_turn() - 512.0).abs() < f32::EPSILON);
        assert!(!empty.start_choice());
        assert!(empty.creation().is_none());
        assert!(empty.deletion().is_none());
        assert_eq!(empty.spell_landing_flag(), None);
    }

    #[test]
    fn the_rof2_placeholder_offers_nothing_on_the_refusing_wire() {
        let rof2 = server_type(ServerProtocol::EqEmuRof2);
        assert_eq!(rof2.wire().dialect(), eq_network_game::GameDialect::Rof2);
        let mut setup = Setup::new("Tester", AutoEat::default());
        assert!(rof2.features(&setup).is_empty());
        setup.local_only = true;
        assert!(rof2.features(&setup).is_empty());
        assert_eq!(rof2.inventory_move_rules(), None);
        assert_eq!(rof2.titanium_chat_link_expansion(), None);
        assert!(!rof2.consider_npcs_by_level());
        assert!(rof2.protect(&[0; 464]).unwrap().is_none());
        assert!(!rof2.start_choice());
        assert!(!rof2.offers_gameplay_departures());
        assert!((rof2.profile_turn() - 512.0).abs() < f32::EPSILON);
        assert!(rof2.creation().is_none());
        assert!(rof2.deletion().is_none());
        assert_eq!(rof2.spell_landing_flag(), None);
    }

    #[test]
    fn only_eqemu_budgets_titanium_chat_link_expansion() {
        for (protocol, expected) in [
            (ServerProtocol::Project1999, None),
            (ServerProtocol::EqEmu, Some(LinkExpansion::EQEMU_TITANIUM)),
            (ServerProtocol::Quarm, None),
            (ServerProtocol::Takp, None),
        ] {
            assert_eq!(
                super::super::titanium_chat_link_expansion(protocol),
                expected
            );
        }
        assert!(LinkExpansion::EQEMU_TITANIUM.fits(4095 - 22, 2));
        assert!(!LinkExpansion::EQEMU_TITANIUM.fits(4095 - 21, 2));
    }

    #[test]
    fn every_current_consider_policy_uses_the_received_color() {
        for protocol in [
            ServerProtocol::Project1999,
            ServerProtocol::EqEmu,
            ServerProtocol::Quarm,
            ServerProtocol::Takp,
        ] {
            assert!(!super::super::consider_npcs_by_level(protocol));
        }
    }

    #[test]
    fn host_inventory_rules_come_from_the_policy_that_constructs_the_worker() {
        for (protocol, rules) in [
            (ServerProtocol::Project1999, MoveRules::EqEmu),
            (ServerProtocol::EqEmu, MoveRules::EqEmu),
            (ServerProtocol::Takp, MoveRules::Takp),
            (ServerProtocol::Quarm, MoveRules::Quarm),
        ] {
            assert_eq!(super::super::inventory_move_rules(protocol), Some(rules));
            assert!(server_type(protocol)
                .inventory(&Setup::new("Synthetic", AutoEat::default()))
                .is_some());
        }
    }

    #[test]
    fn eqmac_item_decoding_uses_the_server_policy_and_keeps_raw_restrictions() {
        use eq_network_game::{
            inventory::{EqMacStackFlag, InventoryUpdate},
            message::{Message, Part},
            world::WorldEvent,
        };

        let mut record = vec![0; 360];
        record[..14].copy_from_slice(b"Synthetic item");
        record[175] = 1;
        record[176] = 1;
        record[180..182].copy_from_slice(&42u16.to_le_bytes());
        record[184..186].copy_from_slice(&22u16.to_le_bytes());
        record[246] = 20;
        record[253] = 14;
        record[278] = 7;
        for (flag, raw_flag, quarm_stack) in [
            (0, EqMacStackFlag::Unstackable, None),
            (1, EqMacStackFlag::Stackable, Some(7)),
            (3, EqMacStackFlag::Effect, None),
            (2, EqMacStackFlag::Unknown(2), None),
        ] {
            record[276] = flag;
            for gm_flag in [0i8, -1, 42] {
                record[247] = gm_flag.to_le_bytes()[0];
                for (protocol, rules, stack) in [
                    (ServerProtocol::Takp, ItemRules::Takp, Some(7)),
                    (ServerProtocol::Quarm, ItemRules::Quarm, quarm_stack),
                ] {
                    let server = server_type(protocol);
                    assert_eq!(server.item_rules(), rules);
                    assert_eq!(server.wire().dialect(), GameDialect::EqMac);
                    let messages = server.wire().messages(0x3140, &record, server.item_rules());
                    let [Message::Event(WorldEvent::Inventory(InventoryUpdate::Set(items)))] =
                        messages.as_slice()
                    else {
                        panic!("{messages:?}")
                    };
                    assert_eq!(items[0].stack_count, stack);
                    assert_eq!(items[0].charges, if stack.is_some() { 0 } else { 7 });
                    assert_eq!(items[0].rules.stack_size, 20);
                    let raw = items[0].rules.eqmac.unwrap();
                    assert_eq!(raw.stack_flag, raw_flag);
                    assert_eq!(raw.gm_flag, gm_flag);
                    assert!(matches!(
                        server
                            .wire()
                            .messages(0x3140, &record[..359], server.item_rules())[..],
                        [Message::Unreadable {
                            part: Part::Inventory,
                            ..
                        }]
                    ));
                }
            }
        }
    }

    #[test]
    fn the_titanium_servers_offer_melody() {
        for protocol in [
            ServerProtocol::Project1999,
            ServerProtocol::EqEmu,
            ServerProtocol::Quarm,
            ServerProtocol::Takp,
        ] {
            assert_eq!(
                offers(server_type(protocol)).contains(&Capability::Melody),
                matches!(
                    protocol,
                    ServerProtocol::EqEmu | ServerProtocol::Project1999
                ),
                "{protocol:?}"
            );
        }
    }

    #[test]
    fn the_titanium_song_rules_bring_the_bard_refresh_timers() {
        for protocol in [
            ServerProtocol::Project1999,
            ServerProtocol::EqEmu,
            ServerProtocol::Quarm,
            ServerProtocol::Takp,
        ] {
            assert_eq!(
                offers(server_type(protocol)).contains(&Capability::BardRefreshTimers),
                matches!(
                    protocol,
                    ServerProtocol::EqEmu | ServerProtocol::Project1999
                ),
                "{protocol:?}"
            );
        }
    }

    #[test]
    fn the_titanium_servers_offer_the_bard_stop_request() {
        for protocol in [
            ServerProtocol::Project1999,
            ServerProtocol::EqEmu,
            ServerProtocol::Quarm,
            ServerProtocol::Takp,
        ] {
            assert_eq!(
                offers(server_type(protocol)).contains(&Capability::StoppingSongs),
                matches!(
                    protocol,
                    ServerProtocol::EqEmu | ServerProtocol::Project1999
                )
            );
        }
    }

    #[test]
    fn each_server_says_which_spell_action_is_a_landing_once_checked() {
        assert_eq!(
            server_type(ServerProtocol::EqEmu).spell_landing_flag(),
            Some(4)
        );
        // TAKP and Quarm send flag 0 as a spell lands, to everyone near, and
        // flag 4 to the target and caster once it takes hold.
        for protocol in [ServerProtocol::Quarm, ServerProtocol::Takp] {
            assert_eq!(server_type(protocol).spell_landing_flag(), Some(0));
        }
        // P99 waits for its own evidence.
        assert_eq!(
            server_type(ServerProtocol::Project1999).spell_landing_flag(),
            None
        );
    }

    #[test]
    fn eqmac_servers_provide_the_features_built_for_them() {
        // Quarm shares TAKP's movement, falls, jumps, zone handoff and
        // posture/camp lifecycle, abilities, casting, basic spellbook and
        // personal inventory actions, and, each from its own handlers, its
        // giving, groups, listing and translocate (6.576); both search the
        // Bazaar from source (6.580), and each answers `/who all` and friends
        // from its own handlers (6.583), and rolls, assists and splits the
        // same way (6.585), corpses (6.591), pets (6.595), and resurrection and
        // sacrifice answers (6.596), training (6.597), tradeskills and
        // world containers (6.598), `/disc` and `/shield` (6.603), and emotes,
        // yells, buff cancels, book edits, surnames, petitions and bug reports
        // (6.604), inspection answers from the program's own reply
        // (6.621), and the program's duel (6.622). Other features await
        // their own evidence.
        let setup = Setup::new("Tester", AutoEat::default());
        let quarm = server_type(ServerProtocol::Quarm);
        assert_eq!(quarm.features(&setup).len(), 37);
        assert_eq!(
            offers(quarm),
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
                Capability::UsingDisciplines,
                Capability::FriendsWho,
                Capability::Splitting,
                Capability::Yelling,
                Capability::ApplyingPoison,
                Capability::Dueling,
                Capability::Surnaming,
                Capability::Petitioning,
                Capability::ReportingBugs,
                Capability::Shielding,
                Capability::BazaarSearching,
                Capability::DisciplineReuse,
                Capability::InspectAnswer,
                Capability::DecliningDuels,
            ]
        );
        let takp = server_type(ServerProtocol::Takp);
        assert_eq!(takp.features(&setup).len(), 39);
        // TAKP offers what Quarm does, and the bleed-out report after the
        // environmental damage.
        let mut expected = offers(quarm);
        let at = expected
            .iter()
            .position(|offered| *offered == Capability::EnvironmentalDamage)
            .unwrap();
        expected.insert(at + 1, Capability::BleedingOut);
        assert_eq!(offers(takp), expected);
        for server in [quarm, takp] {
            assert_eq!(
                server.wire().encode(&Request::Camp, SENDER).unwrap(),
                eq_network_game::quarm::camp()
            );
            assert!(server.protect(&[0; 464]).unwrap().is_none());
            assert!(!server.start_choice());
        }
    }

    #[test]
    fn each_server_type_creates_characters_in_its_generation_or_not_at_all() {
        let character = eq_network_game::creation::NewCharacter::with_points_in(
            "Testcleric",
            (1, 2, 0),
            (212, 2),
            4,
        )
        .unwrap();
        let approval = |protocol| {
            server_type(protocol)
                .creation()
                .map(|creation| creation.approval(&character).unwrap().opcode)
        };
        let titanium = Some(eq_network_game::creation::APPROVE_NAME_OPCODE);
        assert_eq!(approval(ServerProtocol::Project1999), titanium);
        assert_eq!(approval(ServerProtocol::EqEmu), titanium);
        assert_eq!(
            approval(ServerProtocol::Takp),
            Some(eq_network_game::creation::EQMAC_APPROVE_NAME_OPCODE)
        );
        assert_eq!(
            approval(ServerProtocol::Quarm),
            Some(eq_network_game::creation::EQMAC_APPROVE_NAME_OPCODE)
        );
    }

    #[test]
    fn p99_plays_on_its_own_worlds_and_the_test_world_while_the_rest_play_on_any() {
        let p99 = server_type(ServerProtocol::Project1999);
        for world in [
            "Project 1999: Green (Velious, PvE)",
            "Project 1999: Blue (Velious, PvE)",
            "Project 1999: Red (Velious, PvP)",
            "PROJECT 1999: A new color",
            "An Interesting Hole",
            "an interesting hole II",
        ] {
            assert!(p99.plays_on(world), "{world}");
        }
        for world in [
            "Example EQEmu Server",
            "Not Project 1999",
            " Project 1999: Green",
            "A Hole",
            "",
        ] {
            assert!(!p99.plays_on(world), "{world}");
        }
        for protocol in [
            ServerProtocol::EqEmu,
            ServerProtocol::Quarm,
            ServerProtocol::Takp,
        ] {
            let server = server_type(protocol);
            for world in ["Example EQEmu Server", "Project 1999: Green", ""] {
                assert!(server.plays_on(world), "{protocol:?} {world}");
            }
        }
    }

    #[test]
    fn p99_protects_and_halves_saved_headings_while_eqemu_takes_falls() {
        let p99 = server_type(ServerProtocol::Project1999);
        assert_eq!(
            p99.wire().encode(&Request::Camp, SENDER).unwrap(),
            titanium_camp()
        );
        assert!(p99.protect(&[0; 464]).unwrap().is_some());
        assert!(p99.protect(&[0; 10]).is_err());
        assert!((p99.profile_turn() - 256.0).abs() < f32::EPSILON);
        assert!(!p99.start_choice());
        // Falls and jumps follow the Titanium program; recorded P99 jump
        // notices use the same opcode and empty body.
        assert!(offers(p99).contains(&Capability::Falling));
        assert!(offers(p99).contains(&Capability::EnvironmentalDamage));
        assert!(offers(p99).contains(&Capability::Jumping));
        let eqemu = server_type(ServerProtocol::EqEmu);
        assert_eq!(
            eqemu.wire().encode(&Request::Camp, SENDER).unwrap(),
            titanium_camp()
        );
        assert!(eqemu.protect(&[0; 464]).unwrap().is_none());
        assert!((eqemu.profile_turn() - 512.0).abs() < f32::EPSILON);
        assert!(eqemu.start_choice());
        assert!(offers(eqemu).contains(&Capability::Falling));
    }

    #[test]
    fn p99_jump_uses_the_recorded_notice_only_after_motion_admission() {
        use super::super::{
            feature::{testing, World},
            ClientCommand,
        };
        use std::time::Instant;
        let server = server_type(ServerProtocol::Project1999);
        let mut feature = server
            .motion(&Setup::new("Tester", AutoEat::default()))
            .unwrap()
            .feature;
        let mut world = World::new(5);
        let jump = ClientCommand::Posture(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(PostureCommand::Jump {
                posture: eq_network_game::command::JumpPosture::Keep,
            }),
        );
        let before = testing::run(|out| feature.handle(&jump, &mut world, out));
        before.result.unwrap();
        assert_eq!(
            before.sent,
            Vec::<eq_network_game::command::EncodedCommand>::new()
        );
        *world.own_spawn = Some(7);
        let mut player = testing::player(7);
        player.run_speed = 0.7;
        player.walk_speed = 0.46;
        world.player.admit(player);
        *world.admitted = Some(Instant::now());
        testing::run(|out| feature.admitted(&mut world, out))
            .result
            .unwrap();
        let report = ClientCommand::Motion(Stamp::now(5).on(MotionCommand::SpeedInputs {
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
        }));
        testing::run(|out| feature.handle(&report, &mut world, out))
            .result
            .unwrap();
        let sent = testing::run(|out| feature.handle(&jump, &mut world, out));
        sent.result.unwrap();
        assert_eq!(sent.sent.len(), 1);
        // Literal capture-derived framing; no recorded payload or identity.
        assert_eq!(sent.sent[0].opcode, 0x0797);
        assert_eq!(sent.sent[0].body, Vec::<u8>::new());
        assert_eq!(
            sent.unreliable,
            Vec::<eq_network_game::command::EncodedCommand>::new()
        );
    }

    #[test]
    fn character_looks_are_kept_only_where_the_list_is_checked_to_carry_them() {
        use eq_network_game::GameDialect;
        let listed = |protocol| server_type(protocol).character_preview();
        assert!(listed(ServerProtocol::EqEmu));
        assert!(listed(ServerProtocol::Takp));
        assert!(listed(ServerProtocol::Project1999));
        assert!(listed(ServerProtocol::Quarm));
        assert!(!Empty.character_preview());
        let mut body = vec![0; 1620];
        body[..7].copy_from_slice(b"Example");
        body[640] = 30;
        body[660..662].copy_from_slice(&330u16.to_le_bytes());
        for protocol in [ServerProtocol::Takp, ServerProtocol::Quarm] {
            let entries = super::super::world::character_list_unheard(
                server_type(protocol),
                GameDialect::EqMac,
                &body,
            )
            .unwrap();
            assert_eq!(entries[0].level, Some(30), "{protocol:?}");
            assert_eq!(
                entries[0].look.map(|look| look.race),
                Some(330),
                "{protocol:?}"
            );
        }
    }

    #[test]
    fn public_previews_keep_equipment_and_sparse_slots_without_relaxing_validation() {
        // Independent wire offsets: Titanium's name/race arrays and Quarm's
        // common CharacterSelect_Struct. Only synthetic names and values.
        for (protocol, dialect, size, name, level, zone, race, width, gear, tint, primary) in [
            (
                ServerProtocol::Project1999,
                GameDialect::Titanium,
                1704,
                1024,
                1694,
                964,
                0,
                4,
                420,
                40,
                912,
            ),
            (
                ServerProtocol::Quarm,
                GameDialect::EqMac,
                1620,
                0,
                640,
                680,
                660,
                2,
                740,
                1100,
                1480,
            ),
        ] {
            let mut body = vec![0; size];
            let slot = 3;
            body[name + slot * 64..name + slot * 64 + 7].copy_from_slice(b"Example");
            body[level + slot] = 17;
            body[zone + slot * 4..zone + slot * 4 + 4].copy_from_slice(&22u32.to_le_bytes());
            body[race + slot * width..race + (slot + 1) * width]
                .copy_from_slice(&128u32.to_le_bytes()[..width]);
            body[gear + (slot * 9 + 1) * 4..gear + (slot * 9 + 2) * 4]
                .copy_from_slice(&2u32.to_le_bytes());
            body[tint + (slot * 9 + 1) * 4..tint + (slot * 9 + 2) * 4]
                .copy_from_slice(&[0x10, 0x20, 0xc0, 0xff]);
            body[primary + slot * 4..primary + (slot + 1) * 4]
                .copy_from_slice(&240u32.to_le_bytes());
            let read = |body: &[u8]| {
                super::super::world::character_list_unheard(server_type(protocol), dialect, body)
            };
            let entries = read(&body).unwrap();
            assert_eq!(entries.len(), 1);
            assert_eq!(
                (entries[0].slot, entries[0].level, entries[0].zone_id),
                (3, Some(17), Some(22))
            );
            let look = entries[0].look.unwrap();
            assert_eq!(look.race, 128);
            assert_eq!(look.appearance.materials[1], 2);
            assert_eq!(look.appearance.materials[7], 240);
            assert_eq!(look.appearance.tints[1], Some([0xc0, 0x20, 0x10]));
            assert!(read(&body[..size - 1]).is_err());
            body[name..name + 7].copy_from_slice(b"example");
            assert!(read(&body).is_err(), "duplicate names remain invalid");
        }
    }

    #[test]
    fn p99_and_eqemu_provide_every_feature_one_each() {
        // The map, deleting spells, merchants' offers, raids and the
        // server's tick are offered on EQEmu alone. P99 takes falls' damage by
        // the Titanium program (6.332); only EQEmu waits for the answer to the end of
        // hiding; only EQEmu answers sacrifices, read from its source and not
        // yet checked live; only EQEmu takes the show-helm option; and only
        // EQEmu lists petitions and bug reports (6.511) and titles (6.516),
        // and keeps a task journal (6.546). Both tell the profile's bandolier
        // sets and belt (6.559).
        // Both Titanium policies retain the verified own-player stun timer,
        // and both read the AA facts the air counter needs (6.491).
        for (protocol, count) in [
            (ServerProtocol::Project1999, 40),
            (ServerProtocol::EqEmu, 55),
        ] {
            let server = server_type(protocol);
            let setup = Setup::new("Tester", AutoEat::default());
            assert_eq!(server.features(&setup).len(), count, "{protocol:?}");
        }
        for capability in [
            Capability::Sacrifice,
            Capability::Map,
            Capability::DeletingSpells,
            Capability::MerchantOffers,
            Capability::Raiding,
            Capability::ServerTicks,
            Capability::ShowingHelm,
            Capability::BoatControl,
            Capability::Petitioning,
            Capability::ReportingBugs,
            Capability::SendingFeedback,
            Capability::LookingForGroup,
        ] {
            assert!(!offers(server_type(ServerProtocol::Project1999)).contains(&capability));
            assert!(offers(server_type(ServerProtocol::EqEmu)).contains(&capability));
        }
        assert!(offers(server_type(ServerProtocol::Project1999)).contains(&Capability::Grouping));
        // Both Titanium providers offer the contacts, guild, coin-sharing,
        // tracking and boat-riding requests the program sends.
        for protocol in [ServerProtocol::Project1999, ServerProtocol::EqEmu] {
            let capabilities = offers(server_type(protocol));
            for capability in [
                Capability::FriendsWho,
                Capability::GuildRoster,
                Capability::GuildManagement,
                Capability::BankerChange,
                Capability::Splitting,
                Capability::Tracking,
                Capability::BoatRiding,
            ] {
                assert!(
                    capabilities.contains(&capability),
                    "{protocol:?} {capability:?}"
                );
            }
        }
        // Both Titanium providers offer the ordinary social commands.
        for protocol in [ServerProtocol::Project1999, ServerProtocol::EqEmu] {
            let capabilities = offers(server_type(protocol));
            for capability in [
                Capability::Listing,
                Capability::Rolling,
                Capability::Emoting,
                Capability::Assisting,
                Capability::MovingSpells,
                Capability::Reading,
                Capability::Training,
                Capability::Resurrection,
                Capability::Translocate,
                Capability::Tradeskills,
                Capability::WorldContainers,
                Capability::ServerDialogs,
                Capability::PlayerInspection,
            ] {
                assert!(
                    capabilities.contains(&capability),
                    "{protocol:?} {capability:?}"
                );
            }
        }
    }

    #[test]
    fn only_eqemu_lists_the_title_list_and_choice() {
        assert!(offers(server_type(ServerProtocol::EqEmu)).contains(&Capability::Titling));
        for protocol in [
            ServerProtocol::Project1999,
            ServerProtocol::Quarm,
            ServerProtocol::Takp,
            ServerProtocol::EqEmuRof2,
        ] {
            assert!(
                !offers(server_type(protocol)).contains(&Capability::Titling),
                "{protocol:?}"
            );
        }
    }

    #[test]
    fn only_the_mac_era_servers_offer_the_bazaar_search_from_source() {
        // TAKP and Quarm from their source (6.580); stock EQEmu once its
        // local live row passes (6.550a); P99's era has no Bazaar.
        for (protocol, offered) in [
            (ServerProtocol::EqEmu, false),
            (ServerProtocol::Project1999, false),
            (ServerProtocol::Quarm, true),
            (ServerProtocol::Takp, true),
            (ServerProtocol::EqEmuRof2, false),
        ] {
            assert_eq!(
                offers(server_type(protocol)).contains(&Capability::BazaarSearching),
                offered,
                "{protocol:?}"
            );
        }
        for bazaar in [
            super::super::bazaar::Bazaar::titanium(),
            super::super::bazaar::Bazaar::eqmac(),
        ] {
            assert_eq!(bazaar.capabilities(), [Capability::BazaarSearching]);
        }
    }

    #[test]
    fn no_server_offers_trader_browsing_before_its_live_row() {
        // Built and tested from source (6.558); stock EQEmu offers it once
        // the local live row passes.
        for protocol in [
            ServerProtocol::EqEmu,
            ServerProtocol::Project1999,
            ServerProtocol::Quarm,
            ServerProtocol::Takp,
            ServerProtocol::EqEmuRof2,
        ] {
            assert!(
                !offers(server_type(protocol)).contains(&Capability::BazaarBrowsing),
                "{protocol:?}"
            );
        }
        assert_eq!(
            super::super::bazaar::Browsing::default().capabilities(),
            [Capability::BazaarBrowsing]
        );
    }

    #[test]
    fn no_server_offers_the_bandoliers_sets_or_belt_before_their_live_rows() {
        // Built and tested from source (6.564, 6.566, 6.568); stock EQEmu offers each once
        // its local live rows pass, and P99 never does.
        for protocol in [
            ServerProtocol::EqEmu,
            ServerProtocol::Project1999,
            ServerProtocol::Quarm,
            ServerProtocol::Takp,
            ServerProtocol::EqEmuRof2,
        ] {
            let offered = offers(server_type(protocol));
            assert!(
                !offered.contains(&Capability::Bandoliers)
                    && !offered.contains(&Capability::PotionBelt)
                    && !offered.contains(&Capability::BandolierSwap)
                    && !offered.contains(&Capability::UsingPotionBelt),
                "{protocol:?}"
            );
        }
    }

    #[test]
    fn eqemu_and_the_mac_servers_list_the_surname_request() {
        // A surname stays for good, or days: EQEmu after its own live check
        // (6.507), and TAKP and Quarm from their own handlers (6.604 E5,
        // source-derived). P99 needs an attended run.
        for protocol in [
            ServerProtocol::EqEmu,
            ServerProtocol::Quarm,
            ServerProtocol::Takp,
        ] {
            assert!(
                offers(server_type(protocol)).contains(&Capability::Surnaming),
                "{protocol:?}"
            );
        }
        for protocol in [ServerProtocol::Project1999, ServerProtocol::EqEmuRof2] {
            assert!(
                !offers(server_type(protocol)).contains(&Capability::Surnaming),
                "{protocol:?}"
            );
        }
    }

    #[test]
    fn eqemu_takp_and_quarm_list_shielding_from_their_own_source() {
        // `EQEmu` from its source (6.517), TAKP and Quarm from theirs
        // (6.603 G2): P99 waits for an attended run, and RoF2 for its own
        // wire.
        for protocol in [
            ServerProtocol::EqEmu,
            ServerProtocol::Quarm,
            ServerProtocol::Takp,
        ] {
            assert!(
                offers(server_type(protocol)).contains(&Capability::Shielding),
                "{protocol:?}"
            );
        }
        for protocol in [ServerProtocol::Project1999, ServerProtocol::EqEmuRof2] {
            assert!(
                !offers(server_type(protocol)).contains(&Capability::Shielding),
                "{protocol:?}"
            );
        }
    }

    #[test]
    fn only_eqemu_lists_destroying_coins() {
        // `EQEmu`'s `Client::OPMoveCoin` takes slot -1 as destroyed, read
        // from its source (6.512). P99's server source isn't open, so it
        // waits for an attended check; TAKP's encoder is built but its server
        // type waits for its own live check, Quarm's source wasn't read, and
        // RoF2's send is inferred (6.489).
        assert!(offers(server_type(ServerProtocol::EqEmu)).contains(&Capability::DestroyingCoins));
        for protocol in [
            ServerProtocol::Project1999,
            ServerProtocol::Quarm,
            ServerProtocol::Takp,
            ServerProtocol::EqEmuRof2,
        ] {
            assert!(
                !offers(server_type(protocol)).contains(&Capability::DestroyingCoins),
                "{protocol:?}"
            );
        }
    }

    #[test]
    fn only_eqemu_answers_the_end_of_hiding() {
        // EQEmu keeps the player hidden until the client answers; P99's
        // answer waits for a live check there, and TAKP and Quarm end the
        // hiding themselves.
        let setup = Setup::new("Tester", AutoEat::default());
        for protocol in [
            ServerProtocol::Project1999,
            ServerProtocol::Quarm,
            ServerProtocol::Takp,
        ] {
            assert!(
                server_type(protocol).hide_answer(&setup).is_none(),
                "{protocol:?}"
            );
        }
        assert!(server_type(ServerProtocol::EqEmu)
            .hide_answer(&setup)
            .is_some());
    }

    #[test]
    fn only_p99_has_been_watched_taking_the_machines_weekly_account() {
        // The report was read off the wire on P99 (2026-10-30), record and
        // stamp together; the same gatherer sits in the program `EQEmu`
        // worlds take, but no report has been watched leaving for them, so
        // they keep the silent default until one is. Neither EQMac type
        // ever showed it under wine either.
        assert!(server_type(ServerProtocol::Project1999).sends_system_info());
        for protocol in [
            ServerProtocol::EqEmu,
            ServerProtocol::Quarm,
            ServerProtocol::Takp,
        ] {
            assert!(
                !server_type(protocol).sends_system_info(),
                "{protocol:?} lists a send nobody has watched"
            );
        }
    }

    #[test]
    fn only_p99_offers_the_opt_in_list_presence_reply() {
        assert!(server_type(ServerProtocol::Project1999).answers_list_polls());
        for protocol in [
            ServerProtocol::EqEmu,
            ServerProtocol::Quarm,
            ServerProtocol::Takp,
        ] {
            assert!(
                !server_type(protocol).answers_list_polls(),
                "{protocol:?} offers a P99-only list reply"
            );
        }
    }

    #[test]
    fn every_checked_server_type_offers_the_explicit_gameplay_departures_for_testing() {
        for protocol in [
            ServerProtocol::EqEmu,
            ServerProtocol::Project1999,
            ServerProtocol::Quarm,
            ServerProtocol::Takp,
        ] {
            assert!(
                server_type(protocol).offers_gameplay_departures(),
                "{protocol:?} withholds the gameplay departures the owner is testing"
            );
        }
    }

    #[test]
    fn only_takp_takes_the_clients_report_of_a_bleed_out() {
        // Titanium's servers announce the player's death themselves, and
        // Quarm's is not checked yet.
        for protocol in [
            ServerProtocol::Project1999,
            ServerProtocol::EqEmu,
            ServerProtocol::Quarm,
        ] {
            assert!(!offers(server_type(protocol)).contains(&Capability::BleedingOut));
        }
        assert!(offers(server_type(ServerProtocol::Takp)).contains(&Capability::BleedingOut));
    }

    #[test]
    fn p99_leaves_the_map_to_the_player_where_eqemu_offers_it() {
        let p99 = server_type(ServerProtocol::Project1999);
        assert_eq!(listed(p99, true), [Capability::Map]);
        assert!(!offers(p99).contains(&Capability::Map));
        let eqemu = server_type(ServerProtocol::EqEmu);
        assert!(offers(eqemu).contains(&Capability::Map));
        // Every other server type leaves nothing to the player.
        for server in [
            eqemu,
            server_type(ServerProtocol::Quarm),
            server_type(ServerProtocol::Takp),
            &Empty,
        ] {
            assert_eq!(listed(server, true), Vec::<Capability>::new());
        }
    }

    #[test]
    fn only_spawn_packets_are_decrypted_with_the_session_key() {
        let shield = WorldCodec::new(&[0; 464]).unwrap();
        let plain = vec![1, 2, 3, 4];
        let mut other = plain.clone();
        shield.spawns(0x14cb, &mut other, b"0123456789").unwrap();
        assert_eq!(other, plain);
        for opcode in [0x2e78, 0x1860] {
            let mut spawns = plain.clone();
            shield.spawns(opcode, &mut spawns, b"0123456789").unwrap();
            assert_ne!(spawns, plain);
            p99::session_xor(&mut spawns, b"0123456789").unwrap();
            assert_eq!(spawns, plain);
        }
    }
}
