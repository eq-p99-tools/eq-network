//! Local producer identity and receipts; no wire identity or outcome is inferred.
use super::{Source, World};
use crate::client::{ClientCommand, ClientEvent, Events};
use anyhow::Result;
use eq_network_game::{
    inventory::InventoryCommand,
    message::Message,
    spells::{CastAnswer, CastCommand, CastProducerKey, CastProducerOutcome},
    stamp::{Admitted, Stamped},
    world::WorldEvent,
};

pub(super) fn key(command: &ClientCommand) -> Option<Admitted<CastProducerKey>> {
    let (stamp, event) = match command {
        ClientCommand::Inventory(Stamped {
            stamp,
            command: InventoryCommand::Use(request),
        }) => (
            stamp,
            CastProducerKey::ItemUse {
                request_id: request.request_id,
            },
        ),
        ClientCommand::Inventory(Stamped {
            stamp,
            command: InventoryCommand::UseBelt(request),
        }) => (
            stamp,
            CastProducerKey::BeltUse {
                request_id: request.request_id,
            },
        ),
        ClientCommand::Casting(Stamped {
            stamp,
            command: CastCommand::Spell { request_id, .. },
        }) => (
            stamp,
            CastProducerKey::Gem {
                request_id: *request_id,
            },
        ),
        ClientCommand::Casting(Stamped {
            stamp,
            command: CastCommand::Discipline { request_id, .. },
        }) => (
            stamp,
            CastProducerKey::Discipline {
                request_id: *request_id,
            },
        ),
        ClientCommand::Casting(Stamped {
            stamp,
            command: CastCommand::KnightAbility { request_id, .. },
        }) => (
            stamp,
            CastProducerKey::KnightAbility {
                request_id: *request_id,
            },
        ),
        _ => return None,
    };
    Some(Admitted {
        session_id: stamp.session_id,
        event,
    })
}

pub(super) fn item_key(source: Source, request_id: u64) -> Option<CastProducerKey> {
    match source {
        Source::Item => Some(CastProducerKey::ItemUse { request_id }),
        Source::Belt => Some(CastProducerKey::BeltUse { request_id }),
        Source::Gem(_) | Source::Knight(_) | Source::Discipline => None,
    }
}

fn event(session_id: u64, producer: CastProducerKey, outcome: CastProducerOutcome) -> WorldEvent {
    WorldEvent::CastAnswer(Admitted {
        session_id,
        event: CastAnswer::ProducerSettled { producer, outcome },
    })
}

pub(super) fn settle(
    session_id: u64,
    producer: Option<CastProducerKey>,
    outcome: CastProducerOutcome,
    log: &mut Events<'_>,
) -> Result<()> {
    if let Some(producer) = producer {
        log.send(ClientEvent::World(event(session_id, producer, outcome)))?;
    }
    Ok(())
}

pub(in crate::client::session) fn refused(
    command: &ClientCommand,
    reason: &str,
    log: &mut Events<'_>,
) -> Result<()> {
    if let Some(key) = key(command) {
        settle(
            key.session_id,
            Some(key.event),
            CastProducerOutcome::Refused {
                reason: reason.into(),
            },
            log,
        )?;
    }
    Ok(())
}

pub(super) fn after_state(producer: Option<CastProducerKey>, world: &mut World) {
    if let Some(producer) = producer {
        // hear_received publishes its root before this news. Never log this
        // receipt from observe, ahead of the actual received/local state.
        world.happened(Message::Event(event(
            world.session_id(),
            producer,
            CastProducerOutcome::StatePublished,
        )));
    }
}
