//! Looting: opening a corpse the player can see, taking its items and
//! closing it. Taken items arrive as item updates for the inventory.
use super::{
    actions,
    feature::{Feature, Handled, Out, World},
    ClientCommand, ClientEvent,
};
use anyhow::Result;
use eq_network_game::server_rules::ServerRules;
use eq_network_game::{loot::LootAnswer, stamp::Admitted};
use eq_network_game::{loot::LootCommand, stamp::Stamp, stamp::Stamped};
use eq_network_game::{
    loot::{LootRequest, LootRequestStatus, LootResponse, LootUpdate},
    message::Message,
    world::{SpawnKind, WorldEvent},
    zoning,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

/// What lets this feature, and no other, write its part of the shared world.
pub(super) struct Owner(());

/// This feature's token for [`super::feature::Owned::write`].
const OWNER: Owner = Owner(());

/// Retains original host context even when shared validation rejects a command.
fn disposition(command: &ClientCommand, status: LootRequestStatus) -> Option<WorldEvent> {
    let (session_id, request) = match *command {
        ClientCommand::Looting(Stamped {
            stamp: Stamp { session_id, .. },
            command: LootCommand::Open { corpse_id, .. },
        }) => (session_id, LootRequest::Open { corpse_id }),
        ClientCommand::Looting(Stamped {
            stamp: Stamp { session_id, .. },
            command:
                LootCommand::Take {
                    corpse_id,
                    own_id,
                    place,
                    auto,
                    ..
                },
        }) => (
            session_id,
            LootRequest::Item {
                corpse_id,
                own_id,
                place,
                auto,
            },
        ),
        ClientCommand::Looting(Stamped {
            stamp: Stamp { session_id, .. },
            command: LootCommand::End { corpse_id },
        }) => (session_id, LootRequest::Close { corpse_id }),
        _ => return None,
    };
    Some(WorldEvent::LootAnswer(Admitted {
        session_id,
        event: LootAnswer::Request {
            created: command.created(),
            request,
            status,
        },
    }))
}

/// Shared and feature-local refusals use one typed event plus the existing diagnostic.
pub(super) fn rejected(command: &ClientCommand, reason: &str) -> Option<WorldEvent> {
    disposition(command, LootRequestStatus::Refused(reason.into()))
}

/// Encoding refusal is local; transport failure is not falsely reported as unsent.
fn submit(command: &ClientCommand, out: &mut Out<'_, '_>) -> Result<bool> {
    let packet = match out.encode_command(command) {
        Ok(packet) => packet,
        Err(refused) => {
            actions::refuse(
                command,
                &format!(
                    "Rejected invalid outbound client command: {}",
                    refused.reason()
                ),
                out.log,
            )?;
            return Ok(false);
        }
    };
    out.send(&packet)?;
    if let Some(event) = disposition(command, LootRequestStatus::Sent) {
        out.log.send(ClientEvent::World(event))?;
    }
    Ok(true)
}

/// Loots corpses.
#[derive(Default)]
pub(super) struct Looting {
    /// This admission's corpse request, including a close awaiting the server.
    corpse: Option<Corpse>,
    /// Admission owning the request; never carry it across a reconnect.
    session: Option<u64>,
    /// A server policy whose normal corpse rules require an empty item cursor.
    require_empty_cursor: bool,
    /// The least time between item requests on one corpse, when the server
    /// ends the loot for one sent sooner.
    item_pace: Option<Duration>,
}

impl Looting {
    /// Looting under the server's rules. The cursor is taken from the
    /// inventory as projected, without treating a prediction as a move hold.
    /// An item request sent sooner than the server's pace is refused, so it
    /// can be asked again.
    pub(super) fn new(rules: &ServerRules) -> Self {
        Self {
            require_empty_cursor: rules.loot_empty_cursor.value,
            item_pace: rules.loot_item_pace.value,
            ..Self::default()
        }
    }

    /// [`Feature::handle`] at a given time.
    fn handle_at(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
        now: Instant,
    ) -> Result<()> {
        if command.session_id() != Some(world.session_id()) {
            return actions::refuse(
                command,
                "That loot command belongs to an earlier session.",
                out.log,
            );
        }
        if self.session != Some(world.session_id()) {
            self.corpse = None;
            self.session = Some(world.session_id());
        }
        let ClientCommand::Looting(stamped) = command else {
            return Ok(());
        };
        if let LootCommand::Open { corpse_id } = stamped.command {
            if self.corpse.is_some() {
                return actions::refuse(command, "Close the current corpse first.", out.log);
            }
            let corpse = world.spawns.visible(corpse_id).is_some_and(|spawn| {
                matches!(spawn.kind, SpawnKind::NpcCorpse | SpawnKind::PlayerCorpse)
            });
            if !corpse {
                return actions::refuse(command, "Rejected looting an unavailable corpse", out.log);
            }
            if submit(command, out)? {
                self.corpse = Some(Corpse {
                    id: corpse_id,
                    listing: Listing::Requested,
                    closing: false,
                    places: BTreeSet::new(),
                    submitted: BTreeMap::new(),
                    last_item: None,
                });
            }
            return Ok(());
        }
        let Some(corpse) = self.corpse.as_mut() else {
            return actions::refuse(command, "No corpse is open.", out.log);
        };
        match stamped.command {
            LootCommand::Open { .. } => (),
            LootCommand::Take {
                corpse_id,
                own_id,
                place,
                ..
            } => {
                // An inventory in doubt shows no item on the cursor, so the
                // server judges: at worst it ends the loot, as it would for
                // an item seen there, and the items stay on the corpse.
                if self.require_empty_cursor
                    && world
                        .inventory
                        .items()
                        .contains_key(&eq_network_game::inventory::InventorySlot::CURSOR)
                {
                    return actions::refuse(command, "Your cursor must be empty to loot.", out.log);
                }
                if corpse.id != corpse_id
                    || !world.is_player(own_id)
                    || corpse.listing != Listing::Ready
                    || corpse.closing
                    || !corpse.places.contains(&place)
                    || corpse.submitted.contains_key(&place)
                {
                    return actions::refuse(
                        command,
                        "That item is not available on the open corpse.",
                        out.log,
                    );
                }
                if corpse.too_soon(self.item_pace, now) {
                    return actions::refuse(
                        command,
                        "Wait a moment before taking the next item.",
                        out.log,
                    );
                }
                if submit(command, out)? {
                    // Do not send the same non-idempotent request again.
                    // An echo does not put the item in the inventory.
                    corpse.submitted.insert(place, world.inventory.revision());
                    corpse.last_item = Some(now);
                }
            }
            LootCommand::End { corpse_id } => {
                if corpse.id != corpse_id || corpse.closing {
                    return actions::refuse(command, "That corpse is not open.", out.log);
                }
                if submit(command, out)? {
                    corpse.closing = true;
                }
            }
        }
        Ok(())
    }
}

/// A requested corpse, then its server-granted listing. Item records are
/// views only; this controller never writes inventory or coins.
struct Corpse {
    id: u16,
    listing: Listing,
    closing: bool,
    places: BTreeSet<u16>,
    /// The places asked for, with the inventory's revision at the time.
    submitted: BTreeMap<u16, u64>,
    /// When the last item request on this corpse was sent.
    last_item: Option<Instant>,
}

impl Corpse {
    /// Whether an item request now would come sooner than `pace` after the
    /// last one on this corpse.
    fn too_soon(&self, pace: Option<Duration>, now: Instant) -> bool {
        pace.zip(self.last_item)
            .is_some_and(|(pace, last)| now.saturating_duration_since(last) < pace)
    }
}

/// A grant precedes all item views; the matching open echo ends the list.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Listing {
    Requested,
    Receiving,
    Ready,
}

impl Feature for Looting {
    #[cfg(test)]
    fn kept_rules(&self) -> Vec<(&'static str, String)> {
        vec![
            ("loot_empty_cursor", self.require_empty_cursor.to_string()),
            ("loot_item_pace", format!("{:?}", self.item_pace)),
        ]
    }

    fn capabilities(&self) -> Vec<crate::world::Capability> {
        use crate::world::Capability;
        vec![Capability::Looting]
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(command, ClientCommand::Looting(_))
    }

    /// Opens only a corpse the player can see; the server judges the rest.
    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        Ok(self.handle_at(command, world, out, out.now)?)
    }

    /// Correlates loot-only messages before the inventory owner hears coins.
    /// A close request retains correlation until the server closes: coins
    /// already transferred still count, and late item deliveries still pass
    /// through the ordinary inventory owner.
    fn explain(&mut self, message: &mut Message, world: &World, _now: Instant) {
        let Message::Event(WorldEvent::Loot(update)) = message else {
            return;
        };
        if self.session != Some(world.session_id()) {
            self.corpse = None;
        }
        let Some(corpse) = &mut self.corpse else {
            *message = Message::Dropped("loot news with no corpse open");
            return;
        };
        match update {
            LootUpdate::Opened {
                response: LootResponse::Normal,
                ..
            } if corpse.listing == Listing::Requested => {
                corpse.listing = Listing::Receiving;
            }
            LootUpdate::Opened { response, .. } if *response != LootResponse::Normal => {
                self.corpse = None;
            }
            LootUpdate::Item { place, .. } if corpse.listing == Listing::Receiving => {
                corpse.places.insert(*place);
            }
            LootUpdate::Listed { corpse_id }
                if *corpse_id == corpse.id && corpse.listing == Listing::Receiving =>
            {
                corpse.listing = Listing::Ready;
            }
            LootUpdate::Taken { place, accepted } if corpse.submitted.contains_key(place) => {
                if *accepted {
                    corpse.places.remove(place);
                } else {
                    // An explicit Titanium refusal permits a later manual
                    // attempt. EQMac's receipt echo makes no such claim.
                    corpse.submitted.remove(place);
                }
            }
            LootUpdate::Acknowledged { place } if corpse.submitted.contains_key(place) => (),
            LootUpdate::Closed => self.corpse = None,
            _ => *message = Message::Dropped("loot news the open corpse does not expect"),
        }
    }

    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let reset = match message {
            Message::Event(event) if world.owns_death(event) => true,
            Message::Event(WorldEvent::ZoneTransfer(_)) | Message::LoggedOut => true,
            Message::Event(WorldEvent::Despawn(id)) => {
                self.corpse.as_ref().is_some_and(|corpse| corpse.id == *id)
            }
            _ => false,
        };
        if let Message::Event(WorldEvent::Loot(LootUpdate::Acknowledged { place })) = message {
            let submitted = self.corpse.as_ref().map(|corpse| &corpse.submitted);
            let asked = submitted.and_then(|submitted| submitted.get(place));
            *world.loot_answered.write(&OWNER) = asked.copied();
        }
        if reset && self.corpse.take().is_some() {
            out.log
                .send(ClientEvent::World(WorldEvent::Loot(LootUpdate::Closed)))?;
        }
        // The server's close of the loot the player had open: the Titanium
        // program's handler saves (0x52b05d; read R49-22g, 6.615). A close
        // with no loot open is withheld before this.
        if matches!(
            message,
            Message::Event(WorldEvent::Loot(LootUpdate::Closed))
        ) {
            super::saves::event(world, zoning::save_reason::LOOT_ENDED, out)?;
        }
        Ok(())
    }

    fn connection_ended(&mut self, _world: &mut World) {
        self.corpse = None;
        self.session = None;
    }
}

#[cfg(test)]
mod tests {
    use super::super::feature::testing;
    use super::*;
    use eq_network_game::server_rules::Server;

    /// The `EQMac` servers end the loot for an item request sooner than 10 ms
    /// after the last on the corpse, so none is sent sooner; one refused can
    /// be asked again once the pause has passed.
    #[test]
    fn item_requests_on_one_corpse_wait_for_the_servers_pause() {
        let mut looting = Looting {
            item_pace: Server::Takp.rules().loot_item_pace.value,
            ..Looting::default()
        };
        let mut world = World::new(5);
        world.player.admit(testing::player(7));
        *world.own_spawn = Some(7);
        world.spawns.insert(testing::spawn(8, SpawnKind::NpcCorpse));
        let start = Instant::now();
        let open = ClientCommand::Looting(
            Stamp {
                session_id: 5,
                created: start,
            }
            .on(LootCommand::Open { corpse_id: 8 }),
        );
        testing::run(|out| looting.handle_at(&open, &mut world, out, start))
            .result
            .unwrap();
        let corpse = looting.corpse.as_mut().unwrap();
        corpse.listing = Listing::Ready;
        corpse.places.extend([0, 1, 2]);
        let take = |place| {
            ClientCommand::Looting(
                Stamp {
                    session_id: 5,
                    created: start,
                }
                .on(LootCommand::Take {
                    corpse_id: 8,
                    own_id: 7,
                    place,
                    auto: true,
                }),
            )
        };
        let at = |millis| start + Duration::from_millis(millis);
        for (place, millis, sent) in [(0, 0, 1), (1, 9, 0), (1, 10, 1), (2, 15, 0), (2, 20, 1)] {
            let outcome =
                testing::run(|out| looting.handle_at(&take(place), &mut world, out, at(millis)));
            outcome.result.unwrap();
            assert_eq!(outcome.sent.len(), sent, "place {place} at {millis} ms");
        }
        // Without a pace, nothing waits.
        let mut looting = Looting::default();
        testing::run(|out| looting.handle_at(&open, &mut world, out, start))
            .result
            .unwrap();
        let corpse = looting.corpse.as_mut().unwrap();
        corpse.listing = Listing::Ready;
        corpse.places.extend([0, 1]);
        for place in [0, 1] {
            let outcome =
                testing::run(|out| looting.handle_at(&take(place), &mut world, out, start));
            assert_eq!(outcome.sent.len(), 1);
        }
    }

    #[test]
    fn only_a_corpse_the_player_can_see_is_opened() {
        let mut looting = Looting::default();
        let mut world = World::new(5);
        world.spawns.insert(testing::spawn(8, SpawnKind::NpcCorpse));
        world.spawns.insert(testing::spawn(9, SpawnKind::Npc));
        let loot = |corpse_id| {
            ClientCommand::Looting(
                Stamp {
                    session_id: 5,
                    created: Instant::now(),
                }
                .on(LootCommand::Open { corpse_id }),
            )
        };
        for (corpse_id, sent) in [(8, 1), (9, 0), (10, 0)] {
            let outcome = testing::run(|out| looting.handle(&loot(corpse_id), &mut world, out));
            outcome.result.unwrap();
            assert_eq!(outcome.sent.len(), sent, "corpse {corpse_id}");
        }
        let close = ClientCommand::Looting(Stamp::now(5).on(LootCommand::End { corpse_id: 8 }));
        let outcome = testing::run(|out| looting.handle(&close, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent.len(), 1);
    }
}
