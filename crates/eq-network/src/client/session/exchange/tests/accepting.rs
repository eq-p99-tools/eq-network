use super::*;
use crate::client::session::entities::Spawns;
use eq_network_game::inventory::{Inventory, InventoryUpdate};

fn player_trade() -> World {
    let mut world = beside_npc();
    world.exchange.0 = Some(Exchange {
        with: PLAYER,
        partner: Partner::Player,
        stage: Stage::Open,
    });
    let mut inventory = Inventory::default();
    inventory.apply(InventoryUpdate::Snapshot(vec![testing::item(3000)]));
    *world.inventory = inventory.into();
    world
}

#[test]
fn an_open_player_trade_accepts_after_any_local_partner_spawn_change() {
    for case in 0..6 {
        let mut world = player_trade();
        let mut partner = testing::spawn(PLAYER, SpawnKind::Player);
        match case {
            1 => partner.position.x = exchange::REACH + 1.0,
            2 => partner.position.z = 1000.0,
            3 => partner.invisible = true,
            4 => partner.kind = SpawnKind::Npc,
            _ => (),
        }
        world.spawns.insert(partner);
        if case == 5 {
            *world.spawns = Spawns::default();
        }
        let accept = ClientCommand::Trade(Stamp::now(5).on(TradeCommand::Accept));
        let result = testing::run(|out| Exchanges::titanium().handle(&accept, &mut world, out));
        result.result.unwrap();
        assert_eq!(
            result.sent,
            [exchange::accept(PLAYER).unwrap()],
            "case {case}"
        );
        assert_eq!(result.sent[0].body, [50, 0, 0, 0, 1, 0, 0, 0]);
        assert_eq!(refusals(&result.events), Vec::<String>::new());
        assert_eq!(world.exchange.unwrap().stage, Stage::Accepted);
        assert!(world.inventory.items().contains_key(&InventorySlot(3000)));
        assert_eq!(
            world.coins.cursor.gold, 1,
            "accept is not custody settlement"
        );
    }
}

#[test]
fn titanium_peer_flag_is_bound_to_the_open_player_trade_not_the_routing_word() {
    let mut feature = Exchanges::titanium();
    let mut world = player_trade();
    world.exchange.0.as_mut().unwrap().stage = Stage::Accepted;
    for (flag, expected) in [
        (
            1,
            ExchangeUpdate::Accepted {
                by: u32::from(PLAYER),
            },
        ),
        (0, ExchangeUpdate::AcceptsReset),
    ] {
        let mut body = 7_u32.to_le_bytes().to_vec();
        body.extend_from_slice(&[flag, 0xcc, 0xdd, 0xee]);
        let mut message = news(
            exchange::decode(exchange::ACCEPT_OPCODE, &body)
                .unwrap()
                .unwrap(),
        );
        feature.explain(&mut message, &world, Instant::now());
        assert!(
            matches!(&message, Message::Event(WorldEvent::Exchange(update)) if *update == expected)
        );
        let result = testing::run(|out| feature.observe(&message, &mut world, out));
        result.result.unwrap();
        assert_eq!(result.sent, []);
    }
    assert_eq!(world.exchange.unwrap().stage, Stage::Open);
    world.exchange.0 = None;
    let mut late = news(ExchangeUpdate::AcceptClick {
        target: 7,
        accepted: true,
    });
    feature.explain(&mut late, &world, Instant::now());
    assert!(matches!(late, Message::Dropped(_)));
}

#[test]
fn initial_player_offers_and_npc_accepts_retain_their_checks() {
    for hidden in [false, true] {
        let mut world = beside_npc();
        let mut partner = testing::spawn(PLAYER, SpawnKind::Player);
        if hidden {
            partner.invisible = true;
        } else {
            partner.position.x = exchange::REACH + 1.0;
        }
        world.spawns.insert(partner);
        let result =
            testing::run(|out| Exchanges::titanium().handle(&offer(PLAYER), &mut world, out));
        assert_eq!(result.sent, []);
        assert_eq!(refusals(&result.events).len(), 1);
    }
    let mut world = giving_to_npc();
    let mut npc = testing::spawn(NPC, SpawnKind::Npc);
    npc.position.x = exchange::REACH + 1.0;
    world.spawns.insert(npc);
    let accept = ClientCommand::Trade(Stamp::now(5).on(TradeCommand::Accept));
    let result = testing::run(|out| Exchanges::titanium().handle(&accept, &mut world, out));
    assert_eq!(result.sent, [exchange::cancel(7, NPC).unwrap()]);
    assert_eq!(refusals(&result.events).len(), 1);
}
