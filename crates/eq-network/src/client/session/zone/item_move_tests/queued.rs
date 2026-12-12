use super::*;

fn queue(protocol: ServerProtocol) -> (Features, World) {
    let mut current = stack(30, 7);
    current.details.id = 12056;
    current.details.weight_tenths = 17;
    let mut first = current.clone();
    first.details.id = 24990;
    first.details.weight_tenths = 29;
    let mut second = current.clone();
    second.details.id = 14751;
    second.details.weight_tenths = 43;
    let (mut features, mut world) = setup(protocol, vec![current]);
    observe(
        protocol,
        &mut features,
        &mut world,
        InventoryUpdate::Cursor(vec![first]),
    );
    observe(
        protocol,
        &mut features,
        &mut world,
        InventoryUpdate::Cursor(vec![second]),
    );
    (features, world)
}

fn destroy(world: &World) -> ClientCommand {
    ClientCommand::Inventory(Stamp::now(world.session_id()).on(InventoryCommand::Destroy(
        Box::new(eq_network_game::inventory::InventoryDestroy {
            revision: world.inventory.revision(),
            item: world.inventory.items()[&InventorySlot::CURSOR].clone(),
        }),
    )))
}

#[test]
fn queued_successors_advance_only_after_each_explicit_current_destroy_send() {
    for protocol in [ServerProtocol::Project1999, ServerProtocol::EqEmu] {
        let (mut features, mut world) = queue(protocol);
        let old = destroy(&world);
        let first = submit(protocol, &mut features, &mut world, &old);
        assert!(first.result.unwrap());
        assert_eq!(first.sent, [eq_network_game::inventory::titanium_destroy()]);
        assert_eq!(
            world.inventory.items()[&InventorySlot::CURSOR].details.id,
            24990
        );
        assert_eq!(world.inventory.queued().count(), 1);
        let before = world.inventory.clone();
        let replay = submit(protocol, &mut features, &mut world, &old);
        assert!(replay.result.unwrap());
        assert_eq!(replay.sent, []);
        assert_eq!(&**world.inventory, &before);
        let fresh = destroy(&world);
        let second = submit(protocol, &mut features, &mut world, &fresh);
        assert!(second.result.unwrap());
        assert_eq!(
            second.sent,
            [eq_network_game::inventory::titanium_destroy()]
        );
        assert_eq!(
            world.inventory.items()[&InventorySlot::CURSOR].details.id,
            14751
        );
        assert_eq!(world.inventory.queued().count(), 0);
        assert_eq!(
            world
                .inventory
                .carried_weight_tenths(eq_network_game::GameDialect::Titanium, 0),
            Ok(89)
        );
    }
}

#[test]
fn failed_current_destroy_send_retains_current_and_queue_without_automatic_retry() {
    use super::super::super::feature::{Out, Sink};
    use eq_network_game::command::EncodedCommand;
    #[derive(Default)]
    struct FailingSink(usize);
    impl Sink for FailingSink {
        fn send(&mut self, _packet: &EncodedCommand) -> Result<()> {
            self.0 += 1;
            anyhow::bail!("Synthetic queued-current send failure")
        }
        fn send_unreliable(&mut self, _packet: &EncodedCommand) -> Result<()> {
            panic!("Destroy requires reliable transport")
        }
        fn last_received_seconds(&self) -> u64 {
            0
        }
    }
    for protocol in [ServerProtocol::Project1999, ServerProtocol::EqEmu] {
        let (mut features, mut world) = queue(protocol);
        let request = destroy(&world);
        let before = world.inventory.clone();
        let mut sink = FailingSink::default();
        let failed = testing::run_on(servers::server_type(protocol).wire(), |out| {
            features.handle(
                &request,
                &mut world,
                &mut Out {
                    now: out.now,
                    sink: &mut sink,
                    log: out.log,
                    wire: out.wire,
                    sender: out.sender,
                },
            )
        });
        assert!(failed.result.is_err());
        assert_eq!(sink.0, 1);
        assert_eq!(&**world.inventory, &before);
        let tick = testing::run_on(servers::server_type(protocol).wire(), |out| {
            features.tick(Instant::now() + Duration::from_millis(500), &mut world, out)
        });
        tick.result.unwrap();
        assert!(!tick
            .sent
            .iter()
            .any(|packet| *packet == eq_network_game::inventory::titanium_destroy()));
        assert_eq!(
            world.inventory.items()[&InventorySlot::CURSOR].details.id,
            12056
        );
        assert_eq!(world.inventory.queued().count(), 2);
    }
}

#[test]
fn equip_with_a_queue_keeps_actor_eligibility_and_moves_only_the_current_item() {
    use eq_network_game::items::{EquipmentRules, ItemBonuses};
    for protocol in [ServerProtocol::Project1999, ServerProtocol::EqEmu] {
        let (mut features, mut world) = queue(protocol);
        let waiting = world
            .inventory
            .queued()
            .map(<[InventoryItem]>::to_vec)
            .collect::<Vec<_>>();
        let mut current = world.inventory.items()[&InventorySlot::CURSOR].clone();
        // Eligibility is synthetic, not metadata for the real item with this ID.
        current.stack_count = None;
        current.details.equipment = Some(EquipmentRules::default());
        current.details.bonuses = Some(ItemBonuses::default());
        current.details.slots = 1 << 13;
        current.details.classes = u32::MAX;
        current.details.races = u32::MAX;
        observe(
            protocol,
            &mut features,
            &mut world,
            InventoryUpdate::Snapshot(vec![current]),
        );
        for group in waiting {
            observe(
                protocol,
                &mut features,
                &mut world,
                InventoryUpdate::Cursor(group),
            );
        }
        let before = world.inventory.clone();
        let unknown_actor = command(&world, 30, 13, MoveQuantity::Whole);
        let refused = submit(protocol, &mut features, &mut world, &unknown_actor);
        assert!(refused.result.unwrap());
        assert_eq!(refused.sent, []);
        assert_eq!(&**world.inventory, &before);
        let mut player = testing::player(7);
        player.class = Some(1);
        player.race = 1;
        player.level = 60;
        world.player.admit(player);
        let equipped = command(&world, 30, 13, MoveQuantity::Whole);
        let output = submit(protocol, &mut features, &mut world, &equipped);
        assert!(output.result.unwrap());
        assert_eq!(
            output.sent,
            [eq_network_game::inventory::titanium_move(
                InventorySlot::CURSOR,
                InventorySlot(13),
                MoveQuantity::Whole
            )
            .unwrap()]
        );
        assert_eq!(
            world.inventory.items()[&InventorySlot(13)].details.id,
            12056
        );
        assert_eq!(
            world.inventory.items()[&InventorySlot::CURSOR].details.id,
            24990
        );
        assert_eq!(world.inventory.queued().count(), 1);
    }
}

#[test]
fn queued_destroys_keep_admission_expiry_revision_death_and_stale_refusers() {
    for protocol in [ServerProtocol::Project1999, ServerProtocol::EqEmu] {
        for case in 0..5 {
            let (mut features, mut world) = queue(protocol);
            let mut command = destroy(&world);
            let ClientCommand::Inventory(request) = &mut command else {
                unreachable!()
            };
            match case {
                0 => request.stamp.session_id += 1,
                1 => request.stamp.created -= Duration::from_secs(2),
                2 => {
                    let item = world.inventory.items()[&InventorySlot::CURSOR].clone();
                    observe(
                        protocol,
                        &mut features,
                        &mut world,
                        InventoryUpdate::Set(vec![item]),
                    );
                }
                3 => world.lifecycle.mark_dead(),
                _ => observe(
                    protocol,
                    &mut features,
                    &mut world,
                    InventoryUpdate::Invalidated,
                ),
            }
            let before = world.inventory.clone();
            let outcome = submit(protocol, &mut features, &mut world, &command);
            assert!(outcome.result.unwrap());
            assert_eq!(outcome.sent, [], "{protocol:?} case {case}");
            assert_eq!(&**world.inventory, &before, "{protocol:?} case {case}");
        }
    }
}
