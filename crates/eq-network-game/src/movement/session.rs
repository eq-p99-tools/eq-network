//! Zone-scoped movement submission with caller-supplied calibration.
use super::{
    counter::{Counter, UpdateCounter},
    gate::{FlagRule, Flags, Hold, UpdateGate},
    history::{causes, Recorder},
    state::GroundFrames,
    Across, DiagonalRates, GroundSampleResult, GroundState, HeadingUpdate, MovementGuard,
    MovementMode, MovementRequest, PositionPacket, JUMP_OPCODE,
};
use crate::{
    command::EncodedCommand,
    stamp::{Stamp, Stamped},
    world::Position,
};
use anyhow::{ensure, Result};
use std::time::{Duration, Instant};

/// Titanium's notice that the character jumped, already checked.
#[must_use]
pub fn titanium_jump() -> EncodedCommand {
    EncodedCommand {
        opcode: JUMP_OPCODE,
        body: Vec::new(),
    }
}

/// Independently measured motion values for the current character and effects.
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct MotionCalibration {
    /// Optional sideways movement measured in both directions; omission disables strafing.
    #[serde(default)]
    pub strafe: Option<StrafeCalibration>,
    /// Optional independently measured walking mode; omission disables the walk toggle.
    #[serde(default)]
    pub walk: Option<WalkCalibration>,
    /// Optional independently measured backward mode; omission disables backing up.
    #[serde(default)]
    pub backward: Option<BackwardCalibration>,
    /// Lateral calibration while also holding a longitudinal input.
    #[serde(default, skip_serializing_if = "DiagonalRates::is_unavailable")]
    pub diagonal: DiagonalRates,
    /// Forward world units per second before movement options apply.
    pub units_per_second: f32,
    /// Converts world velocity per second to wire velocity.
    pub velocity_scale: f32,
    /// Signed animation/speed value for this mode; 0 where the generation
    /// sends none for a very slow move.
    pub animation: i16,
    /// Backing up in water, in the land's units per second before the
    /// water's share ([`super::swim_speed`]) applies: Titanium backs up in
    /// water, unless ducking or sneaking, at only the buffs' speed
    /// modifier, so not at all without one (0x4a2bd8-0x4a2c06; read R13 b).
    /// None, for streams from before it, bounds backing up in water as any
    /// swim stroke; the session always fills it on Titanium. `EQMac` keeps
    /// that rule until its program is read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swim_backward_units_per_second: Option<f32>,
    /// Swimming as the generation's program moves it, where read
    /// (Titanium); None keeps the conservative 3-axis bound of
    /// [`super::swim_speed`], as `EQMac` does until its program is read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swim: Option<SwimCalibration>,
}

/// A swimmer's inputs in the program's own speed units (the land speed's:
/// see [`super::water`]), and the water set they move by.
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct SwimCalibration {
    /// Forward running, with the Swimming skill's share where standing
    /// (0x4a1d74; read R33 section 3).
    pub forward: f32,
    /// Forward walking, the same way.
    pub walk: f32,
    /// Sideways, as on land: water leaves the strafe term alone (R28, R33).
    pub strafe: f32,
    /// Backing up, as a positive input; 0 backs up not at all (R13 b).
    pub backward: f32,
    /// The water set of the zone's `WT` regions ([`super::water::WaterRules`]).
    pub set: super::water::WetCoefficients,
    /// The water set of the zone's slower water, `SL`, `LA` and `VW`
    /// ([`super::water::WetKind::Slower`]).
    pub slower: super::water::WetCoefficients,
}

impl SwimCalibration {
    /// The fastest the swimmer moves on each axis. The vertical input comes
    /// from the forward or backing speed alone (R39 C), so a strafe's
    /// speed bounds only the horizontal.
    #[must_use]
    pub fn caps(&self) -> super::water::WetCaps {
        let vertical = self.forward.max(self.walk).max(self.backward);
        self.caps_with(vertical.max(self.strafe), vertical)
    }

    /// The set a region of this kind takes in the granted zone.
    #[must_use]
    pub fn set_for(&self, kind: super::water::WetKind) -> super::water::WetCoefficients {
        match kind {
            super::water::WetKind::Normal => self.set,
            super::water::WetKind::Slower => self.slower,
        }
    }

    /// Caps for these inputs that hold in either set's water.
    fn caps_with(&self, horizontal: f32, vertical: f32) -> super::water::WetCaps {
        super::water::WetCaps::new(self.set, horizontal, vertical).covering(
            super::water::WetCaps::new(self.slower, horizontal, vertical),
        )
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            [self.forward, self.walk, self.strafe, self.backward]
                .iter()
                .all(|v| v.is_finite() && *v >= 0.0)
                && [self.set, self.slower].iter().all(|set| {
                    [
                        set.horizontal_input,
                        set.vertical_input,
                        set.horizontal_keep,
                        set.vertical_keep,
                    ]
                    .iter()
                    .all(|v| v.is_finite() && *v > 0.0 && *v < 1.0)
                }),
            "invalid swimming calibration"
        );
        Ok(())
    }
}

/// Measured backward motion, kept separate from forward speed and animation.
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct BackwardCalibration {
    /// Positive maximum horizontal world units per second.
    pub units_per_second: f32,
    /// Converts horizontal world velocity per second to wire velocity.
    pub velocity_scale: f32,
    /// Signed 10-bit animation value observed when backing up: negative, or
    /// 0 for a very slow move.
    pub animation: i16,
}

/// Measured forward walking values, independent of running and backing up.
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct WalkCalibration {
    /// Positive maximum horizontal world units per second.
    pub units_per_second: f32,
    /// Converts horizontal world velocity per second to wire velocity.
    pub velocity_scale: f32,
    /// Signed 10-bit walking animation value: positive, or 0 for a very
    /// slow move.
    pub animation: i16,
}

/// Measured sideways motion, independent of the forward and backward modes.
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct StrafeCalibration {
    /// Positive maximum horizontal world units per second.
    pub units_per_second: f32,
    /// Converts horizontal world velocity per second to wire velocity.
    pub velocity_scale: f32,
    /// Signed 10-bit animation observed while strafing; `EQMac` sends 0.
    pub animation: i16,
    /// The strafe rate with walking selected, where it is slower than
    /// [`Self::units_per_second`], which is then the rate running: the
    /// Titanium program strafes on whichever base speed is selected. The
    /// session bounds a [`super::Pace::Walk`] strafe by it (6.540). None
    /// strafes at the one rate either way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub walk_units_per_second: Option<f32>,
}

impl MotionCalibration {
    /// Validates representation, without claiming the values are measured.
    ///
    /// # Errors
    /// Rejects non-finite, non-positive, or out-of-range values.
    pub fn validate(self) -> Result<()> {
        ensure!(
            self.units_per_second.is_finite()
                && self.units_per_second > 0.0
                && self.velocity_scale.is_finite()
                && self.velocity_scale > 0.0
                && (0..=511).contains(&self.animation),
            "invalid movement calibration"
        );
        if let Some(rate) = self.swim_backward_units_per_second {
            ensure!(
                rate.is_finite() && rate >= 0.0 && rate <= self.units_per_second,
                "invalid water backing-up calibration"
            );
        }
        if let Some(swim) = self.swim {
            swim.validate()?;
        }
        if let Some(backward) = self.backward {
            ensure!(
                backward.units_per_second.is_finite()
                    && backward.units_per_second > 0.0
                    && backward.velocity_scale.is_finite()
                    && backward.velocity_scale > 0.0
                    && (-512..=0).contains(&backward.animation),
                "invalid backward movement calibration"
            );
        }
        if let Some(walk) = self.walk {
            ensure!(
                walk.units_per_second.is_finite()
                    && walk.units_per_second > 0.0
                    && walk.units_per_second <= self.units_per_second
                    && walk.velocity_scale.is_finite()
                    && walk.velocity_scale > 0.0
                    && (0..=511).contains(&walk.animation),
                "invalid walking calibration"
            );
        }
        if let Some(strafe) = self.strafe {
            ensure!(
                strafe.units_per_second.is_finite()
                    && strafe.units_per_second > 0.0
                    && strafe.velocity_scale.is_finite()
                    && strafe.velocity_scale > 0.0
                    && (-512..=511).contains(&strafe.animation)
                    && strafe.walk_units_per_second.is_none_or(|walk| {
                        walk.is_finite() && walk > 0.0 && walk <= strafe.units_per_second
                    }),
                "invalid strafing calibration"
            );
        }
        ensure!(
            [self.diagonal.run, self.diagonal.walk]
                .into_iter()
                .flatten()
                .all(|rate| rate.is_finite() && rate > 0.0),
            "invalid diagonal movement calibration"
        );
        Ok(())
    }
}

/// The most speed changes kept in place before one sample
/// ([`MotionSession::calibrate`]). A host whose run speed slider is dragged
/// may tell every percent of it.
const MAX_EARLIER: usize = 64;

/// The speeds in force until a change made in place.
#[derive(Clone, Copy, Debug)]
struct Earlier {
    /// When they ended.
    until: Instant,
    /// None while rooted.
    grant: Option<MotionCalibration>,
    /// The host's run speed option then.
    run: super::RunSpeedMultiplier,
}

/// What a sample may cover in one mode at one grant, in units a second, and
/// what its update carries.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rates {
    speed: f32,
    velocity_scale: f32,
    animation: i16,
    /// A grounded diagonal's sideways rate, for a diagonal sample.
    lateral: Option<f32>,
    /// A swim stroke's bound backing up, where the grant reads one.
    swim_backward: Option<f32>,
    /// A swim stroke's caps on each axis, where the grant reads the
    /// generation's water ([`MotionCalibration::swim`]).
    swim_caps: Option<super::water::WetCaps>,
}

impl Rates {
    /// The fastest over the ground plane: a sidestep's rate goes with the
    /// speed along the heading, at a right angle to it.
    fn across(self, run: super::RunSpeedMultiplier) -> f32 {
        (self.speed * run.factor()).hypot(self.lateral.unwrap_or(0.0))
    }

    /// Rooted, or nothing granted: no distance at all.
    const ROOTED: Self = Self {
        speed: 0.0,
        velocity_scale: 0.0,
        animation: 0,
        lateral: None,
        swim_backward: None,
        swim_caps: None,
    };

    /// The rates `calibration` grants in `along`, and sideways for a
    /// diagonal.
    ///
    /// # Errors
    /// Rejects a mode the calibration does not grant.
    fn of(
        calibration: MotionCalibration,
        along: MovementMode,
        diagonal: Option<super::GroundedDiagonal>,
    ) -> Result<Self> {
        let lateral = diagonal
            .map(|diagonal| {
                calibration
                    .diagonal
                    .for_mode(diagonal)
                    .ok_or_else(|| anyhow::anyhow!("diagonal movement is not calibrated"))
            })
            .transpose()?;
        let (speed, velocity_scale, animation) = match along {
            MovementMode::Strafe(pace) => {
                let strafe = calibration
                    .strafe
                    .ok_or_else(|| anyhow::anyhow!("strafing is not calibrated"))?;
                // A walking strafe takes the walking rate where the grant
                // has one, and the one rate where it has none (EQMac): only
                // ever the slower side (6.540).
                let speed = match pace {
                    super::Pace::Run => strafe.units_per_second,
                    super::Pace::Walk => strafe
                        .walk_units_per_second
                        .unwrap_or(strafe.units_per_second),
                };
                (speed, strafe.velocity_scale, strafe.animation)
            }
            MovementMode::Walk => {
                let walk = calibration
                    .walk
                    .ok_or_else(|| anyhow::anyhow!("walking is not calibrated"))?;
                (walk.units_per_second, walk.velocity_scale, walk.animation)
            }
            MovementMode::Forward | MovementMode::Fall => (
                calibration.units_per_second,
                calibration.velocity_scale,
                calibration.animation,
            ),
            MovementMode::Backward => {
                let backward = calibration
                    .backward
                    .ok_or_else(|| anyhow::anyhow!("backward movement is not calibrated"))?;
                (
                    backward.units_per_second,
                    backward.velocity_scale,
                    backward.animation,
                )
            }
            MovementMode::Swim => (
                calibration.swim.map_or_else(
                    || super::swim_speed(calibration.units_per_second),
                    |swim| swim.caps().horizontal,
                ),
                calibration.velocity_scale,
                0, // Swim animation calibration is unverified.
            ),
            MovementMode::Shoreline(_) => (calibration.units_per_second, 0.0, 0),
            MovementMode::GroundedDiagonal(_) => unreachable!("longitudinal mode is cardinal"),
        };
        Ok(Self {
            speed,
            velocity_scale,
            animation,
            lateral,
            swim_backward: calibration.swim.map_or_else(
                || {
                    calibration
                        .swim_backward_units_per_second
                        .map(super::swim_speed)
                },
                |swim| Some(swim.caps_with(swim.backward, 0.0).horizontal),
            ),
            swim_caps: calibration.swim.map(|swim| swim.caps()),
        })
    }
}

/// Position, packet counter, and input expiry for one zone admission.
#[derive(Debug)]
#[allow(clippy::struct_excessive_bools)] // Independent session permissions and motion state.
pub struct MotionSession {
    wet: super::swim_state::Owner,
    guard: MovementGuard,
    spawn_id: u16,
    /// What the next update's counter field carries ([`UpdateCounter`]).
    counter: Counter,
    position: Position,
    /// Approach point of the latest accepted move. A correction or any
    /// other placement cannot serve as a pad entry.
    previous_position: Option<Position>,
    calibration: Option<MotionCalibration>,
    /// Whether the player is rooted: granted, at no speed. Input goes on,
    /// so they turn and a sample that only turns is taken, and nothing
    /// carries them anywhere ([`Self::root`]).
    rooted: bool,
    /// The water sets of the grant a root replaced: a rooted swimmer still
    /// sinks, the root zeroing only the speed (read R18; gravity in water,
    /// read R33 and R41 e).
    rooted_water: Option<SwimCalibration>,
    /// Whether a rooted player may jump, as the client generation's program
    /// lets them ([`crate::movement::RootRules::jumps`]).
    rooted_jumps: bool,
    /// The speeds in force before each change made in place that the next
    /// sample may still count ([`GRANT_NOTICE`]), oldest first. The next
    /// sample's allowance runs at each in its own span, so a change neither
    /// refuses the sample under way nor lets time at the slower speed cover
    /// more ([`Self::calibrate`]); ground frames take the fastest
    /// ([`Self::steady_speed`]).
    earlier: Vec<Earlier>,
    options: super::MovementOptions,
    last_sent: Instant,
    moving: bool,
    /// Whether the last accepted sample moved the player, not only turned
    /// them ([`Self::travel_pending`]).
    travelling: bool,
    suspended: bool,
    falls: bool,
    heading_snapshots: bool,
    /// Whether the update carries the host's vertical speed in the air.
    airborne_speed: bool,
    swimming: bool,
    /// How the client generation gates its own update, where it is read;
    /// see [`Self::with_gate`].
    gate: Option<UpdateGate>,
    /// The latest accepted sample the gate has not let out yet.
    held: Option<PositionPacket>,
    /// A pad's raw placement is not a completed physics sample. Keep it
    /// out of the ordinary gate until its one-shot host observation arrives.
    pad_arrival: Option<PendingPad>,
    pad_revision: u64,
    /// The last update sent, without its counter: Titanium's gate sends
    /// only after a change.
    last_update: Option<PositionPacket>,
    /// A flagged gate's pending flag and what it compares against.
    flags: Flags,
    /// Latest unadmitted ground observation. Report suppression lasts only
    /// until the accepted state's existing minimum sample interval passes;
    /// this stamp still preserves observation ordering afterwards.
    ground_waiting: Option<Instant>,
    current_ground: Option<GroundState>,
    /// How fast and how far the next ground frame may go.
    ground_frames: GroundFrames,
    /// The server's hold on the player ([`Self::set_hold`]).
    hold: Hold,
    /// The player's movement history, where this admission reports it
    /// ([`Self::with_history`]).
    history: Option<History>,
    /// Diagnostics only; invalid optional traces never reject ordinary motion.
    history_path_discards: u64,
    last_history_path_discard: Option<String>,
}

/// How long a moving player's frames wait for the host's next sample before
/// the history records them where the player is (inferred: the host's
/// longest movement cycle).
const FRAMES_WAIT: Duration = super::MAX_SAMPLE_INTERVAL;

/// How long a grant replaced in place still counts for ground frames, where
/// it is the faster one. A host moves by the grant it has heard of, and hears
/// of a new one some frames after the session takes it; this is the host's
/// longest movement cycle, as for [`FRAMES_WAIT`]. The server sees no more of
/// it than of the same delay on the way.
const GRANT_NOTICE: Duration = super::MAX_SAMPLE_INTERVAL;

/// The host's run speed option, where a mode takes it.
const fn run_multiplier(
    option: super::RunSpeedMultiplier,
    along: MovementMode,
) -> super::RunSpeedMultiplier {
    // The host can integrate a boosted forward step before collision
    // reclassifies it as Fall. Keep the same horizontal budget for the
    // transition and its bounded drift.
    if matches!(along, MovementMode::Forward | MovementMode::Fall) {
        option
    } else {
        super::RunSpeedMultiplier::NORMAL
    }
}

/// The movement history one admission keeps: every entry the counter
/// counts is offered to its recorder, so a record's sequence is the
/// counter's value as it was recorded.
#[derive(Debug, Default)]
struct History {
    recorder: Recorder,
    /// The frames already offered.
    frames: u64,
    /// Whether the latest accepted sample moved the player, along the
    /// ground or up and down (a jump in place moves only Z): its frames
    /// wait for the next sample to place them.
    stepping: bool,
}

#[derive(Clone, Copy, Debug)]
struct PendingPad {
    revision: u64,
    created: Instant,
    entry: PositionPacket,
    velocity_scale: f32,
    rise: f32,
}

/// What the gate does with an accepted sample.
#[derive(Clone, Copy)]
enum Release {
    Send,
    Hold,
}

/// One locally checked candidate, tied to the only movement owner until it
/// is submitted or dropped. Its sample and release decision cannot be replaced
/// by a later request, nor committed against a different admission.
struct PreparedMove<'a> {
    owner: &'a mut MotionSession,
    guard: MovementGuard,
    flags: Flags,
    sample: PositionPacket,
    release: Release,
    now: Instant,
    moving: bool,
    travelling: bool,
    /// Trace validation is independent of the already accepted movement.
    history: Result<Option<(super::MovementPath, Instant)>>,
    ground: Option<GroundState>,
    ground_frames: GroundFrames,
    wet: Option<super::swim_scene::Trial>,
}

impl PreparedMove<'_> {
    /// A checked candidate is accepted only here: held candidates
    /// commit locally, and an immediate send commits after its callback succeeds.
    /// External callback side effects are never rolled back by this owner.
    #[allow(clippy::float_cmp, reason = "An unmoved sample is exact")]
    fn submit(self, send: impl FnOnce(&PositionPacket) -> Result<()>) -> Result<()> {
        let Self {
            owner,
            guard,
            flags,
            sample,
            release,
            now,
            moving,
            travelling,
            history,
            ground,
            ground_frames,
            wet,
        } = self;
        let (history, discarded) = match history {
            Ok(history) => (history, None),
            Err(reason) => (None, Some(reason.to_string())),
        };
        match release {
            Release::Send => {
                send(&sample)?;
                owner.record_frames_path(now, sample.position, history.as_ref());
                owner.held = None;
                owner.last_sent = now;
                owner.record_update(&sample, now);
                owner.last_update = Some(PositionPacket {
                    sequence: 0,
                    ..sample
                });
            }
            Release::Hold => {
                owner.record_frames_path(now, sample.position, history.as_ref());
                owner.held = Some(sample);
            }
        }
        if let Some(reason) = discarded {
            owner.history_path_discards = owner.history_path_discards.saturating_add(1);
            owner.last_history_path_discard = Some(reason);
        }
        owner.flags = flags;
        owner.guard = guard;
        let sampled = owner.guard.sampled;
        owner.wet.accepted(wet, sampled);
        owner
            .earlier
            .retain(|earlier| earlier.until + GRANT_NOTICE > sampled);
        owner.previous_position = Some(owner.position);
        if let Some(history) = owner.history.as_mut() {
            let (from, to) = (owner.position, sample.position);
            history.stepping = (from.x, from.y, from.z) != (to.x, to.y, to.z);
        }
        owner.position = sample.position;
        owner.moving = moving;
        owner.travelling = travelling;
        owner.current_ground = ground;
        owner.ground_frames = ground_frames;
        owner.ground_waiting = None;
        Ok(())
    }
}

impl MotionSession {
    /// Allows bounded swimming on a supported Titanium position stream.
    #[must_use]
    pub const fn with_swimming(mut self, enabled: bool) -> Self {
        if self.swimming && !enabled {
            self.wet.invalidate();
        }
        self.swimming = enabled;
        self
    }

    /// Allows absolute mouse heading snapshots for a Titanium position stream.
    #[must_use]
    pub const fn with_heading_snapshots(mut self, enabled: bool) -> Self {
        if self.heading_snapshots && !enabled {
            self.wet.invalidate();
        }
        self.heading_snapshots = enabled;
        self
    }

    /// Sends the host's vertical speed in the air on land
    /// ([`crate::GameDialect::sends_airborne_speed`], 6.617).
    #[must_use]
    pub const fn with_airborne_speed(mut self, enabled: bool) -> Self {
        self.airborne_speed = enabled;
        self
    }

    /// Whether movement or its real stop still awaits local submission.
    /// Stationary heartbeat repeats do not hold an action behind a stop.
    /// This only observes this movement owner; it never forces an update or
    /// establishes a server acknowledgement.
    #[must_use]
    pub fn stop_pending(&self) -> bool {
        self.moving
            || self.held.as_ref().is_some_and(Self::moving_update)
            || self.last_update.as_ref().is_some_and(Self::moving_update)
    }

    /// Whether movement that changes the player's place, not only their
    /// heading, still awaits local submission: [`Self::stop_pending`] less
    /// a turn in place. The Titanium program sends a camp whatever the
    /// player is doing and only a posture change or a step ends it (read
    /// eq-87s camp timing, 0x49dda6), so a turn never holds one back.
    #[must_use]
    pub fn travel_pending(&self) -> bool {
        self.travelling
            || self.held.as_ref().is_some_and(Self::travelling_update)
            || self
                .last_update
                .as_ref()
                .is_some_and(Self::travelling_update)
    }

    /// Whether a command can finish this owner's pending stop: the same
    /// admission, a newer host stamp, and exactly its current point/heading.
    /// Normal submission still validates it; a refusal is not a sent stop.
    #[must_use]
    pub fn is_trailing_stop(&self, request: Stamped<&MovementRequest>) -> bool {
        let Stamped {
            stamp,
            command: request,
        } = request;
        self.stop_pending()
            && !self.suspended
            && stamp.session_id == self.guard.session_id
            && stamp.created > self.guard.sampled
            && request.position == self.position
    }

    /// Opaque equality context for a pending stop, invalidated by calibration,
    /// correction, withdrawal or a new owner. It is not a wire or server token.
    #[must_use]
    pub const fn stop_context(&self) -> Option<(u64, Instant)> {
        if self.suspended || self.calibration.is_none() {
            None
        } else {
            Some((self.guard.session_id, self.guard.input_epoch))
        }
    }

    /// Whether the expected trailing stop was accepted by this owner. A held
    /// accepted stop is distinct from its successful transport; callers still
    /// wait until [`Self::stop_pending`] is false.
    #[must_use]
    pub fn accepted_stop(&self, created: Instant) -> bool {
        self.guard.sampled == created
            && !self.moving
            && self
                .held
                .as_ref()
                .is_none_or(|sample| !Self::moving_update(sample))
    }

    #[allow(
        clippy::float_cmp,
        reason = "A submitted stop has exact zero wire fields, not an epsilon distance"
    )]
    fn travelling_update(sample: &PositionPacket) -> bool {
        sample.animation != 0 || sample.delta.iter().any(|value| *value != 0.0)
    }

    #[allow(
        clippy::float_cmp,
        reason = "A submitted stop has exact zero wire fields, not an epsilon distance"
    )]
    fn moving_update(sample: &PositionPacket) -> bool {
        sample.animation != 0
            || sample.delta_heading != 0
            || sample.delta.iter().any(|value| *value != 0.0)
    }

    /// Lets the player's own update out only as the client generation's
    /// program would ([`UpdateGate`]): a sample the gate holds back is kept,
    /// and a later one replaces it, so the latest goes out once the gate
    /// opens ([`Self::tick`]). Accepting a sample is unchanged, so the
    /// host's own steps keep their pace.
    #[must_use]
    pub fn with_gate(mut self, gate: Option<UpdateGate>) -> Self {
        // The program's resets clear the last update's time, so the first
        // update after zoning in isn't held back (TAKP gate read Q1 6e).
        if matches!(gate, Some(UpdateGate::Flagged { rule, .. }) if rule.first_unheld) {
            self.last_sent = self
                .last_sent
                .checked_sub(super::EQMAC_UPDATE_TICK)
                .unwrap_or(self.last_sent);
        }
        self.gate = gate;
        self
    }

    /// Numbers the player's own updates as the client generation's program
    /// does ([`UpdateCounter`]), counting from this admission.
    #[must_use]
    pub fn with_counter(mut self, rule: UpdateCounter) -> Self {
        self.counter = self.counter.with_rule(rule);
        if !self.counter.counts_frames() {
            self.history = None;
        }
        self
    }

    /// Tells the gate of the server's hold on the player, which some
    /// generations' rules send differently under ([`FlagRule`]). The caller
    /// passes [`Hold::None`] while a departure lets a stunned player move.
    pub fn set_hold(&mut self, hold: Hold) {
        if self.hold != hold {
            self.wet.invalidate();
        }
        self.hold = hold;
        if hold != Hold::None {
            self.ground_waiting = None;
        }
    }

    /// Lets fall samples descend as fast as the client generation's falls
    /// go, where it says; otherwise at most [`super::MAX_FALL_SPEED`].
    #[must_use]
    pub fn with_fall_speed(mut self, fall_speed: Option<f32>) -> Self {
        if let Some(fall_speed) = fall_speed {
            self.guard.set_fall_speed(fall_speed);
        }
        self
    }

    /// Lets a grounded sample climb `per_step` in each program step it spans,
    /// the player's own climb ([`MovementGuard::set_climb`]).
    pub fn set_climb(&mut self, per_step: f32) {
        self.guard.set_climb(per_step);
    }

    /// Lets samples after a jump rise as the client generation's jump does,
    /// where it is read: its starting speed and the zone's gravity, in units
    /// a second and a second squared ([`MovementGuard::set_jump`]).
    #[must_use]
    pub fn with_jump(mut self, jump: Option<(f32, f32)>) -> Self {
        if let Some((speed, gravity)) = jump {
            self.guard.set_jump(speed, gravity);
        }
        self
    }

    /// Sets the share of the jump's starting speed the player has, the
    /// health and weight factor ([`MovementGuard::set_jump_factor`]).
    pub fn set_jump_factor(&mut self, factor: f32) {
        self.guard.set_jump_factor(factor);
    }

    /// The session announced a jump: the samples after it may rise as it
    /// does ([`MovementGuard::jumped`]).
    pub fn jumped(&mut self) {
        self.guard.jumped();
        // The program's jump marks an update due (`EQMac` Q1 6c; Titanium
        // 0x4aca7f, 0x4acb83, 0x4acbf8).
        if matches!(self.gate, Some(UpdateGate::Flagged { .. })) {
            self.flags.raise();
        }
    }

    /// Permits [`MovementMode::Fall`] samples, where the server type takes
    /// falls from the client.
    #[must_use]
    pub const fn with_falls(mut self, allowed: bool) -> Self {
        self.falls = allowed;
        self
    }

    /// Whether [`MovementMode::Fall`] samples are accepted.
    #[must_use]
    pub const fn falls(&self) -> bool {
        self.falls
    }

    /// The notice that the character jumped. Jumps rise and fall under the same
    /// client-side physics as falls, so only sessions that accept falls allow them.
    ///
    /// # Errors
    /// Rejects jumps on sessions without falls.
    pub fn jump(&self) -> Result<EncodedCommand> {
        self.check_jump()?;
        Ok(titanium_jump())
    }

    /// Checks that the character may jump: only sessions that accept falls
    /// allow it.
    ///
    /// # Errors
    /// Rejects jumps on sessions without falls.
    pub fn check_jump(&self) -> Result<()> {
        ensure!(self.falls, "jumping is not enabled for this server");
        ensure!(
            !self.suspended && (self.calibration.is_some() || (self.rooted && self.rooted_jumps)),
            "player input is withdrawn"
        );
        Ok(())
    }

    /// Starts stationary, without assuming any effective movement speed.
    ///
    /// # Errors
    /// Rejects invalid spawn IDs or positions.
    pub fn new(session_id: u64, spawn_id: u16, position: Position, now: Instant) -> Result<Self> {
        PositionPacket {
            spawn_id,
            sequence: 0,
            position,
            delta: [0.0; 3],
            animation: 0,
            delta_heading: 0,
        }
        .encode()?;
        Ok(Self {
            wet: super::swim_state::Owner::new(now),
            guard: MovementGuard::new(session_id, position, now),
            spawn_id,
            counter: Counter::new(now),
            position,
            previous_position: None,
            calibration: None,
            rooted: false,
            rooted_water: None,
            rooted_jumps: false,
            earlier: Vec::new(),
            options: super::MovementOptions::default(),
            last_sent: now,
            moving: false,
            travelling: false,
            suspended: false,
            falls: false,
            heading_snapshots: false,
            airborne_speed: false,
            swimming: false,
            gate: None,
            held: None,
            last_update: None,
            flags: Flags::default(),
            ground_waiting: None,
            current_ground: None,
            ground_frames: GroundFrames::default(),
            hold: Hold::None,
            history: None,
            history_path_discards: 0,
            last_history_path_discard: None,
            pad_arrival: None,
            pad_revision: 0,
        })
    }

    /// Current explicit movement choices for this admission.
    #[must_use]
    pub const fn options(&self) -> super::MovementOptions {
        self.options
    }

    /// Diagnostic count and latest reason for discarded optional history paths
    /// in this admission. These requests still moved using endpoint history.
    /// Refused moves and failed sends do not increment the count, and no
    /// movement, gate or recording decision depends on it.
    #[must_use]
    pub fn discarded_history_paths(&self) -> (u64, Option<&str>) {
        (
            self.history_path_discards,
            self.last_history_path_discard.as_deref(),
        )
    }

    /// Applies caller-stamped choices without granting calibration. Changing
    /// motion permissions stops voluntary motion and refuses requests made
    /// before. A speed-only change applies in place, as a new grant does
    /// ([`Self::calibrate`]), but the sample under way may go at the faster
    /// of the two up to the change, and at the new one after it. In flight
    /// the time before counts at the new one too. Already accepted samples
    /// stay on their usual send schedule.
    ///
    /// # Errors
    /// Refuses choices made before the latest reset or accepted sample. The
    /// caller also checks the command's future/expiry and session identity.
    pub fn set_options(&mut self, options: super::MovementOptions, created: Instant) -> Result<()> {
        ensure!(
            created >= self.guard.input_epoch && created >= self.guard.sampled,
            "movement options predate the current motion state"
        );
        if self.options == options {
            return Ok(());
        }
        self.wet.invalidate();
        if self.options.same_permissions(options) {
            self.change_in_place(created);
        } else {
            self.stop_voluntary();
            self.guard.input_epoch = created;
        }
        self.options = options;
        self.guard.flying = options.fly;
        Ok(())
    }

    /// Enables an independently measured movement mode for this admission.
    ///
    /// # Errors
    /// Rejects invalid conversions and resuming a suspended session.
    ///
    /// A change for a player already granted, at a speed or rooted, applies
    /// in place: the next sample's allowance runs at the earlier speeds up to
    /// the change and at the new one after it, so the sample under way is
    /// neither stale nor refused, and nothing earns more than its own speed
    /// allows. A first grant, or one after a withdrawal, starts afresh.
    pub fn calibrate(&mut self, value: MotionCalibration, now: Instant) -> Result<()> {
        ensure!(!self.suspended, "movement session is suspended");
        value.validate()?;
        self.wet.recalibrate();
        if self.granted() {
            self.change_in_place(now);
            self.guard.speed = Some(value.units_per_second);
        } else {
            self.guard.set_speed(Some(value.units_per_second), now);
        }
        // The guard bounds momentum carried behind a held heading by the
        // slower-damping of the grant's two water sets.
        self.guard.swim_keep = value
            .swim
            .map(|swim| swim.set.horizontal_keep.max(swim.slower.horizontal_keep));
        self.calibration = Some(value);
        self.rooted = false;
        Ok(())
    }

    /// Roots the player: granted at no speed. The program zeroes the speed
    /// and the velocity once and blocks nothing else (read R18, 0x410fdb),
    /// so a moving player stops where they are, a sample that only turns is
    /// taken, and the time rooted earns no distance. The sample under way
    /// keeps what it earned before the root. A jump goes on only where the
    /// generation's program allows one ([`Self::with_rooted_jumps`]).
    ///
    /// # Errors
    /// Rejects rooting a suspended session.
    pub fn root(&mut self, now: Instant) -> Result<()> {
        ensure!(!self.suspended, "movement session is suspended");
        if self.rooted {
            return Ok(());
        }
        self.wet.invalidate();
        if self.granted() {
            self.change_in_place(now);
        } else {
            self.guard.set_speed(None, now);
        }
        self.rooted_water = self.calibration.and_then(|c| c.swim);
        self.calibration = None;
        self.rooted = true;
        self.ground_frames = self.ground_frames.stopped();
        self.hold_stop();
        Ok(())
    }

    /// Whether the player is rooted ([`Self::root`]).
    #[must_use]
    pub const fn rooted(&self) -> bool {
        self.rooted
    }

    /// Lets a rooted player jump, where the client generation's program
    /// does ([`crate::movement::RootRules::jumps`]).
    #[must_use]
    pub const fn with_rooted_jumps(mut self, allowed: bool) -> Self {
        self.rooted_jumps = allowed;
        self
    }

    /// Whether the player holds a grant, at a speed or rooted.
    const fn granted(&self) -> bool {
        self.calibration.is_some() || self.rooted
    }

    /// Keeps the speeds in force until `now` for the next sample's
    /// allowance. Past [`MAX_EARLIER`] changes before one sample, the
    /// earlier ones count as rooted: slower, never faster.
    ///
    /// The host stamps its option itself, so its change may be the earlier of
    /// two that came the other way about; it then ends with the one before.
    fn change_in_place(&mut self, now: Instant) {
        let now = self.earlier.last().map_or(now, |last| last.until.max(now));
        self.ground_waiting = None;
        self.current_ground = None;
        let in_force = self.calibration.filter(|_| !self.rooted);
        if self.earlier.len() >= MAX_EARLIER {
            self.earlier.clear();
            self.earlier.push(Earlier {
                until: now,
                grant: None,
                run: super::RunSpeedMultiplier::NORMAL,
            });
            return;
        }
        self.earlier.push(Earlier {
            until: now,
            grant: in_force,
            run: self.options.run_speed_multiplier,
        });
    }

    /// Clears what a reset ends: the root and the speeds before a change.
    fn clear_grant(&mut self) {
        // Waiting for calibration consumes no physical calls. Preserve only
        // an actual, unconsumed admission/correction reset; never infer rest.
        self.wet.recalibrate();
        self.ground_waiting = None;
        self.current_ground = None;
        self.ground_frames = GroundFrames::default();
        self.calibration = None;
        self.rooted = false;
        self.earlier.clear();
    }

    /// Calibrates from a queued request only if it postdates the latest reset;
    /// the zone session has already refused one made too long ago.
    ///
    /// # Errors
    /// Rejects requests from before the latest reset and invalid calibration values.
    pub fn calibrate_fresh(
        &mut self,
        value: MotionCalibration,
        created: Instant,
        now: Instant,
    ) -> Result<()> {
        ensure!(
            created >= self.guard.input_epoch,
            "stale movement calibration"
        );
        self.calibrate(value, now)
    }

    /// The speeds movement is granted at, if it is.
    #[must_use]
    pub const fn calibration(&self) -> Option<MotionCalibration> {
        self.calibration
    }

    /// Takes the player's speeds away, as when they are rooted, until the
    /// next calibration.
    pub fn withdraw(&mut self) {
        self.clear_grant();
        self.previous_position = None;
        self.guard.correct(self.position, Instant::now());
        // The speed falls to 0, which the program sends as a stop.
        self.hold_stop();
    }

    /// Holds a stop at the current point for a moving player, for the
    /// update gate to send; a gap without input never stops one.
    fn hold_stop(&mut self) {
        self.held = self.stop_pending().then_some(PositionPacket {
            spawn_id: self.spawn_id,
            // The counter is the send's own, set as the held sample goes out.
            sequence: 0,
            position: self.position,
            delta: [0.0; 3],
            animation: 0,
            delta_heading: 0,
        });
        self.moving = false;
        self.travelling = false;
    }

    /// Latest accepted world position, without implying a server acknowledgment.
    #[must_use]
    pub const fn position(&self) -> Position {
        self.position
    }

    /// Report this admitted player's accepted origin on crossing Titanium's
    /// underworld threshold. Neither a target nor a destination is supplied.
    ///
    /// # Errors
    /// Rejects an invalid threshold or body, and a player still above the threshold.
    pub fn titanium_underworld_report(&self, lowest: f32, stand: f32) -> Result<EncodedCommand> {
        ensure!(
            lowest.is_finite() && stand.is_finite() && stand > 0.,
            "invalid underworld geometry"
        );
        ensure!(
            self.position.z - stand < lowest,
            "the player is above the zone's underworld"
        );
        let mut body = u32::from(self.spawn_id).to_le_bytes().to_vec();
        for coordinate in [self.position.x, self.position.y, self.position.z] {
            body.extend_from_slice(&coordinate.to_le_bytes());
        }
        Ok(EncodedCommand {
            opcode: 0x7186,
            body,
        })
    }

    /// The movement segment the host's boundary observation can still name.
    #[must_use]
    pub fn pad_approach(&self, created: Instant) -> Option<Position> {
        self.previous_position.filter(|_| {
            !self.suspended && created > self.guard.sampled && created > self.guard.input_epoch
        })
    }

    /// Submit the entry report and stage the landing for the ordinary update
    /// gate. The caller must corroborate the current WLD entry with
    /// [`Self::pad_approach`] and apply its server-specific policy.
    ///
    /// # Errors
    /// Rejects stale placement and invalid samples. A failed entry send
    /// preserves the previous motion state.
    pub fn cross_pad(
        &mut self,
        pad: crate::zoning::LocalPad,
        created: Instant,
        now: Instant,
        send_entry: impl FnOnce(&PositionPacket) -> Result<()>,
    ) -> Result<u64> {
        ensure!(
            self.pad_approach(created).is_some() && self.position == pad.entry(),
            "pad entry is no longer current"
        );
        // Entering the pad's region and finding its zone is this one record
        // two entries (causes 4 and 5, 0x48b60e and 0x48b647), and the warp
        // one more at the old place before its update copies the counter.
        let mut counter = self.counter;
        counter.zone_line_region();
        counter.before_warp();
        let still = PositionPacket {
            spawn_id: self.spawn_id,
            sequence: counter.value(now),
            position: self.position,
            delta: [0.0; 3],
            animation: 0,
            delta_heading: 0,
        };
        let entry = PositionPacket {
            sequence: counter.value(now),
            ..self
                .held
                .or(self.last_update)
                .filter(|sample| sample.position == self.position)
                .unwrap_or(still)
        };
        let landing = PositionPacket {
            position: pad.landing(),
            ..still
        };
        let revision = self
            .pad_revision
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("pad revision exhausted"))?;
        let pending = PendingPad {
            revision,
            created,
            entry,
            velocity_scale: self.calibration.map_or(0.0, |motion| motion.velocity_scale),
            rise: self.guard.jump.map_or(0.0, |(speed, _)| speed),
        };
        landing.check()?;
        entry.check()?;
        send_entry(&entry)?;

        // The 0x48aaa6 branch submits entry outside the ordinary gate.
        // Keep the existing periodic deadline for the landing or movement from it.
        let (here, base) = (self.position, self.counter.value(now));
        self.correct(landing.position, now)?;
        // Local pads preserve the client's wet state, unlike a server reset.
        self.wet.invalidate();
        // The history keeps the same entries in the same order: the region's
        // two at the old place (without the lift, inferred), the warp's frame
        // there, the entry update, and the landing.
        self.record_entry(causes::ZONE_LINE, here, base, now);
        self.record_entry(causes::SAME_ZONE, here, base.wrapping_add(1), now);
        self.record_entry(causes::FRAME, here, base.wrapping_add(2), now);
        self.record_entry(causes::UPDATE, entry.position, entry.sequence, now);
        self.record_entry(
            causes::LANDING,
            landing.position,
            entry.sequence.wrapping_add(1),
            now,
        );
        counter.sent(entry.sequence);
        counter.after_warp();
        self.counter = counter;
        self.last_update = Some(PositionPacket {
            sequence: 0,
            ..entry
        });
        self.held = None;
        self.pad_revision = revision;
        self.pad_arrival = Some(pending);
        self.moving = false;
        self.travelling = false;
        Ok(revision)
    }

    /// Completes the one pending pad floor step, without sending or changing
    /// the ordinary update deadline/counter. Geometry is the host's claim;
    /// only this verified pad may use its cached floor outside ordinary climb.
    ///
    /// # Errors
    /// Rejects stale/admission-mismatched/duplicate completions, invalid body
    /// observations, a floor above the probe and a result outside fixed bounds.
    /// Refusal leaves a current token unconsumed: a corrected observation can
    /// retry it. If the host cannot supply one, it must offer disconnect and
    /// re-entry rather than silently leaving its user in a movement wait.
    pub fn finish_pad(
        &mut self,
        session_id: u64,
        revision: u64,
        step: crate::zoning::PadArrivalStep,
        created: Instant,
        now: Instant,
    ) -> Result<crate::zoning::LocalPadCompletion> {
        ensure!(
            !self.suspended && session_id == self.guard.session_id,
            "pad completion outside admission"
        );
        let pending = self
            .pad_arrival
            .ok_or_else(|| anyhow::anyhow!("no pending pad arrival"))?;
        ensure!(
            revision == pending.revision && created >= pending.created && created <= now,
            "stale pad completion"
        );
        ensure!(
            step.stand_height.is_finite()
                && step.stand_height > 0.0
                && step.vertical_speed.is_finite(),
            "invalid pad body observation"
        );
        ensure!(
            step.floor
                .is_none_or(|floor| floor.is_finite() && floor <= self.position.z + 1.001),
            "pad floor is above its probe"
        );
        let floor = step
            .floor
            .filter(|floor| *floor > self.position.z - step.stand_height);
        let position = Position {
            z: floor.map_or(self.position.z, |floor| floor + step.stand_height),
            ..self.position
        };
        ensure!(
            self.guard
                .bounds
                .is_none_or(|bounds| bounds.contains(position)),
            "pad completion outside movement bounds"
        );
        let vertical = if floor.is_some() {
            0.0
        } else {
            step.vertical_speed
        };
        ensure!(
            vertical >= -self.guard.fall_speed && vertical <= pending.rise,
            "pad vertical speed exceeds preceding motion"
        );
        let sample = PositionPacket {
            position,
            delta: [
                pending.entry.delta[0],
                pending.entry.delta[1],
                vertical * pending.velocity_scale,
            ],
            sequence: 0,
            ..pending.entry
        };
        sample.check()?;
        let crossing = crate::zoning::LocalPadCrossing {
            session_id,
            spawn_id: self.spawn_id,
            revision,
            entry: pending.entry.position,
            landing: self.position,
        };
        self.position = position;
        self.guard.position = position;
        self.guard.sampled = created;
        self.guard.input_epoch = created;
        // Reuse the ordinary bound for a body already rising, from its
        // measured velocity here. Do not restart a jump or change its rules.
        self.guard.surfacing = (vertical > 0.0).then_some((created, vertical));
        self.held = Some(sample);
        self.pad_arrival = None;
        Ok(crate::zoning::LocalPadCompletion { crossing, position })
    }

    /// When the rider's account with lift `door` began
    /// ([`super::MovementGuard::lift_since`]).
    #[must_use]
    pub fn lift_since(&self, door: u8) -> Instant {
        self.guard.lift_since(door)
    }

    /// Lets the next sample also rise what is left of how far the lift its
    /// request names has risen ([`super::MovementGuard::allow_lift_rise`]).
    pub fn allow_lift_rise(&mut self, lift: Option<(u8, f32)>) {
        if lift.is_some() {
            self.wet.invalidate();
        }
        self.guard.allow_lift_rise(lift);
    }

    /// Supplies the session-verified pose of the named carrier report.
    pub fn allow_carrier(&mut self, pose: Option<(super::CarrierSample, Position)>) {
        if pose.is_some() {
            self.wet.invalidate();
        }
        self.guard.allow_carrier(pose);
    }

    /// When the last accepted sample was made, where the next one's interval
    /// starts.
    #[must_use]
    pub const fn sampled(&self) -> Instant {
        self.guard.sampled()
    }

    /// Whether the rider keeps its place on its already accepted carrier,
    /// whichever way it faces: the carrier's travel is all that moves it.
    /// Resolve the new pose from the received report at the proposal time.
    /// A turn there is a turn in place, as on the ground: Titanium's turn
    /// keys only rotate a seated player (0x4a2019, 0x4a2347), aboard or not.
    #[must_use]
    pub fn rider_keeps_place(
        &self,
        request: Stamped<&MovementRequest>,
        carriers: &super::Carriers,
    ) -> bool {
        let Stamped { stamp, command } = request;
        if stamp.session_id != self.guard.session_id
            || stamp.created <= self.sampled()
            || command.mode != MovementMode::Forward
            || command.vertical_speed.is_some()
        {
            return false;
        }
        let (Some(super::Support::Spawn(sample)), Some((old, old_pose))) =
            (command.support, self.guard.carrier)
        else {
            return false;
        };
        if old.spawn_id != sample.spawn_id || old.incarnation != sample.incarnation {
            return false;
        }
        let Some(pose) = carriers.pose(sample, stamp.created) else {
            return false;
        };
        let from = super::carrier_local(old_pose, self.position());
        let to = super::carrier_local(pose, command.position);
        // The same sub-millimetric round-trip tolerance used by is_passive.
        (to.x - from.x).abs() < 0.001
            && (to.y - from.y).abs() < 0.001
            && (to.z - from.z).abs() < 0.001
    }

    /// Stops voluntary motion at the current owner point without revoking
    /// speed prerequisites, a prior jump, gravity or server corrections.
    /// Replace any paced moving update with its stationary stop; the normal
    /// update gate still decides when that existing position sample is sent.
    pub fn stop_voluntary(&mut self) {
        self.wet.invalidate();
        self.guard.clear_shoreline();
        self.hold_stop();
    }

    /// Whether a proposal contains only passive vertical motion. A rise
    /// must fit a jump already announced by this owner, or the lift the
    /// request stands on ([`Self::allow_lift_rise`]); no new climb or
    /// jump allowance is created. Normal sample checks still apply.
    #[must_use]
    #[allow(
        clippy::float_cmp,
        reason = "Passive movement preserves exact horizontal coordinates and heading"
    )]
    pub fn is_passive(&self, request: Stamped<&MovementRequest>) -> bool {
        let Stamped {
            stamp,
            command: request,
        } = request;
        let (from, to) = self.guard.comparison(request);
        let carrier = matches!(request.support, Some(super::Support::Spawn(_)));
        let close = |a: f32, b: f32| {
            if carrier {
                (a - b).abs() < 0.001
            } else {
                a == b
            }
        };
        if !close(to.x, from.x)
            || !close(to.y, from.y)
            || !close(super::carriers::heading_arc(from.heading, to.heading), 0.0)
        {
            return false;
        }
        if matches!(request.mode, MovementMode::Shoreline(_)) {
            return false;
        }
        if request.mode == MovementMode::Swim {
            return request.position.z == self.position.z;
        }
        let elapsed = self.guard.interval(stamp.created);
        let rise = self.guard.jumped_at.map_or(0.0, |start| {
            let (from, to) = match start {
                super::JumpStart::Next => (0.0, elapsed),
                super::JumpStart::At(at) => {
                    let to = stamp.created.saturating_duration_since(at).as_secs_f32();
                    ((to - elapsed).max(0.0), to)
                }
            };
            self.guard.jump_rise(from, to)
        });
        to.z <= from.z
            + rise
            + self.guard.lift_rise_for(request)
            + if carrier { 0.001 } else { 0.0 }
    }

    /// Resumes stationary heartbeats after a denied transfer; walking stays disabled.
    pub fn resume_stationary(&mut self, now: Instant) {
        self.suspended = false;
        self.clear_grant();
        self.held = None;
        self.previous_position = None;
        self.moving = false;
        self.travelling = false;
        self.guard.correct(self.position, now);
    }

    /// Submits motion and commits position/counters only after transport success.
    ///
    /// # Errors
    /// Rejects stale, uncalibrated, suspended, excessive or invalid motion.
    /// Transport failures preserve timing, position and sequence for a retry.
    pub fn send_move(
        &mut self,
        request: Stamped<&MovementRequest>,
        now: Instant,
        send: impl FnOnce(&EncodedCommand) -> Result<()>,
    ) -> Result<()> {
        self.send_move_sample(request, now, |sample| send(&sample.packet()?))
    }

    /// As [`Self::send_move`], handing the checked sample to `send` for a
    /// client generation to encode; state commits only after `send` succeeds.
    ///
    /// # Errors
    /// Rejects stale, uncalibrated, suspended, excessive or invalid motion,
    /// and propagates whatever `send` returns.
    pub fn send_move_sample(
        &mut self,
        request: Stamped<&MovementRequest>,
        now: Instant,
        send: impl FnOnce(&PositionPacket) -> Result<()>,
    ) -> Result<()> {
        self.prepare_move_sample(request.stamp, request.command, now)?
            .submit(send)
    }

    /// Retains a genuinely observed change of input as a request for the next
    /// ordinary report, independently of position admission: `held` says
    /// whether the keys of `mode` are down.
    ///
    /// A short press/release inside the minimum movement interval must not lose
    /// its real request when the latest state is already stopped. This observes
    /// the existing native input/timer rule only: no position is accepted, no
    /// sample is encoded, and nothing is sent here. The host must subsequently
    /// supply its current collision-resolved state through
    /// [`Self::try_send_ground_sample`], waiting when its real stamp is too early.
    ///
    /// # Errors
    /// Rejects withdrawn, suspended, foreign or stale input.
    pub fn observe_ground_input(
        &mut self,
        stamp: Stamp,
        mode: MovementMode,
        held: bool,
        now: Instant,
    ) -> Result<()> {
        let Stamp {
            session_id,
            created,
        } = stamp;
        ensure!(
            !self.suspended
                && self.pad_arrival.is_none()
                && self.granted()
                && self.hold == Hold::None,
            "ground input is unavailable"
        );
        ensure!(
            session_id == self.guard.session_id,
            "movement belongs to an old zone session"
        );
        ensure!(
            created >= self.guard.input_epoch
                && created >= self.guard.sampled
                && self.ground_waiting.is_none_or(|waiting| created >= waiting)
                && created <= now
                && now.duration_since(created) <= super::SAMPLE_FRESHNESS,
            "stale ground input"
        );
        // A change made in place since the last accepted sample is not a
        // reason to refuse: the input is read against the grant in force
        // when it was made, as the sample it leads to is.
        let (along, diagonal) = mode.parts();
        let animation = self
            .in_force_at(created)
            .filter(|_| held)
            .and_then(|grant| Rates::of(grant, along, diagonal).ok())
            .map_or(0, |rates| rates.animation);
        if let Some(UpdateGate::Flagged { rule, .. }) = self.gate {
            self.flags
                .observe_input(animation, now, &rule, held && mode.strafes());
        }
        Ok(())
    }

    /// Samples a geometry-owning host's current ordinary ground state, whichever
    /// way the player walks: the request's mode names the movement whose keys
    /// are down, or were last, and the state says whether they are.
    ///
    /// The host gives every frame it simulates, in order. Each is held to the
    /// program's own step (`eqgame.exe` 0x4bfe0f): 0.625 of the last frame's
    /// speed and 0.375 of what the session's grant lets the held movement
    /// reach, nothing with no key down. A sample goes no further than the
    /// frames since the last accepted one could, each at that speed for its
    /// own time. The first frame after a step of another kind starts from that
    /// step's own speed; after a correction, a new admission or a root, from
    /// rest. A frame that repeats the last one's place and velocity is a wait
    /// and passes. Velocity is packed with the existing generation-specific
    /// conversion, and the held movement chooses the calibrated forward field
    /// even when interval travel differs.
    ///
    /// A too-early genuine observation waits without changing accepted state; the
    /// host must supply a fresh current observation, not relabel this one's time.
    /// The ordinary native report gate remains in force. A successful local
    /// admission neither forces a packet nor acknowledges server delivery.
    ///
    /// # Errors
    /// Rejects stale, unsupported or excessive state, and failed transport.
    /// Known carrier, jump and water intervals retain the existing request
    /// path. A frame goes by the grant in force when it was made, or by a
    /// faster one replaced in place up to 250 ms before it, which the host may
    /// not have heard of yet; a root counts at once.
    /// This method certifies no geometry.
    pub fn try_send_ground_sample(
        &mut self,
        request: Stamped<&MovementRequest>,
        state: GroundState,
        now: Instant,
        send: impl FnOnce(&PositionPacket) -> Result<()>,
    ) -> Result<GroundSampleResult> {
        let Stamped {
            stamp,
            command: request,
        } = request;
        ensure!(!self.suspended, "movement session is suspended");
        ensure!(self.pad_arrival.is_none(), "pad arrival physics is pending");
        ensure!(self.granted(), "player input is withdrawn");
        ensure!(self.hold == Hold::None, "current ground input is held");
        ensure!(
            request.mode.walks()
                && request.support.is_none()
                && request.vertical_speed.is_none()
                && !self.options.fly
                && self.guard.jumped_at.is_none()
                && !self.guard.previous_swim,
            "current ground state requires ordinary walking without moving support"
        );
        self.guard.check_current(stamp, request, now)?;
        ensure!(
            stamp.created >= self.guard.sampled,
            "ground frame predates accepted motion"
        );
        ensure!(
            self.ground_waiting
                .is_none_or(|waiting| stamp.created >= waiting),
            "ground frame predates a newer observation"
        );
        let steady = if state.held() {
            self.steady_speed(stamp.created, request.mode)
        } else {
            0.0
        };
        let frames = self.ground_frames.step(
            [request.position.x, request.position.y, request.position.z],
            state,
            steady,
            self.guard.interval(stamp.created),
        )?;
        if !self.guard.sample_interval_ready(stamp.created) {
            self.ground_frames = frames;
            // Equal facts do not strand an admitted rest state behind
            // redundant observations inside the minimum interval.
            self.ground_waiting = (self.position != request.position
                || self.current_ground != Some(state))
            .then_some(stamp.created);
            return Ok(GroundSampleResult::WaitingForInterval);
        }
        self.prepare_move_sample_with_state(stamp, request, now, Some((state, frames)))?
            .submit(send)?;
        Ok(GroundSampleResult::Accepted)
    }

    /// The speed a held `mode` leads to in the end for a ground frame made at
    /// `created`: by the grant in force then, or a faster one that ended at
    /// most [`GRANT_NOTICE`] before. No grant from before a root counts, and
    /// none counts during one.
    fn steady_speed(&self, created: Instant, mode: MovementMode) -> f32 {
        let (along, diagonal) = mode.parts();
        let mut fastest = 0.0_f32;
        let current = std::iter::once(Earlier {
            until: created,
            grant: self.calibration,
            run: self.options.run_speed_multiplier,
        });
        for Earlier { until, grant, run } in self.earlier.iter().copied().chain(current) {
            if until + GRANT_NOTICE >= created {
                fastest = grant.map_or(0.0, |grant| {
                    let rates = Rates::of(grant, along, diagonal).ok();
                    fastest.max(rates.map_or(0.0, |r| r.across(run_multiplier(run, along))))
                });
            }
            if until >= created {
                break;
            }
        }
        fastest
    }

    /// The latest owned horizontal swim basis, not an assertion that the host
    /// matched its reset. This path is inert until a client verifies the same
    /// real reset and retains complete ordinary wet controls from that point.
    #[must_use]
    pub fn swim_basis(&self) -> Option<super::SwimBasis> {
        (self.swimming
            && self.heading_snapshots
            && self.granted()
            && !self.rooted
            && !self.options.fly
            && self.hold == Hold::None)
            .then(|| self.wet.basis(self.guard.session_id))
            .flatten()
    }

    /// Withdraw continuity before an unobserved input, clipping, water entry,
    /// ownership seam or incomplete interval. This never creates a new anchor.
    pub fn withdraw_swim_controls(&mut self) {
        self.wet.invalidate();
    }

    /// Validates ordinary water input from an independently matched reset and
    /// the last accepted state. Unknown/withdrawn controls, an uncertain entry,
    /// or an unexplained legacy optional tape uses the existing checks and earns
    /// no replay state. A physical scene tape must match its complete path;
    /// failure refuses that trial before the caller returns to ordinary Move.
    /// Vertical bounds and report cadence remain unchanged.
    /// Only a matching local acceptance commits the trial; no packet ACK is
    /// inferred. The typed ordinary producer records actual integrator calls.
    ///
    /// # Errors
    /// Returns the ordinary movement/transport errors if that guarded path fails.
    pub fn send_swim_sample(
        &mut self,
        request: Stamped<&MovementRequest>,
        controls: Option<&super::SwimControls>,
        now: Instant,
        send: impl FnOnce(&PositionPacket) -> Result<()>,
    ) -> Result<()> {
        let Stamped {
            stamp,
            command: request,
        } = request;
        // A retired input cannot withdraw a newer corrected/reset basis.
        // These are the same ordinary admission/freshness/spacing checks,
        // performed before any continuity bookkeeping is invalidated.
        self.guard.check_current(stamp, request, now)?;
        ensure!(
            self.guard.sample_interval_ready(stamp.created),
            "movement samples arrive too frequently"
        );
        let replay = controls.map(|controls| self.swim_trial(stamp, request, controls));
        let wet = match replay {
            Some(Ok(trial)) => Some(trial),
            Some(Err(reason)) if controls.is_some_and(super::SwimControls::uses_scene) => {
                // A complete-frame scene producer must not present an interior
                // path when only its endpoint passed the legacy guard. Refuse
                // this trial; its caller can hand back to ordinary Move. Unknown
                // entry and legacy optional tapes keep their existing fallback.
                self.wet.invalidate();
                return Err(reason);
            }
            Some(Err(_)) | None => None,
        };
        if wet.is_none() {
            self.wet.invalidate();
        }
        self.prepare_move_sample_with_wet(stamp, request, now, None, wet)?
            .submit(send)
    }

    /// Read-only diagnostic of ordinary replay eligibility and endpoint match.
    /// This neither admits a proposal nor commits state, sends a packet, or
    /// replaces the full movement/control/timing checks in `send_swim_sample`.
    /// No diagnostics are emitted unless the caller explicitly requests them.
    ///
    /// # Errors
    /// Identifies unavailable continuity, controls, calibration or an unmatched
    /// endpoint. Scene replay also checks Z. Success is only a replay match,
    /// not movement approval.
    pub fn inspect_swim_replay(
        &self,
        request: Stamped<&MovementRequest>,
        controls: &super::SwimControls,
    ) -> Result<()> {
        self.swim_trial(request.stamp, request.command, controls)
            .map(|_| ())
    }

    fn swim_trial(
        &self,
        stamp: Stamp,
        request: &MovementRequest,
        controls: &super::SwimControls,
    ) -> Result<super::swim_scene::Trial> {
        ensure!(
            request.mode == MovementMode::Swim && request.support.is_none(),
            "swim replay requires ordinary unsupported water motion"
        );
        ensure!(
            self.swimming
                && self.heading_snapshots
                && !self.rooted
                && self.hold == Hold::None
                && !self.options.fly
                && self.guard.carrier_pose.is_none(),
            "ordinary swim replay is currently unavailable"
        );
        ensure!(
            !self
                .earlier
                .iter()
                .any(|earlier| earlier.until > self.guard.sampled),
            "swim calibration crosses the pending interval"
        );
        let calibration = self
            .calibration
            .ok_or_else(|| anyhow::anyhow!("missing swim calibration"))?;
        let (velocity, expected) = self.wet.trial(
            self.guard.session_id,
            controls,
            calibration,
            request.position.heading,
            stamp.created,
            self.guard.sampled,
            [self.position.x, self.position.y, self.position.z],
        )?;
        let mut error = (request.position.x - self.position.x - expected[0])
            .hypot(request.position.y - self.position.y - expected[1]);
        if velocity.scene.is_some() {
            error = error.hypot(request.position.z - self.position.z - expected[2]);
        }
        if velocity.scene.is_some() {
            ensure!(
                error <= 0.01,
                "native swim scene endpoint differs by {error}"
            );
        } else {
            ensure!(
                error <= 0.01,
                "native swim horizontal endpoint differs by {error}"
            );
        }
        Ok(velocity)
    }

    fn prepare_move_sample(
        &mut self,
        stamp: Stamp,
        request: &MovementRequest,
        now: Instant,
    ) -> Result<PreparedMove<'_>> {
        self.prepare_move_sample_with_state(stamp, request, now, None)
    }

    /// Materialize and check exactly one immutable sample and release decision.
    /// No owner state changes before submission. The exclusive owner borrow
    /// prevents re-entrant motion changes during the existing send callback.
    /// Body/scene authority is not owned or certified by this local plan.
    #[allow(
        clippy::float_cmp,
        clippy::too_many_lines,
        reason = "One prepare/validate/encode transaction, with exact withdrawn coordinates"
    )]
    fn prepare_move_sample_with_state(
        &mut self,
        stamp: Stamp,
        request: &MovementRequest,
        now: Instant,
        state: Option<(GroundState, GroundFrames)>,
    ) -> Result<PreparedMove<'_>> {
        self.prepare_move_sample_with_wet(stamp, request, now, state, None)
    }

    #[allow(
        clippy::float_cmp,
        clippy::too_many_lines,
        reason = "One checked prepare/encode transaction, retaining exact coordinates"
    )]
    fn prepare_move_sample_with_wet(
        &mut self,
        stamp: Stamp,
        request: &MovementRequest,
        now: Instant,
        state: Option<(GroundState, GroundFrames)>,
        wet: Option<super::swim_scene::Trial>,
    ) -> Result<PreparedMove<'_>> {
        ensure!(!self.suspended, "movement session is suspended");
        ensure!(self.pad_arrival.is_none(), "pad arrival physics is pending");
        ensure!(
            request.mode != MovementMode::Fall || self.falls,
            "falling is not enabled for this server"
        );
        // Without player input, only descent or passive support motion is
        // allowed. Ordinary descent keeps exact XY and heading; a carrier
        // cannot turn this permission into voluntary input.
        if !self.granted() {
            let passive = match request.support {
                Some(super::Support::Spawn(sample)) => {
                    // A verified carrier can move the world point without
                    // giving the rider voluntary movement.
                    self.guard
                        .carrier_pose
                        .is_some_and(|(named, _)| named == sample)
                        && matches!(request.mode, MovementMode::Fall | MovementMode::Forward)
                        && self.is_passive(stamp.on(request))
                }
                _ => {
                    request.position.x == self.position.x
                        && request.position.y == self.position.y
                        && request.position.heading == self.position.heading
                        && match request.mode {
                            MovementMode::Fall => request.position.z <= self.position.z,
                            // A lift may still carry a player who can't move,
                            // and one stopped at the top holds them there.
                            MovementMode::Forward => {
                                request.support.is_some()
                                    && request.position.z
                                        <= self.position.z + self.guard.lift_rise()
                            }
                            _ => false,
                        }
                }
            };
            ensure!(
                passive,
                "player input is withdrawn; only vertical descent is allowed"
            );
        }
        let mut guard = self.guard.clone();
        let (along, diagonal) = request.mode.parts();
        let snapshot = request.heading == HeadingUpdate::Snapshot;
        ensure!(
            !snapshot || self.heading_snapshots,
            "absolute heading snapshots require Titanium movement"
        );
        ensure!(
            !snapshot || (0.0..512.0).contains(&request.position.heading),
            "heading snapshot is outside the canonical turn"
        );
        if diagonal.is_some() {
            ensure!(
                !self.options.fly,
                "diagonal movement requires a grounded mode"
            );
        }
        let current = if self.rooted {
            // Rooted, every mode is granted at no speed, a diagonal too.
            Rates {
                lateral: diagonal.map(|_| 0.0),
                swim_caps: self.rooted_water.map(|swim| swim.caps_with(0.0, 0.0)),
                ..Rates::ROOTED
            }
        } else if let Some(calibration) = self.calibration {
            Rates::of(calibration, along, diagonal)?
        } else {
            ensure!(diagonal.is_none(), "diagonal movement is not calibrated");
            Rates::ROOTED
        };
        // The ordinary request's derived velocity and turn rate cover this
        // interval. A current ground-state sample supplies its owned velocity
        // below, while retaining the same position/heading budget.
        let elapsed = guard.interval(stamp.created);
        let rates = self.over_interval(current, stamp.created, elapsed, along, diagonal);
        let Rates {
            speed,
            velocity_scale,
            animation,
            lateral: lateral_rate,
            swim_backward,
            swim_caps,
        } = rates;
        // Switching mode changes the per-sample limit without resetting input expiry
        // or granting a new time budget. The clone is committed only after send succeeds.
        let run_speed_multiplier = run_multiplier(self.options.run_speed_multiplier, along);
        let across = Across {
            lateral: lateral_rate,
            frames: state.map(|(_, frames)| frames.reach()),
        };
        guard.speed = Some(speed);
        let swimming = request.mode.is_water_motion();
        // The host's speed in the air on land, bounded by what the program
        // could reach: up to the jump's take-off speed (the generation's
        // read jump, 0 without one) and down to the fall's limit (derived
        // from the programs' gravity, [`super::fall_speed`]). Flight and the
        // water send their own; a generation that doesn't send it, none.
        let airborne = match request.vertical_speed {
            Some(vertical) if self.airborne_speed && !swimming && !self.options.fly => {
                ensure!(vertical.is_finite(), "non-finite vertical speed");
                let rise = guard.jump.map_or(0.0, |(take_off, _)| take_off);
                Some(vertical.clamp(-guard.fall_speed, rise))
            }
            _ => None,
        };
        let (from_heading, to_heading) = guard.own_headings(request);
        let displacement = guard.accept_with_modes(
            stamp,
            request,
            now,
            run_speed_multiplier,
            across,
            (
                self.swimming,
                if wet.is_some() { None } else { swim_backward },
                swim_caps,
            ),
        )?;
        // Following a slope has no vertical stroke. Titanium builds the
        // update from the actor's own three velocity fields (0x465244, read
        // R49-27 (c)): a swim stroke's, and in the air on land the jump's
        // or fall's vertical speed at that moment, which other clients'
        // pickers read for the rise and fall poses (0x44fa8f). Its kept
        // recordings show that speed, and 0 on every grounded update and on
        // the landing (capture-derived, recording checklist 6.617). Small
        // values the program sends over bumpy ground are not sent here, a
        // departure (6.617); flight sends none, unread (6.617). A still
        // rider's own z is 0 (6.470).
        let delta = guard.shoreline_velocity.unwrap_or([
            displacement[0] / elapsed * velocity_scale,
            displacement[1] / elapsed * velocity_scale,
            if swimming {
                displacement[2] / elapsed * velocity_scale
            } else {
                airborne.map_or(0.0, |speed| speed * velocity_scale)
            },
        ]);
        let moving = displacement
            .iter()
            .take(if swimming { 3 } else { 2 })
            .any(|d| d.abs() > f32::EPSILON);
        let ground_frames = if let Some((_, frames)) = state {
            frames.accepted()
        } else {
            // Only rounding makes an accepted step faster than its grant.
            GroundFrames::after_step(
                (displacement[0].hypot(displacement[1]) / elapsed)
                    .min(rates.across(run_speed_multiplier)),
            )
        };
        let (delta, animation, moving) = if let Some((state, _)) = state {
            let animation = if state.held() { animation } else { 0 };
            (
                state.wire(velocity_scale),
                animation,
                animation != 0 || state.velocity().iter().any(|v| *v != 0.0),
            )
        } else {
            (delta, if moving { animation } else { 0 }, moving)
        };
        // Absolute heading and continuing yaw are independent fields.
        let turn = if snapshot {
            0
        } else {
            heading_velocity(from_heading, to_heading, elapsed)?
        };
        let sample = PositionPacket {
            spawn_id: self.spawn_id,
            sequence: self.counter.value(now),
            position: request.position,
            delta,
            animation,
            delta_heading: turn,
        };
        sample.check()?;
        let mut flags = self.flags.clone();
        let world_turn =
            super::carriers::heading_arc(self.position.heading, request.position.heading);
        let own_turn = super::carriers::heading_arc(from_heading, to_heading);
        flags.carried_turn(world_turn - own_turn);
        let strafing = request.mode.strafes() && state.is_none_or(|(state, _)| state.held());
        let release = self.release(&sample, &mut flags, now, strafing)?;
        let history = request
            .history
            .as_ref()
            .map(|path| {
                ensure!(
                    !swimming && !self.options.fly && request.support.is_none(),
                    "movement history path requires ordinary unsupported motion"
                );
                let points = path.points();
                let same_place = |a: Position, b: Position| (a.x, a.y, a.z) == (b.x, b.y, b.z);
                ensure!(
                    points
                        .first()
                        .zip(points.last())
                        .is_some_and(|(first, last)| {
                            same_place(first.position, self.position)
                                && same_place(last.position, request.position)
                        }),
                    "movement history path endpoints do not match"
                );
                ensure!(
                    path.duration().as_secs_f32() <= elapsed + f32::EPSILON,
                    "movement history path exceeds accepted time"
                );
                // Every vertex must fit the proposal's existing guard/budget.
                // These clones certify no collision geometry and commit no
                // intermediate movement, time, jump state or update flag.
                for point in points.iter().skip(1).take(points.len() - 2) {
                    let mut vertex = request.clone();
                    vertex.position = point.position;
                    vertex.history = None;
                    let mut checked = self.guard.clone();
                    checked.speed = Some(speed);
                    checked
                        .accept_with_modes(
                            stamp,
                            &vertex,
                            now,
                            run_speed_multiplier,
                            across,
                            (self.swimming, swim_backward, swim_caps),
                        )
                        .map_err(|reason| anyhow::anyhow!("movement history vertex: {reason}"))?;
                }
                let travel: f32 = points
                    .iter()
                    .zip(points.iter().skip(1))
                    .map(|(from, to)| {
                        (to.position.x - from.position.x).hypot(to.position.y - from.position.y)
                    })
                    .sum();
                let budget = across
                    .frames
                    .unwrap_or(speed * run_speed_multiplier.factor() * elapsed);
                ensure!(
                    travel <= budget + 0.01,
                    "movement history path exceeds horizontal time budget"
                );
                let start = stamp
                    .created
                    .checked_sub(path.duration())
                    .ok_or_else(|| anyhow::anyhow!("movement history path has no start time"))?;
                Ok((path.clone(), start))
            })
            .transpose();
        Ok(PreparedMove {
            owner: self,
            guard,
            flags,
            sample,
            release,
            now,
            moving: moving || turn != 0,
            travelling: moving,
            history,
            ground: state.map(|(state, _)| state),
            ground_frames,
            wet,
        })
    }

    /// The rates over a sample's interval, `elapsed` seconds up to
    /// `created`: each grant in force in it counts for its own span, so the
    /// allowance is exact across changes made in place. A mode an earlier
    /// grant did not take counts as rooted there, the slower side. The
    /// update carries what the grant in force at `created` sends.
    fn over_interval(
        &self,
        current: Rates,
        created: Instant,
        elapsed: f32,
        along: MovementMode,
        diagonal: Option<super::GroundedDiagonal>,
    ) -> Rates {
        if self
            .earlier
            .iter()
            .all(|earlier| earlier.until <= self.guard.sampled)
            || elapsed <= 0.0
        {
            return current;
        }
        let start = created
            .checked_sub(Duration::from_secs_f32(elapsed))
            .unwrap_or(created);
        // The guard takes the whole sample at the option in force now, over
        // the ground alone, so an earlier span counts by its share of that. A
        // host builds the sample under way at one option, so the faster of
        // the two holds. Flight's climb goes by the same speed and takes no
        // option.
        let now = run_multiplier(self.options.run_speed_multiplier, along).factor();
        let rates = |earlier: &Earlier| {
            let rates = earlier
                .grant
                .and_then(|grant| Rates::of(grant, along, diagonal).ok())
                .unwrap_or(Rates::ROOTED);
            let then = if self.options.fly {
                now
            } else {
                run_multiplier(earlier.run, along).factor().max(now)
            };
            Rates {
                speed: rates.speed * (then / now),
                ..rates
            }
        };
        let spans = self
            .earlier
            .iter()
            .map(|earlier| (earlier.until, rates(earlier)))
            .chain(std::iter::once((created, current)));
        let (mut speed, mut lateral, mut backing) = (0.0, 0.0, 0.0);
        let mut backing_bound = false;
        // A rooted span adds no water travel; the caps hold where the grant
        // at `created` has them.
        let mut caps = super::water::WetCaps {
            horizontal: 0.0,
            up: 0.0,
            down: 0.0,
            frame: 0.0,
        };
        let mut from = start;
        let mut at_created = current;
        for (until, span) in spans {
            let to = until.min(created);
            if to > from {
                let share = to.duration_since(from).as_secs_f32() / elapsed;
                speed += span.speed * share;
                lateral += span.lateral.unwrap_or(0.0) * share;
                backing_bound |= span.swim_backward.is_some();
                backing += span.swim_backward.unwrap_or(span.speed) * share;
                if let Some(span) = span.swim_caps {
                    caps.horizontal += span.horizontal * share;
                    caps.up += span.up * share;
                    caps.down += span.down * share;
                    caps.frame = caps.frame.max(span.frame);
                }
                from = to;
            }
            if until >= created {
                at_created = span;
                break;
            }
        }
        Rates {
            speed,
            velocity_scale: at_created.velocity_scale,
            animation: at_created.animation,
            lateral: diagonal.map(|_| lateral),
            swim_backward: backing_bound.then_some(backing),
            swim_caps: at_created.swim_caps.map(|_| caps),
        }
    }

    /// The grant in force at `created`, None while rooted: the first
    /// change made in place after the last accepted sample that ended at
    /// or after it, else the current one. The same span
    /// [`Self::over_interval`] takes the update's own fields from.
    fn in_force_at(&self, created: Instant) -> Option<MotionCalibration> {
        self.earlier
            .iter()
            .filter(|earlier| earlier.until > self.guard.sampled)
            .find(|earlier| earlier.until >= created)
            .map_or(self.calibration, |earlier| earlier.grant)
    }

    /// What the generation's gate does with an accepted sample at `now`;
    /// `flags` is the `EQMac` gate's state, committed by the caller.
    fn release(
        &self,
        sample: &PositionPacket,
        flags: &mut Flags,
        now: Instant,
        strafing: bool,
    ) -> Result<Release> {
        let since = now.saturating_duration_since(self.last_sent);
        Ok(match self.gate {
            None => Release::Send,
            Some(UpdateGate::Flagged { pack, rule }) => {
                flags.observe(sample, now, &rule, strafing);
                if flags.release(sample, since, pack, &rule)? {
                    Release::Send
                } else {
                    Release::Hold
                }
            }
        })
    }

    /// Sends a held sample once the spacing has passed, or a stationary
    /// player's heartbeat every [`super::STATIONARY_HEARTBEAT`]. A moving
    /// player stops only by the host's own zero request: a gap without
    /// input sends nothing new.
    ///
    /// # Errors
    /// Propagates encoding and transport failures without advancing state.
    pub fn tick(
        &mut self,
        now: Instant,
        send: impl FnOnce(&EncodedCommand) -> Result<()>,
    ) -> Result<bool> {
        self.tick_sample(now, |sample| send(&sample.packet()?))
    }

    /// As [`Self::tick`], handing the checked sample to `send` for a client
    /// generation to encode.
    ///
    /// # Errors
    /// Propagates check and send failures without advancing state.
    pub fn tick_sample(
        &mut self,
        now: Instant,
        send: impl FnOnce(&PositionPacket) -> Result<()>,
    ) -> Result<bool> {
        let since = now.saturating_duration_since(self.last_sent);
        if self.suspended {
            return Ok(false);
        }
        if self.pad_arrival.is_some() {
            // The normal timer still runs while its sample is unavailable.
            // Retain its due flag, without releasing the raw pad placement.
            if let Some(UpdateGate::Flagged { rule, .. }) = self.gate {
                self.flags.observe_tick(now, &rule);
            }
            return Ok(false);
        }
        let ground_interval =
            self.ground_waiting.is_some() && !self.guard.sample_interval_ready(now);
        if let Some(UpdateGate::Flagged { pack, rule }) = self.gate {
            match (self.hold, rule.frozen_spacing) {
                (Hold::Frozen, Some(spacing)) => {
                    return self.tick_frozen(now, since, (spacing, &rule), send);
                }
                (Hold::Stunned, _) if rule.stun_silent => return Ok(false),
                _ => {}
            }
            if ground_interval {
                self.flags.observe_tick(now, &rule);
                return Ok(false);
            }
            return self.tick_flagged(now, since, (pack, &rule), send);
        }
        if ground_interval {
            return Ok(false);
        }
        if let Some(held) = self.held {
            let sample = PositionPacket {
                sequence: self.counter.value(now),
                ..held
            };
            send(&sample)?;
            self.held = None;
            self.record_update(&sample, now);
            self.last_sent = now;
            self.last_update = Some(PositionPacket {
                sequence: 0,
                ..sample
            });
            return Ok(true);
        }
        // A moving player stops only by the host's own zero request: a gap
        // without input is a stall, which only delays the next update, as
        // the program's one loop does.
        if self.moving || since < super::STATIONARY_HEARTBEAT {
            return Ok(false);
        }
        let sample = PositionPacket {
            spawn_id: self.spawn_id,
            sequence: self.counter.value(now),
            position: self.position,
            delta: [0.0; 3],
            animation: 0,
            delta_heading: 0,
        };
        sample.check()?;
        send(&sample)?;
        self.record_update(&sample, now);
        self.last_sent = now;
        self.moving = false;
        self.travelling = false;
        self.last_update = Some(PositionPacket {
            sequence: 0,
            ..sample
        });
        Ok(true)
    }

    /// A frozen player's pass ([`FlagRule::frozen_spacing`]): only the timer
    /// marks an update due, and it carries the last counter written and
    /// records no history entry.
    fn tick_frozen(
        &mut self,
        now: Instant,
        since: Duration,
        (spacing, rule): (Duration, &FlagRule),
        send: impl FnOnce(&PositionPacket) -> Result<()>,
    ) -> Result<bool> {
        let mut flags = self.flags.clone();
        flags.observe_tick(now, rule);
        if !flags.release_frozen(since, spacing) {
            self.flags = flags;
            return Ok(false);
        }
        let sample = PositionPacket {
            spawn_id: self.spawn_id,
            sequence: self.counter.written(),
            position: self.position,
            delta: [0.0; 3],
            animation: 0,
            delta_heading: 0,
        };
        sample.check()?;
        send(&sample)?;
        self.flags = flags;
        // A frozen player moves for nobody, so any movement held back for
        // the gate is dropped rather than sent after the freeze.
        self.held = None;
        self.moving = false;
        self.travelling = false;
        self.last_sent = now;
        self.last_update = Some(PositionPacket {
            sequence: 0,
            ..sample
        });
        Ok(true)
    }

    /// A flagged gate's pass: the timer and the stop mark an update due,
    /// and the latest state goes out once the gate lets it.
    fn tick_flagged(
        &mut self,
        now: Instant,
        since: Duration,
        (pack, rule): (fn(&PositionPacket) -> Result<EncodedCommand>, &FlagRule),
        send: impl FnOnce(&PositionPacket) -> Result<()>,
    ) -> Result<bool> {
        let still = PositionPacket {
            spawn_id: self.spawn_id,
            sequence: self.counter.value(now),
            position: self.position,
            delta: [0.0; 3],
            animation: 0,
            delta_heading: 0,
        };
        let candidate = match self.held {
            Some(held) => PositionPacket {
                sequence: self.counter.value(now),
                ..held
            },
            // The latest move went out and the host's next has not come. A
            // moving player stops only by the host's own zero request; a
            // gap without input, however long, is a stall, which in the
            // program's one loop only delays the next update.
            None if self.moving => return Ok(false),
            None => still,
        };
        candidate.check()?;
        let mut flags = self.flags.clone();
        // A held strafe already marked its update due as it was accepted.
        flags.observe(&candidate, now, rule, false);
        let released = flags.release(&candidate, since, pack, rule)?;
        if released {
            send(&candidate)?;
            self.held = None;
            self.record_update(&candidate, now);
            self.last_sent = now;
            self.last_update = Some(PositionPacket {
                sequence: 0,
                ..candidate
            });
        }
        self.flags = flags;
        Ok(released)
    }

    /// Applies a server correction and revokes calibration and queued motion.
    ///
    /// # Errors
    /// Rejects invalid positions without changing accepted state.
    pub fn correct(&mut self, position: Position, now: Instant) -> Result<()> {
        PositionPacket {
            spawn_id: self.spawn_id,
            sequence: self.counter.value(now),
            position,
            delta: [0.0; 3],
            animation: 0,
            delta_heading: 0,
        }
        .check()?;
        self.pad_arrival = None;
        // The frames up to the correction were at the old place: nothing is
        // carried across the jump.
        self.record_frames(now, self.position);
        if let Some(history) = self.history.as_mut() {
            history.stepping = false;
        }
        self.position = position;
        self.previous_position = None;
        self.guard.correct(position, now);
        self.clear_grant();
        // Movement waits for a new calibration, so a moving player stops
        // where the server put them.
        self.hold_stop();
        self.wet.corrected(now);
        Ok(())
    }

    /// Keeps the player's movement history for reports (row 6.653) when
    /// `enabled`, under the history-entry counter only: call it after
    /// [`Self::with_counter`]. Recording or not, the counter counts the same.
    #[must_use]
    pub fn with_history(mut self, enabled: bool) -> Self {
        self.history = (enabled && self.counter.counts_frames()).then(History::default);
        self
    }

    /// Whether this admission keeps a movement history to report.
    #[must_use]
    pub const fn keeps_history(&self) -> bool {
        self.history.is_some()
    }

    /// Stops keeping the movement history and drops what is queued, for good
    /// in this admission: where the server's validation exchange was made,
    /// the history is never reported (6.369).
    pub fn end_history(&mut self) {
        self.history = None;
    }

    /// Records dropped from the history's queue for its bound since the last
    /// call ([`super::history::QUEUE_BOUND`]).
    pub fn take_dropped_history(&mut self) -> u64 {
        self.history
            .as_mut()
            .map_or(0, |history| history.recorder.take_dropped())
    }

    /// Sends the movement history report due at `now`: once the oldest
    /// queued record is a second old, or at once when `forced` (the flush
    /// before a zone change, 0x4ab056). Never an empty one. The records
    /// leave the queue only after `send` succeeds. True when one went out.
    ///
    /// # Errors
    /// Propagates whatever `send` returns, keeping the records queued.
    pub fn report_history(
        &mut self,
        now: Instant,
        forced: bool,
        send: impl FnOnce(&EncodedCommand) -> Result<()>,
    ) -> Result<bool> {
        // A moving player's frames wait for the host's next sample, which
        // places them along the step, a jump's rise and fall included; only
        // a host that has stopped sending leaves them where the player is.
        let stepping = self
            .history
            .as_ref()
            .is_some_and(|history| history.stepping);
        if forced || !stepping || now.saturating_duration_since(self.guard.sampled) >= FRAMES_WAIT {
            self.record_frames(now, self.position);
        }
        let Some(history) = self.history.as_mut() else {
            return Ok(false);
        };
        let Some((report, count)) = history.recorder.report(now, forced) else {
            return Ok(false);
        };
        send(&report)?;
        history.recorder.reported(count);
        Ok(true)
    }

    /// Offers the frames counted by `now` to the history (cause 1, 0x48a7f9),
    /// the player moving from the current position to `to` across them.
    /// The program records its actor's place each frame it draws; this
    /// client spreads the frames evenly along the step (inferred).
    #[allow(
        clippy::cast_precision_loss,
        clippy::float_cmp,
        reason = "Frame counts between two samples are small; an unmoved step is exact"
    )]
    fn record_frames(&mut self, now: Instant, to: Position) {
        self.record_frames_path(now, to, None);
    }

    /// Samples an accepted host path on the existing counter's frame clock.
    /// The path changes records only, never the actor or position-update gate.
    #[allow(clippy::cast_precision_loss, clippy::float_cmp)]
    fn record_frames_path(
        &mut self,
        now: Instant,
        to: Position,
        path: Option<&(super::MovementPath, Instant)>,
    ) {
        let counter = self.counter;
        let from = self.position;
        let Some(history) = self.history.as_mut() else {
            return;
        };
        let Some(frames) = counter
            .frames(now)
            .filter(|frames| *frames > history.frames)
        else {
            return;
        };
        let first = history.frames;
        history.frames = frames;
        if path.is_none() && (from.x, from.y, from.z) == (to.x, to.y, to.z) {
            // Every frame is at one place: the first may be written, and the
            // rest are its duplicates, consumed with their sequences.
            history.recorder.record(
                causes::FRAME,
                to,
                counter.frame_sequence(first),
                counter.frame_at(first),
            );
            return;
        }
        let span = (frames - first) as f32;
        for frame in first..frames {
            let along = (frame - first + 1) as f32 / span;
            let position = path.map_or_else(
                || Position {
                    x: from.x + (to.x - from.x) * along,
                    y: from.y + (to.y - from.y) * along,
                    z: from.z + (to.z - from.z) * along,
                    heading: to.heading,
                },
                |(path, start)| path.at(counter.frame_at(frame).saturating_duration_since(*start)),
            );
            history.recorder.record(
                causes::FRAME,
                position,
                counter.frame_sequence(frame),
                counter.frame_at(frame),
            );
        }
    }

    /// Offers one entry other than a frame to the history.
    fn record_entry(&mut self, cause: u8, position: Position, sequence: u16, now: Instant) {
        if let Some(history) = self.history.as_mut() {
            history.recorder.record(cause, position, sequence, now);
        }
    }

    /// An update went out: the history records it (cause 2, 0x4ac5bc and
    /// 0x4ac76a) after the update copied the counter, and the counter
    /// counts it.
    fn record_update(&mut self, sample: &PositionPacket, now: Instant) {
        self.record_frames(now, self.position);
        self.record_entry(causes::UPDATE, sample.position, sample.sequence, now);
        self.counter.sent(sample.sequence);
    }

    /// Stops all position packets after death or transfer; admission creates a new instance.
    pub fn suspend(&mut self) {
        self.pad_arrival = None;
        self.suspended = true;
        self.clear_grant();
        self.held = None;
        self.previous_position = None;
        self.moving = false;
        self.travelling = false;
    }
}
#[cfg(test)]
#[path = "carrier_tests.rs"]
mod carrier_tests;

#[cfg(test)]
#[path = "ground_state_tests.rs"]
mod ground_state_tests;
#[cfg(test)]
#[path = "ground_walk_tests.rs"]
mod ground_walk_tests;
#[cfg(test)]
#[path = "history_tests.rs"]
mod history_tests;
#[cfg(test)]
#[path = "lift_tests.rs"]
mod lift_tests;
#[cfg(test)]
#[path = "swim_state_tests.rs"]
mod swim_state_tests;
#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;

/// The shortest-arc turn rate in heading units a second, cut toward zero.
/// Titanium `eqgame.exe` sends current turn rate per 50 ms tick times 20,
/// cut to a whole number (0x4652e0–0x4652fe); a full keyboard turn of 12
/// a tick sends 240. The paced-turn path derives its own rate from the
/// samples. A completed snapshot supplies zero continuing yaw.
#[allow(clippy::cast_possible_truncation)] // Cut and checked against the signed wire range.
fn heading_velocity(from: f32, to: f32, elapsed: f32) -> Result<i16> {
    let difference = (to - from + 256.0).rem_euclid(512.0) - 256.0;
    let rate = (difference / elapsed).trunc();
    ensure!(
        rate.is_finite() && (-512.0..=511.0).contains(&rate),
        "heading change exceeds wire turn rate"
    );
    Ok(rate as i16)
}
