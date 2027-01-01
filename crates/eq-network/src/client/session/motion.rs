//! The player's movement: where the player is and how that reaches the server,
//! the host's moves, jumps, calibrations and changes of stance, and the
//! server's corrections.
use super::{
    actions,
    feature::{Feature, Handled, Out, Owned, Refused, World},
    ClientCommand, ClientEvent,
};
use anyhow::Result;
use eq_network_game::movement::{MotionCommand, StepCommand};
use eq_network_game::{
    appearance::AppearanceChange,
    command::{JumpPosture, Posture},
    inventory::MAX_CARRIED_WEIGHT,
    message::Message,
    movement::{
        DiagonalRates, GroundSampleResult, GroundState, MotionCalibration, MotionSession,
        MovementRequest, PositionPacket, SpeedInputAcceptance, SpeedInputState, SpeedInputs,
        SpeedState, Support, STATIONARY_HEARTBEAT,
    },
    request::Request,
    world::{PlayerState, Position, PostureState, WorldEvent},
};
use eq_network_game::{command::PostureCommand, stamp::Stamp, stamp::Stamped};
use eq_network_game::{movement::MotionAnswer, stamp::Admitted};
use std::time::{Duration, Instant};

/// What lets this feature, and no other, write its part of the shared world.
pub(super) struct Owner(());

/// This feature's token for [`super::feature::Owned::write`].
const OWNER: Owner = Owner(());

/// What other features ask of the player's movement. Outside this feature
/// the body changes only through these, each named for what it does; a
/// change that also moves the player's record or the lifecycle is one of
/// the shared interface's own.
impl Owned<Body, Owner> {
    /// Notes where the admission's profile or spawn left the player.
    pub(super) fn place(&mut self, position: Position) {
        self.write(&OWNER).place(position);
    }

    /// Notes the spawn ID the admission gave the player.
    pub(super) fn own(&mut self, spawn_id: u16) {
        self.write(&OWNER).own(spawn_id);
    }

    /// Replaces paced voluntary motion with its stationary stop, as a stun
    /// or a lying posture does; see [`Body::stop_voluntary`].
    pub(super) fn stop_voluntary(&mut self) {
        self.write(&OWNER).stop_voluntary();
    }

    /// Stops all position updates while the player lies unconscious.
    pub(super) fn suspend(&mut self) {
        self.write(&OWNER).suspend();
    }

    /// Lets a player who woke stand and move again.
    pub(super) fn resume(&mut self, now: Instant) {
        self.write(&OWNER).resume(now);
    }

    /// Sends the movement history before a zone change request, whatever
    /// its age; see [`Body::report_history`].
    ///
    /// # Errors
    /// Returns an error when the connection fails.
    pub(super) fn flush_history(
        &mut self,
        now: Instant,
        allowed: bool,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        self.write(&OWNER).report_history(now, allowed, true, out)
    }

    /// Repeats the player's position while a recording-only session runs
    /// no features; see [`Body::heartbeat`].
    ///
    /// # Errors
    /// Returns an error when the connection fails.
    pub(super) fn heartbeat(&mut self, now: Instant, out: &mut Out<'_, '_>) -> Result<()> {
        self.write(&OWNER).heartbeat(now, out)
    }
}

/// How the player's position reaches the server: the movement session once the
/// zone admits the player, or else a stationary heartbeat from where the
/// profile left them.
pub(super) struct Body {
    /// The player's movement, once admitted.
    motion: Option<MotionSession>,
    /// What the stationary heartbeat repeats: the player's spawn ID, its next
    /// sequence number and position.
    stationary: PositionPacket,
    /// Whether the server supplied a position that can still be repeated.
    stationary_known: bool,
    /// When the stationary heartbeat last went out.
    last_sent: Instant,
    /// Carrier named by the last accepted motion proposal, never a rejected one.
    carrier_support: Option<eq_network_game::movement::CarrierSample>,
    /// Accepted samples in a row, up to now, that named no carrier: the
    /// Mac-era program's frames off its vehicle (6.618).
    unlinked_samples: u8,
}

impl Default for Body {
    fn default() -> Self {
        Self {
            motion: None,
            carrier_support: None,
            unlinked_samples: 0,
            stationary: PositionPacket {
                spawn_id: 0,
                sequence: 0,
                position: Position::default(),
                delta: [0.0; 3],
                animation: 0,
                delta_heading: 0,
            },
            stationary_known: false,
            // In the past, so the first stationary heartbeat goes out at once.
            last_sent: Instant::now()
                .checked_sub(STATIONARY_HEARTBEAT)
                .unwrap_or_else(Instant::now),
        }
    }
}

impl Body {
    /// Notes where the profile left the player.
    pub(super) fn place(&mut self, position: Position) {
        self.carrier_support = None;
        self.stationary.position = position;
        self.stationary_known = true;
    }

    /// Notes the player's spawn ID.
    pub(super) fn own(&mut self, spawn_id: u16) {
        self.stationary.spawn_id = spawn_id;
    }

    /// Where the player is now, once they can move.
    pub(super) fn position(&self) -> Option<Position> {
        self.motion.as_ref().map(MotionSession::position)
    }

    /// The admitted movement owner's underworld report, if its accepted soles
    /// lie below the header threshold.
    pub(super) fn underworld_report(
        &self,
        lowest: f32,
        stand: f32,
    ) -> Result<eq_network_game::command::EncodedCommand> {
        self.motion
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("underworld check before motion admission"))?
            .titanium_underworld_report(lowest, stand)
    }

    /// The current accepted support, independent of a frontend's new floor claim.
    pub(super) const fn carrier_support(&self) -> Option<eq_network_game::movement::CarrierSample> {
        self.carrier_support
    }

    /// Records support only after the movement guard accepted its proposal.
    pub(super) fn record_carrier_support(
        &mut self,
        support: Option<eq_network_game::movement::CarrierSample>,
    ) {
        self.carrier_support = support;
        self.unlinked_samples = if support.is_some() {
            0
        } else {
            self.unlinked_samples.saturating_add(1)
        };
    }

    /// Accepted samples in a row, up to now, that named no carrier.
    pub(super) const fn unlinked_samples(&self) -> u8 {
        self.unlinked_samples
    }

    /// Previous accepted point for corroborating a current pad entrance.
    pub(super) fn pad_approach(&self, created: Instant) -> Option<Position> {
        self.motion.as_ref()?.pad_approach(created)
    }

    /// Submit a verified WLD pad entry through the ordinary Titanium codec,
    /// then keep the local player record and movement owner in step.
    pub(super) fn cross_pad(
        &mut self,
        player: &mut PlayerState,
        pad: eq_network_game::zoning::LocalPad,
        created: Instant,
        out: &mut Out<'_, '_>,
    ) -> Result<u64> {
        use anyhow::Context;
        let revision = self
            .motion
            .as_mut()
            .context("pad entry before movement admission")?
            .cross_pad(pad, created, out.now, |sample| {
                // Titanium's explicit entry report uses send mode 4 (0x48ab25–0x48ab37).
                out.request_or_end(&Request::Position(*sample))
            })?;
        player.position = pad.landing();
        self.place(player.position);
        Ok(revision)
    }

    /// Finish only the movement owner's current pad, then mirror its origin.
    pub(super) fn finish_pad(
        &mut self,
        player: &mut PlayerState,
        session_id: u64,
        revision: u64,
        step: eq_network_game::zoning::PadArrivalStep,
        created: Instant,
        now: Instant,
    ) -> Result<eq_network_game::zoning::LocalPadCompletion> {
        use anyhow::Context;
        let completed = self
            .motion
            .as_mut()
            .context("pad completion before movement admission")?
            .finish_pad(session_id, revision, step, created, now)?;
        player.position = completed.position;
        self.place(player.position);
        Ok(completed)
    }

    /// The existing movement owner's stop state; None means no such owner.
    pub(super) fn stop_pending(&self) -> Option<bool> {
        self.motion.as_ref().map(MotionSession::stop_pending)
    }

    /// The existing movement owner's pending travel, turns aside; None means
    /// no such owner.
    pub(super) fn travel_pending(&self) -> Option<bool> {
        self.motion.as_ref().map(MotionSession::travel_pending)
    }

    /// Classify only against the actual movement owner's committed state.
    pub(super) fn is_trailing_stop(&self, request: Stamped<&MovementRequest>) -> bool {
        self.motion
            .as_ref()
            .is_some_and(|motion| motion.is_trailing_stop(request))
    }

    /// Equality context from the current movement owner, never a host receipt.
    pub(super) fn stop_context(&self) -> Option<(u64, Instant)> {
        self.motion.as_ref().and_then(MotionSession::stop_context)
    }

    /// Whether the owner's normal submission accepted this trailing stop.
    pub(super) fn accepted_stop(&self, created: Instant) -> bool {
        self.motion
            .as_ref()
            .is_some_and(|motion| motion.accepted_stop(created))
    }

    /// Starts movement for the admitted player.
    #[cfg(test)]
    pub(super) fn admit(&mut self, motion: MotionSession) {
        self.carrier_support = None;
        self.motion = Some(motion);
    }

    /// The player's movement session, once admitted.
    #[cfg(test)]
    pub(super) fn motion_mut(&mut self) -> Option<&mut MotionSession> {
        self.motion.as_mut()
    }

    /// Stops all position updates, after death or while a transfer waits.
    pub(super) fn suspend(&mut self) {
        self.carrier_support = None;
        if let Some(motion) = self.motion.as_mut() {
            motion.suspend();
        }
    }

    /// The player's movement and posture departures, once admitted.
    pub(super) fn options(&self) -> Option<eq_network_game::movement::MovementOptions> {
        self.motion.as_ref().map(MotionSession::options)
    }

    /// Preserve physics and calibration while replacing paced voluntary
    /// motion with its normal stationary stop.
    pub(super) fn stop_voluntary(&mut self) {
        if let Some(motion) = self.motion.as_mut() {
            motion.stop_voluntary();
        }
    }

    /// Lets a player who stays after a refused transfer stand and move again.
    pub(super) fn resume(&mut self, now: Instant) {
        if let Some(motion) = self.motion.as_mut() {
            motion.resume_stationary(now);
        }
    }

    /// Puts the player where the server says they are, keeping the player's
    /// state, the movement session and the stationary heartbeat in step; an
    /// invalid position changes none of them.
    pub(super) fn correct(
        &mut self,
        player: &mut PlayerState,
        position: Position,
        now: Instant,
    ) -> Result<()> {
        let stationary = PositionPacket {
            spawn_id: player.spawn_id,
            position,
            ..self.stationary
        };
        stationary.check()?;
        if let Some(motion) = self.motion.as_mut() {
            motion.correct(position, now)?;
        }
        self.carrier_support = None;
        player.position = position;
        self.stationary = stationary;
        self.stationary_known = true;
        Ok(())
    }

    /// Sends the movement history report due at `now`, reliably, where this
    /// admission keeps one; `forced` is the flush before a zone change.
    /// Where `allowed` is false (the server's validation exchange was made,
    /// 6.369) the history is ended for the admission and nothing is sent.
    pub(super) fn report_history(
        &mut self,
        now: Instant,
        allowed: bool,
        forced: bool,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let Some(motion) = self.motion.as_mut() else {
            return Ok(());
        };
        if !allowed {
            motion.end_history();
            return Ok(());
        }
        motion.report_history(now, forced, |report| out.send(report))?;
        let dropped = motion.take_dropped_history();
        if dropped > 0 {
            out.log.diagnostic(format!(
                "Movement history dropped {dropped} records that could not be reported"
            ))?;
        }
        Ok(())
    }

    /// Repeats the player's position as the server expects: the movement
    /// session's own updates, or the stationary heartbeat without one.
    pub(super) fn heartbeat(&mut self, now: Instant, out: &mut Out<'_, '_>) -> Result<()> {
        if let Some(motion) = self.motion.as_mut() {
            motion.tick_sample(now, |sample| {
                out.request_unreliable_or_end(&Request::Position(*sample))
            })?;
            return Ok(());
        }
        if !self.stationary_known
            || self.stationary.spawn_id == 0
            || now.saturating_duration_since(self.last_sent) < STATIONARY_HEARTBEAT
        {
            return Ok(());
        }
        out.request_unreliable_or_end(&Request::Position(self.stationary))?;
        self.stationary.sequence = self.stationary.sequence.wrapping_add(1);
        self.last_sent = now;
        Ok(())
    }
}

/// The server's hold on the player, as the update gate sees it: frozen by
/// the player's own posture, or stunned unless a departure lets them move.
fn hold(
    posture: Option<PostureState>,
    stunned: bool,
    motion: &MotionSession,
) -> eq_network_game::movement::Hold {
    use eq_network_game::movement::Hold;
    if posture == Some(PostureState::Frozen) {
        Hold::Frozen
    } else if stunned && !motion.options().walk_while_stunned {
        Hold::Stunned
    } else {
        Hold::None
    }
}

/// The same posture rule governs movement and the jump key.
fn posture_refusal(world: &World, out: &Out<'_, '_>) -> Option<&'static str> {
    world
        .posture
        .current()
        .and_then(|stance| stance.movement_refusal(out.wire.dialect().lying().holds_still))
}

/// Whether the player ducks where the generation's program moves them
/// ducked (read R23).
fn moves_ducked(world: &World, out: &Out<'_, '_>) -> bool {
    out.wire.dialect().ducking().moves_ducked
        && world.posture.current() == Some(PostureState::Ducking)
}

/// The player's movement at these speeds.
fn granted(
    session_id: u64,
    speeds: &MotionCalibration,
    falls: bool,
    jump_factor: f32,
) -> WorldEvent {
    WorldEvent::MotionAnswer(Admitted {
        session_id,
        event: MotionAnswer::State {
            units_per_second: Some(speeds.units_per_second),
            walk_units_per_second: speeds.walk.map(|value| value.units_per_second),
            strafe_units_per_second: speeds.strafe.map(|value| value.units_per_second),
            strafe_walk_units_per_second: speeds
                .strafe
                .and_then(|value| value.walk_units_per_second),
            swim_backward_units_per_second: speeds.swim_backward_units_per_second,
            swim: speeds.swim,
            backward_units_per_second: speeds.backward.map(|value| value.units_per_second),
            diagonal: speeds.diagonal,
            falls,
            jump_factor,
        },
    })
}

/// The player rooted: granted, at no speed. Input goes on and nothing
/// carries them anywhere ([`MotionSession::root`]).
fn rooted(session_id: u64, falls: bool, jump_factor: f32) -> WorldEvent {
    WorldEvent::MotionAnswer(Admitted {
        session_id,
        event: MotionAnswer::State {
            units_per_second: Some(0.0),
            strafe_units_per_second: None,
            strafe_walk_units_per_second: None,
            swim_backward_units_per_second: None,
            swim: None,
            walk_units_per_second: None,
            backward_units_per_second: None,
            diagonal: DiagonalRates::default(),
            falls,
            jump_factor,
        },
    })
}

/// Takes the player's movement away until it is granted again, after a
/// correction, a death or a transfer.
pub(super) fn withdrawn(session_id: u64) -> WorldEvent {
    WorldEvent::MotionAnswer(Admitted {
        session_id,
        event: MotionAnswer::State {
            units_per_second: None,
            strafe_units_per_second: None,
            strafe_walk_units_per_second: None,
            swim_backward_units_per_second: None,
            swim: None,
            walk_units_per_second: None,
            backward_units_per_second: None,
            diagonal: DiagonalRates::default(),
            falls: false,
            jump_factor: eq_network_game::movement::full_jump(),
        },
    })
}

/// How long a grant kept while the host works out new inputs runs before
/// the session notes, once, that the answer is late. The grant stays: the
/// program recomputes its speed modifier on buff and effect changes and once
/// a second, and its input reads the result as it stands without waiting for
/// it (reads R7 and R18, 0x4a1d74, 0x410fdb).
const KEPT_GRANT_NOTICE: Duration = Duration::from_secs(1);

/// The player's movement and stance.
#[allow(
    clippy::struct_excessive_bools,
    reason = "Independent server permissions and observed sneak state"
)]
pub(super) struct Motion {
    /// Suppress duplicate diagnostics while the same owner is out of sync.
    rest_mismatch: Option<(u64, Instant)>,
    /// Whether the server lets the player fall.
    falls: bool,
    /// Whether the player may also jump: the generation's notice of a jump
    /// is known, and the server takes falls.
    jumps: bool,
    swimming: bool,
    /// The host's report of what the player's speeds depend on (the buffs'
    /// movement rate, the weight carried and the capacity), once it has
    /// sent one; until then the session grants no movement itself.
    inputs: Option<SpeedInputs>,
    input_report_id: Option<u64>,
    accepted_inputs: Option<SpeedInputAcceptance>,
    revision: u64,
    fatigue: Option<u8>,
    belongings: Option<(
        u64,
        Option<eq_network_game::world::Coins>,
        eq_network_game::world::Coins,
    )>,
    /// When a change the speeds depend on (a buff, a level, a spell landing,
    /// the player's belongings, a server's correction) asked for the inputs
    /// again while the player held a grant. Until the answer lands the last
    /// inputs stay in force (health, stance and fatigue still apply at
    /// once); the answer replaces them. An answer late by
    /// [`KEPT_GRANT_NOTICE`] is noted once and the grant stays. Anything
    /// that withdraws movement ends it.
    kept_since: Option<Instant>,
    /// What the inputs in force leave unproven: the host could not work
    /// them out, so the last ones are kept, with any term it could prove
    /// slower applied (recording checklist 6.451). The first exact report
    /// ends it.
    unproven: Option<eq_network_game::movement::SpeedInputUnavailable>,
    /// Whether the player carried too much at the last grant, so the
    /// official client's line goes out once each way.
    encumbered: Option<bool>,
    /// Whether the player is sneaking, as the server last said: its
    /// appearance update to the player, or its end of their hiding and
    /// sneaking.
    sneaking: bool,
    /// The player's hit points and their maximum, as the server last
    /// reported them. `EQMac`'s servers leave out what items add from the
    /// current alone, so the player reads as more hurt than they are: the
    /// slower side.
    hit_points: Option<(i32, i32)>,
    /// The spell action flag that says a spell landed on its target, as the
    /// server's rules say; none where it is unchecked, and then no action is
    /// taken as a landing.
    spell_landing: Option<u8>,
    /// Whether the host was last told a positive grant from this feature,
    /// with nothing withdrawn since. A server's move clears the movement
    /// session's calibration, so this is what says the grant goes on.
    grant_in_force: bool,
    /// Last queued owned swim receipt; repeated grants do not mint a reset.
    swim_basis: Option<eq_network_game::movement::SwimBasis>,
    /// When the host made the last jump sent in this zone
    /// ([`JumpGate::spacing`](eq_network_game::feign::JumpGate::spacing)).
    last_jump: Option<Instant>,
}

impl Motion {
    pub(super) const fn new(falls: bool, jumps: bool, spell_landing: Option<u8>) -> Self {
        Self {
            falls,
            rest_mismatch: None,
            jumps: falls && jumps,
            swimming: false,
            spell_landing,
            inputs: None,
            input_report_id: None,
            accepted_inputs: None,
            revision: 0,
            fatigue: None,
            belongings: None,
            kept_since: None,
            unproven: None,
            encumbered: None,
            sneaking: false,
            hit_points: None,
            grant_in_force: false,
            swim_basis: None,
            last_jump: None,
        }
    }

    pub(super) const fn with_swimming(mut self) -> Self {
        self.swimming = true;
        self
    }

    /// Takes the host's word on how far the player's body climbs a step in
    /// this admission, for the movement guard.
    fn climb(command: &ClientCommand, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        let ClientCommand::Motion(Stamped {
            command: MotionCommand::ClimbReach { per_step, .. },
            ..
        }) = *command
        else {
            return Ok(());
        };
        let Some(motion) = world.body.write(&OWNER).motion.as_mut() else {
            return out
                .log
                .diagnostic("Rejected a climb: the player cannot move yet".into());
        };
        if !(per_step.is_finite() && per_step > 0.0) {
            return out
                .log
                .diagnostic(format!("Rejected a climb of {per_step} a step"));
        }
        motion.set_climb(per_step);
        Ok(())
    }

    /// Grants the player the speeds the generation's client allows, once
    /// the host has reported what they depend on, and keeps them in step;
    /// the host hears of each change, and of the player starting or stopping
    /// carrying too much. Where the generation's rule is unread, only a
    /// host's calibration grants them.
    fn grant(&mut self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        let granted = self.apply_grant(world, out)?;
        self.publish_swim_state(world, None);
        self.acknowledge_inputs(world, out, granted)
    }

    fn publish_swim_state(&mut self, world: &mut World, created: Option<Instant>) {
        let Some(motion) = world.body.motion.as_ref() else {
            return;
        };
        let basis = motion.swim_basis();
        if created.is_some() || basis != self.swim_basis {
            let position = motion.position();
            self.swim_basis = basis;
            // Queued news follows the original Position/Entered or `MotionAnswer::Sent`.
            world.happened(Message::Event(WorldEvent::MotionAnswer(Admitted {
                session_id: world.session_id(),
                event: MotionAnswer::Swim {
                    position,
                    created,
                    basis,
                },
            })));
        }
    }

    /// Evaluate the existing movement rule, distinguishing successful current
    /// calibration from missing, withdrawn or rejected calibration. Receipt
    /// bookkeeping must not infer success from a prior positive calibration.
    fn apply_grant(&mut self, world: &mut World, out: &mut Out<'_, '_>) -> Result<bool> {
        // The stance the speeds follow: a duck where the generation moves the
        // player ducked takes the ducked speeds, in place, at the first grant
        // after the change (read R23).
        let ducking = moves_ducked(world, out);
        let (Some(rule), Some(inputs), Some(player)) =
            (out.wire.speeds(), self.inputs, world.player.as_ref())
        else {
            return Ok(false);
        };
        let speeds = rule(&SpeedState {
            run: player.run_speed,
            walk: player.walk_speed,
            level: player.level,
            hit_points: self.hit_points,
            rate: inputs.rate,
            weight: inputs.weight,
            capacity: if out.wire.dialect().uses_fatigue_for_carry_capacity() {
                inputs.eqmac_capacity(self.fatigue)
            } else {
                inputs.capacity
            },
            sneaking: self.sneaking,
            ducking,
            zone_id: world.zone.0,
            swimming_skill: player
                .skills
                .as_ref()
                .and_then(|skills| skills.get(eq_network_game::movement::water::SWIMMING_SKILL))
                .copied(),
        });
        if let Some((encumbered, string_id)) = speeds.encumbrance {
            // The official client speaks as the player enters a state. Whether
            // it speaks for the state they zone in with is unread, so the
            // first grant of an admission only learns it.
            if self.encumbered.is_some_and(|was| was != encumbered) {
                out.log
                    .send(ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
                        session_id: world.session_id(),
                        event: MotionAnswer::Encumbrance {
                            encumbered,
                            string_id,
                        },
                    })))?;
            }
            self.encumbered = Some(encumbered);
        }
        let session_id = world.session_id();
        let Some(motion) = world.body.write(&OWNER).motion.as_mut() else {
            return Ok(false);
        };
        // The factor moves with the speeds it also slows, so a changed
        // factor comes with a changed calibration and its grant.
        motion.set_jump_factor(speeds.jump_factor);
        let jump_factor = speeds.jump_factor;
        // A root is a grant at no speed: the program zeroes the speed and
        // the velocity once and blocks nothing else (read R18, 0x410fdb), so
        // input goes on, the player turns, a song pulse or a fade withdraws
        // nothing, and the autorun latch is the generation's
        // ([`eq_network_game::movement::RootRules`]). It is never a positive
        // grant for the host's receipt.
        if speeds.rooted {
            if !motion.rooted() {
                if let Err(error) = motion.root(out.now) {
                    self.grant_in_force = false;
                    return out
                        .log
                        .diagnostic(format!("Could not root the player: {error}"))
                        .map(|()| false);
                }
                out.log.send(ClientEvent::World(rooted(
                    session_id,
                    motion.falls(),
                    jump_factor,
                )))?;
            }
            self.grant_in_force = true;
            return Ok(false);
        }
        if motion.calibration() == speeds.motion {
            self.grant_in_force = speeds.motion.is_some();
            return Ok(self.grant_in_force);
        }
        let Some(speeds) = speeds.motion else {
            self.withdraw_input(world, out)?;
            return Ok(false);
        };
        match motion.calibrate(speeds, out.now) {
            Ok(()) => {
                self.grant_in_force = true;
                // A fresh calibration follows a withdrawal the host heard: a
                // correction, a same-zone relocation or a refused transfer's
                // rewind lose the calibration without asking for the inputs
                // again. The host's receipt died with that withdrawal, so the
                // grant carries the receipt again.
                self.accepted_inputs = None;
                out.log.send(ClientEvent::World(granted(
                    session_id,
                    &speeds,
                    motion.falls(),
                    jump_factor,
                )))?;
                Ok(true)
            }
            Err(error) => {
                self.grant_in_force = false;
                out.log
                    .diagnostic(format!("Rejected movement speeds: {error}"))?;
                Ok(false)
            }
        }
    }

    /// Publish exact accepted-report identity even when calibration is unchanged.
    /// A later change in its grant publishes, and so does every fresh
    /// calibration; identical ticks stay quiet.
    fn acknowledge_inputs(
        &mut self,
        world: &World,
        out: &mut Out<'_, '_>,
        granted: bool,
    ) -> Result<()> {
        let (Some(inputs), Some(report_id)) = (self.inputs, self.input_report_id) else {
            self.accepted_inputs = None;
            return Ok(());
        };
        let accepted = SpeedInputAcceptance {
            session_id: world.session_id(),
            revision: self.revision,
            report_id,
            inputs,
            granted: granted && world.ready() && !world.lifecycle.blocks_motion(),
        };
        if self.accepted_inputs != Some(accepted) {
            out.log
                .send(ClientEvent::World(WorldEvent::SpeedInputsAccepted(
                    accepted,
                )))?;
            self.accepted_inputs = Some(accepted);
        }
        Ok(())
    }

    /// Takes the host's report of what the player's speeds depend on.
    fn inputs(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        self.refresh_belongings(world, out)?;
        let ClientCommand::Motion(Stamped {
            stamp: Stamp { session_id, .. },
            command:
                MotionCommand::SpeedInputs {
                    revision,
                    report_id,
                    state,
                },
        }) = *command
        else {
            return Ok(());
        };
        if session_id != world.session_id() || revision != self.revision {
            return out
                .log
                .diagnostic("Rejected obsolete movement inputs".into());
        }
        // The answer to a kept grant's request replaces it. One the session
        // cannot take leaves the last inputs in force (recording checklist
        // 6.451): the program never stops input for its speeds (read R7).
        self.kept_since = None;
        let held = self.holds_grant(world);
        let mut state = state;
        if let SpeedInputState::Ready(inputs) | SpeedInputState::Bounded { inputs, .. } = state {
            // The session holds the belongings, so what they weigh is its own
            // to say: a report lighter than that is raised to it. With a
            // ground drop pending this is the drop's upper bound.
            let own = world.coins.carried_coin_count().and_then(|coins| {
                world
                    .inventory
                    .carried_weight_tenths(out.wire.dialect(), coins)
                    .ok()
            });
            let own = own.map(|tenths| {
                u16::try_from((tenths / 10).min(u64::from(MAX_CARRIED_WEIGHT))).unwrap_or(u16::MAX)
            });
            // A drop without a current bound may weigh more than anyone
            // knows. The report is then a bound at best, its weight no lower
            // than in force, so a root or a lower rate in it still applies.
            let unbounded_drop = own.is_none() && world.inventory.ground_drop_projected();
            if unbounded_drop && !held {
                return out.log.diagnostic(
                    "Movement needs a current carried-weight bound after the drop".into(),
                );
            }
            let floor = own.unwrap_or_else(|| {
                self.inputs
                    .filter(|_| unbounded_drop)
                    .map_or(0, |inputs| inputs.weight)
            });
            if unbounded_drop || inputs.weight < floor {
                state = SpeedInputState::Bounded {
                    inputs: SpeedInputs {
                        weight: inputs.weight.max(floor),
                        ..inputs
                    },
                    missing: match state {
                        SpeedInputState::Bounded { missing, .. } => missing,
                        _ => eq_network_game::movement::SpeedInputUnavailable::Inventory,
                    },
                };
            }
        }
        match state {
            SpeedInputState::Ready(inputs) => {
                self.input_report_id = Some(report_id);
                self.inputs = Some(inputs);
                if self.unproven.take().is_some() {
                    out.log.diagnostic("Movement inputs proven again".into())?;
                }
            }
            // The host proves the terms: a bound is taken as reported, with
            // or without a grant in force (Adam's decision of 11-10; 6.451).
            // It is faster than the last one only where a proven slower term
            // ended. A root in it still withdraws.
            SpeedInputState::Bounded { inputs, missing } => {
                self.input_report_id = Some(report_id);
                self.inputs = Some(inputs);
                self.note_unproven(missing, out)?;
            }
            // Nothing the host can prove: the grant in force and its inputs
            // stay, with no time limit (Adam's decision of 11-10; 6.451).
            SpeedInputState::Unavailable(missing) if held => {
                self.input_report_id = None;
                self.accepted_inputs = None;
                self.note_unproven(missing, out)?;
            }
            // Nothing provable and no grant: wait, as at the first frames of
            // an admission.
            SpeedInputState::Unavailable(_) => {
                self.input_report_id = None;
                self.inputs = None;
                self.unproven = None;
                self.withdraw_input(world, out)?;
            }
        }
        self.grant(world, out)
    }

    /// Withdraws input while retaining bounded passive descent and heartbeats.
    fn withdraw_input(&mut self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        self.grant_in_force = false;
        // A later grant must publish its usable receipt again, even when an
        // unused real reset remained physically unchanged while ungranted.
        self.swim_basis = None;
        self.accepted_inputs = None;
        self.kept_since = None;
        self.unproven = None;
        if let Some(motion) = world.body.write(&OWNER).motion.as_mut() {
            motion.withdraw();
        }
        let mut event = withdrawn(world.session_id());
        if let WorldEvent::MotionAnswer(Admitted {
            event: MotionAnswer::State { falls, .. },
            ..
        }) = &mut event
        {
            *falls = self.falls && !world.lifecycle.blocks_motion();
        }
        out.log.send(ClientEvent::World(event))
    }

    /// Invalidates queued reports and requests a calculation from the new state.
    fn require_inputs(&mut self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        self.kept_since = None;
        self.inputs = None;
        self.input_report_id = None;
        self.revision = self.revision.wrapping_add(1);
        self.withdraw_input(world, out)?;
        world.happened(Message::Event(WorldEvent::MotionAnswer(Admitted {
            session_id: world.session_id(),
            event: MotionAnswer::SpeedInputsRequired {
                revision: self.revision,
            },
        })));
        Ok(())
    }

    /// Inventory/coin owners also publish predictions, settlements and rewards
    /// directly. Compare their state before accepting input and on every tick.
    fn refresh_belongings(&mut self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        if world.body.motion.is_none() {
            return Ok(());
        }
        let current = (
            world.inventory.revision(),
            world.coins.purse,
            world.coins.cursor,
        );
        if self.belongings == Some(current) {
            return Ok(());
        }
        self.belongings = Some(current);
        self.recalculate(world, out)
    }

    /// Notes, once for each cause, that the inputs in force are kept while
    /// the host cannot prove new ones.
    fn note_unproven(
        &mut self,
        missing: eq_network_game::movement::SpeedInputUnavailable,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if self.unproven.replace(missing) == Some(missing) {
            return Ok(());
        }
        out.log.diagnostic(format!(
            "Kept the movement inputs in force: the host cannot prove new ones ({missing:?})"
        ))
    }

    /// Whether the player holds a grant from inputs the host reported.
    fn holds_grant(&self, world: &World) -> bool {
        self.inputs.is_some() && self.grant_in_force && !world.lifecycle.blocks_motion()
    }

    /// After the server moved the player (a correction to the player's own
    /// spawn, a same-zone relocation or a local pad crossing), which stopped
    /// them there: a grant in force goes on at once while the host works out
    /// new inputs, so autorun and held keys keep driving from the new place
    /// (read R18: 0x451aba and the same-zone warp 0x48aaa6 touch no input).
    /// Without a grant the inputs are asked for as before.
    fn server_moved(&mut self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        if !self.holds_grant(world) {
            return self.require_inputs(world, out);
        }
        self.keep_and_ask(world, out.now);
        self.grant(world, out)
    }

    /// Asks the host for the inputs again after a change they depend on. A
    /// grant in force stays in force while the host works the new ones out,
    /// so a Bard's song pulse, a buff, an item eaten or picked up does not
    /// stop the player, drop a jump or a crouch, or end autorun: the
    /// program reads its speed modifier live, and stops input only for a
    /// stun, a freeze or a posture other than standing or ducking (read R7,
    /// 0x4a1d74). Only the inputs stay stale, until the answer lands.
    /// Without a grant, the host is asked as before.
    fn recalculate(&mut self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        if !self.holds_grant(world) {
            return self.require_inputs(world, out);
        }
        self.keep_and_ask(world, out.now);
        Ok(())
    }

    fn keep_and_ask(&mut self, world: &mut World, now: Instant) {
        self.kept_since.get_or_insert(now);
        self.input_report_id = None;
        self.accepted_inputs = None;
        self.revision = self.revision.wrapping_add(1);
        world.happened(Message::Event(WorldEvent::MotionAnswer(Admitted {
            session_id: world.session_id(),
            event: MotionAnswer::SpeedInputsRequired {
                revision: self.revision,
            },
        })));
    }

    /// Moves the player. A step they asked for stands them up first if they
    /// were sitting, or crouched where the generation stands a ducking
    /// player to move; a refused move undoes the host's prediction.
    fn step(
        request: Stamped<&MovementRequest>,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        // The program runs no frames while it waits for the boat the
        // profile names, and stands the player on it before the next
        // (0x4a8afa, 0x4aba14; read R36 §3).
        if world.arrival.is_some() {
            return actions::refuse(
                &ClientCommand::Step(request.map(|request| StepCommand::Move(request.clone()))),
                "The player is arriving aboard a boat",
                out.log,
            );
        }
        Self::step_at(request, out.now, world, out)
    }

    /// An observation cannot correct a position, turn the player or start
    /// movement. Recheck ownership on each fact, including after a refusal.
    fn at_rest(
        &mut self,
        stamp: Stamp,
        position: Position,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if stamp.session_id != world.session_id() || world.body.carrier_support().is_some() {
            return Ok(());
        }
        let Some(owner) = world
            .body
            .motion
            .as_ref()
            .filter(|owner| owner.stop_pending())
        else {
            self.rest_mismatch = None;
            return Ok(());
        };
        if stamp.created <= owner.sampled() {
            return Ok(());
        }
        if position != owner.position() {
            let case = (stamp.session_id, owner.sampled());
            if self.rest_mismatch != Some(case) {
                self.rest_mismatch = Some(case);
                out.log.diagnostic(format!(
                    "Rest position mismatch: host={position:?} worker={:?}",
                    owner.position()
                ))?;
            }
            return Ok(());
        }
        self.rest_mismatch = None;
        let request =
            MovementRequest::new(eq_network_game::movement::MovementMode::Forward, position)
                .unasked();
        if owner.is_trailing_stop(stamp.on(&request)) {
            Self::step(stamp.on(&request), world, out)?;
        }
        Ok(())
    }

    /// Faces the player `heading` at the point the session holds: the
    /// still ground frame the session makes for itself, so that no point of
    /// the host's can differ from it. It asks nothing of the legs, so it
    /// stands no one.
    fn turn(
        stamp: Stamp,
        heading: f32,
        update: eq_network_game::movement::HeadingUpdate,
        now: Instant,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let command = ClientCommand::Step(stamp.on(StepCommand::Turn { heading, update }));
        let Some(at) = world.body.position() else {
            return actions::refuse(&command, "The player cannot move yet", out.log);
        };
        // A rider's point is its carrier's to move: the session's own would
        // leave them behind.
        if world.body.carrier_support().is_some() {
            return actions::refuse(&command, "A rider reports its carrier's travel", out.log);
        }
        let mut request = MovementRequest::new(
            eq_network_game::movement::MovementMode::Forward,
            Position { heading, ..at },
        )
        .unasked();
        request.heading = update;
        let still = GroundState::new([0.; 2], false)?;
        Self::step_with_ground(stamp.on(&request), Some(still), now, world, out)
    }

    fn step_at(
        request: Stamped<&MovementRequest>,
        now: Instant,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        Self::step_with_ground(request, None, now, world, out)
    }

    #[allow(
        clippy::too_many_lines,
        reason = "legacy and current-state samples share one control, support and send transaction"
    )]
    fn step_with_ground(
        request: Stamped<&MovementRequest>,
        ground: Option<GroundState>,
        now: Instant,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        Self::step_with_controls(request, ground, None, now, world, out)
    }

    #[allow(
        clippy::too_many_lines,
        reason = "one shared control and counted send transaction"
    )]
    fn step_with_controls(
        stamped: Stamped<&MovementRequest>,
        ground: Option<GroundState>,
        swim: Option<&eq_network_game::movement::SwimControls>,
        now: Instant,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let Stamped {
            stamp,
            command: request,
        } = stamped;
        let command = ClientCommand::Step(stamp.on(StepCommand::Move(request.clone())));
        if let Some(reason) = world.posture.input_refusal(&command) {
            return actions::refuse(&command, reason, out.log);
        }
        let held = posture_refusal(world, out);
        let Some(motion) = world.body.write(&OWNER).motion.as_mut() else {
            return actions::refuse(&command, "The player cannot move yet", out.log);
        };
        let (to, from) = (request.position, motion.position());
        // A lift the client stands the player on may carry them up as far as
        // it has risen since they named it, less what they have risen with it
        // already; one that sinks closes that account.
        let lift = match request.support {
            Some(Support::Door(door))
                if !world.lifts.sinks(door, motion.sampled(), stamp.created) =>
            {
                let since = motion.lift_since(door);
                Some((
                    door,
                    world.lifts.carry(
                        door,
                        world.zone.0,
                        (from, motion.sampled()),
                        since,
                        stamp.created,
                    ),
                ))
            }
            _ => None,
        };
        motion.allow_lift_rise(lift);
        let carrier = match request.support {
            Some(Support::Spawn(sample)) => world
                .carriers
                .pose(sample, stamp.created)
                .map(|pose| (sample, pose)),
            _ => None,
        };
        motion.allow_carrier(carrier);
        let may_walk_while_stunned =
            !request.mode.is_water_motion() && motion.options().walk_while_stunned;
        let passive = motion.is_passive(stamped)
            && ground.is_none_or(|state| {
                !state.held() && state.velocity().iter().all(|value| *value == 0.0)
            });
        if let Some(reason) = world
            .control
            .motion_refusal(stamp, passive, may_walk_while_stunned)
        {
            return out
                .log
                .send(ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
                    session_id: world.session_id(),
                    event: MotionAnswer::Sent {
                        created: stamp.created,
                        position: from,
                        refused: Some(reason.into()),
                    },
                })));
        }
        // A held posture refuses voluntary steps and stands no one to
        // move, so a step that goes anywhere is refused and
        // no stand is sent. A fall, a lift's carry and a turn alone go on:
        // mouse look turns a lying player in the chase views.
        // A rider's point always changes while its carrier travels: aboard,
        // a step moves only when it leaves the rider's place on the carrier.
        let moves = (to.x, to.y, to.z) != (from.x, from.y, from.z)
            && !motion.rider_keeps_place(stamped, &world.carriers);
        if let Some(reason) = held.filter(|_| !passive && (moves || ground.is_some())) {
            return out
                .log
                .send(ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
                    session_id: world.session_id(),
                    event: MotionAnswer::Sent {
                        created: stamp.created,
                        position: from,
                        refused: Some(reason.into()),
                    },
                })));
        }
        // Only the player's own input stands them (0x4a1d74 calls the posture
        // setter 0x483556 through 0x49dcfa). The program's floor, gravity,
        // water and vehicle paths never do (0x48b6c5, 0x48bb83, 0x4bfe0f,
        // 0x4aba14), however far they move the player; damage has its own
        // stand (0x4a56e3).
        let asked = ground.map_or(request.asked, GroundState::held);
        if let (true, Some(player)) = (
            asked && (!world.control.stunned() || motion.options().walk_while_stunned),
            world.player.as_ref(),
        ) {
            world.posture.stand_to_move(player.spawn_id, out)?;
        }
        let mut transport_failed = false;
        let (wire, sender, sink, sent_packets) = (
            out.wire,
            out.sender,
            &mut *out.sink,
            &mut out.log.movement_packets_sent,
        );
        if ground.is_some() {
            motion.set_hold(hold(
                world.posture.current(),
                world.control.stunned(),
                motion,
            ));
        }
        let send = |sample: &PositionPacket| {
            // A sample the generation cannot carry is refused like any other;
            // only a failed send ends the admission.
            let packet = wire.encode(&Request::Position(*sample), sender)?;
            let sent = sink.send_unreliable(&packet);
            transport_failed = sent.is_err();
            if sent.is_ok() {
                *sent_packets = sent_packets.saturating_add(1);
            }
            sent
        };
        let result = match ground {
            None => match swim {
                Some(controls) => motion.send_swim_sample(stamped, Some(controls), now, send),
                None => motion.send_move_sample(stamped, now, send),
            }
            .map(|()| true),
            Some(state) => match motion.try_send_ground_sample(stamped, state, now, send) {
                Ok(GroundSampleResult::Accepted) => Ok(true),
                Ok(GroundSampleResult::WaitingForInterval) => motion
                    .observe_ground_input(stamp, request.mode, state.held(), now)
                    .map(|()| false),
                Ok(_) => Err(anyhow::anyhow!("Unknown ground sample result")),
                Err(error) => Err(error),
            },
        };
        // A failed send ends the admission.
        if transport_failed {
            return result.map(|_| ());
        }
        if matches!(result, Ok(false)) {
            // The producer continues with fresh observations. This frame did
            // not advance the owner and must never get an acceptance receipt.
            return Ok(());
        }
        let refused = result.err().map(|error| error.to_string());
        if let Some(error) = &refused {
            out.log
                .diagnostic(format!("Rejected movement proposal: {error}"))?;
        }
        let position = motion.position();
        if refused.is_none() {
            world
                .body
                .write(&OWNER)
                .record_carrier_support(carrier.map(|(sample, _)| sample));
            let allowed = !*world.validated;
            world
                .body
                .write(&OWNER)
                .report_history(now, allowed, false, out)?;
        }
        // Refused coordinates are never published.
        out.log
            .send(ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
                session_id: world.session_id(),
                event: MotionAnswer::Sent {
                    created: stamp.created,
                    position,
                    refused,
                },
            })))
    }

    /// Takes what the host tells the session about how the player moves.
    fn told(
        &mut self,
        command: &ClientCommand,
        stamped: &Stamped<MotionCommand>,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        match &stamped.command {
            MotionCommand::Configure { .. } => Self::calibrate(command, world, out),
            MotionCommand::SpeedInputs { .. } => self.inputs(command, world, out),
            MotionCommand::ClimbReach { .. } => Self::climb(command, world, out),
            MotionCommand::AtRest { position } => {
                self.at_rest(stamped.stamp, *position, world, out)
            }
            MotionCommand::Options {
                request_id,
                options,
            } if stamped.stamp.session_id == world.session_id() => {
                let result = world
                    .body
                    .write(&OWNER)
                    .motion
                    .as_mut()
                    .ok_or_else(|| Refused::because("The player cannot move yet"))
                    .and_then(|motion| {
                        motion
                            .set_options(*options, stamped.stamp.created)
                            .map_err(Refused::by_rule)
                    });
                match result {
                    Ok(()) => {
                        out.log
                            .send(ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
                                session_id: world.session_id(),
                                event: MotionAnswer::OptionsApplied {
                                    request_id: *request_id,
                                    options: *options,
                                },
                            })))
                    }
                    Err(refused) => super::actions::refuse(command, refused.reason(), out.log),
                }
            }
            // Another admission's options are dropped, and the counter
            // snapshot was answered before the refresh.
            MotionCommand::Options { .. } | MotionCommand::PacketSnapshot { .. } => Ok(()),
        }
    }

    /// Takes the client's measured movement speeds; until then the player
    /// cannot move.
    fn calibrate(command: &ClientCommand, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        if out.wire.speeds().is_some() {
            return out
                .log
                .diagnostic("Movement requires current SpeedInputs for this generation".into());
        }
        let ClientCommand::Motion(Stamped {
            stamp: Stamp { created, .. },
            command: MotionCommand::Configure { calibration, .. },
        }) = command
        else {
            return Ok(());
        };
        let session_id = world.session_id();
        let Some(motion) = world.body.write(&OWNER).motion.as_mut() else {
            return out
                .log
                .diagnostic("Rejected movement configuration: the player cannot move yet".into());
        };
        match motion.calibrate_fresh(*calibration, *created, out.now) {
            Ok(()) => out.log.send(ClientEvent::World(granted(
                session_id,
                calibration,
                motion.falls(),
                eq_network_game::movement::full_jump(),
            ))),
            Err(error) => out
                .log
                .diagnostic(format!("Rejected movement configuration: {error}")),
        }
    }

    /// Jumps where the server allows falls and the generation's notice of a
    /// jump is known.
    /// The host decides the clearance-tested stand and carries its answer.
    /// Keeping a ducked posture does not itself refuse the jump. The usual
    /// admission, control and jump checks still run before any posture send.
    fn jump(
        &mut self,
        created: Instant,
        posture: JumpPosture,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let command = ClientCommand::Posture(
            Stamp {
                session_id: world.session_id(),
                created,
            }
            .on(PostureCommand::Jump { posture }),
        );
        if let Some(reason) = world.posture.input_refusal(&command) {
            return actions::refuse(&command, reason, out.log);
        }
        if let Some(reason) = world.control.input_refusal(created) {
            return out.log.diagnostic(format!("Rejected jump: {reason}"));
        }
        // Jumping waits on the can-move flag, off while the player lies
        // (read R19 c).
        if let Some(reason) = posture_refusal(world, out) {
            return out.log.diagnostic(format!("Rejected jump: {reason}"));
        }
        // Nor does a seated player or a looter jump, and nothing stands them
        // for it (read R19 c); auto-stand is for forward only.
        let gate = out.wire.dialect().jump_gate();
        if gate.only_standing_or_ducking
            && matches!(
                world.posture.current(),
                Some(PostureState::Sitting | PostureState::Looting)
            )
        {
            return out
                .log
                .diagnostic("Rejected jump: the player sits or kneels".into());
        }
        if gate.too_soon(self.last_jump, created) {
            return out
                .log
                .diagnostic("Rejected jump: too soon after the last".into());
        }
        let jump = world
            .body
            .motion
            .as_ref()
            .filter(|_| self.jumps)
            .ok_or_else(|| Refused::because("jumping is not enabled for this server"))
            .and_then(|motion| motion.check_jump().map_err(Refused::by_rule))
            .and_then(|()| out.encode(&Request::Jump));
        match jump {
            // A failed send ends the admission like any other.
            Ok(packet) => {
                if posture == JumpPosture::StandIfDucked
                    && world.posture.current() == Some(PostureState::Ducking)
                {
                    if let Some(own) = *world.own_spawn {
                        world.posture.set(own, Posture::Standing, out)?;
                    }
                }
                out.send(&packet)?;
                if let Some(motion) = world.body.write(&OWNER).motion.as_mut() {
                    motion.jumped();
                }
                self.last_jump = Some(created);
                Ok(())
            }
            Err(refused) => out
                .log
                .diagnostic(format!("Rejected jump: {}", refused.reason())),
        }
    }
}

impl Feature for Motion {
    fn capabilities(&self) -> Vec<crate::world::Capability> {
        use crate::world::Capability;
        let mut caps = vec![Capability::Moving];
        if self.falls {
            caps.push(Capability::Falling);
        }
        if self.jumps {
            caps.push(Capability::Jumping);
        }
        if self.swimming {
            caps.push(Capability::Swimming);
        }
        caps
    }

    fn admit(&mut self, message: &Message, _world: &mut World, _now: Instant) -> Result<()> {
        if let Message::Event(WorldEvent::Nourishment(value)) = message {
            self.fatigue = value.fatigue;
        }
        Ok(())
    }

    /// Movement starts from the moment the zone admitted the player, before
    /// the host heard of it, so a calibration the host makes on hearing it
    /// counts as fresh. Its updates keep the spacing the client generation
    /// keeps between them.
    fn admitted(&mut self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        world.body.write(&OWNER).record_carrier_support(None);
        if let (Some(player), Some(admitted)) = (world.player.as_ref(), *world.admitted) {
            world.body.write(&OWNER).motion = Some(
                MotionSession::new(
                    world.session_id(),
                    player.spawn_id,
                    player.position,
                    admitted,
                )?
                .with_falls(self.falls)
                .with_rooted_jumps(out.wire.dialect().root().jumps)
                .with_heading_snapshots(out.wire.dialect().supports_heading_snapshots())
                .with_airborne_speed(out.wire.dialect().sends_airborne_speed())
                .with_swimming(
                    self.swimming
                        && match out.wire.dialect() {
                            eq_network_game::GameDialect::Titanium => true,
                            // RoF2's water is not read yet.
                            eq_network_game::GameDialect::EqMac
                            | eq_network_game::GameDialect::Rof2 => false,
                        },
                )
                .with_gate(out.wire.update_gate())
                .with_counter(out.wire.update_counter())
                .with_history(out.wire.sends_movement_history() && !*world.validated)
                .with_fall_speed(out.wire.fall_speed(*world.gravity))
                .with_jump(out.wire.jump_speed().map(|speed| {
                    (
                        speed,
                        eq_network_game::movement::gravity_per_second(*world.gravity),
                    )
                })),
            );
        }
        self.belongings = Some((
            world.inventory.revision(),
            world.coins.purse,
            world.coins.cursor,
        ));
        self.require_inputs(world, out)
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(
            command,
            ClientCommand::Step(_)
                | ClientCommand::Posture(Stamped {
                    command: PostureCommand::Jump { .. },
                    ..
                })
                | ClientCommand::Motion(_)
        )
    }

    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        // Read-only diagnostics bypass refresh/calibration/input observation.
        if let ClientCommand::Motion(Stamped {
            stamp: Stamp { session_id, .. },
            command: MotionCommand::PacketSnapshot { request_id },
        }) = *command
        {
            if session_id != world.session_id() || !world.ready() {
                return Ok(out.log.diagnostic(
                    "Ignored movement counter snapshot outside its admission".into(),
                )?);
            }
            return Ok(out.log.send(ClientEvent::MovementPacketSnapshot {
                session_id: world.session_id(),
                request_id,
                run_id: out.log.spell_tables.run_id(),
                sent: out.log.movement_packets_sent,
                observed: out.now,
                unix_timestamp_ms: jiff::Timestamp::now().as_millisecond(),
            })?);
        }
        self.refresh_belongings(world, out)?;
        match command {
            ClientCommand::Step(Stamped {
                stamp,
                command: StepCommand::Move(request),
            }) => {
                Self::step(stamp.on(request), world, out)?;
                self.publish_swim_state(world, Some(stamp.created));
                Ok(())
            }
            ClientCommand::Step(Stamped {
                stamp,
                command: StepCommand::Swim { request, controls },
            }) => {
                if world.arrival.is_some() {
                    return Err(Refused::because("The player is arriving aboard a boat").into());
                }
                Self::step_with_controls(
                    stamp.on(request),
                    None,
                    Some(controls),
                    out.now,
                    world,
                    out,
                )?;
                self.publish_swim_state(world, Some(stamp.created));
                Ok(())
            }
            ClientCommand::Step(Stamped {
                stamp,
                command: StepCommand::Ground { request, state },
            }) => {
                if world.arrival.is_some() {
                    return Err(Refused::because("The player is arriving aboard a boat").into());
                }
                Ok(Self::step_with_ground(
                    stamp.on(request),
                    Some(*state),
                    out.now,
                    world,
                    out,
                )?)
            }
            ClientCommand::Step(Stamped {
                stamp,
                command: StepCommand::Turn { heading, update },
            }) => {
                if world.arrival.is_some() {
                    return Err(Refused::because("The player is arriving aboard a boat").into());
                }
                Ok(Self::turn(*stamp, *heading, *update, out.now, world, out)?)
            }
            ClientCommand::Posture(Stamped {
                stamp: Stamp { created, .. },
                command: PostureCommand::Jump { posture, .. },
            }) => Ok(self.jump(*created, *posture, world, out)?),
            ClientCommand::Motion(stamped) => Ok(self.told(command, stamped, world, out)?),
            _ => Ok(()),
        }
    }

    /// Keeps the player's speeds in step, granting them again after a
    /// correction or a refused transfer took them away, and repeats the
    /// player's position while they may move.
    fn tick(&mut self, now: Instant, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        if !world.ready() || world.motion_held() {
            return Ok(());
        }
        self.refresh_belongings(world, out)?;
        if self
            .kept_since
            .is_some_and(|since| now.saturating_duration_since(since) > KEPT_GRANT_NOTICE)
        {
            // No answer in time: say so once, and keep the grant until the
            // answer to the same request lands.
            self.kept_since = None;
            out.log.diagnostic(
                "Movement inputs are late; the last ones stay in force until they land".into(),
            )?;
        }
        self.grant(world, out)?;
        if let Some(motion) = world.body.write(&OWNER).motion.as_mut() {
            motion.set_hold(hold(
                world.posture.current(),
                world.control.stunned(),
                motion,
            ));
        }
        // A report already due goes before this pass's update: the program
        // checks every frame, so it sends a report as soon as its oldest
        // record is a second old, before the next update comes due.
        let allowed = !*world.validated;
        world
            .body
            .write(&OWNER)
            .report_history(now, allowed, false, out)?;
        world.body.write(&OWNER).heartbeat(now, out)
    }

    /// The server's corrections and its reports of the player's stance, and
    /// the player's death, which stops all movement.
    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let Message::Event(event) = message else {
            return Ok(());
        };
        match event {
            WorldEvent::Nourishment(value) if value.fatigue != self.fatigue => {
                self.fatigue = value.fatigue;
                if out.wire.dialect().uses_fatigue_for_carry_capacity()
                    && self
                        .inputs
                        .is_none_or(|inputs| inputs.eqmac_fatigue.is_none())
                {
                    return self.recalculate(world, out);
                }
                // Fatigue belongs to this session. The current host report
                // already carries its strength/stamina prerequisites; only
                // genuine prerequisite changes require another host revision.
                self.refresh_belongings(world, out)?;
                if world.ready() && !world.lifecycle.blocks_motion() {
                    self.grant(world, out)?;
                }
                Ok(())
            }
            WorldEvent::Level { .. } | WorldEvent::BuffSnapshot(_) => self.recalculate(world, out),
            WorldEvent::Buff(update) if world.is_player(update.entity_id) => {
                self.recalculate(world, out)
            }
            // A spell landing on the player, by the server type's flag.
            WorldEvent::SpellEffect(effect)
                if world.is_player(effect.target_id)
                    && self
                        .spell_landing
                        .is_some_and(|flag| flag == effect.effect_flag) =>
            {
                self.recalculate(world, out)
            }
            // The speeds do not depend on where the player stands: the
            // correction moves them and stops them there, and the grant in
            // force goes on at once while the host works out new inputs.
            WorldEvent::Position {
                spawn_id, position, ..
            } if world.is_player(*spawn_id) => {
                world.correct_own(*position, out.now)?;
                self.server_moved(world, out)
            }
            // The transfers feature has already moved the player.
            WorldEvent::SameZoneRelocated(relocation)
                if relocation.session_id == world.session_id() =>
            {
                self.server_moved(world, out)
            }
            WorldEvent::ZoningAnswer(eq_network_game::stamp::Admitted {
                session_id,
                event: eq_network_game::zoning::ZoningAnswer::UnderworldReturn { .. },
            }) if *session_id == world.session_id() => self.server_moved(world, out),
            WorldEvent::LocalPadCrossed(crossing) if crossing.session_id == world.session_id() => {
                self.server_moved(world, out)
            }
            // What the player's speeds depend on; the next tick grants them.
            WorldEvent::HitPoints {
                spawn_id,
                current,
                maximum,
                ..
            } if world.is_player(*spawn_id) => {
                self.hit_points = Some((*current, *maximum));
                Ok(())
            }
            WorldEvent::Appearance {
                spawn_id,
                change: AppearanceChange::Sneaking(sneaking),
            } if world.is_player(*spawn_id) => {
                self.sneaking = *sneaking;
                Ok(())
            }
            WorldEvent::HideAndSneakEnded => {
                self.sneaking = false;
                Ok(())
            }
            // The transfers feature stops the body when the player dies.
            event if world.owns_death(event) => {
                self.grant_in_force = false;
                self.kept_since = None;
                self.unproven = None;
                self.accepted_inputs = None;
                out.log
                    .send(ClientEvent::World(withdrawn(world.session_id())))
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
fn refused(events: &[ClientEvent]) -> bool {
    events.iter().any(|event| {
        matches!(
            event,
            ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
                event: MotionAnswer::Sent {
                    refused: Some(_),
                    ..
                },
                ..
            }))
        )
    })
}

#[cfg(test)]
#[path = "motion_stun_tests.rs"]
mod stun_tests;

#[cfg(test)]
#[path = "motion_lying_tests.rs"]
mod lying_tests;

#[cfg(test)]
#[path = "motion_ducking_tests.rs"]
mod ducking_tests;

#[cfg(test)]
#[path = "motion_ground_frame_tests.rs"]
mod ground_frame_tests;

#[cfg(test)]
#[path = "motion_owned_swim_tests.rs"]
mod owned_swim_tests;

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "motion_boat_tests.rs"]
mod boat_support_tests;

#[cfg(test)]
#[path = "motion_history_tests.rs"]
mod history_tests;
