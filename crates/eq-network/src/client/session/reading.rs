//! Reading books and notes. The session asks for the text a carried item
//! names, and refuses an item that is not readable; servers answer with the
//! text only when they have it, so an unknown text gets no answer.
use super::{
    feature::{Feature, Handled, Out, Refused, World},
    ClientCommand,
};
use anyhow::Result;
use eq_network_game::request::Request;
use eq_network_game::{items::ItemCommand, stamp::Stamped};

/// Asks for the texts of the player's books and notes.
pub(super) struct Reading;

impl Feature for Reading {
    fn capabilities(&self) -> Vec<crate::world::Capability> {
        vec![crate::world::Capability::Reading]
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(
            command,
            ClientCommand::Item(Stamped {
                command: ItemCommand::Read { .. },
                ..
            })
        )
    }

    #[expect(
        clippy::match_same_arms,
        reason = "each RoF2 arm stays its own until a read of its program replaces it (6.489)"
    )]
    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        let ClientCommand::Item(Stamped {
            command:
                ItemCommand::Read {
                    selection,
                    revision,
                    ..
                },
            ..
        }) = command
        else {
            return Ok(());
        };
        let prepare = || -> Result<_, Refused> {
            Refused::unless(
                world.inventory.received() && !world.inventory.stale(),
                "Wait for current inventory before reading",
            )?;
            Refused::unless(
                *revision == world.inventory.revision()
                    || world.inventory.prediction_origins().next().is_none(),
                "Finish the pending item move before reading",
            )?;
            let slot = selection.slot();
            let reads_anywhere = match out.wire.dialect() {
                eq_network_game::GameDialect::Titanium => false,
                // Titanium's, inferred for RoF2 (6.489).
                eq_network_game::GameDialect::Rof2 => false,
                eq_network_game::GameDialect::EqMac => true,
            };
            Refused::unless(
                reads_anywhere
                    || slot.is_equipment()
                    || slot.is_carried()
                    || slot == eq_network_game::inventory::InventorySlot::CURSOR
                    || slot.is_in_cursor_bag(),
                "Place the readable item in carried inventory",
            )?;
            let book = selection
                .current_book(&world.inventory)
                .map_err(Refused::by_rule)?;
            out.encode(&Request::ReadBook(book.clone()))
                .map_err(Refused::by_rule)
        };
        let packet = prepare()?;
        Ok(out.send(&packet)?)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{feature::testing, ClientEvent};
    use super::*;
    use eq_network_game::stamp::Stamp;
    use eq_network_game::{books::ReadAnswer, stamp::Admitted};
    use eq_network_game::{
        books::{titanium_request, Book, ReadSelection},
        inventory::{Inventory, InventorySlot, InventoryUpdate},
        world::WorldEvent,
    };

    fn read(world: &World, slot: i32) -> ClientCommand {
        ClientCommand::Item(
            Stamp {
                session_id: 5,
                created: std::time::Instant::now(),
            }
            .on(ItemCommand::Read {
                revision: world.inventory.revision(),
                selection: Box::new(
                    ReadSelection::capture(&world.inventory, InventorySlot(slot)).unwrap(),
                ),
            }),
        )
    }

    #[test]
    fn a_carried_note_asks_for_its_text_and_a_replacement_is_refused() {
        let mut world = World::new(5);
        let mut note = testing::item(23);
        note.book = Some(Book {
            file: "CHT_001".into(),
            kind: 0,
        });
        let mut inventory = Inventory::default();
        inventory.apply(InventoryUpdate::Snapshot(vec![
            note.clone(),
            testing::item(24),
        ]));
        *world.inventory = inventory.into();
        let outcome = testing::run(|out| Reading.handle(&read(&world, 23), &mut world, out));
        assert_eq!(
            outcome.sent,
            [titanium_request(note.book.as_ref().unwrap()).unwrap()]
        );
        let command = read(&world, 23);
        let mut inventory = (*world.inventory).clone();
        inventory.apply(InventoryUpdate::Set(vec![testing::item(23)]));
        *world.inventory = inventory.into();
        let outcome = testing::run(|out| Reading.handle(&command, &mut world, out));
        assert_eq!(outcome.sent, [], "unreadable item sent a request");
        assert!(outcome
            .events
            .iter()
            .any(|event| matches!(event, ClientEvent::World(WorldEvent::ReadAnswer(_)))));
    }

    #[test]
    fn eqmac_reading_uses_its_wire_and_refuses_invalid_names_without_losing_inventory() {
        use crate::client::{session::servers, ServerProtocol};
        use eq_network_game::{books::eqmac_request, message::Message};
        for protocol in [ServerProtocol::Takp, ServerProtocol::Quarm] {
            let server = servers::server_type(protocol);
            for kind in [0, 1] {
                let mut note = testing::item(23);
                note.book = Some(Book {
                    file: "SyntheticText".into(),
                    kind,
                });
                let mut world = World::new(5);
                let mut inventory = Inventory::default();
                inventory.apply(InventoryUpdate::Snapshot(vec![
                    note.clone(),
                    testing::item(24),
                ]));
                *world.inventory = inventory.clone().into();
                let output = testing::run_on(server.wire(), |out| {
                    Reading.handle(&read(&world, 23), &mut world, out)
                });
                output.result.unwrap();
                assert_eq!(
                    output.sent,
                    [eqmac_request(note.book.as_ref().unwrap()).unwrap()]
                );
                assert!(
                    matches!(output.events.as_slice(), []),
                    "unexpected local read result: {:?}",
                    output.events
                );
                assert_eq!(world.inventory.items(), inventory.items());
                let text = [vec![kind], b"Synthetic server text\0".to_vec()].concat();
                let replies = server.wire().messages(
                    eq_network_game::books::EQMAC_READ_OPCODE,
                    &text,
                    server.item_rules(),
                );
                assert!(
                    matches!(replies.as_slice(), [Message::Event(WorldEvent::BookText(text))] if text.kind == kind && text.text == "Synthetic server text")
                );
                for slot in [24, 25] {
                    assert!(ReadSelection::capture(&world.inventory, InventorySlot(slot)).is_err());
                }
                note.book.as_mut().unwrap().file = "x".repeat(20);
                inventory.apply(InventoryUpdate::Set(vec![note]));
                *world.inventory = inventory.into();
                let output = testing::run_on(server.wire(), |out| {
                    Reading.handle(&read(&world, 23), &mut world, out)
                });
                output.result.unwrap();
                assert_eq!(output.sent, []);
                assert!(
                    matches!(output.events.as_slice(), [ClientEvent::World(WorldEvent::ReadAnswer(Admitted { session_id: 5, event: ReadAnswer::Refused { reason } })), ClientEvent::Diagnostic(_)] if reason == "not a book a server can find")
                );
            }
        }
    }
}
