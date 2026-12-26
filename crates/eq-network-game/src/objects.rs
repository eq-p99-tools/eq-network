//! Ground objects: items lying on the ground and world containers.
//!
//! Layouts follow `EQEmu`'s Titanium `Object_Struct` (`OP_GroundSpawn`),
//! `ClickObject_Struct` (`OP_ClickObject`) and `ClickObjectAck_Struct`
//! (`OP_ClickObjectAction`); `zone/object.cpp` decides what a click does.
use crate::read::{between, word};
use crate::{command::EncodedCommand, world::Position};
use anyhow::{anyhow, ensure, Result};
use serde::Serialize;
use std::collections::BTreeMap;

pub mod eqmac;

/// `OP_GroundSpawn`: an object appears.
pub const SPAWN_OPCODE: u16 = 0x0f47;
/// `OP_ClickObject`: a pickup request, and the server's notice that an object is gone.
pub const CLICK_OPCODE: u16 = 0x3bc2;
/// `OP_ClickObjectAction`: a world container opened for a click, or the client closing it.
pub const CONTAINER_OPCODE: u16 = 0x6937;

const SPAWN_LENGTH: usize = 92;
const CONTAINER_LENGTH: usize = 92;

/// What an object is, judged from its model, since servers do not say
/// reliably: P99 sends object type 0 for everything, containers included.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum ObjectKind {
    /// An item-model candidate (`IT` and a number), not a grant or proof
    /// that the server permits this player to pick it up.
    Item,
    /// Any other model, such as a forge: a world container or fixture.
    Fixture,
}

/// The [`GroundObject::object_type`] of a world container whose kind the
/// server does not tell, as TAKP's does not since 58cf5a6f (2026-12-16).
/// Its answer to a click names the kind.
pub const UNTOLD_KIND: u32 = 255;

/// An object the server placed in the zone.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GroundObject {
    /// Zone-scoped identifier.
    pub drop_id: u32,
    /// Actor model, such as `IT63_ACTORDEF`; a name, never a path.
    pub model: String,
    /// EQ coordinates of the object's base, and its 0..512 heading.
    pub position: Position,
    /// Raw server object type. `EQEmu` uses 0 or 1 for items and tradeskill
    /// kinds from 10 up; P99 and `EQMac` can also send 0 for fixtures. A
    /// server that sends no type leaves 0, or [`UNTOLD_KIND`] for a world
    /// container.
    pub object_type: u32,
}

impl GroundObject {
    /// Expected bag type of an ordinary crafting station. For a type-zero
    /// placement, only an explicit station name selects a candidate. Numbered
    /// item models also appear on loose items. The player's matching open
    /// reply establishes which container is actually available.
    #[must_use]
    pub fn ordinary_station_kind(&self) -> Option<u8> {
        let kind = u8::try_from(self.object_type).ok()?;
        if kind != 0 {
            return matches!(kind, 15 | 17 | 19 | 21 | 22).then_some(kind);
        }
        let name = match self.model.split_once('_') {
            Some((base, suffix)) if suffix.eq_ignore_ascii_case("ACTORDEF") => base,
            Some(_) => return None,
            None => &self.model,
        };
        [
            ("OVEN", 15),
            ("FORGE", crate::tradeskills::FORGE),
            ("BREWBARREL", 19),
            ("BREW BARREL", 19),
            ("POTTERYWHEEL", 21),
            ("POTTERY WHEEL", 21),
            ("KILN", 22),
        ]
        .into_iter()
        .find_map(|(label, kind)| name.eq_ignore_ascii_case(label).then_some(kind))
    }

    /// Whether this placement can be chosen for an ordinary forge click.
    #[must_use]
    pub fn is_forge_candidate(&self) -> bool {
        self.ordinary_station_kind() == Some(crate::tradeskills::FORGE)
    }

    /// Whether this is a world container to combine in, such as a forge or
    /// an oven: a fixture of a tradeskill container's type, or one whose
    /// kind the server does not tell ([`UNTOLD_KIND`]).
    #[must_use]
    pub fn is_tradeskill_container(&self) -> bool {
        self.kind() == ObjectKind::Fixture
            && (self.object_type == UNTOLD_KIND
                || u8::try_from(self.object_type).is_ok_and(crate::tradeskills::combines))
    }

    /// Whether a click on this can open a container of `kind`, which the
    /// server's answer names: the kind it was placed with, or any that
    /// combines if the placement did not tell it ([`UNTOLD_KIND`]).
    #[must_use]
    pub fn opens_as(&self, kind: u32) -> bool {
        if self.object_type == UNTOLD_KIND {
            u8::try_from(kind).is_ok_and(crate::tradeskills::combines)
        } else {
            self.object_type == kind
        }
    }

    /// Whether this is an item-model candidate or a fixture. Server-side
    /// eligibility and authoritative inventory delivery are separate.
    #[must_use]
    pub fn kind(&self) -> ObjectKind {
        if self.object_type <= 1 && item_model(&self.model).is_some() {
            ObjectKind::Item
        } else {
            ObjectKind::Fixture
        }
    }

    /// Whether this can be the item dropped at `dropped_at`: a loose item of
    /// that item's model within the pickup reach of there. The server places
    /// a drop where it last heard the player stand (`EQEmu`'s `Object(Client*,
    /// ItemInst*)`), a movement report behind them at most, so the height,
    /// which a jump changes fastest, is not compared.
    #[must_use]
    pub fn is_drop_of(&self, item: &crate::items::ItemDetails, dropped_at: Position) -> bool {
        self.kind() == ObjectKind::Item
            && item.base_held_model.is_some_and(|model| {
                item_model(&self.model).is_some_and(|n| n.parse() == Ok(model))
            })
            && (self.position.x - dropped_at.x).hypot(self.position.y - dropped_at.y)
                <= Objects::USE_DISTANCE
    }
}

/// The number of an item model, which is named `IT` and a number, with or
/// without `_ACTORDEF`. Quarm has room for fifteen letters, as TAKP had until
/// b1daff29, so a five-digit model that a player dropped comes as
/// `IT10650_ACTORDE`.
fn item_model(model: &str) -> Option<String> {
    let name = model.trim().to_ascii_uppercase();
    let name = name
        .strip_suffix("_ACTORDEF")
        .or_else(|| name.strip_suffix("_ACTORDE"))
        .unwrap_or(&name);
    name.strip_prefix("IT")
        .filter(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
        .map(str::to_owned)
}

/// Validated server object updates.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum ObjectUpdate {
    /// Every object in the zone at entry; replaces any earlier table.
    Snapshot(Vec<GroundObject>),
    /// One object appeared; a known ID is placed again (servers resend an
    /// object whose position or model changed).
    Spawn(GroundObject),
    /// The object is gone: picked up, decayed or removed.
    Remove {
        /// Object that left.
        drop_id: u32,
        /// Spawn ID of whoever picked it up; None when it decayed or was removed.
        taken_by: Option<u32>,
    },
    /// A refused pickup without an object ID: Titanium uses drop
    /// ID 0, `EQMac` uses `u32::MAX`. Neither reply identifies the object or
    /// gives an inventory item. A refusal neither removes nor restores a
    /// table entry; it does not prove the object is still present.
    Kept {
        /// Spawn ID of the player who clicked.
        player_id: u32,
    },
    /// A world container answered a click: open for the player, or in use
    /// by someone else. Sessions that do not open containers close one that
    /// opens for them at once.
    Container(ContainerView),
    /// The session closed the player's world container: they went out of
    /// the generation's reach of it ([`crate::reach::Reaches::containers`]).
    Closed {
        /// The container closed.
        drop_id: u32,
    },
}

/// A world container's answer to a click (`ClickObjectAck_Struct`).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ContainerView {
    /// Spawn ID of the player who clicked.
    pub player_id: u32,
    /// Container object.
    pub drop_id: u32,
    /// False when someone else is using it.
    pub open: bool,
    /// Tradeskill kind, as in [`GroundObject::object_type`].
    pub object_type: u32,
    /// Icon the container window shows.
    pub icon: u32,
    /// Name the container window shows.
    pub name: String,
}

impl ContainerView {
    /// `OP_ClickObjectAction` closing this container: its own record with `open`
    /// cleared, which `EQEmu` answers by closing it (`Object::Close`).
    #[must_use]
    pub fn close_packet(&self) -> EncodedCommand {
        titanium_close(
            self.player_id,
            self.drop_id,
            (self.object_type, self.icon),
            &self.name,
        )
    }
}

/// Titanium's `OP_ClickObjectAction` closing a world container: the
/// container's own record with `open` cleared, which `EQEmu` answers by
/// closing it (`Object::Close`).
#[must_use]
#[expect(
    clippy::indexing_slicing,
    reason = "constant offsets, and the name is cut to its field, inside the buffer this function sized"
)]
pub fn titanium_close(
    player_id: u32,
    drop_id: u32,
    (object_type, icon): (u32, u32),
    name: &str,
) -> EncodedCommand {
    let mut body = vec![0; CONTAINER_LENGTH];
    for (offset, value) in [
        (0, player_id),
        (4, drop_id),
        (12, object_type),
        (16, 0x0a),
        (20, icon),
    ] {
        body[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    let name = name.as_bytes();
    let name = name.get(..63).unwrap_or(name);
    body[28..28 + name.len()].copy_from_slice(name);
    EncodedCommand {
        opcode: CONTAINER_OPCODE,
        body,
    }
}

/// Zone-local objects. Unknown IDs never create synthetic objects.
#[derive(Clone, Debug, Default)]
pub struct Objects(BTreeMap<u32, GroundObject>);

impl Objects {
    /// The programs' reach for picking items up and opening world
    /// containers ([`crate::reach`]); `EQEmu` checks no distance.
    pub const USE_DISTANCE: f32 = crate::doors::Doors::USE_DISTANCE;

    /// Current objects in stable ID order.
    #[must_use]
    pub fn entries(&self) -> &BTreeMap<u32, GroundObject> {
        &self.0
    }

    /// Applies an already validated update.
    pub fn apply(&mut self, update: &ObjectUpdate) {
        match update {
            ObjectUpdate::Snapshot(objects) => {
                self.0 = objects
                    .iter()
                    .map(|object| (object.drop_id, object.clone()))
                    .collect();
            }
            ObjectUpdate::Spawn(object) => {
                self.0.insert(object.drop_id, object.clone());
            }
            ObjectUpdate::Remove { drop_id, .. } => {
                self.0.remove(drop_id);
            }
            ObjectUpdate::Kept { .. }
            | ObjectUpdate::Container(_)
            | ObjectUpdate::Closed { .. } => (),
        }
    }

    /// The whole table, for zone admission.
    #[must_use]
    pub fn admission(&self) -> ObjectUpdate {
        ObjectUpdate::Snapshot(self.0.values().cloned().collect())
    }

    /// Encodes picking an item up after checking the table and the player's reach.
    ///
    /// # Errors
    /// Rejects unknown objects, fixtures, invalid own IDs and non-finite or
    /// distant positions.
    pub fn pickup_packet(
        &self,
        drop_id: u32,
        player_id: u16,
        position: Position,
    ) -> Result<EncodedCommand> {
        self.check_pickup(drop_id, player_id, position, crate::reach::TITANIUM.objects)?;
        Ok(titanium_pickup(drop_id, player_id))
    }

    /// Checks opening a world container against the table and the player's
    /// reach, which is the same as for picking an item up.
    ///
    /// # Errors
    /// Rejects unknown objects, anything but a tradeskill container, invalid
    /// own IDs and non-finite or distant positions.
    pub fn check_open(
        &self,
        drop_id: u32,
        player_id: u16,
        position: Position,
        reach: crate::reach::Reach,
    ) -> Result<()> {
        let object = self
            .0
            .get(&drop_id)
            .ok_or_else(|| anyhow!("that is no longer there"))?;
        ensure!(
            object.is_tradeskill_container(),
            "that is not a tradeskill container"
        );
        ensure!(player_id != 0, "player is unavailable");
        ensure!(
            reach.admits(position, object.position),
            "too far away to use that"
        );
        Ok(())
    }

    /// Checks picking an item up against the table and the player's reach.
    ///
    /// # Errors
    /// Rejects unknown objects, fixtures, invalid own IDs and non-finite or
    /// distant positions.
    pub fn check_pickup(
        &self,
        drop_id: u32,
        player_id: u16,
        position: Position,
        reach: crate::reach::Reach,
    ) -> Result<()> {
        let object = self
            .0
            .get(&drop_id)
            .ok_or_else(|| anyhow!("that is no longer there"))?;
        ensure!(
            object.kind() == ObjectKind::Item,
            "that cannot be picked up"
        );
        ensure!(player_id != 0, "player is unavailable");
        ensure!(
            reach.admits(position, object.position),
            "too far away to pick that up"
        );
        Ok(())
    }
}

/// Titanium's `OP_ClickObject` picking an item up, already checked.
#[must_use]
#[expect(
    clippy::indexing_slicing,
    reason = "every offset is a constant inside the buffer this function sized"
)]
pub fn titanium_pickup(drop_id: u32, player_id: u16) -> EncodedCommand {
    let mut body = vec![0; 8];
    body[..4].copy_from_slice(&drop_id.to_le_bytes());
    body[4..].copy_from_slice(&u32::from(player_id).to_le_bytes());
    EncodedCommand {
        opcode: CLICK_OPCODE,
        body,
    }
}

/// Decodes Titanium object packets.
///
/// # Errors
/// Rejects wrong lengths, zero object IDs, non-finite placements and model
/// names that are empty or not plain ASCII.
pub fn decode(opcode: u16, body: &[u8]) -> Result<Option<ObjectUpdate>> {
    match opcode {
        SPAWN_OPCODE => {
            // EQEmu sizes the packet by the model name's length; P99 sends 92.
            ensure!(body.len() >= SPAWN_LENGTH, "truncated ground object");
            let drop_id = word(body, 12)?;
            ensure!(drop_id != 0, "ground object without an ID");
            let position = Position {
                x: f32::from_bits(word(body, 36)?),
                y: f32::from_bits(word(body, 40)?),
                z: f32::from_bits(word(body, 32)?),
                heading: f32::from_bits(word(body, 28)?),
            };
            ensure!(
                [position.x, position.y, position.z, position.heading]
                    .iter()
                    .all(|value| value.is_finite()),
                "non-finite ground object placement"
            );
            let model = text(between(body, 44, 76)?)
                .ok_or_else(|| anyhow!("invalid ground object model"))?;
            Ok(Some(ObjectUpdate::Spawn(GroundObject {
                drop_id,
                model,
                position,
                object_type: word(body, 80)?,
            })))
        }
        CLICK_OPCODE => click(body).map(Some),
        CONTAINER_OPCODE => {
            ensure!(
                body.len() == CONTAINER_LENGTH,
                "invalid container answer length"
            );
            Ok(Some(ObjectUpdate::Container(ContainerView {
                player_id: word(body, 0)?,
                drop_id: word(body, 4)?,
                open: word(body, 8)? != 0,
                object_type: word(body, 12)?,
                icon: word(body, 20)?,
                // A display name; an unreadable one is shown as nothing.
                name: text(between(body, 28, 92)?).unwrap_or_default(),
            })))
        }
        _ => Ok(None),
    }
}

/// Reads an object click, `EQEmu`'s 8-byte `ClickObject_Struct`: the drop
/// id and the player. A drop id of 0 is the server keeping the object; any
/// other is the object leaving the zone, taken by the player if one is named.
///
/// # Errors
/// Rejects any length other than 8.
pub(crate) fn click(body: &[u8]) -> Result<ObjectUpdate> {
    ensure!(body.len() == 8, "invalid object click length");
    let (drop_id, player_id) = (word(body, 0)?, word(body, 4)?);
    Ok(if drop_id == 0 {
        ObjectUpdate::Kept { player_id }
    } else {
        ObjectUpdate::Remove {
            drop_id,
            taken_by: (player_id != 0).then_some(player_id),
        }
    })
}

/// A NUL-terminated name of printable ASCII, not blank. P99 names some
/// fixtures with spaces.
pub(crate) fn text(field: &[u8]) -> Option<String> {
    let end = field
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(field.len());
    let name = between(field, 0, end).ok()?;
    (name.iter().any(u8::is_ascii_graphic)
        && name
            .iter()
            .all(|byte| byte.is_ascii_graphic() || *byte == b' '))
    .then(|| String::from_utf8_lossy(name).into_owned())
}

/// What became of a request about a ground object, for one admission in an
/// [`Admitted`](crate::stamp::Admitted) envelope.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum ObjectAnswer {
    /// Result of validating/submitting a pickup, not proof that the item was taken.
    Action {
        /// Requested object.
        drop_id: u32,
        /// Local rejection; None means submission to transport succeeded.
        error: Option<String>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spawn_body(drop_id: u32, model: &str, [x, y, z, heading]: [f32; 4]) -> Vec<u8> {
        let mut body = vec![0u8; SPAWN_LENGTH];
        body[12..16].copy_from_slice(&drop_id.to_le_bytes());
        for (offset, value) in [(28, heading), (32, z), (36, x), (40, y)] {
            body[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        body[44..44 + model.len()].copy_from_slice(model.as_bytes());
        body[84..88].copy_from_slice(&u32::MAX.to_le_bytes());
        body
    }

    fn spawned(body: &[u8]) -> GroundObject {
        let Some(ObjectUpdate::Spawn(object)) = decode(SPAWN_OPCODE, body).unwrap() else {
            panic!("spawn")
        };
        object
    }

    #[test]
    fn tradeskill_fixtures_open_within_reach() {
        let mut objects = Objects::default();
        let fixture = |drop_id, object_type| GroundObject {
            drop_id,
            model: "FORGE".into(),
            position: Position::default(),
            object_type,
        };
        // A forge, and a fixture that is not a container.
        objects.apply(&ObjectUpdate::Snapshot(vec![fixture(5, 17), fixture(6, 0)]));
        assert!(objects.entries()[&5].is_tradeskill_container());
        assert!(!objects.entries()[&6].is_tradeskill_container());
        assert!(objects
            .check_open(5, 9, Position::default(), crate::reach::TITANIUM.objects)
            .is_ok());
        assert!(objects
            .check_open(6, 9, Position::default(), crate::reach::TITANIUM.objects)
            .is_err());
        assert!(objects
            .check_open(7, 9, Position::default(), crate::reach::TITANIUM.objects)
            .is_err());
        let far = Position {
            x: Objects::USE_DISTANCE + 1.0,
            ..Position::default()
        };
        assert!(objects
            .check_open(5, 9, far, crate::reach::TITANIUM.objects)
            .is_err());
    }

    #[test]
    fn ground_objects_decode_the_titanium_layout_at_either_length() {
        let body = spawn_body(71, "IT63_ACTORDEF", [12.5, -40.0, 3.25, 128.0]);
        let object = spawned(&body);
        assert_eq!(object.drop_id, 71);
        assert_eq!(object.model, "IT63_ACTORDEF");
        // The coordinates pass through unchanged, bit for bit.
        assert_eq!(
            [
                object.position.x,
                object.position.y,
                object.position.z,
                object.position.heading
            ]
            .map(f32::to_bits),
            [12.5_f32, -40.0, 3.25, 128.0].map(f32::to_bits)
        );
        assert_eq!(object.kind(), ObjectKind::Item);
        // EQEmu adds the name's length less one to the record.
        let mut longer = body.clone();
        longer.extend_from_slice(&[0; 12]);
        assert_eq!(spawned(&longer), object);
        for length in [0, 44, 91] {
            assert!(decode(SPAWN_OPCODE, &body[..length]).is_err());
        }
    }

    #[test]
    fn malformed_ground_objects_are_rejected() {
        assert!(decode(SPAWN_OPCODE, &spawn_body(0, "IT63_ACTORDEF", [0.0; 4])).is_err());
        assert!(decode(SPAWN_OPCODE, &spawn_body(1, "", [0.0; 4])).is_err());
        assert!(decode(SPAWN_OPCODE, &spawn_body(1, "   ", [0.0; 4])).is_err());
        assert!(decode(SPAWN_OPCODE, &spawn_body(1, "IT\t63", [0.0; 4])).is_err());
        // P99 names some fixtures with spaces; they are fixtures, not items.
        let named = spawned(&spawn_body(1, "A FIXTURE 1", [0.0; 4]));
        assert_eq!(named.kind(), ObjectKind::Fixture);
        let not_finite = spawn_body(1, "IT63_ACTORDEF", [f32::NAN, 0.0, 0.0, 0.0]);
        assert!(decode(SPAWN_OPCODE, &not_finite).is_err());
        assert!(decode(0x1234, &[]).unwrap().is_none());
    }

    #[test]
    fn only_item_models_of_item_types_are_items() {
        let mut object = spawned(&spawn_body(1, "IT10742_ACTORDEF", [0.0; 4]));
        assert_eq!(object.kind(), ObjectKind::Item);
        object.model = "it5".into();
        assert_eq!(object.kind(), ObjectKind::Item);
        object.object_type = 1;
        assert_eq!(object.kind(), ObjectKind::Item);
        // A tradeskill type is a container whatever its model.
        object.object_type = 17;
        assert_eq!(object.kind(), ObjectKind::Fixture);
        object.object_type = 0;
        // Quarm cuts a five-digit model by a letter.
        object.model = "IT10650_ACTORDE".into();
        assert_eq!(object.kind(), ObjectKind::Item);
        for model in [
            "FORGE_ACTORDEF",
            "FORGE_ACTORDE",
            "IT_ACTORDEF",
            "IT_ACTORDE",
            "ITEM",
            "IT12B",
        ] {
            object.model = model.into();
            assert_eq!(object.kind(), ObjectKind::Fixture, "{model}");
        }
    }

    #[test]
    fn clicks_remove_objects_or_report_a_kept_item() {
        let mut click = [0u8; 8];
        click[..4].copy_from_slice(&71u32.to_le_bytes());
        click[4..].copy_from_slice(&9u32.to_le_bytes());
        assert_eq!(
            decode(CLICK_OPCODE, &click).unwrap(),
            Some(ObjectUpdate::Remove {
                drop_id: 71,
                taken_by: Some(9)
            })
        );
        click[4..].fill(0);
        assert_eq!(
            decode(CLICK_OPCODE, &click).unwrap(),
            Some(ObjectUpdate::Remove {
                drop_id: 71,
                taken_by: None
            })
        );
        click[..4].fill(0);
        click[4..].copy_from_slice(&9u32.to_le_bytes());
        assert_eq!(
            decode(CLICK_OPCODE, &click).unwrap(),
            Some(ObjectUpdate::Kept { player_id: 9 })
        );
        assert!(decode(CLICK_OPCODE, &click[..7]).is_err());
    }

    #[test]
    fn the_table_follows_spawns_removals_and_admission() {
        let mut objects = Objects::default();
        let bag = spawned(&spawn_body(71, "IT63_ACTORDEF", [1.0, 2.0, 3.0, 0.0]));
        let forge = spawned(&spawn_body(72, "FORGE", [5.0, 2.0, 3.0, 0.0]));
        objects.apply(&ObjectUpdate::Spawn(bag.clone()));
        objects.apply(&ObjectUpdate::Spawn(forge.clone()));
        objects.apply(&ObjectUpdate::Kept { player_id: 9 });
        assert_eq!(objects.entries().len(), 2);
        let mut moved = bag.clone();
        moved.position.x = 4.0;
        objects.apply(&ObjectUpdate::Spawn(moved.clone()));
        assert_eq!(objects.entries()[&71], moved);
        let mut admitted = Objects::default();
        admitted.apply(&ObjectUpdate::Spawn(bag.clone()));
        admitted.apply(&objects.admission());
        assert_eq!(admitted.entries(), objects.entries());
        objects.apply(&ObjectUpdate::Remove {
            drop_id: 71,
            taken_by: Some(9),
        });
        assert_eq!(objects.entries().keys().copied().collect::<Vec<_>>(), [72]);
        objects.apply(&ObjectUpdate::Snapshot(Vec::new()));
        assert!(objects.entries().is_empty());
    }

    #[test]
    fn pickups_need_a_nearby_item_and_an_own_id() {
        let mut objects = Objects::default();
        objects.apply(&ObjectUpdate::Spawn(spawned(&spawn_body(
            71,
            "IT63_ACTORDEF",
            [10.0, 20.0, 5.0, 0.0],
        ))));
        objects.apply(&ObjectUpdate::Spawn(spawned(&spawn_body(
            72,
            "FORGE",
            [10.0, 20.0, 5.0, 0.0],
        ))));
        let near = Position {
            x: 12.0,
            y: 20.0,
            z: 8.0,
            heading: 0.0,
        };
        let packet = objects.pickup_packet(71, 0x1234, near).unwrap();
        assert_eq!(packet.opcode, CLICK_OPCODE);
        assert_eq!(packet.body, [71, 0, 0, 0, 0x34, 0x12, 0, 0]);
        assert!(objects.pickup_packet(72, 0x1234, near).is_err());
        assert!(objects.pickup_packet(73, 0x1234, near).is_err());
        assert!(objects.pickup_packet(71, 0, near).is_err());
        let mut far = near;
        far.x += Objects::USE_DISTANCE;
        assert!(objects.pickup_packet(71, 0x1234, far).is_err());
        far.x = f32::NAN;
        assert!(objects.pickup_packet(71, 0x1234, far).is_err());
    }

    #[test]
    fn a_container_that_opens_is_closed_with_its_own_record() {
        let mut body = [0u8; CONTAINER_LENGTH];
        for (offset, value) in [(0, 9u32), (4, 72), (8, 1), (12, 17), (16, 0x0a), (20, 1234)] {
            body[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        body[28..33].copy_from_slice(b"Forge");
        let Some(ObjectUpdate::Container(view)) = decode(CONTAINER_OPCODE, &body).unwrap() else {
            panic!("container")
        };
        assert!(view.open);
        assert_eq!(
            (view.drop_id, view.icon, view.name.as_str()),
            (72, 1234, "Forge")
        );
        let close = view.close_packet();
        body[8..12].fill(0);
        assert_eq!(close.opcode, CONTAINER_OPCODE);
        assert_eq!(close.body, body);
        assert!(decode(CONTAINER_OPCODE, &body[..91]).is_err());
    }
}
