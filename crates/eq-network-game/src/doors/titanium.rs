//! Titanium's own door mechanisms: how far and how fast each open type moves,
//! which ones a player stands on or walks into, and when the client sends a
//! door back on its own.
//!
//! Read from `eqgame.exe` (Titanium): the per-frame door step 0x4368b3, the
//! floor-sweep filter 0x42d05f with its door test 0x490370, the wall filter
//! 0x42cdb1 and the return timer 0x48faa5 (read R1, 11-09, and the portcullis
//! follow-up read, 11-23, which corrects R1 on walls). The program moves a
//! door only on the server's 0x700d action; a click sends 0x043b and changes
//! nothing on its own.

pub mod records;

use super::{Door, CLICK_OPCODE};
use crate::command::EncodedCommand;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// Program units a door steps in a second for each unit of rate: each frame
/// steps elapsed ms x 0.02 x rate (0x4368b3).
const UNITS_PER_RATE: f32 = 20.0;

/// The door's own signed field at +0x66: the low 16 bits of the spawn
/// entry's param (entry bytes 64-65, set up by 0x490a43; read R1b). Some types
/// take their travel from it, and the return timer reads it.
#[must_use]
pub const fn field(door: &Door) -> i16 {
    #[allow(clippy::cast_possible_truncation)]
    let low = door.parameter as u16;
    low.cast_signed()
}

/// Whether the program's door mover passes this door by every frame: the
/// types 0x4903d4 holds for (50-58 but 53, and 153-155). It neither moves
/// nor times them, so they stand at their base and never go back on their
/// own (0x4368b3, read R49-28b). These are action doors (walk-in zone
/// points, teleports, levers), whose state is a mark rather than a pose,
/// inferred.
#[must_use]
pub const fn mover_skips(door: &Door) -> bool {
    matches!(door.open_type, 50..=52 | 54..=58 | 153..=155)
}

/// The program's state for a door the server has not moved since it
/// spawned (0x490670, read R49-28): spawn states 1 and 2 become 1 for the
/// [`mover_skips`] types and 2 (opening) for every other type, 3 becomes 0,
/// and any other state is kept. None once the server has moved the door:
/// the program's state then is the server's action as its mover steps it.
#[must_use]
pub const fn spawned_state(door: &Door) -> Option<u8> {
    if door.action.is_some() {
        return None;
    }
    Some(match door.state_at_spawn {
        1 | 2 if mover_skips(door) => 1,
        1 | 2 => 2,
        3 => 0,
        state => state,
    })
}

/// The state the program's mover sends a door back to on its own: the
/// door's rest state +0x4c, which 0x490a43 copies from the record's +0x3f
/// (read R49-28b), the byte the table calls `invert_state`.
#[must_use]
pub const fn rest_state(door: &Door) -> u8 {
    door.invert_state
}

/// Which end a Titanium door stands at or heads for: open (true) or at its
/// base (false). A door the server has moved follows its action
/// ([`Door::active_endpoint`]). One it hasn't follows its
/// [`spawned_state`]: a door spawned opening (2) runs from its base to its
/// end, and one in state 0, or a [`mover_skips`] door in state 1, stands at
/// its base (read R49-28b). Any other state, such as 4, is None.
#[must_use]
pub fn endpoint(door: &Door) -> Option<bool> {
    match spawned_state(door) {
        None => door.active_endpoint(),
        Some(0 | 1) => Some(false),
        Some(2) => Some(true),
        Some(_) => None,
    }
}

/// Whether the program's mover sends this door closing as soon as it stands
/// open: types 110-152 but 115, which it turns from state 1 to 3 every frame
/// (0x4368b3, read R49-28b).
const fn closes_once_open(door: &Door) -> bool {
    matches!(door.open_type, 0x6e..=0x98) && door.open_type != 0x73
}

/// When the program's mover sends a door back on its own, for a leg begun at
/// `at` that arrives at `arrival`, and whether it goes back toward its open
/// end (its rest is open) or its base.
///
/// - A [`mover_skips`] door never goes back.
/// - A door not moved since it spawned goes back once its delay has passed
///   since it spawned (+0x98, set at spawn), when its [`spawned_state`]
///   isn't its [`rest_state`]. That holds even while it is still opening
///   (read R49-28b). The program's close target is state 3 for rest 0 and
///   state 2 (opening) for rest 1. A rest state above 1, and the 60 s of a
///   door in state 4, aren't built: such a door doesn't go back.
/// - A door the server moved keeps read R1b's rule: the timer runs from the
///   action and again from arrival. Whether arrival re-arms +0x98 isn't in
///   read R49-28b.
/// - A [`closes_once_open`] door goes back closing at its arrival at the
///   open end, if nothing sent it back sooner. One whose motion isn't known
///   keeps its timer alone.
fn timed_return(door: &Door, at: Instant, arrival: Instant) -> Option<(Instant, bool)> {
    if mover_skips(door) {
        return None;
    }
    let timer = match spawned_state(door) {
        Some(state) => {
            let rest = rest_state(door);
            (state != rest && rest <= 1 && state != 4)
                .then(|| returns_after(door))
                .flatten()
                .map(|delay| at + delay)
        }
        None => away(door)
            .then(|| returns_after(door))
            .flatten()
            .map(|delay| {
                if at + delay < arrival {
                    at + delay
                } else {
                    arrival + delay
                }
            }),
    }
    .map(|when| (when, return_action(door) == OPEN));
    let once_open = (closes_once_open(door) && moves(door) && endpoint(door) == Some(true))
        .then_some((arrival, false));
    match (timer, once_open) {
        (Some(timer), Some(once_open)) => Some(if once_open.0 < timer.0 {
            once_open
        } else {
            timer
        }),
        (timer, once_open) => timer.or(once_open),
    }
}

/// Whether the program ignores a click on this door, saying nothing and
/// sending nothing: a door in state 1 whose [`field`] is -2 (0x4906c5, read
/// R49-28). The state is known only until the server first moves the door
/// ([`spawned_state`]); after that the rule is not applied.
#[must_use]
pub const fn ignores_clicks(door: &Door) -> bool {
    field(door) == -2 && matches!(spawned_state(door), Some(1))
}

/// The travel a door takes from [`field`] (0x49030e): its size, except that
/// -1, -2 and -3 give none.
fn field_travel(door: &Door) -> f32 {
    match field(door) {
        -3..=-1 => 0.0,
        value => f32::from(value.unsigned_abs()),
    }
}

/// [`field_travel`], or 22 where that is none: types 25-27 and 75-81.
fn field_travel_or_22(door: &Door) -> f32 {
    match field_travel(door) {
        0.0 => 22.0,
        travel => travel,
    }
}

/// A door that rises or sinks along Z when it opens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vertical {
    /// How far the door's Z moves from its placed height when fully open:
    /// positive rises, negative sinks.
    pub travel: f32,
    /// Units a second while opening.
    pub open_speed: f32,
    /// Units a second while closing.
    pub close_speed: f32,
}

impl Vertical {
    const fn new(travel: f32, open_rate: f32, close_rate: f32) -> Self {
        Self {
            travel,
            open_speed: open_rate * UNITS_PER_RATE,
            close_speed: close_rate * UNITS_PER_RATE,
        }
    }

    /// The door's vertical motion as the program steps it (0x4368b3).
    #[must_use]
    pub fn of(door: &Door) -> Option<Self> {
        Some(match door.open_type {
            59 => Self::new(field_travel(door), 0.45, 0.45),
            60..=62 => Self::new(8.0, 0.45, 0.25),
            65..=67 => Self::new(10.0, 0.45, 0.25),
            70..=72 => Self::new(14.0, 0.45, 0.25),
            75..=77 => Self::new(field_travel_or_22(door), 0.45, 0.25),
            78 | 79 => Self::new(field_travel_or_22(door), 0.45, 0.45),
            80 | 81 => Self::new(-field_travel_or_22(door), 0.45, 0.45),
            120 | 140 => Self::new(-10.0, 1.0, 0.25),
            145 => Self::new(-10.0, 0.25, 0.25),
            146 => Self::new(-10.0, 1.0, 1.0),
            // The program's other types in these ranges have no case of
            // their own and take its default step.
            63 | 64 | 68 | 69 | 73 | 74 | 141..=144 => Self::new(128.0, 0.25, 0.25),
            _ => return None,
        })
    }

    /// The speed a move toward `to` goes at: opening toward the travel,
    /// closing toward anything else.
    #[allow(
        clippy::float_cmp,
        reason = "A move's end is the travel itself or 0, assigned exactly"
    )]
    fn speed_toward(&self, to: f32) -> f32 {
        if to == self.travel {
            self.open_speed
        } else {
            self.close_speed
        }
    }

    /// How long the move from `from` to `to` takes.
    fn time(&self, from: f32, to: f32) -> Duration {
        Duration::from_secs_f32((to - from).abs() / self.speed_toward(to))
    }
}

/// A door that slides sideways when it opens (0x4366e8, and the mover's own
/// block for types 45, 109, 115, 116, 125 and 150-152).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slide {
    /// How far it slides when fully open, along [`Slide::direction`].
    pub distance: f32,
    /// Units a second while opening.
    pub open_speed: f32,
    /// Units a second while closing.
    pub close_speed: f32,
    /// The direction it slides, in EQ X, Y and Z.
    pub direction: [f32; 3],
}

impl Slide {
    /// The door's sideways motion as the program steps it. Types 10-12 slide
    /// 8 units, 15-17 10 and 20-22 14; 25-27 and 78-81 slide [`field`]'s size
    /// or 22, and 79 and 81 slide the other way. The rest stay where they are
    /// placed.
    #[must_use]
    pub fn of(door: &Door) -> Option<Self> {
        const RATE: f32 = 0.35;
        let (distance, open, close) = match door.open_type {
            10..=12 => (8.0, RATE, RATE),
            15..=17 => (10.0, RATE, RATE),
            20..=22 => (14.0, RATE, RATE),
            25..=27 | 78 | 80 => (field_travel_or_22(door), RATE, RATE),
            79 | 81 => (-field_travel_or_22(door), RATE, RATE),
            45 | 109 => (1.0, 0.05, 0.05),
            115 => (20.0, 0.75, 0.75),
            116 => (40.0, 0.75, 0.75),
            125 => (10.0, 0.75, RATE),
            150 => (10.0, 1.0, 0.25),
            151 => (10.0, 0.25, 0.25),
            152 => (10.0, 1.0, 1.0),
            _ => return None,
        };
        // The axis follows the door's heading in 512ths of a turn, which the
        // second block reads a quarter turn on.
        let turned = matches!(door.open_type, 45 | 109 | 115 | 116 | 125 | 150..=152);
        let quarters = if turned {
            [384.0, 0.0, 128.0, 256.0]
        } else {
            [0.0, 128.0, 256.0, 384.0]
        };
        #[allow(clippy::float_cmp)]
        let quarter = quarters
            .iter()
            .position(|heading| door.position.heading == *heading);
        let [x, y] = match quarter {
            Some(1) => [0.0, 1.0],
            Some(2) => [1.0, 0.0],
            Some(3) => [0.0, -1.0],
            _ => [-1.0, 0.0],
        };
        let sign = f32::signum(distance);
        Some(Self {
            distance: distance.abs(),
            open_speed: open * UNITS_PER_RATE,
            close_speed: close * UNITS_PER_RATE,
            direction: [x * sign, y * sign, 0.0],
        })
    }
}

/// What a turning door turns about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnAxis {
    /// The vertical, as a hinged door swings: the turn adds to its heading.
    Heading,
    /// The door's own level axis, at right angles to the way it faces, as a
    /// drawbridge or a lever tips: the turn adds to [`Door::incline`], and a
    /// positive one raises the side the door faces.
    Incline,
}

/// A door that turns about its own position when it opens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Turn {
    /// What it turns about.
    pub axis: TurnAxis,
    /// How far it turns when fully open, in 512ths of a turn.
    pub by: f32,
    /// 512ths of a turn a second while opening.
    pub open_speed: f32,
    /// 512ths of a turn a second while closing.
    pub close_speed: f32,
}

impl Turn {
    /// The door's turn as the program steps it (0x4368b3): a quarter turn for
    /// every type but 130, a pendulum's, which swings nearly half round. Of
    /// those that tip, 36 goes the other way from the rest.
    ///
    /// Two things are inferred. Which of a type's two rates opens it is from
    /// their order, the same as the other mechanisms'. That the rest lower the
    /// side they face is from where zones place them: a drawbridge stands up
    /// on the edge of the gap it faces, a trapdoor lies over its shaft, and a
    /// lever on a wall leans out into the room it faces.
    #[must_use]
    pub const fn of(door: &Door) -> Option<Self> {
        use TurnAxis::{Heading, Incline};
        let (axis, by, open, close) = match door.open_type {
            0..=4 | 8 => (Heading, 128.0, 8.0, 8.0),
            5..=7 => (Heading, -128.0, 8.0, 8.0),
            30 => (Incline, -128.0, 10.0, 4.0),
            35 => (Incline, -128.0, 16.0, 8.0),
            36 => (Incline, 128.0, 16.0, 8.0),
            40 => (Incline, -128.0, 8.0, 8.0),
            130 => (Incline, -248.0, 16.0, 16.0),
            _ => return None,
        };
        Some(Self {
            axis,
            by,
            open_speed: open * UNITS_PER_RATE,
            close_speed: close * UNITS_PER_RATE,
        })
    }
}

/// Whether the door's motion is known: it rises, sinks, slides or turns.
fn moves(door: &Door) -> bool {
    Vertical::of(door).is_some() || Slide::of(door).is_some() || Turn::of(door).is_some()
}

/// Whether a door holds the player up, stops the player walking, or both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Solidity {
    /// The floor sweep stands the player on it.
    pub floor: bool,
    /// The wall sweep stops the player at it.
    pub wall: bool,
}

impl Default for Solidity {
    fn default() -> Self {
        Self::BOTH
    }
}

impl Solidity {
    /// Both a floor and a wall: how a client without a read rule treats any
    /// door it draws solid.
    pub const BOTH: Self = Self {
        floor: true,
        wall: true,
    };

    /// The program's rule for a door of `open_type` in zone `zone_id`.
    ///
    /// The collision move 0x48acef stops the player at every door: its one
    /// filter, 0x42cdb1, collides with any door actor whatever its open type
    /// or state, so a shut portcullis (type 65) is a wall and a raised one is
    /// passed under by its pose (portcullis follow-up read, which corrects
    /// R1's "wall contact skips 60-77").
    ///
    /// The floor sweep takes a door only when 0x490370 holds: types 30-45,
    /// 50-51, 54-59 and 153-155, and three zones' own types. Its second
    /// filter 0x42ce5d is not an exclusion: a 0 there means keep looking,
    /// and the hit already written stands (read F4b), so it changes no
    /// door's floor.
    #[must_use]
    pub const fn of(open_type: u8, zone_id: u16) -> Self {
        let floor = matches!(open_type, 30..=45 | 50 | 51 | 54..=59 | 153..=155)
            || matches!((open_type, zone_id), (27, 154) | (26, 205 | 212) | (8, 208));
        Self { floor, wall: true }
    }
}

/// How long after its last state change the client sends a door back to its
/// spawn state on its own (0x48faa5); none means it never does.
#[must_use]
pub fn returns_after(door: &Door) -> Option<Duration> {
    let field = field(door);
    if matches!(field, -3 | -2) {
        return None;
    }
    Some(match door.open_type {
        59 if field > 170 => return None,
        40 | 45 | 50 if field == 32001 => Duration::from_mins(30),
        40 | 45 | 50 if field > 0 => Duration::from_millis(field.unsigned_abs().into()),
        0 | 5 => Duration::from_secs(10),
        35 | 36 | 116 | 145 | 151 => Duration::from_secs(6),
        57 | 58 | 140 => Duration::from_secs(2),
        105..=107 => return None,
        115 => Duration::from_millis(1),
        130 => Duration::from_millis(800),
        150 => Duration::from_secs(4),
        120 | 125 | 135 | 146 | 152 => Duration::from_secs(3),
        _ => Duration::from_secs(20),
    })
}

/// How long a door takes to reach its other end, which restarts its return
/// timer: the longest of its rise, its slide and its turn.
fn travel_time(door: &Door, from: f32, to: f32) -> Duration {
    let vertical = Vertical::of(door).map_or(Duration::ZERO, |motion| motion.time(from, to));
    let slide = Slide::of(door).map_or(Duration::ZERO, |slide| {
        Duration::from_secs_f32(slide.distance / slide.open_speed)
    });
    let turn = Turn::of(door).map_or(Duration::ZERO, |turn| {
        Duration::from_secs_f32(turn.by.abs() / turn.open_speed)
    });
    vertical.max(slide).max(turn)
}

/// When a door spawned, or moved by an action, at `at` goes back on its
/// own, if it does (`timed_return`). A door spawned away from its rest
/// counts its delay from its spawn (read R49-28b). One the server moved
/// restarts it with each state change, so it runs from the action and
/// again from arrival, and a delay shorter than the travel fires before the
/// door arrives (read R1b item 4).
#[must_use]
pub fn returns_at(door: &Door, at: Instant) -> Option<Instant> {
    let (from, to) = Vertical::of(door).map_or((0.0, 0.0), |motion| (0.0, motion.travel));
    timed_return(door, at, at + travel_time(door, from, to)).map(|(when, _)| when)
}

/// Whether the client's own return of this door is a click to the server
/// rather than a local move: types 40 and 45 (0x490b20, read R1c). Every other
/// type goes back locally and sends nothing.
#[must_use]
pub const fn returns_by_click(door: &Door) -> bool {
    matches!(door.open_type, 40 | 45)
}

/// The click the client's return of a type 40 or 45 door sends: 0x043b with the
/// door id, 0xfe where a player click has its own arguments, and zeros. It
/// names no player and skips the reach check; the door then moves only on the
/// server's action, as for a player's click (0x4906c5, read R1c).
#[must_use]
#[expect(
    clippy::indexing_slicing,
    reason = "every offset is a constant inside the buffer this function sized"
)]
pub fn return_click(id: u8) -> EncodedCommand {
    let mut body = vec![0; 16];
    body[0] = id;
    body[4..8].copy_from_slice(&0xfe_i32.to_le_bytes());
    EncodedCommand {
        opcode: CLICK_OPCODE,
        body,
    }
}

/// The server's open and close actions.
const OPEN: u8 = 2;
const CLOSE: u8 = 3;

/// Whether a door stands away from its rest: open, or for a door the
/// server inverts (normally open) shut, by the latest action or, before
/// one, the state it spawned in. The client sends such a door back on its
/// own.
#[must_use]
pub fn away(door: &Door) -> bool {
    let inverted = door.invert_state != 0;
    match door.action {
        Some(action) => action == if inverted { CLOSE } else { OPEN },
        None => (door.state_at_spawn != 0) != inverted,
    }
}

/// The action the client's own return applies: a door goes back to its rest,
/// which for an inverted door is the plain open action.
#[must_use]
pub const fn return_action(door: &Door) -> u8 {
    if door.invert_state == 0 {
        CLOSE
    } else {
        OPEN
    }
}

/// How near a spawn must stand to a moving door for the program to sweep it
/// onto the door's new floor (0x4368b3): the spawn's model radius, or 10,
/// plus the door model's radius, plus 200. The door's radius is a call on its
/// model (read R1b), which the session does not have; this takes the
/// program's value for a door without one, 100, and the 10, measured in three
/// dimensions from the door's current position (recording checklist 6.426).
/// A door whose radius the host gave ([`Lifts::set_radii`]) takes that
/// radius instead of the 100.
pub const RIDER_REACH: f32 = rider_reach(100.0);

/// The rider reach for a door model of this radius: the player's 10, the
/// door's radius, and 200 (0x4368b3).
#[must_use]
pub const fn rider_reach(radius: f32) -> f32 {
    10.0 + radius + 200.0
}

/// One vertical door's motion since its last received action.
#[derive(Clone, Debug, PartialEq)]
struct Leg {
    door: Door,
    motion: Vertical,
    /// Where the door stood when the leg began, along its travel.
    from: f32,
    /// Where the leg ends: 0 shut, the travel open.
    to: f32,
    /// When the leg began.
    at: Instant,
    /// When the client sends it back to its spawn end, if it does.
    returns: Option<(Instant, f32)>,
}

impl Leg {
    fn new(door: &Door, motion: Vertical, from: f32, to: f32, at: Instant) -> Self {
        let arrival = at + motion.time(from, to);
        let returns = timed_return(door, at, arrival)
            .map(|(when, open)| (when, if open { motion.travel } else { 0.0 }));
        Self {
            door: door.clone(),
            motion,
            from,
            to,
            at,
            returns,
        }
    }

    fn along(motion: &Vertical, from: f32, to: f32, since: Duration) -> f32 {
        let span = (to - from).abs();
        from + (motion.speed_toward(to) * since.as_secs_f32())
            .min(span)
            .copysign(to - from)
    }

    /// The door's offset along Z at `now`, with its own return.
    fn offset(&self, now: Instant) -> f32 {
        match self.returns {
            Some((back, home)) if now >= back => {
                let turned = Self::along(&self.motion, self.from, self.to, back - self.at);
                Self::along(&self.motion, turned, home, now - back)
            }
            _ => Self::along(
                &self.motion,
                self.from,
                self.to,
                now.saturating_duration_since(self.at),
            ),
        }
    }
}

/// Every vertical door's motion in the zone, stepped from the received actions
/// as the program steps it, with the client's own returns. The session and the
/// client keep one each from the same updates at the same received times, so
/// both see a door at the same height at the same time.
#[derive(Clone, Debug, Default)]
pub struct Lifts {
    legs: BTreeMap<u8, Leg>,
    /// The host's model radius for each door, with the model it holds for.
    radii: BTreeMap<u8, (String, f32)>,
}

impl Lifts {
    /// Follows a door's new definition, received at `now`.
    ///
    /// Every door spawns at its base, as the program places it, and the
    /// program's mover runs one spawned opening from there ([`endpoint`]):
    /// a door spawned in state 1 or 2 rises (or sinks) to its travel at its
    /// opening rate, and one spawned in state 3 or 0 stands at its base. A
    /// door spawned away from its rest goes back once its delay has passed
    /// since spawn, even mid-rise (`timed_return`; read R49-28b, recording
    /// checklist 6.423).
    pub fn spawned(&mut self, door: &Door, now: Instant) {
        let Some(motion) = Vertical::of(door) else {
            self.legs.remove(&door.id);
            return;
        };
        let (from, to) = match endpoint(door) {
            Some(true) => (0.0, motion.travel),
            _ => (0.0, 0.0),
        };
        self.legs
            .insert(door.id, Leg::new(door, motion, from, to, now));
    }

    /// Follows the server's action on a door, received at `now`, from where
    /// the door stands then.
    pub fn moved(&mut self, door: &Door, now: Instant) {
        let Some(leg) = self.legs.get(&door.id) else {
            return;
        };
        let from = leg.offset(now);
        let motion = leg.motion;
        let to = match door.active_endpoint() {
            Some(true) => motion.travel,
            Some(false) => 0.0,
            None => from,
        };
        self.legs
            .insert(door.id, Leg::new(door, motion, from, to, now));
    }

    /// Forgets every door's motion, as a zone's door removal does. The
    /// host's radii stay: a server can send the table again within a zone,
    /// and the host, whose list hasn't changed, doesn't send it again. Each
    /// radius holds only while its door draws the model it was given for.
    pub fn clear(&mut self) {
        self.legs.clear();
    }

    /// Takes the host's model radius for each door it draws, replacing the
    /// last list. A radius that is not a positive number is left out.
    pub fn set_radii(&mut self, radii: &[crate::doors::DoorRadius]) {
        self.radii = radii
            .iter()
            .filter(|door| door.radius.is_finite() && door.radius > 0.0)
            .map(|door| (door.door_id, (door.model.clone(), door.radius)))
            .collect();
    }

    /// How near a player must stand to door `door` for its motion to carry
    /// them: [`rider_reach`] of the host's radius while the door draws the
    /// model the radius was given for, else [`RIDER_REACH`].
    #[must_use]
    pub fn reach(&self, door: &Door) -> f32 {
        self.radii
            .get(&door.id)
            .filter(|(model, _)| *model == door.model)
            .map_or(RIDER_REACH, |(_, radius)| rider_reach(*radius))
    }

    /// How far door `id` stands above (or below) its placed height at `now`.
    #[must_use]
    pub fn offset(&self, id: u8, now: Instant) -> Option<f32> {
        self.legs.get(&id).map(|leg| leg.offset(now))
    }

    /// Door `id`'s definition as last followed, if it is a vertical door.
    #[must_use]
    pub fn door(&self, id: u8) -> Option<&Door> {
        self.legs.get(&id).map(|leg| &leg.door)
    }

    /// The door's motion, if it is a vertical door.
    #[must_use]
    pub fn motion(&self, id: u8) -> Option<Vertical> {
        self.legs.get(&id).map(|leg| leg.motion)
    }

    /// How far door `id` rose between `from` and `to`; none if it sank or
    /// stood still. Only the door's current leg is kept, so an instant
    /// before that leg began counts as its start: callers keep their
    /// intervals within one leg, as the guard's account does by closing
    /// when the door sinks.
    #[must_use]
    pub fn rise(&self, id: u8, from: Instant, to: Instant) -> f32 {
        self.legs
            .get(&id)
            .map_or(0.0, |leg| (leg.offset(to) - leg.offset(from)).max(0.0))
    }

    /// How far a player standing on door `id` in zone `zone_id` may rise
    /// between `from` and `to`: the door's own rise over the interval, when
    /// it is a floor the program stands players on and the player, at `at`
    /// at the instant `then`, is within [`Self::reach`] of where the door
    /// stood then. Anything else carries no one.
    #[must_use]
    pub fn carry(
        &self,
        id: u8,
        zone_id: u16,
        (at, then): (crate::world::Position, Instant),
        from: Instant,
        to: Instant,
    ) -> f32 {
        let Some(leg) = self.legs.get(&id) else {
            return 0.0;
        };
        if !Solidity::of(leg.door.open_type, zone_id).floor {
            return 0.0;
        }
        let door = leg.door.position;
        let distance = (door.x - at.x)
            .hypot(door.y - at.y)
            .hypot(door.z + leg.offset(then) - at.z);
        if distance > self.reach(&leg.door) {
            return 0.0;
        }
        self.rise(id, from, to)
    }

    /// Whether door `id` sinks at all between `from` and `to`.
    #[must_use]
    pub fn sinks(&self, id: u8, from: Instant, to: Instant) -> bool {
        self.legs
            .get(&id)
            .is_some_and(|leg| leg.offset(to) < leg.offset(from) - f32::EPSILON)
    }

    /// When door `id` goes back to its rest on its own, if it is a vertical
    /// door that does: from its arrival, or during a long travel, after its
    /// delay (0x48faa5).
    #[must_use]
    pub fn returns_at(&self, id: u8) -> Option<Instant> {
        self.legs.get(&id)?.returns.map(|(at, _)| at)
    }

    /// Whether door `id` moves at all between `from` and `to`.
    #[must_use]
    pub fn moves(&self, id: u8, from: Instant, to: Instant) -> bool {
        self.legs
            .get(&id)
            .is_some_and(|leg| (leg.offset(to) - leg.offset(from)).abs() > f32::EPSILON)
    }
}

#[cfg(test)]
mod tests;
