//! Synthetic bytes through the real wire adapter, ordered receive loop and door owner.
use super::super::{doors::Doors, feature::testing};
use super::*;
use eq_network_game::{
    doors::{Door, DoorUpdate},
    food::AutoEat,
};
use std::{cell::RefCell, rc::Rc};

struct Owner(Rc<RefCell<Doors>>);
impl Feature for Owner {
    fn admit(&mut self, message: &Message, world: &mut World, now: Instant) -> Result<()> {
        self.0.borrow_mut().admit(message, world, now)
    }
    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        self.0.borrow_mut().observe(message, world, out)
    }
    fn admit_received(
        &mut self,
        message: &Message,
        tails: Option<&[[u8; 12]]>,
        world: &mut World,
        now: Instant,
    ) -> Result<()> {
        self.0
            .borrow_mut()
            .admit_received(message, tails, world, now)
    }
    fn observe_received(
        &mut self,
        message: &Message,
        tails: Option<&[[u8; 12]]>,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        self.0
            .borrow_mut()
            .observe_received(message, tails, world, out)
    }
    fn admitted(&mut self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        self.0.borrow_mut().admitted(world, out)
    }

    fn connection_ended(&mut self, world: &mut World) {
        self.0.borrow_mut().connection_ended(world);
    }
}

fn record(id: u8, tail: [u8; 12]) -> [u8; 80] {
    let mut body = [0; 80];
    body[..4].copy_from_slice(b"TEST");
    body[52..54].copy_from_slice(&100_u16.to_le_bytes());
    body[60] = id;
    body[64..68].copy_from_slice(&0x0102_0304_u32.to_le_bytes());
    body[68..].copy_from_slice(&tail);
    body
}

fn setup(ready: bool) -> (Features, World, Rc<RefCell<Doors>>) {
    let server = servers::server_type(crate::client::ServerProtocol::EqEmu);
    let mut features = Features::new(server, "Synthetic", AutoEat::default());
    let owner = Rc::new(RefCell::new(Doors::default()));
    features.provided = vec![Box::new(Owner(owner.clone()))];
    let mut world = World::new(5);
    if ready {
        world.player.admit(testing::player(7));
        *world.admitted.write(&super::OWNER) = Some(Instant::now());
    }
    (features, world, owner)
}

fn receive(
    features: &mut Features,
    world: &mut World,
    opcode: u16,
    body: &[u8],
) -> testing::Outcome<Result<Option<ZoneExit>>> {
    let server = servers::server_type(crate::client::ServerProtocol::EqEmu);
    testing::run_on(server.wire(), |out| {
        let mut unheard = Unheard::new(Stage::Zone);
        let messages = read_received(server.wire(), opcode, body, server.item_rules()).sift(
            &mut unheard,
            server.wire(),
            (opcode, body),
            out.log,
        )?;
        hear_received(messages, features, world, out, true)
    })
}

fn legacy(body: &[u8]) -> Message {
    Message::Event(WorldEvent::Doors(
        eq_network_game::doors::decode(0x4c24, body)
            .unwrap()
            .unwrap(),
    ))
}

#[test]
fn titanium_door_ingress_retains_exact_tail_before_and_after_admission() {
    for ready in [false, true] {
        let (mut features, mut world, owner) = setup(ready);
        let body = record(7, [0x81, 2, 3, 4, 5, 6, 7, 8, 9, 10, 0, 12]);
        let output = receive(&mut features, &mut world, 0x4c24, &body);
        assert!(output.result.unwrap().is_none());
        assert!(output.sent.is_empty());
        assert_eq!(
            owner.borrow().received_tail(7),
            Some(body[68..].try_into().unwrap()),
            "real receive lost the exact door tail"
        );
        assert_eq!(
            owner.borrow().definitions(),
            match legacy(&body) {
                Message::Event(WorldEvent::Doors(update)) => update,
                _ => unreachable!(),
            }
        );
        if ready {
            assert!(matches!(
                output.events.as_slice(),
                [ClientEvent::World(WorldEvent::Doors(_))]
            ));
        } else {
            assert!(output.events.is_empty());
        }
    }
}

#[test]
fn zero_tail_is_present_and_identical_legacy_spawn_clears_only_its_own_facts() {
    let (mut features, mut world, owner) = setup(true);
    receive(
        &mut features,
        &mut world,
        0x4c24,
        &[record(7, [0; 12]), record(8, [2; 12])].concat(),
    )
    .result
    .unwrap();
    assert_eq!(owner.borrow().received_tail(7), Some([0; 12]));
    testing::run(|out| {
        hear(
            vec![legacy(&record(7, [0; 12]))],
            &mut features,
            &mut world,
            out,
            true,
        )
    })
    .result
    .unwrap();
    assert_eq!(owner.borrow().received_tail(7), None);
    assert_eq!(owner.borrow().received_tail(8), Some([2; 12]));
}

#[test]
fn partial_spawn_reuse_empty_move_and_remove_preserve_exact_absence() {
    let (mut features, mut world, owner) = setup(true);
    receive(
        &mut features,
        &mut world,
        0x4c24,
        &[record(7, [1; 12]), record(8, [2; 12])].concat(),
    )
    .result
    .unwrap();
    receive(&mut features, &mut world, 0x700d, &[7, 2])
        .result
        .unwrap();
    assert_eq!(owner.borrow().received_tail(7), Some([1; 12]));
    receive(&mut features, &mut world, 0x4c24, &record(7, [3; 12]))
        .result
        .unwrap();
    receive(&mut features, &mut world, 0x4c24, &[])
        .result
        .unwrap();
    assert_eq!(owner.borrow().received_tail(7), Some([3; 12]));
    assert_eq!(owner.borrow().received_tail(8), Some([2; 12]));
    receive(&mut features, &mut world, 0x77d0, &[])
        .result
        .unwrap();
    receive(&mut features, &mut world, 0x700d, &[7, 2])
        .result
        .unwrap();
    assert_eq!(owner.borrow().received_tail(7), None);
    assert_eq!(owner.borrow().definitions(), DoorUpdate::Spawn(vec![]));
    let (_, _, fresh) = setup(true);
    assert_eq!(fresh.borrow().received_tail(7), None);
}

#[test]
fn malformed_batches_do_not_partially_replace_definitions_or_tails() {
    let (mut features, mut world, owner) = setup(true);
    receive(&mut features, &mut world, 0x4c24, &record(7, [1; 12]))
        .result
        .unwrap();
    let before = owner.borrow().definitions();
    let mut nan = record(8, [9; 12]);
    nan[40..44].copy_from_slice(&f32::NAN.to_le_bytes());
    for body in [
        vec![0; 79],
        record(255, [0; 12]).repeat(501),
        [record(7, [9; 12]), record(7, [8; 12])].concat(),
        [record(7, [8; 12]), nan].concat(),
    ] {
        let output = receive(&mut features, &mut world, 0x4c24, &body);
        output.result.unwrap();
        assert!(output.sent.is_empty());
        assert!(!output
            .events
            .iter()
            .any(|event| matches!(event, ClientEvent::World(WorldEvent::Doors(_)))));
        assert_eq!(owner.borrow().definitions(), before);
        assert_eq!(owner.borrow().received_tail(7), Some([1; 12]));
    }
}

#[test]
fn static_observations_keep_order_without_inventing_a_usable_id() {
    let (mut features, mut world, owner) = setup(true);
    receive(
        &mut features,
        &mut world,
        0x4c24,
        &[record(255, [1; 12]), record(255, [2; 12])].concat(),
    )
    .result
    .unwrap();
    testing::run(|out| {
        hear(
            vec![legacy(&record(255, [0; 12]))],
            &mut features,
            &mut world,
            out,
            true,
        )
    })
    .result
    .unwrap();
    receive(&mut features, &mut world, 0x4c24, &record(255, [3; 12]))
        .result
        .unwrap();
    assert_eq!(
        owner.borrow().static_tails(),
        &[Some([1; 12]), Some([2; 12]), None, Some([3; 12])]
    );
    assert_eq!(owner.borrow().received_tail(255), None);
    let DoorUpdate::Spawn(doors) = owner.borrow().definitions() else {
        panic!("missing table");
    };
    assert_eq!(doors.len(), 4);
}

type SeenTails = Rc<RefCell<Vec<Option<[u8; 12]>>>>;

struct Mixed {
    owner: Rc<RefCell<Doors>>,
    seen: SeenTails,
    local: Option<Message>,
    trigger_on_spawn: bool,
}
impl Feature for Mixed {
    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        _out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if matches!(
            message,
            Message::Event(WorldEvent::Doors(DoorUpdate::Spawn(_)))
        ) {
            self.seen
                .borrow_mut()
                .push(self.owner.borrow().received_tail(7));
        }
        if matches!(
            message,
            Message::Event(WorldEvent::Doors(DoorUpdate::Move { id: 99, .. }))
        ) || (self.trigger_on_spawn
            && matches!(
                message,
                Message::Event(WorldEvent::Doors(DoorUpdate::Spawn(_)))
            ))
        {
            if let Some(local) = self.local.take() {
                world.happened(local);
            }
        }
        Ok(())
    }
}

#[test]
fn front_queued_identical_local_news_cannot_borrow_a_root_receive_origin() {
    for local_first in [false, true] {
        let (mut features, mut world, owner) = setup(true);
        let seen = Rc::new(RefCell::new(Vec::new()));
        let body = record(7, [4; 12]);
        features.provided.push(Box::new(Mixed {
            owner: owner.clone(),
            seen: seen.clone(),
            local: Some(legacy(&body)),
            trigger_on_spawn: !local_first,
        }));
        let server = servers::server_type(crate::client::ServerProtocol::EqEmu);
        let root = read_received(server.wire(), 0x4c24, &body, server.item_rules());
        let trigger = Message::Event(WorldEvent::Doors(DoorUpdate::Move { id: 99, action: 2 }));
        // No production constructor can append an ordinary root to a batch
        // carrying a sidecar. The first case settles the local prefix first;
        // the second makes local news from the actual received root's turn.
        let mut outputs = Vec::new();
        if local_first {
            outputs.push(testing::run(|out| {
                hear(vec![trigger], &mut features, &mut world, out, true)
            }));
            outputs.push(testing::run(|out| {
                hear_received(root, &mut features, &mut world, out, true)
            }));
        } else {
            outputs.push(testing::run(|out| {
                hear_received(root, &mut features, &mut world, out, true)
            }));
            outputs.push(testing::run(|out| {
                hear(vec![trigger], &mut features, &mut world, out, true)
            }));
        }
        let mut events = 0;
        for output in outputs {
            output.result.unwrap();
            assert!(output.sent.is_empty());
            events += output.events.len();
        }
        assert_eq!(
            seen.borrow().as_slice(),
            if local_first {
                &[None, Some([4; 12])]
            } else {
                &[Some([4; 12]), None]
            }
        );
        assert_eq!(events, 3);
    }
}

#[test]
fn other_dialects_and_legacy_literals_never_fabricate_titanium_tails() {
    let (mut features, mut world, owner) = setup(true);
    let body = record(7, [8; 12]);
    let door = Door {
        id: 7,
        model: "TEST".into(),
        position: eq_network_game::world::Position::default(),
        incline: 0,
        size: 100,
        open_type: 0,
        state_at_spawn: 0,
        invert_state: 0,
        parameter: 0x0102_0304,
        action: None,
    };
    testing::run(|out| {
        hear(
            vec![Message::Event(WorldEvent::Doors(DoorUpdate::Spawn(vec![
                door,
            ])))],
            &mut features,
            &mut world,
            out,
            true,
        )
    })
    .result
    .unwrap();
    assert_eq!(owner.borrow().received_tail(7), None);
    // RoF2's real 100-byte decoder has the same base projection, different provenance.
    let mut rof = vec![0; 100];
    rof[..80].copy_from_slice(&body);
    let wire = &super::super::wire::Rof2;
    let server = servers::server_type(crate::client::ServerProtocol::EqEmuRof2);
    testing::run_on(wire, |out| {
        hear_received(
            read_received(wire, 0x7291, &rof, server.item_rules()),
            &mut features,
            &mut world,
            out,
            true,
        )
    })
    .result
    .unwrap();
    assert_eq!(owner.borrow().received_tail(7), None);
    // A counted zlib table of one synthetic44-byte record: TEST, size100, ID7.
    let mac = [
        1, 0, 120, 156, 11, 113, 13, 14, 97, 192, 11, 82, 128, 152, 29, 204, 2, 0, 57, 87, 1, 172,
    ];
    let wire = &super::super::wire::EqMac;
    let server = servers::server_type(crate::client::ServerProtocol::Quarm);
    testing::run_on(wire, |out| {
        hear_received(
            read_received(wire, 0xf741, &mac, server.item_rules()),
            &mut features,
            &mut world,
            out,
            true,
        )
    })
    .result
    .unwrap();
    assert_eq!(owner.borrow().received_tail(7), None);
}

#[test]
fn ended_connection_and_fresh_admission_have_no_previous_tail() {
    let (mut features, mut world, owner) = setup(true);
    receive(&mut features, &mut world, 0x4c24, &record(7, [1; 12]))
        .result
        .unwrap();
    assert_eq!(owner.borrow().received_tail(7), Some([1; 12]));
    let before = owner.borrow().definitions();
    features.connection_ended(&mut world);
    assert_eq!(owner.borrow().received_tail(7), None);
    assert_eq!(
        owner.borrow().definitions(),
        before,
        "retention invalidation changed the ordinary table"
    );
    let (_, _, next) = setup(false);
    assert_eq!(next.borrow().received_tail(7), None);
}

#[test]
fn lifecycle_invalidation_only_forgets_facts_and_cannot_lend_them_to_local_news() {
    let (mut features, mut world, owner) = setup(true);
    let body = record(7, [1; 12]);
    receive(&mut features, &mut world, 0x4c24, &body)
        .result
        .unwrap();
    let before = owner.borrow().definitions();
    let output = testing::run(|out| {
        hear(
            vec![Message::Handoff(vec![])],
            &mut features,
            &mut world,
            out,
            true,
        )
    });
    output.result.unwrap();
    assert_eq!(owner.borrow().received_tail(7), None);
    assert_eq!(owner.borrow().definitions(), before);
    testing::run(|out| hear(vec![legacy(&body)], &mut features, &mut world, out, true))
        .result
        .unwrap();
    assert_eq!(owner.borrow().received_tail(7), None);
}

#[test]
fn staged_records_survive_admission_without_changing_the_host_projection() {
    let (mut features, mut world, owner) = setup(false);
    let body = record(7, [3; 12]);
    let staged = receive(&mut features, &mut world, 0x4c24, &body);
    staged.result.unwrap();
    assert!(staged.events.is_empty());
    assert!(staged.sent.is_empty());
    assert_eq!(owner.borrow().received_tail(7), Some([3; 12]));
    let expected = owner.borrow().definitions();
    world.player.admit(testing::player(7));
    *world.admitted.write(&super::OWNER) = Some(Instant::now());
    let admitted = testing::run(|out| features.admitted(&mut world, out));
    admitted.result.unwrap();
    assert!(admitted.sent.is_empty());
    let [ClientEvent::World(WorldEvent::Doors(update))] = admitted.events.as_slice() else {
        panic!("changed ordinary admission projection");
    };
    assert_eq!(update, &expected);
    assert_eq!(owner.borrow().received_tail(7), Some([3; 12]));
}
