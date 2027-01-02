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
    bandolier::{Bandolier, Offered},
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
    gear::Gear,
    groups::Groups,
    guilds::Guilds,
    hazards::Hazards,
    hiding::HideAnswer,
    inventory::{Allowances, Belongings},
    listing::{Listing, Looking},
    looting::Looting,
    map::Map,
    motion::Motion,
    objects::GroundObjects,
    offers::MerchantOffers,
    pets::Pets,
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
    hazards::Hazard,
    inventory::ItemRules,
    merchant::Quotes,
    server_rules::{Server, ServerRules},
    GameDialect,
};

/// What a zone session builds its features with.
pub(super) struct Setup<'a> {
    /// The player's name, which the transfers feature reads the server's
    /// answers by.
    pub(super) character: &'a str,
    /// What the session may eat and drink on its own.
    pub(super) auto_eat: eq_network_game::food::AutoEat,
    /// The character's choice for item list confirmation.
    pub(super) answer_list_polls: std::rc::Rc<std::cell::Cell<bool>>,
    /// The last meditation report from this character's zone sessions.
    pub(super) meditation: std::rc::Rc<std::cell::Cell<bool>>,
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
            meditation: std::rc::Rc::default(),
            answer_list_polls: std::rc::Rc::default(),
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
    /// How the server plays: every rule that is not the client generation's
    /// own, with what each rests on.
    fn rules(&self) -> &'static ServerRules;

    /// The client generation's packets the server speaks.
    fn wire(&self) -> &'static dyn Wire;

    /// The client generation the server speaks, as its wire names it. Every
    /// feature that goes by the generation is given this one.
    fn dialect(&self) -> GameDialect {
        self.wire().dialect()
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

    /// How the server's item records are read.
    fn item_rules(&self) -> ItemRules {
        self.rules().eqmac_item_records.value
    }

    /// How the world creates characters, if it creates them for this
    /// server type.
    fn creation(&self) -> Option<&'static dyn Creation> {
        self.rules().creation.value.map(creation::by)
    }

    /// Whether the session sends a server filter change at once
    /// ([`crate::world::Capability::ServerFiltersAtOnce`]): where the
    /// generation's official client sends it again on every change
    /// ([`eq_network_game::filters::sent_on_every_change`]), whatever the
    /// server. Elsewhere a change waits for the next zone-in.
    fn server_filters_at_once(&self) -> bool {
        eq_network_game::filters::sent_on_every_change(self.dialect())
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

    /// Only a server with item lists supplies this admission-local feature.
    fn item_lists(&self, setup: &Setup<'_>) -> Provided {
        if self.rules().item_lists.value {
            let preference = (self.rules().list_polls.value
                && self.rules().gameplay_departures.value)
                .then(|| std::rc::Rc::clone(&setup.answer_list_polls));
            offer(Box::new(super::item_list::ItemLists::new(preference)))
        } else {
            None
        }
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

    /// A merchant-price projection selected by this policy. Received purse
    /// changes, not the estimate, establish actual proceeds.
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
    /// `RoF2`'s search is unread. Stock `EQEmu` offers Titanium's search,
    /// and TAKP and Quarm the Mac-era one (6.580,
    /// [`shared::eqmac_bazaar`]), from their source and not live yet: rows
    /// 6.550a and 6.580a stay open, and the first use on each is attended.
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
    /// Titanium, and saving, clearing and swapping sets, which stock `EQEmu`
    /// alone takes. P99, whose era has no bandolier, never does.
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

    /// Telling others what the player wears, and showing or hiding their
    /// helm, where the client generation does.
    fn gear(&self, _setup: &Setup<'_>) -> Provided {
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

    /// Existing petitions, bug reports and feedback paths. Offering them is
    /// separate from attended verification and does not send a staff report.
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
            self.item_lists(setup),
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
            self.gear(setup),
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
        offer, Abilities, Ability, Allowances, Belongings, BleedingOut, Camp, Character, Clock,
        Combat, Corpses, Doors, Edits, Entities, Exchanges, Feature, GameDialect, Gear,
        GroundObjects, Groups, Hazard, Hazards, HideAnswer, Home, ItemCount, Listing, Looking,
        Looting, Map, Marks, MerchantOffers, Motion, Pets, Provided, Quotes, Raids, Reading,
        Resurrection, Sacrifice, ServerRules, Setup, Socials, Spellbook, Surnames, Talk, Targeting,
        Ticks, Tradeskills, Training, Transfers, Translocate, Who,
    };

    pub(super) fn spellbook(rules: &ServerRules, setup: &Setup<'_>) -> Box<dyn Feature> {
        let mut book = Spellbook::new(Edits {
            deleting: rules.spell_deletion.value,
            moving: true,
        });
        if rules.report_meditation.value {
            book.report_meditation(std::rc::Rc::clone(&setup.meditation));
        }
        Box::new(book)
    }

    /// The inventory, whose items the player moves under the server type's
    /// rules, with what else it allows, and merchant packets priced as
    /// `quotes` says; the session eats as the player chose.
    pub(super) fn inventory_under(
        rules: &ServerRules,
        quotes: Quotes,
        allows: Allowances,
        setup: &Setup<'_>,
    ) -> Provided {
        offer(Box::new(Belongings::under(
            rules,
            quotes,
            allows,
            setup.auto_eat,
        )?))
    }

    /// Moving, with or without the falls the server takes, and jumps where
    /// it takes falls and the generation's notice of a jump is known;
    /// `spell_landing` is the server type's
    /// [`ServerRules::spell_landing_flag`], on which the
    /// player's speed inputs are asked for again.
    pub(super) fn motion(falls: bool, jumps: bool, spell_landing: Option<u8>) -> Box<dyn Feature> {
        Box::new(Motion::new(falls, jumps, spell_landing))
    }

    pub(super) fn character(program: GameDialect) -> Box<dyn Feature> {
        Box::new(Character::new(program))
    }

    pub(super) fn entities(dialect: GameDialect) -> Box<dyn Feature> {
        Box::new(Entities::new(dialect))
    }

    pub(super) fn targeting() -> Box<dyn Feature> {
        Box::new(Targeting)
    }

    /// Considering and attacking, with a notice before each change of the
    /// attack toggle where the client generation sends one.
    pub(super) fn combat(rules: &ServerRules) -> Box<dyn Feature> {
        Box::new(Combat::new(rules))
    }

    pub(super) fn looting(rules: &ServerRules) -> Box<dyn Feature> {
        Box::new(Looting::new(rules))
    }

    pub(super) fn exchange() -> Box<dyn Feature> {
        Box::<Exchanges>::default()
    }

    pub(super) fn titanium_exchange() -> Box<dyn Feature> {
        Box::new(Exchanges::titanium())
    }

    pub(super) fn abilities(rules: &ServerRules, listed: &'static [Ability]) -> Box<dyn Feature> {
        Box::new(Abilities::new(listed, rules.bandage_stock.value))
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

    pub(super) fn doors(dialect: GameDialect) -> Box<dyn Feature> {
        Box::new(Doors::for_generation(dialect))
    }

    pub(super) fn ground_items(dialect: GameDialect) -> Box<dyn Feature> {
        Box::new(GroundObjects::for_generation(dialect))
    }

    /// The Mac-era Bazaar search, source-derived and not live (6.580):
    /// TAKP's and Quarm's `Client::Handle_OP_BazaarSearch` and
    /// `Client::SendBazaarResults` are the same.
    pub(super) fn eqmac_bazaar() -> Box<dyn Feature> {
        Box::new(super::super::bazaar::Bazaar::eqmac())
    }

    pub(super) fn transfers(
        rules: &ServerRules,
        setup: &Setup<'_>,
        home: Home,
    ) -> Box<dyn Feature> {
        Box::new(Transfers::new(setup.character, home).under(rules))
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

    pub(super) fn corpses(rules: &ServerRules) -> Box<dyn Feature> {
        Box::new(Corpses::new(rules))
    }

    pub(super) fn buffs(rules: &ServerRules) -> Box<dyn Feature> {
        Box::new(super::Buffs::new(rules.buff_cancel.value))
    }

    /// The program's own duel, which every server passes on.
    pub(super) fn duel(program: GameDialect) -> Box<dyn Feature> {
        Box::new(super::super::duel::ProgramDuel::new(program))
    }

    pub(super) fn pets(rules: &ServerRules) -> Box<dyn Feature> {
        Box::new(Pets::new(rules.pet_orders.value))
    }

    pub(super) fn training(rules: &ServerRules) -> Box<dyn Feature> {
        Box::new(Training::new(rules.skill_training.value))
    }

    pub(super) fn resurrection(rules: &ServerRules) -> Box<dyn Feature> {
        Box::new(Resurrection::new(rules))
    }

    pub(super) fn sacrifice(rules: &ServerRules) -> Provided {
        offer(Box::new(Sacrifice::new(rules.sacrifice_wait.value?)))
    }

    pub(super) fn translocate(rules: &ServerRules) -> Box<dyn Feature> {
        Box::new(Translocate::new(rules))
    }

    pub(super) fn reading() -> Box<dyn Feature> {
        Box::new(Reading)
    }

    pub(super) fn tradeskills(program: GameDialect, rules: &ServerRules) -> Box<dyn Feature> {
        Box::new(Tradeskills::new(program, rules))
    }

    pub(super) fn map() -> Box<dyn Feature> {
        Box::new(Map)
    }

    pub(super) fn merchant_offers() -> Box<dyn Feature> {
        Box::new(MerchantOffers)
    }

    pub(super) fn groups(rules: &ServerRules) -> Box<dyn Feature> {
        Box::new(Groups::new(rules.group_requests.value))
    }

    /// Away (where its update is known), anonymous and roleplaying.
    pub(super) fn listing(rules: &ServerRules, away_known: bool) -> Box<dyn Feature> {
        Box::new(Listing::new(rules, away_known))
    }

    pub(super) fn socials(program: GameDialect, rules: &ServerRules) -> Box<dyn Feature> {
        Box::new(Socials::new(program, rules))
    }

    pub(super) fn surnames(rules: &ServerRules) -> Box<dyn Feature> {
        Box::new(Surnames::new(rules.surname_limits.value))
    }

    pub(super) fn gear() -> Box<dyn Feature> {
        Box::<Gear>::default()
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

/// Project 1999: Titanium with V62 protection and 256-unit saved headings.
/// Falls and jumps follow the Titanium program; recorded P99 jump notices
/// match its empty packet (see `docs/public-server-gaps.md`).
struct Project1999;

impl ServerType for Project1999 {
    fn rules(&self) -> &'static ServerRules {
        Server::Project1999.rules()
    }

    // Existing Titanium implementations are offered on P99; attended checks
    // establish deployed behavior separately from this allowance policy.
    fn boats(&self, setup: &Setup<'_>) -> Provided {
        EqEmu.boats(setup)
    }

    fn duel(&self, setup: &Setup<'_>) -> Provided {
        EqEmu.duel(setup)
    }

    fn surnames(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::surnames(self.rules()))
    }

    fn raids(&self, setup: &Setup<'_>) -> Provided {
        EqEmu.raids(setup)
    }

    fn looking(&self, setup: &Setup<'_>) -> Provided {
        EqEmu.looking(setup)
    }

    fn ticks(&self, setup: &Setup<'_>) -> Provided {
        EqEmu.ticks(setup)
    }

    fn gear(&self, setup: &Setup<'_>) -> Provided {
        EqEmu.gear(setup)
    }

    fn merchant_offers(&self, setup: &Setup<'_>) -> Provided {
        EqEmu.merchant_offers(setup)
    }

    fn hide_answer(&self, setup: &Setup<'_>) -> Provided {
        EqEmu.hide_answer(setup)
    }

    fn reports(&self, setup: &Setup<'_>) -> Provided {
        EqEmu.reports(setup)
    }

    fn chat_channels(&self) -> bool {
        EqEmu.chat_channels()
    }

    fn dialogs(&self) -> Provided {
        offer(Box::<Dialogs>::default())
    }

    /// The same Titanium program rides boats on P99; its riding wire is the
    /// program's own, not a server choice (reads R36, R36b).
    fn riders(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(super::riders::Riders::for_generation(
            self.dialect(),
        )))
    }

    fn resurrection(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::resurrection(self.rules()))
    }

    fn translocate(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::translocate(self.rules()))
    }

    fn training(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::training(self.rules()))
    }

    /// The native fade and clear are a single explicit player action.
    fn buff_cancellation(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::buffs(self.rules()))
    }

    /// Ordinary Titanium group senders and explicit consent (native
    /// 0x49d3cc/0x49d654/0x49d7b6/0x49d8bd), with roster state from
    /// 0x458738. Public P99 partner compatibility remains a separate check.
    fn groups(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::groups(self.rules()))
    }

    /// Titanium's native inventory read path and a recorded P99 note exchange
    /// agree on window 0xff, kind and NUL-terminated item-derived text name.
    fn reading(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::reading())
    }

    fn tradeskills(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::tradeskills(self.dialect(), self.rules()))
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

    /// A Bard's `/stopsong` sends what the Titanium program sends (read R16).
    fn casting(&self, _setup: &Setup<'_>) -> Provided {
        // `/melody` is offered on P99 by Adam's word (11-23).
        offer(Box::new(
            Casting::with_titanium_combat(true, self.rules().knight_reuse.value)
                .with_disciplines_by_name(self.rules().disciplines_by_name.value)
                .with_cast_stop()
                .with_melody(),
        ))
    }

    /// Moving the book's spells works on P99 as on `EQEmu` (checked with the
    /// official client, 2026-10-03); deleting one does not there, so it
    /// stays off.
    fn spellbook(&self, setup: &Setup<'_>) -> Provided {
        offer(shared::spellbook(self.rules(), setup))
    }

    /// Splitting and a banker's change send what the Titanium program sends
    /// (program read R6: 0x4848 from `/split`, 0x6a5b from the bank window's
    /// Change button); the server decides what it allows.
    fn inventory(&self, setup: &Setup<'_>) -> Provided {
        shared::inventory_under(
            self.rules(),
            Quotes::WithRate,
            Allowances {
                // Titanium has no negotiated drop flag. Offer the ordinary
                // cursor action here with the same checks as local EQEmu.
                ground_drop: true,
                splitting: true,
                banker_change: true,
                destroying_coins: true,
                ..Allowances::STANDARD
            },
            setup,
        )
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
            Motion::new(true, true, self.rules().spell_landing_flag.value).with_swimming(),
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
        offer(shared::character(self.dialect()))
    }

    fn entities(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::entities(self.dialect()))
    }

    fn targeting(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::targeting())
    }

    fn combat(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::combat(self.rules()))
    }

    fn looting(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::looting(self.rules()))
    }

    fn exchange(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::titanium_exchange())
    }

    fn abilities(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::abilities(self.rules(), &Ability::ALL))
    }

    fn talk(&self, setup: &Setup<'_>) -> Provided {
        offer(shared::talk(setup))
    }

    fn camp(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::camp())
    }

    fn doors(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::doors(self.dialect()))
    }

    fn ground_items(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::ground_items(self.dialect()))
    }

    fn transfers(&self, setup: &Setup<'_>) -> Provided {
        offer(shared::transfers(self.rules(), setup, Home::Offered))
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
        offer(shared::socials(self.dialect(), self.rules()))
    }

    /// The Titanium AFK and anonymity appearance types (6.404).
    fn listing(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::listing(self.rules(), true))
    }

    fn corpses(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::corpses(self.rules()))
    }

    fn pets(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::pets(self.rules()))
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
    fn rules(&self) -> &'static ServerRules {
        Server::EqEmu.rules()
    }

    /// The read-only search, from its source (6.550a).
    fn bazaar(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(super::bazaar::Bazaar::titanium()))
    }

    fn purchases(&self) -> Provided {
        offer(Box::<super::purchases::Purchases>::default())
    }

    /// Opens a chat link only when the world actually offers one. P99 shares
    /// this allowance; neither policy invents an endpoint or a connected link.
    fn chat_channels(&self) -> bool {
        true
    }

    /// The AA facts, which the air counter also needs ([`TITANIUM_HAZARDS`],
    /// 6.491), and the player's requests (6.547, 6.556, 6.581).
    fn environmental_aa(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(
            super::alternate_advancement::AlternateAdvancement::listed(),
        ))
    }

    fn dialogs(&self) -> Provided {
        offer(Box::<Dialogs>::default())
    }

    fn buff_cancellation(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::buffs(self.rules()))
    }

    fn posture(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Stances))
    }

    fn wire(&self) -> &'static dyn Wire {
        &Titanium
    }

    fn casting(&self, _setup: &Setup<'_>) -> Provided {
        // Both Titanium server policies offer the existing cast-stop path.
        offer(Box::new(
            Casting::with_titanium_combat(true, self.rules().knight_reuse.value)
                .with_cast_stop()
                .with_melody(),
        ))
    }

    fn spellbook(&self, setup: &Setup<'_>) -> Provided {
        offer(shared::spellbook(self.rules(), setup))
    }

    fn inventory(&self, setup: &Setup<'_>) -> Provided {
        shared::inventory_under(
            self.rules(),
            Quotes::WithRate,
            Allowances {
                ground_drop: true,
                splitting: true,
                banker_change: true,
                // `Client::OPMoveCoin`'s slot -1 (checklist 6.512); other
                // server types list it after their own live check.
                destroying_coins: true,
                ..Allowances::STANDARD
            },
            setup,
        )
    }

    fn motion(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(
            Motion::new(true, true, self.rules().spell_landing_flag.value).with_swimming(),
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
        offer(Box::new(super::riders::Riders::for_generation(
            self.dialect(),
        )))
    }

    fn character(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::character(self.dialect()))
    }

    fn entities(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::entities(self.dialect()))
    }

    fn targeting(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::targeting())
    }

    fn combat(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::combat(self.rules()))
    }

    fn looting(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::looting(self.rules()))
    }

    fn exchange(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::titanium_exchange())
    }

    fn abilities(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::abilities(self.rules(), &Ability::ALL))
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
        offer(shared::doors(self.dialect()))
    }

    fn ground_items(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::ground_items(self.dialect()))
    }

    fn transfers(&self, setup: &Setup<'_>) -> Provided {
        offer(shared::transfers(self.rules(), setup, Home::Offered))
    }

    fn clock(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::clock())
    }

    fn who(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::who())
    }

    fn corpses(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::corpses(self.rules()))
    }

    fn pets(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::pets(self.rules()))
    }

    fn training(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::training(self.rules()))
    }

    fn resurrection(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::resurrection(self.rules()))
    }

    /// Answered only on the player's word: a yes takes their life.
    fn sacrifice(&self, _setup: &Setup<'_>) -> Provided {
        shared::sacrifice(self.rules())
    }

    /// A player answer or the Titanium timeout closes the question. On a yes
    /// `EQEmu` moves the player itself (`Client::Handle_OP_Translocate`).
    fn translocate(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::translocate(self.rules()))
    }

    /// The existing Titanium duel; offered on P99 as well, with its attended
    /// verification pending.
    fn duel(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::duel(self.dialect()))
    }

    fn reading(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::reading())
    }

    fn tradeskills(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::tradeskills(self.dialect(), self.rules()))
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
        offer(shared::groups(self.rules()))
    }

    /// Checked live on `EQEmu` with two characters.
    fn listing(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::listing(self.rules(), true))
    }

    /// The Titanium client tells the zone what its player puts on and takes
    /// off, which `EQEmu` passes on (`Client::Handle_OP_WearChange`), and
    /// its show-helm option (sitting 8f, read), which `EQEmu` takes as
    /// appearance type 43 from the player's own spawn
    /// (`Client::Handle_OP_SpawnAppearance`).
    fn gear(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::gear())
    }

    /// Titanium's `OP_LFGCommand` as `Client::Handle_OP_LFGCommand` reads
    /// it. P99 also offers it with attended verification pending; the Mac
    /// policies retain their existing behavior.
    fn looking(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::looking())
    }
    /// The task journal as `TaskManager::SendActiveTaskToClient` and the
    /// senders around it build it, from source; not yet checked live
    /// (checklist 6.546), with the player's task requests (6.555).
    fn journal(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(super::journal::Journal::default()))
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
        offer(shared::socials(self.dialect(), self.rules()))
    }

    /// Asked and answered as `Client::Handle_OP_Surname` reads it, from
    /// source. P99 also offers it; attended verification remains pending
    /// separately from provider availability.
    fn surnames(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::surnames(self.rules()))
    }

    /// Sent as `Client::Handle_OP_Shielding` reads it, from source; not
    /// yet checked live (checklist 6.517). P99's `/shield` does nothing, so
    /// it offers none; TAKP and Quarm have their own 2-byte shield (6.603 G2).
    fn shielding(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::<Shielding>::default())
    }

    /// Asked and chosen as `Client::Handle_OP_RequestTitles` and
    /// `Handle_OP_SetTitle` read them, from source; not yet checked live.
    /// P99, TAKP and Quarm have no title list.
    fn titles(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::<Titles>::default())
    }

    /// The sets are told at admission (6.559), saved, cleared (6.564) and
    /// swapped to (6.566). The potion belt is told and waits for its own
    /// live rows before it is changed or used from (6.564, 6.568).
    fn bandolier(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Bandolier::sending(Offered {
            sets: true,
            swap: true,
            belt: false,
        })))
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
    /// handlers take; the server checks who may do what. It logs a war or
    /// peace and does nothing with it, as with the official program's.
    fn guilds(&self, setup: &Setup<'_>) -> Provided {
        offer(Box::new(Guilds::with_wars(setup.guild_roster.clone())))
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
    fn rules(&self) -> &'static ServerRules {
        Server::Quarm.rules()
    }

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

    /// Quarm's own source establishes definitions/actions, separately from
    /// click support. No Doors capability or click sender is offered yet.
    fn doors(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::doors(self.dialect()))
    }

    /// Ground placement/click layouts and cursor delivery were checked in
    /// Quarm's own source. Server restrictions remain authoritative; no live
    /// compatibility is inferred from the shared generation.
    fn ground_items(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::ground_items(self.dialect()))
    }

    /// Quarm handles normal attack toggles and consideration with the shared
    /// `EQMac` layouts; only server records report combat outcomes.
    fn combat(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::combat(self.rules()))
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
    /// time for 5 s are the session's own rules (6.585b,
    /// 6.585c), and emotes and yells from their own `Handle_OP_Emote` and
    /// `Handle_OP_YellForHelp` (6.604 E1, E2). Source-derived, not live
    /// (6.585, 6.604).
    fn socials(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::socials(self.dialect(), self.rules()))
    }

    /// Cancelling a beneficial buff in the 20-byte `OP_Buff` its own
    /// `Handle_OP_Buff` reads (6.604 E3), source-derived, not live.
    fn buff_cancellation(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::buffs(self.rules()))
    }

    /// Asked and answered as its own `Handle_OP_Surname` reads it
    /// (6.604 E5), source-derived, not live.
    fn surnames(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::surnames(self.rules()))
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
        offer(shared::corpses(self.rules()))
    }

    /// Pet commands in the `EQMac` program's packets
    /// ([`eq_network_game::pets::eqmac_command`]), from Quarm's own
    /// `Handle_OP_PetCommands` at SecretsOTheP/EQMacEmu fc75fcf: the 8-byte command and target,
    /// whose numbers are Titanium's for each command it knows; taunt on, no
    /// cast and focus fall to its default and are refused
    /// ([`PetOrders::EqMac`]). Hold and feign go as asked, and the server
    /// decides by the player's AAs. A spawn's owner comes from its record
    /// (`petOwnerId`) and from charm.
    /// Quarm refuses every command but get lost while the player is
    /// invisible or hidden, with the pet's own line; the session sends the
    /// command and lets it answer. No pace (6.595a). Source-derived, not
    /// live (6.595).
    fn pets(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::pets(self.rules()))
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
        offer(shared::resurrection(self.rules()))
    }

    /// `Handle_OP_Sacrifice` at fc75fcf takes the 12-byte offer back, and
    /// any answer but 0 gives the player's life; answered only on the
    /// player's word. Source-derived, not live (6.596).
    fn sacrifice(&self, _setup: &Setup<'_>) -> Provided {
        shared::sacrifice(self.rules())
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
        offer(shared::training(self.rules()))
    }

    /// Combines in a carried kit or an open world container, and opening and
    /// closing a world container such as a forge, from Quarm's own
    /// `Object::HandleCombine`, `Object::HandleClick` and
    /// `Handle_OP_ClickObjectAction` at SecretsOTheP/EQMacEmu fc75fcf. A close
    /// leaves the container's items in it. Moves into and out of it follow
    /// Quarm's `SwapItem`: in from the cursor, out onto the empty cursor.
    /// Source-derived, not live (6.598).
    fn tradeskills(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::tradeskills(self.dialect(), self.rules()))
    }

    /// Quarm's source-derived corpse flow uses the existing inventory owner
    /// for delivery and coins, with item requests paced to its 10 ms
    /// `loot_cooldown_timer` (fc75fcf).
    /// Public-server validation remains pending.
    fn looting(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::looting(self.rules()))
    }

    /// Quarm's cast handler reads the shared 12-byte `EQMac` request and
    /// answers through its spell bar and interruption messages. Its own
    /// class, zone and expansion restrictions remain authoritative. `/disc`
    /// goes by number as Quarm's own `Handle_OP_Discipline` at fc75fcf reads
    /// it (6.603 G1), source-derived, not yet checked live.
    fn casting(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(
            Casting::with_luclin_port_begins(self.rules().luclin_port_begins.value)
                .with_eqmac_disciplines(),
        ))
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
    fn spellbook(&self, setup: &Setup<'_>) -> Provided {
        offer(shared::spellbook(self.rules(), setup))
    }

    /// Source-backed `EQMac` abilities, with Frenzy and unfinished exchanges excluded.
    fn abilities(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::abilities(
            self.rules(),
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
        shared::inventory_under(
            self.rules(),
            Quotes::of(self.dialect()),
            Allowances {
                items: true,
                poisoning: true,
                ground_drop: false,
                coins: true,
                merchants: true,
                meals: true,
                splitting: true,
                banker_change: false,
                destroying_coins: false,
            },
            setup,
        )
    }

    /// Quarm reads the same `EQMac` position/jump packets as TAKP. Speeds,
    /// collision and airborne rules remain the generation's existing rules.
    fn motion(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::motion(
            true,
            true,
            self.rules().spell_landing_flag.value,
        ))
    }

    /// Quarm's damage handler takes falling damage after the `EQMac` notice.
    fn hazards(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::hazards(&TAKP_HAZARDS, true))
    }

    /// Client-requested boundaries and bind entry use Quarm's `EQMac` world
    /// re-entry, with the same offer/refusal/correction lifecycle as TAKP.
    fn transfers(&self, setup: &Setup<'_>) -> Provided {
        offer(shared::transfers(self.rules(), setup, Home::Asked))
    }

    /// Quarm handles camp and logout using the shared `EQMac` packets.
    /// The timer/cancellation flow is tested offline; public validation is pending.
    fn camp(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::camp())
    }

    fn posture(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Stances))
    }

    fn wire(&self) -> &'static dyn Wire {
        &EqMac
    }

    fn character(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::character(self.dialect()))
    }

    fn entities(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::entities(self.dialect()))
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
        offer(shared::groups(self.rules()))
    }

    /// Anonymous and roleplaying. Source-derived, not live (6.576):
    /// Quarm's `Handle_OP_SpawnAppearance` (fc75fcf) takes the 8-byte
    /// appearance update and its anonymous type 0, 1 or 2, paced by its own
    /// toggle timer. The away update stays refused, as on TAKP.
    fn listing(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::listing(self.rules(), false))
    }

    /// Answered only on the player's word. Source-derived, not live
    /// (6.576): Quarm's `Handle_OP_Translocate` (fc75fcf) takes the 92-byte
    /// offer back with `Complete` 1 for a yes. Unlike TAKP it sends no
    /// second offer: it moves the player itself (`MovePCGuildID`, or
    /// `GoToBind` for a bind port in the bind zone), which reaches the
    /// session as its zone change. Quarm's own time limit is a rule, 0 (none)
    /// by default; the session's hour is ours, as on TAKP.
    fn translocate(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::translocate(self.rules()))
    }

    /// The `EQMac` program's duel (TAKP program reads 11g and 11h, 6.622),
    /// source-derived, not live. Quarm's own handlers (fc75fcf) keep the
    /// duel themselves: `Handle_OP_RequestDuel` swaps the two ids and
    /// passes a new challenge on, `Handle_OP_DuelResponse2` starts it and
    /// sends the challenger the accepter's `OP_RequestDuel`, and
    /// `Handle_OP_DuelResponse` ends both sides and tells the challenger
    /// with a line. The duel-won word 0x415e has no handler there.
    fn duel(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::duel(self.dialect()))
    }
}

/// A stock TAKP (`EQMacEmu`) server speaking `EQMac`, where the `EQMac`
/// features are checked first.
struct Takp;

impl ServerType for Takp {
    fn rules(&self) -> &'static ServerRules {
        Server::Takp.rules()
    }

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
    /// and the split request (6.562); Train and Activate stay refused on
    /// the Mac client until R49-41b (checklist 6.581). Quarm shares the
    /// decoding "assumed as TAKP" but isn't offered it until its own
    /// attended row.
    fn environmental_aa(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(
            super::alternate_advancement::AlternateAdvancement::listed(),
        ))
    }

    /// Definitions/actions from TAKP's door producer; unverified interaction
    /// remains unavailable while admission still replays the server state.
    fn doors(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::doors(self.dialect()))
    }

    /// Ground pickups using TAKP's own placement/click layouts, with item
    /// delivery applied solely by the existing inventory feature.
    fn ground_items(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::ground_items(self.dialect()))
    }

    /// The same verified packets and eligibility as Quarm; no blanket ALL grant.
    fn abilities(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::abilities(
            self.rules(),
            &eq_network_game::abilities::eqmac::SUPPORTED,
        ))
    }

    fn posture(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Stances))
    }

    fn wire(&self) -> &'static dyn Wire {
        &EqMac
    }

    /// Casting from the gems and items' click effects, in `EQMac`'s cast
    /// request; the cast is held until TAKP brings the spell bar back or
    /// interrupts it. `/disc` goes by number as TAKP's own
    /// `Handle_OP_Discipline` at 44afcbf reads it (6.603 G1),
    /// source-derived, not yet checked live.
    fn casting(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(
            Casting::with_luclin_port_begins(self.rules().luclin_port_begins.value)
                .with_eqmac_disciplines(),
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
    fn spellbook(&self, setup: &Setup<'_>) -> Provided {
        offer(shared::spellbook(self.rules(), setup))
    }

    fn character(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::character(self.dialect()))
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
        shared::inventory_under(
            self.rules(),
            Quotes::of(self.dialect()),
            Allowances {
                splitting: true,
                ..Allowances::STANDARD
            },
            setup,
        )
    }

    fn entities(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::entities(self.dialect()))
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
        offer(shared::motion(
            true,
            true,
            self.rules().spell_landing_flag.value,
        ))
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
        offer(shared::listing(self.rules(), false))
    }

    /// Answered only on the player's word. On a yes TAKP sends the offer
    /// again with the answer 1 and the client moves itself, which the
    /// session reads as the server's offer to move the player
    /// ([`eq_network_game::confirmations`]); the client asks as the `EQMac`
    /// program does (TAKP Batch 1 R8). Not yet checked live.
    fn translocate(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::translocate(self.rules()))
    }

    /// The `EQMac` program's duel (TAKP program reads 11g and 11h, 6.622),
    /// source-derived, not live. TAKP's own handlers (44afcbf) relay the
    /// clients' packets: `Handle_OP_RequestDuel` and
    /// `Handle_OP_DuelResponse` pass them to the other player, and
    /// `Handle_OP_DuelAccept` starts the duel. The duel-won word 0x415e has
    /// no handler there.
    fn duel(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::duel(self.dialect()))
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
    /// time for 5 s are the session's own rules (6.585b,
    /// 6.585c), and emotes and yells from their own `Handle_OP_Emote` and
    /// `Handle_OP_YellForHelp` (6.604 E1, E2). Source-derived, not live
    /// (6.585, 6.604).
    fn socials(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::socials(self.dialect(), self.rules()))
    }

    /// Cancelling a beneficial buff in the 20-byte `OP_Buff` its own
    /// `Handle_OP_Buff` reads (6.604 E3), source-derived, not live.
    fn buff_cancellation(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::buffs(self.rules()))
    }

    /// Asked and answered as its own `Handle_OP_Surname` reads it
    /// (6.604 E5), source-derived, not live.
    fn surnames(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::surnames(self.rules()))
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
        offer(shared::corpses(self.rules()))
    }

    /// Pet commands in the `EQMac` program's packets
    /// ([`eq_network_game::pets::eqmac_command`]), from TAKP's own
    /// `Handle_OP_PetCommands` at EQMacEmu/Server 44afcbf: the 8-byte command and target,
    /// whose numbers are Titanium's for each command it knows; taunt on, no
    /// cast and focus fall to its default and are refused
    /// ([`PetOrders::EqMac`]). Hold and feign go as asked, and the server
    /// decides by the player's AAs. A spawn's owner comes from its record
    /// (`petOwnerId`) and from charm. No pace (6.595a). Source-derived, not
    /// live (6.595).
    fn pets(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::pets(self.rules()))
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
        offer(shared::resurrection(self.rules()))
    }

    /// `Handle_OP_Sacrifice` at 44afcbf takes the 12-byte offer back while
    /// it is pending (3,610 s), and any answer but 0 gives the player's life
    /// if the caster is still the same; answered only on the player's word.
    /// Source-derived, not live (6.596).
    fn sacrifice(&self, _setup: &Setup<'_>) -> Provided {
        shared::sacrifice(self.rules())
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
        offer(shared::training(self.rules()))
    }

    /// Combines in a carried kit or an open world container, and opening and
    /// closing a world container such as a forge, from TAKP's own
    /// `Object::HandleCombine`, `Object::HandleClick` and
    /// `Handle_OP_ClickObjectAction` at EQMacEmu/Server 44afcbf. A close
    /// leaves the container's items in it. Moves keep to Quarm's stricter
    /// rule, which TAKP also accepts. Source-derived, not live (6.598).
    fn tradeskills(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::tradeskills(self.dialect(), self.rules()))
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
    /// so item requests are paced.
    /// Delivery and coins stay with the inventory owner. Source-derived, not
    /// live (6.577).
    fn looting(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::looting(self.rules()))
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
        offer(shared::groups(self.rules()))
    }

    /// Zone lines and the server's moves, with `EQMac`'s zone change and the
    /// world's re-entry between zones; a dead player asks for their bind
    /// point, as TAKP waits for.
    fn transfers(&self, setup: &Setup<'_>) -> Provided {
        offer(shared::transfers(self.rules(), setup, Home::Asked))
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
        let threshold = self.rules().own_death_report.value?;
        offer(shared::bleeding_out(threshold, None))
    }

    fn targeting(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::targeting())
    }

    fn combat(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::combat(self.rules()))
    }
}

/// A stock `EQEmu` server played with the `RoF2` client: a placeholder that
/// offers no features. It shares stock `EQEmu`'s server rules through
/// [`shared`] as each feature is checked on a live server of this type.
struct EqEmuRof2;

impl ServerType for EqEmuRof2 {
    fn rules(&self) -> &'static ServerRules {
        Server::EqEmuRof2.rules()
    }

    fn wire(&self) -> &'static dyn Wire {
        &Rof2
    }

    /// Camping sends `OP_Camp`, then `OP_Logout` once the timer ends; the
    /// zone connection closes without a reply that is read (inferred from
    /// `EQEmu`'s source), so the session ends on the close or its own wait.
    fn camp(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::camp())
    }

    /// The player's own walking, running and turning go out on
    /// `OP_ClientUpdate`. Falls, jumps and swimming are left off: their
    /// `RoF2` rules are unread, and the wire refuses a jump.
    fn motion(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::motion(false, false, None))
    }

    /// The zone's spawns, kept from the `RoF2` spawn records the session reads.
    fn entities(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::entities(self.dialect()))
    }

    /// A target goes out on `OP_TargetMouse`.
    fn targeting(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::targeting())
    }

    /// Consider and auto-attack go out on `OP_Consider` and `OP_AutoAttack`.
    /// Stock `EQEmu`'s server rules stand until a `RoF2` server is read.
    fn combat(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::combat(self.rules()))
    }

    /// A door's table is read and a click goes out on `OP_ClickDoor`; the
    /// cursor item is read from the `RoF2` item packets, as on Titanium.
    fn doors(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::doors(self.dialect()))
    }

    /// `/who all` goes out on `OP_WhoAllRequest` and the world's answer is
    /// read in `RoF2`'s widened records.
    fn who(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::who())
    }

    /// A memorized gem's cast goes out on `OP_CastSpell`; the server's own
    /// answers (the begin, the interrupt, the mana and the spell bar) are read
    /// by the `RoF2` casting reader. Songs, disciplines and class abilities
    /// are not offered until their `RoF2` packets are built.
    fn casting(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::<Casting>::default())
    }

    /// Saying, telling and the channels go out on `OP_ChannelMessage`.
    fn talk(&self, setup: &Setup<'_>) -> Provided {
        offer(shared::talk(setup))
    }

    /// Sitting, standing and ducking send the posture's spawn appearance;
    /// the posture rules are the generation's own rows.
    fn posture(&self, _setup: &Setup<'_>) -> Provided {
        offer(Box::new(Stances))
    }

    /// Orders to the player's pet go out on `OP_PetCommands` with the
    /// server's own numbers, and the pet's buffs are read (inferred from
    /// `EQEmu`'s source; no order was tried on a live pet).
    fn pets(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::pets(self.rules()))
    }

    /// An invitation, joining and leaving go out on `OP_GroupInvite`,
    /// `OP_GroupFollow` and `OP_GroupDisband`, and the invitations, roster
    /// and departures are read (inferred from `EQEmu`'s source). Declining
    /// is not sent: the `RoF2` patch gives `OP_GroupCancelInvite` no number.
    fn groups(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::groups(self.rules()))
    }

    /// An invitation, joining, leaving, locking, moving, the lead, removals,
    /// the message of the day and a member's note go out on `OP_RaidInvite`,
    /// and the invitations, roster, lock, leader and notes are read from
    /// `OP_RaidUpdate` (inferred from `EQEmu`'s source). Declining an
    /// invitation, the loot rules, early looters, delegation and Find PC are
    /// not sent: the `RoF2` patch gives them no layout.
    fn raids(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::raids())
    }

    /// The guild requests `EQEmu`'s `zone/client_packet.cpp` handlers take,
    /// and the roster, notes, ranks and invitations read from the guild's own
    /// messages (inferred from `EQEmu`'s source). The server checks who may do
    /// what. War and peace are not sent: `EQEmu` only logs them, and the
    /// `RoF2` patch gives them no layout.
    fn guilds(&self, setup: &Setup<'_>) -> Provided {
        offer(Box::new(Guilds::new(setup.guild_roster.clone())))
    }

    /// The book is read from the player's profile (720 slots, inferred from
    /// `EQEmu`'s `ENCODE(OP_PlayerProfile)`), and memorizing, forgetting,
    /// scribing and moving spells send the Titanium bodies under `RoF2`'s
    /// opcodes (`MemorizeSpell_Struct` and `SwapSpell_Struct` have no `RoF2`
    /// patch; inferred). Deleting a spell stays off until the server's rule
    /// is answered.
    fn spellbook(&self, setup: &Setup<'_>) -> Provided {
        offer(shared::spellbook(self.rules(), setup))
    }

    /// Opening a corpse, taking an item from it and closing it send the
    /// `RoF2` loot requests, and its items are read from the item packets
    /// (inferred), under `EQEmu`'s looting rules.
    fn looting(&self, _setup: &Setup<'_>) -> Provided {
        offer(shared::looting(self.rules()))
    }

    /// The items the player holds are read from the `RoF2` item packets, and
    /// a move goes out on `OP_MoveItem` under `EQEmu`'s placement rules
    /// (inferred). A merchant's window, stock, purchases and sales are read
    /// and sent on `RoF2`'s own layouts, and coins move on `OP_MoveCoin`. Meals, splitting, poison and the
    /// cursor's drop are not offered until their `RoF2` packets are built.
    fn inventory(&self, setup: &Setup<'_>) -> Provided {
        shared::inventory_under(
            self.rules(),
            Quotes::of(self.dialect()),
            Allowances {
                items: true,
                poisoning: false,
                ground_drop: false,
                coins: true,
                merchants: true,
                meals: false,
                splitting: false,
                banker_change: false,
                destroying_coins: false,
            },
            setup,
        )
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
mod tests;

#[cfg(test)]
mod rule_table_tests;
