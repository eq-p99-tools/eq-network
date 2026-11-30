//! How fast each client generation lets the player move, from what the
//! session knows of them.
use super::session::{
    BackwardCalibration, MotionCalibration, StrafeCalibration, SwimCalibration, WalkCalibration,
};
use super::DiagonalRates;

/// What the official client's speeds depend on, as far as the session knows
/// it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpeedState {
    /// The profile's run speed, a server protocol value.
    pub run: f32,
    /// The profile's walk speed, as `run`.
    pub walk: f32,
    /// The player's level.
    pub level: u8,
    /// The player's hit points and their maximum, as the server last
    /// reported them, once it has.
    pub hit_points: Option<(i32, i32)>,
    /// The movement rate the player's buffs add up to, in percent, as the
    /// host reports it; -1000 or less roots the player (see [`eqmac`]).
    pub rate: i16,
    /// What the player carries, in whole units, as the host reports it.
    pub weight: u16,
    /// Effective carrying capacity. Zero means no encumbrance in this formula,
    /// never unavailable input; availability is handled by `SpeedInputState`.
    pub capacity: u32,
    /// Whether the player is sneaking, as the server last said.
    pub sneaking: bool,
    /// Whether the player ducks, as the session last sent or was told.
    /// Titanium moves a ducking player at the sneaking speeds: forward and
    /// back on half the walk speed whether running or not, with the buffs'
    /// modifier added after the halving, back in water on the land rule,
    /// and a strafe halved on the selected base (program reads R23 and R28,
    /// 0x4a1d74 and 0x4bfe0f). Mac's read input also moves ducked at half
    /// walk speed before the own-spawn factor, then adds the full modifier
    /// (0x53f337 and 0x4caaba, read 2026-11-24). Mac strafe and backward
    /// ducked rates retain the inferred half-walk rule.
    pub ducking: bool,
    /// The zone the player is in.
    pub zone_id: u16,
    /// The player's Swimming skill (skill 50), as the profile and skill
    /// updates give it; None counts as 0.
    pub swimming_skill: Option<u32>,
}

/// What a generation's client makes of the player's state: the speeds it
/// lets them move at, and whether it counts them as carrying too much.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Speeds {
    /// The speeds, or None while the player can't move.
    pub motion: Option<MotionCalibration>,
    /// Whether the speeds are None because the player is rooted: the
    /// buffs' rate at -1000 or less (see [`eqmac`]). The session grants a
    /// rooted player at no speed rather than withdrawing their input.
    pub rooted: bool,
    /// Whether the player carries more than they can, and the official
    /// client's line for the state, an `eqstr_us.txt` string ID, which it
    /// prints once as the player enters it; None where the generation's
    /// rule for it is unread.
    pub encumbrance: Option<(bool, u32)>,
    /// The share of the jump's starting speed the player has: the same
    /// health and weight multiplier that slows running. The Titanium program
    /// launches both its jumps at this factor times the jump speed, for the
    /// player's own character (0x4193c5, read at 0x4aca9f and 0x4acc18); for
    /// `EQMac` that its jump takes the factor too is inferred (recording
    /// checklist 6.414).
    pub jump_factor: f32,
}

/// Forward input on normal ground per unit of steady speed, in units per
/// second: the program adds 0.8 of the input each tick and keeps 0.625 of
/// the speed, so the speed settles at 0.8 / 0.375 a tick, 20 ticks a second
/// (from the program, TAKP sitting 2 M1).
pub(crate) const EQMAC_UNITS_PER_INPUT: f32 = 0.8 / 0.375 * 20.0;
/// World units per second to the programs' velocity, in units a tick; both
/// generations send it so (the Titanium client update read of 10-31).
const VELOCITY_SCALE: f32 = 1.0 / 20.0;
/// The least and most forward input the programs put on the wire: Titanium
/// holds its record's input to these before it multiplies (the Titanium
/// client update read of 10-31), and `EQMac`'s byte in tenths spans them.
const WIRE_INPUTS: (f32, f32) = (-12.8, 12.7);
/// The most the speed modifier adds, without the run-speed ability's ranks.
const EQMAC_MODIFIER_CAP: f32 = 1.092_006;
/// The movement rate at or below which the player is rooted (see
/// [`eqmac`]).
const EQMAC_ROOTED: i16 = -1000;
/// The least input a slowed player keeps.
const EQMAC_SLOWEST: f32 = 0.01;
/// The zone where the program never slows the player.
const EQMAC_UNSLOWED_ZONE: u16 = 151;
/// The official client's lines as the player starts and stops carrying too
/// much; both generations' programs print the same two.
const EQMAC_ENCUMBERED: u32 = 0x3068;
const EQMAC_UNENCUMBERED: u32 = 0x3067;

/// Where the generations' speed rules differ; the rest of [`eqmac`]'s rule
/// is the same in both programs.
#[derive(Clone, Copy, Debug)]
struct Generation {
    /// The least movement rate the modifier takes, above the root. Both
    /// programs' writers raise a slow to -65% (Titanium read 10-31 part3;
    /// Mac 0x4caaba, read 2026-11-24).
    rate_floor: Option<i16>,
    /// The animation field on the wire per unit of forward input: `EQMac`'s
    /// speed byte is in tenths, Titanium's 10-bit field in fortieths.
    animation_per_input: f32,
    /// A zone where the program never slows the player: 151 on `EQMac`.
    /// Titanium's two tests that hold the multiplier at 1 are unread, so it
    /// slows the player everywhere, the slower side.
    unslowed_zone: Option<u16>,
    /// Grounded combined longitudinal and lateral input is calibrated.
    grounded_diagonal: bool,
    /// Strafing alone takes whichever base speed is selected, the run
    /// speed running (the Titanium speeds read; the R5 audit's S1). The
    /// `EQMac` rule reads it as the walk speed, so `EQMac` keeps that.
    strafes_on_selected_base: bool,
    /// Backing up in water, unless sneaking, takes only the buffs' speed
    /// modifier (Titanium 0x4a2bd8-0x4a2c06; read R13 b). `EQMac`'s is
    /// unread, so it keeps backing up in water as any swim stroke.
    swim_backs_on_modifier: bool,
    /// How the program moves a swimmer, where read
    /// ([`crate::GameDialect::water`]).
    water: Option<super::water::WaterRules>,
}

/// `EQMac`'s side of the table.
const EQMAC: Generation = Generation {
    rate_floor: Some(-65),
    animation_per_input: 10.0,
    unslowed_zone: Some(EQMAC_UNSLOWED_ZONE),
    grounded_diagonal: false,
    strafes_on_selected_base: false,
    swim_backs_on_modifier: false,
    water: crate::GameDialect::EqMac.water(),
};

/// Titanium's side of the table, from the Titanium speeds read and the
/// Titanium client update read of 10-31.
const TITANIUM: Generation = Generation {
    rate_floor: Some(-65),
    animation_per_input: 40.0,
    unslowed_zone: None,
    grounded_diagonal: true,
    strafes_on_selected_base: true,
    swim_backs_on_modifier: true,
    water: crate::GameDialect::Titanium.water(),
};

/// `EQMac`'s speeds, from the program (TAKP sitting 2 M1, "Speeds", and the
/// TAKP speeds read of 10-31): the forward input is the profile's run speed,
/// or its walk speed walking, times the movement multiplier, plus the buffs'
/// speed modifier, and the player settles at `EQMAC_UNITS_PER_INPUT` units
/// a second for each unit of it; 0.7 runs at 29.9 and 0.46 walks at 19.6.
///
/// - The modifier is the buffs' movement rate in percent of the run speed,
///   with negative percent clamped to -65 before scaling (Mac writer
///   0x4caaba, read 2026-11-24), held above to 1.092006; a slowed input
///   under 0 moves at 0.01, and a rate of
///   -1000 or less roots the player. Two places in the program name the
///   root: the input writer at 0x4caaba zeroes the input at -1000 or less,
///   and the speed routine (M1 line 333) roots below -1000. They agree but
///   at exactly -1000, where the writer's zeroed input decides, so -1000
///   roots. That the rate the program reads is the buffs' total of spell
///   effect 3 is read from its routine's entry only.
/// - The multiplier is 0.5 below a fifth of the maximum hit points and 50,
///   or 0.75 below 0.33 of it and 100, above level 3 (the program also
///   compares with 0 under a character flag it sets elsewhere, unread); then
///   less half of what the player carries beyond their capacity, in parts of
///   it, never below 0; always 1 in zone 151.
/// - Sneaking or ducked, the input is half the walk speed, whether running
///   or not, then multiplied by the own-spawn factor, then the modifier
///   added in full (ducked forward: 0x53f337, read 2026-11-24).
///   Backing up takes the walk speed, half sneaking, less the modifier.
///   Strafing alone takes half the walk speed times twice the multiplier,
///   halved again sneaking or slowed; the modifier doesn't add to it.
/// - The speed byte is the forward input in tenths, so strafing alone sends
///   0. An input of 0, from carrying twice the capacity or a slow that
///   takes it all, holds the player: None.
///
/// Titanium's program reads the same (the Titanium speeds read of 10-31):
/// the same 42.667 units a second per unit of input on the ground, the same
/// root, floors, multiplier, encumbrance and lines, with backing up always on
/// the walk speed and strafing alone at the base times the multiplier with
/// no modifier. Its strafe rate is halved when the modifier is below 0 or
/// the player ducks, or under a flag the read doesn't name (the read
/// corrects sitting 7's reading of that test). With the rate at 0,
/// running adds 0.01 per point of the base movement speed effect (271)
/// instead, which is 0 until the session decodes the player's alternate
/// advancement; and the cap rises 0.01 per point of effect 290, also 0 until
/// then. Its two tests that hold the multiplier at 1 are unread, so zone
/// 151's exception is `EQMac`'s only. The hit-point pair is read as a current and maximum that fits hit
/// points, as TAKP names it. Ducking takes the sneaking branch (read R23;
/// [`SpeedState::ducking`]). Not taken from Titanium's read: the
/// flag at +0x1b1 and its value at +0xec4, mounts, the native swim rate,
/// the halved decay and model 141. Its values on the wire are
/// [`titanium`]'s.
///
/// Titanium strafes on whichever base speed is selected: the run speed
/// running, the walk speed walking. A strafe doesn't say which is selected,
/// so the session bounds it by the running rate and gives the walking rate
/// beside it ([`StrafeCalibration::walk_units_per_second`]) for the player
/// to keep to; `EQMac` strafes on the walk speed. Sneaking or ducking halves
/// the strafe on the selected base, both bases alike, and leaves a
/// diagonal's sideways part unhalved on its raw base (read R28). That a buff's
/// speed modifier adds nothing to a strafe is read from the routine's shape
/// only; if it does add, ours is the slower side.
///
/// What the session doesn't know, it takes the slower side of: the
/// modifier's cap is the base one, as the run-speed ability's ranks aren't
/// tracked (nor the small modifier the ability gives with no buffs).
/// Riding is left out. Titanium's swim inputs, with the Swimming skill's
/// share, are [`MotionCalibration::swim`]; `EQMac` keeps the conservative
/// bound in [`super::swim_speed`].
#[must_use]
pub fn eqmac(state: &SpeedState) -> Speeds {
    speeds(EQMAC, state)
}

/// Titanium's speeds: [`eqmac`]'s rule with Titanium's differences,
/// and its own wire values. Its client update (the Titanium client update
/// read of 10-31, writer 0x465244) carries the forward input times 40 in
/// its 10-bit animation field, after holding the input to -12.8..12.7, so
/// the defaults send 28 running, 18 walking, -18 backing and 0 strafing
/// alone; the field moves with the multiplier and the modifier. Its deltas
/// are the velocity in units a 50 ms tick. The heading delta, the turn rate
/// in heading units a second, doesn't depend on the mode, and isn't part of
/// this rule.
#[must_use]
pub fn titanium(state: &SpeedState) -> Speeds {
    speeds(TITANIUM, state)
}

/// A generation's speeds (see [`eqmac`]).
fn speeds(generation: Generation, state: &SpeedState) -> Speeds {
    let encumbered = encumbered(state);
    Speeds {
        motion: motion(generation, state),
        rooted: state.rate <= EQMAC_ROOTED,
        encumbrance: Some(if encumbered {
            (true, EQMAC_ENCUMBERED)
        } else {
            (false, EQMAC_UNENCUMBERED)
        }),
        jump_factor: multiplier(generation, state),
    }
}

fn motion(generation: Generation, state: &SpeedState) -> Option<MotionCalibration> {
    if state.rate <= EQMAC_ROOTED {
        return None;
    }
    let multiplier = multiplier(generation, state);
    let rate = generation
        .rate_floor
        .map_or(state.rate, |floor| state.rate.max(floor));
    let modifier = (f32::from(rate) / 100.0 * state.run).min(EQMAC_MODIFIER_CAP);
    let slowed = modifier < 0.0;
    // Both generations take half walk first, then the own-spawn factor,
    // then the full spell modifier (Mac 0x53f337/0x4caaba, read 2026-11-24).
    let sneaking = state.sneaking || state.ducking;
    let walk = if sneaking {
        state.walk * 0.5
    } else {
        state.walk
    };
    let run = if sneaking { walk } else { state.run };
    let forward = |base: f32| {
        let input = base * multiplier + modifier;
        if input < 0.0 {
            EQMAC_SLOWEST
        } else {
            input
        }
    };
    let (running, walking) = (forward(run), forward(walk));
    let backing = {
        let input = -(walk * multiplier) - modifier;
        if input > 0.0 {
            -EQMAC_SLOWEST
        } else {
            input
        }
    };
    // In water, not sneaking, the base is 0: the player backs up only by
    // the modifier, as slowly as a slow lets them when it would go the
    // other way. Sneaking keeps the land rule, and so does ducking (R23).
    let swim_backing = (generation.swim_backs_on_modifier && !sneaking).then(|| {
        let input = -modifier;
        if input > 0.0 {
            -EQMAC_SLOWEST
        } else {
            input
        }
    });
    let strafe_share = if sneaking || slowed { 0.5 } else { 1.0 };
    let strafing_walking = state.walk * 0.5 * 2.0 * multiplier * strafe_share;
    // Titanium strafes on the selected base sneaking and ducked too, the one
    // halving taken (read R28: 0x4a1d74 builds the factor, 0x4bfe0f picks
    // the base by the run flag).
    let strafing = if generation.strafes_on_selected_base {
        state.run * multiplier * strafe_share
    } else {
        strafing_walking
    };
    let speed = |input: f32| input.abs() * EQMAC_UNITS_PER_INPUT;
    let diagonal = if generation.grounded_diagonal {
        // Titanium eqgame.exe (0x4bfe0f, 0x4c00d7–0x4c01c2) takes half
        // the active raw run/walk base for this lateral input (0x6410bc =
        // 0.5; base fields loaded at 0x48170c–0x48171f). With longitudinal
        // input, the standalone strafe factor and additive spell modifier
        // do not enter this branch, nor does ducking or sneaking (read R28):
        // their forward part is the sneaking one. We apply the steady-state
        // scale.
        let lateral = |base| (base > 0.0).then_some(speed(base * 0.5));
        DiagonalRates {
            run: lateral(state.run),
            walk: lateral(state.walk),
        }
    } else {
        DiagonalRates::default()
    };
    // The programs cut the field toward zero. Whether Titanium's conversion
    // truncates is read from its routine's shape only (0x60e98c), and the
    // product is taken in single precision.
    #[allow(clippy::cast_possible_truncation)] // Held to the field's range first.
    let byte = |input: f32| {
        (input.clamp(WIRE_INPUTS.0, WIRE_INPUTS.1) * generation.animation_per_input) as i16
    };
    let swim = swim(
        generation,
        state,
        sneaking,
        (run, walk),
        (strafing, swim_backing.unwrap_or(backing)),
        multiplier,
        modifier,
    );
    let calibration = MotionCalibration {
        swim,
        swim_backward_units_per_second: generation
            .swim_backs_on_modifier
            .then(|| swim_backing.map_or_else(|| speed(backing), speed)),
        diagonal,
        units_per_second: speed(running),
        velocity_scale: VELOCITY_SCALE,
        animation: byte(running),
        walk: (walking > 0.0).then_some(WalkCalibration {
            units_per_second: speed(walking),
            velocity_scale: VELOCITY_SCALE,
            animation: byte(walking),
        }),
        backward: (backing < 0.0).then_some(BackwardCalibration {
            units_per_second: speed(backing),
            velocity_scale: VELOCITY_SCALE,
            animation: byte(backing),
        }),
        strafe: (strafing > 0.0).then_some(StrafeCalibration {
            units_per_second: speed(strafing),
            velocity_scale: VELOCITY_SCALE,
            animation: 0,
            walk_units_per_second: (strafing_walking > 0.0 && strafing_walking < strafing)
                .then(|| speed(strafing_walking)),
        }),
    };
    calibration.validate().ok().map(|()| calibration)
}

/// A swimmer's inputs where the generation's water is read. A standing
/// swimmer adds the Swimming skill to the forward speed (0x4a1d74; read R33
/// section 3); a sneaking or ducked swim keeps the land speed, since the
/// skill's share there is unread.
fn swim(
    generation: Generation,
    state: &SpeedState,
    sneaking: bool,
    (run, walk): (f32, f32),
    (strafing, backing): (f32, f32),
    multiplier: f32,
    modifier: f32,
) -> Option<SwimCalibration> {
    let forward = |base: f32| {
        let input = base * multiplier + modifier;
        if sneaking {
            if input < 0.0 {
                EQMAC_SLOWEST
            } else {
                input
            }
        } else {
            super::water::swim_input(input, state.swimming_skill)
        }
    };
    generation.water.map(|water| SwimCalibration {
        forward: forward(run),
        walk: forward(walk),
        strafe: strafing.abs(),
        backward: backing.abs(),
        set: water.set(state.zone_id),
        slower: water.set_for(state.zone_id, super::water::WetKind::Slower),
    })
}

/// Whether the player carries more than their capacity.
fn encumbered(state: &SpeedState) -> bool {
    state.capacity > 0 && u32::from(state.weight) > state.capacity
}

/// The program's movement multiplier (see [`eqmac`]).
#[allow(clippy::cast_precision_loss)] // Hit points and weights well within f32.
fn multiplier(generation: Generation, state: &SpeedState) -> f32 {
    if generation.unslowed_zone == Some(state.zone_id) {
        return 1.0;
    }
    let mut multiplier = match state.hit_points {
        Some((current, maximum)) if current < maximum && maximum > 0 && state.level > 3 => {
            let ratio = current as f32 / maximum as f32;
            if ratio < 0.2 && current < 50 {
                0.5
            } else if ratio < 0.33 && current < 100 {
                0.75
            } else {
                1.0
            }
        }
        _ => 1.0,
    };
    if encumbered(state) {
        let (weight, capacity) = (f32::from(state.weight), state.capacity as f32);
        multiplier = (multiplier - (weight - capacity) / (2.0 * capacity)).max(0.0);
    }
    multiplier
}

#[cfg(test)]
mod tests;
