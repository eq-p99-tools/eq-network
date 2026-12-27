//! The zone session: admission, the player's commands and the zone's traffic
//! until the character leaves for another zone, the world or the character list.
use super::{
    actions,
    doors::Received,
    ensure,
    feature::{Feature, Out, World},
    record_chat, servers, CharacterSession, ClientCommand, ClientEvent, ConnectionStage,
    ConnectionState, Duration, Events, Instant, Result, Shield, ZoneExit,
};
use eq_network_game::movement::MotionCommand;
use eq_network_game::{chat::ChatCommand, stamp::Stamp};
use eq_network_game::{
    server_rules::{PeerClose, Server},
    spells::SpellbookCommand,
    stamp::Stamped,
};

use super::admission::{Handshake, HandshakeComplete, Zone};
use super::coverage::{Stage, Unheard};
use crate::client::{CancellationToken, GapKind, PlayerAdmissionError};
use eq_network_game::{
    message::{Message, Part},
    objects::ObjectUpdate,
    world::{Capability, WorldEvent},
};
use eq_network_transport::Transport;

/// What lets this feature, and no other, write its part of the shared world.
pub(in crate::client) struct Owner(());

/// This feature's token for [`super::feature::Owned::write`].
const OWNER: Owner = Owner(());

/// The zone's features, each offered every command, packet, timer and
/// event, and what the server type leaves to the player of what they let
/// the player do.
struct Features {
    provided: Vec<Box<dyn Feature>>,
    choices: Vec<crate::world::Capability>,
    /// The server, told to the host with the admission.
    server: Server,
    answers_list_polls: bool,
    /// The server type's client generation.
    dialect: eq_network_game::GameDialect,
    /// Whether the server type takes a server filter change mid-zone.
    server_filters_at_once: bool,
    /// Whether the server type offers the explicit gameplay departures
    /// (movement, memorization and casting options). Every server type offers them
    /// while the owner tests them; public parity needs them withheld on
    /// P99, Quarm and TAKP again before a release.
    gameplay_departures: bool,
}

/// Record destinations before the pending transfer can hide an offer or
/// apply the answer. Only a later admission establishes the arrival point.
fn note_destination(message: &Message, skipped_pending: bool, log: &mut Events<'_>) -> Result<()> {
    match message {
        Message::ZoneOffer(offer) => {
            let kind = if offer.to_bind { "bind" } else { "move" };
            let at = &offer.position;
            log.diagnostic(format!(
                "Zoning: offer kind={kind} zone={} instance={} x={} y={} z={} skipped_pending={skipped_pending}",
                offer.zone_id, offer.instance_id, at.x, at.y, at.z
            ))
        }
        Message::ZoneAnswer(answer) => {
            let position = answer.position.map_or_else(
                || "position=unknown".to_owned(),
                |(x, y, z)| format!("x={x} y={y} z={z}"),
            );
            log.diagnostic(format!(
                "Zoning: answer zone={} instance={} success={} {position}",
                answer.zone_id, answer.instance_id, answer.success
            ))
        }
        _ => Ok(()),
    }
}

impl Features {
    /// The features the server type provides.
    #[cfg(test)]
    fn new(
        server: &dyn servers::ServerType,
        name: &str,
        auto_eat: eq_network_game::food::AutoEat,
    ) -> Self {
        Self::from_setup(server, &servers::Setup::new(name, auto_eat))
    }

    fn from_setup(server: &dyn servers::ServerType, setup: &servers::Setup<'_>) -> Self {
        let mut features = Vec::new();
        let (mut offered, mut choices) = (Vec::new(), Vec::new());
        for provided in server.features(setup) {
            let listed = provided.feature.capabilities();
            if provided.choice {
                choices.extend(listed);
            } else {
                offered.extend(listed);
            }
            features.push(provided.feature);
        }
        let rules = server.rules();
        // What one feature offers is offered, whatever another leaves to the
        // player.
        choices.retain(|capability| !offered.contains(capability));
        choices.sort_unstable();
        choices.dedup();
        Self {
            provided: features,
            choices,
            server: rules.server,
            answers_list_polls: rules.list_polls.value,
            dialect: server.dialect(),
            server_filters_at_once: server.server_filters_at_once(),
            gameplay_departures: rules.gameplay_departures.value,
        }
    }

    /// What the features let the player do, each once, but what the server
    /// type leaves to the player.
    fn capabilities(&self) -> Vec<crate::world::Capability> {
        let mut capabilities: Vec<_> = self
            .provided
            .iter()
            .flat_map(|feature| feature.capabilities())
            .filter(|capability| !self.choices.contains(capability))
            .collect();
        if self.answers_list_polls {
            capabilities.push(crate::world::Capability::AnsweringListPolls);
        }
        if self.gameplay_departures {
            capabilities.push(crate::world::Capability::GameplayDepartures);
        }
        // Every server type whose generation has a filter packet keeps the
        // filters for its zone-ins.
        match self.dialect {
            eq_network_game::GameDialect::Titanium | eq_network_game::GameDialect::EqMac => {
                capabilities.push(crate::world::Capability::ServerFilters);
            }
            // RoF2's filter packet is not built, and its entry sends none
            // (6.502).
            eq_network_game::GameDialect::Rof2 => (),
        }
        if self.server_filters_at_once {
            capabilities.push(crate::world::Capability::ServerFiltersAtOnce);
        }
        capabilities.sort_unstable();
        capabilities.dedup();
        capabilities
    }

    /// What the server type leaves to the player, each once.
    fn choices(&self) -> Vec<crate::world::Capability> {
        self.choices.clone()
    }

    /// Lets every feature shape the player the admission reports.
    fn shape(&mut self, player: &mut crate::world::PlayerState) {
        for feature in &mut self.provided {
            feature.shape(player);
        }
    }

    /// Lets every feature explain a message its own action caused.
    fn explain(&mut self, message: &mut Message, world: &World, now: Instant) {
        own_skill(message, world);
        for feature in &mut self.provided {
            feature.explain(message, world, now);
        }
        // Where no feature keeps the inventory, a merchant's item is still
        // the merchant's.
        super::inventory::merchant_view(message);
    }

    /// Lets every feature record a message from before the zone admitted the
    /// player.
    fn admit(&mut self, message: &Message, world: &mut World, now: Instant) -> Result<()> {
        self.admit_from(message, None, world, now)
    }

    fn admit_from(
        &mut self,
        message: &Message,
        tails: Option<&[[u8; 12]]>,
        world: &mut World,
        now: Instant,
    ) -> Result<()> {
        for feature in &mut self.provided {
            if let Some(tails) = tails {
                feature.admit_received(message, Some(tails), world, now)?;
            } else {
                feature.admit(message, world, now)?;
            }
        }
        Ok(())
    }

    /// Whether any feature takes the message for itself.
    fn hears(&self, message: &Message, world: &World) -> bool {
        self.provided
            .iter()
            .any(|feature| feature.hears(message, world))
    }

    /// Has every feature tell the host what it staged before admission.
    fn admitted(&mut self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        for feature in &mut self.provided {
            feature.admitted(world, out)?;
        }
        Ok(())
    }

    /// What every feature's actions in flight hold.
    fn holds(&self, world: &World, now: Instant) -> Vec<(actions::Resource, &'static str)> {
        self.provided
            .iter()
            .flat_map(|feature| feature.holds(world, now))
            .collect()
    }

    /// The admitted library worker's action gate, independent of host UI state.
    fn refusal(
        &self,
        command: &ClientCommand,
        world: &World,
        now: Instant,
    ) -> Option<&'static str> {
        if !world.ready() || world.lifecycle.blocks_motion() {
            return Some(hold_reason(world));
        }
        if !self.gameplay_departures && Self::is_departure(command) {
            return Some("Gameplay departures are not offered on this server");
        }
        actions::stale(command, world.session_id(), now)
            .or_else(|| world.posture.input_refusal(command))
            .or_else(|| actions::Held::new(self.holds(world, now)).conflict(command))
    }

    /// Whether a command chooses an explicit departure from the official
    /// client, which only a server type that offers them takes.
    const fn is_departure(command: &ClientCommand) -> bool {
        matches!(
            command,
            ClientCommand::Motion(Stamped {
                command: MotionCommand::Options { .. },
                ..
            }) | ClientCommand::Casting(Stamped {
                command: eq_network_game::spells::CastCommand::SetOptions { .. },
                ..
            }) | ClientCommand::Spellbook(Stamped {
                command: SpellbookCommand::SetOptions { .. },
                ..
            }) | ClientCommand::Leave(Stamped {
                command: eq_network_game::zoning::LeaveCommand::CampKeepingSeat,
                ..
            })
        )
    }

    /// Lets every feature hear a command, then has its owner carry it out;
    /// true when a feature owns it.
    fn handle(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<bool> {
        // Defend this dispatch boundary too: no feature may even observe a
        // queued scoped message from a different admission.
        if matches!(command, ClientCommand::Chat(Stamped { stamp: Stamp { session_id, .. }, command: ChatCommand::InAdmission { .. } }) if *session_id != world.session_id())
        {
            actions::refuse(command, "That was meant for an earlier zone visit", out.log)?;
            return Ok(true);
        }
        if out.sink.termination().is_some() {
            actions::refuse(command, "The zone connection ended", out.log)?;
            return Ok(true);
        }
        if matches!(
            command,
            ClientCommand::Motion(Stamped {
                command: MotionCommand::PacketSnapshot { .. },
                ..
            })
        ) {
            // An observation is not a player action. Bypass gameplay notice
            // and after-command hooks as well as the owner's motion refresh.
            let Some(owner) = self
                .provided
                .iter_mut()
                .find(|feature| feature.owns(command))
            else {
                return Ok(false);
            };
            owner.handle(command, world, out)?;
            return Ok(true);
        }
        for feature in &mut self.provided {
            feature.notice(command, world, out)?;
        }
        let Some(owner) = self
            .provided
            .iter_mut()
            .find(|feature| feature.owns(command))
        else {
            return Ok(false);
        };
        owner.handle(command, world, out)?;
        for feature in &mut self.provided {
            feature.after_command(world);
        }
        Ok(true)
    }

    /// Runs the features' timers until one ends the session.
    fn tick(&mut self, now: Instant, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        if out.sink.termination().is_some() {
            return Ok(());
        }
        for feature in &mut self.provided {
            feature.tick(now, world, out)?;
            if world.ending() {
                break;
            }
        }
        Ok(())
    }

    /// Lets every feature hear that the connection ended, until one takes
    /// it as the session's end.
    fn connection_ended(&mut self, world: &mut World) {
        for feature in &mut self.provided {
            feature.connection_ended(world);
            if world.ending() {
                break;
            }
        }
    }

    /// Resolve only the observed P99 no-reason peer close, then run the
    /// ordinary failure cleanup. A timeout, out-of-session, opaque refusal or
    /// unrelated handler error is not a camp completion.
    fn receive_failed(
        &mut self,
        error: &anyhow::Error,
        close: PeerClose,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        use eq_network_transport::modern::SessionTermination;
        let closed = Some(SessionTermination::PeerDisconnected { reason: None });
        let expected_close = match close {
            PeerClose::CampDone => true,
            PeerClose::Failure => false,
        };
        if expected_close
            && error.downcast_ref::<SessionTermination>().copied() == closed
            && out.sink.termination() == closed
        {
            for feature in &mut self.provided {
                feature.peer_closed(world, out)?;
                if world.ending() {
                    break;
                }
            }
        }
        if !world.ending() {
            self.connection_ended(world);
        }
        Ok(())
    }

    /// Lets every feature hear a message once the zone has admitted the
    /// player, until one ends the session.
    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        self.observe_from(message, None, world, out)
    }

    fn observe_from(
        &mut self,
        message: &Message,
        tails: Option<&[[u8; 12]]>,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        // Titanium waits for the zone reply with a temporary receiver.
        // It sends at 0x49924d and restores the old receiver at 0x4992ea.
        // The temporary one (0x494516) passes on neither a second move
        // nor a bind offer. Keep the first request and its original deadline.
        let waits_for_answer = match self.dialect {
            eq_network_game::GameDialect::Titanium => true,
            eq_network_game::GameDialect::EqMac | eq_network_game::GameDialect::Rof2 => false,
        };
        let skip_offer = waits_for_answer
            && matches!(message, Message::ZoneOffer(_))
            && world.lifecycle.pending().is_some();
        if waits_for_answer {
            note_destination(message, skip_offer, out.log)?;
        }
        if skip_offer {
            return out
                .log
                .skipped("a second zone offer while waiting for the zone's answer");
        }

        // A provisional click cannot suppress the close without a lease owner.
        if let Message::Event(WorldEvent::Objects(ObjectUpdate::Container(view))) = message {
            if !self.provided.iter().any(|feature| {
                feature
                    .capabilities()
                    .contains(&Capability::WorldContainers)
            }) {
                world.retire_object_click(view.drop_id);
            }
        }
        for feature in &mut self.provided {
            let observed = if let Some(tails) = tails {
                feature.observe_received(message, Some(tails), world, out)
            } else {
                feature.observe(message, world, out)
            };
            if let Err(error) = observed {
                // A response to completed incoming news may be refused by the
                // already ended transport. It was not submitted. Keep the
                // remaining observers/prefix readable, then receive reports
                // that same latched failure. Other errors still fail here.
                let refused = error
                    .downcast_ref::<eq_network_transport::modern::SessionTermination>()
                    .copied();
                if refused.is_none() || refused != out.sink.termination() {
                    return Err(error);
                }
                out.log
                    .diagnostic(format!("Response not submitted: {error}"))?;
            }
            if world.ending() {
                break;
            }
        }
        Ok(())
    }
}

/// What the zone's features are built with, from the host's configuration.
fn zone_setup(config: &crate::client::ClientConfig) -> servers::Setup<'_> {
    servers::Setup::new(&config.character, config.auto_eat)
}

/// Enter the zone, keep the character stationary, and collect communications.
pub(super) fn run(
    context: &CharacterSession<'_>,
    shield: &mut Option<Box<dyn Shield>>,
    host: &str,
    port: u16,
    checksums: Vec<u8>,
    log: &mut Events<'_>,
) -> Result<ZoneExit> {
    log.freshness.retire();
    let config = &context.config;
    let server = servers::server_type(config.protocol);
    let mut session = server.wire().connect_zone(
        crate::client::endpoint(host, port, config.local_only, Some(log))?,
        context.stop.flag(),
    )?;
    run_connected(
        context,
        server,
        &mut session,
        shield,
        checksums,
        log,
        Instant::now,
    )
}

/// Retire independently of the fallible event handler on every ordinary owner exit.
fn run_connected(
    context: &CharacterSession<'_>,
    server: &dyn servers::ServerType,
    session: &mut impl Transport,
    shield: &mut Option<Box<dyn Shield>>,
    checksums: Vec<u8>,
    log: &mut Events<'_>,
    list_now: impl Fn() -> Instant,
) -> Result<ZoneExit> {
    log.freshness.retire();
    let result = run_connected_owner(context, server, session, shield, checksums, log, list_now);
    log.freshness.retire();
    result
}

fn observe_receive_clock(
    log: &mut Events<'_>,
    session: &impl Transport,
    world: &World,
    live: bool,
) {
    if !log.freshness.registered() {
        return;
    }
    let active = (live
        && world.ready()
        && !world.ending()
        && world.lifecycle.pending().is_none()
        && !world.lifecycle.departing()
        && session.termination().is_none())
    .then(|| {
        session
            .last_received_at()
            .map(|received_at| (world.session_id(), received_at))
    })
    .flatten();
    log.freshness.observe(active);
}

/// How long a player whom the zone logged out waits for it to close, where
/// the account stays taken until then. As long as the wait for the logout's
/// reply, and ours: what the official client does is unread.
const LOGOUT_CLOSE: Duration = Duration::from_secs(10);

/// How long the world server then gets to hear of the logout. The zone tells
/// it just before it closes, on a connection of their own that holds a small
/// message back while the one before is not acknowledged: for some 40 ms, or
/// 200 at most (Linux's delayed acknowledgement). Ours.
const WORLD_TOLD: Duration = Duration::from_millis(500);

/// Whether the zone closes the connection within `limit`. What it still
/// sends is for a player who has left.
fn closes(session: &mut impl Transport, stop: &CancellationToken, limit: Duration) -> bool {
    let began = Instant::now();
    while !stop.is_cancelled() && began.elapsed() < limit {
        if session
            .receive_until(Instant::now() + pacing::TURN)
            .is_err()
        {
            return true;
        }
    }
    false
}

/// Lets `time` pass, unless the player quits.
fn pause(stop: &CancellationToken, time: Duration) {
    let began = Instant::now();
    while !stop.is_cancelled() && began.elapsed() < time {
        std::thread::sleep(Duration::from_millis(10));
    }
}

// The linear handshake keeps packet ordering and state transitions together.
// Retire before close so other threads see Unavailable during network teardown.
// The wrapper also retires on exits that bypass an explicit close.
#[allow(clippy::too_many_lines)]
fn run_connected_owner(
    context: &CharacterSession<'_>,
    server: &dyn servers::ServerType,
    session: &mut impl Transport,
    shield: &mut Option<Box<dyn Shield>>,
    mut checksums: Vec<u8>,
    log: &mut Events<'_>,
    list_now: impl Fn() -> Instant,
) -> Result<ZoneExit> {
    let config = &context.config;
    let credentials = context.credentials;
    let stop = context.stop;
    let duration = context.duration;
    log.liquid_inputs = super::hazards::Observations::default();
    let filters = context.server_filters.borrow().clone();
    let mut admission = server.wire().admit(
        &config.character,
        server.rules().saved_heading_turn.value,
        &mut Handshake {
            session,
            shield,
            key: &credentials.key,
            checksums: &mut checksums,
            log: &mut *log,
            filters: &filters,
        },
    )?;
    let connected = Instant::now();
    let mut progress = Instant::now();
    let session_id = rand::random();
    let mut world = World::for_zone(session_id, config);
    *world.ruleset.write(&OWNER) = context.world_ruleset.get();
    *world.spell_scribe_selector.write(&OWNER) = context.spell_scribe_selector.get();
    *world.player_trade.write(&OWNER) = std::rc::Rc::clone(&context.player_trade);
    let mut recording_only = false;
    let mut reported_recording_offer = false;
    let mut entry_position_superseded = false;
    let mut unheard = Unheard::new(Stage::Zone);
    let mut list_replies = super::list_poll::Replies::default();
    let mut setup = zone_setup(config);
    // Channels are offered only where the world offered a chat server and
    // a link was opened from it (the server's own signal).
    setup.chat = Some(std::sync::Arc::clone(&context.chat)).filter(|link| link.opened());
    setup.chat_pace = std::sync::Arc::clone(&context.chat_pace);
    setup.meditation = std::rc::Rc::clone(&context.meditation);
    setup.guild_roster = context.guild_roster.clone();
    *world.riding.write(&OWNER) = std::sync::Arc::clone(&context.riding);
    let mut features = Features::from_setup(server, &setup);
    let offered = features.capabilities();
    let follows_zones = offered.contains(&Capability::Zoning);
    let repeats_position = offered.contains(&Capability::Moving);
    let mut pacing = pacing::Pacing::default();
    // The host's wake ends this connection's waits for as long as it runs.
    let waker = session.waker();
    if config.wake.is_some() && waker.is_none() {
        log.diagnostic(
            "Zone loop: this connection cannot be woken, so a command waits for a packet or the turn's end"
                .to_owned(),
        )?;
    }
    let _woken = config.wake.as_ref().map(|wake| wake.attach(waker));
    loop {
        if stop.is_cancelled() || duration.is_some_and(|limit| connected.elapsed() >= limit) {
            log.freshness.retire();
            session.close()?;
            // The outer run reports Stopped after the session has closed.
            return Ok(ZoneExit::Stopped);
        }
        if progress.elapsed() >= Duration::from_secs(30) {
            // Silence is reported as an age until the transport expires.
            // Only a real transition or an incomplete admission means zoning.
            log.status(
                if (world.ready() || recording_only) && world.lifecycle.pending().is_none() {
                    ConnectionState::Connected
                } else {
                    ConnectionState::Zoning
                },
                *world.packets,
                Some(session.last_received_seconds()),
                session.ping_times(),
            )?;
            log.diagnostic(format!(
                "Zone session: {} application packets, {} communication records",
                *world.packets, log.messages
            ))?;
            if let Some(paced) = pacing.report() {
                log.diagnostic(paced)?;
            }
            progress = Instant::now();
        }
        ensure!(
            world.ready() || recording_only || connected.elapsed() < Duration::from_secs(60),
            "zone admission timed out while {}",
            admission.stage()
        );
        // Timers and commands are served once a turn, from here on.
        let gap = pacing.turn(Instant::now());
        let speaker = sender(&config.character, &world);
        {
            let mut out = Out {
                now: Instant::now(),
                sink: session,
                log: &mut *log,
                wire: server.wire(),
                sender: speaker,
            };
            if recording_only {
                // Preserve the listener's stationary heartbeat from wire facts.
                if repeats_position
                    && !entry_position_superseded
                    && out.sink.termination().is_none()
                {
                    world.body.heartbeat(out.now, &mut out)?;
                }
            } else {
                features.tick(out.now, &mut world, &mut out)?;
                if let Some(exit) = settle(&mut features, &mut world, &mut out, follows_zones)? {
                    log.freshness.retire();
                    session.close()?;
                    return Ok(exit);
                }
            }
        }
        let mut commands = Vec::new();
        if world.ready() || world.lifecycle.blocks_motion() {
            if let Some(queue) = context.commands {
                for command in queue.try_iter().take(64) {
                    if !list_replies.configure(
                        server,
                        &command,
                        session_id,
                        &context.answer_list_polls,
                        log,
                    )? && !super::server_filters::set(
                        server,
                        &command,
                        session_id,
                        &context.server_filters,
                        session,
                        log,
                    )? {
                        commands.push(command);
                    }
                }
            }
        }
        pacing.took(commands.len(), gap);
        if let Some(waited) = config
            .wake
            .as_ref()
            .and_then(|wake| wake.answer(Instant::now()))
        {
            pacing.woke(waited);
        }
        // Apply opt-outs before any due send. Death and transfers invalidate
        // a queued reply; a fresh admission never inherits one.
        let may_reply = context.answer_list_polls.get()
            && world.ready()
            && !world.lifecycle.blocks_motion()
            && session.termination().is_none();
        list_replies
            .tick(list_now(), may_reply, session, log)
            .map_err(|error| abort_commands(commands.iter(), error, log))?;
        let exit = apply_commands(
            &commands,
            &mut features,
            &mut world,
            &mut Out {
                now: Instant::now(),
                sink: session,
                log: &mut *log,
                wire: server.wire(),
                sender: speaker,
            },
            follows_zones,
        )?;
        if let Some(exit) = exit {
            log.freshness.retire();
            session.close()?;
            return Ok(exit);
        }
        // A packet, the host's wake or the turn's end, whichever is first.
        observe_receive_clock(
            log,
            session,
            &world,
            !recording_only && !stop.is_cancelled(),
        );
        let received = session.receive_until(Instant::now() + pacing::TURN);
        if received.is_err() {
            log.freshness.retire();
        } else {
            observe_receive_clock(
                log,
                session,
                &world,
                !recording_only && !stop.is_cancelled(),
            );
        }
        let received = match received {
            Ok(received) => received,
            Err(error) => {
                // A feature may expect the zone to close the connection.
                if !recording_only {
                    features.receive_failed(
                        &error,
                        server.rules().peer_close.value,
                        &mut world,
                        &mut Out {
                            now: Instant::now(),
                            sink: session,
                            log: &mut *log,
                            wire: server.wire(),
                            sender: speaker,
                        },
                    )?;
                }
                return match world.take_exit() {
                    Some(exit) => Ok(exit),
                    None => Err(error),
                };
            }
        };
        // Repeats of what the zone leaves unread are told when due.
        log.tick_gaps()?;
        let Some(mut packet) = received else {
            continue;
        };
        *world.packets.write(&OWNER) += 1;
        if let Some(shield) = shield.as_ref() {
            shield.spawns(packet.opcode, &mut packet.body, &credentials.key)?;
        }
        if super::spell_tables::receive(
            server,
            eq_network_game::spell_tables::Stage::Zone { session_id },
            packet.opcode,
            &packet.body,
            log,
        )? {
            continue;
        }
        if list_replies.observe(
            server,
            may_reply,
            packet.opcode,
            &packet.body,
            list_now(),
            log,
        )? {
            continue;
        }
        // From here on, whatever takes the packet says so; what nothing took
        // by the end of the turn is a gap.
        log.open_packet(
            packet.opcode,
            server
                .wire()
                .coverage(packet.opcode)
                .map(|message| message.name),
            packet.body.len(),
        );
        // What the generation's client answers by itself, at any time.
        if let Some(reply) = server
            .wire()
            .answer(packet.opcode, &packet.body)
            .filter(|_| session.termination().is_none())
        {
            session.send(reply.opcode, &reply.body)?;
            log.take_packet();
        }
        if !world.ready() && !recording_only {
            log.diagnostic(format!(
                "Zone received 0x{:04x} ({} bytes)",
                packet.opcode,
                packet.body.len()
            ))?;
        }
        let admitted = admission.read(
            &mut packet,
            &mut world,
            &mut Handshake {
                session,
                shield,
                key: &credentials.key,
                checksums: &mut checksums,
                log: &mut *log,
                filters: &filters,
            },
        )?;
        if admission.took() {
            log.take_packet();
        }
        if let Some(HandshakeComplete { player, zone }) = admitted {
            let player = match player {
                Ok(player) => player,
                Err(error) => {
                    log.diagnostic(format!("Player presentation unavailable: {error}"))?;
                    if context.commands.is_some() {
                        // Keep the admission error even if closing the wire fails.
                        log.freshness.retire();
                        let _ = session.close();
                        return Err(PlayerAdmissionError.into());
                    }
                    recording_only = true;
                    log.send(ClientEvent::Progress(ConnectionStage::Recording))?;
                    log.status(
                        ConnectionState::Connected,
                        *world.packets,
                        Some(session.last_received_seconds()),
                        session.ping_times(),
                    )?;
                    continue;
                }
            };
            let speaker = sender(&config.character, &world);
            let exit = {
                let mut out = Out {
                    now: Instant::now(),
                    sink: session,
                    log: &mut *log,
                    wire: server.wire(),
                    sender: speaker,
                };
                admit(player, &zone, &mut features, &mut world, &mut out)?;
                settle(&mut features, &mut world, &mut out, follows_zones)?
            };
            if let Some(exit) = exit {
                log.freshness.retire();
                session.close()?;
                return Ok(exit);
            }
        }
        // Everything else is read once, in the server's client generation, the
        // same way before and after admission, and heard by every feature;
        // a kind nothing reads leaves a trace, once a session.
        // What the handshake keeps to itself is not read again.
        let messages = if admission.kept() {
            Received::ordinary(Vec::new())
        } else {
            read_world_received(
                server.wire(),
                packet.opcode,
                &packet.body,
                server.item_rules(),
                &world,
            )
            .sift(
                &mut unheard,
                server.wire(),
                (packet.opcode, &packet.body),
                log,
            )?
        };
        if context.commands.is_none() && !world.ready() && !entry_position_superseded {
            // A later handshake packet cannot restore a superseded fallback.
            entry_position_superseded = messages
                .messages()
                .iter()
                .any(|message| supersedes_entry_position(message, &world));
        }
        let speaker = sender(&config.character, &world);
        if recording_only {
            // Keep the communication stream without giving the player
            // features a live world or ignoring an explicit logout. That
            // the rest goes unheard is this mode's own choice, no gap.
            if !messages.messages().is_empty() {
                log.take_packet();
            }
            if !reported_recording_offer {
                let offer = messages
                    .messages()
                    .iter()
                    .find_map(|message| match message {
                        Message::ZoneOffer(_) => {
                            Some("Zone offer received; record-only mode cannot follow it")
                        }
                        Message::Unreadable {
                            part: Part::ZoneOffer,
                            ..
                        } => Some(
                            "Unreadable zone offer received; record-only mode cannot follow it",
                        ),
                        _ => None,
                    });
                if let Some(offer) = offer {
                    log.diagnostic(offer.into())?;
                    reported_recording_offer = true;
                }
            }
            ensure!(
                !messages
                    .messages()
                    .iter()
                    .any(|message| matches!(message, Message::LoggedOut)),
                "server logged the character out"
            );
        } else if let Some(exit) = hear_received(
            messages,
            &mut features,
            &mut world,
            &mut Out {
                now: Instant::now(),
                sink: session,
                log: &mut *log,
                wire: server.wire(),
                sender: speaker,
            },
            follows_zones,
        )? {
            log.freshness.retire();
            let held =
                matches!(exit, ZoneExit::CharacterSelect) && server.rules().held_until_close.value;
            if held && closes(session, stop, LOGOUT_CLOSE) {
                pause(stop, WORLD_TOLD);
            } else {
                session.close()?;
            }
            return Ok(exit);
        }
        observe_receive_clock(
            log,
            session,
            &world,
            !recording_only && !stop.is_cancelled(),
        );
        let zone = log.zone.clone();
        if record_chat(config, &zone, &packet, log)? {
            log.take_packet();
        }
        unheard.tell(server.wire(), packet.opcode, &packet.body, log)?;
    }
}

/// `EQMac`'s silent skill update is the player's own skill news when it
/// names their spawn. TAKP and Quarm send it only to the player it names
/// (`Client::SetSkill`), so any other is rejected.
fn own_skill(message: &mut Message, world: &World) {
    let Message::SpawnSkill(update) = message else {
        return;
    };
    *message = if world
        .own_spawn
        .is_some_and(|own| own != 0 && own == update.spawn_id)
    {
        Message::Event(WorldEvent::Skill {
            skill_id: update.skill_id,
            value: update.value,
        })
    } else {
        Message::Unreadable {
            part: Part::World,
            error: format!(
                "a silent skill update for spawn {}, not the player's",
                update.spawn_id
            ),
        }
    };
}

/// A listener can repeat the entry position only until the zone supersedes it.
fn supersedes_entry_position(message: &Message, world: &World) -> bool {
    let own_spawn = world.own_spawn.filter(|&id| id != 0);
    match message {
        Message::ZoneOffer(_)
        | Message::ZoneAnswer(_)
        | Message::Handoff(_)
        | Message::Unreadable {
            part: Part::ZoneOffer | Part::ZoneAnswer,
            ..
        } => true,
        Message::Event(WorldEvent::Position { spawn_id, .. } | WorldEvent::Despawn(spawn_id)) => {
            own_spawn == Some(*spawn_id)
        }
        Message::Event(WorldEvent::Death(death)) => {
            own_spawn.map(u32::from) == Some(death.spawn_id)
        }
        Message::Event(event) => world.owns_death(event),
        _ => false,
    }
}

/// Who the session speaks for: the character it logged in as, and their
/// spawn once the zone has admitted them.
fn sender<'a>(name: &'a str, world: &World) -> eq_network_game::request::Sender<'a> {
    eq_network_game::request::Sender {
        name,
        spawn_id: world.player.as_ref().map(|player| player.spawn_id),
    }
}

/// How many messages the session's own news may add while one step is
/// heard, before the features are taken to answer each other without end.
const MOST_NEWS: usize = 16;

/// Keeps opcode and body length on existing world rejection diagnostics.
/// The decoder's reason and message count are preserved; no body is logged.
#[cfg(test)]
fn read_messages(
    wire: &dyn super::wire::Wire,
    opcode: u16,
    body: &[u8],
    item_rules: eq_network_game::inventory::ItemRules,
) -> Vec<Message> {
    read_received(wire, opcode, body, item_rules).parts().0
}

/// Resolves Titanium's own-player anonymity receipt using this admission,
/// before the ordinary decoder and feature owners apply and publish it.
/// Other zero IDs keep their existing generation-specific interpretation.
fn read_world_received(
    wire: &dyn super::wire::Wire,
    opcode: u16,
    body: &[u8],
    item_rules: eq_network_game::inventory::ItemRules,
    world: &World,
) -> Received {
    let resolved = match (wire.dialect(), opcode, body) {
        (
            eq_network_game::GameDialect::Titanium,
            eq_network_game::listing::APPEARANCE_OPCODE,
            [0, 0, 21, 0, a, b, c, d],
        ) if world.ready() => world
            .player
            .as_ref()
            .filter(|player| player.spawn_id != 0 && world.own_spawn == Some(player.spawn_id))
            .map(|player| {
                let [lo, hi] = player.spawn_id.to_le_bytes();
                [lo, hi, 21, 0, *a, *b, *c, *d]
            }),
        _ => None,
    };
    read_received(
        wire,
        opcode,
        resolved.as_ref().map_or(body, <[u8; 8]>::as_slice),
        item_rules,
    )
}

fn read_received(
    wire: &dyn super::wire::Wire,
    opcode: u16,
    body: &[u8],
    item_rules: eq_network_game::inventory::ItemRules,
) -> Received {
    let mut messages = wire.received(opcode, body, item_rules);
    for message in messages.messages_mut() {
        if let Message::Unreadable {
            part: eq_network_game::message::Part::World,
            error,
        } = message
        {
            *error = format!(
                "{error} (opcode=0x{opcode:04x}, payload_len={})",
                body.len()
            );
        }
    }
    messages
}

/// Lets every feature hear messages, the zone's or what the session itself
/// made happen ([`World::happened`]), in order, what a message makes happen
/// before the message after it, and tells the host each event once the zone
/// has admitted the player. Returns how the session ends, once a feature
/// decides.
///
/// # Errors
/// Returns an error when a feature fails, when the server logs the player
/// out or moves them where no feature follows, and when the news does not
/// settle.
fn hear(
    messages: Vec<Message>,
    features: &mut Features,
    world: &mut World,
    out: &mut Out<'_, '_>,
    follows_zones: bool,
) -> Result<Option<ZoneExit>> {
    hear_received(
        Received::ordinary(messages),
        features,
        world,
        out,
        follows_zones,
    )
}

fn hear_received(
    messages: Received,
    features: &mut Features,
    world: &mut World,
    out: &mut Out<'_, '_>,
    follows_zones: bool,
) -> Result<Option<ZoneExit>> {
    let (messages, mut root_tails) = messages.parts();
    let mut queue = std::collections::VecDeque::from(messages);
    let mut news = 0;
    while let Some(mut message) = queue.pop_front() {
        // Only the single validated spawn constructor can supply this.
        // Consume it on the root turn before any explain, continue or local news.
        let tails = root_tails.take();
        // What the decoder could not read is counted already; what turns out
        // unreadable for the session's state is counted here.
        let counted = matches!(message, Message::Unreadable { .. });
        features.explain(&mut message, world, out.now);
        account(&message, counted, features, world, out.log)?;
        // Mac 0x4e06ef does nothing for an equal/lower character level.
        // Drop it before other consumers or the host see a fictitious loss,
        // experience change or practice-point change. Appearance remains news.
        let only_rises = match features.dialect {
            eq_network_game::GameDialect::EqMac => true,
            eq_network_game::GameDialect::Titanium | eq_network_game::GameDialect::Rof2 => false,
        };
        if only_rises
            && matches!(&message, Message::Event(WorldEvent::Level { current, .. })
                if world.player.as_ref().is_some_and(|player| *current <= player.level))
        {
            out.log
                .skipped("a level no higher than the player's changes nothing")?;
            continue;
        }
        let own_open = match &message {
            Message::Event(WorldEvent::Objects(ObjectUpdate::Container(view)))
                if view.open && world.is_player(view.player_id) =>
            {
                Some(
                    world.container.expects(view.drop_id)
                        || (world.container.idle()
                            && world.objects.clicked(view, world.session_id(), out.now)),
                )
            }
            _ => None,
        };
        if let Message::Unreadable { part, error } = &message {
            out.log.diagnostic(format!("{part} rejected: {error}"))?;
        }
        if world.ready() {
            if let Message::Event(WorldEvent::ZoneDescription(description)) = &message {
                *world.underworld.write(&OWNER) =
                    super::transfers::underworld::Header::from_zone(description);
            }
            if let Some(tails) = tails.as_deref() {
                features.observe_from(&message, Some(tails), world, out)?;
            } else {
                features.observe(&message, world, out)?;
            }
        } else if let Some(tails) = tails.as_deref() {
            features.admit_from(&message, Some(tails), world, out.now)?;
        } else {
            features.admit(&message, world, out.now)?;
        }
        if let Some(exit) = world.take_exit() {
            return Ok(Some(exit));
        }
        ensure!(
            !matches!(message, Message::LoggedOut),
            "server logged the character out"
        );
        // The server moving the player where no feature follows ends the
        // session.
        ensure!(
            follows_zones || !matches!(message, Message::ZoneOffer(_)),
            "server requested a new zone, which this server type cannot follow yet"
        );
        // Before the admission, the features staged what they need of it.
        if let (Message::Event(event), true) = (message, world.ready()) {
            // Own opens are shown only when this reply granted the current lease.
            let publish = match (&event, own_open) {
                (WorldEvent::Objects(ObjectUpdate::Container(view)), Some(asked)) => {
                    asked && world.container.opened(view)
                }
                _ => true,
            };
            if publish {
                out.log.take_packet();
                out.log.send(ClientEvent::World(event))?;
            } else {
                out.log
                    .dropped("a container opened that the player did not ask for")?;
            }
        }
        let made = world.take_news();
        news += made.len();
        ensure!(news <= MOST_NEWS, "the session's own news did not settle");
        for message in made.into_iter().rev() {
            queue.push_front(message);
        }
    }
    Ok(None)
}

/// Accounts for one message of the packet being read, as the features
/// explained it: turned away, empty, unreadable after all, or taken by the
/// feature it is for. An event the host hears is accounted for as it is told.
///
/// # Errors
/// Returns an error when the host's event handler fails.
fn account(
    message: &Message,
    counted: bool,
    features: &Features,
    world: &World,
    log: &mut Events<'_>,
) -> Result<()> {
    match message {
        Message::Dropped(reason) => log.dropped(reason),
        Message::Skipped(reason) => log.skipped(reason),
        Message::Unreadable { part, error } if !counted => log.leave(GapKind::Unreadable {
            part: part.to_string(),
            error: error.clone(),
        }),
        _ => {
            // Whoever withholds a message passes it on, or tells of it.
            if matches!(message, Message::Withheld) || features.hears(message, world) {
                log.take_packet();
            }
            Ok(())
        }
    }
}

/// How the session ends once a step into the features decided it, or else
/// once every feature has heard what the step made happen.
///
/// # Errors
/// Returns an error as [`hear`] does.
fn settle(
    features: &mut Features,
    world: &mut World,
    out: &mut Out<'_, '_>,
    follows_zones: bool,
) -> Result<Option<ZoneExit>> {
    if let Some(exit) = world.take_exit() {
        return Ok(Some(exit));
    }
    let news = world.take_news();
    hear(news, features, world, out, follows_zones)
}

/// Why a command is refused when no feature of the server type takes it:
/// the words the client greys out such a control with.
const UNOFFERED: &str = "Not available on this server";

/// Refuses a command no feature of the server type takes, through the event
/// its caller waits for, so the player hears why instead of nothing.
fn unoffered(command: &ClientCommand, log: &mut Events<'_>) -> Result<()> {
    actions::refuse(command, UNOFFERED, log)
}

/// Why death or a zone transfer holds every command.
fn hold_reason(world: &World) -> &'static str {
    if world.lifecycle.is_dead() {
        "The player is dead"
    } else {
        "The player is between zones"
    }
}

/// Recheck the lifecycle for each command in the already drained batch.
/// A prior command can change it directly or through the news it settles.
fn apply_commands(
    commands: &[ClientCommand],
    features: &mut Features,
    world: &mut World,
    out: &mut Out<'_, '_>,
    follows_zones: bool,
) -> Result<Option<ZoneExit>> {
    let mut pending = commands.iter();
    while let Some(command) = pending.next() {
        if let Some(reason) = features.refusal(command, world, out.now) {
            actions::refuse(command, reason, out.log)?;
            continue;
        }
        out.sender = sender(out.sender.name, world);
        let mut handled = features.handle(command, world, out).map_err(|error| {
            abort_commands(
                std::iter::once(command).chain(pending.by_ref()),
                error,
                out.log,
            )
        })?;
        // An unowned move cannot publish a position. Complete it before
        // settling notices, which can independently end the zone.
        if !handled && matches!(command, ClientCommand::Step(_)) {
            unoffered(command, out.log)?;
            handled = true;
        }
        if let Some(exit) = settle(features, world, out, follows_zones)
            .map_err(|error| abort_commands(pending.by_ref(), error, out.log))?
        {
            let reason = if world.lifecycle.blocks_motion() {
                hold_reason(world)
            } else {
                "The zone connection ended"
            };
            for command in pending {
                actions::refuse(command, reason, out.log)?;
            }
            return Ok(Some(exit));
        }
        if !handled {
            unoffered(command, out.log)?;
        }
    }
    Ok(None)
}

/// Serves a batch a test stamped inside its own step, as the loop serves
/// one: the step begins once the batch is in hand, so no command in it is
/// newer than the step.
#[cfg(test)]
fn apply_commands_now(
    commands: &[ClientCommand],
    features: &mut Features,
    world: &mut World,
    out: &mut Out<'_, '_>,
    follows_zones: bool,
) -> Result<Option<ZoneExit>> {
    out.now = Instant::now();
    apply_commands(commands, features, world, out, follows_zones)
}

/// Terminal failures can abandon already-dequeued moves. Publish their
/// refusals before returning the original error if the event sink still works.
fn abort_commands<'a>(
    pending: impl Iterator<Item = &'a ClientCommand>,
    error: anyhow::Error,
    log: &mut Events<'_>,
) -> anyhow::Error {
    if !error.is::<crate::client::EventDeliveryError>() {
        for command in pending {
            if let Err(delivery) = log.refuse_move(command, "The zone connection ended") {
                return delivery;
            }
        }
    }
    error
}

/// Tells the host the zone admitted the player, as the features shape them,
/// and lets every feature tell what it staged.
fn admit(
    mut player: crate::world::PlayerState,
    zone: &Zone,
    features: &mut Features,
    world: &mut World,
    out: &mut Out<'_, '_>,
) -> Result<()> {
    features.shape(&mut player);
    out.sender.spawn_id = Some(player.spawn_id);
    world.player.admit(player.clone());
    *world.admitted.write(&OWNER) = Some(out.now);
    world.zone_name.write(&OWNER).clone_from(&zone.name);
    out.log
        .send(ClientEvent::World(crate::world::WorldEvent::Entered {
            capabilities: features.capabilities(),
            choices: features.choices(),
            session_id: world.session_id(),
            zone: zone.name.clone(),
            zone_id: world.zone.0,
            player: Box::new(player),
            far_clip: zone.far_clip,
            server: features.server,
        }))?;
    if let Some(sky) = zone.sky {
        out.log
            .send(ClientEvent::World(crate::world::WorldEvent::Sky(sky)))?;
    }
    if let Some(description) = &zone.description {
        out.log.send(ClientEvent::World(
            crate::world::WorldEvent::ZoneDescription(description.clone()),
        ))?;
    }
    *world.underworld.write(&OWNER) = zone
        .description
        .as_ref()
        .and_then(super::transfers::underworld::Header::from_zone);
    *world.gravity.write(&OWNER) = zone.description.as_ref().map(|zone| zone.gravity);
    *world.time_type.write(&OWNER) = zone.sky.map_or(1, |sky| sky.time_type);
    *world.safe_point.write(&OWNER) = zone.description.as_ref().map(|zone| {
        let [x, y, z] = zone.safe_point;
        crate::world::Position {
            x,
            y,
            z,
            heading: 0.0,
        }
    });
    features.admitted(world, out)?;
    out.log
        .send(ClientEvent::Progress(ConnectionStage::Ready))?;
    out.status(ConnectionState::Connected, world)?;
    out.log.diagnostic(format!(
        "Zone login sequence complete for {}; waiting for ongoing server traffic",
        zone.name
    ))
}

mod pacing;

#[cfg(test)]
fn command(
    protocol: crate::client::ServerProtocol,
    features: &mut Features,
    world: &mut World,
    command: &ClientCommand,
) -> super::feature::testing::Outcome<Result<bool>> {
    super::feature::testing::run_on(servers::server_type(protocol).wire(), |out| {
        features.handle(command, world, out)
    })
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "casting_options_session_tests.rs"]
mod casting_options_tests;

#[cfg(test)]
mod eqmac_tests;

#[cfg(test)]
mod eqmac_level_tests;

#[cfg(test)]
mod world_object_tests;

#[cfg(test)]
mod quarm_tests;

#[cfg(test)]
mod ability_tests;

#[cfg(test)]
mod quarm_inventory_tests;

#[cfg(test)]
mod belongings_motion_tests;

#[cfg(test)]
mod item_move_tests;

#[cfg(test)]
mod reading_tests;

#[cfg(test)]
mod door_records_tests;

#[cfg(test)]
mod door_records_projection_tests;

#[cfg(test)]
mod combat_tests;

#[cfg(test)]
mod loot_tests;

#[cfg(test)]
mod diagnostic_tests;

#[cfg(test)]
mod target_tests;

#[cfg(test)]
mod social_tests;

#[cfg(test)]
mod spell_scribe_tests;

#[cfg(test)]
mod guild_tests;

#[cfg(test)]
mod pet_tests;

#[cfg(test)]
mod manual_combine_tests;

#[cfg(test)]
mod eqmac_tradeskill_tests;

#[cfg(test)]
mod eqmac_book_tests;
#[cfg(test)]
mod eqmac_discipline_tests;

#[cfg(test)]
mod terminal_tests;

#[cfg(test)]
mod bad_link_tests;

#[cfg(test)]
mod admission_tests;

#[cfg(test)]
mod readme_tests;

#[cfg(test)]
mod setup_tests;

#[cfg(test)]
mod command_batch_tests;

#[cfg(test)]
mod belt_use_tests;
#[cfg(test)]
mod cast_result_tests;
#[cfg(test)]
mod hears_tests;

#[cfg(test)]
mod stun_tests;

#[cfg(test)]
mod buff_tests;

#[cfg(test)]
mod progression_tests;

#[cfg(test)]
mod discipline_tests;

#[cfg(test)]
mod local_damage_tests;
#[cfg(test)]
mod tracking_zone_tests;

#[cfg(test)]
#[path = "zone/camp_close_tests.rs"]
mod camp_close_tests;

#[cfg(test)]
mod book_posture_tests;
