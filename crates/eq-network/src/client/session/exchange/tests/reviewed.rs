use super::*;
use eq_network_game::{
    exchange::{ObservedOffer, TradeReview},
    inventory::{Inventory, InventoryUpdate},
    money::Wallet,
    world::Coins,
};

fn window() -> World {
    let mut world = beside_npc();
    world.exchange.0 = Some(Exchange {
        with: PLAYER,
        partner: Partner::Player,
        stage: Stage::Open,
    });
    let mut inventory = Inventory::default();
    inventory.apply(InventoryUpdate::Snapshot(vec![testing::item(3000)]));
    *world.inventory = inventory.into();
    *world.coins = Wallet {
        given: Coins::from_copper(1000),
        offered: Coins::from_copper(1500),
        ..Wallet::default()
    }
    .into();
    world
}

fn submit(
    feature: &mut Exchanges,
    world: &mut World,
    command: TradeCommand,
) -> testing::Outcome<Result<()>> {
    let request = ClientCommand::Trade(Stamp::now(5).on(command));
    testing::run(|out| feature.handle(&request, world, out))
}

fn review(feature: &mut Exchanges, world: &mut World) -> Box<TradeReview> {
    let output = submit(feature, world, TradeCommand::Review { with_id: PLAYER });
    output.result.unwrap();
    assert_eq!(output.sent, []);
    let event = output.events.into_iter().find_map(|event| match event {
        ClientEvent::World(WorldEvent::TradeAnswer(Admitted {
            session_id: 5,
            event: TradeAnswer::Reviewed(terms),
        })) => Some(terms),
        _ => None,
    });
    event.expect("a complete trade review")
}

fn click(review_id: u64) -> TradeCommand {
    TradeCommand::AcceptReviewed {
        with_id: PLAYER,
        review_id,
    }
}

fn peer_item() -> WorldEvent {
    let mut item = testing::item(3034);
    item.details.id = 73;
    item.stack_count = Some(2);
    WorldEvent::Exchange(ExchangeUpdate::Offered {
        index: 3,
        item: Box::new(item),
    })
}

fn hear(feature: &mut Exchanges, world: &mut World, event: WorldEvent) {
    let output = testing::run(|out| feature.observe(&Message::Event(event), world, out));
    output.result.unwrap();
}

#[test]
fn reviewed_click_covers_both_sides_and_sends_only_once() {
    let mut feature = Exchanges::titanium();
    let mut world = window();
    hear(&mut feature, &mut world, peer_item());
    let terms = review(&mut feature, &mut world);
    assert_eq!(terms.mine[0].unwrap().item_id, 42);
    assert_eq!(terms.theirs[3].unwrap().item_id, 73);
    assert_eq!(terms.theirs[3].unwrap().stack_count, Some(2));
    assert_eq!(terms.given.total_copper(), 1000);
    assert_eq!(terms.offered.total_copper(), 1500);
    assert_eq!(terms.worker_revision, world.inventory.revision());
    let accepted = submit(&mut feature, &mut world, click(terms.review_id));
    accepted.result.unwrap();
    assert_eq!(accepted.sent, [exchange::accept(PLAYER).unwrap()]);
    world.exchange.0.as_mut().unwrap().stage = Stage::Open;
    let replay = submit(&mut feature, &mut world, click(terms.review_id));
    replay.result.unwrap();
    assert_eq!(replay.sent, []);
    assert_eq!(world.exchange.unwrap().stage, Stage::Open);
}

#[test]
fn reviewed_click_fails_after_any_offer_inventory_or_window_change() {
    for change in 0..10 {
        let mut feature = Exchanges::titanium();
        let mut world = window();
        hear(&mut feature, &mut world, peer_item());
        let before = review(&mut feature, &mut world);
        match change {
            0 => hear(&mut feature, &mut world, peer_item()),
            1 => hear(
                &mut feature,
                &mut world,
                WorldEvent::Exchange(ExchangeUpdate::Withdrawn { index: 3 }),
            ),
            2 => hear(
                &mut feature,
                &mut world,
                WorldEvent::Exchange(ExchangeUpdate::AcceptsReset),
            ),
            3 => {
                *world.coins = Wallet {
                    given: Coins::from_copper(999),
                    offered: before.offered,
                    ..Wallet::default()
                }
                .into();
            }
            4 => {
                *world.coins = Wallet {
                    given: before.given,
                    offered: Coins::from_copper(1499),
                    ..Wallet::default()
                }
                .into();
            }
            5 => {
                let mut inventory = Inventory::default();
                inventory.apply(InventoryUpdate::Snapshot(vec![testing::item(3000)]));
                inventory.apply(InventoryUpdate::Set(vec![testing::item(3000)]));
                *world.inventory = inventory.into();
            }
            6 => world.exchange.0.as_mut().unwrap().with = NPC,
            7 => {
                let _ = review(&mut feature, &mut world);
            }
            8 => {
                submit(&mut feature, &mut world, TradeCommand::Cancel)
                    .result
                    .unwrap();
                world = window();
            }
            _ => hear(&mut feature, &mut world, WorldEvent::Despawn(PLAYER)),
        }
        let output = submit(&mut feature, &mut world, click(before.review_id));
        output.result.unwrap();
        assert_eq!(output.sent, [], "case {change}");
        assert!(
            output.events.iter().any(|event| matches!(
                event,
                ClientEvent::World(WorldEvent::TradeAnswer(Admitted {
                    session_id: 5,
                    event: TradeAnswer::ReviewRefused { .. }
                }))
            )),
            "case {change}"
        );
    }
}

#[test]
fn reviewed_offer_refuses_changed_coins_and_cursor() {
    let mut world = beside_npc();
    let mut inventory = Inventory::default();
    inventory.apply(InventoryUpdate::Snapshot(Vec::new()));
    *world.inventory = inventory.into();
    let mut feature = Exchanges::titanium();
    let expected = ObservedOffer {
        with_id: NPC,
        partner: Partner::Npc,
        name: "Spawn 42".to_owned(),
        worker_revision: world.inventory.revision(),
        cursor: None,
        coins: world.coins.cursor,
    };
    for stale in [
        ObservedOffer {
            coins: Coins::default(),
            ..expected.clone()
        },
        ObservedOffer {
            worker_revision: 0,
            ..expected.clone()
        },
        ObservedOffer {
            name: "Changed".to_owned(),
            ..expected.clone()
        },
    ] {
        let result = submit(&mut feature, &mut world, TradeCommand::OfferObserved(stale));
        result.result.unwrap();
        assert_eq!(result.sent, []);
    }
    let result = submit(
        &mut feature,
        &mut world,
        TradeCommand::OfferObserved(expected),
    );
    result.result.unwrap();
    assert_eq!(result.sent, [exchange::request(7, NPC).unwrap()]);
}

#[test]
fn a_review_expires_and_cannot_be_used_in_a_new_session() {
    let mut feature = Exchanges::titanium();
    let world = window();
    let now = Instant::now();
    let terms = feature.reviews.read(&world, PLAYER, now).unwrap();
    assert!(!feature.reviews.take(
        &world,
        PLAYER,
        terms.review_id,
        now + Duration::from_secs(15)
    ));
    let terms = feature.reviews.read(&world, PLAYER, now).unwrap();
    assert!(!Exchanges::titanium()
        .reviews
        .take(&world, PLAYER, terms.review_id, now));
    assert!(!feature
        .reviews
        .take(&World::new(6), PLAYER, terms.review_id, now));
}
