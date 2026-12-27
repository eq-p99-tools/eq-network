//! What the zone session's features share: the interface each one implements
//! and the state they all read.
//!
//! A feature owns one part of the game (doors, items on the ground, ...): it
//! records what the server says about it and takes the host's commands for
//! it. The zone loop only fans packets and commands out to the features.
//!
//! Every feature reads the shared [`World`]; each fact in it has one writer,
//! and the types say which. A fact is an [`Owned`] value keyed by its
//! owner's token: the owning module writes it with `write(&OWNER)`, what it
//! lets other features ask is an `impl Owned<..>` block beside it, and a
//! change that spans owners is one of [`World`]'s own methods here. A write
//! from anywhere else does not compile.

use super::{
    actions::Resource,
    character::PlayerRecord,
    control::OwnControl,
    entities::Spawns,
    exchange::Exchanging,
    inventory::{Carried, Ledger},
    lifecycle::ZoneLifecycle,
    motion::Body,
    objects::ZoneObjects,
    posture::OwnPosture,
    tradeskills::OpenContainer,
    ClientCommand, ClientConfig, ConnectionState, Events, ServerProtocol, ZoneExit,
};
use anyhow::{Context, Result};
use eq_network_game::GameDialect;
use eq_network_game::{
    command::EncodedCommand,
    message::Message,
    request::{Request, Sender},
    world::{PlayerState, Position},
};
use eq_network_game::{stamp::Admitted, zoning::ZoningAnswer};
use eq_network_transport::Transport;
use std::time::Instant;

pub(super) use super::refusal::{Handled, NotDone, Refused};

/// Where a feature's packets go: the zone connection, or a recording in tests.
pub(super) trait Sink {
    /// Sends a packet that must arrive.
    ///
    /// # Errors
    /// Returns an error when the connection fails.
    fn send(&mut self, packet: &EncodedCommand) -> Result<()>;

    /// Sends a packet that may be lost, such as a position the next one
    /// replaces.
    ///
    /// # Errors
    /// Returns an error when the connection fails.
    fn send_unreliable(&mut self, packet: &EncodedCommand) -> Result<()>;

    /// Seconds since the server last sent anything.
    fn last_received_seconds(&self) -> u64;

    /// When the server last sent anything, where the connection keeps that
    /// time.
    fn last_received_at(&self) -> Option<Instant> {
        None
    }

    /// Whole seconds since the oldest packet that must arrive, and that the
    /// server has not acknowledged, was first sent; 0 when it has
    /// acknowledged them all.
    fn unacknowledged_seconds(&self) -> u64 {
        0
    }

    /// A peer termination whose completed application prefix may remain.
    fn termination(&self) -> Option<eq_network_transport::modern::SessionTermination> {
        None
    }
    /// The connection's round trip times, where it measures them.
    fn ping_times(&self) -> Option<eq_network_transport::PingTimes> {
        None
    }
}

/// Any transport carries a feature's packets.
impl<T: Transport + ?Sized> Sink for T {
    fn termination(&self) -> Option<eq_network_transport::modern::SessionTermination> {
        Transport::termination(self)
    }
    fn send(&mut self, packet: &EncodedCommand) -> Result<()> {
        Transport::send(self, packet.opcode, &packet.body)
    }

    fn send_unreliable(&mut self, packet: &EncodedCommand) -> Result<()> {
        Transport::send_unreliable(self, packet.opcode, &packet.body)
    }

    fn last_received_seconds(&self) -> u64 {
        Transport::last_received_seconds(self)
    }

    fn last_received_at(&self) -> Option<Instant> {
        Transport::last_received_at(self)
    }

    fn unacknowledged_seconds(&self) -> u64 {
        Transport::unacknowledged_seconds(self)
    }

    fn ping_times(&self) -> Option<eq_network_transport::PingTimes> {
        Transport::ping_times(self)
    }
}

/// Where a feature sends packets and what it tells the host.
pub(super) struct Out<'a, 'e> {
    /// Where packets go.
    pub(super) sink: &'a mut dyn Sink,
    /// The host's events and diagnostics.
    pub(super) log: &'a mut Events<'e>,
    /// The server's client generation, which turns requests into packets.
    pub(super) wire: &'static dyn super::wire::Wire,
    /// Who the session speaks for.
    pub(super) sender: Sender<'a>,
    /// When this step began. The session's loop reads the clock once for a
    /// step and every decision in the step sees that one time, so a test can
    /// choose it; a feature does not read the clock itself.
    pub(super) now: Instant,
}

impl Out<'_, '_> {
    /// The packet for a request, in the server's client generation.
    ///
    /// # Errors
    /// Refuses a request the generation cannot carry. Nothing was sent, so
    /// this is never the end of the session.
    pub(super) fn encode(&self, request: &Request) -> Result<EncodedCommand, Refused> {
        self.wire
            .encode(request, self.sender)
            .map_err(Refused::by_rule)
    }

    /// Asks the server for something a command wants, in the server's
    /// client generation.
    ///
    /// # Errors
    /// Refuses a request the generation cannot carry; the session ends
    /// when the connection fails.
    pub(super) fn request(&mut self, request: &Request) -> Handled {
        let packet = self.encode(request)?;
        self.send(&packet)?;
        self.count(request);
        Ok(())
    }

    /// Asks the server for something a command wants and that may be lost,
    /// such as a position the next one replaces.
    ///
    /// # Errors
    /// Refuses a request the generation cannot carry; the session ends
    /// when the connection fails.
    pub(super) fn request_unreliable(&mut self, request: &Request) -> Handled {
        let packet = self.encode(request)?;
        self.send_unreliable(&packet)?;
        self.count(request);
        Ok(())
    }

    /// Asks the server for something where nothing can hear a refusal: on
    /// the session's own account (an answer to its news, something a timer
    /// came to), or in a step that commands and the session's own work
    /// share.
    ///
    /// # Errors
    /// The session ends when the generation cannot carry the request, as it
    /// does when the connection fails: asking there for what the server
    /// cannot be asked is a fault in this crate.
    pub(super) fn request_or_end(&mut self, request: &Request) -> Result<()> {
        self.request(request).map_err(NotDone::ends_session)
    }

    /// [`Self::request_or_end`] for something that may be lost.
    ///
    /// # Errors
    /// As [`Self::request_or_end`].
    pub(super) fn request_unreliable_or_end(&mut self, request: &Request) -> Result<()> {
        self.request_unreliable(request)
            .map_err(NotDone::ends_session)
    }

    /// Counts a position among the movement packets sent.
    fn count(&mut self, request: &Request) {
        if matches!(request, Request::Position(_)) {
            self.log.movement_packets_sent = self.log.movement_packets_sent.saturating_add(1);
        }
    }

    /// Sends a packet that must arrive.
    ///
    /// # Errors
    /// Returns an error when the connection fails.
    pub(super) fn send(&mut self, packet: &EncodedCommand) -> Result<()> {
        self.sink.send(packet)
    }

    /// Sends a packet that may be lost.
    ///
    /// # Errors
    /// Returns an error when the connection fails.
    pub(super) fn send_unreliable(&mut self, packet: &EncodedCommand) -> Result<()> {
        self.sink.send_unreliable(packet)
    }

    /// The packet for a host command that needs nothing from the session's
    /// state, in the server's client generation.
    ///
    /// # Errors
    /// Refuses a command the generation cannot represent.
    pub(super) fn encode_command(
        &self,
        command: &ClientCommand,
    ) -> Result<EncodedCommand, Refused> {
        self.encode(&Request::Command(command.clone()))
    }

    /// Sends a host command that needs nothing from the session's state; one
    /// the generation cannot represent is only noted. True when it went out.
    ///
    /// # Errors
    /// Returns an error when the connection or the host's event handler fails.
    pub(super) fn command(&mut self, command: &ClientCommand) -> Result<bool> {
        match self.encode_command(command) {
            Ok(packet) => {
                self.send(&packet)?;
                Ok(true)
            }
            Err(refused) => {
                self.log.diagnostic(format!(
                    "Rejected invalid outbound client command: {}",
                    refused.reason()
                ))?;
                Ok(false)
            }
        }
    }

    /// Tells the host the zone session's state.
    ///
    /// # Errors
    /// Returns an error when the host's event handler fails.
    pub(super) fn status(&mut self, state: ConnectionState, world: &World) -> Result<()> {
        self.log.status(
            state,
            *world.packets,
            Some(self.sink.last_received_seconds()),
            self.sink.ping_times(),
        )
    }
}

/// A shared fact that one feature writes and every feature reads.
///
/// Reading goes through `Deref`, so a reader names the field as before.
/// Writing takes the owner's token, which only the owning feature's module
/// can make, so a second writer does not compile. A change that spans
/// owners is one of [`World`]'s own named methods, written in this file.
pub(in crate::client) struct Owned<T, K> {
    value: T,
    owner: std::marker::PhantomData<fn(&K)>,
}

impl<T, K> Owned<T, K> {
    /// A fact at its starting value; only this module starts one, so no
    /// feature can replace another's fact whole.
    const fn new(value: T) -> Self {
        Self {
            value,
            owner: std::marker::PhantomData,
        }
    }

    /// The fact, for its owner to change.
    pub(in crate::client) fn write(&mut self, _owner: &K) -> &mut T {
        &mut self.value
    }

    /// The fact, for one of [`World`]'s named changes that span owners.
    fn spanning(&mut self) -> &mut T {
        &mut self.value
    }
}

impl<T, K> std::ops::Deref for Owned<T, K> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.value
    }
}

/// Tests arrange any fact directly; the library proper has no such door.
#[cfg(test)]
impl<T, K> std::ops::DerefMut for Owned<T, K> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.value
    }
}

/// An owned fact prints as the fact itself.
impl<T: std::fmt::Debug, K> std::fmt::Debug for Owned<T, K> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.value.fmt(formatter)
    }
}

/// An owned fact compares as the fact itself.
impl<T: PartialEq, K> PartialEq<T> for Owned<T, K> {
    fn eq(&self, other: &T) -> bool {
        self.value == *other
    }
}

/// What the zone's features share. Each field names its one writer in its
/// type; see [`Owned`].
#[allow(
    clippy::struct_excessive_bools,
    reason = "Independent facts about one admission, each its own owner's"
)]
pub(in crate::client) struct World {
    /// This admission's session, which host commands must name.
    session_id: u64,
    /// Whether this admission is on a network-constrained local `EQEmu` connection.
    local_eqemu: bool,
    /// Installed geometry corroboration for same-zone zone lines, on the
    /// Titanium servers.
    pad_boundaries: Option<std::sync::Arc<dyn crate::client::InstalledZoneBoundaries>>,
    /// The `EQMac` program's language minimum levels, as the host read them
    /// from the installed program; None, and on other generations, keeps
    /// `EQMac` language training shut (6.597).
    language_levels: Option<eq_network_game::training::LanguageLevels>,
    /// The zone short name received on this admission.
    pub(super) zone_name: Owned<String, super::zone::Owner>,
    /// The admitted player, once the zone is ready; see [`PlayerRecord`] for
    /// who writes it.
    pub(super) player: Owned<PlayerRecord, super::character::Owner>,
    /// How the player's position reaches the server.
    pub(super) body: Owned<Body, super::motion::Owner>,
    /// This admission's own-player stun owner; independent of lifecycle,
    /// speed prerequisites and unresolved charm/fear ownership.
    pub(super) control: Owned<OwnControl, super::control::Owner>,
    /// The player's inventory, which only the inventory feature changes.
    pub(super) inventory: Owned<Carried, super::inventory::Owner>,
    /// The player's coins, which only the inventory feature changes.
    pub(super) coins: Owned<Ledger, super::inventory::Owner>,
    /// The inventory's revision when the player asked for the looted item
    /// that an `EQMac` server answered last. It takes requests in order, so at
    /// that revision it has had every move.
    pub(super) loot_answered: Owned<Option<u64>, super::looting::Owner>,
    /// The player's spawn ID, from the zone's first spawn record for them.
    pub(super) own_spawn: Owned<Option<u16>, super::admission::Owner>,
    /// Whether this zone admission made the server's validation exchange
    /// (0x1251). Where it did, the movement history is never reported
    /// (6.369); set once, and never undone within the admission.
    pub(super) validated: Owned<bool, super::admission::Owner>,
    /// Whether the player is in a group, as the group feature follows it;
    /// only that feature changes it.
    pub(super) grouped: Owned<bool, super::groups::Owner>,
    /// Names in the received group roster, maintained by Groups.
    pub(super) trade_group: Owned<Vec<String>, super::groups::Owner>,
    /// The selected character's local incoming trade policy.
    pub(super) player_trade: Owned<
        std::rc::Rc<std::cell::Cell<eq_network_game::exchange::PlayerTrade>>,
        super::zone::Owner,
    >,
    /// The player's posture as last sent or reported.
    pub(super) posture: Owned<OwnPosture, super::posture::Owner>,
    /// Applied book preparation policy, changed only by the spellbook feature.
    pub(super) book_options:
        Owned<eq_network_game::spells::SpellbookOptions, super::spellbook::Owner>,
    /// How the active ordinary camp handles a damage-induced stand.
    pub(super) camp_seat: Owned<super::camp::Seat, super::camp::Owner>,
    /// Whether the player's melee auto attack is on, as last sent; only the
    /// combat feature changes it, and the player's death turns it off.
    pub(super) attacking: Owned<bool, super::combat::Owner>,
    /// The world's player-versus-player ruleset, where the world sent one
    /// (`CharacterSession::world_ruleset`): Pick Pockets on a player tests
    /// it for 4 (read R49-31 d, e).
    pub(super) ruleset: Owned<Option<u32>, super::zone::Owner>,
    /// Received Titanium world gate, retained independently of `PvP`.
    pub(super) spell_scribe_selector:
        Owned<Option<eq_network_game::rules::SpellScribeSelector>, super::zone::Owner>,
    /// How the zone session ends, once a feature has decided; see [`World::end`].
    exit: Option<ZoneExit>,
    /// Death and zone transfers, which hold the player's actions.
    pub(super) lifecycle: Owned<ZoneLifecycle, super::transfers::Owner>,
    /// The zone's ID and instance, from the player's profile.
    pub(super) zone: Owned<(u16, u16), super::admission::Owner>,
    /// When the completed handshake yielded a usable player snapshot.
    pub(super) admitted: Owned<Option<Instant>, super::zone::Owner>,
    /// The zone's gravity from its header (`OP_NewZone` +420), once it came.
    pub(super) gravity: Owned<Option<f32>, super::zone::Owner>,
    /// The zone's time type from its header (`OP_NewZone` +424), which the
    /// Titanium program keeps at [0x923b88] as its zone type; 1, the
    /// program's own default (0x443764, 0x4a51ee), until a header comes.
    pub(super) time_type: Owned<u8, super::zone::Owner>,
    /// Application packets received in this zone session.
    pub(in crate::client) packets: Owned<u64, super::zone::Owner>,
    /// The zone's spawns, which only the entities feature changes.
    pub(super) spawns: Owned<Spawns, super::entities::Owner>,
    /// Own Titanium buff observations used to evaluate observer visibility.
    pub(super) sight: Owned<super::sight::Sight, super::entities::Owner>,
    /// The give or trade window asked for or open, which only the exchange
    /// feature changes.
    pub(super) exchange: Owned<Exchanging, super::exchange::Owner>,
    /// The server's idea of the player's target, which only the targeting
    /// feature changes.
    pub(super) target: Owned<super::targeting::Target, super::targeting::Owner>,
    /// Current own-pet identity, derived from the spawn table by Pets.
    pub(super) own_pet: Owned<Option<eq_network_game::pets::PetIdentity>, super::pets::Owner>,
    /// The zone's objects, which only the ground objects feature changes.
    pub(super) objects: Owned<ZoneObjects, super::objects::Owner>,
    /// The zone's vertical doors as Titanium steps them, which only the doors
    /// feature changes.
    pub(super) lifts: Owned<eq_network_game::doors::titanium::Lifts, super::doors::Owner>,
    /// Canonical received carrier reports, owned by entities.
    pub(super) carriers: Owned<eq_network_game::movement::Carriers, super::entities::Owner>,
    /// The world container asked for or open, which only the tradeskills
    /// feature changes.
    pub(super) container: Owned<OpenContainer, super::tradeskills::Owner>,
    /// The raw name of the boat the player rides, as Titanium keeps it:
    /// the profile's at admission, then the boat underfoot each second
    /// (read R36). The riders and transfers features change it.
    pub(super) vehicle: Owned<Option<String>, super::riders::Owner>,
    /// An arrival aboard that holds the player's movement until the riders
    /// feature settles it.
    pub(super) arrival: Owned<Option<super::riders::Pending>, super::riders::Owner>,
    /// Geometry facts used when the admitted player falls under the zone.
    pub(super) underworld: Owned<Option<super::transfers::underworld::Header>, super::zone::Owner>,
    /// The zone's safe point from its header, as a position.
    pub(super) safe_point: Owned<Option<Position>, super::zone::Owner>,
    /// What the riding wire keeps across the character's zones.
    pub(super) riding: Owned<std::sync::Arc<super::riders::Riding>, super::zone::Owner>,
    /// Where the transfer under way began, for the save before leaving.
    pub(super) carried_from: Owned<super::riders::CarriedFrom, super::riders::Owner>,
    /// The potion belt as the session knows it, for the casting feature to
    /// use (6.568 B1). Only the bandolier feature writes it; it is `None`
    /// until the profile is read at this admission, or when it could not be.
    pub(super) belt: Owned<
        Option<
            Box<
                [Option<eq_network_game::bandolier::BeltItem>;
                    eq_network_game::bandolier::BELT_SLOTS],
            >,
        >,
        super::bandolier::Owner,
    >,
    /// What the Titanium program's event saves read (`OP_Save`; read
    /// R49-22g, checklist 6.615); see [`super::saves`].
    pub(super) saves: Owned<super::saves::Gates, super::inventory::Owner>,
    /// What the session itself made happen, for every feature and the host
    /// to hear next; see [`World::happened`].
    news: Vec<Message>,
}

impl World {
    /// The shared state of a new admission.
    pub(in crate::client) fn new(session_id: u64) -> Self {
        Self {
            session_id,
            local_eqemu: false,
            pad_boundaries: None,
            language_levels: None,
            zone_name: Owned::new(String::new()),
            player: Owned::new(PlayerRecord::default()),
            body: Owned::new(Body::default()),
            control: Owned::new(OwnControl::default()),
            inventory: Owned::new(Carried::default()),
            coins: Owned::new(Ledger::default()),
            loot_answered: Owned::new(None),
            own_spawn: Owned::new(None),
            validated: Owned::new(false),
            grouped: Owned::new(false),
            trade_group: Owned::new(Vec::new()),
            player_trade: Owned::new(std::rc::Rc::default()),
            posture: Owned::new(OwnPosture::default()),
            book_options: Owned::new(eq_network_game::spells::SpellbookOptions::default()),
            camp_seat: Owned::new(super::camp::Seat::Inactive),
            attacking: Owned::new(false),
            ruleset: Owned::new(None),
            spell_scribe_selector: Owned::new(None),
            exit: None,
            lifecycle: Owned::new(ZoneLifecycle::default()),
            zone: Owned::new((0, 0)),
            admitted: Owned::new(None),
            gravity: Owned::new(None),
            time_type: Owned::new(1),
            packets: Owned::new(0),
            spawns: Owned::new(Spawns::default()),
            lifts: Owned::new(eq_network_game::doors::titanium::Lifts::default()),
            carriers: Owned::new(eq_network_game::movement::Carriers::default()),
            sight: Owned::new(super::sight::Sight::default()),
            exchange: Owned::new(Exchanging::default()),
            target: Owned::new(super::targeting::Target::default()),
            own_pet: Owned::new(None),
            objects: Owned::new(ZoneObjects::default()),
            container: Owned::new(OpenContainer::default()),
            vehicle: Owned::new(None),
            arrival: Owned::new(None),
            underworld: Owned::new(None),
            safe_point: Owned::new(None),
            riding: Owned::new(std::sync::Arc::default()),
            carried_from: Owned::new(super::riders::CarriedFrom::Elsewhere),
            belt: Owned::new(None),
            saves: Owned::new(super::saves::Gates::default()),
            news: Vec::new(),
        }
    }

    /// The shared state of a production zone and its connection policy.
    pub(super) fn for_zone(session_id: u64, config: &ClientConfig) -> Self {
        let rules = config.protocol.rules();
        Self {
            local_eqemu: config.local_only
                && match config.protocol {
                    ServerProtocol::EqEmu => true,
                    // RoF2's server type offers no local fixtures yet.
                    ServerProtocol::Project1999
                    | ServerProtocol::Quarm
                    | ServerProtocol::Takp
                    | ServerProtocol::EqEmuRof2 => false,
                },
            sight: Owned::new(super::sight::Sight::new(
                config.sight_catalog.clone().filter(|_| {
                    match GameDialect::from(config.protocol) {
                        GameDialect::Titanium => true,
                        // RoF2's vision spells are not read yet.
                        GameDialect::EqMac | GameDialect::Rof2 => false,
                    }
                }),
            )),
            language_levels: config.installed_language_levels.clone().filter(|_| {
                match GameDialect::from(config.protocol) {
                    GameDialect::EqMac => true,
                    // Only the `EQMac` program's table is read (6.597).
                    GameDialect::Titanium | GameDialect::Rof2 => false,
                }
            }),
            pad_boundaries: config
                .installed_zone_boundaries
                .clone()
                .filter(|_| rules.same_zone_line.value),
            saves: Owned::new(super::saves::Gates {
                // The single server-policy owner selects the existing event
                // paths; save prerequisites and received outcomes are separate.
                taken: rules.event_saves.value,
                merchant_open: false,
            }),
            ..Self::new(session_id)
        }
    }

    /// Whether the player may not move now: a death or transfer, or an
    /// arrival aboard not yet settled.
    pub(super) fn motion_held(&self) -> bool {
        self.lifecycle.blocks_motion() || self.arrival.is_some() || self.posture.unconscious()
    }

    /// This admission's session, which host commands must name. It is set
    /// when the admission begins and nothing changes it.
    pub(super) const fn session_id(&self) -> u64 {
        self.session_id
    }

    /// Installed geometry corroboration for same-zone zone lines, where the
    /// server type takes it; set when the admission begins.
    pub(super) fn pad_boundaries(
        &self,
    ) -> Option<&std::sync::Arc<dyn crate::client::InstalledZoneBoundaries>> {
        self.pad_boundaries.as_ref()
    }

    /// The `EQMac` program's language minimum levels, where the host read
    /// them; set when the admission begins.
    pub(super) const fn language_levels(
        &self,
    ) -> Option<&eq_network_game::training::LanguageLevels> {
        self.language_levels.as_ref()
    }

    /// Starts a test at another session.
    #[cfg(test)]
    pub(super) const fn set_session_id(&mut self, session_id: u64) {
        self.session_id = session_id;
    }

    /// Starts a test with the installed program's language table.
    #[cfg(test)]
    pub(super) fn set_language_levels(
        &mut self,
        levels: Option<eq_network_game::training::LanguageLevels>,
    ) {
        self.language_levels = levels;
    }

    /// Whether the zone connection permits scoped local `EQEmu` fixture commands.
    pub(super) const fn local_eqemu(&self) -> bool {
        self.local_eqemu
    }

    /// Whether the zone yielded an admitted player.
    pub(super) const fn ready(&self) -> bool {
        self.admitted.value.is_some()
    }

    /// Whether a spawn is the player.
    pub(super) fn is_player(&self, spawn_id: impl Into<u32>) -> bool {
        let spawn_id = spawn_id.into();
        self.own_spawn.is_some_and(|own| u32::from(own) == spawn_id)
    }

    /// Whether a spawn is the player or one the player can see: what a
    /// target, a spell or an item's effect may be aimed at.
    pub(super) fn visible(&self, spawn_id: u16) -> bool {
        self.is_player(spawn_id) || self.visible_spawn(spawn_id).is_some()
    }

    /// The spawn record for an actor the current observer can see.
    pub(super) fn visible_spawn(&self, spawn_id: u16) -> Option<&crate::world::SpawnState> {
        self.spawns.get(spawn_id).filter(|spawn| {
            !spawn.invisible || eq_network_game::vision::can_see(spawn, self.sight.sees_invisible())
        })
    }

    /// Ends the zone session the way a feature decided: the one place the
    /// session's end is written. The first decision stands.
    pub(super) fn end(&mut self, exit: ZoneExit) {
        if self.exit.is_none() {
            self.exit = Some(exit);
        }
    }

    /// Whether a feature has ended the zone session.
    pub(super) const fn ending(&self) -> bool {
        self.exit.is_some()
    }

    /// How the zone session ends, for the loop to carry out once.
    pub(super) fn take_exit(&mut self) -> Option<ZoneExit> {
        self.exit.take()
    }

    /// Something the session itself made happen, which every feature and the
    /// host then hear as they hear the zone's messages: a death the client
    /// reports for the player is their death all the same.
    pub(super) fn happened(&mut self, message: Message) {
        self.news.push(message);
    }

    /// Retire a provisional object click after the station owner reads its answer.
    pub(super) fn retire_object_click(&mut self, id: u32) {
        self.objects.value.retire_click(id);
    }

    /// Explicit station transitions retire provisional clicks without reserving them.
    pub(super) fn retire_object_clicks(&mut self) {
        self.objects.value.retire_clicks();
    }

    pub(super) fn settle_object_click(&mut self, id: u32, solicited: bool) {
        if solicited {
            self.objects.value.consume_click(id);
        } else {
            self.objects.value.retire_click(id);
        }
    }

    pub(super) fn retire_other_object_clicks(&mut self, id: u32) {
        self.objects.value.retire_other_clicks(id);
    }

    /// A uniquely opened station's settled close retires its old click generation.
    pub(super) fn release_object_click(
        &mut self,
        id: u32,
        actor: u32,
        placement: Instant,
        revision: u64,
    ) {
        if self.is_player(actor) && self.objects.placement(id) == Some(placement) {
            self.objects.value.rearm_click(id, revision);
        }
    }

    /// Own death knowledge, separate from packet details used by corpse owners.
    pub(super) fn owns_death(&self, event: &eq_network_game::world::WorldEvent) -> bool {
        use eq_network_game::world::WorldEvent;
        match event {
            WorldEvent::Death(death) => self.is_player(death.spawn_id),
            WorldEvent::ZoningAnswer(Admitted {
                session_id,
                event: ZoningAnswer::DeathBind,
            }) => *session_id == self.session_id,
            _ => false,
        }
    }

    /// What the session made happen since the loop last asked, in order.
    pub(super) fn take_news(&mut self) -> Vec<Message> {
        std::mem::take(&mut self.news)
    }

    /// How the zone session ends, as decided so far.
    #[cfg(test)]
    pub(super) const fn exit(&self) -> Option<&ZoneExit> {
        self.exit.as_ref()
    }

    /// The admitted player's spawn ID and where they are now.
    pub(super) fn player_at(&self) -> Option<(u16, Position)> {
        let player = self.player.as_ref()?;
        let position = self.body.position().unwrap_or(player.position);
        Some((player.spawn_id, position))
    }

    /// The admitted player's size as the program counts it for reach (spawn
    /// +0x23c, read R16e b): their own spawn's size where above 0, which
    /// spawn and appearance updates keep; where that is 0 or not yet heard,
    /// the size `EQEmu` gives their race on entry, inferred for the program's
    /// model default (+0x54); 0 for a race it does not list, so no reach
    /// built on it ever grows past what the server told.
    pub(super) fn player_size(&self) -> Option<f32> {
        let player = self.player.as_ref()?;
        Some(
            self.spawns
                .all()
                .find(|spawn| spawn.spawn_id == player.spawn_id)
                .map(|spawn| spawn.size)
                .filter(|size| *size > 0.0)
                .unwrap_or_else(|| eq_network_game::abilities::player_size(player.race)),
        )
    }

    /// The server offered a transfer: every command waits for its answer, and
    /// the player stops where they are. Death and transfers stop and restart
    /// the player's movement here and nowhere else, so the two stay in step.
    ///
    /// # Errors
    /// Rejects an offer the lifecycle cannot take.
    pub(super) fn transfer_offered(
        &mut self,
        offer: eq_network_game::zoning::ZoneOffer,
        now: Instant,
    ) -> Result<()> {
        self.lifecycle.spanning().offer(offer, now)?;
        self.body.spanning().suspend();
        Ok(())
    }

    /// The server refused the transfer: the player stays, and moves again
    /// unless they are dead.
    ///
    /// # Errors
    /// Rejects a refusal without a transfer under way.
    pub(super) fn transfer_refused(&mut self, now: Instant) -> Result<()> {
        self.lifecycle.spanning().finish(None, now)?;
        *self.carried_from.spanning() = super::riders::CarriedFrom::Elsewhere;
        if !self.lifecycle.is_dead() {
            self.body.spanning().resume(now);
        }
        Ok(())
    }

    /// The player died: commands wait for the offer home, and the player
    /// stops.
    pub(super) fn died(&mut self) {
        self.lifecycle.spanning().mark_dead();
        self.body.spanning().suspend();
    }

    /// Finishes the movement owner's current pad and mirrors its origin in
    /// the player's record; see [`Body::finish_pad`].
    ///
    /// # Errors
    /// Rejects a completion before admission, or one the movement owner
    /// does not hold.
    pub(super) fn finish_pad(
        &mut self,
        session_id: u64,
        revision: u64,
        step: eq_network_game::zoning::PadArrivalStep,
        created: Instant,
        now: Instant,
    ) -> Result<eq_network_game::zoning::LocalPadCompletion> {
        let player = self
            .player
            .spanning()
            .corrected()
            .context("pad completion before admission")?;
        self.body
            .spanning()
            .finish_pad(player, session_id, revision, step, created, now)
    }

    /// Submits a verified pad entry and keeps the player's record and the
    /// movement owner in step; see [`Body::cross_pad`]. Yields the movement
    /// revision and the player's spawn ID.
    ///
    /// # Errors
    /// Rejects an entry before admission, or one the movement owner or the
    /// connection refuses.
    pub(super) fn cross_pad(
        &mut self,
        pad: eq_network_game::zoning::LocalPad,
        created: Instant,
        out: &mut Out<'_, '_>,
    ) -> Result<(u64, u16)> {
        let player = self
            .player
            .spanning()
            .corrected()
            .context("pad entry before admission")?;
        let revision = self.body.spanning().cross_pad(player, pad, created, out)?;
        Ok((revision, player.spawn_id))
    }

    /// Puts the admitted player where the server says they are.
    ///
    /// # Errors
    /// Rejects an invalid position, or a correction before admission.
    pub(super) fn correct_own(&mut self, position: Position, now: Instant) -> Result<()> {
        let player = self
            .player
            .spanning()
            .corrected()
            .context("correction without admitted player")?;
        self.body.spanning().correct(player, position, now)
    }
}

/// One part of the game in the zone session. Each step defaults to doing
/// nothing, so a feature implements only the steps it takes part in.
pub(super) trait Feature {
    /// Receive provenance for this exact root message; local news passes none.
    fn admit_received(
        &mut self,
        message: &Message,
        _tails: Option<&[[u8; 12]]>,
        world: &mut World,
        now: Instant,
    ) -> Result<()> {
        self.admit(message, world, now)
    }

    /// As `admit_received`, after admission; ordinary feature ordering is unchanged.
    fn observe_received(
        &mut self,
        message: &Message,
        _tails: Option<&[[u8; 12]]>,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        self.observe(message, world, out)
    }

    /// The server's rules this feature was built with, by name, for the test
    /// that holds them to its server's own (`servers/rule_table_tests.rs`).
    #[cfg(test)]
    fn kept_rules(&self) -> Vec<(&'static str, String)> {
        Vec::new()
    }

    /// What this feature lets the player do, for the session's report.
    fn capabilities(&self) -> Vec<crate::world::Capability> {
        Vec::new()
    }

    /// Explains a message that the feature's own action caused, before any
    /// feature hears it: the cursor scroll a scribe used up arrives as an
    /// item removed.
    fn explain(&mut self, _message: &mut Message, _world: &World, _now: Instant) {}

    /// Records a message that arrives before the zone admits the player; the
    /// host hears nothing until the admission.
    ///
    /// # Errors
    /// Returns an error when the message breaks the feature's rules.
    fn admit(&mut self, _message: &Message, _world: &mut World, _now: Instant) -> Result<()> {
        Ok(())
    }

    /// Whether this feature takes such a message for itself: asked where the
    /// host does not hear it, before admission ([`Self::admit`]) and of what
    /// is no event ([`Self::observe`]). A message no feature takes is
    /// counted as dropped, so a feature that forgets to say leaves a record
    /// too many, never one too few. A feature that says it takes a message
    /// and then turns one away tells why ([`Events::dropped`]). The zone's
    /// `hears_tests` hold these to what the features read.
    fn hears(&self, _message: &Message, _world: &World) -> bool {
        false
    }

    /// Shapes the player the admission reports with what the feature staged
    /// before it.
    fn shape(&mut self, _player: &mut PlayerState) {}

    /// Tells the host what the feature staged, once the zone has admitted the
    /// player.
    ///
    /// # Errors
    /// Returns an error when the host's event handler fails.
    fn admitted(&mut self, _world: &mut World, _out: &mut Out<'_, '_>) -> Result<()> {
        Ok(())
    }

    /// What the feature's actions in flight hold, each with the reason a
    /// command that needs it must wait.
    fn holds(&self, _world: &World, _now: Instant) -> Vec<(Resource, &'static str)> {
        Vec::new()
    }

    /// Hears every host command before its owner carries it out, so that a
    /// feature can react to what the player does: moving abandons a camp.
    ///
    /// # Errors
    /// Returns an error when the connection fails.
    fn notice(
        &mut self,
        _command: &ClientCommand,
        _world: &mut World,
        _out: &mut Out<'_, '_>,
    ) -> Result<()> {
        Ok(())
    }

    /// Records state changed by the command's owner before the next receive.
    /// Unlike a timer, this neither sends nor changes the shared world.
    fn after_command(&mut self, _world: &World) {}

    /// Whether this feature carries out a command. One feature owns each kind
    /// of command.
    fn owns(&self, _command: &ClientCommand) -> bool {
        false
    }

    /// Carries out a command this feature owns.
    ///
    /// # Errors
    /// [`NotDone::Refused`] when the command may not be carried out, which
    /// its caller hears through [`Self::handle`], and [`NotDone::Fatal`]
    /// when the connection fails.
    fn carry_out(
        &mut self,
        _command: &ClientCommand,
        _world: &mut World,
        _out: &mut Out<'_, '_>,
    ) -> Handled {
        Ok(())
    }

    /// Has the feature carry out a command it owns, and tells the command's
    /// caller when it was refused. The zone session calls this; a feature
    /// implements [`Self::carry_out`] and leaves this as it is, so that
    /// every refusal is answered in one place.
    ///
    /// # Errors
    /// Returns an error when the session cannot go on.
    fn handle(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        match self.carry_out(command, world, out) {
            Ok(()) => Ok(()),
            Err(NotDone::Refused(refused)) => super::actions::refuse_naming(
                command,
                (refused.reason(), refused.official()),
                refused.names(),
                out.log,
            ),
            Err(NotDone::Fatal(error)) => Err(error),
        }
    }

    /// Runs the feature's timers.
    ///
    /// # Errors
    /// Returns an error when the connection fails.
    fn tick(&mut self, _now: Instant, _world: &mut World, _out: &mut Out<'_, '_>) -> Result<()> {
        Ok(())
    }

    /// Hears that the zone's connection ended, which a feature may take as
    /// the session's end, as a zone closing on a player who departs.
    fn connection_ended(&mut self, _world: &mut World) {}

    /// The P99 peer closed normally; this is transport evidence only.
    fn peer_closed(&mut self, _world: &mut World, _out: &mut Out<'_, '_>) -> Result<()> {
        Ok(())
    }

    /// Hears a message once the zone has admitted the player.
    ///
    /// # Errors
    /// Returns an error when the connection fails or the message breaks the
    /// feature's rules.
    fn observe(
        &mut self,
        _message: &Message,
        _world: &mut World,
        _out: &mut Out<'_, '_>,
    ) -> Result<()> {
        Ok(())
    }
}

/// Runs features in tests against a recording instead of a connection.
#[cfg(test)]
pub(super) mod testing {
    use super::{EncodedCommand, Events, Out, Result, Sink};
    use crate::client::{ClientConfig, ClientEvent};
    use std::time::Instant;

    /// The local actor's kneel, independent of the recipient of the bandage.
    pub(in crate::client::session) fn bandage_kneel() -> EncodedCommand {
        eq_network_game::request::titanium(
            &eq_network_game::request::Request::BandagePosture,
            eq_network_game::request::Sender {
                name: "Tester",
                spawn_id: Some(7),
            },
        )
        .unwrap()
    }

    /// Records each transport send in order and receives no packets.
    #[derive(Default)]
    pub(in crate::client::session) struct RecordingTransport {
        pub(in crate::client::session) packets: Vec<(u16, Vec<u8>)>,
    }

    impl eq_network_transport::Transport for RecordingTransport {
        fn send(&mut self, opcode: u16, body: &[u8]) -> Result<()> {
            self.packets.push((opcode, body.to_vec()));
            Ok(())
        }

        fn receive(&mut self) -> Result<Option<eq_network_transport::Application>> {
            Ok(None)
        }

        fn close(&mut self) -> Result<()> {
            Ok(())
        }

        fn last_received_seconds(&self) -> u64 {
            0
        }
    }

    /// A sink that keeps what features send, reliably or not.
    #[derive(Default)]
    struct Recorder {
        sent: Vec<EncodedCommand>,
        unreliable: Vec<EncodedCommand>,
    }

    impl Sink for Recorder {
        fn send(&mut self, packet: &EncodedCommand) -> Result<()> {
            self.sent.push(packet.clone());
            Ok(())
        }

        fn send_unreliable(&mut self, packet: &EncodedCommand) -> Result<()> {
            self.unreliable.push(packet.clone());
            Ok(())
        }

        fn last_received_seconds(&self) -> u64 {
            0
        }
    }

    /// A visible spawn of this kind, standing at the origin.
    pub(in crate::client::session) fn spawn(
        spawn_id: u16,
        kind: eq_network_game::world::SpawnKind,
    ) -> eq_network_game::world::SpawnState {
        eq_network_game::world::SpawnState {
            class: None,
            spawn_id,
            name: format!("Spawn {spawn_id}"),
            kind,
            race: 1,
            gender: 0,
            position: eq_network_game::world::Position::default(),
            velocity: [0.0; 3],
            forward: 0.0,
            walk_speed: 0.0,
            run_speed: 0.0,
            size: 6.0,
            invisible: false,
            appearance: eq_network_game::appearance::Appearance::default(),
            level: 0,
            listing: eq_network_game::listing::Listing::default(),
            name_parts: eq_network_game::names::NameParts::default(),
            body_type: None,
            pet_owner: None,
            hp_percent: None,
            posture: None,
        }
    }

    /// A plain item in this inventory slot.
    pub(in crate::client::session) fn item(slot: i32) -> eq_network_game::inventory::InventoryItem {
        eq_network_game::inventory::InventoryItem {
            activation: eq_network_game::inventory::ItemActivation::default(),
            scroll_spell: None,
            book: None,
            rules: eq_network_game::inventory::ItemPlacement::default(),
            slot: eq_network_game::inventory::InventorySlot(slot),
            stack_count: None,
            charges: 0,
            bag_slots: 0,
            augments: Default::default(),
            details: eq_network_game::items::ItemDetails {
                base_held_model: None,
                equipment: None,
                bonuses: None,
                id: 42,
                name: "Synthetic item".into(),
                lore: String::new(),
                weight_tenths: 0,
                slots: 0,
                classes: 0,
                races: 0,
                flags: vec![],
                stats: vec![],
                price: None,
                icon: None,
            },
        }
    }

    /// An admitted player with this spawn ID, standing at the origin.
    pub(in crate::client::session) fn player(spawn_id: u16) -> eq_network_game::world::PlayerState {
        let mut spawn = vec![0; 385];
        spawn[340..344].copy_from_slice(&u32::from(spawn_id).to_le_bytes());
        // Standing in the record's posture byte, as a server sends it.
        spawn[0x57] = 100;
        eq_network_game::world::titanium_player(&vec![0; 19592], &spawn, 256.0)
            .expect("a zeroed profile admits a player")
    }

    /// What a step sent and told the host, and when the host heard each event.
    pub(in crate::client::session) struct Outcome<R> {
        pub(in crate::client::session) result: R,
        pub(in crate::client::session) sent: Vec<EncodedCommand>,
        pub(in crate::client::session) unreliable: Vec<EncodedCommand>,
        pub(in crate::client::session) events: Vec<ClientEvent>,
        pub(in crate::client::session) heard: Vec<std::time::Instant>,
    }

    /// Begins a new step at the clock's time. A test that serves several
    /// steps through one `Out` calls this before a step whose command or
    /// report it stamped after the last one began; the session's loop builds
    /// a new `Out` for each step instead, so what it serves is never newer
    /// than the step.
    pub(in crate::client::session) fn step(out: &mut Out<'_, '_>) {
        out.now = std::time::Instant::now();
    }

    /// Runs one step of a feature with an `Out` that records, on the
    /// Titanium wire. The step's time is the clock's as the run starts;
    /// `out.now` is the test's to set.
    pub(in crate::client::session) fn run<R>(
        step: impl FnOnce(&mut Out<'_, '_>) -> R,
    ) -> Outcome<R> {
        run_on(&super::super::wire::Titanium, step)
    }

    /// Runs one step of a feature as for a packet that is being read, so that
    /// what the step turns away is recorded ([`gaps`]).
    pub(in crate::client::session) fn run_reading<R>(
        step: impl FnOnce(&mut Out<'_, '_>) -> R,
    ) -> Outcome<R> {
        run(|out| {
            out.log.open_packet(0x0001, None, 0);
            step(out)
        })
    }

    /// The gap records among `events`, each its kind's key.
    pub(in crate::client::session) fn gaps(events: &[super::super::ClientEvent]) -> Vec<String> {
        events
            .iter()
            .filter_map(|event| match event {
                super::super::ClientEvent::Gap(gap) => Some(gap.kind.key()),
                _ => None,
            })
            .collect()
    }

    /// Runs one step of a feature with an `Out` that records, on `wire`.
    pub(in crate::client::session) fn run_on<R>(
        wire: &'static dyn super::super::wire::Wire,
        step: impl FnOnce(&mut Out<'_, '_>) -> R,
    ) -> Outcome<R> {
        let config = ClientConfig::new(
            "EXAMPLE_ACCOUNT",
            "EXAMPLE_PASSWORD",
            "Test Server",
            "ExampleCharacter",
        );
        let (mut events, mut heard) = (Vec::new(), Vec::new());
        let mut handler = |event| {
            events.push(event);
            heard.push(std::time::Instant::now());
            Ok(())
        };
        let mut log = Events::new(&config, &mut handler);
        let mut sink = Recorder::default();
        let result = step(&mut Out {
            now: Instant::now(),
            sink: &mut sink,
            log: &mut log,
            wire,
            // Every test admits the player as spawn 7 named Tester.
            sender: eq_network_game::request::Sender {
                name: "Tester",
                spawn_id: Some(7),
            },
        });
        drop(log);
        Outcome {
            result,
            sent: sink.sent,
            unreliable: sink.unreliable,
            events,
            heard,
        }
    }
}
#[cfg(test)]
mod movement_packet_count_tests {
    use super::*;
    use crate::client::ConnectionState;
    use eq_network_game::movement::PositionPacket;

    #[test]
    fn only_successful_position_submissions_increment_the_status_counter() {
        let output = testing::run(|out| {
            let position = Request::Position(PositionPacket {
                spawn_id: 7,
                sequence: 0,
                position: eq_network_game::world::Position::default(),
                delta: [0.; 3],
                animation: 0,
                delta_heading: 0,
            });
            out.encode(&position).unwrap();
            assert_eq!(out.log.movement_packets_sent, 0);
            out.request_unreliable(&position).unwrap();
            out.request(&position).unwrap();
            out.request(&Request::Logout).unwrap();
            assert_eq!(out.log.movement_packets_sent, 2);
            out.log
                .status(ConnectionState::Connected, 0, None, None)
                .unwrap();
            out.log.reset();
            assert_eq!(out.log.movement_packets_sent, 0);
        });
        assert_eq!(output.sent.len(), 2);
        assert_eq!(output.unreliable.len(), 1);
        assert!(output.events.iter().any(|event| matches!(event,
            crate::client::ClientEvent::Status(status) if status.movement_packets_sent == Some(2)
        )));
        assert_eq!(
            crate::client::SessionStatus::new(ConnectionState::Connected, "display")
                .movement_packets_sent,
            None
        );
    }

    struct Broken;
    impl Sink for Broken {
        fn send(&mut self, _: &EncodedCommand) -> Result<()> {
            anyhow::bail!("synthetic send failure")
        }
        fn send_unreliable(&mut self, _: &EncodedCommand) -> Result<()> {
            anyhow::bail!("synthetic send failure")
        }
        fn last_received_seconds(&self) -> u64 {
            0
        }
    }

    #[test]
    fn failed_position_submissions_are_not_counted() {
        testing::run(|out| {
            let mut broken = Broken;
            let mut failing = Out {
                now: out.now,
                sink: &mut broken,
                log: &mut *out.log,
                wire: out.wire,
                sender: out.sender,
            };
            let position = Request::Position(PositionPacket {
                spawn_id: 7,
                sequence: 0,
                position: eq_network_game::world::Position::default(),
                delta: [0.; 3],
                animation: 0,
                delta_heading: 0,
            });
            assert!(failing.request(&position).is_err());
            assert!(failing.request_unreliable(&position).is_err());
            assert_eq!(failing.log.movement_packets_sent, 0);
        });
    }
}

#[cfg(test)]
mod ping_status_tests {
    use super::*;
    use crate::client::{ClientEvent, ConnectionState};
    use eq_network_transport::PingTimes;

    const PING: PingTimes = PingTimes {
        master: 90,
        average: 85,
        low: 70,
        high: 120,
        last: 90,
        reliable_average: 110,
    };

    /// A connection that measures its round trips.
    struct Pinging;
    impl Sink for Pinging {
        fn send(&mut self, _: &EncodedCommand) -> Result<()> {
            Ok(())
        }
        fn send_unreliable(&mut self, _: &EncodedCommand) -> Result<()> {
            Ok(())
        }
        fn last_received_seconds(&self) -> u64 {
            0
        }
        fn ping_times(&self) -> Option<PingTimes> {
            Some(PING)
        }
    }

    #[test]
    fn a_status_carries_the_connections_ping_times() {
        let config = ClientConfig::new(
            "EXAMPLE_ACCOUNT",
            "EXAMPLE_PASSWORD",
            "Test Server",
            "ExampleCharacter",
        );
        let mut events = Vec::new();
        let mut handler = |event| {
            events.push(event);
            Ok(())
        };
        let mut log = Events::new(&config, &mut handler);
        Out {
            now: Instant::now(),
            sink: &mut Pinging,
            log: &mut log,
            wire: &super::super::wire::Titanium,
            sender: eq_network_game::request::Sender {
                name: "Tester",
                spawn_id: Some(7),
            },
        }
        .status(ConnectionState::Connected, &World::new(5))
        .unwrap();
        drop(log);
        assert!(matches!(
            events.as_slice(),
            [ClientEvent::Status(status)] if status.ping == Some(PING)
        ));
        let json = serde_json::to_value(&events[0]).unwrap();
        assert_eq!(json["data"]["ping"]["reliable_average"], 110);
    }
}
