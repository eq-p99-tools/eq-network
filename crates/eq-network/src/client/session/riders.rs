//! Titanium's riding wire, as the program speaks it (reads R36, R36b):
//!
//! - Once a second it names the boat underfoot: the first linked tick sends
//!   `OP_BoardBoat` with the boat's raw name, two unlinked ticks in a row
//!   forget the name and send `OP_LeaveBoat` (0x422198). Whether the last
//!   word was a boarding is kept across zones, as the program's global is.
//! - The server's 0x0b71 naming the saved vehicle zones the player with the
//!   boat, with reason 2 (0x45c277). The save before leaving then carries
//!   the player's place in the boat's frame and its name (0x4976bf, in
//!   [`super::transfers`]).
//! - At arrival the received profile names the vehicle. When a spawn of
//!   that name was already in at the profile, the host stands the player
//!   on it and the session checks the placement against the profile's
//!   position in the boat's frame. Otherwise the session sends 0x3710 and
//!   holds the player until the server's 0x0b71 carries them on, or 60 s
//!   pass and they go to the zone's safe point (0x4aba14, 0x4a8afa,
//!   0x43d7c5).
//!
//! No rule here tests a race or a server: every carrier the floor sweep
//! links counts (R36 E), and the wire is the Titanium program's.
//!
//! The Mac-era program names the boat in its frame routine instead (TAKP
//! 0x4c131d, read 9a; 6.618): `OP_BoardBoat` (the program's 0x41bb, 0xbb41
//! in this crate's order) reliable on the first frame aboard, and an empty
//! `OP_LeaveBoat` (0x41bc, 0xbc41 here) unreliable after two frames off.
//! That cadence is built for [`Riders::for_generation`].
//!
//! Its arrival (TAKP 0x53df6e lines 49-74, read 9c; 6.641) finds the
//! profile's boat by name and stands the player at the profile's position,
//! linked to the boat. Both Mac servers write that position as a world
//! point: a zone line's target, the safe point or the boat's own place
//! (TAKP 44afcbf and Quarm fc75fcf `SendToBoat` and zoning;
//! source-derived). The host is asked to place the player once, with no
//! second try. With the boat not in, the program sends nothing and waits,
//! looking again; the session looks on each tick, and after 60 s uses the
//! zone's safe point (inferred from Titanium, Q-M2). There is no carry-on
//! transfer: a Mac rider crosses the zone line standing on the deck. No
//! Mac-era server type offers riding until an attended first ride.
use super::{
    feature::{Feature, Handled, Out, World},
    transfers::Transfers,
    ClientCommand, ClientEvent,
};
use anyhow::{Context, Result};
use eq_network_game::{
    boats::riders::{self, Arrival},
    message::Message,
    movement::{carrier_local, carrier_world, CarrierSample},
    request::Request,
    world::{Capability, Position, WorldEvent},
    zoning::ZoneOffer,
    GameDialect,
};
use eq_network_game::{boats::BoatAnswer, stamp::Admitted};
use eq_network_game::{stamp::Stamp, stamp::Stamped, zoning::ZoningCommand};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};

/// What lets this feature, and no other, write its part of the shared world.
pub(super) struct Owner(());

/// This feature's token for [`super::feature::Owned::write`].
const OWNER: Owner = Owner(());

/// The character tick that names the boat underfoot (0x422198).
const TICK: Duration = Duration::from_secs(1);
/// Unlinked ticks in a row before the boat is forgotten; on the Mac era,
/// unlinked frames (0x4c131d's counter past 1).
const UNLINKED_TICKS: u8 = 2;
/// How long the program waits for the server to carry the player on
/// (0x4a8afa); the session holds a placement aboard no longer.
const WAIT: Duration = Duration::from_secs(60);
/// The Titanium program's second try, in the boat's frame (0x4aba14). The
/// Mac-era program has none read (9c), so the Mac era places once.
const RETRY: [f32; 3] = [0.0, 0.0, 25.0];
/// The program sweeps for the floor from one unit above the restored point.
const SWEEP_LIFT: f32 = 1.0;
/// The lower endpoint of Titanium's ordinary arrival floor sweep
/// (eqgame.exe 0x4abc5e / 0x4abd06 -> 0x48a231).
const SWEEP_END: f32 = -32767.0;
/// [I] Keep the existing bounded policy for generations whose arrival
/// floor query has not been verified by this read.
const LEGACY_SWEEP_DROP: f32 = 30.0;
/// How far across the placement may differ from the restored point, and its
/// heading from the restored heading: float rounding only.
const SAME_PLACE: f32 = 0.05;
const SAME_HEADING: f32 = 0.5;

/// Where the program restores a rider in the boat's frame from a received
/// profile (0x4ba21e-0x4ba25d; read R36c). Its loader stores the profile's
/// three coordinates into the record's first, second and first fields
/// again, and the heading into the fourth, so the first field keeps the
/// profile's third coordinate and the third field keeps the z of the last
/// save (zero when this session sent none; read R49-22f, 6.613). Which of this client's axes the
/// record's first two fields are follows the zone request's order
/// (inferred, 6.478).
fn restored(profile: Position, saved_z: Option<f32>) -> Position {
    Position {
        x: profile.y,
        y: profile.z,
        z: saved_z.unwrap_or(0.0),
        heading: profile.heading,
    }
}

/// An arrival aboard that holds the player's movement.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Pending {
    /// The vehicle is here; the host's placement on it is awaited.
    Aboard {
        /// The report the name found.
        sample: CarrierSample,
        /// The profile's position, in the boat's frame.
        local: Position,
        /// When the session stops waiting for the host and uses the safe
        /// point. The program places at once; this bounds a host that
        /// never answers (inferred, 6.478).
        until: Instant,
    },
    /// The vehicle is missing; the server's transfer is awaited.
    Waiting {
        /// When the program gives up and uses the safe point.
        until: Instant,
    },
}

/// What other features ask of the riding state. Outside this feature it
/// changes only here, and in the shared interface's refused transfer.
impl World {
    /// Forgets the vehicle. The z the last save carried stays: only the
    /// next save writes it (read R49-22f).
    pub(super) fn forget_vehicle(&mut self) {
        *self.vehicle.write(&OWNER) = None;
    }

    /// The server places the player itself, by a zone command or the move
    /// home after death: the boat is forgotten before anything else
    /// (Titanium 0x456110; read R36 B; 0x4564ba), and no arrival aboard is
    /// awaited any longer.
    pub(super) fn server_places_player(&mut self) {
        self.forget_vehicle();
        *self.arrival.write(&OWNER) = None;
        *self.carried_from.write(&OWNER) = CarriedFrom::Elsewhere;
    }
}

impl super::feature::Owned<CarriedFrom, Owner> {
    /// Where the transfer under way began, taken for the save before
    /// leaving: the next transfer begins elsewhere unless the wait says so.
    pub(super) fn take(&mut self) -> CarriedFrom {
        std::mem::take(self.write(&OWNER))
    }
}

/// Where a transfer under way began, for the save before leaving.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum CarriedFrom {
    /// Anywhere but the arrival wait: the save is made.
    #[default]
    Elsewhere,
    /// The arrival wait: the program sends no save and keeps the vehicle
    /// (0x4976bf skips while [0x924676] is set; read R36 §2).
    Wait,
}

/// What the riding wire keeps across a character's zones, as the
/// program's globals do.
#[derive(Debug, Default)]
pub(in crate::client) struct Riding {
    /// Whether the last boat word sent was `OP_BoardBoat`.
    aboard: AtomicBool,
    /// The z the last save this session sent carried: the record's third
    /// field. The program's profile loader never writes it (0x4ba21e; read
    /// R36c), and every save writes it with the z it sends, the boat-frame
    /// z aboard and the world z otherwise (0x4976bf, 0x4a1350; read
    /// R49-22f). Leaving the boat doesn't clear it, nor does a profile.
    ///
    /// Departures, labelled (6.613): this session sends no leave-game save
    /// before a camp or `/q` (6.614) and no periodic save (6.615), so the
    /// field follows the zone request's saves alone; resurrection's write
    /// of the first coordinate into it (0x4564ba) is not copied; and the
    /// field is kept per session, not across a new login in one process.
    saved_z: Mutex<Option<f32>>,
}

impl Riding {
    /// Notes the z a save carried.
    pub(super) fn saved(&self, z: f32) {
        if let Ok(mut saved) = self.saved_z.lock() {
            *saved = Some(z);
        }
    }

    /// The z the last save this session sent carried, if it sent one.
    pub(super) fn saved_z(&self) -> Option<f32> {
        self.saved_z.lock().ok().and_then(|saved| *saved)
    }
}

/// The riding wire's state in one zone session.
pub(super) struct Riders {
    /// Whose program's boarding cadence the session keeps.
    dialect: GameDialect,
    /// When the next character tick runs.
    next_tick: Option<Instant>,
    /// Unlinked ticks in a row.
    unlinked: u8,
    /// The vehicle the profile named, until the admission.
    profiled: Option<String>,
    /// The spawn the profile's vehicle found among the spawns in at the
    /// profile, as the program's one lookup does (R36b §6).
    found: Option<u16>,
}

/// The tests' own: the riding wire the Titanium program keeps.
#[cfg(test)]
impl Default for Riders {
    fn default() -> Self {
        Self::for_generation(GameDialect::Titanium)
    }
}

impl Riders {
    fn waits_for_tick(&self, now: Instant, next: Instant) -> bool {
        // eqgame.exe 0x42313f-0x423145 waits at equality.
        match self.dialect {
            GameDialect::Titanium => now <= next,
            GameDialect::EqMac | GameDialect::Rof2 => now < next,
        }
    }

    /// The riding wire as `dialect`'s program keeps it.
    pub(super) fn for_generation(dialect: GameDialect) -> Self {
        Self {
            dialect,
            next_tick: None,
            unlinked: 0,
            profiled: None,
            found: None,
        }
    }

    fn publish(arrival: Arrival, world: &World, out: &mut Out<'_, '_>) -> Result<()> {
        out.log
            .send(ClientEvent::World(WorldEvent::BoatAnswer(Admitted {
                session_id: world.session_id(),
                event: BoatAnswer::Arrival { arrival },
            })))
    }

    /// Stands the player where the session decided and tells the host.
    fn place(position: Position, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        world.correct_own(position, out.now)?;
        out.log.send(ClientEvent::World(WorldEvent::Position {
            spawn_id: world.player.as_ref().map_or(0, |player| player.spawn_id),
            position,
            velocity: [0.0; 3],
            forward: 0.0,
            turn: 0.0,
        }))
    }

    /// The program's safe point: the vehicle forgotten, the player at the
    /// zone's safe point, nothing sent (0x43d7c5).
    pub(super) fn safe_point(world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        *world.arrival.write(&OWNER) = None;
        world.forget_vehicle();
        let position = world
            .safe_point
            .or_else(|| world.body.position())
            .context("arrival without a safe point or a position")?;
        Self::place(position, world, out)?;
        Self::publish(Arrival::SafePoint { position }, world, out)
    }

    /// Whether `position` is where the host's floor sweep could stand the
    /// player from the restored point `from`: the same place across and
    /// heading, no higher than the probe start and no lower than its floor
    /// endpoint. The host remains responsible for observing the named deck;
    /// this does not supply collision or movement authority.
    fn swept_from(dialect: GameDialect, from: Position, position: Position) -> bool {
        let finite = |point: Position| {
            [point.x, point.y, point.z, point.heading]
                .iter()
                .all(|value| value.is_finite())
        };
        if !finite(from) || !finite(position) {
            return false;
        }
        let minimum = match dialect {
            GameDialect::Titanium => SWEEP_END,
            GameDialect::EqMac | GameDialect::Rof2 => from.z - LEGACY_SWEEP_DROP,
        };
        let turn = (position.heading - from.heading).rem_euclid(512.0);
        (position.x - from.x).abs() <= SAME_PLACE
            && (position.y - from.y).abs() <= SAME_PLACE
            && position.z <= from.z + SWEEP_LIFT
            && position.z >= minimum
            && turn.min(512.0 - turn) <= SAME_HEADING
    }

    fn placed(
        dialect: GameDialect,
        position: Option<Position>,
        created: Instant,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let Some(Pending::Aboard { sample, local, .. }) = world.arrival.clone() else {
            return out
                .log
                .diagnostic("Refused an arrival placement: no boat is awaiting one".into());
        };
        let Some(position) = position else {
            // No floor or no link at either try: the safe point.
            return Self::safe_point(world, out);
        };
        let retries = match dialect {
            GameDialect::Titanium | GameDialect::Rof2 => true,
            GameDialect::EqMac => false,
        };
        let restored = world.carriers.pose(sample, created).map(|pose| {
            let retry = Position {
                x: RETRY[0],
                y: RETRY[1],
                z: RETRY[2],
                heading: local.heading,
            };
            (carrier_world(pose, local), carrier_world(pose, retry))
        });
        if restored.is_some_and(|(first, retry)| {
            Self::swept_from(dialect, first, position)
                || retries && Self::swept_from(dialect, retry, position)
        }) {
            *world.arrival.write(&OWNER) = None;
            Self::place(position, world, out)?;
            return Self::publish(Arrival::Placed { position }, world, out);
        }
        out.log.diagnostic(
            "Refused an arrival placement away from the boat's restored point; \
             using the safe point"
                .into(),
        )?;
        Self::safe_point(world, out)
    }

    /// At admission: the profile's vehicle found, or asked for.
    fn arrive(&mut self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        *world.vehicle.write(&OWNER) = self.profiled.take();
        let Some(name) = world.vehicle.clone() else {
            return Ok(());
        };
        let found = self
            .found
            .take()
            .and_then(|id| world.carriers.latest(id))
            .map(eq_network_game::movement::CarrierReport::sample);
        if let Some(sample) = found {
            return self.hold_aboard(name, sample, world, out);
        }
        match self.dialect {
            GameDialect::Titanium | GameDialect::Rof2 => {
                out.request_or_end(&Request::VehicleMissing(name.clone()))?;
            }
            // The Mac-era program sends nothing and waits (0x53df6e state
            // 5; read 9c).
            GameDialect::EqMac => {}
        }
        *world.arrival.write(&OWNER) = Some(Pending::Waiting {
            until: out.now + WAIT,
        });
        Self::publish(Arrival::Waiting { name }, world, out)
    }

    /// The profile's boat is here: hold the player for one placement on it,
    /// at the profile's position in the boat's frame.
    fn hold_aboard(
        &self,
        name: String,
        sample: CarrierSample,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let profile = world
            .body
            .position()
            .context("arrival aboard without a profile position")?;
        let local = match self.dialect {
            GameDialect::Titanium | GameDialect::Rof2 => restored(profile, world.riding.saved_z()),
            // The servers' world point, in the boat's frame as it stands
            // now (source-derived, 6.641).
            GameDialect::EqMac => {
                let pose = world
                    .carriers
                    .pose(sample, out.now)
                    .context("arrival aboard a boat with no pose")?;
                carrier_local(pose, profile)
            }
        };
        *world.arrival.write(&OWNER) = Some(Pending::Aboard {
            sample,
            local,
            until: out.now + WAIT,
        });
        Self::publish(
            Arrival::Aboard {
                name,
                sample,
                profile,
                local,
            },
            world,
            out,
        )
    }

    /// The Mac-era wait looks for the boat again (0x53df6e state 5; read
    /// 9c), here once a tick; its own pace is unread (inferred, 6.641).
    fn look_again(&self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        let Some(name) = world.vehicle.clone() else {
            return Ok(());
        };
        let found = riders::find(
            &name,
            world
                .spawns
                .all()
                .map(|spawn| (spawn.spawn_id, spawn.name.as_str())),
        )
        .and_then(|id| world.carriers.latest(id))
        .map(eq_network_game::movement::CarrierReport::sample);
        match found {
            Some(sample) => self.hold_aboard(name, sample, world, out),
            None => Ok(()),
        }
    }

    /// The server's word that a boat carries its riders on.
    fn carried(
        transfer: &riders::Transfer,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let names = world
            .vehicle
            .as_deref()
            .is_some_and(|saved| transfer.names(saved));
        if !names || !world.ready() || world.lifecycle.blocks_motion() {
            // Another boat, or no boat saved: the program does nothing.
            return out
                .log
                .dropped("a vehicle's transfer the player is not riding into");
        }
        let Ok(zone_id) = u16::try_from(transfer.zone_id) else {
            return out
                .log
                .dropped("a vehicle's transfer to a zone no zone id can name");
        };
        let from_wait = matches!(*world.arrival, Some(Pending::Waiting { .. }));
        // The program passes the profile's last saved position; this
        // session passes the accepted one (inferred, 6.478). The save after
        // the approval carries the place in the boat's frame.
        let position = world
            .body
            .position()
            .context("vehicle transfer without a position")?;
        *world.arrival.write(&OWNER) = None;
        Transfers::start(
            ZoneOffer {
                zone_id,
                instance_id: 0,
                position,
                reason: riders::ZONE_REASON,
                to_bind: false,
                solicited: true,
            },
            world,
            out,
        )?;
        // Carried on from the wait, the program sends no save at the
        // approval and keeps the name (0x4976bf; R36 §2).
        if from_wait {
            *world.carried_from.write(&OWNER) = CarriedFrom::Wait;
        }
        Ok(())
    }

    /// The name of the boat the last accepted sample stands on.
    fn boat_underfoot(world: &World) -> Option<String> {
        world
            .body
            .carrier_support()
            .and_then(|sample| world.spawns.get(sample.spawn_id))
            .map(|spawn| spawn.name.clone())
            .filter(|name| !name.is_empty())
    }

    /// The Mac-era frame's check (TAKP 0x4c131d, read 9a; 6.618): the
    /// first time the player stands on a boat it sends `OP_BoardBoat`,
    /// reliable; once two frames in a row have had no boat underfoot, an
    /// empty `OP_LeaveBoat`, unreliable. The session sees the host's link
    /// once per accepted sample, so samples stand in for the program's
    /// frames (inferred, 6.618): two samples, at least 100 ms apart, is the
    /// slower side.
    fn check_the_frame(world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        if let Some(name) = Self::boat_underfoot(world) {
            *world.vehicle.write(&OWNER) = Some(name.clone());
            if !world.riding.aboard.swap(true, Ordering::Relaxed) {
                out.request_or_end(&Request::BoardBoat(name))?;
            }
        } else if world.body.unlinked_samples() >= UNLINKED_TICKS {
            world.forget_vehicle();
            if world.riding.aboard.swap(false, Ordering::Relaxed) {
                out.request_unreliable_or_end(&Request::LeaveBoat)?;
            }
        }
        Ok(())
    }

    /// The character tick: name the boat underfoot, or forget it.
    fn name_the_boat(&mut self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        let boat = Self::boat_underfoot(world);
        if let Some(name) = boat {
            self.unlinked = 0;
            *world.vehicle.write(&OWNER) = Some(name.clone());
            if !world.riding.aboard.swap(true, Ordering::Relaxed) {
                out.request_or_end(&Request::BoardBoat(name))?;
            }
            return Ok(());
        }
        self.unlinked = self.unlinked.saturating_add(1);
        if self.unlinked >= UNLINKED_TICKS {
            world.forget_vehicle();
            if world.riding.aboard.swap(false, Ordering::Relaxed) {
                out.request_or_end(&Request::LeaveBoat)?;
            }
        }
        Ok(())
    }
}

impl Feature for Riders {
    fn capabilities(&self) -> Vec<Capability> {
        vec![Capability::BoatRiding]
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(
            command,
            ClientCommand::Zoning(Stamped {
                command: ZoningCommand::Arrival { .. },
                ..
            })
        )
    }

    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        let ClientCommand::Zoning(Stamped {
            stamp: Stamp { created, .. },
            command: ZoningCommand::Arrival { position, .. },
        }) = command
        else {
            return Ok(());
        };
        Ok(Self::placed(self.dialect, *position, *created, world, out)?)
    }

    fn hears(&self, message: &Message, world: &World) -> bool {
        match message {
            Message::VehicleName(_) => !world.ready(),
            Message::VehicleTransfer(_) => world.ready(),
            _ => false,
        }
    }

    fn admit(&mut self, message: &Message, world: &mut World, _now: Instant) -> Result<()> {
        if let Message::VehicleName(name) = message {
            self.found = name.as_deref().and_then(|name| {
                riders::find(
                    name,
                    world
                        .spawns
                        .all()
                        .map(|spawn| (spawn.spawn_id, spawn.name.as_str())),
                )
            });
            self.profiled.clone_from(name);
        }
        Ok(())
    }

    fn admitted(&mut self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        // [I] The native character clock phase at admission is not established.
        self.next_tick = Some(out.now + TICK);
        self.arrive(world, out)
    }

    fn tick(&mut self, now: Instant, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        let expired = match *world.arrival {
            // eqgame.exe 0x4a8b78 gives up only once more than 60,000 ms
            // have passed. [I] Other generations keep the existing bound.
            Some(Pending::Waiting { until }) => match self.dialect {
                GameDialect::Titanium => now > until,
                GameDialect::EqMac | GameDialect::Rof2 => now >= until,
            },
            // This bound on an unanswering host is the session's own.
            Some(Pending::Aboard { until, .. }) => now >= until,
            None => false,
        };
        if expired {
            return Self::safe_point(world, out);
        }
        let looks_again = match self.dialect {
            GameDialect::Titanium | GameDialect::Rof2 => false,
            GameDialect::EqMac => true,
        };
        if looks_again && matches!(*world.arrival, Some(Pending::Waiting { .. })) {
            return self.look_again(world, out);
        }
        // No frames run while the arrival is held, nor in a transfer.
        if world.arrival.is_some() || !world.ready() || world.lifecycle.blocks_motion() {
            return Ok(());
        }
        match self.dialect {
            GameDialect::Titanium | GameDialect::Rof2 => {}
            GameDialect::EqMac => return Self::check_the_frame(world, out),
        }
        match self.next_tick {
            Some(next) if self.waits_for_tick(now, next) => {
                return Ok(());
            }
            _ => self.next_tick = Some(now + TICK),
        }
        self.name_the_boat(world, out)
    }

    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        match message {
            Message::VehicleTransfer(transfer) => Self::carried(transfer, world, out),
            Message::Event(WorldEvent::Death(death)) if world.is_player(death.spawn_id) => {
                // Death forgets the boat and any arrival (0x4564ba).
                *world.arrival.write(&OWNER) = None;
                world.forget_vehicle();
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests;
