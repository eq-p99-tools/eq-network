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
    actions::Resource,
    feature::{Feature, Handled, Out, Refused, World},
    inventory,
    objects::close_request,
    ClientCommand, ClientEvent,
};
use anyhow::Result;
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

pub(super) const OPEN_WINDOW: Duration = Duration::from_secs(8);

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

/// The successful click generation carried through an owned close.
#[derive(Clone, Copy, Debug)]
struct Rearm {
    placement: Instant,
    revision: u64,
}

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
        reply_kind: Option<u32>,
    },
    /// Open for the player.
    Open {
        view: ContainerView,
        placement: Instant,
        received: Instant,
        scope: Scope,
        rearm: Option<Rearm>,
    },
    /// The close was sent. Its station-only inventory stream is retiring.
    Closing {
        view: ContainerView,
        /// Whether this retires a station the client was allowed to use.
        owned: bool,
        /// A full clear arrived, but it may have belonged to a combine.
        cleared: bool,
        rearm: Option<Rearm>,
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
    pub(super) const fn idle(&self) -> bool {
        self.0.is_none()
    }

    fn asked(
        drop_id: u32,
        actor: u16,
        placement: Instant,
        submitted: Instant,
        reply_kind: Option<u32>,
    ) -> Container {
        Container::Asked {
            drop_id,
            actor,
            placement,
            submitted,
            retired: false,
            reply_kind,
        }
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

    fn closing(view: &ContainerView, owned: bool, rearm: Option<Rearm>) -> Container {
        Container::Closing {
            view: view.clone(),
            owned,
            cleared: false,
            rearm,
        }
    }

    pub(super) fn check_action(
        &self,
        world: &World,
        created: Instant,
        reach: eq_network_game::reach::Reach,
    ) -> Result<(), Refused> {
        let Some(Container::Open {
            view,
            placement,
            received,
            ..
        }) = &self.0
        else {
            return Err(Refused::because("No world container is open"));
        };
        let (actor, position) = world.player_at().ok_or("Player is unavailable")?;
        Refused::unless(
            world.is_player(actor) && u32::from(actor) == view.player_id,
            "The container actor changed",
        )?;
        Refused::unless(
            created >= *received && world.objects.placement(view.drop_id) == Some(*placement),
            "The world container changed",
        )?;
        // Turning in place does not leave the station. Keep the travel fence
        // until any translated position's stop was actually submitted.
        Refused::unless(
            world.body.travel_pending() != Some(true),
            "Stop moving to use the world container",
        )?;
        let object = world
            .objects
            .entries()
            .get(&view.drop_id)
            .ok_or("That container is no longer there")?;
        Refused::unless(
            reach.admits(position, object.position),
            "Too far away to use that container",
        )?;
        Ok(())
    }

    pub(super) fn check_move(
        &self,
        request: &InventoryMove,
        created: Instant,
        world: &World,
        reach: eq_network_game::reach::Reach,
    ) -> Result<(), Refused> {
        self.check_action(world, created, reach)?;
        if !matches!(
            self.0,
            Some(Container::Open {
                scope: Scope::Ordinary,
                ..
            })
        ) {
            return Ok(());
        }
        if request.to.is_world() {
            let items = world.inventory.items();
            let source = world
                .inventory
                .usable(request.from)?
                .ok_or("Choose an item on the cursor")?;
            Refused::unless(
                request.from == InventorySlot::CURSOR
                    && source.bag_slots == 0
                    && items
                        .get(&request.to)
                        .is_none_or(|item| item.bag_slots == 0)
                    && world.coins.cursor.is_empty()
                    && world.exchange.is_none(),
                "Place a loose item from the cursor into the station",
            )?;
            if let MoveQuantity::Count(count) = request.quantity {
                // The world container fills a matching stack as far as it can.
                // Split off a smaller portion in carried inventory first.
                let merge = items.get(&request.to).and_then(|destination| {
                    let free = destination
                        .rules
                        .stack_size
                        .checked_sub(destination.stack_count?)?;
                    Some(source.stack_count?.min(free))
                });
                Refused::unless(
                    merge == Some(count.get()),
                    "Merge as much as fits, or split the stack before placing it",
                )?;
            }
        } else {
            // Titanium (0x51a9a8) places whole items using the visible cursor
            // and station slots before sending. The projection supplies the
            // ordinary move prerequisite, not a received item record.
            Refused::unless(
                world.inventory.projected_cursor_empty()
                    && world.coins.cursor.is_empty()
                    && world.exchange.is_none(),
                "Empty the cursor before withdrawing from the station",
            )?;
            if request.from.is_world() {
                Refused::unless(
                    request.to == InventorySlot::CURSOR
                        && request.quantity == MoveQuantity::Whole
                        && !world.inventory.items().contains_key(&InventorySlot::CURSOR),
                    "Withdraw a whole station item to an empty cursor",
                )?;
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
    Ordinary,
}

impl Tradeskills {
    fn check_station_combine(
        &self,
        world: &World,
        created: Instant,
        reach: eq_network_game::reach::Reach,
    ) -> Result<(), Refused> {
        world.container.check_action(world, created, reach)?;
        Refused::unless(
            self.combining.is_none()
                && !self.station_clear_pending
                && self
                    .inventory_changed
                    .is_none_or(|changed| created >= changed),
            "Wait for the current world container and inventory.",
        )?;
        Refused::unless(
            world.inventory.received() && !world.inventory.stale(),
            "The world container inventory is unavailable.",
        )?;
        if self.scope == Scope::Ordinary
            || matches!(
                world.container.0,
                Some(Container::Open {
                    scope: Scope::Ordinary,
                    ..
                })
            )
        {
            station_ingredients(&world.inventory)?;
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

    /// Native carried combines and ordinary stations opened by the server.
    pub(super) fn ordinary() -> Self {
        Self {
            scope: Scope::Ordinary,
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

    fn adopt_click(&self, view: &ContainerView, world: &mut World, out: &Out<'_, '_>) -> bool {
        let valid = view.open
            && matches!(view.object_type, 15 | 17 | 19 | 21 | 22)
            && world.container.idle()
            && self.combining.is_none()
            && !self.station_clear_pending
            && world.body.travel_pending() != Some(true)
            && world.inventory.received()
            && !world.inventory.stale()
            && !world.inventory.predicted()
            && world.inventory.projected_cursor_empty()
            && world.coins.cursor.is_empty()
            && world.exchange.is_none()
            && !world.inventory.station_moves_unconfirmed()
            && world.inventory.items().keys().all(|slot| !slot.is_world())
            && world.player_at().is_some_and(|(actor, position)| {
                u32::from(actor) == view.player_id
                    && world
                        .objects
                        .entries()
                        .get(&view.drop_id)
                        .is_some_and(|object| {
                            out.wire.reaches().objects.admits(position, object.position)
                        })
            });
        if !valid {
            return false;
        }
        let Some(placement) = world.objects.placement(view.drop_id) else {
            return false;
        };
        let Some((actor, _)) = world.player_at() else {
            return false;
        };
        world.container.write(&OWNER).0 = Some(OpenContainer::asked(
            view.drop_id,
            actor,
            placement,
            out.now,
            Some(view.object_type),
        ));
        true
    }

    fn container_reply(
        &mut self,
        view: &ContainerView,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let clicked =
            world.container.idle() && world.objects.clicked(view, world.session_id(), out.now);
        world.settle_object_click(view.drop_id, clicked);
        if clicked && !self.adopt_click(view, world, out) && view.open {
            out.request_or_end(&close_request(view))?;
        }
        if !world.container.expects(view.drop_id) {
            if view.open && !world.container.represents(view) {
                // GroundObjects closed this unasked open. Preserve its
                // retirement stream or discard ambiguous station-only data.
                if world.container.0.is_none() {
                    world.container.write(&OWNER).0 =
                        Some(OpenContainer::closing(view, false, None));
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
            reply_kind,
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
            && out.now.saturating_duration_since(submitted) < OPEN_WINDOW
            && view.player_id == u32::from(actor)
            && same_placement
            && world
                .objects
                .entries()
                .get(&view.drop_id)
                .is_some_and(|object| {
                    if let Some(kind) = reply_kind {
                        kind == view.object_type
                    } else if self.scope == Scope::Ordinary {
                        object.ordinary_station_kind().map(u32::from) == Some(view.object_type)
                    } else {
                        object.object_type == view.object_type
                    }
                });
        if current {
            let rearm = reply_kind
                .and_then(|_| world.objects.click_revision(view.drop_id))
                .map(|revision| Rearm {
                    placement,
                    revision,
                });
            world.container.write(&OWNER).0 = Some(Container::Open {
                view: view.clone(),
                placement,
                received: out.now,
                rearm,
                scope: if reply_kind.is_some() {
                    Scope::Ordinary
                } else {
                    self.scope
                },
            });
        } else {
            if same_placement {
                out.request_or_end(&close_request(view))?;
                world.container.write(&OWNER).0 = Some(OpenContainer::closing(view, false, None));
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

    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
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
                world.retire_object_clicks();
                let ordered_reopen = self.scope == Scope::All && self.combining.is_none();
                return open(
                    drop_id,
                    created,
                    self.scope == Scope::Ordinary,
                    ordered_reopen,
                    world,
                    out,
                );
            }
            ClientCommand::Container(Stamped {
                stamp: Stamp { created, .. },
                command: ContainerCommand::Close { drop_id, .. },
            }) if world.container.may_close(drop_id, created) => {
                world.retire_other_object_clicks(drop_id);
                return Ok(close(world, out)?);
            }
            ClientCommand::Container(Stamped {
                command: ContainerCommand::Close { .. },
                ..
            }) => {
                return Err(Refused::because("That container is no longer open").into());
            }
            _ => return Ok(()),
        };
        if world.inventory.bandage_stock_uncertain(container) {
            return Err(
                Refused::because("Wait for current stock in the affected bandage slot").into(),
            );
        }
        if self.scope == Scope::Ordinary && container != WORLD_CONTAINER {
            if let Some(refusal) = self.carried_refusal(container, created, world) {
                return Ok(out.log.send(ClientEvent::World(WorldEvent::CombineAnswer(
                    Admitted {
                        session_id,
                        event: CombineAnswer::Refused {
                            reason: refusal.reason.into(),
                            string_id: refusal.string_id,
                        },
                    },
                )))?);
            }
        }
        if container == WORLD_CONTAINER {
            self.check_station_combine(world, created, out.wire.reaches().objects)?;
        } else if !world
            .inventory
            .items()
            .get(&container)
            .is_some_and(tradeskills::can_combine_in)
        {
            return Err(Refused::because("That is not a tradeskill container.").into());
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
            return Ok(out.log.diagnostic(reason.into())?);
        }
        out.request(&Request::Combine(container))?;
        self.combining = Some(container);
        self.combined_at = Some(out.now);
        if container == WORLD_CONTAINER {
            self.station_clear_pending = true;
        }
        Ok(out.log.send(ClientEvent::World(WorldEvent::Combine(
            CombineUpdate::Started(container),
        )))?)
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
        self.admit(message, world, out.now)?;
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
                if let Some(Container::Closing {
                    view,
                    owned,
                    cleared,
                    rearm,
                }) = &mut world.container.write(&OWNER).0
                {
                    if *owned && may_be_combine_clear {
                        // With a reset-only failure this can be the close's only
                        // clear. EQEmu's next matching reply can fence the old
                        // stream after the reset.
                        *cleared = true;
                    } else {
                        let released = if *owned {
                            (*rearm).map(|origin| {
                                (
                                    view.drop_id,
                                    view.player_id,
                                    origin.placement,
                                    origin.revision,
                                )
                            })
                        } else {
                            None
                        };
                        world.container.write(&OWNER).0 = None;
                        if let Some((id, actor, placement, revision)) = released {
                            world.release_object_click(id, actor, placement, revision);
                        }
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

    fn explain(&mut self, message: &mut Message, world: &World, _now: Instant) {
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
            *message = Message::Dropped("world container news with none open");
        }
    }

    fn hears(&self, message: &Message, world: &World) -> bool {
        world.ready()
            && match message {
                Message::ContainerReleased => self.eqmac,
                Message::TradeskillNoRecipe => true,
                _ => false,
            }
    }

    fn admit(&mut self, message: &Message, _world: &mut World, now: Instant) -> Result<()> {
        if matches!(
            message,
            Message::Event(
                WorldEvent::Inventory(_) | WorldEvent::Coins(_) | WorldEvent::CoinsElsewhere { .. }
            )
        ) {
            self.inventory_changed = Some(now);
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
    ordinary_only: bool,
    ordered_reopen: bool,
    world: &mut World,
    out: &mut Out<'_, '_>,
) -> Handled {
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
        Err(Refused::because(reason))
    } else {
        world
            .player_at()
            .ok_or_else(|| Refused::because("player is unavailable"))
            .and_then(|(spawn_id, position)| {
                let placement = world
                    .objects
                    .placement(drop_id)
                    .ok_or("that is no longer there")?;
                Refused::unless(created >= placement, "stale world container request")?;
                // A heading-only report must not require a real step to clear
                // it. Translation and its unsent stop still block this request.
                Refused::unless(
                    world.body.travel_pending() != Some(true),
                    "stop moving to open the world container",
                )?;
                Refused::unless(
                    world.inventory.items().keys().all(|slot| !slot.is_world()),
                    "wait for the previous container contents to update",
                )?;
                if ordinary_only {
                    let object = world
                        .objects
                        .entries()
                        .get(&drop_id)
                        .ok_or("that is no longer there")?;
                    Refused::unless(
                        object.ordinary_station_kind().is_some(),
                        "choose an ordinary oven, forge, brew barrel, pottery wheel or kiln",
                    )?;
                    Refused::unless(
                        spawn_id != 0 && world.is_player(spawn_id),
                        "player is unavailable",
                    )?;
                    Refused::unless(
                        out.wire.reaches().objects.admits(position, object.position),
                        "too far away to use that",
                    )?;
                    Refused::unless(
                        world.inventory.projected_cursor_empty()
                            && !world.inventory.predicted()
                            && world.coins.cursor.is_empty()
                            && world.exchange.is_none(),
                        "a station click needs an empty cursor and no pending inventory moves",
                    )?;
                } else {
                    world
                        .objects
                        .check_open(drop_id, spawn_id, position, out.wire.reaches().objects)
                        .map_err(Refused::by_rule)?;
                }
                Ok((spawn_id, placement))
            })
    };
    let error = match checked {
        Ok((actor, placement)) => {
            out.request(&Request::OpenContainer(drop_id))?;
            world.container.write(&OWNER).0 = Some(OpenContainer::asked(
                drop_id, actor, placement, out.now, None,
            ));
            None
        }
        Err(refused) => Some(refused.reason().to_owned()),
    };
    Ok(out
        .log
        .send(ClientEvent::World(WorldEvent::ObjectAnswer(Admitted {
            session_id: world.session_id(),
            event: ObjectAnswer::Action { drop_id, error },
        })))?)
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
    for item in items {
        inventory.usable(item.slot)?;
        if item.stack_count.is_some_and(|count| count != 1) {
            return Err("Place one unit of each ingredient in its own slot.");
        }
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
        Some(Container::Open { view, rearm, .. }) => {
            out.request_or_end(&close_request(view))?;
            let closing = OpenContainer::closing(view, true, *rearm);
            world.container.write(&OWNER).0 = Some(closing);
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
mod tests;
