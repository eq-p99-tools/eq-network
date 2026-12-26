//! TAKP/EQMac world state, normalized to the same units as Titanium.
//!
//! Layout references: SecretsOTheP/EQMacEmu `common/patches/mac_structs.h`,
//! `mac.cpp`, `common/eq_packet_structs.h`, and `common/packet_functions.cpp`.
//! Decoders retain only presentation fields, never the full character profile.

use crate::read::{between, byte, half, rest, signed_half, signed_word, word, words};
use crate::{
    command::EncodedCommand,
    spells::SpellUpdate,
    world::{
        BaseAttributes, ItemHitPoints, PlayerState, Position, SpawnBatch, SpawnKind, SpawnState,
        WorldEvent,
    },
    zoning::ZoneOffer,
};
use anyhow::{ensure, Context, Result};
use zeroize::Zeroizing;

pub(crate) const PROFILE_SIZE: usize = 8460;
const SPAWN_SIZE: usize = 224;
/// A new spawn.
pub(crate) const SPAWN_OPCODE: u16 = 0x6b42;
/// The zone's spawns as it admits the player.
pub(crate) const SPAWNS_OPCODE: u16 = 0x5f41;

/// The client's data rate, the first thing it sends a zone.
pub const ZONE_DATA_RATE: u16 = 0xe841;
/// The client's zone entry, and the zone's answer: the player's own spawn.
pub const ZONE_ENTRY: u16 = 0x2840;
/// The player's profile.
pub const ZONE_PLAYER_PROFILE: u16 = 0x3640;
/// The zone's weather: as it admits the player, after which the client asks
/// for the zone, and once the player is in the zone and whenever it changes.
pub const ZONE_WEATHER: u16 = 0x3641;
/// The client asking for the zone's description.
pub const ZONE_REQUEST_NEW: u16 = 0x5d40;
/// The zone's description: as it admits the player, and again whenever a GM
/// command or a quest changes the zone.
pub const ZONE_NEW: u16 = 0x5b40;
/// The client asking for the zone's spawns.
pub const ZONE_REQUEST_SPAWNS: u16 = 0x0a40;
/// The zone's experience report, which the client echoes.
pub const ZONE_EXPERIENCE_READY: u16 = 0xd840;
/// The zone saying the player's avatar is ready.
pub const ZONE_AVATAR_READY: u16 = 0x6f40;
/// The client's chat and combat filters.
pub const ZONE_SERVER_FILTER: u16 = 0xff41;
/// A position update; the client's first completes the zone entry.
pub const ZONE_CLIENT_UPDATE: u16 = 0xf340;
/// A spawn appearance: the own spawn's ID, and the DLL version check.
pub const ZONE_SPAWN_APPEARANCE: u16 = 0xf540;
/// The client's logout once its camp timer completes. Neither TAKP's nor
/// Quarm's zones send it; they end a logout with [`ZONE_LOGOUT_REPLY`].
pub const ZONE_LOGOUT: u16 = 0x5041;
/// The client starting to camp (`OP_Camp`).
pub const ZONE_CAMP: u16 = 0x0742;
/// The player's jump.
pub const ZONE_JUMP: u16 = 0x2040;
/// The server's answer to a logout (`OP_LogoutReply`), which ends the zone
/// connection.
pub const ZONE_LOGOUT_REPLY: u16 = 0x5941;
/// `OP_TimeOfDay`: the time in Norrath (TAKP `utils/patches/patch_Mac.conf`
/// lists 0x40f2, its bytes swapped).
pub const ZONE_TIME_OF_DAY: u16 = 0xf240;
/// `OP_ZoneChange`: the client asking whether it may enter a zone, and the
/// server's answer (TAKP `utils/patches/patch_Mac.conf` lists 0x40a3, its
/// bytes swapped).
pub const ZONE_CHANGE: u16 = 0xa340;
/// `OP_SendZonepoints`: the zone's numbered destinations (0x40b4 swapped).
pub const ZONE_POINTS: u16 = 0xb440;
/// `OP_SaveOnZoneReq`: the client asking the zone it is leaving to save the
/// player (0x4155 swapped).
pub const ZONE_SAVE_ON_ZONE: u16 = 0x5541;
/// `OP_DeleteSpawn`: the client taking its own spawn out of the zone it is
/// leaving (0x4029 swapped).
pub const ZONE_DEPART: u16 = 0x2940;
/// `OP_Death`: someone in the zone died (0x404a swapped).
pub const ZONE_DEATH: u16 = 0x4a40;
/// The server asking the client to change zones.
pub const ZONE_CHANGE_REQUEST: u16 = 0x4d41;
/// `OP_GMGoto`, with which Quarm moves a dead player to their bind point
/// (`zone/zoning.cpp`, `ZoneToBindPoint`; 0x406e swapped).
pub const ZONE_TO_BIND: u16 = 0x6e40;

// akplus-dll af2bd327, eqgame.cpp: DLL_VERSION and DLL_VERSION_MESSAGE_ID.
// This announcement is independent of the optional gameplay feature handshakes.
const DLL_VERSION: u16 = 7;
const DLL_MESSAGE_TYPE: u16 = 256;
const DLL_VERSION_FEATURE: u16 = 4;

/// The client's DLL version announcement, or a reply with the response bit
/// set; custom DLL messages use spawn ID zero.
#[must_use]
pub fn dll_version_message(response: bool) -> [u8; 8] {
    let mut body = [0; 8];
    body[2..4].copy_from_slice(&DLL_MESSAGE_TYPE.to_le_bytes());
    let parameter = (u32::from(response) << 31)
        | (u32::from(DLL_VERSION_FEATURE) << 16)
        | u32::from(DLL_VERSION);
    body[4..].copy_from_slice(&parameter.to_le_bytes());
    body
}

/// The reply to a well-formed DLL version request, during admission or
/// normal play; none for anything else.
#[must_use]
pub fn dll_version_reply(body: &[u8]) -> Option<[u8; 8]> {
    let body: &[u8; 8] = body.try_into().ok()?;
    let spawn_id = half(body, 0).ok()?;
    let appearance = half(body, 2).ok()?;
    let parameter = word(body, 4).ok()?;
    // Comparing the full high word also excludes responses (bit 31), preventing loops.
    (spawn_id == 0
        && appearance == DLL_MESSAGE_TYPE
        && parameter >> 16 == u32::from(DLL_VERSION_FEATURE))
    .then(|| dll_version_message(true))
}

/// What the `EQMac` client answers by itself whenever it arrives, during
/// admission or normal play: Quarm's DLL version check.
#[must_use]
pub fn answer(opcode: u16, body: &[u8]) -> Option<EncodedCommand> {
    if opcode != ZONE_SPAWN_APPEARANCE {
        return None;
    }
    dll_version_reply(body).map(|reply| EncodedCommand {
        opcode: ZONE_SPAWN_APPEARANCE,
        body: reply.to_vec(),
    })
}

/// The server asking the client to move (`RequestClientZoneChange`): the
/// zone as a 32-bit ID where Titanium's request has a zone and an instance,
/// then where to and the reason the client echoes. The client keeps its
/// own coordinates for 999999.
///
/// # Errors
/// Rejects malformed requests and zone IDs beyond 16 bits.
pub fn zone_request(body: &[u8]) -> Result<ZoneOffer> {
    ensure!(body.len() == 24, "invalid EQMac zone request length");
    Ok(ZoneOffer {
        zone_id: u16::try_from(word(body, 0)?).context("EQMac zone ID out of range")?,
        instance_id: 0,
        position: Position {
            x: float(body, 8)?,
            y: float(body, 4)?,
            z: float(body, 12)?,
            heading: float(body, 16)?,
        },
        reason: word(body, 20)?,
        to_bind: false,
        solicited: true,
    })
}

/// Quarm's move of a dead player to their bind point (`GMGoto_Struct`, 152
/// bytes): the zone as the client numbers it at 132, then where to, y, x
/// and z. The names at 0 and 64 are the player's own, Quarm leaves the
/// success flag at 128 unset, and the move carries no heading. Quarm numbers
/// the zone 185 when the client would otherwise take it for the zone it is
/// in, and keeps the real one to itself.
///
/// # Errors
/// Rejects another length, zone numbers beyond 16 bits and coordinates that
/// are not finite.
pub fn to_bind(body: &[u8]) -> Result<ZoneOffer> {
    ensure!(body.len() == 152, "invalid Quarm move to bind length");
    Ok(ZoneOffer {
        zone_id: u16::try_from(word(body, 132)?).context("EQMac zone ID out of range")?,
        instance_id: 0,
        position: Position {
            x: float(body, 140)?,
            y: float(body, 136)?,
            z: float(body, 144)?,
            heading: 0.0,
        },
        reason: 0,
        to_bind: true,
        solicited: true,
    })
}

/// A death (`Death_Struct`, 20 bytes): who died, their killer and their
/// corpse as 16-bit IDs, then the level, spell, skill, damage and whether a
/// player died. `EQMac`'s death names no bind zone: the client knows its own
/// from the profile ([`bind_point`]).
///
/// # Errors
/// Rejects another length and a death of no one.
pub fn death(body: &[u8]) -> Result<crate::zoning::Death> {
    ensure!(body.len() == 20, "invalid EQMac death length");
    Ok(crate::zoning::Death {
        spawn_id: u32::from(valid_id(u32::from(half(body, 0)?))?),
        killer_id: u32::from(half(body, 2)?),
        corpse_id: u32::from(half(body, 4)?),
        bind_zone_id: 0,
        killing_blow: None,
        corpse_name: None,
    })
}

/// The player's first bind point, from their profile: the zone at 3784 and
/// then y, x, z and heading at 3804, 3824, 3844 and 3864, each an array of
/// five (TAKP `common/patches/mac_structs.h` `PlayerProfile_Struct`). The
/// bind heading is on the 512 scale already, as TAKP writes it there
/// (`common/patches/mac.cpp` `ENCODE(OP_PlayerProfile)`).
///
/// # Errors
/// Rejects a profile that does not unpack, a zone beyond 16 bits, and a
/// position that is not finite.
pub fn bind_point(body: &[u8]) -> Result<crate::zoning::BindPoint> {
    decoded_bind(&unpack(body, true)?)
}

/// The first bind point in an unpacked profile.
fn decoded_bind(data: &[u8]) -> Result<crate::zoning::BindPoint> {
    ensure!(
        data.len() == PROFILE_SIZE,
        "unexpected EQMac profile layout"
    );
    Ok(crate::zoning::BindPoint {
        zone_id: u16::try_from(word(data, 3784)?).context("EQMac bind zone out of range")?,
        position: Position {
            x: float(data, 3824)?,
            y: float(data, 3804)?,
            z: float(data, 3844)?,
            heading: float(data, 3864)?,
        },
    })
}

/// The client asking whether it may enter a zone (`ZoneChange_Struct`, 76
/// bytes: the name, the zone as 32 bits, the reason the server's request
/// gave, and a zero outcome). `EQMac`'s request carries no position: TAKP
/// finds the destination itself (`zone/zoning.cpp` `Handle_OP_ZoneChange`).
///
/// # Errors
/// Rejects a name its field cannot hold.
#[expect(
    clippy::indexing_slicing,
    reason = "the length checks above keep each text inside the buffer this function sized"
)]
pub fn zone_change(character: &str, zone_id: u16, reason: u32) -> Result<EncodedCommand> {
    ensure!(
        !character.is_empty() && character.len() < 64 && !character.contains('\0'),
        "invalid character name"
    );
    let mut body = vec![0; 76];
    body[..character.len()].copy_from_slice(character.as_bytes());
    body[64..68].copy_from_slice(&u32::from(zone_id).to_le_bytes());
    body[68..72].copy_from_slice(&reason.to_le_bytes());
    Ok(EncodedCommand {
        opcode: ZONE_CHANGE,
        body,
    })
}

/// The server's answer to the client's request (`ZoneChange_Struct`): the
/// name, the zone, and the outcome, one for a success; no instance and no
/// position.
///
/// # Errors
/// Rejects another length, an unterminated name and a zone beyond 16 bits.
pub fn zone_answer(body: &[u8]) -> Result<crate::zoning::ZoneAnswer> {
    ensure!(body.len() == 76, "invalid EQMac zone answer length");
    Ok(crate::zoning::ZoneAnswer {
        character: crate::zoning::name(between(body, 0, 64)?)?,
        zone_id: u16::try_from(word(body, 64)?).context("EQMac zone ID out of range")?,
        instance_id: 0,
        position: None,
        success: signed_word(body, 72)?,
    })
}

/// The client asking the zone it is leaving to save the player
/// (`OP_SaveOnZoneReq`, 0x4155). The program sends its whole character
/// block as it stands, 8,452 bytes (from the program, TAKP Batch 1 R5), which
/// the session doesn't hold. TAKP reads nothing in it and checks no size
/// (`zone/client_packet.cpp` `Handle_OP_SaveOnZoneReq`, `Handle_OP_Save`;
/// Settle results sections 2 and 5), so 192 zero bytes go, as its comment
/// on the payload says.
#[must_use]
pub fn save_on_zone() -> EncodedCommand {
    EncodedCommand {
        opcode: ZONE_SAVE_ON_ZONE,
        body: vec![0; 192],
    }
}

/// The client taking its own spawn out of the zone it is leaving, which
/// TAKP waits for once the world approves the move (`zone/zoning.cpp`
/// `HandleZoneTransferResponse`, then `Handle_OP_DeleteSpawn`): the spawn
/// as 16 bits (`DeleteSpawn_Struct`).
#[must_use]
pub fn depart(spawn_id: u16) -> EncodedCommand {
    EncodedCommand {
        opcode: ZONE_DEPART,
        body: spawn_id.to_le_bytes().to_vec(),
    }
}

/// The type a bleed-out report names: 23, which the program writes for a
/// death found by its own HP check (from the program, TAKP Batch 1 R6, path
/// B; checklist 6.154; unsure what 23 means).
const BLED_OUT_TYPE: u8 = 23;

/// The player's own report that they bled out (`Death_Struct`, 20 bytes,
/// laid out as [`death`] reads it). TAKP leaves to the client the deaths it
/// does not announce to the one who died, and takes this report without
/// checking the player's HP (`zone/client_packet.cpp` `Handle_OP_Death`), so
/// it goes out only for a player whose HP reached the server's threshold.
///
/// The fields are the program's for a death its own HP check finds (from
/// the program, TAKP Batch 1 R6, path B; checklist 6.154): the player's
/// spawn; no killer; the player's level at 6; no spell (0xFFFF); type 23 at
/// 10; no damage; and 1 at 16, as the player is a player. The bytes the
/// program never writes (the corpse at 4, and 7, 11 and 17 to 19) stay 0.
/// The program names one killer: a player whose damage-over-time buff took
/// the HP in the tick that brought the player down. The session keeps no
/// casters for the player's buffs, so its reports name none (unsure, 6.154).
///
/// # Errors
/// Rejects a report without the player's spawn.
#[expect(
    clippy::indexing_slicing,
    reason = "every offset is a constant inside the buffer this function sized"
)]
pub fn bled_out(spawn_id: u16, level: u8) -> Result<EncodedCommand> {
    ensure!(spawn_id != 0, "a death report needs the player's spawn");
    let mut body = vec![0; 20];
    body[..2].copy_from_slice(&spawn_id.to_le_bytes());
    body[6] = level;
    body[8..10].copy_from_slice(&u16::MAX.to_le_bytes());
    body[10] = BLED_OUT_TYPE;
    body[16] = 1;
    Ok(EncodedCommand {
        opcode: ZONE_DEATH,
        body,
    })
}

/// The client's notice that the player jumped, with no body: the `EQMac`
/// program sends it as a jump begins (TAKP sitting 2, read; `0x4020` in
/// the emulators' byte order). The server charges the jump's fatigue; the
/// arc travels in position updates.
#[must_use]
pub fn jump() -> EncodedCommand {
    EncodedCommand {
        opcode: ZONE_JUMP,
        body: Vec::new(),
    }
}

/// The client starting to camp. TAKP reads nothing in it; the official
/// client's body is unrecorded.
#[must_use]
pub fn camp() -> EncodedCommand {
    EncodedCommand {
        opcode: ZONE_CAMP,
        body: Vec::new(),
    }
}

/// The client's logout once its camp timer completes.
#[must_use]
pub fn logout() -> EncodedCommand {
    EncodedCommand {
        opcode: ZONE_LOGOUT,
        body: Vec::new(),
    }
}

/// The player's stance, as Titanium's: an appearance of the player's own
/// spawn, of type 14 (animation), with the stance's value.
///
/// # Errors
/// Refuses a stance for no spawn.
pub fn posture(spawn_id: u16, posture: crate::command::Posture) -> Result<EncodedCommand> {
    ensure!(spawn_id != 0, "a stance needs the player's own spawn");
    let mut body = spawn_id.to_le_bytes().to_vec();
    body.extend_from_slice(&14u16.to_le_bytes());
    body.extend_from_slice(&posture.appearance().to_le_bytes());
    Ok(EncodedCommand {
        opcode: ZONE_SPAWN_APPEARANCE,
        body,
    })
}

/// The player's invisibility now, 0 when none is left (`OP_SpawnAppearance`,
/// type 3, 8 bytes), as the program sends it while dropping it (from the
/// program, TAKP Batch 1 R1; checklist 6.163). `EQMacEmu` acts on the
/// player's own spawn at value 0 only (`zone/client_packet.cpp`
/// `Handle_OP_SpawnAppearance`, Settle results S2).
///
/// # Errors
/// Refuses a state for no spawn.
pub fn invisibility(spawn_id: u16, state: u32) -> Result<EncodedCommand> {
    own_appearance(spawn_id, 3, state)
}

/// The player no longer sneaks (`OP_SpawnAppearance`, type 15, value 0). TAKP
/// and Quarm end it at that and tell everybody but the player
/// (`zone/client_packet.cpp` `Handle_OP_SpawnAppearance`).
///
/// # Errors
/// Refuses it for no spawn.
pub fn stop_sneaking(spawn_id: u16) -> Result<EncodedCommand> {
    own_appearance(spawn_id, 15, 0)
}

/// What the client says of the player's own appearance
/// (`SpawnAppearance_Struct`, 8 bytes): their spawn, what changed and how.
fn own_appearance(spawn_id: u16, kind: u16, value: u32) -> Result<EncodedCommand> {
    ensure!(spawn_id != 0, "an appearance needs the player's own spawn");
    let mut body = spawn_id.to_le_bytes().to_vec();
    body.extend_from_slice(&kind.to_le_bytes());
    body.extend_from_slice(&value.to_le_bytes());
    Ok(EncodedCommand {
        opcode: ZONE_SPAWN_APPEARANCE,
        body,
    })
}

/// The player's position (`OP_ClientUpdate`, TAKP's 15-byte
/// `SpawnPositionUpdate_Struct`): the spawn, its speed, its heading in
/// halves (0 to 255), its turn, where it stands as whole units (y and x with
/// a half added, z in tenths, each then cut toward zero as the client cuts
/// them; from the program, TAKP sitting 2's gate read), and its velocity
/// packed as the client packs it: sixteenths, x in 10 bits, z and y in 11.
///
/// # Errors
/// Refuses a sample [`PositionPacket::check`] refuses.
///
/// [`PositionPacket::check`]: crate::movement::PositionPacket::check
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // Clamped and masked first.
pub fn client_update(sample: &crate::movement::PositionPacket) -> Result<EncodedCommand> {
    sample.check()?;
    let whole = |value: f32| {
        value
            .trunc()
            .clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16
    };
    let small = |value: i16| value.clamp(i16::from(i8::MIN), i16::from(i8::MAX)) as i8;
    let packed = |value: f32, low: f32, high: f32, mask: u32| {
        (((value.clamp(low, high) * 16.0) as i32) as u32) & mask
    };
    let position = sample.position;
    let mut body = Vec::with_capacity(15);
    body.extend_from_slice(&sample.spawn_id.to_le_bytes());
    body.extend_from_slice(&small(sample.animation).to_le_bytes());
    body.push((position.heading.rem_euclid(512.0) / 2.0) as u8);
    body.extend_from_slice(&small(sample.delta_heading).to_le_bytes());
    for value in [position.y + 0.5, position.x + 0.5, position.z * 10.0] {
        body.extend_from_slice(&whole(value).to_le_bytes());
    }
    let [x, y, z] = sample.delta;
    let velocity = (packed(x, -32.0, 31.0, 0x3ff) << 22)
        | (packed(z, -64.0, 63.0, 0x7ff) << 11)
        | packed(y, -64.0, 63.0, 0x7ff);
    body.extend_from_slice(&velocity.to_le_bytes());
    Ok(EncodedCommand {
        opcode: ZONE_CLIENT_UPDATE,
        body,
    })
}

/// Decrypt the full 64-bit words, preserve the tail, then inflate with a strict limit.
fn unpack(body: &[u8], profile: bool) -> Result<Zeroizing<Vec<u8>>> {
    ensure!(
        (8..=65536).contains(&body.len()),
        "invalid EQMac compressed length"
    );
    let mut bytes = Zeroizing::new(body.to_vec());
    let (constant, mut key, first_rotation, second_rotation) = if profile {
        (0x4224_37a9u64, 0x6593_65e7u64, 7, 39)
    } else {
        (0x6593_65e7u64, 0, 14, 29)
    };
    let (words, _) = bytes.as_chunks_mut::<8>();
    for word in words.iter_mut() {
        let plain = u64::from_le_bytes(*word)
            .wrapping_add(key)
            .rotate_right(first_rotation)
            .wrapping_sub(constant)
            .rotate_right(second_rotation);
        key = key.wrapping_add(plain).wrapping_sub(constant);
        *word = plain.to_le_bytes();
    }
    words.swap(0, words.len() / 2);
    let limit = if profile {
        PROFILE_SIZE
    } else {
        SPAWN_SIZE * 4096
    };
    miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&bytes, limit)
        .map(Zeroizing::new)
        .map_err(|_| anyhow::anyhow!("invalid or oversized EQMac compressed payload"))
}

/// Decode the supported player-state fields of the encrypted profile.
///
/// # Errors
/// Rejects malformed compression, unexpected layouts, and a different character.
/// The returned spawn ID is zero until the session receives the `SpawnID` appearance.
pub fn profile(body: &[u8], character: &str) -> Result<PlayerState> {
    let data = unpack(body, true)?;
    decoded_profile(&data, character)
}

/// The current zone named by the encrypted `EQMac` profile, not its bind point.
/// Zero or an ID outside the transfer interface's `u16` range leaves the
/// identity unknown, without truncation. The layout has no instance field.
///
/// # Errors
/// Rejects malformed compression and unexpected layouts.
/// The field is `zone_id` at 3444 of `PlayerProfile_Struct` (TAKP
/// `common/patches/mac_structs.h`), 340 bytes before the bind zones at 3784.
pub fn profile_zone(body: &[u8]) -> Result<Option<u16>> {
    let data = unpack(body, true)?;
    decoded_profile_zone(&data)
}

fn decoded_profile_zone(data: &[u8]) -> Result<Option<u16>> {
    ensure!(
        data.len() == PROFILE_SIZE,
        "unexpected EQMac profile layout"
    );
    Ok(u16::try_from(word(data, 3444)?)
        .ok()
        .filter(|zone| *zone != 0))
}

/// The AA array and points of the zone's packed profile (checklist 6.548).
///
/// # Errors
/// Rejects malformed compression and unexpected layouts.
pub fn profile_aa(body: &[u8]) -> Result<[crate::alternate_advancement::Update; 2]> {
    crate::alternate_advancement::eqmac_profile(&unpack(body, true)?)
}

/// The player's group as the profile lists it each time a zone admits them
/// (`mac_structs.h` `groupMembers`), with the leader unknown; None outside a
/// group.
///
/// # Errors
/// Rejects malformed compression and unexpected layouts.
pub fn profile_group(body: &[u8]) -> Result<Option<crate::group::GroupUpdate>> {
    let data = unpack(body, true)?;
    decoded_group(&data)
}

/// Where the profile's six group places lie, the player's own among them.
const PROFILE_GROUP: std::ops::Range<usize> = 5012..5396;

fn decoded_group(data: &[u8]) -> Result<Option<crate::group::GroupUpdate>> {
    ensure!(
        data.len() == PROFILE_SIZE,
        "unexpected EQMac profile layout"
    );
    let player = String::from_utf8_lossy(cstr(between(data, 6, 70)?));
    Ok(crate::group::profile_members(
        between(data, PROFILE_GROUP.start, PROFILE_GROUP.end)?,
        &player,
    ))
}

/// Where the profile keeps the player's intoxication, one byte (`intoxication`
/// at 4968 in TAKP's `PlayerProfile_Struct` at 44afcbf and Quarm's
/// `common/patches/mac_structs.h` at fc75fcf).
const PROFILE_INTOXICATION: usize = 4968;
/// Where the profile lists the player's languages: the 26 TAKP and Quarm
/// fill (`MAX_PP_LANGUAGE`; `common/patches/mac.cpp` copies 26) of the
/// field's room for 32, whose comment says the client uses the first 25.
const PROFILE_LANGUAGES: std::ops::Range<usize> = 284..310;

/// The 100 packed 16-bit skill words in TAKP and Quarm's Mac profile.
/// The following 25 innate-skill words are a separate table. Preserve raw
/// values, including zero and unavailable/untrained/unknown sentinels;
/// ability eligibility, not the wire decoder, decides what can be used.
const PROFILE_SKILLS: std::ops::Range<usize> = 2988..3188;

/// Projects validated profile fields without retaining the decompressed payload.
fn decoded_profile(data: &[u8], character: &str) -> Result<PlayerState> {
    ensure!(
        data.len() == PROFILE_SIZE,
        "unexpected EQMac profile layout"
    );
    ensure!(
        cstr(between(data, 6, 70)?).eq_ignore_ascii_case(character.as_bytes()),
        "profile character mismatch"
    );
    Ok(PlayerState {
        name: String::from_utf8_lossy(cstr(between(data, 6, 70)?)).into_owned(),
        titanium_environment: None,
        titanium_profile_type: None,
        titanium_profile_expansions: None,
        titanium_aa_game_master: None,
        base_attributes: Some(BaseAttributes {
            strength: i32::from(signed_half(data, 164)?),
            stamina: i32::from(signed_half(data, 166)?),
            charisma: i32::from(signed_half(data, 168)?),
            dexterity: i32::from(signed_half(data, 170)?),
            intelligence: i32::from(signed_half(data, 172)?),
            agility: i32::from(signed_half(data, 174)?),
            wisdom: i32::from(signed_half(data, 176)?),
        }),
        deity: None,
        class: Some(u32::from(half(data, 144)?)),
        spawn_id: 0,
        race: u32::from(half(data, 142)?),
        gender: u32::from(byte(data, 140)?),
        level: byte(data, 148)?,
        position: Position {
            x: float(data, 2908)?,
            y: float(data, 2904)?,
            z: float(data, 2912)?,
            heading: (float(data, 2916)? * 2.0).rem_euclid(512.0),
        },
        mana: u32::from(half(data, 158)?),
        // EQMac uses fatigue, not Titanium endurance; no equivalent value is supplied.
        endurance: None,
        skills: Some(
            between(data, PROFILE_SKILLS.start, PROFILE_SKILLS.end)?
                .as_chunks::<2>()
                .0
                .iter()
                .map(|value| u32::from(u16::from_le_bytes(*value)))
                .collect(),
        ),
        // `points` (i16 at 156); a negative count is none left.
        practice_points: Some(u32::try_from(i32::from(signed_half(data, 156)?)).unwrap_or(0)),
        languages: Some(between(data, PROFILE_LANGUAGES.start, PROFILE_LANGUAGES.end)?.to_vec()),
        intoxication: Some(u32::from(byte(data, PROFILE_INTOXICATION)?)),
        disciplines: None,
        // What is left of each gem's reuse timer, in milliseconds
        // (`spellSlotRefresh`).
        spell_refresh_ms: Some(words(data, std::array::from_fn(|index| 4972 + index * 4))?),
        memorized_spells: std::array::from_fn(|i| {
            let id = half(data, 2870 + i * 2).ok()?;
            (id != 0 && id != u16::MAX).then_some(u32::from(id))
        }),
        size: 0.0,
        walk_speed: 0.0,
        run_speed: 0.0,
        hp_percent: None,
        appearance: crate::appearance::Appearance::default(),
        // EQMac /who fields are not decoded yet.
        listing: crate::listing::Listing::default(),
        name_parts: crate::names::NameParts::default(),
        posture: None,
    })
}

/// The player's buffs and spellbook from their profile, as the admission's
/// buff table and book.
///
/// # Errors
/// Rejects malformed compression and unexpected layouts.
pub fn profile_spells(body: &[u8]) -> Result<Vec<WorldEvent>> {
    decoded_spells(&unpack(body, true)?)
}

/// The buffs and spellbook in an unpacked profile.
fn decoded_spells(data: &[u8]) -> Result<Vec<WorldEvent>> {
    Ok(vec![
        WorldEvent::BuffSnapshot(crate::buffs::eqmac_profile(data)?),
        WorldEvent::SpellBook(crate::spells::SpellBook::eqmac_profile(data)?),
    ])
}

/// The player's coins from their profile: those they carry, and those on
/// the cursor and in the bank.
///
/// # Errors
/// Rejects malformed compression, unexpected layouts and negative counts.
pub fn profile_coins(body: &[u8]) -> Result<Vec<WorldEvent>> {
    decoded_coins(&unpack(body, true)?)
}

/// The coins in an unpacked profile.
fn decoded_coins(data: &[u8]) -> Result<Vec<WorldEvent>> {
    let (cursor, bank) = crate::money::eqmac_elsewhere(data)?;
    Ok(vec![
        WorldEvent::Coins(crate::money::eqmac_coins(data)?),
        WorldEvent::CoinsElsewhere {
            cursor,
            bank,
            given: crate::world::Coins::default(),
            offered: crate::world::Coins::default(),
        },
    ])
}

/// Admission nourishment and fatigue from the validated `EQMac` profile.
///
/// # Errors
/// Rejects malformed compression, profile layouts or truncated fields.
pub fn profile_nourishment(body: &[u8]) -> Result<crate::food::Nourishment> {
    crate::food::eqmac_profile(&unpack(body, true)?)
}

/// Whether the validated `EQMac` profile shares looted coins (`/autosplit`).
///
/// # Errors
/// Rejects malformed compression or a truncated profile.
pub fn profile_auto_split(body: &[u8]) -> Result<bool> {
    crate::split::eqmac_profile(&unpack(body, true)?)
}

/// The boat the packed profile names (`boat`, +3256), which TAKP and Quarm
/// keep across zones (6.602); None when it names none or cannot be read,
/// which the profile's other readers report.
#[must_use]
pub fn profile_vehicle(body: &[u8]) -> Option<String> {
    crate::boats::riders::eqmac_profile_name(&unpack(body, true).ok()?)
}

/// The separate, uncompressed own-character zone-entry projection.
#[derive(Clone, Debug)]
pub struct OwnSpawn {
    /// Corrected zone-entry position, which can differ from the saved profile.
    pub position: Position,
    /// Server model dimensions.
    pub size: f32,
    /// Protocol walk speed, not world units per second.
    pub walk_speed: f32,
    /// Protocol run speed, not world units per second.
    pub run_speed: f32,
    /// How the player's gear and features look.
    pub appearance: crate::appearance::Appearance,
}

/// Decode the own-character entry without retaining names or unused profile bytes.
///
/// # Errors
/// Rejects wrong lengths, character mismatch, and invalid dimensions or positions.
pub fn own_spawn(body: &[u8], character: &str) -> Result<OwnSpawn> {
    ensure!(body.len() == 356, "unexpected EQMac own-spawn layout");
    ensure!(
        cstr(between(body, 5, 69)?).eq_ignore_ascii_case(character.as_bytes()),
        "own-spawn character mismatch"
    );
    Ok(OwnSpawn {
        position: Position {
            x: float(body, 80)?,
            y: float(body, 76)?,
            z: float(body, 84)?,
            heading: (float(body, 88)? * 2.0).rem_euclid(512.0),
        },
        size: nonnegative(body, 244)?,
        walk_speed: nonnegative(body, 260)?,
        run_speed: nonnegative(body, 264)?,
        appearance: crate::appearance::eqmac_own_spawn(body)?,
    })
}

/// A spawn's class in the server's numbering, the one Titanium's spawns use,
/// from the Mac client's: TAKP's patch sends a banker (40) as 16, a merchant
/// (41) as 32 and the guildmaster classes (20 to 34) three lower
/// (`common/patches/mac.cpp`, `ENCODE(OP_ZoneSpawns)`); the player classes
/// pass as they are.
const fn server_class(mac: u8) -> u8 {
    match mac {
        16 => 40,
        17..=31 => mac + 3,
        32 => 41,
        other => other,
    }
}

/// Decode a compressed initial or incremental spawn batch.
///
/// # Errors
/// Rejects invalid compression and partial records. A record with a zero ID
/// or an invalid model size is left out and told of in the batch.
pub fn spawns(body: &[u8]) -> Result<SpawnBatch> {
    decoded_spawns(&unpack(body, false)?)
}

/// The spawns in an unpacked batch (TAKP `common/patches/mac_structs.h`
/// `Spawn_Struct`, 224 bytes each): among them the body type at 78, the
/// class at 87, in the Mac client's numbering and read back into the server's
/// ([`server_class`]), and the level at 89.
fn decoded_spawns(data: &[u8]) -> Result<SpawnBatch> {
    let (records, rest) = data.as_chunks::<SPAWN_SIZE>();
    ensure!(
        !records.is_empty() && rest.is_empty(),
        "partial EQMac spawn batch"
    );
    Ok(SpawnBatch::read(
        records,
        |record| half(record, 76).ok().map(u32::from),
        spawn_record,
    ))
}

/// One spawn's record.
fn spawn_record(record: &[u8; SPAWN_SIZE]) -> Result<SpawnState> {
    let spawn_id = valid_id(u32::from(half(record, 76)?))?;
    Ok(SpawnState {
        class: Some(server_class(record[87])),
        spawn_id,
        name: String::from_utf8_lossy(cstr(&record[127..191])).into_owned(),
        kind: match record[86] {
            0 | 10 => SpawnKind::Player,
            1 => SpawnKind::Npc,
            2 => SpawnKind::PlayerCorpse,
            3 => SpawnKind::NpcCorpse,
            other => SpawnKind::Unknown(other),
        },
        race: u32::from(half(record, 84)?),
        gender: u32::from(record[88]),
        size: nonnegative(record, 28)?,
        invisible: record[90] != 0,
        appearance: crate::appearance::eqmac_spawn(record)?,
        position: Position {
            x: f32::from(signed_half(record, 9)?),
            y: f32::from(signed_half(record, 7)?),
            z: f32::from(signed_half(record, 11)?) / 10.0,
            heading: f32::from(record[5]) * 2.0,
        },
        // EQMac motion fields are not decoded yet, nor its speeds:
        // the zone spawn record's offsets for them are unchecked (260
        // and 264 are the own spawn record's).
        velocity: [0.0; 3],
        forward: 0.0,
        walk_speed: 0.0,
        run_speed: 0.0,
        level: record[89],
        // Nor are its other /who fields.
        listing: crate::listing::Listing::default(),
        name_parts: crate::names::NameParts::default(),
        // The owner's spawn at +18 (`petOwnerId`), 0 for none.
        pet_owner: Some(half(record, 18)?).filter(|owner| *owner != 0),
        hp_percent: None,
        posture: None,
        body_type: Some(u32::from(half(record, 78)?)),
    })
}

/// Decode a single or batched authoritative position update.
fn position(body: &[u8]) -> Result<WorldEvent> {
    ensure!(body.len() == 15, "unexpected EQMac position layout");
    Ok(WorldEvent::Position {
        spawn_id: valid_id(u32::from(half(body, 0)?))?,
        position: Position {
            x: f32::from(signed_half(body, 7)?),
            y: f32::from(signed_half(body, 5)?),
            z: f32::from(signed_half(body, 9)?) / 10.0,
            heading: f32::from(byte(body, 3)?) * 2.0,
        },
        velocity: velocity(word(body, 11)?),
        // The speed byte, the forward input in tenths.
        forward: f32::from(byte(body, 2)?.cast_signed()) * 0.1,
        turn: 0.0,
    })
}

/// EQ units per second for one unit of a packed `EQMac` velocity: the
/// program packs each velocity in sixteenths of a unit per tick, a tick
/// being 50 ms (from the program, TAKP sitting 2: the pack routine of the
/// gate read and the physics step's tick of M1). TAKP's server passes the
/// value through as the client packed it (`SpawnPositionUpdate_Struct`,
/// `common/eq_packet_structs.h`), so other players' updates carry the same
/// units; its own updates for NPCs leave the velocity zero and give their
/// speed in the animation byte instead.
const PACKED_UNITS_PER_SECOND: f32 = 20.0 / 16.0;

/// A position update's packed motion, in EQ units per second along X, Y and
/// Z: y in the low 11 bits, z in the next 11 and x in the top 10, each
/// signed, as [`client_update`] packs them and TAKP's
/// `SpawnPositionUpdate_Struct` lays them out.
fn velocity(packed: u32) -> [f32; 3] {
    let field = |shift: u32, width: u32| {
        // Shifting the field to the top and back extends its sign.
        #[allow(clippy::cast_possible_wrap)]
        let value = ((packed << (32 - shift - width)) as i32) >> (32 - width);
        #[allow(clippy::cast_precision_loss)] // At most 11 bits.
        let value = value as f32;
        value * PACKED_UNITS_PER_SECOND
    };
    [field(22, 10), field(0, 11), field(11, 11)]
}

/// Decode ongoing entity and HUD packets; unknown opcodes produce no events.
///
/// # Errors
/// Rejects malformed recognized packets, invalid IDs, and invalid health values.
// One arm per opcode, so the match grows with each one decoded.
#[allow(clippy::too_many_lines)]
pub fn updates(opcode: u16, body: &[u8]) -> Result<Vec<WorldEvent>> {
    Ok(match opcode {
        0xf340 => vec![position(body)?],
        crate::merchant::EQMAC_REQUEST_OPCODE
        | crate::merchant::EQMAC_DELETE_OPCODE
        | crate::merchant::EQMAC_BUY_OPCODE
        | crate::merchant::EQMAC_SELL_OPCODE
        | crate::merchant::EQMAC_END_CONFIRM_OPCODE => crate::merchant::decode_eqmac(opcode, body)?
            .unwrap_or_default()
            .into_iter()
            .map(WorldEvent::Merchant)
            .collect(),
        0x9f40 => {
            ensure!(body.len() >= 4, "truncated EQMac movement batch");
            let count = usize::try_from(word(body, 0)?)?;
            ensure!(
                count <= 4096 && body.len() == 4 + count * 15,
                "invalid EQMac movement batch length"
            );
            rest(body, 4)?
                .as_chunks::<15>()
                .0
                .iter()
                .map(|record| position(record))
                .collect::<Result<_>>()?
        }
        0x2940 => {
            ensure!(body.len() == 2, "invalid EQMac despawn length");
            vec![WorldEvent::Despawn(valid_id(u32::from(half(body, 0)?))?)]
        }
        ZONE_DEATH => vec![WorldEvent::Death(death(body)?)],
        crate::who::eqmac::RESPONSE_OPCODE => {
            vec![WorldEvent::WhoList(crate::who::eqmac::decode(body)?)]
        }
        ZONE_WEATHER => vec![WorldEvent::Weather(crate::clock::weather(body)?)],
        // Quarm's zones send their part of the rules at every zone-in.
        crate::rules::EQMAC_LOG_SERVER_OPCODE => {
            vec![WorldEvent::Rules(crate::rules::eqmac_rules(body)?)]
        }
        0xb240 => {
            ensure!(body.len() == 12, "invalid EQMac health length");
            let spawn_id = valid_id(word(body, 0)?)?;
            let current = signed_word(body, 4)?;
            let maximum = signed_word(body, 8)?;
            ensure!(
                maximum > 0 && current <= maximum,
                "invalid EQMac health values"
            );
            // Right for others; the player's own update leaves out what
            // items add, so the host takes the player's health from the hit
            // points instead.
            let percent = u8::try_from(i64::from(current.max(0)) * 100 / i64::from(maximum))?;
            vec![
                WorldEvent::HitPoints {
                    spawn_id,
                    current,
                    maximum,
                    // Read as the player's own update, the only one with
                    // real values: others' carry a percent over 100.
                    items: ItemHitPoints::LeftOutOfCurrent,
                },
                WorldEvent::HealthPercent { spawn_id, percent },
            ]
        }
        0x7f41 => {
            ensure!(body.len() == 4, "invalid EQMac mana update");
            // The mana left and the spell, as the spell bar comes back: TAKP
            // sends it only then (`Mob::SendSpellBarEnable`), so it ends
            // every cast, whether the spell landed or not.
            vec![
                WorldEvent::Spell(SpellUpdate::Mana {
                    spell_id: u32::from(half(body, 2)?),
                    keep_casting: false,
                }),
                WorldEvent::Mana(u32::from(half(body, 0)?)),
            ]
        }
        0x1942 => {
            // The player's own mana between casts (`Client::SendManaUpdate`):
            // their spawn, then the mana.
            ensure!(body.len() == 4, "invalid EQMac own mana update");
            vec![WorldEvent::Mana(u32::from(half(body, 2)?))]
        }
        crate::spells::EQMAC_BEGIN_OPCODE
        | crate::spells::EQMAC_INTERRUPT_OPCODE
        | crate::spells::EQMAC_MEMORIZE_OPCODE
        | crate::spells::EQMAC_DELETE_OPCODE
        | crate::spells::EQMAC_SWAP_OPCODE => crate::spells::decode_eqmac(opcode, body)?
            .map(WorldEvent::Spell)
            .into_iter()
            .collect(),
        crate::buffs::EQMAC_BUFF_OPCODE => {
            vec![WorldEvent::Buff(crate::buffs::eqmac_update(body)?)]
        }
        crate::food::EQMAC_STAMINA_OPCODE => {
            vec![WorldEvent::Nourishment(crate::food::eqmac_nourishment(
                body,
            )?)]
        }
        0xf540 => crate::appearance::update(body)?.into_iter().collect(),
        crate::appearance::EQMAC_WEAR_CHANGE_OPCODE => {
            vec![WorldEvent::WearChange(
                crate::appearance::eqmac_wear_change(body)?,
            )]
        }
        ZONE_TIME_OF_DAY => vec![WorldEvent::TimeOfDay(crate::clock::decode_eqmac(body)?)],
        crate::appearance::EQMAC_ILLUSION_OPCODE => vec![crate::appearance::eqmac_illusion(body)?],
        crate::appearance::EQMAC_FACE_CHANGE_OPCODE => {
            vec![crate::appearance::eqmac_face_change(body)?]
        }
        crate::corpses::EQMAC_POSITION_OPCODE => {
            let (spawn_id, position) = crate::corpses::eqmac_position(body)?;
            vec![WorldEvent::CorpseMoved { spawn_id, position }]
        }
        crate::effects::EQMAC_PLAY_SOUND_OPCODE => {
            vec![WorldEvent::Effect(crate::effects::eqmac_sound(body)?)]
        }
        crate::effects::EQMAC_PROJECTILE_OPCODE => {
            vec![WorldEvent::Effect(crate::effects::eqmac_projectile(body)?)]
        }
        crate::group::EQMAC_INVITE_OPCODE
        | crate::group::EQMAC_INVITE2_OPCODE
        | crate::group::EQMAC_FOLLOW_OPCODE
        | crate::group::EQMAC_CANCEL_OPCODE
        | crate::group::EQMAC_UPDATE_OPCODE => crate::group::decode_eqmac(opcode, body)?
            .map(WorldEvent::Group)
            .into_iter()
            .collect(),
        crate::combat::EQMAC_DAMAGE_OPCODE => {
            vec![WorldEvent::Damage(crate::combat::eqmac_damage(body)?)]
        }
        crate::combat::EQMAC_ANIMATION_OPCODE => {
            vec![WorldEvent::Animation(crate::combat::eqmac_animation(body)?)]
        }
        crate::control::EQMAC_STUN_OPCODE => vec![WorldEvent::Stun(crate::control::stun(body)?)],
        crate::control::EQMAC_CHARM_OPCODE => {
            vec![WorldEvent::Charm(crate::control::eqmac_charm(body)?)]
        }
        crate::control::EQMAC_FREEZE_OPCODE
        | crate::control::EQMAC_UNFREEZE_OPCODE
        | crate::control::EQMAC_RETURN_OPCODE => crate::control::eqmac_control(opcode, body)?
            .map(WorldEvent::Controlled)
            .into_iter()
            .collect(),
        crate::control::EQMAC_BERSERK_START_OPCODE | crate::control::EQMAC_BERSERK_END_OPCODE => {
            crate::control::eqmac_berserk(opcode, body)?
                .map(WorldEvent::Berserk)
                .into_iter()
                .collect()
        }
        crate::abilities::EQMAC_CANCEL_SNEAK_HIDE_OPCODE => {
            ensure!(body.is_empty(), "invalid EQMac hide end length");
            vec![WorldEvent::HideAndSneakEnded]
        }
        crate::disciplines::EQMAC_CHANGE_OPCODE => {
            vec![WorldEvent::Discipline(crate::disciplines::eqmac_change(
                body,
            )?)]
        }
        0x8941 => {
            // OP_SkillUpdate: the shared eight-byte SkillUpdate_Struct.
            ensure!(body.len() == 8, "invalid EQMac skill update length");
            vec![WorldEvent::Skill {
                skill_id: word(body, 0)?,
                value: word(body, 4)?,
            }]
        }
        crate::poisons::EQMAC_OPCODE => {
            vec![WorldEvent::PoisonAnswered(crate::poisons::eqmac_answer(
                body,
            )?)]
        }
        crate::abilities::EQMAC_RESET_SKILL_OPCODE => {
            let reset = crate::abilities::eqmac::reset_skill(body)?;
            let mut events = vec![WorldEvent::SkillReset(reset)];
            if reset.timer == 0 {
                events.push(WorldEvent::SkillReady(u32::from(reset.skill)));
            }
            events
        }
        crate::targets::EQMAC_TARGET_COMMAND_OPCODE | crate::targets::EQMAC_TARGET_MOUSE_OPCODE => {
            vec![WorldEvent::Target(crate::targets::eqmac_target(body)?)]
        }
        crate::rewards::EQMAC_REWARD_OPCODE => {
            vec![WorldEvent::Reward(crate::rewards::eqmac_reward(body)?)]
        }
        crate::confirmations::EQMAC_SACRIFICE_OPCODE => {
            vec![WorldEvent::SacrificeOffer(crate::confirmations::sacrifice(
                body,
            )?)]
        }
        crate::socials::EQMAC_YELL_OPCODE => vec![crate::socials::yell(body)?],
        crate::socials::EQMAC_INSPECT_REQUEST_OPCODE => {
            vec![crate::socials::eqmac_inspect_request(body)?]
        }
        crate::socials::EQMAC_REQUEST_DUEL_OPCODE => {
            vec![WorldEvent::Duel(crate::socials::eqmac_challenge(body)?)]
        }
        crate::socials::EQMAC_DUEL_ACCEPT_OPCODE => {
            vec![WorldEvent::Duel(crate::socials::eqmac_accepted(body)?)]
        }
        crate::socials::EQMAC_DUEL_RESPONSE_OPCODE => {
            vec![WorldEvent::Duel(crate::socials::eqmac_refused(body)?)]
        }
        crate::guild::EQMAC_INVITE_OPCODE => {
            vec![WorldEvent::Guild(crate::guild::invite(body)?)]
        }
        crate::guild::EQMAC_REMOVE_OPCODE => {
            vec![WorldEvent::Guild(crate::guild::eqmac_removal(body)?)]
        }
        crate::names::EQMAC_TITLE_OPCODE => vec![crate::names::eqmac_title(body)?],
        crate::names::EQMAC_GM_RENAME_OPCODE => vec![crate::names::eqmac_gm_rename(body)?],
        crate::names::EQMAC_LAST_NAME_OPCODE => vec![crate::names::eqmac_last_name(body)?],
        crate::names::EQMAC_SURNAME_OPCODE => vec![crate::names::surname_answer(body)?],
        crate::gm::EQMAC_KICK_OPCODE
        | crate::gm::EQMAC_KILL_OPCODE
        | crate::gm::EQMAC_BECOME_NPC_OPCODE
        | crate::gm::EQMAC_PETITION_OPCODE => crate::gm::eqmac(opcode, body)?
            .map(WorldEvent::Gm)
            .into_iter()
            .collect(),
        0x9941 => {
            ensure!(
                body.len() == 4 && word(body, 0)? <= 330,
                "invalid EQMac experience update"
            );
            vec![WorldEvent::Experience(word(body, 0)?)]
        }
        _ => Vec::new(),
    })
}

/// Read the separate own-spawn ID announcement, leaving unrelated appearances alone.
///
/// # Errors
/// Rejects truncated appearance packets and IDs outside the nonzero u16 range.
pub fn assigned_id(body: &[u8]) -> Result<Option<u16>> {
    ensure!(body.len() == 8, "invalid EQMac appearance length");
    if half(body, 2)? == 16 {
        Ok(Some(valid_id(word(body, 4)?)?))
    } else {
        Ok(None)
    }
}

fn valid_id(value: u32) -> Result<u16> {
    let id = u16::try_from(value).context("EQMac spawn ID out of range")?;
    ensure!(id != 0, "zero EQMac spawn ID");
    Ok(id)
}
fn cstr(bytes: &[u8]) -> &[u8] {
    crate::read::until_nul(bytes)
}
fn float(bytes: &[u8], at: usize) -> Result<f32> {
    let value = crate::read::float(bytes, at)?;
    ensure!(
        value.is_finite(),
        "non-finite EQMac coordinate or dimension"
    );
    Ok(value)
}
fn nonnegative(bytes: &[u8], at: usize) -> Result<f32> {
    let value = float(bytes, at)?;
    ensure!(value >= 0.0, "negative EQMac dimension or speed");
    Ok(value)
}

#[cfg(test)]
mod tests;
