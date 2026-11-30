//! Tradeskill combines, and the world containers they happen in. The player
//! opens a world container such as a forge within reach, and closes it,
//! when the server puts what it still holds back in the inventory. The
//! session sends a combine for a tradeskill container carried in a pack
//! slot, or for the world container open for the player, and holds the
//! inventory through the server's reset. After a station reset, only the
//! station and cursor wait for any following clear.
//! Independent inventory updates supply consumption and any product. As the
//! official client does, it refuses a combine while the cursor holds an
//! item or coins, and names the official client's own words for that.
//! On TAKP and Quarm a close leaves the container's items in it, and the
//! server's empty answer ends the use (6.598).
use super::{
    actions::{self, Resource},
    feature::{Feature, Out, World},
    inventory,
    objects::close_request,
    ClientCommand, ClientEvent,
};
use anyhow::{anyhow, ensure, Result};
use eq_network_game::tradeskills::CombineAnswer;
use eq_network_game::{
    inventory::{InventoryMove, InventorySlot, InventoryUpdate, MoveQuantity},
    message::Message,
    objects::{ContainerView, ObjectUpdate},
    request::Request,
    tradeskills::{self, CombineUpdate, HANDS_FULL, WORLD_CONTAINER},
    world::WorldEvent,
};
use eq_network_game::{objects::ObjectAnswer, stamp::Admitted};
use eq_network_game::{stamp::Stamp, stamp::Stamped, tradeskills::ContainerCommand};
use std::time::{Duration, Instant};

/// What lets this feature, and no other, write its part of the shared world.
pub(super) struct Owner(());

/// This feature's token for [`super::feature::Owned::write`].
const OWNER: Owner = Owner(());

const OPEN_WINDOW: Duration = Duration::from_secs(8);

/// How long a combine on TAKP or Quarm waits for the server's reset before
/// the session lets the player combine again. Both servers refuse some
/// combines with a line and no reset: alchemy outside a shaman's level,
/// tinkering for anyone but a gnome, poison for anyone but a rogue, and
/// Quarm's out-of-era product. The wait ends by time alone, never by the
/// line's words (6.598 C3); whether the `EQMac` program waits at all is
/// unread (row 6.598c).
const EQMAC_COMBINE_WINDOW: Duration = Duration::from_secs(10);

/// The world container the player asked to open, or has open. Every
/// feature reads it; only this module changes it.
#[derive(Debug, Default)]
pub(super) struct OpenContainer(Option<Container>);

/// Where the player's world container stands.
#[derive(Clone, Debug)]
enum Container {
    /// Asked to open; the server has not answered.
    Asked {
        drop_id: u32,
        actor: u16,
        placement: Instant,
        submitted: Instant,
        retired: bool,
    },
    /// Open for the player.
    Open {
        view: ContainerView,
        placement: Instant,
        received: Instant,
        scope: Scope,
    },
    /// The close was sent. Its station-only inventory stream is retiring.
    Closing {
        view: ContainerView,
        /// Whether this retires a station the client was allowed to use.
        owned: bool,
        /// A full clear arrived, but it may have belonged to a combine.
        cleared: bool,
    },
    /// The untagged station inventory stream can no longer be attributed.
    Blocked,
}

impl OpenContainer {
    /// Whether a world container is open for the player.
    pub(super) const fn is_open(&self) -> bool {
        matches!(self.0, Some(Container::Open { .. }))
    }

    /// Whether no world container is asked for, open, closing or blocked.
    #[cfg(test)]
    pub(super) const fn idle(&self) -> bool {
        self.0.is_none()
    }

    /// Whether the player asked to open this container and waits for it.
    pub(super) const fn expects(&self, drop_id: u32) -> bool {
        matches!(self.0, Some(Container::Asked { drop_id: asked, .. }) if asked == drop_id)
    }

    pub(super) fn represents(&self, view: &ContainerView) -> bool {
        match &self.0 {
            Some(
                Container::Open { view: current, .. } | Container::Closing { view: current, .. },
            ) => current == view,
            Some(Container::Blocked) => true,
            _ => false,
        }
    }

    pub(super) fn opened(&self, view: &ContainerView) -> bool {
        matches!(&self.0, Some(Container::Open { view: opened, .. }) if opened == view)
    }

    fn may_close(&self, drop_id: u32, created: Instant) -> bool {
        match &self.0 {
            Some(Container::Open { view, received, .. }) => {
                view.drop_id == drop_id && created >= *received
            }
            Some(Container::Asked {
                drop_id: asked,
                submitted,
                ..
            }) => *asked == drop_id && created >= *submitted,
            _ => false,
        }
    }

    fn closing(view: &ContainerView, owned: bool) -> Container {
        Container::Closing {
            view: view.clone(),
            owned,
            cleared: false,
        }
    }

    pub(super) fn check_action(
        &self,
        world: &World,
        created: Instant,
        reach: eq_network_game::reach::Reach,
    ) -> Result<()> {
        let Some(Container::Open {
            view,
            placement,
            received,
            ..
        }) = &self.0
        else {
            return Err(anyhow!("No world container is open"));
        };
        let (actor, position) = world
            .player_at()
            .ok_or_else(|| anyhow!("Player is unavailable"))?;
        ensure!(
            world.is_player(actor) && u32::from(actor) == view.player_id,
            "The container actor changed"
        );
        ensure!(
            created >= *received && world.objects.placement(view.drop_id) == Some(*placement),
            "The world container changed"
        );
        ensure!(
            world.body.stop_pending() != Some(true),
            "Stop moving to use the world container"
        );
        let object = world
            .objects
            .entries()
            .get(&view.drop_id)
            .ok_or_else(|| anyhow!("That container is no longer there"))?;
        ensure!(
            reach.admits(position, object.position),
            "Too far away to use that container"
        );
        Ok(())
    }

    pub(super) fn check_move(
        &self,
        request: &InventoryMove,
        created: Instant,
        world: &World,
        reach: eq_network_game::reach::Reach,
    ) -> Result<()> {
        self.check_action(world, created, reach)?;
        if !matches!(
            self.0,
            Some(Container::Open {
                scope: Scope::Forge,
                ..
            })
        ) {
            return Ok(());
        }
        if request.to.is_world() {
            ensure!(
                request.from == InventorySlot::CURSOR
                    && request.quantity == MoveQuantity::Whole
                    && !world.inventory.items().contains_key(&request.to)
                    && world
                        .inventory
                        .items()
                        .get(&request.from)
                        .is_some_and(|item| {
                            item.bag_slots == 0 && item.stack_count.is_none_or(|count| count == 1)
                        }),
                "Put one whole item from the cursor into an empty forge slot; stacking and swaps are outside this workflow"
            );
        } else {
            // Titanium (0x51a9a8) places whole items using the visible cursor
            // and station slots before sending. The projection supplies the
            // ordinary move prerequisite, not a received item record.
            ensure!(
                world.inventory.projected_cursor_empty()
                    && world.coins.cursor.is_empty()
                    && world.exchange.is_none(),
                "Empty the cursor before withdrawing from the forge"
            );
            if request.from.is_world() {
                ensure!(
                    request.to == InventorySlot::CURSOR
                        && request.quantity == MoveQuantity::Whole
                        && !world.inventory.items().contains_key(&InventorySlot::CURSOR),
                    "Withdraw one whole forge item to an empty cursor; swaps are outside this workflow"
                );
            }
        }
        Ok(())
    }
}

/// Combines in the player's tradeskill containers, and opens and closes
/// world containers.
#[derive(Default)]
pub(super) struct Tradeskills {
    /// The container whose combine waits for the server's answer.
    combining: Option<InventorySlot>,
    /// When the open container's reach was last checked.
    reach_checked: Option<Instant>,
    scope: Scope,
    inventory_changed: Option<Instant>,
    /// A world combine may emit an untagged full clear after its reset.
    station_clear_pending: bool,
    /// TAKP and Quarm (6.598): the clear comes before the reset, a close
    /// leaves the container's items in it, and a combine's wait is bounded.
    eqmac: bool,
    /// When the waiting combine was sent.
    combined_at: Option<Instant>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Scope {
    #[default]
    All,
    Forge,
}

impl Tradeskills {
    fn check_station_combine(
        &self,
        world: &World,
        created: Instant,
        reach: eq_network_game::reach::Reach,
    ) -> Result<()> {
        world.container.check_action(world, created, reach)?;
        ensure!(
            self.combining.is_none()
                && !self.station_clear_pending
                && self
                    .inventory_changed
                    .is_none_or(|changed| created >= changed),
            "Wait for the current world container and inventory."
        );
        ensure!(
            world.inventory.received() && !world.inventory.stale(),
            "The world container inventory is unavailable."
        );
        if self.scope == Scope::Forge {
            station_ingredients(&world.inventory).map_err(|reason| anyhow!(reason))?;
        }
        Ok(())
    }

    /// TAKP's and Quarm's combines and world containers (6.598).
    pub(super) fn eqmac() -> Self {
        Self {
            eqmac: true,
            ..Self::default()
        }
    }

    /// The server no longer counts the player as the user of a world
    /// container: TAKP's and Quarm's empty answer to a close. What the
    /// container held stays in it, so its places leave the player's view.
    fn released(&mut self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        match &world.container.0 {
            // A late answer to an earlier close cannot end a newer open.
            Some(Container::Asked { .. }) | None => return Ok(()),
            Some(Container::Open { view, .. }) => {
                world.happened(Message::Event(WorldEvent::Objects(ObjectUpdate::Closed {
                    drop_id: view.drop_id,
                })));
            }
            Some(Container::Closing { .. } | Container::Blocked) => (),
        }
        world.container.write(&OWNER).0 = None;
        self.station_clear_pending = false;
        if world.inventory.items().keys().any(|slot| slot.is_world())
            || world.inventory.station_moves_unconfirmed()
        {
            inventory::change(InventoryUpdate::WorldDetached, world, out)?;
        }
        Ok(())
    }

    /// Native carried combines and an ordinary forge opened by the server.
    pub(super) fn forge() -> Self {
        Self {
            scope: Scope::Forge,
            ..Self::default()
        }
    }

    fn carried_refusal(
        &self,
        container: InventorySlot,
        created: Instant,
        world: &World,
    ) -> Option<tradeskills::CarriedRefusal> {
        let local = |reason| tradeskills::CarriedRefusal {
            reason,
            string_id: None,
        };
        if self.combining.is_some() {
            return Some(local("Wait for the combine response"));
        }
        if self
            .inventory_changed
            .is_some_and(|changed| created < changed)
        {
            return Some(local(
                "The inventory changed since that combine was requested",
            ));
        }
        let Some(player) = world
            .player
            .as_ref()
            .filter(|_| world.player_at().is_some())
        else {
            return Some(local("The player is unavailable"));
        };
        tradeskills::check_carried(
            &world.inventory,
            container,
            player.race,
            player.class,
            !world.coins.cursor.is_empty(),
        )
        .err()
    }

    fn container_reply(
        &mut self,
        view: &ContainerView,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if !world.container.expects(view.drop_id) {
            if view.open && !world.container.represents(view) {
                // GroundObjects closed this unasked open. Preserve its
                // retirement stream or discard ambiguous station-only data.
                if world.container.0.is_none() {
                    world.container.write(&OWNER).0 = Some(OpenContainer::closing(view, false));
                } else {
                    self.block_station(world, out)?;
                }
            }
            return Ok(());
        }
        let Some(Container::Asked {
            actor,
            placement,
            submitted,
            retired,
            ..
        }) = world.container.write(&OWNER).0.take()
        else {
            return Ok(());
        };
        if !view.open {
            return Ok(());
        }
        let same_placement = world.objects.placement(view.drop_id) == Some(placement);
        let current = !retired
            && Instant::now().saturating_duration_since(submitted) < OPEN_WINDOW
            && view.player_id == u32::from(actor)
            && same_placement
            && world
                .objects
                .entries()
                .get(&view.drop_id)
                .is_some_and(|object| {
                    if self.scope == Scope::Forge {
                        object.is_forge_candidate()
                            && view.object_type == u32::from(tradeskills::FORGE)
                    } else {
                        object.object_type == view.object_type
                    }
                });
        if current {
            world.container.write(&OWNER).0 = Some(Container::Open {
                view: view.clone(),
                placement,
                received: Instant::now(),
                scope: self.scope,
            });
        } else {
            if same_placement {
                out.request(&close_request(view))?;
                world.container.write(&OWNER).0 = Some(OpenContainer::closing(view, false));
            } else {
                self.block_station(world, out)?;
            }
            world.happened(Message::Event(WorldEvent::Objects(ObjectUpdate::Closed {
                drop_id: view.drop_id,
            })));
            if !retired {
                out.log
                    .send(ClientEvent::World(WorldEvent::ObjectAnswer(Admitted {
                        session_id: world.session_id(),
                        event: ObjectAnswer::Action {
                            drop_id: view.drop_id,
                            error: Some(
                                "The server reply did not open the requested station".into(),
                            ),
                        },
                    })))?;
            }
        }
        Ok(())
    }

    fn block_station(&mut self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        if let Some(Container::Open { view, .. }) =
            world.container.write(&OWNER).0.replace(Container::Blocked)
        {
            world.happened(Message::Event(WorldEvent::Objects(ObjectUpdate::Closed {
                drop_id: view.drop_id,
            })));
        }
        self.station_clear_pending = false;
        if world.inventory.items().keys().any(|slot| slot.is_world())
            || world.inventory.station_moves_unconfirmed()
        {
            inventory::change(InventoryUpdate::WorldDetached, world, out)?;
        }
        Ok(())
    }
}

impl Feature for Tradeskills {
    fn capabilities(&self) -> Vec<crate::world::Capability> {
        use crate::world::Capability;
        vec![Capability::Tradeskills, Capability::WorldContainers]
    }

    fn holds(&self, world: &World, _now: Instant) -> Vec<(Resource, &'static str)> {
        if (self.station_clear_pending || self.combining == Some(WORLD_CONTAINER))
            && (self.combining.is_none() || !world.container.is_open())
        {
            // EQEmu HandleCombine can reset without clearing the ingredients
            // (e.g. insufficient skill). A possible clear holds its own
            // station and cursor; it cannot hold unrelated carried slots.
            vec![(
                Resource::CursorAndStation,
                "Wait for the station and cursor updates",
            )]
        } else if self.combining.is_some()
            || (self.station_clear_pending
                && !matches!(world.container.0, Some(Container::Blocked)))
        {
            vec![(Resource::Inventory, "Wait for the combine to finish")]
        } else {
            Vec::new()
        }
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(command, ClientCommand::Container(_))
    }

    fn handle(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let (session_id, container, created) = match *command {
            ClientCommand::Container(Stamped {
                stamp:
                    Stamp {
                        session_id,
                        created,
                    },
                command: ContainerCommand::Combine { container },
            }) => (session_id, container, created),
            ClientCommand::Container(Stamped {
                stamp: Stamp { created, .. },
                command: ContainerCommand::Open { drop_id, .. },
            }) => {
                let ordered_reopen = self.scope == Scope::All && self.combining.is_none();
                return open(
                    drop_id,
                    created,
                    self.scope == Scope::Forge,
                    ordered_reopen,
                    world,
                    out,
                );
            }
            ClientCommand::Container(Stamped {
                stamp: Stamp { created, .. },
                command: ContainerCommand::Close { drop_id, .. },
            }) if world.container.may_close(drop_id, created) => return close(world, out),
            ClientCommand::Container(Stamped {
                command: ContainerCommand::Close { .. },
                ..
            }) => {
                return actions::refuse(command, "That container is no longer open", out.log);
            }
            _ => return Ok(()),
        };
        if world.inventory.bandage_stock_uncertain(container) {
            return actions::refuse(
                command,
                "Wait for current stock in the affected bandage slot",
                out.log,
            );
        }
        if self.scope == Scope::Forge && container != WORLD_CONTAINER {
            if let Some(refusal) = self.carried_refusal(container, created, world) {
                return out
                    .log
                    .send(ClientEvent::World(WorldEvent::CombineAnswer(Admitted {
                        session_id,
                        event: CombineAnswer::Refused {
                            reason: refusal.reason.into(),
                            string_id: refusal.string_id,
                        },
                    })));
            }
        }
        if container == WORLD_CONTAINER {
            if let Err(error) =
                self.check_station_combine(world, created, out.wire.reaches().objects)
            {
                return actions::refuse(command, &error.to_string(), out.log);
            }
        } else if !world
            .inventory
            .items()
            .get(&container)
            .is_some_and(tradeskills::can_combine_in)
        {
            return actions::refuse(command, "That is not a tradeskill container.", out.log);
        }
        if world.inventory.items().contains_key(&InventorySlot::CURSOR)
            || !world.coins.cursor.is_empty()
        {
            let reason = "Your cursor must be empty to combine.";
            out.log
                .send(ClientEvent::World(WorldEvent::CombineAnswer(Admitted {
                    session_id,
                    event: CombineAnswer::Refused {
                        reason: reason.into(),
                        string_id: Some(HANDS_FULL),
                    },
                })))?;
            return out.log.diagnostic(reason.into());
        }
        out.request(&Request::Combine(container))?;
        self.combining = Some(container);
        self.combined_at = Some(Instant::now());
        if container == WORLD_CONTAINER {
            self.station_clear_pending = true;
        }
        out.log.send(ClientEvent::World(WorldEvent::Combine(
            CombineUpdate::Started(container),
        )))
    }

    /// Checks whether an open world container has moved out of reach.
    fn tick(&mut self, now: Instant, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        if let Some(Container::Asked {
            drop_id,
            submitted,
            retired,
            ..
        }) = &mut world.container.write(&OWNER).0
        {
            if !*retired && now.saturating_duration_since(*submitted) >= OPEN_WINDOW {
                *retired = true;
                let drop_id = *drop_id;
                world.happened(Message::Event(WorldEvent::Objects(ObjectUpdate::Closed {
                    drop_id,
                })));
                out.log
                    .send(ClientEvent::World(WorldEvent::ObjectAnswer(Admitted {
                        session_id: world.session_id(),
                        event: ObjectAnswer::Action {
                            drop_id,
                            error: Some(
                                "No station open received. Re-enter the zone if the wait persists"
                                    .into(),
                            ),
                        },
                    })))?;
            }
        }
        if self.eqmac
            && self.combining.is_some()
            && self
                .combined_at
                .is_some_and(|at| now.saturating_duration_since(at) >= EQMAC_COMBINE_WINDOW)
        {
            // A refusal with a line and no reset: nothing was cleared.
            self.combining = None;
            self.combined_at = None;
            self.station_clear_pending = false;
            out.log
                .diagnostic("No combine answer came; combining is allowed again".into())?;
        }
        let reach = out.wire.reaches().containers;
        keep_in_reach((&mut self.reach_checked, reach), now, world, out)
    }

    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        self.admit(message, world)?;
        match message {
            Message::Event(WorldEvent::Combine(CombineUpdate::Answered)) => {
                self.combining = None;
                self.combined_at = None;
                if self.eqmac {
                    // Both Mac servers send `OP_ClearObject` before the
                    // reset, so no clear follows it.
                    self.station_clear_pending = false;
                }
            }
            Message::ContainerReleased if self.eqmac => self.released(world, out)?,
            Message::Event(WorldEvent::Death(death))
                if self.eqmac && world.is_player(death.spawn_id) && world.container.is_open() =>
            {
                // Neither Mac server closes a dead player's container until
                // they leave the zone; the session closes it as it does out
                // of reach (row 6.598d).
                if let Some(Container::Open { view, .. }) = &world.container.0 {
                    let drop_id = view.drop_id;
                    close(world, out)?;
                    out.log.send(ClientEvent::World(WorldEvent::Objects(
                        ObjectUpdate::Closed { drop_id },
                    )))?;
                }
            }
            Message::TradeskillNoRecipe if self.combining == Some(WORLD_CONTAINER) => {
                self.station_clear_pending = false;
            }
            Message::Event(WorldEvent::Inventory(InventoryUpdate::WorldEmptied)) => {
                let may_be_combine_clear = std::mem::take(&mut self.station_clear_pending);
                if let Some(Container::Closing { owned, cleared, .. }) =
                    &mut world.container.write(&OWNER).0
                {
                    if *owned && may_be_combine_clear {
                        // With a reset-only failure this can be the close's only
                        // clear. EQEmu's next matching reply can fence the old
                        // stream after the reset.
                        *cleared = true;
                    } else {
                        world.container.write(&OWNER).0 = None;
                    }
                }
            }
            Message::Event(WorldEvent::Objects(ObjectUpdate::Container(view)))
                if world.is_player(view.player_id) =>
            {
                self.container_reply(view, world, out)?;
            }
            Message::Event(WorldEvent::Objects(
                ObjectUpdate::Snapshot(_) | ObjectUpdate::Spawn(_) | ObjectUpdate::Remove { .. },
            )) => {
                if let Some(Container::Open {
                    view, placement, ..
                }) = &world.container.0
                {
                    if world.objects.placement(view.drop_id) != Some(*placement) {
                        self.block_station(world, out)?;
                    }
                }
            }
            _ => (),
        }
        Ok(())
    }

    fn explain(&mut self, message: &mut Message, world: &World) {
        let Message::Event(WorldEvent::Inventory(update)) = message else {
            return;
        };
        let withheld = match update {
            InventoryUpdate::WorldEmptied => !matches!(
                world.container.0,
                Some(Container::Open { .. } | Container::Closing { .. })
            ),
            InventoryUpdate::Set(items) => {
                !world.container.is_open() && items.first().is_some_and(|root| root.slot.is_world())
            }
            InventoryUpdate::Remove(slot) => !world.container.is_open() && slot.is_world(),
            _ => false,
        };
        if withheld {
            *message = Message::Withheld;
        }
    }

    fn admit(&mut self, message: &Message, _world: &mut World) -> Result<()> {
        if matches!(
            message,
            Message::Event(
                WorldEvent::Inventory(_) | WorldEvent::Coins(_) | WorldEvent::CoinsElsewhere { .. }
            )
        ) {
            self.inventory_changed = Some(Instant::now());
        }
        Ok(())
    }
}

/// Opens a world container within reach, unless one is open or asked for
/// already; the host hears how the request went as it does for a pickup,
/// and the server's answer as a container update.
fn open(
    drop_id: u32,
    created: Instant,
    forge_only: bool,
    ordered_reopen: bool,
    world: &mut World,
    out: &mut Out<'_, '_>,
) -> Result<()> {
    // EQEmu queues close returns and the final clear before handling a later
    // click, and queues the new open reply before its contents. While waiting
    // for that reply, all untagged station records are still fenced.
    let blocked = world.container.0.as_ref().filter(|container| {
        !ordered_reopen
            || !matches!(
                container,
                Container::Closing {
                    owned: true,
                    cleared: true,
                    ..
                }
            )
    });
    let checked = if let Some(container) = blocked {
        let reason = match container {
            Container::Asked { .. } => "wait for the previous station open result",
            Container::Open { .. } => "close the container you are using first",
            Container::Closing { .. } => "wait for the previous station to clear",
            Container::Blocked => "the station changed. Re-enter the zone before opening a station",
        };
        Err(anyhow!(reason))
    } else {
        world
            .player_at()
            .ok_or_else(|| anyhow!("player is unavailable"))
            .and_then(|(spawn_id, position)| {
                let placement = world
                    .objects
                    .placement(drop_id)
                    .ok_or_else(|| anyhow!("that is no longer there"))?;
                ensure!(created >= placement, "stale world container request");
                ensure!(
                    world.body.stop_pending() != Some(true),
                    "stop moving to open the world container"
                );
                ensure!(
                    world.inventory.items().keys().all(|slot| !slot.is_world()),
                    "wait for the previous container contents to update"
                );
                if forge_only {
                    let object = world
                        .objects
                        .entries()
                        .get(&drop_id)
                        .ok_or_else(|| anyhow!("that is no longer there"))?;
                    ensure!(
                        object.is_forge_candidate(),
                        "only an ordinary forge is available"
                    );
                    ensure!(
                        spawn_id != 0 && world.is_player(spawn_id),
                        "player is unavailable"
                    );
                    ensure!(
                        out.wire.reaches().objects.admits(position, object.position),
                        "too far away to use that"
                    );
                    ensure!(
                        world.inventory.projected_cursor_empty()
                            && !world.inventory.predicted()
                            && world.coins.cursor.is_empty()
                            && world.exchange.is_none(),
                        "a forge click needs an empty cursor and no pending inventory moves"
                    );
                } else {
                    world.objects.check_open(
                        drop_id,
                        spawn_id,
                        position,
                        out.wire.reaches().objects,
                    )?;
                }
                Ok((spawn_id, placement))
            })
    };
    let error = match checked {
        Ok((actor, placement)) => {
            out.request(&Request::OpenContainer(drop_id))?;
            world.container.write(&OWNER).0 = Some(Container::Asked {
                drop_id,
                actor,
                placement,
                submitted: Instant::now(),
                retired: false,
            });
            None
        }
        Err(error) => Some(error.to_string()),
    };
    out.log
        .send(ClientEvent::World(WorldEvent::ObjectAnswer(Admitted {
            session_id: world.session_id(),
            event: ObjectAnswer::Action { drop_id, error },
        })))
}

fn station_ingredients(
    inventory: &eq_network_game::inventory::Inventory,
) -> Result<(), &'static str> {
    let mut items = inventory
        .items()
        .values()
        .filter(|item| item.slot.is_world())
        .peekable();
    if items.peek().is_none() {
        return Err("Place the ingredients in the world container first.");
    }
    if items.any(|item| item.stack_count.is_some_and(|count| count != 1)) {
        return Err("Place one unit of each ingredient in its own slot.");
    }
    Ok(())
}

/// Closes the world container open for the player once they are out of the
/// generation's reach of it, checked as often as its program checks
/// ([`eq_network_game::reach::CONTAINER_CHECK`]), and tells the host.
fn keep_in_reach(
    (checked, reach): (&mut Option<Instant>, Option<eq_network_game::reach::Reach>),
    now: Instant,
    world: &mut World,
    out: &mut Out<'_, '_>,
) -> Result<()> {
    let Some(reach) = reach else {
        return Ok(());
    };
    if checked.is_some_and(|at| {
        now.saturating_duration_since(at) <= eq_network_game::reach::CONTAINER_CHECK
    }) {
        return Ok(());
    }
    *checked = Some(now);
    let Some(Container::Open { view, .. }) = &world.container.0 else {
        return Ok(());
    };
    let drop_id = view.drop_id;
    let (Some(object), Some((_, position))) =
        (world.objects.entries().get(&drop_id), world.player_at())
    else {
        return Ok(());
    };
    if reach.admits(position, object.position) {
        return Ok(());
    }
    close(world, out)?;
    out.log.send(ClientEvent::World(WorldEvent::Objects(
        ObjectUpdate::Closed { drop_id },
    )))
}

/// Closes the world container open for the player; the server puts what it
/// still holds back in the inventory. One still waiting for the server's
/// answer is forgotten, and that answer closed when it comes.
fn close(world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
    match &mut world.container.write(&OWNER).0 {
        Some(Container::Open { view, .. }) => {
            out.request(&close_request(view))?;
            world.container.write(&OWNER).0 = Some(OpenContainer::closing(view, true));
        }
        Some(Container::Asked { retired, .. }) => {
            *retired = true;
            return Ok(());
        }
        _ => (),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::feature::testing;
    use super::*;
    use eq_network_game::{
        inventory::{Inventory, InventoryUpdate},
        tradeskills::titanium_combine,
    };

    fn combine(container: i32) -> ClientCommand {
        ClientCommand::Container(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(ContainerCommand::Combine {
                container: InventorySlot(container),
            }),
        )
    }

    /// A sewing kit in pack slot 23 and a backpack in 24.
    fn world() -> World {
        let mut world = World::new(5);
        let mut kit = testing::item(23);
        kit.bag_slots = 10;
        kit.rules.bag_type = 16;
        let mut backpack = testing::item(24);
        backpack.bag_slots = 8;
        backpack.rules.bag_type = 5;
        let mut inventory = Inventory::default();
        inventory.apply(InventoryUpdate::Snapshot(vec![kit, backpack]));
        *world.inventory = inventory.into();
        world
    }

    fn refused<R>(outcome: &testing::Outcome<R>) -> bool {
        outcome
            .events
            .iter()
            .any(|event| matches!(event, ClientEvent::World(WorldEvent::CombineAnswer(_))))
    }

    /// The two features a world container involves, in the session's order.
    #[derive(Default)]
    struct Features {
        objects: super::super::objects::GroundObjects,
        tradeskills: Tradeskills,
    }

    /// A forge (5) beside the admitted player (7).
    fn at_forge() -> (Features, World) {
        let mut world = World::new(5);
        let mut table = eq_network_game::objects::Objects::default();
        table.apply(&ObjectUpdate::Spawn(
            eq_network_game::objects::GroundObject {
                drop_id: 5,
                model: "FORGE".into(),
                position: eq_network_game::world::Position::default(),
                object_type: 17,
            },
        ));
        *world.objects = table.into();
        world.player.admit(testing::player(7));
        *world.own_spawn = Some(7);
        (Features::default(), world)
    }

    fn view(open: bool) -> ContainerView {
        ContainerView {
            player_id: 7,
            drop_id: 5,
            open,
            object_type: 17,
            icon: 1,
            name: "Forge".into(),
        }
    }

    /// How many packets a command sent.
    fn command(command: &ClientCommand, features: &mut Features, world: &mut World) -> usize {
        let outcome = testing::run(|out| features.tradeskills.handle(command, world, out));
        outcome.result.unwrap();
        outcome.sent.len()
    }

    /// How many packets hearing an update sent, as the session offers it to
    /// the ground objects feature and then to this one.
    fn hear(update: ObjectUpdate, features: &mut Features, world: &mut World) -> usize {
        let message = Message::Event(WorldEvent::Objects(update));
        let outcome = testing::run(|out| {
            features.objects.observe(&message, world, out)?;
            features.tradeskills.observe(&message, world, out)
        });
        outcome.result.unwrap();
        outcome.sent.len()
    }

    fn open_forge() -> ClientCommand {
        ClientCommand::Container(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(ContainerCommand::Open { drop_id: 5 }),
        )
    }

    #[test]
    fn a_mac_era_container_closes_once_the_player_is_out_of_reach() {
        let (mut features, mut world) = at_forge();
        command(&open_forge(), &mut features, &mut world);
        hear(
            ObjectUpdate::Container(view(true)),
            &mut features,
            &mut world,
        );
        let mut player = testing::player(7);
        player.position.x = 20.0;
        world.player.admit(player);
        let start = Instant::now();
        // TAKP's reach (its containers aren't encoded yet, so Titanium's
        // packets carry the close here).
        let reach = eq_network_game::reach::EQMAC.containers;
        let mut checked = None;
        let mut tick = |world: &mut World, reach, now| {
            let outcome = testing::run(|out| keep_in_reach((&mut checked, reach), now, world, out));
            assert!(outcome.result.is_ok());
            outcome
        };
        // At 20 the container stays open.
        let outcome = tick(&mut world, reach, start);
        assert!(outcome.sent.is_empty() && world.container.is_open());
        let mut player = testing::player(7);
        player.position.x = 20.5;
        world.player.admit(player);
        // Titanium's reach is unread: it never closes one.
        let soon = start + std::time::Duration::from_millis(500);
        let outcome = tick(&mut world, None, soon);
        assert!(outcome.sent.is_empty() && world.container.is_open());
        // Checked again only more than 500 ms on, and then closed.
        let outcome = tick(&mut world, reach, soon);
        assert!(outcome.sent.is_empty() && world.container.is_open());
        let later = start + std::time::Duration::from_millis(501);
        let outcome = tick(&mut world, reach, later);
        assert_eq!(outcome.sent.len(), 1);
        assert!(!world.container.is_open());
        assert!(matches!(
            outcome.events[..],
            [ClientEvent::World(WorldEvent::Objects(
                ObjectUpdate::Closed { drop_id: 5 }
            ))]
        ));
    }

    #[test]
    fn a_forge_opens_when_asked_and_closes_when_the_player_closes_it() {
        let (mut features, mut world) = at_forge();
        assert_eq!(command(&open_forge(), &mut features, &mut world), 1);
        // A second container waits until this one closes.
        assert_eq!(command(&open_forge(), &mut features, &mut world), 0);
        assert!(!world.container.is_open());
        let opened = ObjectUpdate::Container(view(true));
        assert_eq!(hear(opened, &mut features, &mut world), 0);
        assert!(world.container.is_open());
        let close = ClientCommand::Container(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(ContainerCommand::Close { drop_id: 5 }),
        );
        assert_eq!(command(&close, &mut features, &mut world), 1);
        assert!(!world.container.is_open());
        // Closing nothing sends nothing.
        assert_eq!(command(&close, &mut features, &mut world), 0);
    }

    #[test]
    fn a_container_in_use_stays_shut_and_one_opened_unasked_is_closed() {
        let (mut features, mut world) = at_forge();
        command(&open_forge(), &mut features, &mut world);
        // Someone else is using it.
        let in_use = ObjectUpdate::Container(view(false));
        assert_eq!(hear(in_use, &mut features, &mut world), 0);
        assert!(!world.container.is_open());
        assert_eq!(command(&open_forge(), &mut features, &mut world), 1);
        let close = ClientCommand::Container(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(ContainerCommand::Close { drop_id: 5 }),
        );
        command(&close, &mut features, &mut world);
        // An answer nobody waits for is closed again.
        let opened = ObjectUpdate::Container(view(true));
        assert_eq!(hear(opened, &mut features, &mut world), 1);
        assert!(!world.container.is_open());
    }

    #[test]
    fn an_open_request_and_reply_cannot_follow_a_reused_drop_id() {
        let (mut features, mut world) = at_forge();
        let stale = open_forge();
        let object = world.objects.entries()[&5].clone();
        hear(
            ObjectUpdate::Spawn(object.clone()),
            &mut features,
            &mut world,
        );
        assert_eq!(command(&stale, &mut features, &mut world), 0);
        assert_eq!(command(&open_forge(), &mut features, &mut world), 1);
        hear(ObjectUpdate::Spawn(object), &mut features, &mut world);
        assert_eq!(
            hear(
                ObjectUpdate::Container(view(true)),
                &mut features,
                &mut world
            ),
            0
        );
        assert!(!world.container.is_open());
    }

    #[test]
    fn closing_a_forge_does_not_manufacture_inventory_returns() {
        let (mut features, mut world) = at_forge();
        assert_eq!(command(&open_forge(), &mut features, &mut world), 1);
        hear(
            ObjectUpdate::Container(view(true)),
            &mut features,
            &mut world,
        );
        let mut inventory = Inventory::default();
        inventory.apply(InventoryUpdate::Snapshot(vec![testing::item(4000)]));
        *world.inventory = inventory.into();
        let before = world.inventory.revision();
        let close = ClientCommand::Container(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(ContainerCommand::Close { drop_id: 5 }),
        );
        assert_eq!(command(&close, &mut features, &mut world), 1);
        assert_eq!(world.inventory.revision(), before);
        assert!(world.inventory.items().contains_key(&InventorySlot(4000)));
        assert!(!world.inventory.items().contains_key(&InventorySlot::CURSOR));
        assert_eq!(command(&open_forge(), &mut features, &mut world), 0);
    }

    #[test]
    fn world_only_inventory_needs_an_open_or_retiring_lease() {
        let (mut features, mut world) = at_forge();
        let message = || {
            Message::Event(WorldEvent::Inventory(InventoryUpdate::Set(vec![
                testing::item(4000),
            ])))
        };
        let check = |tradeskills: &mut Tradeskills, world: &World| {
            let mut news = message();
            tradeskills.explain(&mut news, world);
            !matches!(news, Message::Withheld)
        };
        assert!(!check(&mut features.tradeskills, &world));
        assert_eq!(command(&open_forge(), &mut features, &mut world), 1);
        assert!(!check(&mut features.tradeskills, &world));
        hear(
            ObjectUpdate::Container(view(true)),
            &mut features,
            &mut world,
        );
        assert!(check(&mut features.tradeskills, &world));
        let object = world.objects.entries()[&5].clone();
        hear(ObjectUpdate::Spawn(object), &mut features, &mut world);
        assert!(!check(&mut features.tradeskills, &world));
        assert_eq!(command(&open_forge(), &mut features, &mut world), 0);
    }

    #[test]
    fn combine_reset_does_not_release_an_outstanding_station_clear() {
        let (mut features, mut world) = at_forge();
        assert_eq!(command(&open_forge(), &mut features, &mut world), 1);
        hear(
            ObjectUpdate::Container(view(true)),
            &mut features,
            &mut world,
        );
        let mut inventory = Inventory::default();
        inventory.apply(InventoryUpdate::Snapshot(vec![testing::item(4000)]));
        *world.inventory = inventory.into();
        let now = Instant::now();
        assert_eq!(
            command(&combine(WORLD_CONTAINER.0), &mut features, &mut world),
            1
        );
        let reset = Message::Event(WorldEvent::Combine(CombineUpdate::Answered));
        let clear = Message::Event(WorldEvent::Inventory(InventoryUpdate::WorldEmptied));
        testing::run(|out| {
            features.tradeskills.observe(&reset, &mut world, out)?;
            assert_ne!(features.tradeskills.holds(&world, now), []);
            features.tradeskills.observe(&clear, &mut world, out)
        })
        .result
        .unwrap();
        assert_eq!(features.tradeskills.holds(&world, now), []);
        assert_eq!(
            command(&combine(WORLD_CONTAINER.0), &mut features, &mut world),
            1
        );
        testing::run(|out| {
            features
                .tradeskills
                .observe(&Message::TradeskillNoRecipe, &mut world, out)?;
            assert_ne!(features.tradeskills.holds(&world, now), []);
            features.tradeskills.observe(&reset, &mut world, out)
        })
        .result
        .unwrap();
        assert_eq!(features.tradeskills.holds(&world, now), []);
    }

    #[test]
    fn a_tradeskill_container_combines_and_holds_the_inventory_until_answered() {
        let mut tradeskills = Tradeskills::default();
        let mut world = world();
        let outcome = testing::run(|out| tradeskills.handle(&combine(23), &mut world, out));
        assert_eq!(outcome.sent, [titanium_combine(InventorySlot(23)).unwrap()]);
        assert!(outcome.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::Combine(CombineUpdate::Started(InventorySlot(
                23
            ))))
        )));
        let now = Instant::now();
        assert_eq!(
            tradeskills.holds(&world, now),
            [(Resource::Inventory, "Wait for the combine to finish")]
        );
        testing::run(|out| {
            tradeskills.observe(
                &Message::Event(WorldEvent::Combine(CombineUpdate::Answered)),
                &mut world,
                out,
            )
        })
        .result
        .unwrap();
        assert_eq!(tradeskills.holds(&world, now), []);
    }

    #[test]
    fn a_full_cursor_refuses_the_combine() {
        let mut tradeskills = Tradeskills::default();
        let mut on_cursor = world();
        let mut inventory = Inventory::default();
        let mut kit = testing::item(23);
        kit.bag_slots = 10;
        kit.rules.bag_type = 16;
        inventory.apply(InventoryUpdate::Snapshot(vec![
            kit,
            testing::item(InventorySlot::CURSOR.0),
        ]));
        *on_cursor.inventory = inventory.into();
        let mut coins = world();
        *coins.coins = eq_network_game::money::Wallet {
            cursor: eq_network_game::world::Coins {
                copper: 3,
                ..Default::default()
            },
            ..Default::default()
        }
        .into();
        for mut world in [on_cursor, coins] {
            let outcome = testing::run(|out| tradeskills.handle(&combine(23), &mut world, out));
            assert!(outcome.sent.is_empty(), "sent {:?}", outcome.sent);
            assert!(outcome.events.iter().any(|event| matches!(
                event,
                ClientEvent::World(WorldEvent::CombineAnswer(Admitted {
                    event: CombineAnswer::Refused {
                        string_id: Some(HANDS_FULL),
                        ..
                    },
                    ..
                }))
            )));
        }
    }

    #[test]
    fn the_world_container_combines_only_while_open() {
        let (mut features, mut world) = at_forge();
        let outcome = testing::run(|out| {
            features
                .tradeskills
                .handle(&combine(WORLD_CONTAINER.0), &mut world, out)
        });
        assert!(outcome.sent.is_empty(), "sent {:?}", outcome.sent);
        assert!(refused(&outcome));
        assert_eq!(command(&open_forge(), &mut features, &mut world), 1);
        assert_eq!(
            hear(
                ObjectUpdate::Container(view(true)),
                &mut features,
                &mut world
            ),
            0
        );
        let mut inventory = Inventory::default();
        inventory.apply(InventoryUpdate::Snapshot(vec![testing::item(4000)]));
        *world.inventory = inventory.into();
        let outcome = testing::run(|out| {
            features
                .tradeskills
                .handle(&combine(WORLD_CONTAINER.0), &mut world, out)
        });
        assert_eq!(outcome.sent, [titanium_combine(WORLD_CONTAINER).unwrap()]);
    }

    #[test]
    fn bags_and_empty_slots_are_refused() {
        let mut tradeskills = Tradeskills::default();
        let mut world = world();
        for container in [24, 25] {
            let outcome =
                testing::run(|out| tradeskills.handle(&combine(container), &mut world, out));
            assert!(outcome.sent.is_empty(), "sent {:?}", outcome.sent);
            assert!(refused(&outcome));
        }
        assert_eq!(tradeskills.holds(&world, Instant::now()), []);
    }
}
