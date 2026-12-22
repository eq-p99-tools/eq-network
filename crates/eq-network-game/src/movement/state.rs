//! A geometry-owning host's current ground motion, independent of interval travel.
use anyhow::{ensure, Result};

/// Current horizontal velocity and held input for an ordinary ground sample.
///
/// Velocity is in world X/Y order, in units per second. The host supplies its
/// actual simulation state after its own collision step; this value establishes
/// neither floor support nor collision authority. Position, admission, creation
/// time and heading remain in the accompanying [`super::MovementRequest`], whose
/// mode names the movement whose keys are down.
/// Only the state-sampling path reads this type. Existing movement requests
/// retain their interval-derived velocity and animation.
///
/// This horizontal-only seam supplies zero vertical report velocity. Applying
/// that choice to a slope is inferred: this API establishes no native slope-zero
/// rule. A host needing owned vertical velocity keeps the existing request path.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GroundState {
    velocity: [f32; 2],
    held: bool,
}

impl GroundState {
    /// Observed simulation state, with the independently observed input:
    /// whether the keys of the request's movement are down (a key, autorun or
    /// a script). A released input may still have the original program's
    /// decaying velocity; a moved endpoint may already have zero current
    /// velocity.
    ///
    /// # Errors
    /// Rejects non-finite velocity. The session checks how fast the frame may
    /// go when it takes it; constructing this value grants nothing.
    pub fn new(velocity: [f32; 2], held: bool) -> Result<Self> {
        ensure!(
            velocity.iter().all(|v| v.is_finite()),
            "non-finite ground velocity"
        );
        Ok(Self { velocity, held })
    }

    /// Horizontal velocity at the sample, in world units per second.
    #[must_use]
    pub const fn velocity(self) -> [f32; 2] {
        self.velocity
    }

    /// Whether the host actually observed the input of the request's movement.
    #[must_use]
    pub const fn held(self) -> bool {
        self.held
    }

    pub(super) fn speed(self) -> f32 {
        self.velocity[0].hypot(self.velocity[1])
    }

    pub(super) fn wire(self, scale: f32) -> [f32; 3] {
        [self.velocity[0] * scale, self.velocity[1] * scale, 0.0]
    }
}

/// The share of its velocity the program's dry step keeps each frame; the
/// input adds the rest of the movement's steady speed (`eqgame.exe` 0x4bfe0f).
const KEPT: f32 = 0.625;

/// What `f32` rounding may add to a speed, relative to it: held at its steady
/// speed, a frame is exactly as fast as it may be.
const ROUNDING: f32 = 1.0001;

/// How fast the player's ground frames may go and how far, by the program's
/// own step: each frame keeps [`KEPT`] of the last one's velocity and adds the
/// rest of what its input reaches in the end. That holds whichever way the
/// player goes or turns, so one speed bounds a run, a sidestep, both together
/// and the slide after any of them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct GroundFrames {
    /// The last frame seen, taken or not: where it was and its velocity.
    seen: Option<([f32; 3], [f32; 2])>,
    /// The speed the next frame starts from.
    speed: f32,
    /// How long after the last accepted sample that frame was, in seconds.
    after: f32,
    /// How far the frames since the last accepted sample may have gone.
    reach: f32,
}

impl GroundFrames {
    /// The frames after an accepted step of another kind, which went at
    /// `speed`.
    pub(super) fn after_step(speed: f32) -> Self {
        Self {
            speed,
            ..Self::default()
        }
    }

    /// The frames after this one was accepted: their travel counts from it.
    pub(super) const fn accepted(self) -> Self {
        Self {
            after: 0.0,
            reach: 0.0,
            ..self
        }
    }

    /// A root takes the velocity, not what was earned before it.
    pub(super) const fn stopped(self) -> Self {
        Self { speed: 0.0, ..self }
    }

    /// How far the player may be from the last accepted sample.
    pub(super) const fn reach(self) -> f32 {
        self.reach
    }

    /// Takes one more frame, `after` seconds after the last accepted sample,
    /// whose input leads to `steady` units a second. A frame that repeats the
    /// last one is a wait: the host's simulation stood still, so it goes
    /// nowhere, earns nothing and may hold any velocity the last one did.
    ///
    /// # Errors
    /// Rejects a frame faster than the program's step allows.
    pub(super) fn step(
        self,
        place: [f32; 3],
        state: GroundState,
        steady: f32,
        after: f32,
    ) -> Result<Self> {
        let seen = Some((place, state.velocity));
        if self.seen == seen {
            return Ok(Self { after, ..self });
        }
        let most = KEPT.mul_add(self.speed, (1.0 - KEPT) * steady);
        let speed = state.speed();
        ensure!(
            speed <= most * ROUNDING,
            "ground velocity {speed} exceeds the {most} its last frame and input allow"
        );
        Ok(Self {
            seen,
            speed,
            after,
            reach: most.mul_add((after - self.after).max(0.0), self.reach),
        })
    }
}

/// Whether the new state-sampling path locally admitted a state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GroundSampleResult {
    /// Its genuine creation stamp is inside the existing minimum interval.
    /// No position, accepted time or transport state changed. A changed state
    /// holds stale reports only until the accepted state's existing minimum
    /// interval passes. The next ordinary tick can report that accepted state,
    /// under the unchanged wire gate, even if the host publishes nothing more.
    /// The waiting observation is never accepted by a tick. The host keeps
    /// publishing current states, never restamping an old observation for time.
    WaitingForInterval,
    /// Locally admitted under the usual transaction. The native update gate
    /// may still hold the packet; this is not a wire or server acknowledgement.
    Accepted,
}
