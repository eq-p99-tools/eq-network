//! Private receive provenance; local news never carries these observations.
use eq_network_game::{
    doors::{titanium::records, DoorUpdate},
    message::{Message, Part},
    world::WorldEvent,
};

/// Only a received spawn allocates metadata; other messages carry an empty boxed-slice slot.
pub(in crate::client::session) struct Received {
    pub(in crate::client::session) message: Message,
    tails: Option<Box<[[u8; 12]]>>,
}

impl From<Message> for Received {
    fn from(message: Message) -> Self {
        Self {
            message,
            tails: None,
        }
    }
}

impl std::borrow::Borrow<Message> for Received {
    fn borrow(&self) -> &Message {
        &self.message
    }
}

impl Received {
    /// Decodes once; definitions and tails leave the validator together.
    pub(in crate::client::session) fn titanium_spawn(body: &[u8]) -> Self {
        match records::decode(body) {
            Ok(records) => {
                let (doors, tails): (Vec<_>, Vec<_>) =
                    records.into_iter().map(records::Record::into_parts).unzip();
                Self {
                    message: Message::Event(WorldEvent::Doors(DoorUpdate::Spawn(doors))),
                    tails: Some(tails.into_boxed_slice()),
                }
            }
            Err(error) => Message::Unreadable {
                part: Part::World,
                error: error.to_string(),
            }
            .into(),
        }
    }

    pub(in crate::client::session) fn parts(self) -> (Message, Option<Box<[[u8; 12]]>>) {
        (self.message, self.tails)
    }
}
