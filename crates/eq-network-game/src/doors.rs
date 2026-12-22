//! Door definitions and server movement instructions.

pub mod eqmac;
pub mod titanium;
use crate::read::{between, byte, half, word};
use crate::{command::EncodedCommand, refusal::Refused, world::Position};
use anyhow::{ensure, Result};
use serde::Serialize;
use std::collections::BTreeMap;

/// `OP_ClickDoor`: the player uses a door.
pub const CLICK_OPCODE: u16 = 0x043b;

/// The door ID of a zone's static objects. `EQEmu` loads each object of
/// type 0 as a door with no ID of its own and lists it in the door table with
/// this one, so it repeats there.
const STATIC_ID: u8 = 255;

/// The most doors `EQEmu` lists in one table.
const MOST_DOORS: usize = 500;

/// The length of a Titanium door record, with its size in the 16 bits at 52.
const TITANIUM_RECORD: usize = 80;

/// A server-defined door or interactive zone object; open types are not all hinged doors.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Door {
    /// Zone-local identifier, independent of spawn IDs. 255 is a static
    /// object rather than a door: every static object in the zone comes with
    /// it, and nothing uses one.
    pub id: u8,
    /// Local asset model name, not a filesystem path.
    pub model: String,
    /// EQ coordinates and the raw door heading.
    pub position: Position,
    /// How far the door is tipped as placed, in 512ths of a turn about its own
    /// level axis: a positive one raises the side it faces. The program poses
    /// every door by it and its heading, and the tipping mechanisms start
    /// from it ([`titanium::TurnAxis::Incline`]). A negative one comes as the
    /// same bits read unsigned, which turn the same way round.
    pub incline: u32,
    /// Model scale as a percentage, with 100 meaning normal size.
    pub size: u16,
    /// Client behavior selector; unknown types remain intact.
    pub open_type: u8,
    /// Initial state byte supplied by the server.
    pub state_at_spawn: u8,
    /// Raw inversion flag.
    pub invert_state: u8,
    /// Open-type-specific parameter.
    pub parameter: u32,
    /// Latest server action; not interpreted as a universal open/closed boolean.
    pub action: Option<u8>,
}

impl Door {
    /// [`Self::incline`] as an angle, from 0 up to 512.
    #[must_use]
    pub fn tipped(&self) -> f32 {
        let [low, high, ..] = (self.incline % 512).to_le_bytes();
        f32::from(u16::from_le_bytes([low, high]))
    }

    /// Visual endpoint; the server already applies inversion to spawn state and actions.
    /// Unknown actions and initial states do not imply closure.
    #[must_use]
    pub fn active_endpoint(&self) -> Option<bool> {
        match self.action {
            Some(2) => Some(true),
            Some(3) => Some(false),
            Some(_) => None,
            None => match self.state_at_spawn {
                0 => Some(false),
                1 => Some(true),
                _ => None,
            },
        }
    }
}

/// Validated server door updates.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum DoorUpdate {
    /// All definitions were removed; later spawn packets populate a new table.
    RemoveAll,
    /// Definitions in one spawn packet; later packets may add more doors.
    Spawn(Vec<Door>),
    /// Server-selected action, including unknown values.
    Move {
        /// Door identifier.
        id: u8,
        /// Raw animation/action code.
        action: u8,
    },
}

/// The radius of the model a host draws a door with, at the door's size:
/// the door's part of the program's lift rider reach (0x4368b3, read
/// R49-28 (b); recording checklist 6.426).
#[derive(Clone, Debug, PartialEq)]
pub struct DoorRadius {
    /// ID from this zone's door table.
    pub door_id: u8,
    /// The door's model name, as the table gives it; the radius holds only
    /// while the door with this ID draws this model.
    pub model: String,
    /// The radius in world units.
    pub radius: f32,
}

/// The program's string for a door clicked from out of reach (both
/// generations' reads); it says the string and sends nothing.
pub const OUT_OF_REACH: u32 = 1462;

/// A click from out of reach, refused in the program's own string.
fn out_of_reach() -> Refused {
    Refused::because("door is out of reach").officially(OUT_OF_REACH)
}

/// Zone-local door state. Unknown IDs never create synthetic doors.
#[derive(Clone, Debug, Default)]
pub struct Doors {
    /// Definitions by ID; of the static objects, the last one listed.
    doors: BTreeMap<u8, Door>,
    /// Every static object listed, in order.
    statics: Vec<Door>,
}

impl Doors {
    /// The program's base reach for a door, before its size terms
    /// ([`crate::reach`]); not a claim about server lock/key rules.
    pub const USE_DISTANCE: f32 = 20.0;

    /// How far from a door's origin where it stands now a clicked point may
    /// lie, before the player's size: ours, not the program's, a guard
    /// against a host's fault (6.530).
    pub const MOST_POINT_FROM_DOOR: f32 = 200.0;

    /// Encodes ordinary use after checking the current door table and player position.
    ///
    /// # Errors
    /// Refuses static objects, unknown doors, invalid own IDs and non-finite or
    /// distant positions.
    pub fn click_packet(
        &self,
        id: u8,
        player_id: u16,
        position: Position,
    ) -> Result<EncodedCommand, Refused> {
        self.check_click(id, player_id, position, crate::reach::TITANIUM.doors)?;
        Ok(titanium_click(id, player_id, None))
    }

    /// Checks a click on a door against the current door table and the
    /// player's position: the door must still be there and within reach.
    /// Nothing uses a static object, so a click on one never goes out.
    ///
    /// # Errors
    /// Refuses static objects, unknown doors, invalid own IDs and non-finite or
    /// distant positions; a player out of reach in the program's string
    /// ([`OUT_OF_REACH`]).
    pub fn check_click(
        &self,
        id: u8,
        player_id: u16,
        position: Position,
        reach: crate::reach::Reach,
    ) -> Result<(), Refused> {
        self.check_click_raised(id, player_id, position, reach, 0.0)
    }

    /// [`Self::check_click`] for a door standing `raised` above its placed
    /// height now, as a Titanium lift does ([`titanium::Lifts::offset`]):
    /// the reach runs to the door's origin where it stands now. It is for a
    /// click with no clicked point (a key, a script): the program measures
    /// from the clicked point ([`Self::check_click_at`]), so this is
    /// stricter than the program (recording checklist 6.436).
    ///
    /// # Errors
    /// As [`Self::check_click`].
    pub fn check_click_raised(
        &self,
        id: u8,
        player_id: u16,
        position: Position,
        reach: crate::reach::Reach,
        raised: f32,
    ) -> Result<(), Refused> {
        Refused::unless(id != STATIC_ID, "a static object cannot be used")?;
        let door = self.doors.get(&id).ok_or("door is no longer available")?;
        Refused::unless(player_id != 0, "player position is unavailable")?;
        let now = Position {
            z: door.position.z + raised,
            ..door.position
        };
        if !reach.admits(position, now) {
            return Err(out_of_reach());
        }
        Ok(())
    }

    /// Checks a Titanium click on a door at `point`, where the click ray hit
    /// the door's model as drawn: the program measures in 3-D from that
    /// point to the player and refuses only past the player's size and 20
    /// (0x49812e, 0x4906c5, 0x48f790, 0x435b55, 0x644368; read R16b, R16e).
    /// There is no door-radius term. `raised` is the lift offset, as
    /// [`Self::check_click_raised`], for the guard below.
    ///
    /// The comparison is the program's "more than" exactly, and nothing but
    /// the size and 20 enters the limit (recording checklist 6.530).
    ///
    /// The point is the host's; the session has no door geometry to check
    /// it lies on the door. As a guard against a host's fault, ours and not
    /// the program's, a point more than [`Self::MOST_POINT_FROM_DOOR`] and
    /// the player's size from the door's origin where it stands now is
    /// refused as malformed.
    ///
    /// # Errors
    /// As [`Self::check_click`]; also a point, size or lift offset that is
    /// not finite, a negative size, or a point that far from the door. Only
    /// a player too far from the point is refused in the program's string
    /// ([`OUT_OF_REACH`]).
    pub fn check_click_at(
        &self,
        id: u8,
        player_id: u16,
        position: Position,
        click: Clicked,
    ) -> Result<(), Refused> {
        Refused::unless(id != STATIC_ID, "a static object cannot be used")?;
        let door = self.doors.get(&id).ok_or("door is no longer available")?;
        Refused::unless(player_id != 0, "player position is unavailable")?;
        let Clicked {
            point,
            size,
            raised,
        } = click;
        Refused::unless(
            [point.x, point.y, point.z, size, raised]
                .iter()
                .all(|value| value.is_finite())
                && size >= 0.0,
            "The point you clicked is not a place.",
        )?;
        let now = Position {
            z: door.position.z + raised,
            ..door.position
        };
        Refused::unless(
            distance(point, now) <= Self::MOST_POINT_FROM_DOOR + size,
            "The point you clicked is not on that door.",
        )?;
        let distance = distance(point, position);
        if !(distance.is_finite() && distance <= size + Self::USE_DISTANCE) {
            return Err(out_of_reach());
        }
        Ok(())
    }
    /// Current server-provided definitions in stable door-ID order. Static
    /// objects share one ID, so only the last one listed is here;
    /// [`Doors::admission`] carries them all.
    #[must_use]
    pub fn entries(&self) -> &BTreeMap<u8, Door> {
        &self.doors
    }

    /// Applies an already validated packet. A new definition resets previous animation state.
    pub fn apply(&mut self, update: &DoorUpdate) {
        match update {
            DoorUpdate::RemoveAll => {
                self.doors.clear();
                self.statics.clear();
            }
            DoorUpdate::Spawn(doors) => {
                for door in doors {
                    if door.id == STATIC_ID {
                        self.statics.push(door.clone());
                    }
                    self.doors.insert(door.id, door.clone());
                }
            }
            DoorUpdate::Move { id, action } => {
                if let Some(door) = self.doors.get_mut(id) {
                    door.action = Some(*action);
                }
            }
        }
    }

    /// Reconstructs admission state without losing actions received during
    /// loading, with every static object.
    #[must_use]
    pub fn admission(&self) -> DoorUpdate {
        DoorUpdate::Spawn(
            self.doors
                .values()
                .filter(|door| door.id != STATIC_ID)
                .chain(&self.statics)
                .cloned()
                .collect(),
        )
    }
}

/// A click on a door at a point: where the click ray hit its model, the
/// player's size as the program counts it (spawn +0x23c), and how far a lift
/// stands above its placed height now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clicked {
    /// Where the click ray hit the door's model as drawn.
    pub point: Position,
    /// The player's size, in world units.
    pub size: f32,
    /// The door's height above its placed height now.
    pub raised: f32,
}

/// The 3-D distance between two places.
fn distance(from: Position, to: Position) -> f32 {
    (to.x - from.x).hypot(to.y - from.y).hypot(to.z - from.z)
}

/// What a door click names as held: the cursor item, and the skill the
/// program sends with it (read R49-22b, 0x49812e).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeldItem {
    /// The server's item ID of the cursor item.
    pub id: u32,
    /// The player's Pick Lock value when the item is a lockpick (item type
    /// 12, not a container), else 0. Keys carry 0.
    pub skill: u32,
}

/// The item type of a lockpick, whose door click carries the Pick Lock value.
pub const LOCKPICK_ITEM_TYPE: u8 = 12;

/// The most a door click's skill carries (0x4906c5 clamps it to 0xfe).
const MOST_SKILL: u32 = 0xfe;

/// Titanium's `OP_ClickDoor` for the player using a door, already checked,
/// with what the cursor holds, if anything (6.537, read R49-22b).
///
/// The program writes 16 bytes (0x4906c5): the door at +0, the skill at +4
/// (at most 254), the cursor item's ID at +8 (-1 for an empty cursor) and the
/// clicker at +12. Bytes 1 to 3 are never written: they are left over from
/// the stack, and the official client's recordings show 3 in byte 1, which
/// this keeps. No server reads them.
#[must_use]
#[expect(
    clippy::indexing_slicing,
    reason = "every offset is a constant inside the buffer this function sized"
)]
pub fn titanium_click(id: u8, player_id: u16, held: Option<HeldItem>) -> EncodedCommand {
    let mut body = vec![0; 16];
    body[0] = id;
    body[1] = 3;
    let (item, skill) = held.map_or((u32::MAX, 0), |held| (held.id, held.skill.min(MOST_SKILL)));
    body[4..8].copy_from_slice(&skill.to_le_bytes());
    // Stock EQEmu reads none of this: it takes the key from its own copy of
    // the inventory.
    body[8..12].copy_from_slice(&item.to_le_bytes());
    body[12..14].copy_from_slice(&player_id.to_le_bytes());
    EncodedCommand {
        opcode: CLICK_OPCODE,
        body,
    }
}

/// Decodes exact Titanium door records, rejecting a malformed batch atomically.
///
/// # Errors
/// Rejects partial records, tables of more than 500 doors, a repeated ID other
/// than a static object's, and non-finite placement coordinates.
pub fn decode(opcode: u16, body: &[u8]) -> Result<Option<DoorUpdate>> {
    match opcode {
        0x77d0 => {
            ensure!(body.is_empty(), "invalid door removal length");
            Ok(Some(DoorUpdate::RemoveAll))
        }
        0x700d => door_move(body).map(Some),
        0x4c24 => door_table(body, TITANIUM_RECORD, |record| Ok(half(record, 52)?)).map(Some),
        _ => Ok(None),
    }
}

/// Decodes a door's move: the server's 2-byte `MoveDoor_Struct`, the door
/// and the action, which stock `EQEmu` sends Titanium and `RoF2` alike with
/// no encoder (`Doors::Open`, `ForceOpen`, `ForceClose`, `ToggleState` in
/// `zone/doors.cpp`).
///
/// # Errors
/// Rejects any length but 2.
pub(crate) fn door_move(body: &[u8]) -> Result<DoorUpdate> {
    ensure!(body.len() == 2, "invalid door movement length");
    Ok(DoorUpdate::Move {
        id: byte(body, 0)?,
        action: byte(body, 1)?,
    })
}

/// Decodes a door table of `record_length`-byte records, whose fields up to
/// the parameter at 64 sit where Titanium's do, with the size as `size`
/// reads it from a record; a malformed table is refused whole.
///
/// # Errors
/// Rejects partial records, tables of more than 500 doors, a repeated ID other
/// than a static object's, non-finite placement coordinates, and a size
/// `size` refuses.
pub(crate) fn door_table(
    body: &[u8],
    record_length: usize,
    size: impl Fn(&[u8]) -> Result<u16>,
) -> Result<DoorUpdate> {
    Ok(DoorUpdate::Spawn(door_records(
        body,
        record_length,
        size,
        |door, _| Ok(door),
    )?))
}

/// The shared atomic door-table validator, with a generation-specific observation.
fn door_records<T>(
    body: &[u8],
    record_length: usize,
    size: impl Fn(&[u8]) -> Result<u16>,
    observe: impl Fn(Door, &[u8]) -> Result<T>,
) -> Result<Vec<T>> {
    ensure!(
        body.len().is_multiple_of(record_length) && body.len() <= MOST_DOORS * record_length,
        "invalid door table length"
    );
    let mut ids = std::collections::BTreeSet::new();
    let mut doors = Vec::with_capacity(body.len() / record_length);
    for record in body.chunks_exact(record_length) {
        let position = Position {
            x: f32::from_bits(word(record, 36)?),
            y: f32::from_bits(word(record, 32)?),
            z: f32::from_bits(word(record, 40)?),
            heading: f32::from_bits(word(record, 44)?),
        };
        ensure!(
            [position.x, position.y, position.z, position.heading]
                .iter()
                .all(|v| v.is_finite()),
            "non-finite door placement"
        );
        let id = byte(record, 60)?;
        ensure!(id == STATIC_ID || ids.insert(id), "duplicate door ID");
        let end = between(record, 0, 32)?
            .iter()
            .position(|b| *b == 0)
            .unwrap_or(32);
        let size = size(record)?;
        let door = Door {
            id,
            model: String::from_utf8_lossy(between(record, 0, end)?).into_owned(),
            position,
            incline: word(record, 48)?,
            size,
            open_type: byte(record, 61)?,
            state_at_spawn: byte(record, 62)?,
            invert_state: byte(record, 63)?,
            parameter: word(record, 64)?,
            action: None,
        };
        doors.push(observe(door, record)?);
    }
    Ok(doors)
}

/// What the player and the host do about doors. Each arrives under one
/// [`Stamp`](crate::stamp::Stamp) in a [`Stamped`](crate::stamp::Stamped)
/// envelope. A click grows stale with age; the host's door radii never do.
#[derive(Clone, Debug, PartialEq)]
pub enum DoorCommand {
    /// Use an ordinary nearby door; no lockpicking or cursor-item action is implied.
    Click {
        /// ID from this zone's server-provided door table.
        door_id: u8,
        /// Where the host's click ray hit the door's model as drawn, in
        /// server axes; the session measures the reach from it, as the
        /// Titanium program does (0x49812e, 0x4906c5; read R16b, R16e).
        /// None where the host cast no ray (a key, a script): the reach then
        /// runs to the door's origin, which is stricter.
        point: Option<crate::world::Position>,
    },
    /// The radius of each door model the host draws, at the door's size,
    /// which the session's lift carry measures its rider reach with
    /// ([`titanium::Lifts::set_radii`]). Each list replaces the
    /// last; a door it doesn't name, or one now drawing another model, keeps
    /// the program's reach for a door without a model.
    Radii {
        /// The radii, by door.
        radii: Vec<DoorRadius>,
    },
}

impl DoorCommand {
    /// Whether the command grows stale with age. Every command is named, so
    /// a new one must choose.
    #[must_use]
    pub const fn expires(&self) -> bool {
        match self {
            Self::Click { .. } => true,
            Self::Radii { .. } => false,
        }
    }

    /// The command's name, without any payload, for diagnostics.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Click { .. } => "ClickDoor",
            Self::Radii { .. } => "DoorRadii",
        }
    }
}

/// What became of a door request, for one admission in an
/// [`Admitted`](crate::stamp::Admitted) envelope.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum DoorAnswer {
    /// Result of validating/submitting a door request, not proof that the door opened.
    Action {
        /// Requested door identifier.
        door_id: u8,
        /// Local rejection; None means submission to transport succeeded.
        error: Option<String>,
        /// The program's string for the rejection, where it says one: 1462
        /// for a door out of reach ([`OUT_OF_REACH`]).
        string_id: Option<u32>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn endpoint_does_not_double_invert_server_state() {
        let mut body = [0u8; 80];
        body[62] = 1;
        body[63] = 1;
        let DoorUpdate::Spawn(mut doors) = decode(0x4c24, &body).unwrap().unwrap() else {
            panic!("spawn")
        };
        let door = &mut doors[0];
        assert_eq!(door.active_endpoint(), Some(true));
        door.action = Some(3);
        assert_eq!(door.active_endpoint(), Some(false));
        door.action = Some(2);
        assert_eq!(door.active_endpoint(), Some(true));
        door.action = Some(255);
        assert_eq!(door.active_endpoint(), None);
        door.action = None;
        door.state_at_spawn = 255;
        assert_eq!(door.active_endpoint(), None);
    }
    #[test]
    fn removal_discards_definitions_actions_and_click_eligibility() {
        let mut body = [0u8; 80];
        body[60] = 7;
        let spawn = decode(0x4c24, &body).unwrap().unwrap();
        let mut state = Doors::default();
        state.apply(&spawn);
        state.apply(&DoorUpdate::Move { id: 7, action: 2 });
        assert!(state.click_packet(7, 1, Position::default()).is_ok());
        assert!(decode(0x77d0, &[0]).is_err());
        state.apply(&decode(0x77d0, &[]).unwrap().unwrap());
        assert!(state.entries().is_empty());
        assert!(state.click_packet(7, 1, Position::default()).is_err());
        assert_eq!(state.admission(), DoorUpdate::Spawn(Vec::new()));
        state.apply(&DoorUpdate::Move { id: 7, action: 2 });
        assert!(state.entries().is_empty());
        state.apply(&spawn);
        assert_eq!(state.entries()[&7].action, None);
    }
    #[test]
    fn placement_actions_and_admission_preserve_server_fields() {
        let mut body = [0u8; 80];
        body[..4].copy_from_slice(b"TEST");
        for (offset, value) in [(32, -12f32), (36, 27.5), (40, 9.0), (44, 128.0)] {
            body[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        body[52] = 100;
        body[60..64].copy_from_slice(&[7, 255, 1, 1]);
        let update = decode(0x4c24, &body).unwrap().unwrap();
        let mut state = Doors::default();
        state.apply(&update);
        let door = &state.entries()[&7];
        assert_eq!(
            (door.position.x, door.position.y, door.model.as_str()),
            (27.5, -12.0, "TEST")
        );
        assert_eq!(
            (door.open_type, door.state_at_spawn, door.invert_state),
            (255, 1, 1)
        );
        state.apply(&decode(0x700d, &[7, 253]).unwrap().unwrap());
        state.apply(&DoorUpdate::Move { id: 8, action: 1 });
        let mut admitted = Doors::default();
        admitted.apply(&state.admission());
        assert_eq!(admitted.entries().len(), 1);
        assert_eq!(admitted.entries()[&7].action, Some(253));
        let position = admitted.entries()[&7].position;
        let packet = admitted.click_packet(7, 0x1234, position).unwrap();
        assert_eq!(packet.opcode, CLICK_OPCODE);
        assert_eq!(packet.body[0], 7);
        assert_eq!(
            &packet.body[1..12],
            &[3, 0, 0, 0, 0, 0, 0, 255, 255, 255, 255]
        );
        assert_eq!(&packet.body[12..], &[0x34, 0x12, 0, 0]);
        assert!(admitted.click_packet(7, 0, position).is_err());
        assert!(admitted.click_packet(8, 1, position).is_err());
        let mut distant = position;
        distant.z += Doors::USE_DISTANCE + 1.0;
        assert!(admitted.click_packet(7, 1, distant).is_err());
        distant.z = f32::NAN;
        assert!(admitted.click_packet(7, 1, distant).is_err());
        assert_eq!(admitted.entries()[&7].action, Some(253));
        admitted.apply(&update);
        assert_eq!(admitted.entries()[&7].action, None);
        for length in 1..80 {
            assert!(decode(0x4c24, &body[..length]).is_err());
        }
        assert!(decode(0x4c24, &body.repeat(2)).is_err());
        body[40..44].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(decode(0x4c24, &body).is_err());
        for bytes in [&[][..], &[7], &[7, 1, 0]] {
            assert!(decode(0x700d, bytes).is_err());
        }
    }

    /// One door record with this ID and model, at this x.
    fn record(id: u8, model: &[u8], x: f32) -> [u8; 80] {
        let mut body = [0u8; 80];
        body[..model.len()].copy_from_slice(model);
        body[36..40].copy_from_slice(&x.to_le_bytes());
        body[60] = id;
        body
    }

    fn models(update: &DoorUpdate) -> Vec<&str> {
        let DoorUpdate::Spawn(doors) = update else {
            panic!("spawn")
        };
        doors.iter().map(|door| door.model.as_str()).collect()
    }

    #[test]
    fn static_objects_repeat_id_255_and_are_all_kept_but_never_used() {
        let body = [
            record(255, b"ROCKA", 1.0),
            record(7, b"DOOR", 2.0),
            record(255, b"ROCKB", 3.0),
        ]
        .concat();
        let update = decode(0x4c24, &body).unwrap().unwrap();
        assert_eq!(models(&update), ["ROCKA", "DOOR", "ROCKB"]);
        let mut state = Doors::default();
        state.apply(&update);
        assert_eq!(
            state.entries().keys().copied().collect::<Vec<_>>(),
            [7, 255]
        );
        assert_eq!(state.entries()[&255].model, "ROCKB");
        let admission = state.admission();
        assert_eq!(models(&admission), ["DOOR", "ROCKA", "ROCKB"]);
        let mut admitted = Doors::default();
        admitted.apply(&admission);
        assert_eq!(admitted.admission(), admission);
        let at = |x| Position {
            x,
            ..Position::default()
        };
        assert!(state.click_packet(7, 1, at(2.0)).is_ok());
        for x in [1.0, 3.0] {
            let refused = state.click_packet(255, 1, at(x)).unwrap_err();
            assert_eq!(refused.reason(), "a static object cannot be used");
        }
        state.apply(&DoorUpdate::RemoveAll);
        assert!(state.entries().is_empty());
        assert_eq!(state.admission(), DoorUpdate::Spawn(Vec::new()));
    }

    #[test]
    fn a_repeated_door_id_other_than_a_static_objects_refuses_the_table() {
        let body = [record(7, b"DOOR", 0.0), record(7, b"GATE", 1.0)].concat();
        let error = decode(0x4c24, &body).unwrap_err();
        assert_eq!(error.to_string(), "duplicate door ID");
    }

    #[test]
    fn a_table_holds_up_to_500_doors() {
        let table = |count: usize| {
            (0..count)
                .flat_map(|index| record(u8::try_from(index).unwrap_or(255), b"DOOR", 0.0))
                .collect::<Vec<_>>()
        };
        let update = decode(0x4c24, &table(300)).unwrap().unwrap();
        let mut state = Doors::default();
        state.apply(&update);
        assert_eq!(state.entries().len(), 256);
        assert_eq!(models(&state.admission()).len(), 300);
        assert!(decode(0x4c24, &table(500)).is_ok());
        let error = decode(0x4c24, &table(501)).unwrap_err();
        assert_eq!(error.to_string(), "invalid door table length");
    }
}
