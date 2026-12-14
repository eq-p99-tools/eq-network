//! One receive batch; only a validated single Titanium spawn root has a sidecar.
use super::super::{coverage::Unheard, wire::Wire};
use crate::client::Events;
use anyhow::Result;
use eq_network_game::{
    doors::{titanium::records, DoorUpdate},
    message::{Message, Part},
    world::WorldEvent,
};

/// The retained tail array, allocated only for a validated spawn.
type Tails = Box<[[u8; 12]]>;

/// The original message vector, with no per-message wrapper or ordinary allocation.
pub(in crate::client::session) struct Received {
    messages: Vec<Message>,
    tails: Option<Tails>,
}

impl Received {
    pub(in crate::client::session) fn ordinary(messages: Vec<Message>) -> Self {
        Self {
            messages,
            tails: None,
        }
    }

    /// The only sidecar constructor creates exactly one validated root.
    pub(in crate::client::session) fn titanium_spawn(body: &[u8]) -> Self {
        match records::decode(body) {
            Ok(records) => {
                let (doors, tails): (Vec<_>, Vec<_>) =
                    records.into_iter().map(records::Record::into_parts).unzip();
                Self {
                    messages: vec![Message::Event(WorldEvent::Doors(DoorUpdate::Spawn(doors)))],
                    tails: Some(tails.into_boxed_slice()),
                }
            }
            Err(error) => Self::ordinary(vec![Message::Unreadable {
                part: Part::World,
                error: error.to_string(),
            }]),
        }
    }

    pub(in crate::client::session) fn messages(&self) -> &[Message] {
        &self.messages
    }

    pub(in crate::client::session) fn messages_mut(&mut self) -> &mut [Message] {
        &mut self.messages
    }

    /// The unchanged sift moves each known message through untouched; only
    /// `UnknownKind` can be dropped. The sidecar's single root is a validated
    /// `Doors` event, never `UnknownKind`. No local news is made at this stage.
    pub(in crate::client::session) fn sift(
        mut self,
        unheard: &mut Unheard,
        wire: &dyn Wire,
        packet: (u16, &[u8]),
        log: &mut Events<'_>,
    ) -> Result<Self> {
        self.messages = unheard.sift(wire, packet, self.messages, log)?;
        Ok(self)
    }

    pub(in crate::client::session) fn parts(self) -> (Vec<Message>, Option<Tails>) {
        (self.messages, self.tails)
    }
}
