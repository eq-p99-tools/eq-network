//! Titanium death, boundary destinations and zone-transfer layouts.
//!
//! Layout references: EQEmu common/patches/titanium_structs.h and
//! `common/eq_packet_structs.h`. Spatial boundary detection belongs to the client;
//! the network layer validates its request against current admission state.
use crate::read::{between, byte, float, half, rest, signed_word, word};
use crate::{command::EncodedCommand, world::Position};
use anyhow::{ensure, Result};
use serde::Serialize;
mod points;
pub use points::{BoundaryRoute, LocalPad, PadLines, ZoneLineDestination, ZonePoint, ZonePoints};

/// `OP_ZoneChange`: the client's transfer request, and the server's answer.
pub const CHANGE_OPCODE: u16 = 0x5dd8;
/// `OP_SendZonepoints`: the destinations the zone numbered for its zone lines.
pub const POINTS_OPCODE: u16 = 0x3eba;
/// `OP_ZonePlayerToBind`: the server returning the player to their bind point.
pub const TO_BIND_OPCODE: u16 = 0x385e;
/// `OP_RequestClientZoneChange`: the server moving the player.
pub const MOVE_OPCODE: u16 = 0x7834;
/// `OP_ZoneServerInfo`: the next zone's address.
pub const HANDOFF_OPCODE: u16 = 0x61b6;
/// `OP_SaveOnZoneReq`: the client asking the zone it is leaving to save the
/// player (`EQEmu` `utils/patches/patch_Titanium.conf`).
pub const SAVE_ON_ZONE_OPCODE: u16 = 0x1540;
/// `OP_Save`: the client asking the zone to save the player on an event
/// (0x4a1350; read R49-22g), with the event's reason at +4.
pub const EVENT_SAVE_OPCODE: u16 = 0x736b;
/// `OP_DeleteSpawn`: the client taking its own spawn out of the zone it is
/// leaving; the server's copy tells the zone a spawn left.
pub const DEPART_OPCODE: u16 = 0x55bc;
/// Titanium's `OP_ZoneUnavail`: the world saying the zone the player is
/// entering is down.
pub const TITANIUM_UNAVAILABLE_OPCODE: u16 = 0x407c;
/// `EQMac`'s `OP_ZoneUnavail`.
pub const EQMAC_UNAVAILABLE_OPCODE: u16 = 0x0580;

/// A received repositioning within the current zone admission. The server
/// can issue this for a pad, spell, or scripted movement.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct SameZoneRelocation {
    /// Admission that supplied this server instruction.
    pub session_id: u64,
    /// The admitted player's spawn ID.
    pub spawn_id: u16,
    /// Absolute landing from the received move.
    pub position: Position,
}

/// A local WLD pad origin assignment after submitting its entry. The ordinary
/// movement stream will carry the landing. This event reports no server reply.
/// The host must finish its first physics step with
/// [`crate::zoning::ZoningCommand::FinishLocalPad`]. See that command's retry
/// and disconnect/re-entry contract; no deadline sends the raw landing.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct LocalPadCrossing {
    /// Current zone admission.
    pub session_id: u64,
    /// The admitted player's spawn ID.
    pub spawn_id: u16,
    /// Local one-shot completion identity, scoped to this admission.
    pub revision: u64,
    /// Position submitted on entry.
    pub entry: Position,
    /// Local position after crossing.
    pub landing: Position,
}

/// The host's single arrival-floor observation and physical vertical speed.
/// This is local collision state, never a server-confirmed placement.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PadArrivalStep {
    /// Floor cached by the origin+1, radius0.1*S pad probe, or a real miss.
    pub floor: Option<f32>,
    /// Body origin-to-soles offset S used by that probe.
    pub stand_height: f32,
    /// Actual upward-positive speed before the first-step floor rule,
    /// in world units per second.
    pub vertical_speed: f32,
}

/// The movement owner accepted this pad's first physics step locally.
/// It sends no packet itself; the ordinary update gate owns the next send.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct LocalPadCompletion {
    /// The admission/entry/landing identity that was completed.
    pub crossing: LocalPadCrossing,
    /// Actual origin after the first-step floor rule.
    pub position: Position,
}

/// A pending destination selected by a server offer or local boundary.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ZoneOffer {
    /// Destination zone ID, or zero for a server-resolved bind destination.
    pub zone_id: u16,
    /// Destination instance ID.
    pub instance_id: u16,
    /// Server coordinates and heading; final admission remains authoritative.
    pub position: Position,
    /// Opaque request reason echoed in the response.
    pub reason: u32,
    /// Whether the server is returning the character to its bind point.
    pub to_bind: bool,
    /// Whether the server asked for the transfer, rather than the client crossing
    /// a zone line.
    pub solicited: bool,
}

/// Titanium's answer taking a transfer: the character's name, the zone and
/// instance, where to, and the offer's reason echoed back.
///
/// # Errors
/// Rejects names that cannot fit the NUL-terminated Titanium name field, and
/// non-finite coordinates.
#[expect(
    clippy::indexing_slicing,
    reason = "the length checks above keep each text inside the buffer this function sized"
)]
pub fn titanium_answer(
    character: &str,
    (zone_id, instance_id): (u16, u16),
    position: Position,
    reason: u32,
) -> Result<EncodedCommand> {
    ensure!(
        !character.is_empty() && character.len() < 64 && !character.contains('\0'),
        "invalid character name"
    );
    ensure!(finite(position), "invalid zone coordinates");
    let mut body = vec![0; 88];
    body[..character.len()].copy_from_slice(character.as_bytes());
    body[64..66].copy_from_slice(&zone_id.to_le_bytes());
    body[66..68].copy_from_slice(&instance_id.to_le_bytes());
    for (offset, value) in [(68, position.y), (72, position.x), (76, position.z)] {
        body[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    body[80..84].copy_from_slice(&reason.to_le_bytes());
    Ok(EncodedCommand {
        opcode: CHANGE_OPCODE,
        body,
    })
}

/// What the save before leaving a zone holds, as far as this client knows
/// it for certain. The default, with no place, is the save sent when the
/// session has none to give.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Save {
    /// The place and heading the profile holds as the player leaves: aboard
    /// a boat transfer the session still finds the boat for, the place in
    /// the boat's frame; else where the accepted zone request goes.
    pub position: Option<Position>,
    /// The raw name of the boat the player is aboard.
    pub vehicle: Option<String>,
}

/// Where the save keeps its fields (0x4976bf; R36b §1).
const SAVE_POSITION: usize = 0x05;
const SAVE_HEADING: usize = 0x11;
const SAVE_VEHICLE: usize = 0x6d;
/// How many bytes from +0x05 the save's checksum covers.
const SAVE_CHECKED: usize = 0xb8;
/// The byte 0x4a1350 stores its event's reason in; 0x4976bf leaves it 0
/// (read R49-22g §5).
const SAVE_REASON: usize = 0x04;

/// The event reasons 0x4a1350 stores at +4, for the events this session
/// saves on (read R49-22g §1; checklist 6.615).
pub mod save_reason {
    /// `/roleplay` (0x46a3fa).
    pub const ROLEPLAY: u8 = 0x0a;
    /// `/anonymous` (0x4726f1).
    pub const ANONYMOUS: u8 = 0x0b;
    /// The merchant window's close (0x537149); which window it is, is
    /// inferred.
    pub const MERCHANT_CLOSED: u8 = 0x14;
    /// The server's `OP_LootComplete` (0xa94) or `OP_EndLootRequest`
    /// (0x2316), whose handler saves (0x52b05d).
    pub const LOOT_ENDED: u8 = 0x15;
    /// A bind spell (SPA 25) landing on the player where the zone lets them
    /// bind (0x415354; reads R49-22i, R49-22j; see [`crate::binding`]).
    pub const BIND_LANDED: u8 = 0x0e;
}

/// Titanium's checksum 0x4b6c04 (read R36c): the reflected CRC-32 table
/// (0xEDB88320) from a seed of all ones, with no final inversion, which is
/// the bitwise NOT of the ordinary CRC-32.
#[must_use]
pub fn save_checksum(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    crc
}

/// Titanium's request that the zone save the player before they leave it
/// (`OP_SaveOnZoneReq`, 0xc0 bytes), as the program builds every one
/// (0x4976bf; reads R36b §1, R49-36b) and as 11 official-client saves in
/// Adam's P99 and local `EQEmu` recordings carry it:
///
/// - the place at +0x05, +0x09 and +0x0d, unaligned, in the zone request's
///   axis order (y, x, z; read R36c). That it is the accepted request's
///   destination is capture-derived: it equals the request's in all 10
///   recorded saves whose request decoded;
/// - the heading at +0x11 as a 32-bit integer, cut toward zero
///   (capture-derived: a heading of 479.5 saved 479, and a reason 6
///   transfer saved 0xffffffff, which a heading of -1 gives here);
/// - the vehicle name at +0x6d;
/// - the checksum at +0 over the 0xb8 bytes from +0x05 ([`save_checksum`]),
///   always, as in every recorded save.
///
/// Aboard, the place and heading are in the boat's frame. The 22 values at
/// +0x15 and the four at +0xad to +0xb9 aren't identified; the recordings'
/// bytes there change from save to save like leftover memory, and this
/// client leaves them zero (inferred). `EQEmu` reads nothing in the body
/// (`Handle_OP_SaveOnZoneReq` calls `Handle_OP_Save`); what Project 1999
/// reads is unrecorded (6.145).
#[must_use]
pub fn titanium_save_on_zone(save: &Save) -> EncodedCommand {
    titanium_save(save, SAVE_ON_ZONE_OPCODE, 0)
}

/// Titanium's event save (`OP_Save`, 0xc0 bytes), as 0x4a1350 builds it
/// (read R49-22g §5): the same layout as [`titanium_save_on_zone`]'s, with
/// the event's `reason` ([`save_reason`]) at +4. The place is the player's
/// own at the moment of the save, which 0x4a1350 copies from the spawn
/// first (R49-22h §4), in the same axis order.
#[must_use]
pub fn titanium_event_save(save: &Save, reason: u8) -> EncodedCommand {
    titanium_save(save, EVENT_SAVE_OPCODE, reason)
}

/// Both saves' body: one encoder (6.615 P4).
#[expect(
    clippy::indexing_slicing,
    reason = "constant offsets, and the vehicle's name is checked against its field, inside the buffer this function sized"
)]
fn titanium_save(save: &Save, opcode: u16, reason: u8) -> EncodedCommand {
    let mut body = vec![0; 192];
    body[SAVE_REASON] = reason;
    if let Some(position) = save.position {
        // The zone request's order: y, then x, then z.
        for (index, value) in [position.y, position.x, position.z].into_iter().enumerate() {
            let at = SAVE_POSITION + index * 4;
            body[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        body[SAVE_HEADING..SAVE_HEADING + 4]
            .copy_from_slice(&whole(position.heading).to_le_bytes());
    }
    if let Some(name) = save
        .vehicle
        .as_deref()
        .filter(|name| name.len() < crate::boats::riders::NAME_LENGTH)
    {
        body[SAVE_VEHICLE..SAVE_VEHICLE + name.len()].copy_from_slice(name.as_bytes());
    }
    let checksum = save_checksum(&body[SAVE_POSITION..SAVE_POSITION + SAVE_CHECKED]);
    body[..4].copy_from_slice(&checksum.to_le_bytes());
    EncodedCommand { opcode, body }
}

/// The save's heading: the whole number cut toward zero, as the recorded
/// saves hold it; a heading too large for 32 bits, or not a number, takes
/// the nearest that fits, or 0.
fn whole(heading: f32) -> i32 {
    // Rust's cast cuts toward zero and saturates, NaN giving 0.
    #[allow(clippy::cast_possible_truncation)]
    let whole = heading as i32;
    whole
}

/// Titanium's departure: the player's own spawn, as a 32-bit ID.
#[must_use]
pub fn titanium_depart(spawn_id: u16) -> EncodedCommand {
    EncodedCommand {
        opcode: DEPART_OPCODE,
        body: u32::from(spawn_id).to_le_bytes().to_vec(),
    }
}

/// Where the player returns once they die, from their profile.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct BindPoint {
    /// The bind point's zone.
    pub zone_id: u16,
    /// Where in it.
    pub position: Position,
}

/// The reason a move home after death carries
/// (`ZC_RepopToHomeAtDeath`, TAKP `common/eq_constants.h`), which
/// Titanium's server offer gives too.
pub const HOME_AT_DEATH: u32 = 10;

impl BindPoint {
    /// The move home to this bind point, as the client asks for it.
    #[must_use]
    pub const fn offer(&self) -> ZoneOffer {
        ZoneOffer {
            zone_id: self.zone_id,
            instance_id: 0,
            position: self.position,
            reason: HOME_AT_DEATH,
            to_bind: true,
            solicited: true,
        }
    }
}

/// The zone's answer to a transfer request, as a client generation reads it.
#[derive(Clone, Debug, PartialEq)]
pub struct ZoneAnswer {
    /// The character it names.
    pub character: String,
    /// The zone it answers for.
    pub zone_id: u16,
    /// The zone's instance; zero where the generation has none.
    pub instance_id: u16,
    /// Where in the zone, as x, y and z: Titanium's answer carries it, and
    /// `EQMac`'s does not.
    pub position: Option<(f32, f32, f32)>,
    /// One for a success, else the server's own code.
    pub success: i32,
}

impl ZoneAnswer {
    /// Titanium's 88-byte answer: the name, the zone and instance, where in
    /// it, and the outcome.
    ///
    /// # Errors
    /// Rejects another length and an unterminated name.
    pub fn titanium(body: &[u8]) -> Result<Self> {
        ensure!(body.len() == 88, "invalid zone response length");
        Ok(Self {
            character: name(between(body, 0, 64)?)?,
            zone_id: half(body, 64)?,
            instance_id: half(body, 66)?,
            position: Some((float(body, 72)?, float(body, 68)?, float(body, 76)?)),
            success: signed_word(body, 84)?,
        })
    }
}

/// A NUL-terminated name in a fixed field.
///
/// # Errors
/// Rejects a name without its NUL.
pub(crate) fn name(field: &[u8]) -> Result<String> {
    let end = field
        .iter()
        .position(|v| *v == 0)
        .ok_or_else(|| anyhow::anyhow!("unterminated zone response name"))?;
    Ok(String::from_utf8_lossy(between(field, 0, end)?).into_owned())
}

impl ZoneOffer {
    /// A non-bind offer to this exact zone/instance relocates without a zone-change reply.
    #[must_use]
    pub fn local_position(&self, current_zone: (u16, u16)) -> Option<Position> {
        (!self.to_bind && self.zone_id != 0 && (self.zone_id, self.instance_id) == current_zone)
            .then_some(self.position)
    }

    /// Encodes the pending transfer request, preserving its destination and reason.
    ///
    /// # Errors
    /// Rejects names that cannot fit the NUL-terminated Titanium name field.
    pub fn response(&self, character: &str) -> Result<EncodedCommand> {
        titanium_answer(
            character,
            (self.zone_id, self.instance_id),
            self.position,
            self.reason,
        )
    }
}

/// What Titanium passes to its damage display before announcing a death.
/// The raw fields remain available even for an unfamiliar attack type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct KillingBlow {
    /// Damage type, as in [`crate::combat::Damage::kind`].
    pub kind: u8,
    /// Spell field, including zero or the no-spell sentinel.
    pub spell_id: u16,
    /// Signed hit amount or outcome code.
    pub amount: i32,
}

/// One death notification; other entities dying must not interrupt the player.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Death {
    /// Entity that died.
    pub spawn_id: u32,
    /// Entity that dealt the fatal blow, or zero.
    pub killer_id: u32,
    /// Corpse entity ID.
    pub corpse_id: u32,
    /// Legacy word at byte 20 (zero on `EQMac`). Titanium reads its low
    /// byte as the attack type. Do not use it as a bind destination.
    pub bind_zone_id: u32,
    /// Titanium's last hit for display, absent on other generations.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub killing_blow: Option<KillingBlow>,
    /// The corpse's name, which the session gives it from the spawn that
    /// died, by the client generation's rule ([`crate::world::corpse_name`]);
    /// None where the rule is not checked or the spawn was not seen.
    pub corpse_name: Option<String>,
}

impl Death {
    /// The last hit as Titanium displays it, before naming the corpse.
    /// This is part of the death, never a second hit or a push.
    #[must_use]
    pub fn display_damage(&self) -> Option<crate::combat::Damage> {
        fn display_id(id: u32) -> u16 {
            let [lo, hi, ..] = id.to_le_bytes();
            u16::from_le_bytes([lo, hi])
        }

        let hit = self.killing_blow?;
        Some(crate::combat::damage_fields(
            (display_id(self.spawn_id), display_id(self.killer_id)),
            hit.kind,
            hit.spell_id,
            hit.amount,
            None,
        ))
    }
}

/// Decode one Titanium death. Before naming the corpse, the original
/// program's death handler calls the ordinary damage formatter with the
/// low halves of the two spawn IDs and spell, the low byte at 20 and the
/// signed amount at 24. This agrees with the attack type in stock
/// `EQEmu`'s unencoded `Death_Struct` (`common/eq_packet_structs.h`).
///
/// # Errors
/// Rejects malformed lengths.
pub fn death(body: &[u8]) -> Result<Death> {
    let mut event = death_record(body)?;
    event.killing_blow = Some(KillingBlow {
        kind: byte(body, 20)?,
        spell_id: half(body, 16)?,
        amount: signed_word(body, 24)?,
    });
    Ok(event)
}

/// Stock `EQEmu` sends the same layout to Titanium and `RoF2`.
/// Keep the old word at 20 intact for readers of either generation.
pub(crate) fn death_record(body: &[u8]) -> Result<Death> {
    ensure!(body.len() == 32, "invalid Titanium death length");
    Ok(Death {
        spawn_id: word(body, 0)?,
        killer_id: word(body, 4)?,
        corpse_id: word(body, 8)?,
        bind_zone_id: word(body, 20)?,
        killing_blow: None,
        corpse_name: None,
    })
}

/// Reads the world's word that the zone the player is entering is down
/// (`ZoneUnavail_Struct`, 24 bytes on every server): the zone's short name,
/// NUL-terminated in the first 16 bytes, and none when the world could not
/// name it.
///
/// # Errors
/// Rejects any length but 24, and a name that is not plain ASCII.
pub fn unavailable(body: &[u8]) -> Result<Option<String>> {
    ensure!(body.len() == 24, "invalid zone-unavailable length");
    let name = crate::world::until_nul(between(body, 0, 16)?);
    ensure!(
        name.iter().all(u8::is_ascii_graphic),
        "invalid unavailable zone name"
    );
    Ok((!name.is_empty()).then(|| String::from_utf8_lossy(name).into_owned()))
}

/// Decode a server zone offer; bind packets use X/Y order, solicited packets Y/X.
///
/// # Errors
/// Rejects malformed layouts, unterminated labels, and non-finite coordinates.
pub fn offer(opcode: u16, body: &[u8]) -> Result<ZoneOffer> {
    let to_bind = opcode == TO_BIND_OPCODE;
    ensure!(to_bind || opcode == MOVE_OPCODE, "not a server zone offer");
    if to_bind {
        ensure!(
            body.len() >= 21 && rest(body, 20)?.contains(&0),
            "invalid bind destination"
        );
    } else {
        ensure!(body.len() == 24, "invalid zone offer length");
    }
    let position = Position {
        x: float(body, if to_bind { 4 } else { 8 })?,
        y: float(body, if to_bind { 8 } else { 4 })?,
        z: float(body, 12)?,
        heading: float(body, 16)?,
    };
    ensure!(finite(position), "invalid zone coordinates");
    Ok(ZoneOffer {
        zone_id: half(body, 0)?,
        instance_id: half(body, 2)?,
        position,
        reason: if to_bind {
            HOME_AT_DEATH
        } else {
            word(body, 20)?
        },
        to_bind,
        solicited: true,
    })
}

/// Whether a zone response for the active character approves its transfer.
///
/// The zone and instance it names are the server's choice, not a check on the
/// request: `EQEmu` sends a player who names no instance to the public one that
/// runs the version of the zone it serves (`zone/zoning.cpp`,
/// `Handle_OP_ZoneChange`), and the program compares neither (eqgame.exe
/// 0x4ab056).
///
/// # Errors
/// Rejects another character.
pub fn approved(answer: &ZoneAnswer, character: &str) -> Result<bool> {
    ensure!(
        answer.character.eq_ignore_ascii_case(character),
        "zone response is for another character"
    );
    Ok(answer.success == 1)
}

/// Server disposition of a pending zone transfer.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum ZoneRejection {
    /// The server cancelled zoning and supplied a position in the current zone.
    Cancelled,
    /// Exact signed response code; unknown server-specific codes are preserved.
    Server(i32),
}

impl std::fmt::Display for ZoneRejection {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let message = match self {
            Self::Cancelled => {
                return formatter.write_str("Zone transfer cancelled; position restored")
            }
            Self::Server(0) => "Zone transfer rejected",
            Self::Server(-1) => "Destination zone is not ready",
            Self::Server(-6) => "Destination requires an unavailable expansion",
            Self::Server(-7) => "Character does not meet the destination entry requirements",
            Self::Server(_) => "Zone transfer rejected",
        };
        let Self::Server(code) = self else {
            unreachable!()
        };
        write!(formatter, "{message} (server code {code})")
    }
}

/// Server disposition of a pending zone transfer.
#[derive(Clone, Debug, PartialEq)]
pub enum ZoneReply {
    /// Connect to the world server for a destination handoff.
    Approved,
    /// Stay in the current zone without an explicit correction.
    Denied(ZoneRejection),
    /// Zoning was cancelled and the server supplied rewind coordinates.
    Rewind(Position),
}

/// Interprets a zone-change response. A success naming the current zone instead
/// of the requested one means two things in `EQEmu` (`zone/zoning.cpp`): for a zone
/// line the client crossed, the server cancelled and supplies rewind coordinates
/// (`SendZoneCancel`); for a transfer the server asked for, such as an evacuation
/// or succor within the zone (offered with a stand-in zone), the server moved the
/// character and expects it to zone back in through world (`DoZoneSuccess`).
/// An answer without coordinates, as `EQMac`'s, cancels without a rewind.
/// The current zone may be named without its instance, as a server that leaves
/// the field empty would. The program itself takes
/// a cancel for an approval and leaves (eqgame.exe 0x4ab056); staying is this
/// library's departure, since the server has stopped the move. An approval
/// that names any other zone stands.
///
/// # Errors
/// Rejects another character's answer and invalid rewind coordinates.
pub fn reply(
    answer: &ZoneAnswer,
    character: &str,
    pending: &ZoneOffer,
    current_zone: (u16, u16),
    heading: f32,
) -> Result<ZoneReply> {
    if !approved(answer, character)? {
        return Ok(ZoneReply::Denied(ZoneRejection::Server(answer.success)));
    }
    let names_here = answer.zone_id == current_zone.0
        && (answer.instance_id == current_zone.1 || answer.instance_id == 0);
    if names_here
        && !pending.solicited
        && pending.zone_id != 0
        && (pending.zone_id, pending.instance_id) != current_zone
    {
        let Some((x, y, z)) = answer.position else {
            return Ok(ZoneReply::Denied(ZoneRejection::Cancelled));
        };
        let position = Position { x, y, z, heading };
        ensure!(finite(position), "invalid zone cancellation position");
        return Ok(ZoneReply::Rewind(position));
    }
    Ok(ZoneReply::Approved)
}

fn finite(p: Position) -> bool {
    [p.x, p.y, p.z, p.heading].iter().all(|v| v.is_finite())
}

/// What the host reports as the player arrives in a zone or leaves it over
/// a boundary. Each arrives under one [`Stamp`](crate::stamp::Stamp) in a
/// [`Stamped`](crate::stamp::Stamped) envelope, and each grows stale with
/// age.
#[derive(Clone, Debug, PartialEq)]
pub enum ZoningCommand {
    /// Check the admitted body's current position against this zone's underworld.
    /// The session takes the spawn, report position and safe point from its own state.
    CheckUnderworld,
    /// Stand the arriving player where the host's floor sweep found the
    /// vehicle the profile names ([`crate::boats::riders::Arrival::Aboard`]),
    /// or say it found no floor there, which sends them to the safe point.
    Arrival {
        /// The swept world position on the vehicle, or None.
        position: Option<crate::world::Position>,
    },
    /// Request a transfer after entering a boundary in the local zone assets.
    ///
    /// A same-zone pad emits `WorldEvent::LocalPadCrossed`, not a new zone
    /// admission. Its host must perform the single arrival probe and submit
    /// `FinishLocalPad`, then observe `LocalPadCompleted` or `LocalPadRefused`.
    /// Until completion the session holds ordinary movement updates. Hosts
    /// without collision/body observations must not initiate local pads;
    /// if observation fails after crossing, offer disconnect/re-entry.
    CrossLine {
        /// Asset-derived route; a reference is resolved by the network session.
        destination: ZoneLineDestination,
        /// Most recently accepted position at the detected boundary.
        position: crate::world::Position,
    },
    /// Complete only the pending local pad's first physics step. No update
    /// is forced; the existing movement gate retains its ordinary deadline.
    /// A refusal does not consume a still-current revision: correct the
    /// rejected observation and resubmit, or disconnect/re-enter if the host
    /// cannot supply it. A correction, death or rezone cancels the revision;
    /// do not retry it after that cancellation.
    FinishLocalPad {
        /// Revision supplied by that admission's `LocalPadCrossed` event.
        revision: u64,
        /// The single actual arrival-floor observation and body state.
        step: PadArrivalStep,
    },
}

impl ZoningCommand {
    /// The command's name, without any payload, for diagnostics.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::CheckUnderworld => "CheckUnderworld",
            Self::Arrival { .. } => "ArrivalPlacement",
            Self::CrossLine { .. } => "CrossZoneLine",
            Self::FinishLocalPad { .. } => "FinishLocalPad",
        }
    }
}

/// How the player leaves the world for character selection. Each arrives
/// under one [`Stamp`](crate::stamp::Stamp) in a
/// [`Stamped`](crate::stamp::Stamped) envelope, and each grows stale with
/// age.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LeaveCommand {
    /// Sit-and-wait logout to character selection, abandoned by standing or moving.
    Camp,
    /// Ordinary camp with the offered option to keep sitting through a hit
    /// during its countdown. Uses the same camp and logout requests.
    CampKeepingSeat,
    /// Send the ordinary logout without the camp preparation/countdown.
    /// Server acceptance is not implied; the ordinary reply lifecycle applies.
    AtOnce,
}

impl LeaveCommand {
    /// The command's name, without any payload, for diagnostics.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Camp => "Camp",
            Self::CampKeepingSeat => "CampKeepingSeat",
            Self::AtOnce => "ExitAtOnce",
        }
    }
}

/// What the session tells of leaving a zone, each for one admission in an
/// [`Admitted`](crate::stamp::Admitted) envelope.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum ZoningAnswer {
    /// The worker declined the underworld check without changing the player's position.
    UnderworldRefused,
    /// The local Titanium client reported its underworld position and moved to the safe point.
    /// A later received server placement is a separate event.
    UnderworldReturn {
        /// The player in this admission.
        spawn_id: u16,
        /// The player's origin when the report was made.
        from: Position,
        /// The safe placement with the player's facing.
        landing: Position,
    },
    /// Received destination zones by authored boundary reference. Replaces the
    /// previous mapping; an unreadable or empty table supplies an empty map.
    LineZones {
        /// Boundary reference to destination zone ID, never local source geometry.
        zones: std::collections::BTreeMap<u32, u16>,
        /// Where the lines that lead within this zone and instance land.
        /// None do where the session takes no same-zone line.
        pads: PadLines,
    },
    /// A boundary request failed local admission or destination validation.
    LineRejected {
        /// Credential-free reason for the rejection.
        reason: String,
    },
    /// A local pad first-step completion was refused; it cannot settle
    /// another crossing or completion in the same admission.
    LocalPadRefused {
        /// The completion revision that was refused.
        revision: u64,
        /// Local validation reason, not a server reply.
        reason: String,
    },
    /// The server's death-only bind path identifies the player's death,
    /// without a death packet or any killer/corpse details. Never creates a
    /// corpse or a kill record; only the named admission's lifecycle changes.
    DeathBind,
    /// The server rejected the pending transfer.
    TransferRejected {
        /// Server response code or explicit position-restoring cancellation.
        reason: ZoneRejection,
    },
}

#[cfg(test)]
mod tests;
