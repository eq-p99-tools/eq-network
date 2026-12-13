//! How each client generation carries other spawns between the server's
//! reports of them.
use crate::{
    world::{Position, SpawnKind},
    GameDialect,
};
use std::time::Duration;

/// A spawn's motion as the client carries it between the server's reports.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub struct Carried {
    /// Where it is now.
    pub position: Position,
    /// Its motion now, in EQ units per second along X, Y and Z.
    pub velocity: [f32; 3],
    /// Its forward input from the last report, as
    /// [`WorldEvent::Position`](crate::world::WorldEvent::Position) gives it.
    pub forward: f32,
    /// How fast its heading changes, in heading units per second, as
    /// [`WorldEvent::Position`](crate::world::WorldEvent::Position) gives it.
    pub turn: f32,
    /// How long since the last report.
    pub since_report: Duration,
    /// What kind of spawn it is, which the `EQMac` step tells apart.
    pub kind: SpawnKind,
}

/// One client generation's step, as its program carries a spawn.
struct Step {
    /// The program's speed unit, units per 50 ms, in a second.
    ticks_per_second: f32,
    /// The most 50 ms spans one call moves a spawn by: the program holds a
    /// frame's time, in those spans (elapsed ms × 0.02), to 3.
    most_spans: f32,
    /// How much of a spawn's speed each call keeps on normal ground.
    kept: f32,
    /// How much of that a moving NPC's horizontal speed keeps: half.
    npc_share: f32,
    /// How much of its forward input each call adds on normal ground.
    added: f32,
    /// How long the program carries a spawn that keeps a forward input
    /// without a report; None where it has no such rule.
    stale: Option<Duration>,
    /// The races whose reported vertical motion the program drops.
    level_races: &'static [u32],
    /// Where a spawn's height comes from between reports.
    between_reports: ZBetween,
}

/// Where a generation's client puts a spawn's height between the server's
/// reports of it. In the program the choice is made per spawn, by its
/// movement mode: a levitating spawn (appearance 19), race 0x8d, a carrier
/// and the zone 0x47 case skip gravity and keep their carried height. This
/// table holds each generation's rule for a spawn on the ground; which
/// spawns keep their carried height, and how this client learns the mode,
/// is checklist 6.337.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ZBetween {
    /// At its carried height: the report's, moved on by its vertical
    /// motion.
    Carried,
    /// On the floor under it, which the host finds, as a client whose step
    /// stands a carried spawn on its ground.
    OnFloor,
}

/// `EQMac`, from TAKP sitting 2 M1 (line 283), the TAKP speeds read of
/// 10-31 and TAKP read R1 of 10-31: the hold to 3 spans at 0x5e8510 and
/// 0x5e8594, the NPC halving at 0x54e1d7 in the step 0x54d964.
const EQMAC: Step = Step {
    ticks_per_second: 20.0,
    most_spans: 3.0,
    kept: 0.625,
    npc_share: 0.5,
    added: 0.8,
    stale: Some(Duration::from_secs(12)),
    level_races: &[0x48, 0x49],
    between_reports: ZBetween::OnFloor,
};

/// Titanium, from Titanium read R2 of 10-31: the step 0x4bfe0f (0.02 at
/// 0x6410b8, 0.8 and 0.625 at 0x6431d8 and 0x643f7c, the NPC halving at
/// 0x4c06f0-0x4c074e by 0x6410bc) and the decoder 0x465304 (the level
/// races). Its ground path takes F and D from the physics block, whose
/// values weren't traced; that they are 0.8 and 0.625, TAKP's, is inferred
/// (checklist 6.320). It names no stale rule but for a marker report, which
/// this client doesn't decode.
const TITANIUM: Step = Step {
    ticks_per_second: 20.0,
    most_spans: 3.0,
    kept: 0.625,
    npc_share: 0.5,
    added: 0.8,
    stale: None,
    level_races: &[0x48, 0x49, 0x194],
    between_reports: ZBetween::OnFloor,
};

/// Where the generation's client puts a spawn on the ground between
/// reports. Both stand it on the floor under it. Titanium is read (R-z,
/// 11-01): every spawn starts on the gravity path (0x4850a0), its height
/// falls under the zone's gravity, and the landing check 0x48b6c5 snaps its
/// feet up to the floor finder's height each step. `EQMac` is read in part:
/// the same pieces are read (on-ground 0x50ba07, floor 0x4b3a84, landing
/// 0x4b479e, the gravity gate at block + 0x90), but not what sets the
/// gravity flag. The program's height goes up to the floor at once and down
/// under gravity, so a spawn walking downhill lags behind the floor a
/// little; a host that stands it on the floor at once in both directions
/// differs by that lag (checklist 6.335). P99 sends no vertical motion for
/// a walking NPC while its height follows its path, so a spawn left at its
/// carried height would hang at each report's height.
#[must_use]
pub const fn between_reports(dialect: GameDialect) -> ZBetween {
    step(dialect).between_reports
}

const fn step(dialect: GameDialect) -> &'static Step {
    match dialect {
        GameDialect::EqMac => &EQMAC,
        GameDialect::Titanium => &TITANIUM,
        // Titanium's, inferred for RoF2 (6.489).
        GameDialect::Rof2 => step(GameDialect::Titanium),
    }
}

impl Carried {
    /// A spawn as a report puts it, of this kind and race, in this
    /// generation. A report sets the position, heading, input and speed
    /// outright, with no blending (TAKP read R1 (b), Titanium read R2 (a)).
    /// Both programs drop the vertical motion of races 0x48 and 0x49, and
    /// Titanium's of 0x194 too (the TAKP speeds read of 10-31, R2 (a)).
    #[must_use]
    pub fn reported(
        dialect: GameDialect,
        kind: SpawnKind,
        race: u32,
        position: Position,
        velocity: [f32; 3],
        forward: f32,
    ) -> Self {
        let mut velocity = velocity;
        if step(dialect).level_races.contains(&race) {
            velocity[2] = 0.0;
        }
        Self {
            position,
            velocity,
            forward,
            turn: 0.0,
            since_report: Duration::ZERO,
            kind,
        }
    }

    /// The same spawn with the report's heading rate. A rate that is not
    /// finite is none.
    #[must_use]
    pub fn turning(mut self, turn: f32) -> Self {
        self.turn = if turn.is_finite() { turn } else { 0.0 };
        self
    }
}

/// Carries a spawn on for one frame of `elapsed`, as the generation's client
/// does between the server's reports. The spawn faces its position's
/// heading, as the last report gave it.
///
/// Both programs run the same step, once a frame for each spawn (TAKP
/// sitting 2 M1, the TAKP speeds read and TAKP read R1 of 10-31; Titanium
/// read R2 of 10-31). Each call keeps 0.625 of the spawn's speed, adds 0.8
/// of its forward input along its heading, and moves it by the result
/// times the frame's time in 50 ms spans, at most 3: the speed update runs
/// once a call and isn't scaled by time; the move is v × min(ms × 0.02,
/// 3.0). The programs' speed is in units per 50 ms, which is what M1's "20
/// a second" names, not a call rate. On the ground a player's spawn settles
/// at 42.67 units a second for each unit of input, whatever the frame rate;
/// only the climb to it after a report goes by frames.
///
/// An NPC keeps only half as much of its horizontal speed each call while
/// that speed isn't zero (TAKP 0x54e1d7, Titanium 0x4c06f0: type 1,
/// D × 0.5), so it settles at 23.27 units a second for each unit of input,
/// the servers' own pace: 2.327 for each unit of TAKP's speed byte, and
/// 0.582 for each unit of Titanium's animation value. Its vertical speed
/// keeps 0.625 as before. That every NPC is halved is inferred: TAKP skips
/// it for an NPC whose physics block links it to something (block+0x198,
/// unread, probably a mount; checklist 6.316), and Titanium for one whose
/// block+0x160 is set, or while its byte 0x923798 is set and a per-spawn
/// test holds (all unread; checklist 6.321). This client tracks none of
/// them.
///
/// On `EQMac`, a spawn whose last report is over 12 s old and that still
/// has an input stays where it is. Titanium's heading turns by the report's
/// rate. Left out: `EQMac`'s heading rate, whose unit is unread, so its
/// heading stays as reported; gravity, the ground and
/// other media, which the host's floor handles; the reports that keep the
/// old Z, which the host's floor handles too: within 5 units for a spawn
/// whose +0x10a (`EQMac`, checklist 6.317) or +0x28c (Titanium) is 2, and
/// for the level races under a global the reads don't name (checklist
/// 6.318 and 6.322); a report that marks the spawn (0x42 in the input or
/// animation); and an `EQMac` player's spawn whose report the program
/// applies only as a stop, under a flag of its own (R1 (b), block+0x190;
/// checklist 6.319).
pub fn carry(dialect: GameDialect, spawn: &mut Carried, elapsed: Duration) {
    spawn.since_report = spawn.since_report.saturating_add(elapsed);
    let step = step(dialect);
    if step
        .stale
        .is_some_and(|stale| spawn.since_report > stale && spawn.forward != 0.0)
    {
        return;
    }
    let spans = (elapsed.as_secs_f32() * step.ticks_per_second).min(step.most_spans);
    // Heading 0 faces +Y and a quarter turn (128) faces +X. The push below
    // uses the heading this call began with.
    let angle = spawn.position.heading / 512.0 * std::f32::consts::TAU;
    // The heading advances by its rate over the same capped spans and wraps
    // at a full turn (`eqgame.exe` 0x4c01c2, 0x4c01d3). \[I\] Its place after
    // the stale return and before the position, and the push keeping the
    // old heading, are unread.
    if spawn.turn != 0.0 {
        let heading = spawn.position.heading + spans * spawn.turn / step.ticks_per_second;
        spawn.position.heading = if heading.is_finite() {
            heading.rem_euclid(512.0)
        } else {
            0.0
        };
    }
    let push = spawn.forward * step.added;
    let push = [angle.sin() * push, angle.cos() * push, 0.0];
    // The programs' speed is in units per 50 ms.
    let mut speed = spawn.velocity.map(|value| value / step.ticks_per_second);
    // The programs test the horizontal speed before they keep any.
    #[allow(clippy::float_cmp, reason = "the programs test for exactly zero")]
    let horizontal = if spawn.kind == SpawnKind::Npc && (speed[0] != 0.0 || speed[1] != 0.0) {
        step.kept * step.npc_share
    } else {
        step.kept
    };
    for (index, (value, push)) in speed.iter_mut().zip(push).enumerate() {
        let kept = if index < 2 { horizontal } else { step.kept };
        *value = *value * kept + push;
    }
    spawn.position.x += speed[0] * spans;
    spawn.position.y += speed[1] * spans;
    spawn.position.z += speed[2] * spans;
    spawn.velocity = speed.map(|value| value * step.ticks_per_second);
}

#[cfg(test)]
mod tests;
