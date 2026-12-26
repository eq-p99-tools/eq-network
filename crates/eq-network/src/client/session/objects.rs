//! Items on the ground: the zone's object table, which every feature reads,
//! and pickups. A world container such as a forge is the tradeskills
//! feature's to open and close; one that opens for this player without being
//! asked for is closed again, so the server does not keep it in use.
mod clicks;

use super::{
    feature::{Feature, Handled, Out, Refused, World},
    ClientCommand, ClientEvent,
};
use anyhow::{anyhow, Result};
use eq_network_game::{
    inventory::{Inventory, InventorySlot, InventoryUpdate},
    message::Message,
    objects::{ContainerView, ObjectUpdate, Objects},
    request::Request,
    world::{Position, WorldEvent},
};
use eq_network_game::{items::ItemCommand, stamp::Stamp, stamp::Stamped};
use eq_network_game::{objects::ObjectAnswer, stamp::Admitted};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

/// What lets this feature, and no other, write its part of the shared world.
pub(super) struct Owner(());

/// This feature's token for [`super::feature::Owned::write`].
const OWNER: Owner = Owner(());

/// Where a picked-up item arrives.
const CURSOR: InventorySlot = InventorySlot(30);

/// Bounds local duplicate suppression, not the server's response time. Expiry
/// cancels the wait without retrying or deciding whether an item was delivered.
const PICKUP_WINDOW: Duration = Duration::from_secs(3);

/// Keeps the zone's object table and picks items up.
#[derive(Debug)]
pub(super) struct GroundObjects {
    results: PickupResults,
    item_container_answers: bool,
}

/// Preserve the established Titanium path while `EQMac`'s separate result and
/// cursor delivery are integrated. This is a generation interface, not a
/// server-name check in the controller.
#[derive(Debug)]
enum PickupResults {
    Existing,
    SeparateCursorDelivery,
}

/// The tests' own: the Titanium program's pickups.
#[cfg(test)]
impl Default for GroundObjects {
    fn default() -> Self {
        Self::for_generation(eq_network_game::GameDialect::Titanium)
    }
}

impl GroundObjects {
    /// The generation's pickup result ownership. Server policy chooses this
    /// when offering the feature; no `EQMac` capability is enabled by decoding.
    #[expect(
        clippy::match_same_arms,
        reason = "each RoF2 arm stays its own until a read of its program replaces it (6.489)"
    )]
    pub(super) fn for_generation(generation: eq_network_game::GameDialect) -> Self {
        Self {
            item_container_answers: match generation {
                eq_network_game::GameDialect::Titanium => true,
                eq_network_game::GameDialect::EqMac | eq_network_game::GameDialect::Rof2 => false,
            },
            results: match generation {
                eq_network_game::GameDialect::EqMac => PickupResults::SeparateCursorDelivery,
                eq_network_game::GameDialect::Titanium => PickupResults::Existing,
                // Titanium's, inferred for RoF2 (6.489).
                eq_network_game::GameDialect::Rof2 => PickupResults::Existing,
            },
        }
    }
}

impl PickupResults {
    /// Only the separately evidenced result path introduces a pending pickup.
    /// The caller supplies the successful submission time, not the UI intent's age.
    fn sent(&self, drop_id: u32, player_id: u16, now: Instant) -> Option<Pickup> {
        match self {
            Self::Existing => None,
            Self::SeparateCursorDelivery => Some(Pickup {
                drop_id,
                player_id: u32::from(player_id),
                removed: false,
                delivered: false,
                expires: now + PICKUP_WINDOW,
            }),
        }
    }
}

/// The zone's objects in this admission. Every feature reads it; only this
/// module changes it.
#[derive(Debug, Default)]
pub(super) struct ZoneObjects {
    table: Objects,
    clicks: clicks::Clicks,
    /// An ID may be placed again after removal or a model/position change.
    /// A request made before that placement must not act on its replacement.
    placed_at: BTreeMap<u32, Instant>,
    /// The click reply cannot identify a refused object, so only one pickup
    /// may be unresolved. This is not a predicted item or a move acknowledgement.
    pickup: Option<Pickup>,
    /// A cancelled request can still produce untagged refusal/cursor packets.
    /// One bit preserves that ambiguity without accumulating stale requests.
    /// Only a new admission restores unique attribution.
    ambiguous_pickup_results: bool,
}

/// Visibility and inventory arrive independently, in either order.
#[derive(Debug)]
struct Pickup {
    drop_id: u32,
    player_id: u32,
    removed: bool,
    delivered: bool,
    expires: Instant,
}

impl std::ops::Deref for ZoneObjects {
    type Target = Objects;

    fn deref(&self) -> &Objects {
        &self.table
    }
}

/// Lets another feature's tests start with objects in the zone.
#[cfg(test)]
impl From<Objects> for ZoneObjects {
    fn from(objects: Objects) -> Self {
        let mut state = Self::default();
        state.apply(&objects.admission(), Instant::now());
        state
    }
}

impl ZoneObjects {
    pub(super) fn clicked(&self, view: &ContainerView, admission: u64, now: Instant) -> bool {
        self.clicks.expected(
            view.drop_id,
            admission,
            view.player_id,
            self.placement(view.drop_id),
            now,
        )
    }
    pub(super) fn click_revision(&self, id: u32) -> Option<u64> {
        self.clicks.revision(id)
    }
    pub(super) fn rearm_click(&mut self, id: u32, revision: u64) {
        self.clicks.rearm(id, revision);
    }
    pub(super) fn consume_click(&mut self, id: u32) {
        self.clicks.consume(id);
    }
    pub(super) fn retire_other_clicks(&mut self, id: u32) {
        self.clicks.retire_except(Some(id));
    }
    pub(super) fn retire_clicks(&mut self) {
        self.clicks.retire_all();
    }

    pub(super) fn retire_click(&mut self, id: u32) {
        self.clicks.retire(id);
    }

    /// Records placements alongside the table through this module's one owner.
    fn apply(&mut self, update: &ObjectUpdate, now: Instant) {
        match update {
            ObjectUpdate::Snapshot(objects) => {
                self.clicks.retire_all();
                self.placed_at = objects.iter().map(|object| (object.drop_id, now)).collect();
            }
            ObjectUpdate::Spawn(object) => {
                self.clicks.retire(object.drop_id);
                self.placed_at.insert(object.drop_id, now);
            }
            ObjectUpdate::Remove { drop_id, .. } => {
                self.clicks.retire(*drop_id);
                self.placed_at.remove(drop_id);
            }
            ObjectUpdate::Kept { .. }
            | ObjectUpdate::Container(_)
            | ObjectUpdate::Closed { .. } => (),
        }
        self.table.apply(update);
    }

    /// A host request names the current placement, not an earlier use of its ID.
    fn check_current(&self, drop_id: u32, created: Instant) -> Result<(), Refused> {
        Refused::unless(self.pickup.is_none(), "wait for the ground pickup result")?;
        let placed = self.placement(drop_id).ok_or("that is no longer there")?;
        Refused::unless(created >= placed, "stale ground object request")?;
        Ok(())
    }

    pub(super) fn placement(&self, drop_id: u32) -> Option<Instant> {
        self.placed_at.get(&drop_id).copied()
    }

    /// Cancels duplicate suppression, without acknowledging or granting an item.
    fn cancel_pickup(&mut self) {
        if self.pickup.take().is_some() {
            self.ambiguous_pickup_results = true;
        }
    }

    /// Records matching result facts while attribution is unique. After a
    /// cancellation, an old refusal or cursor packet cannot settle a new click.
    /// The inventory owner alone applies authoritative item updates.
    fn pickup_news(&mut self, event: &WorldEvent) {
        if matches!(
            event,
            WorldEvent::Inventory(InventoryUpdate::Cursor(_) | InventoryUpdate::Snapshot(_))
                | WorldEvent::Objects(ObjectUpdate::Kept { .. })
        ) {
            self.clicks.retire_pending();
        }
        if matches!(event, WorldEvent::Inventory(InventoryUpdate::Snapshot(_))) {
            self.cancel_pickup();
            return;
        }
        let Some(pickup) = &mut self.pickup else {
            return;
        };
        match event {
            WorldEvent::Objects(ObjectUpdate::Kept { player_id })
                if *player_id == pickup.player_id && !self.ambiguous_pickup_results =>
            {
                self.pickup = None;
                return;
            }
            WorldEvent::Objects(ObjectUpdate::Remove { drop_id, taken_by })
                if *drop_id == pickup.drop_id =>
            {
                // A placement can reuse a cancelled request's ID. Without a
                // request tag even a named removal may belong to that old use.
                if self.ambiguous_pickup_results {
                    return;
                }
                if *taken_by != Some(pickup.player_id) {
                    // This cancels our wait, not the server request. Keep its
                    // attribution ambiguity separate from the next pickup.
                    self.cancel_pickup();
                    return;
                }
                pickup.removed = true;
            }
            WorldEvent::Inventory(InventoryUpdate::Cursor(items))
                if items.iter().any(|item| item.slot == CURSOR) =>
            {
                pickup.delivered = true;
            }
            _ => (),
        }
        if !self.ambiguous_pickup_results && pickup.removed && pickup.delivered {
            self.pickup = None;
        }
    }
}

impl Feature for GroundObjects {
    fn capabilities(&self) -> Vec<crate::world::Capability> {
        use crate::world::Capability;
        vec![Capability::GroundItems]
    }

    fn hears(&self, message: &Message, _world: &World) -> bool {
        matches!(message, Message::Event(WorldEvent::Objects(_)))
    }

    fn admit(&mut self, message: &Message, world: &mut World, now: Instant) -> Result<()> {
        if let Message::Event(WorldEvent::Objects(update)) = message {
            world.objects.write(&OWNER).apply(update, now);
        }
        Ok(())
    }

    fn admitted(&mut self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        out.log.send(ClientEvent::World(WorldEvent::Objects(
            world.objects.admission(),
        )))
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(
            command,
            ClientCommand::Item(Stamped {
                command: ItemCommand::PickUp { .. },
                ..
            })
        )
    }

    /// Only further pickups wait; unrelated inventory actions keep their owners.
    fn holds(&self, world: &World, _now: Instant) -> Vec<(super::actions::Resource, &'static str)> {
        world
            .objects
            .pickup
            .as_ref()
            .map(|_| {
                (
                    super::actions::Resource::GroundPickup,
                    "Wait for the ground pickup result",
                )
            })
            .into_iter()
            .collect()
    }

    /// A silent server cannot leave a local request waiting for the whole zone.
    /// Cancelling sends nothing and preserves ambiguity about any later reply.
    fn tick(&mut self, now: Instant, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        if world
            .objects
            .pickup
            .as_ref()
            .is_some_and(|pickup| now >= pickup.expires)
        {
            world.objects.write(&OWNER).cancel_pickup();
            out.log
                .diagnostic("Ground pickup wait ended; its result is still unknown".into())?;
        }
        Ok(())
    }

    /// Picks up an item from the ground.
    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        let ClientCommand::Item(Stamped {
            stamp: Stamp { created, .. },
            command: ItemCommand::PickUp { drop_id, .. },
        }) = command
        else {
            return Ok(());
        };
        let checked = world
            .objects
            .check_current(*drop_id, *created)
            .and_then(|()| {
                pickup(
                    &world.objects,
                    *drop_id,
                    world.player_at(),
                    &world.inventory,
                    out.wire.reaches().objects,
                )
            });
        let error = match checked {
            Ok(request) => {
                let (player_id, _) = world
                    .player_at()
                    .ok_or_else(|| anyhow!("player is unavailable"))?;
                out.request(&request)?;
                if self.item_container_answers {
                    if let Some(placement) = world.objects.placement(*drop_id) {
                        let admission = world.session_id();
                        let idle = world.container.idle();
                        world
                            .objects
                            .write(&OWNER)
                            .clicks
                            .record(*drop_id, admission, player_id, placement, out.now, idle);
                    }
                }
                world.objects.write(&OWNER).pickup =
                    self.results.sent(*drop_id, player_id, out.now);
                None
            }
            Err(refused) => Some(refused.reason().to_owned()),
        };
        Ok(out
            .log
            .send(ClientEvent::World(WorldEvent::ObjectAnswer(Admitted {
                session_id: world.session_id(),
                event: ObjectAnswer::Action {
                    drop_id: *drop_id,
                    error,
                },
            })))?)
    }

    /// Records a server update, and closes a container that opened for this
    /// player unasked, so the server does not keep it in use.
    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let Message::Event(event) = message else {
            return Ok(());
        };
        if world.owns_death(event) {
            world.objects.write(&OWNER).clicks.retire_all();
        }
        world.objects.write(&OWNER).pickup_news(event);
        let WorldEvent::Objects(update) = event else {
            return Ok(());
        };
        world.objects.write(&OWNER).apply(update, out.now);
        let ObjectUpdate::Container(view) = update else {
            return Ok(());
        };
        if !world.is_player(view.player_id) {
            world.objects.write(&OWNER).clicks.retire(view.drop_id);
        }
        if view.open
            && world.is_player(view.player_id)
            && !(world.container.idle() && world.objects.clicked(view, world.session_id(), out.now))
            && !world.container.expects(view.drop_id)
            && !world.container.represents(view)
        {
            out.request_or_end(&close_request(view))?;
            out.log.diagnostic(format!(
                "Closed world container {}, which opened unasked",
                view.drop_id
            ))?;
        }
        Ok(())
    }
}

/// `OP_ClickObjectAction` closing a container: its own record, repeated.
pub(super) fn close_request(view: &ContainerView) -> Request {
    Request::CloseContainer {
        drop_id: view.drop_id,
        object_type: view.object_type,
        icon: view.icon,
        name: view.name.clone(),
    }
}

/// Checks a pickup against the cursor and the reach. The item arrives on the
/// cursor, so the current projection must be empty. Unrelated move uncertainty
/// does not hold another action; the inventory owner retains that uncertainty.
fn pickup(
    objects: &Objects,
    drop_id: u32,
    player: Option<(u16, Position)>,
    inventory: &Inventory,
    reach: eq_network_game::reach::Reach,
) -> Result<Request, Refused> {
    Refused::unless(
        inventory.received() && !inventory.stale(),
        "the inventory is not loaded",
    )?;
    Refused::unless(
        !inventory.items().contains_key(&CURSOR),
        "put down the item on your cursor first",
    )?;
    let (spawn_id, position) = player.ok_or("player is unavailable")?;
    objects
        .check_pickup(drop_id, spawn_id, position, reach)
        .map_err(Refused::by_rule)?;
    Ok(Request::PickUp(drop_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use eq_network_game::{
        inventory::{InventoryItem, InventoryUpdate},
        objects::GroundObject,
    };

    fn table() -> Objects {
        let mut world = World::new(5);
        let spawn = WorldEvent::Objects(ObjectUpdate::Spawn(GroundObject {
            drop_id: 71,
            model: "IT63_ACTORDEF".into(),
            position: Position::default(),
            object_type: 0,
        }));
        GroundObjects::default()
            .admit(&Message::Event(spawn), &mut world, Instant::now())
            .unwrap();
        std::mem::take(&mut world.objects.table)
    }

    fn item(slot: InventorySlot) -> InventoryItem {
        InventoryItem {
            activation: eq_network_game::inventory::ItemActivation::default(),
            scroll_spell: None,
            book: None,
            rules: eq_network_game::inventory::ItemPlacement::default(),
            slot,
            stack_count: None,
            charges: 0,
            bag_slots: 0,
            augments: Default::default(),
            details: eq_network_game::items::ItemDetails {
                base_held_model: None,
                equipment: None,
                bonuses: None,
                id: 42,
                name: "Synthetic item".into(),
                lore: String::new(),
                weight_tenths: 0,
                slots: 0,
                classes: 0,
                races: 0,
                flags: vec![],
                stats: vec![],
                price: None,
                icon: None,
            },
        }
    }

    fn loaded(cursor: bool) -> Inventory {
        let mut inventory = Inventory::default();
        let items = if cursor {
            vec![item(CURSOR)]
        } else {
            Vec::new()
        };
        inventory.apply(InventoryUpdate::Snapshot(items));
        inventory
    }

    const REACH: eq_network_game::reach::Reach = eq_network_game::reach::TITANIUM.objects;

    #[test]
    fn pickups_need_a_loaded_inventory_and_an_empty_cursor() {
        let objects = table();
        let player = Some((9, Position::default()));
        assert_eq!(
            pickup(&objects, 71, player, &loaded(false), REACH).unwrap(),
            Request::PickUp(71)
        );
        let error = |player, inventory: &Inventory| {
            pickup(&objects, 71, player, inventory, REACH)
                .unwrap_err()
                .reason()
                .to_owned()
        };
        assert_eq!(
            error(player, &loaded(true)),
            "put down the item on your cursor first"
        );
        assert_eq!(
            error(player, &Inventory::default()),
            "the inventory is not loaded"
        );
        assert_eq!(error(None, &loaded(false)), "player is unavailable");
    }

    #[test]
    fn a_predicted_empty_cursor_does_not_hold_pickups_back() {
        let objects = table();
        let mut inventory = loaded(false);
        inventory.apply(InventoryUpdate::Prediction(vec![item(InventorySlot(23))]));
        assert_eq!(
            pickup(
                &objects,
                71,
                Some((9, Position::default())),
                &inventory,
                REACH
            )
            .unwrap(),
            Request::PickUp(71)
        );
    }

    #[test]
    fn provisional_answers_are_titanium_only_and_keep_existing_pickup_waits() {
        use eq_network_game::GameDialect;
        let now = Instant::now();
        for (generation, provisional, pending) in [
            (GameDialect::Titanium, true, false),
            (GameDialect::EqMac, false, true),
            (GameDialect::Rof2, false, false),
        ] {
            let ground = GroundObjects::for_generation(generation);
            assert_eq!(ground.item_container_answers, provisional);
            assert_eq!(ground.results.sent(71, 7, now).is_some(), pending);
        }
    }
}

#[cfg(test)]
#[path = "objects/eqmac_tests.rs"]
mod eqmac_tests;
