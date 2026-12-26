//! Doors: the zone's door table and the player's clicks on them.
mod received;
pub(super) use received::Received;
#[cfg(test)]
mod eqmac_tests;
use super::{
    feature::{Feature, Handled, Out, Refused, World},
    ClientCommand, ClientEvent,
};
use anyhow::Result;
use eq_network_game::{doors::DoorAnswer, stamp::Admitted};
use eq_network_game::{doors::DoorCommand, stamp::Stamp, stamp::Stamped};
use eq_network_game::{
    doors::{eqmac, titanium, Clicked, DoorUpdate, HeldItem, LOCKPICK_ITEM_TYPE},
    inventory::InventorySlot,
    message::Message,
    request::Request,
    world::{Position, WorldEvent},
    GameDialect,
};
use std::{collections::BTreeMap, time::Instant};

/// What lets this feature, and no other, write its part of the shared world.
pub(super) struct Owner(());

/// This feature's token for [`super::feature::Owned::write`].
const OWNER: Owner = Owner(());

/// The zone's doors in this admission.
pub(super) struct Doors {
    table: eq_network_game::doors::Doors,
    /// Raw facts only for this owner's current received Titanium definitions.
    records: Records,
    /// When the table last gained or lost doors; older clicks are stale.
    changed_at: Instant,
    dialect: GameDialect,
    /// Local ordinary-hinge motion; sending a request never changes it.
    hinges: BTreeMap<u8, eqmac::Hinge>,
    /// Titanium doors whose own return is a click to the server, and when.
    return_clicks: BTreeMap<u8, Instant>,
}

/// The tests' own: the Titanium program's doors.
#[cfg(test)]
impl Default for Doors {
    fn default() -> Self {
        Self::for_generation(GameDialect::Titanium)
    }
}

#[derive(Default)]
struct Records {
    doors: BTreeMap<u8, [u8; 12]>,
    statics: Vec<Option<[u8; 12]>>,
}

impl Records {
    fn forget(&mut self, update: &DoorUpdate) {
        match update {
            DoorUpdate::RemoveAll => {
                self.doors.clear();
                self.statics.clear();
            }
            DoorUpdate::Spawn(doors) => {
                for door in doors {
                    if door.id == 255 {
                        self.statics.push(None);
                    } else {
                        self.doors.remove(&door.id);
                    }
                }
            }
            DoorUpdate::Move { .. } => {}
        }
    }

    fn received(&mut self, update: &DoorUpdate, tails: Option<&[[u8; 12]]>) {
        let (DoorUpdate::Spawn(doors), Some(tails)) = (update, tails) else {
            return;
        };
        // The private envelope carries both from one successful validation.
        // A mismatched internal caller cannot attach a partial observation.
        if doors.len() != tails.len() {
            return;
        }
        let static_count = doors.iter().filter(|door| door.id == 255).count();
        let mut next_static = self.statics.len().saturating_sub(static_count);
        for (door, tail) in doors.iter().zip(tails) {
            if door.id == 255 {
                if let Some(slot) = self.statics.get_mut(next_static) {
                    *slot = Some(*tail);
                }
                next_static += 1;
            } else {
                self.doors.insert(door.id, *tail);
            }
        }
    }

    fn invalidate(&mut self) {
        self.doors.clear();
        self.statics.fill(None);
    }
}

impl Doors {
    fn invalidate_records(&mut self, message: &Message) {
        if matches!(
            message,
            Message::ZoneOffer(_)
                | Message::Handoff(_)
                | Message::LoggedOut
                | Message::Unreadable {
                    part: eq_network_game::message::Part::ZoneOffer
                        | eq_network_game::message::Part::ZoneAnswer,
                    ..
                }
        ) {
            self.records.invalidate();
        }
    }

    #[cfg(test)]
    pub(in crate::client::session) fn received_tail(&self, id: u8) -> Option<[u8; 12]> {
        self.records.doors.get(&id).copied()
    }

    #[cfg(test)]
    pub(in crate::client::session) fn static_tails(&self) -> &[Option<[u8; 12]>] {
        &self.records.statics
    }

    #[cfg(test)]
    pub(in crate::client::session) fn definitions(&self) -> DoorUpdate {
        self.table.admission()
    }

    /// The doors as `dialect`'s program keeps them. `EQMac`'s offers ordinary
    /// hinged doors whose request, motion and guards are read; specialized or
    /// unknown mechanisms remain definitions without use.
    pub(super) fn for_generation(dialect: GameDialect) -> Self {
        Self {
            table: eq_network_game::doors::Doors::default(),
            records: Records::default(),
            changed_at: Instant::now(),
            dialect,
            hinges: BTreeMap::new(),
            return_clicks: BTreeMap::new(),
        }
    }

    #[expect(
        clippy::match_same_arms,
        reason = "each RoF2 arm stays its own until a read of its program replaces it (6.489)"
    )]
    fn apply(&mut self, update: &DoorUpdate, now: Instant, world: &mut World) {
        self.records.forget(update);
        self.table.apply(update);
        match self.dialect {
            GameDialect::Titanium => {
                self.follow(update, now, world);
                return;
            }
            // Titanium's, inferred for RoF2 (6.489).
            GameDialect::Rof2 => {
                self.follow(update, now, world);
                return;
            }
            GameDialect::EqMac => {}
        }
        match update {
            DoorUpdate::RemoveAll => self.hinges.clear(),
            DoorUpdate::Spawn(doors) => {
                for door in doors {
                    if let Some(hinge) = eqmac::Hinge::new(door, now) {
                        self.hinges.insert(door.id, hinge);
                    } else {
                        self.hinges.remove(&door.id);
                    }
                }
            }
            DoorUpdate::Move { id, action } => {
                let door = self.table.entries().get(id);
                if let Some(door) = door.filter(|door| eqmac::ordinary(door)) {
                    if let Some(hinge) = self.hinges.get_mut(id) {
                        hinge.action(*action, now);
                    } else if let Some(hinge) = eqmac::Hinge::new(door, now) {
                        self.hinges.insert(*id, hinge);
                    }
                } else {
                    self.hinges.remove(id);
                }
            }
        }
    }

    /// Follows Titanium's own door motion and returns from the received update.
    fn follow(&mut self, update: &DoorUpdate, now: Instant, world: &mut World) {
        match update {
            DoorUpdate::RemoveAll => {
                world.lifts.write(&OWNER).clear();
                self.return_clicks.clear();
            }
            DoorUpdate::Spawn(doors) => {
                for door in doors {
                    world.lifts.write(&OWNER).spawned(door, now);
                    // A type 40 or 45 door spawned away from its rest
                    // schedules no return click. The program's mover takes
                    // its click path for these once the delay since spawn
                    // has passed (read R49-28b), which isn't built: the
                    // session sends nothing the server didn't ask for
                    // (recording checklist 6.423).
                    self.return_clicks.remove(&door.id);
                }
            }
            DoorUpdate::Move { id, .. } => {
                let Some(door) = self.table.entries().get(id) else {
                    return;
                };
                world.lifts.write(&OWNER).moved(door, now);
                match titanium::returns_at(door, now).filter(|_| titanium::returns_by_click(door)) {
                    Some(at) => self.return_clicks.insert(*id, at),
                    None => self.return_clicks.remove(id),
                };
            }
        }
    }

    /// The request for a door in reach, clicked since the door table last
    /// changed; none for a click the program ignores, saying nothing and
    /// sending nothing ([`titanium::ignores_clicks`]).
    #[expect(
        clippy::match_same_arms,
        reason = "each RoF2 arm stays its own until a read of its program replaces it (6.489)"
    )]
    fn click(
        &self,
        command: &ClientCommand,
        world: &World,
        reach: eq_network_game::reach::Reach,
        now: Instant,
    ) -> Result<Option<Request>, Refused> {
        let ClientCommand::Door(Stamped {
            stamp: Stamp { created, .. },
            command: DoorCommand::Click { door_id, point, .. },
        }) = command
        else {
            unreachable!("only door clicks are clicked");
        };
        Refused::unless(*created >= self.changed_at, "stale door request")?;
        // A door in state 1 marked -2 takes no click at all (0x4906c5, read
        // R49-28).
        let ignores = match self.dialect {
            GameDialect::Titanium => true,
            // Titanium's, inferred for RoF2 as its other click rules (6.489).
            GameDialect::Rof2 => true,
            // EQMac's click is its own read, without this rule.
            GameDialect::EqMac => false,
        };
        if ignores
            && self
                .table
                .entries()
                .get(door_id)
                .is_some_and(titanium::ignores_clicks)
        {
            return Ok(None);
        }
        let (spawn_id, position) = world.player_at().ok_or("player is unavailable")?;
        let raised = world.lifts.offset(*door_id, now).unwrap_or(0.0);
        // The program measures a click from where its ray hit the door, within
        // the player's size and 20 (read R16b, R16e; 6.530). With no point,
        // the reach runs to the door's origin, which is stricter.
        let at_point = |point: Position| {
            self.table.check_click_at(
                *door_id,
                spawn_id,
                position,
                Clicked {
                    point,
                    size: world.player_size().unwrap_or(0.0),
                    raised,
                },
            )
        };
        let at_origin = || {
            self.table
                .check_click_raised(*door_id, spawn_id, position, reach, raised)
        };
        match self.dialect {
            GameDialect::Titanium => point.map_or_else(at_origin, at_point)?,
            // Titanium's, inferred for RoF2 (6.489).
            GameDialect::Rof2 => point.map_or_else(at_origin, at_point)?,
            // EQMac's read reach takes no clicked point.
            GameDialect::EqMac => at_origin()?,
        }
        match self.dialect {
            GameDialect::Titanium => {}
            // Titanium's, inferred for RoF2 (6.489).
            GameDialect::Rof2 => {}
            GameDialect::EqMac => {
                let door = self
                    .table
                    .entries()
                    .get(door_id)
                    .ok_or("door is no longer available")?;
                Refused::unless(
                    eqmac::ordinary(door),
                    "this door mechanism is not supported",
                )?;
            }
        }
        if self.dialect.requires_clear_cursor_for_doors() {
            Refused::unless(
                world.inventory.received() && !world.inventory.stale(),
                "the inventory is not loaded",
            )?;
            Refused::unless(
                !world.inventory.items().contains_key(&InventorySlot::CURSOR),
                "put down the item on your cursor first",
            )?;
        }
        match self.dialect {
            GameDialect::Titanium => {}
            // Titanium's, inferred for RoF2 (6.489).
            GameDialect::Rof2 => {}
            GameDialect::EqMac => {
                let mut hinge = self
                    .hinges
                    .get(door_id)
                    .cloned()
                    .ok_or("door motion is unavailable")?;
                hinge.tick(now);
                Refused::unless(hinge.settled(), "door is moving")?;
            }
        }
        let held = match self.dialect {
            // The cursor item from the session's own inventory, never from
            // the host; none until the inventory is loaded (6.537).
            GameDialect::Titanium => cursor_item(world),
            // Its click is not read; today's value until it is.
            GameDialect::Rof2 => None,
            // The cursor is clear, checked above.
            GameDialect::EqMac => None,
        };
        Ok(Some(Request::ClickDoor {
            door_id: *door_id,
            held,
        }))
    }
}

/// What the player holds on the cursor, by the session's tracked inventory;
/// none with nothing there or the inventory not loaded. A stack or an item
/// with charges is named by its ID alone. A lockpick (item type 12, not a
/// container) carries the player's Pick Lock value, and anything else, keys
/// included, carries 0 (read R49-22b, 0x49812e).
fn cursor_item(world: &World) -> Option<HeldItem> {
    let inventory = &world.inventory;
    if !inventory.received() || inventory.stale() {
        return None;
    }
    let item = inventory.usable(InventorySlot::CURSOR).ok()??;
    let skill = if item.rules.item_type == LOCKPICK_ITEM_TYPE && item.bag_slots == 0 {
        world
            .player
            .as_ref()
            .and_then(|player| player.skills.as_deref())
            .and_then(|skills| skills.get(PICK_LOCK).copied())
            .unwrap_or(0)
    } else {
        0
    };
    Some(HeldItem {
        id: item.details.id,
        skill,
    })
}

/// The Pick Lock skill's number.
const PICK_LOCK: usize = 35;

impl Feature for Doors {
    fn admit_received(
        &mut self,
        message: &Message,
        tails: Option<&[[u8; 12]]>,
        world: &mut World,
        now: Instant,
    ) -> Result<()> {
        self.admit(message, world, now)?;
        if let Message::Event(WorldEvent::Doors(update)) = message {
            match self.dialect {
                GameDialect::Titanium => self.records.received(update, tails),
                GameDialect::EqMac | GameDialect::Rof2 => {}
            }
        }
        Ok(())
    }

    fn observe_received(
        &mut self,
        message: &Message,
        tails: Option<&[[u8; 12]]>,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        self.observe(message, world, out)?;
        if let Message::Event(WorldEvent::Doors(update)) = message {
            match self.dialect {
                GameDialect::Titanium => self.records.received(update, tails),
                GameDialect::EqMac | GameDialect::Rof2 => {}
            }
        }
        Ok(())
    }

    fn capabilities(&self) -> Vec<crate::world::Capability> {
        use crate::world::Capability;
        vec![Capability::Doors]
    }

    fn hears(&self, message: &Message, _world: &World) -> bool {
        matches!(message, Message::Event(WorldEvent::Doors(_)))
    }

    fn admit(&mut self, message: &Message, world: &mut World, now: Instant) -> Result<()> {
        self.invalidate_records(message);
        if let Message::Event(WorldEvent::Doors(update)) = message {
            self.apply(update, now, world);
        }
        Ok(())
    }

    fn admitted(&mut self, _world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        out.log.send(ClientEvent::World(WorldEvent::Doors(
            self.table.admission(),
        )))
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(command, ClientCommand::Door(_))
    }

    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        if let ClientCommand::Door(Stamped {
            command: DoorCommand::Radii { radii, .. },
            ..
        }) = command
        {
            // The host's radius for each door model it draws: the lift
            // carry's rider reach (recording checklist 6.426).
            world.lifts.write(&OWNER).set_radii(radii);
            return Ok(());
        }
        let ClientCommand::Door(Stamped {
            command: DoorCommand::Click { door_id, .. },
            ..
        }) = command
        else {
            return Ok(());
        };
        // A click the generation cannot carry is answered as the door's
        // own refusals are.
        let clicked = self
            .click(command, world, out.wire.reaches().doors, out.now)
            .and_then(|request| request.map(|request| out.encode(&request)).transpose());
        let (error, string_id) = match clicked {
            Ok(Some(packet)) => {
                out.send(&packet)?;
                (None, None)
            }
            // Said nowhere and sent nowhere, as the program ignores it.
            Ok(None) => return Ok(()),
            Err(refused) => (Some(refused.reason().to_owned()), refused.official()),
        };
        Ok(out
            .log
            .send(ClientEvent::World(WorldEvent::DoorAnswer(Admitted {
                session_id: world.session_id(),
                event: DoorAnswer::Action {
                    door_id: *door_id,
                    error,
                    string_id,
                },
            })))?)
    }

    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        self.invalidate_records(message);
        if let Message::Event(WorldEvent::Doors(update)) = message {
            if matches!(update, DoorUpdate::Spawn(_) | DoorUpdate::RemoveAll) {
                self.changed_at = out.now;
            }
            self.apply(update, out.now, world);
        }
        Ok(())
    }

    fn connection_ended(&mut self, _world: &mut World) {
        self.records.invalidate();
    }

    fn tick(&mut self, now: Instant, _world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        for hinge in self.hinges.values_mut() {
            hinge.tick(now);
        }
        let due: Vec<u8> = self
            .return_clicks
            .iter()
            .filter(|(_, at)| **at <= now)
            .map(|(id, _)| *id)
            .collect();
        for id in due {
            self.return_clicks.remove(&id);
            out.request_or_end(&Request::ReturnDoor(id))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
