use super::super::{ClientEvent, feature::testing};
use super::*;
use eq_network_game::bazaar::BazaarAnswer;
use eq_network_game::bazaar::{BazaarCriteria, BazaarListing};
use eq_network_game::stamp::Admitted;
use eq_network_game::stamp::Stamp;

fn in_bazaar() -> World {
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    *world.zone = (bazaar::ZONE_ID, 0);
    world
}

fn search() -> ClientCommand {
    ClientCommand::Bazaar(Stamp::now(5).on(BazaarCommand::Search {
        criteria: BazaarCriteria {
            name: "Bone Chips".into(),
            ..BazaarCriteria::default()
        },
    }))
}

fn refused(outcome: &testing::Outcome<Result<()>>) -> Option<String> {
    if !outcome.sent.is_empty() {
        return None;
    }
    outcome.events.iter().find_map(|event| match event {
        ClientEvent::World(WorldEvent::BazaarAnswer(Admitted {
            session_id: 5,
            event: BazaarAnswer::Refused { reason },
        })) => Some(reason.clone()),
        _ => None,
    })
}

fn results() -> Message {
    Message::Event(WorldEvent::Bazaar(BazaarEvent::Results(vec![
        BazaarListing {
            trader: Some(312),
            item_id: 1001,
            serial: Some(77),
            name: "Bone Chips".into(),
            count: Some(20),
            price: 1250,
            stat: Some(0),
            listings: None,
        },
    ])))
}

fn done() -> Message {
    Message::Event(WorldEvent::Bazaar(BazaarEvent::SearchDone))
}

#[test]
fn local_search_admission_and_idle_ticks_send_nothing() {
    let mut world = in_bazaar();
    let mut feature = Bazaar::titanium();
    let outcome = testing::run(|out| {
        feature.admitted(&mut world, out)?;
        feature.tick(out.now + WAIT, &mut world, out)
    });
    assert!(outcome.result.is_ok());
    assert!(outcome.sent.is_empty());
    assert!(feature.asked.is_none() && feature.sent.is_none());
}

#[test]
fn a_failed_search_send_does_not_start_a_wait_or_pace() {
    struct Broken;
    impl super::super::feature::Sink for Broken {
        fn send(&mut self, _: &eq_network_game::command::EncodedCommand) -> Result<()> {
            anyhow::bail!("synthetic send failure")
        }

        fn send_unreliable(&mut self, _: &eq_network_game::command::EncodedCommand) -> Result<()> {
            anyhow::bail!("synthetic send failure")
        }

        fn last_received_seconds(&self) -> u64 {
            0
        }
    }

    let mut world = in_bazaar();
    let mut feature = Bazaar::titanium();
    let failed = testing::run(|out| {
        let mut broken = Broken;
        let mut failing = Out {
            now: out.now,
            sink: &mut broken,
            log: &mut *out.log,
            wire: out.wire,
            sender: out.sender,
        };
        feature.handle(&search(), &mut world, &mut failing)
    });
    assert!(failed.result.is_err());
    assert!(failed.sent.is_empty());
    assert!(feature.asked.is_none() && feature.sent.is_none());
    let retry = testing::run(|out| feature.handle(&search(), &mut world, out));
    assert!(retry.result.is_ok());
    assert_eq!(retry.sent.len(), 1);
}

#[test]
fn a_search_goes_only_in_the_bazaar() {
    let mut world = in_bazaar();
    *world.zone = (202, 0);
    let mut feature = Bazaar::titanium();
    let outcome = testing::run(|out| feature.handle(&search(), &mut world, out));
    assert_eq!(
        refused(&outcome).as_deref(),
        Some("You can search only in the Bazaar.")
    );
    assert!(feature.asked.is_none() && feature.sent.is_none());
}

#[test]
fn a_search_goes_as_built_and_its_answer_passes() {
    let mut world = in_bazaar();
    let mut feature = Bazaar::titanium();
    let outcome = testing::run(|out| feature.handle(&search(), &mut world, out));
    assert_eq!(outcome.sent.len(), 1);
    assert_eq!(outcome.sent[0].opcode, bazaar::SEARCH_OPCODE);
    let ClientCommand::Bazaar(Stamped {
        command: BazaarCommand::Search { criteria, .. },
        ..
    }) = search()
    else {
        unreachable!()
    };
    assert_eq!(outcome.sent[0].body, bazaar::search(&criteria).unwrap());
    let mut rows = results();
    feature.explain(&mut rows, &world, Instant::now());
    assert!(matches!(rows, Message::Event(_)));
    // Results alone keep the search in flight; its end frees it.
    assert_eq!(feature.waiting(Instant::now()), Some(Asked::Search));
    let mut end = done();
    feature.explain(&mut end, &world, Instant::now());
    assert!(matches!(end, Message::Event(_)));
    assert!(feature.asked.is_none());
}

#[test]
fn one_search_at_a_time_with_a_floor_between() {
    let mut world = in_bazaar();
    let mut feature = Bazaar::titanium();
    assert_eq!(
        testing::run(|out| feature.handle(&search(), &mut world, out))
            .sent
            .len(),
        1
    );
    // In flight.
    assert_eq!(
        refused(&testing::run(|out| feature.handle(
            &search(),
            &mut world,
            out
        )))
        .as_deref(),
        Some("Wait for the last search to finish.")
    );
    // Ended, but too soon after the last.
    feature.explain(&mut done(), &world, Instant::now());
    assert_eq!(
        refused(&testing::run(|out| feature.handle(
            &search(),
            &mut world,
            out
        )))
        .as_deref(),
        Some("Wait a moment before searching again.")
    );
    let welcome = ClientCommand::Bazaar(Stamp::now(5).on(BazaarCommand::Welcome));
    assert!(
        refused(&testing::run(
            |out| feature.handle(&welcome, &mut world, out)
        ))
        .is_some()
    );
    // Past the floor, the next goes.
    feature.sent = Instant::now().checked_sub(FLOOR);
    let outcome = testing::run(|out| feature.handle(&welcome, &mut world, out));
    assert_eq!(
        (outcome.sent[0].opcode, &outcome.sent[0].body),
        (bazaar::SEARCH_OPCODE, &bazaar::welcome())
    );
    // A lost end frees the search after the wait.
    let mut hello = Message::Event(WorldEvent::Bazaar(BazaarEvent::Welcome {
        traders: 2,
        items: 9,
    }));
    feature.explain(&mut hello, &world, Instant::now());
    assert!(matches!(hello, Message::Event(_)) && feature.asked.is_none());
    feature.sent = Instant::now().checked_sub(FLOOR);
    testing::run(|out| feature.handle(&search(), &mut world, out));
    feature.sent = Instant::now().checked_sub(WAIT);
    feature.asked = feature
        .asked
        .map(|(asked, _)| (asked, feature.sent.unwrap()));
    assert_eq!(
        testing::run(|out| feature.handle(&search(), &mut world, out))
            .sent
            .len(),
        1
    );
}

#[test]
fn a_search_the_codec_refuses_is_refused_in_our_words() {
    let mut world = in_bazaar();
    let mut feature = Bazaar::titanium();
    let long = ClientCommand::Bazaar(Stamp::now(5).on(BazaarCommand::Search {
        criteria: BazaarCriteria {
            name: "a".repeat(64),
            ..BazaarCriteria::default()
        },
    }));
    let outcome = testing::run(|out| feature.handle(&long, &mut world, out));
    assert!(refused(&outcome).is_some_and(|reason| reason.starts_with("Cannot search")));
    assert!(feature.asked.is_none() && feature.sent.is_none());
}

#[test]
fn an_answer_nobody_asked_for_is_withheld_and_a_gap_without_its_body() {
    let mut world = in_bazaar();
    let mut feature = Bazaar::titanium();
    let mut rows = results();
    feature.explain(&mut rows, &world, Instant::now());
    assert!(matches!(rows, Message::Withheld));
    // A welcome while a search is in flight is no answer to it.
    testing::run(|out| feature.handle(&search(), &mut world, out));
    let mut hello = Message::Event(WorldEvent::Bazaar(BazaarEvent::Welcome {
        traders: 2,
        items: 9,
    }));
    feature.explain(&mut hello, &world, Instant::now());
    assert!(matches!(hello, Message::Withheld));
    let told = testing::run(|out| feature.tick(Instant::now(), &mut world, out));
    let gaps: Vec<_> = told
        .events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::Gap(gap) => Some(gap),
            _ => None,
        })
        .collect();
    // The first is told at once; the second, of the same kind, is
    // counted as its repeat.
    assert_eq!(gaps.len(), 1);
    assert_eq!(feature.unasked, Vec::<(usize, Unpassed)>::new());
    assert!(
        gaps.iter()
            .all(|gap| gap.sample.is_none() && gap.opcode == bazaar::SEARCH_OPCODE)
    );
    assert_eq!(gaps[0].min_length, bazaar::ROW_LENGTH);
}

#[test]
fn zoning_or_a_new_admission_forgets_the_search_in_flight() {
    let mut world = in_bazaar();
    let mut feature = Bazaar::titanium();
    testing::run(|out| feature.handle(&search(), &mut world, out));
    testing::run(|out| feature.admitted(&mut world, out));
    assert!(feature.asked.is_none());
    let mut end = done();
    feature.explain(&mut end, &world, Instant::now());
    assert!(matches!(end, Message::Withheld));
}

mod eqmac {
    use super::super::super::{ClientEvent, feature::testing};
    use super::super::*;
    use super::{done, in_bazaar, refused, search};
    use eq_network_game::bazaar::{BazaarCriteria, BazaarListing};
    use eq_network_game::stamp::Stamp;

    fn row(name: &str) -> Message {
        Message::Event(WorldEvent::Bazaar(BazaarEvent::Results(vec![
            BazaarListing {
                trader: None,
                item_id: 13073,
                serial: None,
                name: name.into(),
                count: Some(12),
                price: 1250,
                stat: None,
                listings: Some(1),
            },
        ])))
    }

    fn gaps(outcome: &testing::Outcome<Result<()>>) -> Vec<&crate::client::gaps::Gap> {
        outcome
            .events
            .iter()
            .filter_map(|event| match event {
                ClientEvent::Gap(gap) => Some(&**gap),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_search_goes_in_the_mac_records_only_in_the_bazaar() {
        let mut world = in_bazaar();
        *world.zone = (202, 0);
        let mut feature = Bazaar::eqmac();
        let outcome = testing::run_on(&super::super::super::wire::EqMac, |out| {
            feature.handle(&search(), &mut world, out)
        });
        assert_eq!(
            refused(&outcome).as_deref(),
            Some("You can search only in the Bazaar.")
        );
        *world.zone = (bazaar::ZONE_ID, 0);
        let outcome = testing::run_on(&super::super::super::wire::EqMac, |out| {
            feature.handle(&search(), &mut world, out)
        });
        let ClientCommand::Bazaar(Stamped {
            command: BazaarCommand::Search { criteria, .. },
            ..
        }) = search()
        else {
            unreachable!()
        };
        assert_eq!(
            (outcome.sent[0].opcode, &outcome.sent[0].body),
            (0x1142, &bazaar::eqmac::search(&criteria).unwrap())
        );
        // The floor holds as on Titanium.
        feature.explain(&mut done(), &world, Instant::now());
        let again = testing::run_on(&super::super::super::wire::EqMac, |out| {
            feature.handle(&search(), &mut world, out)
        });
        assert_eq!(
            refused(&again).as_deref(),
            Some("Wait a moment before searching again.")
        );
    }

    #[test]
    fn a_level_bound_is_refused_and_nothing_goes() {
        let mut world = in_bazaar();
        let mut feature = Bazaar::eqmac();
        let bounded = ClientCommand::Bazaar(Stamp::now(5).on(BazaarCommand::Search {
            criteria: BazaarCriteria {
                max_level: Some(50),
                ..BazaarCriteria::default()
            },
        }));
        let outcome = testing::run_on(&super::super::super::wire::EqMac, |out| {
            feature.handle(&bounded, &mut world, out)
        });
        assert!(refused(&outcome).is_some_and(|reason| reason.starts_with("Cannot search")));
        assert!(feature.asked.is_none() && feature.sent.is_none());
    }

    #[test]
    fn each_row_passes_until_the_end_and_rows_past_the_most_are_gaps() {
        let mut world = in_bazaar();
        let mut feature = Bazaar::eqmac();
        testing::run_on(&super::super::super::wire::EqMac, |out| {
            feature.handle(&search(), &mut world, out)
        });
        for _ in 0..bazaar::MOST_ROWS {
            let mut one = row("Bone Chips");
            feature.explain(&mut one, &world, Instant::now());
            assert!(matches!(one, Message::Event(_)));
        }
        let mut past = row("Bone Chips");
        feature.explain(&mut past, &world, Instant::now());
        assert!(matches!(past, Message::Withheld));
        let mut end = done();
        feature.explain(&mut end, &world, Instant::now());
        assert!(matches!(end, Message::Event(_)) && feature.asked.is_none());
        let told = testing::run(|out| feature.tick(Instant::now(), &mut world, out));
        let told = gaps(&told);
        assert_eq!(told.len(), 1);
        assert_eq!(
            (told[0].opcode, told[0].min_length, told[0].sample.is_none()),
            (0x1142, bazaar::eqmac::ROW_LENGTH, true)
        );
        // The next search counts its rows afresh.
        feature.sent = Instant::now().checked_sub(FLOOR);
        testing::run_on(&super::super::super::wire::EqMac, |out| {
            feature.handle(&search(), &mut world, out)
        });
        let mut one = row("Bone Chips");
        feature.explain(&mut one, &world, Instant::now());
        assert!(matches!(one, Message::Event(_)));
    }

    #[test]
    fn an_end_alone_is_an_empty_search_and_an_unasked_end_a_gap() {
        let mut world = in_bazaar();
        let mut feature = Bazaar::eqmac();
        let mut unasked = done();
        feature.explain(&mut unasked, &world, Instant::now());
        assert!(matches!(unasked, Message::Withheld));
        let told = testing::run(|out| feature.tick(Instant::now(), &mut world, out));
        assert_eq!(
            gaps(&told)
                .iter()
                .map(|gap| (gap.opcode, gap.min_length))
                .collect::<Vec<_>>(),
            [(0x1142, bazaar::eqmac::DONE_LENGTH)]
        );
        testing::run_on(&super::super::super::wire::EqMac, |out| {
            feature.handle(&search(), &mut world, out)
        });
        let mut end = done();
        feature.explain(&mut end, &world, Instant::now());
        assert!(matches!(end, Message::Event(_)) && feature.asked.is_none());
    }
}

mod browsing {
    use super::super::super::{ClientEvent, actions, feature::testing};
    use super::super::*;
    use eq_network_game::{
        bazaar::{BazaarAnswer, BazaarListing},
        merchant::MerchantItem,
        stamp::{Admitted, Stamp},
    };

    const TRADER: u16 = 40;

    fn bazaar_world() -> World {
        let mut world = World::new(5);
        *world.own_spawn = Some(7);
        world.player.admit(testing::player(7));
        *world.zone = (bazaar::ZONE_ID, 0);
        world
            .spawns
            .insert(testing::spawn(TRADER, SpawnKind::Player));
        world
    }

    fn event(event: BazaarEvent) -> Message {
        Message::Event(WorldEvent::Bazaar(event))
    }

    /// A browsing feature that saw the trader's sign go on.
    fn signed(world: &World) -> Browsing {
        let mut feature = Browsing::default();
        feature.explain(
            &mut event(BazaarEvent::TraderSign {
                spawn: TRADER,
                on: true,
            }),
            world,
            Instant::now(),
        );
        feature
    }

    fn click() -> ClientCommand {
        ClientCommand::Bazaar(Stamp::now(5).on(BazaarCommand::Browse { trader: TRADER }))
    }

    fn refused(outcome: &testing::Outcome<Result<()>>) -> Option<String> {
        if !outcome.sent.is_empty() {
            return None;
        }
        outcome.events.iter().find_map(|event| match event {
            ClientEvent::World(WorldEvent::BazaarAnswer(Admitted {
                session_id: 5,
                event: BazaarAnswer::Refused { reason },
            })) => Some(reason.clone()),
            _ => None,
        })
    }

    fn ended(outcome: &testing::Outcome<Result<()>>) -> bool {
        outcome.events.iter().any(|event| {
            matches!(
                event,
                ClientEvent::World(WorldEvent::Bazaar(BazaarEvent::BrowseEnded {
                    trader: TRADER
                }))
            )
        })
    }

    fn gaps(outcome: &testing::Outcome<Result<()>>) -> Vec<&crate::client::Gap> {
        outcome
            .events
            .iter()
            .filter_map(|event| match event {
                ClientEvent::Gap(gap) => Some(&**gap),
                _ => None,
            })
            .collect()
    }

    fn view(serial: Option<u32>, price: u32) -> Message {
        Message::MerchantView {
            serial,
            length: 400,
            item: Ok(Box::new(MerchantItem {
                slot: 30,
                price,
                quantity: 1,
                item: testing::item(30),
            })),
        }
    }

    /// A feature browsing the trader, approved.
    fn browsing(world: &mut World) -> Browsing {
        let mut feature = signed(world);
        let outcome = testing::run(|out| feature.handle(&click(), world, out));
        assert_eq!(outcome.sent.len(), 1);
        let mut admitted = event(BazaarEvent::Admitted {
            trader: TRADER,
            approved: true,
        });
        feature.explain(&mut admitted, world, Instant::now());
        assert!(matches!(admitted, Message::Event(_)));
        assert!(feature.browse.is_some());
        feature
    }

    #[test]
    fn a_click_goes_as_built_to_a_signed_trader_in_reach() {
        let mut world = bazaar_world();
        let mut feature = signed(&world);
        let outcome = testing::run(|out| feature.handle(&click(), &mut world, out));
        assert_eq!(
            (outcome.sent[0].opcode, &outcome.sent[0].body[..]),
            (bazaar::BROWSE_OPCODE, &bazaar::browse(TRADER)[..])
        );
        assert_eq!(feature.waiting(Instant::now()), Some(TRADER));
        // A merchant may not open over the click in flight.
        assert_eq!(
            feature.holds(&world, Instant::now()),
            [(Resource::Shopping, "Close the trader's window first")]
        );
        let shop = ClientCommand::Merchant(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(MerchantCommand::Shop {
                merchant_id: 9,
                own_id: 7,
                open: true,
            }),
        );
        assert_eq!(actions::needs(&shop), [Resource::Shopping]);
    }

    #[test]
    fn a_click_is_refused_in_our_words_with_nothing_sent() {
        let reason = |world: &mut World, feature: &mut Browsing| {
            refused(&testing::run(|out| feature.handle(&click(), world, out)))
        };
        let mut world = bazaar_world();
        *world.zone = (202, 0);
        let mut feature = signed(&world);
        assert_eq!(
            reason(&mut world, &mut feature).as_deref(),
            Some("You can browse traders only in the Bazaar.")
        );
        // No sign seen.
        let mut world = bazaar_world();
        let mut unsigned = Browsing::default();
        assert_eq!(
            reason(&mut world, &mut unsigned).as_deref(),
            Some("That player is not a trader.")
        );
        // Out of reach: 20 in 3-D where the merchant reach is unread.
        let mut feature = signed(&world);
        let mut far = testing::spawn(TRADER, SpawnKind::Player);
        far.position.x = 20.5;
        world.spawns.insert(far);
        assert_eq!(
            reason(&mut world, &mut feature).as_deref(),
            Some("That trader is too far away.")
        );
        let mut near = testing::spawn(TRADER, SpawnKind::Player);
        near.position.x = 20.0;
        world.spawns.insert(near);
        // A merchant's window open.
        testing::run(|out| {
            feature.observe(
                &Message::Event(WorldEvent::Merchant(MerchantUpdate::Opened {
                    merchant_id: 9,
                    accepted: true,
                    rate: 1.0,
                })),
                &mut world,
                out,
            )
        });
        assert_eq!(
            reason(&mut world, &mut feature).as_deref(),
            Some("Close the merchant's window first.")
        );
        testing::run(|out| {
            feature.observe(
                &Message::Event(WorldEvent::Merchant(MerchantUpdate::Closed)),
                &mut world,
                out,
            )
        });
        // In flight, then too soon after the last.
        assert!(reason(&mut world, &mut feature).is_none());
        assert_eq!(
            reason(&mut world, &mut feature).as_deref(),
            Some("Wait for the trader to answer.")
        );
        feature.explain(
            &mut event(BazaarEvent::Admitted {
                trader: TRADER,
                approved: false,
            }),
            &world,
            Instant::now(),
        );
        assert_eq!(
            reason(&mut world, &mut feature).as_deref(),
            Some("Wait a moment before clicking again.")
        );
        feature.clicked = Instant::now().checked_sub(CLICK_FLOOR);
        assert!(reason(&mut world, &mut feature).is_none());
    }

    #[test]
    fn a_sign_or_search_counts_only_for_a_known_player() {
        let mut world = bazaar_world();
        world.spawns.insert(testing::spawn(41, SpawnKind::Npc));
        let mut feature = Browsing::default();
        for spawn in [41, 99] {
            feature.explain(
                &mut event(BazaarEvent::TraderSign { spawn, on: true }),
                &world,
                Instant::now(),
            );
        }
        assert_eq!(feature.traders, BTreeSet::new());
        let row = |trader| BazaarListing {
            trader,
            item_id: 1001,
            serial: Some(77),
            name: "Bone Chips".into(),
            count: Some(20),
            price: 1250,
            stat: Some(0),
            listings: None,
        };
        // A Mac-era row names no trader out of the zone.
        feature.explain(
            &mut event(BazaarEvent::Results(vec![
                row(Some(TRADER)),
                row(Some(99)),
                row(None),
            ])),
            &world,
            Instant::now(),
        );
        assert_eq!(feature.traders, BTreeSet::from([TRADER]));
        feature.explain(
            &mut event(BazaarEvent::TraderSign {
                spawn: TRADER,
                on: false,
            }),
            &world,
            Instant::now(),
        );
        assert_eq!(feature.traders, BTreeSet::new());
    }

    #[test]
    fn a_refused_admission_opens_nothing() {
        let mut world = bazaar_world();
        let mut feature = signed(&world);
        testing::run(|out| feature.handle(&click(), &mut world, out));
        let mut answer = event(BazaarEvent::Admitted {
            trader: TRADER,
            approved: false,
        });
        feature.explain(&mut answer, &world, Instant::now());
        assert!(matches!(answer, Message::Event(_)));
        assert!(feature.browse.is_none() && feature.click.is_none());
        // Items after it stay the merchant's.
        let mut item = view(Some(90), 1250);
        feature.explain(&mut item, &world, Instant::now());
        assert!(matches!(item, Message::MerchantView { .. }));
    }

    #[test]
    fn the_list_follows_the_server_and_merchant_packets_stay_outside() {
        let mut world = bazaar_world();
        let mut feature = browsing(&mut world);
        let mut item = view(Some(90), 1250);
        feature.explain(&mut item, &world, Instant::now());
        let Message::Event(WorldEvent::Bazaar(BazaarEvent::Listed(listing))) = &item else {
            panic!("listed: {item:?}");
        };
        assert_eq!(
            (listing.trader, listing.serial, listing.price, listing.count),
            (TRADER, 90, 1250, 1)
        );
        // A price cut replaces the entry.
        let mut cut = view(Some(90), 1000);
        feature.explain(&mut cut, &world, Instant::now());
        assert!(
            matches!(&cut, Message::Event(WorldEvent::Bazaar(BazaarEvent::Listed(l))) if l.price == 1000)
        );
        assert_eq!(feature.browse.as_ref().unwrap().list[&90], (1000, 1));
        // Removed by OP_TraderDelItem, then by price 0.
        let mut gone = Message::MerchantScoped {
            merchant_id: 0,
            update: MerchantUpdate::Removed { slot: 90 },
        };
        feature.explain(&mut gone, &world, Instant::now());
        assert!(matches!(
            gone,
            Message::Event(WorldEvent::Bazaar(BazaarEvent::Delisted {
                trader: TRADER,
                serial: 90
            }))
        ));
        feature.explain(&mut view(Some(91), 5), &world, Instant::now());
        let mut zero = view(Some(91), 0);
        feature.explain(&mut zero, &world, Instant::now());
        assert!(matches!(
            zero,
            Message::Event(WorldEvent::Bazaar(BazaarEvent::Delisted { serial: 91, .. }))
        ));
        assert_eq!(feature.browse.as_ref().unwrap().list, BTreeMap::new());
        // Ended, a merchant's packets are the merchant's again.
        let outcome = testing::run(|out| {
            feature.handle(
                &ClientCommand::Bazaar(Stamp::now(5).on(BazaarCommand::EndBrowse)),
                &mut world,
                out,
            )
        });
        assert_eq!(
            (outcome.sent[0].opcode, &outcome.sent[0].body[..]),
            (bazaar::TRADER_OPCODE, &bazaar::end_browse(TRADER)[..])
        );
        assert!(ended(&outcome));
        let mut merchant = view(Some(4), 12);
        feature.explain(&mut merchant, &world, Instant::now());
        super::super::super::inventory::merchant_view(&mut merchant);
        assert!(matches!(
            merchant,
            Message::Event(WorldEvent::Merchant(MerchantUpdate::Item(_)))
        ));
        let mut removal = Message::MerchantScoped {
            merchant_id: 0,
            update: MerchantUpdate::Removed { slot: 4 },
        };
        feature.explain(&mut removal, &world, Instant::now());
        assert!(matches!(removal, Message::MerchantScoped { .. }));
        assert_eq!(
            refused(&testing::run(|out| feature.handle(
                &ClientCommand::Bazaar(Stamp::now(5).on(BazaarCommand::EndBrowse)),
                &mut world,
                out
            )))
            .as_deref(),
            Some("No trader's window is open.")
        );
    }

    #[test]
    fn a_list_past_the_cap_or_unreadable_ends_the_browse_with_its_end() {
        for (overflow, unreadable) in [(true, false), (false, true), (false, false)] {
            let mut world = bazaar_world();
            let mut feature = browsing(&mut world);
            if overflow {
                for serial in 0..80 {
                    feature.explain(&mut view(Some(serial), 10), &world, Instant::now());
                }
                // A known serial is a change, not a new entry.
                feature.explain(&mut view(Some(79), 9), &world, Instant::now());
                assert!(feature.browse.is_some());
            }
            let mut last = if unreadable {
                Message::MerchantView {
                    serial: Some(500),
                    length: 20,
                    item: Err("truncated".into()),
                }
            } else if overflow {
                view(Some(500), 10)
            } else {
                view(None, 10)
            };
            feature.explain(&mut last, &world, Instant::now());
            assert!(matches!(last, Message::Withheld));
            assert!(feature.browse.is_none());
            let outcome = testing::run(|out| feature.tick(Instant::now(), &mut world, out));
            assert_eq!(
                (outcome.sent[0].opcode, &outcome.sent[0].body[..]),
                (bazaar::TRADER_OPCODE, &bazaar::end_browse(TRADER)[..])
            );
            assert!(ended(&outcome));
            let told = gaps(&outcome);
            assert_eq!(told.len(), 1);
            assert!(told[0].sample.is_none());
        }
    }

    #[test]
    fn the_server_or_the_trader_ends_a_browse_without_our_end() {
        type End = fn(&mut Browsing, &mut World) -> testing::Outcome<Result<()>>;
        let ends: [End; 3] = [
            |feature, world| {
                let mut end = event(BazaarEvent::ShopEnded);
                feature.explain(&mut end, world, Instant::now());
                assert!(matches!(end, Message::Withheld));
                testing::run(|out| feature.observe(&end, world, out))
            },
            |feature, world| {
                let mut off = event(BazaarEvent::TraderSign {
                    spawn: TRADER,
                    on: false,
                });
                feature.explain(&mut off, world, Instant::now());
                testing::run(|out| feature.observe(&off, world, out))
            },
            |feature, world| {
                let gone = Message::Event(WorldEvent::Despawn(TRADER));
                testing::run(|out| feature.observe(&gone, world, out))
            },
        ];
        for end in ends {
            let mut world = bazaar_world();
            let mut feature = browsing(&mut world);
            let outcome = end(&mut feature, &mut world);
            assert_eq!(outcome.sent, Vec::new());
            assert!(ended(&outcome));
            assert!(feature.browse.is_none());
        }
    }

    #[test]
    fn an_admission_nobody_asked_for_is_withheld_and_a_late_approval_ended() {
        let mut world = bazaar_world();
        let mut feature = signed(&world);
        let mut unasked = event(BazaarEvent::Admitted {
            trader: TRADER,
            approved: true,
        });
        feature.explain(&mut unasked, &world, Instant::now());
        assert!(matches!(unasked, Message::Withheld));
        let outcome = testing::run(|out| feature.tick(Instant::now(), &mut world, out));
        assert_eq!(outcome.sent, Vec::new());
        assert_eq!(gaps(&outcome).len(), 1);
        assert!(feature.browse.is_none());
        // A click that stopped waiting: its approval is ended at once.
        testing::run(|out| feature.handle(&click(), &mut world, out));
        feature.click = feature
            .click
            .map(|(trader, _)| (trader, Instant::now().checked_sub(CLICK_WAIT).unwrap()));
        testing::run(|out| feature.tick(Instant::now(), &mut world, out));
        assert_eq!(feature.lapsed, [TRADER]);
        let mut late = event(BazaarEvent::Admitted {
            trader: TRADER,
            approved: true,
        });
        feature.explain(&mut late, &world, Instant::now());
        assert!(matches!(late, Message::Withheld));
        assert!(feature.browse.is_none());
        let outcome = testing::run(|out| feature.tick(Instant::now(), &mut world, out));
        assert_eq!(
            (outcome.sent[0].opcode, &outcome.sent[0].body[..]),
            (bazaar::TRADER_OPCODE, &bazaar::end_browse(TRADER)[..])
        );
        assert!(gaps(&outcome).is_empty() && feature.lapsed.is_empty());
    }

    #[test]
    fn a_zone_change_ends_the_browse_with_our_end_and_keeps_the_click_lapsed() {
        let mut world = bazaar_world();
        let mut feature = browsing(&mut world);
        let mut handoff = Message::Handoff(Vec::default());
        feature.explain(&mut handoff, &world, Instant::now());
        // Paid as the handoff is heard, on this zone's connection.
        let outcome = testing::run(|out| feature.observe(&handoff, &mut world, out));
        assert_eq!(
            (outcome.sent[0].opcode, &outcome.sent[0].body[..]),
            (bazaar::TRADER_OPCODE, &bazaar::end_browse(TRADER)[..])
        );
        assert!(ended(&outcome) && feature.browse.is_none());
        // A click in flight is kept as lapsed, so its late approval is
        // ended even when the zone change was refused.
        let mut world = bazaar_world();
        let mut feature = signed(&world);
        testing::run(|out| feature.handle(&click(), &mut world, out));
        feature.explain(
            &mut Message::Handoff(Vec::default()),
            &world,
            Instant::now(),
        );
        assert_eq!((feature.click, &feature.lapsed[..]), (None, &[TRADER][..]));
        let mut late = event(BazaarEvent::Admitted {
            trader: TRADER,
            approved: true,
        });
        feature.explain(&mut late, &world, Instant::now());
        let outcome = testing::run(|out| feature.tick(Instant::now(), &mut world, out));
        assert_eq!(outcome.sent[0].opcode, bazaar::TRADER_OPCODE);
        // Only a new admission forgets, and sends nothing.
        let mut world = bazaar_world();
        let mut feature = browsing(&mut world);
        let outcome = testing::run(|out| feature.admitted(&mut world, out));
        assert_eq!(outcome.sent, Vec::new());
        assert!(ended(&outcome) && feature.browse.is_none());
    }

    #[test]
    fn the_list_after_a_late_or_unasked_approval_is_withheld_once_as_a_gap() {
        for late in [true, false] {
            let mut world = bazaar_world();
            let mut feature = signed(&world);
            if late {
                testing::run(|out| feature.handle(&click(), &mut world, out));
                feature.give_up_click();
            }
            feature.explain(
                &mut event(BazaarEvent::Admitted {
                    trader: TRADER,
                    approved: true,
                }),
                &world,
                Instant::now(),
            );
            testing::run(|out| feature.tick(Instant::now(), &mut world, out));
            for serial in [90, 91] {
                let mut item = view(Some(serial), 1250);
                feature.explain(&mut item, &world, Instant::now());
                assert!(matches!(item, Message::Withheld));
            }
            let outcome = testing::run(|out| feature.tick(Instant::now(), &mut world, out));
            assert_eq!(gaps(&outcome).len(), 1);
            assert!(gaps(&outcome)[0].sample.is_none());
            // Anything else ends the run: a merchant's item is the
            // merchant's again.
            feature.explain(&mut Message::Withheld, &world, Instant::now());
            let mut merchant = view(Some(4), 12);
            feature.explain(&mut merchant, &world, Instant::now());
            assert!(matches!(merchant, Message::MerchantView { .. }));
        }
    }

    #[test]
    fn a_click_waits_for_a_merchant_asked_to_open() {
        let mut world = bazaar_world();
        let mut feature = signed(&world);
        let shop = |open| {
            ClientCommand::Merchant(
                Stamp {
                    session_id: 5,
                    created: Instant::now(),
                }
                .on(MerchantCommand::Shop {
                    merchant_id: 9,
                    own_id: 7,
                    open,
                }),
            )
        };
        testing::run(|out| feature.notice(&shop(true), &mut world, out));
        assert_eq!(
            refused(&testing::run(|out| feature.handle(
                &click(),
                &mut world,
                out
            )))
            .as_deref(),
            Some("Wait for the merchant to answer.")
        );
        // A refusal answers it.
        testing::run(|out| {
            feature.observe(
                &Message::Event(WorldEvent::Merchant(MerchantUpdate::Opened {
                    merchant_id: 9,
                    accepted: false,
                    rate: 1.0,
                })),
                &mut world,
                out,
            )
        });
        assert!(feature.merchant.is_none() && !feature.shop_waiting(Instant::now()));
        testing::run(|out| feature.notice(&shop(true), &mut world, out));
        testing::run(|out| feature.notice(&shop(false), &mut world, out));
        assert_eq!(
            testing::run(|out| feature.handle(&click(), &mut world, out))
                .sent
                .len(),
            1
        );
    }

    #[test]
    fn a_shop_end_with_no_browse_is_a_gap() {
        let mut world = bazaar_world();
        let mut feature = Browsing::default();
        let mut end = event(BazaarEvent::ShopEnded);
        feature.explain(&mut end, &world, Instant::now());
        assert!(matches!(end, Message::Withheld));
        let outcome = testing::run(|out| feature.tick(Instant::now(), &mut world, out));
        assert_eq!(gaps(&outcome).len(), 1);
        assert!(!ended(&outcome));
    }
}
