//! Zone transfers: the zone lines the player crosses, the server's offers to
//! move the player, its answer and the handoff to the next zone, and the
//! player's death, which waits for the offer home or, where the client asks
//! its own way home, asks for the bind point once the death pause is over.
//! Every death of the player comes here, the one the server names and the
//! one the client reports itself, so this feature alone marks the player
//! dead.
//!
//! Once a zone approves a transfer, the player departs as the official client
//! does: it asks the zone to save the player and takes its own spawn out
//! (`OP_SaveOnZoneReq`, then `OP_DeleteSpawn`), and goes on to the world
//! server when the zone answers with a logout, the connection ends or a
//! moment passes, whichever comes first. `EQEmu` saves, drops the spawn and
//! closes the connection on them (`zone/client_packet.cpp` `Handle_OP_SaveOnZoneReq`,
//! `Handle_OP_DeleteSpawn`); TAKP holds the move until the spawn leaves
//! (`zone/zoning.cpp` `HandleZoneTransferResponse`).
use super::{
    feature::{Feature, Handled, Out, Refused, World},
    motion, zoning, ClientCommand, ClientEvent, ConnectionStage, ConnectionState, ZoneExit,
};
use anyhow::{bail, ensure, Context, Result};
use eq_network_game::server_rules::ServerRules;
use eq_network_game::{
    boats::riders,
    message::{Message, Part},
    movement::carrier_local,
    request::Request,
    world::{Position, WorldEvent},
};
use eq_network_game::{stamp::Admitted, zoning::ZoningAnswer};
use eq_network_game::{stamp::Stamp, stamp::Stamped, zoning::ZoningCommand};
use std::time::{Duration, Instant};

/// What lets this feature, and no other, write its part of the shared world.
pub(super) struct Owner(());

pub(super) mod underworld;

/// This feature's token for [`super::feature::Owned::write`].
const OWNER: Owner = Owner(());

/// How long the player's departure waits for the zone's answer (inferred).
/// In Adam's P99 recording the zone answered 23 and 30 ms after the
/// departure, and the official client reached the world server 0.5 and
/// 0.9 s after it; whether it waits for the answer is unrecorded, and
/// `EQMacEmu` says the official `EQMac` client ignores it.
const DEPARTURE: Duration = Duration::from_secs(2);

/// How long a dead player who asks their way home waits before asking for
/// their bind point: none, as Adam chose for eq-network#90 (2026-10-05).
/// The official client's wait is unrecorded (inferred).
const DEATH_PAUSE: Duration = Duration::ZERO;

/// How the player goes home once they die.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Home {
    /// The server offers the move to the bind point
    /// (`OP_ZonePlayerToBind`), as Titanium's servers do.
    Offered,
    /// The client asks for its bind point itself, as `EQMac`'s does: TAKP
    /// holds the move home until the client asks (`zone/zoning.cpp`
    /// `GoToDeath`, `Handle_OP_ZoneChange`), and removes a dead client that
    /// never does.
    Asked,
}

/// The zone's zone points, and the transfers they and the server start.
pub(super) struct Transfers {
    /// The destinations the server numbered for the zone's zone lines.
    points: zoning::ZonePoints,
    /// The player's name, which the server's answer to a transfer names.
    character: String,
    /// How the player goes home once they die.
    home: Home,
    /// Where home is, once the zone says.
    bind: Option<zoning::BindPoint>,
    /// When a dead player who asks their way home asks for their bind
    /// point, from their death on.
    going_home: Option<Instant>,
    /// A profile-specific stand-in used only in approval of a bind transfer
    /// back to this exact current zone. Never applies to ordinary transfers.
    same_zone_bind_reply: Option<u16>,
    /// Whether an unasked offer of the bind point says the player died.
    bind_offer_means_death: bool,
}

impl Transfers {
    pub(super) fn new(character: &str, home: Home) -> Self {
        Self {
            points: zoning::ZonePoints::default(),
            character: character.into(),
            home,
            bind: None,
            going_home: None,
            same_zone_bind_reply: None,
            bind_offer_means_death: false,
        }
    }

    /// Reads the server's moves to the bind point by its rules.
    pub(super) const fn under(mut self, rules: &ServerRules) -> Self {
        self.same_zone_bind_reply = rules.same_zone_bind_reply.value;
        self.bind_offer_means_death = rules.bind_offer_means_death.value;
        self
    }

    /// The transfer for crossing a zone line where the player stands.
    fn zone_line(
        &self,
        command: &ClientCommand,
        world: &World,
        now: Instant,
    ) -> Result<zoning::BoundaryRoute, Refused> {
        let ClientCommand::Zoning(Stamped {
            stamp: Stamp { created, .. },
            command:
                ZoningCommand::CrossLine {
                    destination,
                    position,
                    ..
                },
        }) = command
        else {
            unreachable!("only zone-line crossings cross zone lines");
        };
        Refused::unless(
            world.body.position() == Some(*position),
            "zone-line position is no longer current",
        )?;
        Refused::unless(world.zone.0 != 0, "zone identity is unavailable")?;
        let crossing = self
            .points
            .crossing(destination, *position, *world.zone)
            .map_err(Refused::by_rule)?;
        if matches!(crossing, zoning::BoundaryRoute::SameZone(_)) {
            let boundaries = world
                .pad_boundaries()
                .ok_or("same-zone boundary needs a server relocation")?;
            Refused::unless(
                world.ready() && !world.lifecycle.blocks_motion() && world.player.is_some(),
                "pad entry outside active admission",
            )?;
            if let Some(reason) = world.control.input_refusal(*created) {
                return Err(Refused::because(reason));
            }
            let approach = world.body.pad_approach(*created).ok_or("stale pad entry")?;
            Refused::unless(
                boundaries
                    .entered(&world.zone_name, approach, *position)
                    .as_ref()
                    == Some(destination),
                "no matching pad entrance in the installed zone",
            )?;
            if let Some(reason) = super::actions::stale(command, world.session_id(), now) {
                return Err(Refused::because(reason));
            }
        }
        Ok(crossing)
    }

    /// Cross the resolved line, whether found in the WLD or by Titanium's
    /// special underworld lookup in zone 0x47.
    fn cross(
        route: zoning::BoundaryRoute,
        created: Instant,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        match route {
            zoning::BoundaryRoute::Transfer(offer) => Self::start(offer, world, out),
            zoning::BoundaryRoute::SameZone(pad) => {
                let (revision, spawn_id) = world.cross_pad(pad, created, out)?;
                world.happened(Message::Event(WorldEvent::LocalPadCrossed(
                    zoning::LocalPadCrossing {
                        revision,
                        session_id: world.session_id(),
                        spawn_id,
                        entry: pad.entry(),
                        landing: pad.landing(),
                    },
                )));
                Ok(())
            }
        }
    }

    /// Asks for a transfer: the player stops, and every later command waits
    /// for the server's answer.
    pub(super) fn start(
        offer: zoning::ZoneOffer,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        // The program flushes the movement history before its zone-change
        // request, whatever the records' age (0x4ab056).
        let allowed = !*world.validated;
        world.body.flush_history(out.now, allowed, out)?;
        noted(
            out,
            &Request::AnswerZoneOffer {
                zone_id: offer.zone_id,
                instance_id: offer.instance_id,
                position: offer.position,
                reason: offer.reason,
            },
            "the zone change",
        )?;
        world.transfer_offered(offer.clone(), out.now)?;
        out.log
            .send(ClientEvent::World(WorldEvent::ZoneTransfer(offer)))?;
        out.log
            .send(ClientEvent::World(motion::withdrawn(world.session_id())))?;
        out.status(ConnectionState::Zoning, world)
    }

    /// Keeps the zone's zone points, an unreadable table leaving none, and
    /// the player's bind point. True when the message was about them.
    fn note_points(&mut self, message: &Message) -> bool {
        match message {
            Message::ZonePoints(points) => self.points = points.clone(),
            Message::Bind(bind) => self.bind = Some(*bind),
            Message::Unreadable {
                part: Part::ZonePoints,
                ..
            } => self.points = zoning::ZonePoints::default(),
            _ => return false,
        }
        true
    }

    fn publish_points(&self, world: &World, out: &mut Out<'_, '_>) -> Result<()> {
        out.log
            .send(ClientEvent::World(WorldEvent::ZoningAnswer(Admitted {
                session_id: world.session_id(),
                event: ZoningAnswer::LineZones {
                    zones: self.points.zones(),
                    pads: if world.pad_boundaries().is_some() {
                        self.points.pads(*world.zone)
                    } else {
                        zoning::PadLines::default()
                    },
                },
            })))
    }

    /// Takes the server's offer to move the player, within the zone or out
    /// of it.
    fn offered(offer: &zoning::ZoneOffer, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        // Keep the first request and its deadline. In particular, Quarm can
        // offer a move home while our own bind request awaits its answer.
        // This is a session policy. A bind that also reported a death has
        // already delivered that news before we consider the move here.
        if world.lifecycle.pending().is_some() {
            return out
                .log
                .skipped("a second move while waiting for the zone answer");
        }
        // A server zone command forgets the boat before anything else
        // (Titanium 0x456110; read R36 B), and so does the move home after
        // death (0x4564ba). The server places the player now, so an arrival
        // aboard is no longer awaited either.
        world.server_places_player();
        let offer = offer.clone();
        if let Some(position) = offer.local_position(*world.zone) {
            // The explicit movement instruction supplies its own absolute
            // landing. Preserve-value sentinels belong to zone-point routes.
            return relocate(position, world, out.now);
        }
        Self::start(offer, world, out)
    }

    /// Takes the server's answer to a transfer request: the player departs
    /// for the world server, or stays, perhaps back where they were.
    fn answered(
        &self,
        answer: &zoning::ZoneAnswer,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let pending = world
            .lifecycle
            .pending()
            .context("zone approval without a pending server offer")?;
        let heading = world
            .body
            .position()
            .map_or(0.0, |position| position.heading);
        let mut answer = answer.clone();
        if pending.to_bind
            && pending.solicited
            && answer.success == 1
            && (pending.zone_id, pending.instance_id) == *world.zone
            && self.same_zone_bind_reply == Some(answer.zone_id)
            && answer.instance_id == pending.instance_id
        {
            // The documented profile's stand-in names the zone asked for.
            answer.zone_id = pending.zone_id;
        }
        let reply = zoning::reply(&answer, &self.character, pending, *world.zone, heading)?;
        if reply == zoning::ZoneReply::Approved {
            let save = save_on_leaving(&pending.clone(), world, out.now);
            // The server may have picked the instance, or for a bind the zone.
            let to = (answer.zone_id, answer.instance_id);
            world.lifecycle.write(&OWNER).finish(Some(to), out.now)?;
            if let Some(save) = save {
                noted(out, &Request::SaveOnZone(save), "the save before leaving")?;
            }
            noted(out, &Request::Depart, "the departure")?;
            out.log
                .send(ClientEvent::Progress(ConnectionStage::ConnectingWorld))?;
            return Ok(());
        }
        // The player stays, so movement resumes before anyone hears of the
        // rewind or the refusal: a calibration sent in answer postdates it.
        let from_wait = world.carried_from == super::riders::CarriedFrom::Wait;
        world.transfer_refused(out.now)?;
        let reason = match &reply {
            zoning::ZoneReply::Denied(reason) => *reason,
            zoning::ZoneReply::Rewind(_) => zoning::ZoneRejection::Cancelled,
            zoning::ZoneReply::Approved => unreachable!("approved transfer returned above"),
        };
        let alive = !world.lifecycle.is_dead();
        if let zoning::ZoneReply::Rewind(position) = reply {
            world.correct_own(position, out.now)?;
            out.log.send(ClientEvent::World(WorldEvent::Position {
                spawn_id: world.player.as_ref().map_or(0, |player| player.spawn_id),
                position,
                velocity: [0.0; 3],
                forward: 0.0,
                turn: 0.0,
            }))?;
        }
        out.log
            .send(ClientEvent::World(WorldEvent::ZoningAnswer(Admitted {
                session_id: world.session_id(),
                event: ZoningAnswer::TransferRejected { reason },
            })))?;
        if alive {
            out.status(ConnectionState::Connected, world)?;
        }
        if from_wait {
            // A refused zone request clears the link and the name and
            // stands the player at the safe point (0x496d00; read R36b §7):
            // the rider carried on from the arrival wait has no boat here.
            super::riders::Riders::safe_point(world, out)?;
        }
        Ok(())
    }
}

/// The save before leaving, as Titanium makes it at the accept (0x4ab056,
/// 0x4976bf; reads R36 §2, R36b §1), or None when the program sends none.
///
/// - A transfer that began from the arrival wait sends no save and keeps
///   the vehicle: the boat was never found here.
/// - A boat transfer (reason 2), while the session still finds the boat by
///   its name, saves the player's place in the boat's frame and the name.
/// - Any other transfer forgets the vehicle and saves where the accepted
///   request goes, its heading resolved as the request resolved it (999
///   keeping the player's): the program fills every save from the profile
///   (R49-36b), and that the profile then holds the request's place and
///   heading is capture-derived (every recorded official save holds them).
fn save_on_leaving(
    pending: &zoning::ZoneOffer,
    world: &mut World,
    now: Instant,
) -> Option<zoning::Save> {
    let reason = pending.reason;
    if world.carried_from.take() == super::riders::CarriedFrom::Wait {
        return None;
    }
    let position = world.body.position();
    let aboard = (reason == riders::ZONE_REASON)
        .then(|| world.vehicle.clone())
        .flatten()
        .and_then(|name| {
            let id = riders::find(
                &name,
                world
                    .spawns
                    .all()
                    .map(|spawn| (spawn.spawn_id, spawn.name.as_str())),
            )?;
            let report = world.carriers.latest(id)?;
            let pose = world.carriers.pose(report.sample(), now)?;
            Some((name, carrier_local(pose, position?)))
        });
    let save = if let Some((name, local)) = aboard {
        zoning::Save {
            position: Some(local),
            vehicle: Some(name),
        }
    } else {
        world.forget_vehicle();
        zoning::Save {
            position: Some(pending.position),
            vehicle: None,
        }
    };
    // The record's third field keeps the z this save carries (read
    // R49-22f, 6.613).
    world
        .riding
        .saved(save.position.map_or(0.0, |position| position.z));
    Some(save)
}

/// Sends a request and says so: zoning's few packets are worth reading back
/// in the session's diagnostics. They answer the server's own steps of a
/// zone change, so one the generation cannot carry ends the session.
fn noted(out: &mut Out<'_, '_>, request: &Request, what: &str) -> Result<()> {
    let packet = out.encode(request).map_err(|refused| refused.to_error())?;
    out.send(&packet)?;
    out.log.diagnostic(format!(
        "Zoning: sent {what} (0x{:04x}, {} bytes)",
        packet.opcode,
        packet.body.len()
    ))
}

/// Moves the player within the zone, as the server asked.
fn relocate(position: Position, world: &mut World, now: Instant) -> Result<()> {
    ensure!(
        !world.lifecycle.blocks_motion(),
        "same-zone relocation conflicts with death or transfer"
    );
    let (spawn_id, _) = world.player_at().context("relocation before admission")?;
    world.correct_own(position, now)?;
    // The motion feature hears it next and keeps a grant in force (read
    // R18, the same-zone warp 0x48aaa6); the host hears it after.
    world.happened(Message::Event(WorldEvent::SameZoneRelocated(
        zoning::SameZoneRelocation {
            session_id: world.session_id(),
            spawn_id,
            position,
        },
    )));
    Ok(())
}

impl Feature for Transfers {
    #[cfg(test)]
    fn kept_rules(&self) -> Vec<(&'static str, String)> {
        vec![
            (
                "same_zone_bind_reply",
                format!("{:?}", self.same_zone_bind_reply),
            ),
            (
                "bind_offer_means_death",
                self.bind_offer_means_death.to_string(),
            ),
        ]
    }

    fn capabilities(&self) -> Vec<crate::world::Capability> {
        use crate::world::Capability;
        vec![Capability::Zoning]
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(
            command,
            ClientCommand::Zoning(Stamped {
                command: ZoningCommand::CrossLine { .. }
                    | ZoningCommand::FinishLocalPad { .. }
                    | ZoningCommand::CheckUnderworld,
                ..
            })
        )
    }

    /// Crosses the zone line the client found the player on.
    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        if let ClientCommand::Zoning(Stamped {
            stamp,
            command: ZoningCommand::CheckUnderworld,
        }) = command
        {
            return underworld::check(&self.points, *stamp, world, out);
        }
        if let ClientCommand::Zoning(Stamped {
            stamp: Stamp {
                session_id,
                created,
            },
            command: ZoningCommand::FinishLocalPad { revision, step },
        }) = command
        {
            Refused::unless(
                world.ready() && !world.lifecycle.blocks_motion(),
                "pad completion outside active admission",
            )?;
            let completed = world
                .finish_pad(*session_id, *revision, *step, *created, out.now)
                .map_err(Refused::by_rule)?;
            world.happened(Message::Event(WorldEvent::LocalPadCompleted(completed)));
            return Ok(());
        }
        let ClientCommand::Zoning(Stamped {
            stamp: Stamp {
                session_id,
                created,
            },
            command: ZoningCommand::CrossLine { .. },
        }) = command
        else {
            return Ok(());
        };
        match self.zone_line(command, world, out.now) {
            Ok(route) => Self::cross(route, *created, world, out)?,
            Err(refused) => {
                out.log
                    .send(ClientEvent::World(WorldEvent::ZoningAnswer(Admitted {
                        session_id: *session_id,
                        event: ZoningAnswer::LineRejected {
                            reason: refused.reason().to_owned(),
                        },
                    })))?;
            }
        }
        Ok(())
    }

    fn hears(&self, message: &Message, world: &World) -> bool {
        match message {
            Message::ZonePoints(_) | Message::Bind(_) => true,
            Message::ZoneOffer(_)
            | Message::ZoneAnswer(_)
            | Message::Handoff(_)
            | Message::LoggedOut => world.ready(),
            _ => false,
        }
    }

    /// The zone points arrive while the zone admits the player; the server
    /// moves no one before then.
    fn admit(&mut self, message: &Message, _world: &mut World, _now: Instant) -> Result<()> {
        if !self.note_points(message) && matches!(message, Message::Handoff(_)) {
            bail!("zone handoff without a pending transfer");
        }
        Ok(())
    }

    fn admitted(&mut self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        self.publish_points(world, out)
    }

    /// The zone's zone points, the server's offers and answer, and the next
    /// zone's address.
    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if self.note_points(message) {
            if matches!(
                message,
                Message::ZonePoints(_)
                    | Message::Unreadable {
                        part: Part::ZonePoints,
                        ..
                    }
            ) {
                self.publish_points(world, out)?;
            }
            return Ok(());
        }
        match message {
            Message::ZoneOffer(_) if world.lifecycle.departing() => {
                out.log.dropped("a zone offer while the player departs")
            }
            Message::ZoneOffer(offer)
                if self.bind_offer_means_death && offer.to_bind && !world.lifecycle.is_dead() =>
            {
                // Quarm's only outgoing GMGoto is ZoneToBindPoint (Death
                // Only); forced non-death binds use RequestClientZoneChange.
                // Let every owner and the host hear this knowledge before the
                // transfer, without manufacturing a Death/corpse packet.
                world.happened(Message::Event(WorldEvent::ZoningAnswer(Admitted {
                    session_id: world.session_id(),
                    event: ZoningAnswer::DeathBind,
                })));
                world.happened(Message::ZoneOffer(offer.clone()));
                Ok(())
            }
            Message::ZoneOffer(offer) => Self::offered(offer, world, out),
            Message::Unreadable {
                part: Part::ZoneOffer | Part::ZoneAnswer,
                error,
            } => bail!("{error}"),
            // EQEmu answers a move to another zone twice, as the world's
            // reply reaches the zone twice (`zone/worldserver.cpp`), and
            // TAKP answers any repeat of the request again (`zone/zoning.cpp`
            // `Handle_OP_ZoneChange`); the player has already departed, so the
            // repeat holds nothing to use.
            Message::ZoneAnswer(_) if world.lifecycle.departing() => out
                .log
                .skipped("the zone's answer again while the player departs"),
            Message::ZoneAnswer(answer) => self.answered(answer, world, out),
            // The zone's answer to the player's departure.
            Message::LoggedOut if world.lifecycle.departing() => {
                world.end(ZoneExit::World);
                out.log
                    .diagnostic("Zoning: the zone answered the departure".into())
            }
            Message::Event(WorldEvent::ZoningAnswer(Admitted {
                session_id,
                event: ZoningAnswer::DeathBind,
            })) if *session_id == world.session_id() => {
                world.died();
                // The queued bind offer owns the destination; do not also
                // start a cached-profile bind request on the next tick.
                self.going_home = None;
                Ok(())
            }
            Message::Event(WorldEvent::Death(death)) if world.is_player(death.spawn_id) => {
                let already = world.lifecycle.is_dead();
                world.died();
                match self.home {
                    // A second word of the same death, such as the server's
                    // after the client's own report, changes nothing.
                    Home::Asked if already => Ok(()),
                    Home::Asked => {
                        self.going_home = Some(out.now + DEATH_PAUSE);
                        out.log.diagnostic(
                            "Own character died; asking for the bind point after the death pause"
                                .into(),
                        )
                    }
                    Home::Offered => out
                        .log
                        .diagnostic("Own character died; waiting for the server bind offer".into()),
                }
            }
            Message::Handoff(address) => {
                ensure!(
                    world.lifecycle.pending().is_some(),
                    "zone handoff without a pending transfer"
                );
                out.log
                    .send(ClientEvent::Progress(ConnectionStage::ConnectingZone))?;
                world.end(ZoneExit::Direct(address.clone()));
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Gives up on a transfer the server never answered, goes on to the
    /// world server once a departure has waited long enough, and asks a dead
    /// player's way home once the death pause is over and no transfer is
    /// under way.
    fn tick(&mut self, now: Instant, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        ensure!(
            !world.lifecycle.expired(now),
            "zone transfer approval timed out"
        );
        if world.lifecycle.departed(now, DEPARTURE) {
            world.end(ZoneExit::World);
            return out
                .log
                .diagnostic("Zoning: the zone did not answer the departure".into());
        }
        let due = self.going_home.is_some_and(|at| now >= at);
        if due && world.lifecycle.is_dead() && world.lifecycle.pending().is_none() {
            self.going_home = None;
            return match self.bind {
                Some(bind) => Self::start(bind.offer(), world, out),
                None => out.log.diagnostic(
                    "Own character died, and the zone never said where its bind point is".into(),
                ),
            };
        }
        Ok(())
    }

    /// A zone closing the connection on the departing player lets them go.
    fn connection_ended(&mut self, world: &mut World) {
        if world.lifecycle.departing() {
            world.end(ZoneExit::World);
        }
    }
}

#[cfg(test)]
#[path = "transfers/points_tests.rs"]
mod points_tests;

#[cfg(test)]
mod tests;
