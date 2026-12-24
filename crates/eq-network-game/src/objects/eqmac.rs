//! `EQMac` ground-object placement, disappearance and pickup refusal, and
//! the world container's open and close (6.598).
//!
//! TAKP and Quarm use the packed `Object_Struct`, `ClickObject_Struct` and
//! `ClickObjectAction_Struct` directly; the Mac patch does not translate them. The placement's model
//! and type do not prove that a player can obtain an item. Only the inventory
//! owner consumes the separate item packets; no item is synthesized here.
//!
//! TAKP's `Object_Struct` is two bytes longer than Quarm's since 58cf5a6f
//! (2026-12-16) and holds an item's weight where the object's type was.

use super::{ContainerView, GroundObject, ObjectUpdate, UNTOLD_KIND};
use crate::read::{between, byte, half, word};
use crate::{command::EncodedCommand, world::Position};
use anyhow::{bail, ensure, Result};

/// `OP_GroundSpawn`: one ground object appears.
pub const SPAWN_OPCODE: u16 = 0x2c40;
/// `OP_ClickObject`: a request, disappearance or refusal.
pub const CLICK_OPCODE: u16 = 0x2b40;
/// `OP_ClickObjectAction`: a world container's answer to a click, the
/// client's close, and the server's empty answer to that close.
pub const ACTION_OPCODE: u16 = 0xd740;
/// The length of `ClickObjectAction_Struct`; both servers drop a close of
/// any other length.
const ACTION_LENGTH: usize = 20;
/// The places a world container has, which both servers always send.
const PLACES: u8 = 10;
/// The length of Quarm's `Object_Struct`, and of TAKP's until 58cf5a6f.
const PLACEMENT_LENGTH: usize = 222;
/// The length of TAKP's `Object_Struct` since then.
const TAKP_PLACEMENT_LENGTH: usize = 224;
/// The weight TAKP gives a world container, and no item a player can drop
/// (`Zone::LoadZoneObjects`; the `items` table of its database).
const CONTAINER_WEIGHT: u32 = 255;

/// `EQMac`'s `OP_ClickObjectAction` closing a world container: the server's
/// own answer repeated with `open` cleared.
///
/// TAKP's and Quarm's `Handle_OP_ClickObjectAction` read only the drop ID
/// and `open`; Quarm closes only for the container's user, and TAKP for
/// anyone. The other fields repeat what the server sent (player, type,
/// places and icon); what the `EQMac` program writes there is unread
/// (row 6.598a).
#[must_use]
#[expect(
    clippy::indexing_slicing,
    reason = "every offset is a constant inside the buffer this function sized"
)]
pub fn close(player_id: u16, drop_id: u32, object_type: u32, icon: u32) -> EncodedCommand {
    let mut body = vec![0; ACTION_LENGTH];
    body[..4].copy_from_slice(&u32::from(player_id).to_le_bytes());
    body[4..8].copy_from_slice(&drop_id.to_le_bytes());
    // The server's fields are a byte and a 16-bit value; it sent no more.
    body[10] = object_type.to_le_bytes()[0];
    body[12] = PLACES;
    body[16..18].copy_from_slice(&icon.to_le_bytes()[..2]);
    EncodedCommand {
        opcode: ACTION_OPCODE,
        body,
    }
}

/// Encodes an already checked pickup using the `EQMac` click layout.
/// The response never substitutes for authoritative cursor item packets.
#[must_use]
pub fn pickup(drop_id: u32, player_id: u16) -> EncodedCommand {
    let mut packet = super::titanium_pickup(drop_id, player_id);
    packet.opcode = CLICK_OPCODE;
    packet
}

/// Reads `EQMac` ground placements and click results.
///
/// # Errors
/// Rejects wrong lengths, reserved object IDs, nonfinite placement and empty
/// or non-ASCII model names. A refusal's `u32::MAX` is never an object ID.
pub fn decode(opcode: u16, body: &[u8]) -> Result<Option<ObjectUpdate>> {
    Ok(Some(match opcode {
        SPAWN_OPCODE => {
            // Where the model ends, and the type.
            let (model_end, object_type) = match body.len() {
                PLACEMENT_LENGTH => (172, word(body, 212)?),
                TAKP_PLACEMENT_LENGTH if word(body, 212)? == CONTAINER_WEIGHT => (186, UNTOLD_KIND),
                TAKP_PLACEMENT_LENGTH => (186, 0),
                _ => bail!("invalid EQMac ground object length"),
            };
            let drop_id = word(body, 12)?;
            ensure!(
                drop_id != 0 && drop_id != u32::MAX,
                "EQMac ground object without an ID"
            );
            let position = Position {
                heading: f32::from_bits(word(body, 140)?),
                z: f32::from_bits(word(body, 144)?),
                x: f32::from_bits(word(body, 148)?),
                y: f32::from_bits(word(body, 152)?),
            };
            ensure!(
                [position.x, position.y, position.z, position.heading]
                    .iter()
                    .all(|value| value.is_finite()),
                "non-finite EQMac ground object placement"
            );
            let model = super::text(between(body, 156, model_end)?)
                .ok_or_else(|| anyhow::anyhow!("invalid EQMac ground object model"))?;
            ObjectUpdate::Spawn(GroundObject {
                drop_id,
                model,
                position,
                object_type,
            })
        }
        CLICK_OPCODE => {
            ensure!(body.len() == 8, "invalid EQMac object click length");
            let drop_id = word(body, 0)?;
            let player_id = word(body, 4)?;
            if drop_id == u32::MAX {
                ObjectUpdate::Kept { player_id }
            } else {
                ensure!(drop_id != 0, "EQMac object removal without an ID");
                ObjectUpdate::Remove {
                    drop_id,
                    taken_by: (player_id != 0).then_some(player_id),
                }
            }
        }
        ACTION_OPCODE => ObjectUpdate::Container(container(body)?),
        _ => return Ok(None),
    }))
}

/// A world container's answer to a click (`Object::HandleClick`): the
/// player, the container, whether it opened for them (0 when another
/// player uses it), its type at +10, its places at +12 and its icon at +16.
/// The Mac answer carries no name. The server's empty answer to a close is
/// read by [`crate::message`], not here.
fn container(body: &[u8]) -> Result<ContainerView> {
    ensure!(
        body.len() == ACTION_LENGTH,
        "invalid EQMac container answer length"
    );
    ensure!(byte(body, 8)? <= 1, "unknown EQMac container answer state");
    ensure!(byte(body, 12)? == PLACES, "unknown EQMac container size");
    let drop_id = word(body, 4)?;
    ensure!(drop_id != 0, "EQMac container answer without an ID");
    Ok(ContainerView {
        player_id: word(body, 0)?,
        drop_id,
        open: byte(body, 8)? == 1,
        object_type: u32::from(byte(body, 10)?),
        icon: u32::from(half(body, 16)?),
        name: String::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::objects::{ObjectKind, Objects};

    fn record(id: u32, model: &[u8]) -> [u8; 222] {
        let mut body = [0; 222];
        body[12..16].copy_from_slice(&id.to_le_bytes());
        body[156..156 + model.len()].copy_from_slice(model);
        for (offset, value) in [(140, 128.0f32), (144, 9.0), (148, 27.5), (152, -12.0)] {
            body[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        body
    }

    #[test]
    fn server_placement_is_identity_and_visibility_not_an_inventory_grant() {
        let mut objects = Objects::default();
        let spawn = decode(SPAWN_OPCODE, &record(71, b"IT63_ACTORDEF"))
            .unwrap()
            .unwrap();
        objects.apply(&spawn);
        let object = &objects.entries()[&71];
        assert_eq!(object.kind(), ObjectKind::Item);
        assert_eq!(
            (object.position.x, object.position.y, object.position.z),
            (27.5, -12.0, 9.0)
        );
        let mut fixture = record(72, b"FORGE_ACTORDEF");
        fixture[212..216].copy_from_slice(&u32::MAX.to_le_bytes());
        objects.apply(&decode(SPAWN_OPCODE, &fixture).unwrap().unwrap());
        assert_eq!(objects.entries()[&72].object_type, u32::MAX);
        assert_eq!(objects.entries()[&72].kind(), ObjectKind::Fixture);
        let denied = [u32::MAX.to_le_bytes(), 7_u32.to_le_bytes()].concat();
        let kept = decode(CLICK_OPCODE, &denied).unwrap().unwrap();
        assert_eq!(kept, ObjectUpdate::Kept { player_id: 7 });
        objects.apply(&kept);
        assert_eq!(objects.entries().len(), 2);
        for player_id in [0_u32, 9] {
            let removed = decode(
                CLICK_OPCODE,
                &[71_u32.to_le_bytes(), player_id.to_le_bytes()].concat(),
            )
            .unwrap()
            .unwrap();
            assert_eq!(
                removed,
                ObjectUpdate::Remove {
                    drop_id: 71,
                    taken_by: (player_id != 0).then_some(player_id)
                }
            );
            objects.apply(&removed);
            assert!(!objects.entries().contains_key(&71));
            objects.apply(&spawn);
        }
        assert_eq!(decode(super::super::SPAWN_OPCODE, &fixture).unwrap(), None);
        assert_eq!(pickup(71, 7).body, [71, 0, 0, 0, 7, 0, 0, 0]);
        assert_eq!(pickup(71, 7).opcode, CLICK_OPCODE);
    }

    /// TAKP's placement since 58cf5a6f: the model may take 30 bytes, and the
    /// weight stands where the type was.
    fn takp(model: &[u8], weight: i32) -> GroundObject {
        let mut body = [record(71, b"").as_slice(), &[0, 0]].concat();
        body[156..156 + model.len()].copy_from_slice(model);
        body[208..212].copy_from_slice(&(-1_i32).to_le_bytes());
        body[212..216].copy_from_slice(&weight.to_le_bytes());
        body[216..218].copy_from_slice(&(-1_i16).to_le_bytes());
        let Some(ObjectUpdate::Spawn(object)) = decode(SPAWN_OPCODE, &body).unwrap() else {
            panic!("no placement");
        };
        object
    }

    #[test]
    fn takps_longer_placement_tells_items_from_containers_by_weight() {
        // None of these weights is a type: 17 would be a forge.
        for weight in [-1, 0, 1, 15, 17, 254, 256] {
            let item = takp(b"IT10650_ACTORDEF", weight);
            assert_eq!(item.model, "IT10650_ACTORDEF");
            assert_eq!(item.kind(), ObjectKind::Item, "{weight}");
            assert!(!item.is_tradeskill_container(), "{weight}");
            assert_eq!(item.ordinary_station_kind(), None, "{weight}");
            assert_eq!((item.position.x, item.position.y), (27.5, -12.0));
        }
        // TAKP's forges have the model of an item.
        let forge = takp(b"IT66", 255);
        assert_eq!(forge.kind(), ObjectKind::Fixture);
        assert!(forge.is_tradeskill_container());
        assert!(forge.opens_as(17) && forge.opens_as(31));
        assert!(!forge.opens_as(5), "a plain bag combines nothing");
        // The field is full: thirty letters and no NUL.
        assert_eq!(takp(&[b'A'; 30], 0).model, "A".repeat(30));
    }

    /// TAKP's and Quarm's answer to a forge click (`Object::HandleClick`).
    fn answer(open: u8) -> [u8; 20] {
        let mut body = [0; 20];
        body[..4].copy_from_slice(&7_u32.to_le_bytes());
        body[4..8].copy_from_slice(&72_u32.to_le_bytes());
        body[8] = open;
        body[10] = 17;
        body[12] = 10;
        body[16..18].copy_from_slice(&1100_u16.to_le_bytes());
        body
    }

    #[test]
    fn a_container_answer_opens_or_says_it_is_in_use_and_a_close_repeats_it() {
        for (open, expected) in [(1, true), (0, false)] {
            let update = decode(ACTION_OPCODE, &answer(open)).unwrap().unwrap();
            assert_eq!(
                update,
                ObjectUpdate::Container(ContainerView {
                    player_id: 7,
                    drop_id: 72,
                    open: expected,
                    object_type: 17,
                    icon: 1100,
                    name: String::new(),
                })
            );
        }
        let sent = close(7, 72, 17, 1100);
        assert_eq!(sent.opcode, 0xd740);
        assert_eq!(sent.body, answer(0));
        for length in [0, 19, 21] {
            assert!(decode(ACTION_OPCODE, &vec![0; length]).is_err());
        }
        for (offset, value) in [(8, 2), (12, 9), (4, 0)] {
            let mut odd = answer(1);
            odd[offset] = value;
            assert!(decode(ACTION_OPCODE, &odd).is_err());
        }
    }

    #[test]
    fn malformed_placements_and_clicks_are_rejected() {
        let body = record(71, b"IT63_ACTORDEF");
        for length in 0..222 {
            assert!(decode(SPAWN_OPCODE, &body[..length]).is_err());
        }
        for padding in [1, 3] {
            assert!(decode(SPAWN_OPCODE, &[body.as_slice(), &vec![0; padding]].concat()).is_err());
        }
        for id in [0, u32::MAX] {
            assert!(decode(SPAWN_OPCODE, &record(id, b"IT63_ACTORDEF")).is_err());
        }
        for offset in [140, 144, 148, 152] {
            let mut invalid = body;
            invalid[offset..offset + 4].copy_from_slice(&f32::INFINITY.to_le_bytes());
            assert!(decode(SPAWN_OPCODE, &invalid).is_err());
        }
        assert!(decode(SPAWN_OPCODE, &record(71, b"")).is_err());
        assert!(decode(SPAWN_OPCODE, &record(71, &[0xff])).is_err());
        for length in [0, 1, 7, 9] {
            assert!(decode(CLICK_OPCODE, &vec![0; length]).is_err());
        }
        assert!(decode(CLICK_OPCODE, &[0; 8]).is_err());
    }
}
