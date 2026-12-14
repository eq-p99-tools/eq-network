//! Public message shape and default delegation controls for the private adapter.
use super::*;
use crate::client::session::feature::testing;
use eq_network_game::{doors::DoorUpdate, food::AutoEat};

#[test]
fn private_door_ingress_keeps_legacy_projection_and_existing_rejection_text() {
    let server = servers::server_type(crate::client::ServerProtocol::EqEmu);
    let mut body = [0; 80];
    body[60] = 7;
    body[68..].fill(0x81);
    for body in [&body[..], &[0; 79][..], &[][..]] {
        let old = server.wire().messages(0x4c24, body, server.item_rules());
        let new = read_received(server.wire(), 0x4c24, body, server.item_rules());
        assert_eq!(old.len(), new.messages().len());
        match (&old[0], &new.messages()[0]) {
            (Message::Event(WorldEvent::Doors(a)), Message::Event(WorldEvent::Doors(b))) => {
                assert_eq!(a, b)
            }
            (
                Message::Unreadable { part: a, error: x },
                Message::Unreadable { part: b, error: y },
            ) => {
                assert_eq!(a, b);
                assert_eq!(
                    y,
                    &format!("{x} (opcode=0x4c24, payload_len={})", body.len())
                );
            }
            _ => panic!("changed legacy door projection"),
        }
    }
}

#[test]
fn unrelated_default_delegation_keeps_received_and_local_news_order() {
    struct Listener(std::rc::Rc<std::cell::RefCell<Vec<u8>>>);
    impl Feature for Listener {
        fn observe(
            &mut self,
            message: &Message,
            world: &mut World,
            _out: &mut Out<'_, '_>,
        ) -> Result<()> {
            if let Message::Event(WorldEvent::Doors(update)) = message {
                match update {
                    DoorUpdate::Spawn(_) => {
                        self.0.borrow_mut().push(1);
                        world.happened(Message::Event(WorldEvent::Doors(DoorUpdate::Move {
                            id: 9,
                            action: 2,
                        })));
                    }
                    DoorUpdate::Move { .. } => self.0.borrow_mut().push(2),
                    DoorUpdate::RemoveAll => self.0.borrow_mut().push(3),
                }
            }
            Ok(())
        }
    }
    let server = servers::server_type(crate::client::ServerProtocol::EqEmu);
    let mut features = Features::new(server, "Synthetic", AutoEat::default());
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    features.provided = vec![Box::new(Listener(seen.clone()))];
    let mut world = World::new(5);
    world.player.admit(testing::player(7));
    *world.admitted.write(&super::OWNER) = Some(Instant::now());
    let messages = read_received(server.wire(), 0x4c24, &[], server.item_rules());
    let output = testing::run(|out| hear_received(messages, &mut features, &mut world, out, true));
    output.result.unwrap();
    assert!(output.sent.is_empty());
    let next = testing::run(|out| {
        hear(
            vec![Message::Event(WorldEvent::Doors(DoorUpdate::RemoveAll))],
            &mut features,
            &mut world,
            out,
            true,
        )
    });
    next.result.unwrap();
    assert!(next.sent.is_empty());
    assert_eq!(*seen.borrow(), [1, 2, 3]);
    assert!(matches!(
        output.events.as_slice(),
        [
            ClientEvent::World(WorldEvent::Doors(DoorUpdate::Spawn(_))),
            ClientEvent::World(WorldEvent::Doors(DoorUpdate::Move { .. }))
        ]
    ));
}

#[test]
fn ordinary_wire_batch_keeps_the_original_message_buffer_and_capacity() {
    use super::super::wire::Wire;
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Ordinary {
        pointer: AtomicUsize,
        capacity: AtomicUsize,
    }
    impl Wire for Ordinary {
        fn window_closes(&self) -> eq_network_game::exchange::WindowCloses {
            Wire::window_closes(&super::super::wire::Titanium)
        }

        fn reaches(&self) -> &'static eq_network_game::reach::Reaches {
            Wire::reaches(&super::super::wire::Titanium)
        }

        fn update_counter(&self) -> eq_network_game::movement::UpdateCounter {
            Wire::update_counter(&super::super::wire::Titanium)
        }

        fn dialect(&self) -> eq_network_game::GameDialect {
            eq_network_game::GameDialect::Titanium
        }
        fn messages(
            &self,
            _opcode: u16,
            _body: &[u8],
            _rules: eq_network_game::inventory::ItemRules,
        ) -> Vec<Message> {
            let mut messages = Vec::with_capacity(8);
            messages.push(Message::LoggedOut);
            self.pointer
                .store(messages.as_ptr() as usize, Ordering::Relaxed);
            self.capacity.store(messages.capacity(), Ordering::Relaxed);
            messages
        }
    }
    let wire = Ordinary {
        pointer: AtomicUsize::new(0),
        capacity: AtomicUsize::new(0),
    };
    let rules = servers::server_type(crate::client::ServerProtocol::EqEmu).item_rules();
    let (messages, tails) = wire.received(0, &[], rules).parts();
    assert_eq!(
        messages.as_ptr() as usize,
        wire.pointer.load(Ordering::Relaxed)
    );
    assert_eq!(messages.capacity(), wire.capacity.load(Ordering::Relaxed));
    assert!(tails.is_none());
    assert!(matches!(messages.as_slice(), [Message::LoggedOut]));
}
