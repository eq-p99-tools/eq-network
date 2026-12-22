//! Keyed producer settlement through the real admitted dispatcher and receive loop.
use super::*;
use eq_network_game::{
    bandolier::{BeltItem, BeltUse, BELT_SLOTS},
    knights::KnightAbility,
    spells::{self, CastProducerKey, CastProducerOutcome},
};

fn submit(
    stream: &mut CastStream,
    command: ClientCommand,
) -> testing::Outcome<Result<Option<ZoneExit>>> {
    testing::run_on(stream.server.wire(), |out| {
        apply_commands_now(
            &[command],
            &mut stream.features,
            &mut stream.world,
            out,
            true,
        )
    })
}

fn settlement(
    events: &[ClientEvent],
    key: CastProducerKey,
    outcome: &CastProducerOutcome,
) -> usize {
    events
        .iter()
        .position(|event| {
            matches!(event,
        ClientEvent::World(WorldEvent::CastAnswer(Admitted {
            session_id: 5, event: CastAnswer::ProducerSettled { producer, outcome: actual },
        })) if *producer == key && actual == outcome)
        })
        .expect("exact keyed settlement")
}

fn no_settlement(events: &[ClientEvent]) {
    assert!(!events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::CastAnswer(Admitted {
            event: CastAnswer::ProducerSettled { .. },
            ..
        }))
    )));
}

fn discipline(stream: &mut CastStream, id: u64) -> ClientCommand {
    stream.world.player.corrected().unwrap().disciplines = Some(vec![u32::from(REQUESTED)]);
    ClientCommand::Casting(Stamp::now(5).on(CastCommand::Discipline {
        request_id: id,
        spell_id: u32::from(REQUESTED),
        timer: 1,
        target_id: OWN,
        timed_self: false,
    }))
}

fn knight(stream: &mut CastStream, id: u64) -> ClientCommand {
    stream.world.player.corrected().unwrap().class = Some(5);
    stream.world.player.corrected().unwrap().level = 1;
    stream
        .world
        .spawns
        .insert(testing::spawn(8, eq_network_game::world::SpawnKind::Npc));
    *stream.world.target = crate::client::session::targeting::Target::from(8);
    ClientCommand::Casting(Stamp::now(5).on(CastCommand::KnightAbility {
        request_id: id,
        ability: KnightAbility::HarmTouch,
        target: stream.world.target.state(),
    }))
}

#[test]
fn producer_pending_clear_then_begin_then_settlement_is_ordered() {
    let mut stream = CastStream::new(ServerProtocol::EqEmu, 5);
    let command = stream.click();
    let sent = submit(&mut stream, command);
    sent.result.unwrap();
    assert_eq!(sent.sent.len(), 1);
    no_settlement(&sent.events);
    let output = testing::run(|out| stream.begin(OWN, REQUESTED, out));
    output.result.unwrap();
    let clear = output
        .events
        .iter()
        .position(|event| {
            matches!(
                event,
                ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                    event: CastAnswer::Pending { spell_id: None, .. },
                    ..
                }))
            )
        })
        .unwrap();
    let begin = output
        .events
        .iter()
        .position(|event| {
            matches!(
                event,
                ClientEvent::World(WorldEvent::Spell(SpellUpdate::Began { caster_id: OWN, .. }))
            )
        })
        .unwrap();
    let settled = settlement(
        &output.events,
        CastProducerKey::ItemUse { request_id: 1 },
        &CastProducerOutcome::StatePublished,
    );
    assert!(clear < begin && begin < settled);
    assert!(stream.held());
}

#[test]
fn producer_instant_discipline_settles_after_actual_mana_without_begin() {
    let mut stream = CastStream::new(ServerProtocol::EqEmu, 5);
    let command = discipline(&mut stream, 41);
    let sent = submit(&mut stream, command);
    sent.result.unwrap();
    assert_eq!(sent.sent.len(), 1);
    no_settlement(&sent.events);
    let output = testing::run(|out| stream.mana(REQUESTED, out));
    output.result.unwrap();
    let mana = output
        .events
        .iter()
        .position(|event| {
            matches!(
                event,
                ClientEvent::World(WorldEvent::Spell(SpellUpdate::Mana {
                    keep_casting: false,
                    ..
                }))
            )
        })
        .unwrap();
    assert!(
        mana < settlement(
            &output.events,
            CastProducerKey::Discipline { request_id: 41 },
            &CastProducerOutcome::StatePublished
        )
    );
    assert!(!stream.held());
}

#[test]
fn producer_instant_knight_alias_settles_after_actual_mana_and_not_reuse() {
    let mut stream = CastStream::new(ServerProtocol::EqEmu, 5);
    let command = knight(&mut stream, 42);
    let sent = submit(&mut stream, command);
    sent.result.unwrap();
    assert_eq!(sent.sent.len(), 1);
    assert!(sent
        .events
        .iter()
        .any(|event| matches!(event, ClientEvent::World(WorldEvent::KnightAnswer(_)))));
    no_settlement(&sent.events);
    let output = testing::run(|out| stream.mana(2821, out));
    output.result.unwrap();
    let mana = output
        .events
        .iter()
        .position(|event| {
            matches!(
                event,
                ClientEvent::World(WorldEvent::Spell(SpellUpdate::Mana { spell_id: 2821, .. }))
            )
        })
        .unwrap();
    assert!(
        mana < settlement(
            &output.events,
            CastProducerKey::KnightAbility { request_id: 42 },
            &CastProducerOutcome::StatePublished
        )
    );
    assert!(!stream.held());
}

#[test]
fn producer_ack_expiry_reports_keyed_uncertainty_after_legacy_notice() {
    let mut stream = CastStream::new(ServerProtocol::EqEmu, 5);
    let command = stream.click();
    submit(&mut stream, command).result.unwrap();
    let output = testing::run(|out| {
        stream
            .features
            .tick(out.now + Duration::from_secs(6), &mut stream.world, out)
    });
    output.result.unwrap();
    let legacy = output
        .events
        .iter()
        .position(|event| {
            matches!(
                event,
                ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                    event: CastAnswer::RequestUnconfirmed { .. },
                    ..
                }))
            )
        })
        .unwrap();
    assert!(
        legacy
            < settlement(
                &output.events,
                CastProducerKey::ItemUse { request_id: 1 },
                &CastProducerOutcome::Unconfirmed
            )
    );
    assert!(!stream.held());
}

#[test]
fn producer_resource_refusal_settles_only_the_second_key() {
    let mut stream = CastStream::new(ServerProtocol::EqEmu, 5);
    let first = stream.click();
    let mut second = first.clone();
    let ClientCommand::Inventory(Stamped {
        command: InventoryCommand::Use(request),
        ..
    }) = &mut second
    else {
        unreachable!()
    };
    request.request_id = 2;
    submit(&mut stream, first).result.unwrap();
    let refused = submit(&mut stream, second);
    refused.result.unwrap();
    assert_eq!(refused.sent.len(), 0);
    assert!(refused.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::CastAnswer(Admitted {
            event: CastAnswer::ProducerSettled {
                producer: CastProducerKey::ItemUse { request_id: 2 },
                outcome: CastProducerOutcome::Refused { .. },
            },
            ..
        }))
    )));
    assert!(stream.held());
    let result = testing::run(|out| stream.mana(REQUESTED, out));
    result.result.unwrap();
    settlement(
        &result.events,
        CastProducerKey::ItemUse { request_id: 1 },
        &CastProducerOutcome::StatePublished,
    );
}

#[test]
fn producer_manual_item_belt_knight_and_discipline_refusals_keep_exact_identity() {
    for kind in 0..4 {
        let mut stream = CastStream::new(ServerProtocol::EqEmu, 5);
        let (command, key) = match kind {
            0 => {
                let mut command = stream.click();
                let ClientCommand::Inventory(Stamped {
                    command: InventoryCommand::Use(request),
                    ..
                }) = &mut command
                else {
                    unreachable!()
                };
                request.revision = u64::MAX;
                (command, CastProducerKey::ItemUse { request_id: 1 })
            }
            1 => (
                ClientCommand::Inventory(Stamp::now(5).on(InventoryCommand::UseBelt(BeltUse {
                    request_id: 11,
                    belt_slot: 0,
                    target_id: OWN,
                    installed_class_spell: None,
                }))),
                CastProducerKey::BeltUse { request_id: 11 },
            ),
            2 => {
                let command = knight(&mut stream, 12);
                stream.world.player.corrected().unwrap().class = Some(1);
                (command, CastProducerKey::KnightAbility { request_id: 12 })
            }
            _ => {
                let command = discipline(&mut stream, 13);
                stream.world.player.corrected().unwrap().disciplines = None;
                (command, CastProducerKey::Discipline { request_id: 13 })
            }
        };
        let output = submit(&mut stream, command);
        output.result.unwrap();
        assert_eq!(output.sent.len(), 0);
        assert!(output.events.iter().any(|event| matches!(event,
            ClientEvent::World(WorldEvent::CastAnswer(Admitted { session_id: 5,
                event: CastAnswer::ProducerSettled { producer, outcome: CastProducerOutcome::Refused { reason } },
            })) if *producer == key && !reason.is_empty())));
        assert!(!stream.held());
    }
}

#[test]
fn producer_stale_and_old_admission_refusals_keep_request_stamp() {
    for (admission, age) in [(4, Duration::ZERO), (5, Duration::from_secs(2))] {
        let mut stream = CastStream::new(ServerProtocol::EqEmu, 5);
        let mut command = stream.click();
        let ClientCommand::Inventory(Stamped { stamp, .. }) = &mut command else {
            unreachable!()
        };
        stamp.session_id = admission;
        stamp.created = Instant::now().checked_sub(age).unwrap();
        let output = submit(&mut stream, command);
        output.result.unwrap();
        assert_eq!(output.sent.len(), 0);
        assert!(output.events.iter().any(|event| matches!(event,
            ClientEvent::World(WorldEvent::CastAnswer(Admitted { session_id,
                event: CastAnswer::ProducerSettled { producer: CastProducerKey::ItemUse { request_id: 1 }, outcome: CastProducerOutcome::Refused { .. } },
            })) if *session_id == admission)));
    }
}

#[test]
fn producer_wrong_refresh_and_unmatched_mana_never_settle() {
    let mut stream = CastStream::new(ServerProtocol::EqEmu, 5);
    let command = stream.click();
    submit(&mut stream, command).result.unwrap();
    let output = testing::run(|out| {
        stream.mana(UNRELATED, out)?;
        stream.hear(
            vec![Message::Event(WorldEvent::Spell(SpellUpdate::BarRefresh {
                slot: 0,
                spell_id: u32::from(REQUESTED),
                reduction_ms: 0,
            }))],
            out,
        )
    });
    output.result.unwrap();
    no_settlement(&output.events);
    assert!(stream.held());
    let result = testing::run(|out| stream.mana(REQUESTED, out));
    result.result.unwrap();
    settlement(
        &result.events,
        CastProducerKey::ItemUse { request_id: 1 },
        &CastProducerOutcome::StatePublished,
    );
}

/// An item's own song, then a belt item whose cast starts while the song is
/// kept.
fn song_clicks(stream: &mut CastStream) -> (ClientCommand, ClientCommand) {
    stream.features.provided[0] = Box::new(
        crate::client::session::casting::Casting::with_titanium_combat(
            true,
            Duration::from_secs(4300),
        )
        .with_belt_use(),
    );
    stream.world.player.corrected().unwrap().class = Some(8);
    let mut first = stream.click();
    let ClientCommand::Inventory(Stamped {
        command: InventoryCommand::Use(request),
        ..
    }) = &mut first
    else {
        unreachable!()
    };
    request.installed_class_spell = Some(true);
    let item_id = stream.world.inventory.items()[&request.slot].details.id;
    let mut belt: [Option<BeltItem>; BELT_SLOTS] = Default::default();
    belt[0] = Some(BeltItem {
        item_id,
        icon: 1,
        name: "Belt item".into(),
    });
    *stream.world.belt = Some(Box::new(belt));
    let second = ClientCommand::Inventory(Stamp::now(5).on(InventoryCommand::UseBelt(BeltUse {
        request_id: 2,
        belt_slot: 0,
        target_id: OWN,
        installed_class_spell: Some(true),
    })));
    (first, second)
}

#[test]
fn producer_song_replacement_settles_displaced_same_spell_key_after_new_pending() {
    let mut stream = CastStream::new(ServerProtocol::EqEmu, 5);
    let (first, second) = song_clicks(&mut stream);
    submit(&mut stream, first).result.unwrap();
    let output = submit(&mut stream, second);
    output.result.unwrap();
    assert_eq!(output.sent.len(), 1);
    let pending = output
        .events
        .iter()
        .position(|event| {
            matches!(
                event,
                ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                    event: CastAnswer::Pending {
                        spell_id: Some(_),
                        ..
                    },
                    ..
                }))
            )
        })
        .unwrap();
    assert!(
        pending
            < settlement(
                &output.events,
                CastProducerKey::ItemUse { request_id: 1 },
                &CastProducerOutcome::StatePublished
            )
    );
    let result = testing::run(|out| stream.mana(REQUESTED, out));
    result.result.unwrap();
    settlement(
        &result.events,
        CastProducerKey::BeltUse { request_id: 2 },
        &CastProducerOutcome::StatePublished,
    );
}

struct FailedSend;
impl crate::client::session::feature::Sink for FailedSend {
    fn send(&mut self, _: &eq_network_game::command::EncodedCommand) -> Result<()> {
        anyhow::bail!("synthetic send failure")
    }
    fn send_unreliable(&mut self, packet: &eq_network_game::command::EncodedCommand) -> Result<()> {
        self.send(packet)
    }
    fn last_received_seconds(&self) -> u64 {
        0
    }
}

#[test]
fn producer_failed_replacement_send_emits_no_disposition_and_keeps_old_key() {
    let mut stream = CastStream::new(ServerProtocol::EqEmu, 5);
    let (first, second) = song_clicks(&mut stream);
    submit(&mut stream, first).result.unwrap();
    let mut sink = FailedSend;
    let output = testing::run(|out| {
        apply_commands_now(
            &[second],
            &mut stream.features,
            &mut stream.world,
            &mut Out {
                now: out.now,
                sink: &mut sink,
                log: &mut *out.log,
                wire: out.wire,
                sender: out.sender,
            },
            true,
        )
    });
    assert!(output.result.is_err());
    no_settlement(&output.events);
    // Offline inspection of retained custody only; production ends the failed run.
    let result = testing::run(|out| stream.mana(REQUESTED, out));
    result.result.unwrap();
    settlement(
        &result.events,
        CastProducerKey::ItemUse { request_id: 1 },
        &CastProducerOutcome::StatePublished,
    );
}

#[test]
fn producer_failed_pending_callback_never_settles_displaced_key() {
    let mut stream = CastStream::new(ServerProtocol::EqEmu, 5);
    let (first, second) = song_clicks(&mut stream);
    submit(&mut stream, first).result.unwrap();
    let config = crate::client::ClientConfig::new("ACCOUNT", "PASSWORD", "Server", "Tester");
    let mut seen = Vec::new();
    let mut handler = |event| {
        let fail = matches!(
            &event,
            ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                event: CastAnswer::Pending {
                    spell_id: Some(_),
                    ..
                },
                ..
            }))
        );
        seen.push(event);
        anyhow::ensure!(!fail, "synthetic pending callback failure");
        Ok(())
    };
    let mut log = crate::client::Events::new(&config, &mut handler);
    let output = testing::run(|out| {
        apply_commands_now(
            &[second],
            &mut stream.features,
            &mut stream.world,
            &mut Out {
                now: out.now,
                sink: &mut *out.sink,
                log: &mut log,
                wire: out.wire,
                sender: out.sender,
            },
            true,
        )
    });
    assert!(output.result.is_err());
    assert_eq!(output.sent.len(), 1);
    drop(log);
    no_settlement(&seen);
}

struct RejectBegin;
impl crate::client::session::feature::Feature for RejectBegin {
    fn observe(&mut self, message: &Message, _: &mut World, _: &mut Out<'_, '_>) -> Result<()> {
        anyhow::ensure!(
            !matches!(
                message,
                Message::Event(WorldEvent::Spell(SpellUpdate::Began { .. }))
            ),
            "synthetic later observer failure"
        );
        Ok(())
    }
}

#[test]
fn producer_observer_failure_before_root_publication_emits_no_state_published() {
    let mut stream = CastStream::new(ServerProtocol::EqEmu, 5);
    let command = stream.click();
    submit(&mut stream, command).result.unwrap();
    stream.features.provided.push(Box::new(RejectBegin));
    let output = testing::run(|out| stream.begin(OWN, REQUESTED, out));
    assert!(output.result.is_err());
    no_settlement(&output.events);
    assert!(!output.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::Spell(SpellUpdate::Began { .. }))
    )));
}

#[test]
fn producer_eqmac_discipline_reports_no_cast_wait() {
    let mut stream = CastStream::new(ServerProtocol::Takp, 5);
    stream.world.player.corrected().unwrap().class = Some(1);
    let command = ClientCommand::Casting(Stamp::now(5).on(CastCommand::Discipline {
        request_id: 9,
        spell_id: 4503,
        timer: 1,
        target_id: OWN,
        timed_self: true,
    }));
    let output = submit(&mut stream, command);
    output.result.unwrap();
    assert_eq!(output.sent.len(), 1);
    settlement(
        &output.events,
        CastProducerKey::Discipline { request_id: 9 },
        &CastProducerOutcome::NoCastWait,
    );
    assert!(!stream.held());
}

fn gem_press(stream: &CastStream, id: u64) -> ClientCommand {
    let mut command = stream.gem();
    let ClientCommand::Casting(Stamped {
        command: CastCommand::Spell { request_id, .. },
        ..
    }) = &mut command
    else {
        unreachable!()
    };
    *request_id = id;
    command
}

fn send_gem(stream: &mut CastStream, id: u64) {
    let command = gem_press(stream, id);
    let sent = submit(stream, command);
    sent.result.unwrap();
    assert_eq!(sent.sent.len(), 1);
    no_settlement(&sent.events);
    assert!(sent.events.iter().any(|event| matches!(event,
        ClientEvent::World(WorldEvent::CastAnswer(Admitted {
            session_id: 5, event: CastAnswer::Pending { spell_id: Some(spell), gem: Some(0) },
        })) if *spell == u32::from(REQUESTED))));
}

fn one_gem_receipt(events: &[ClientEvent], id: u64, outcome: &CastProducerOutcome) -> usize {
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(
                event,
                ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                    event: CastAnswer::ProducerSettled { .. },
                    ..
                }))
            ))
            .count(),
        1
    );
    settlement(events, CastProducerKey::Gem { request_id: id }, outcome)
}

#[test]
fn gem_receipt_follows_the_pending_clear_and_own_begin() {
    let mut stream = CastStream::new(ServerProtocol::EqEmu, 5);
    send_gem(&mut stream, 11);
    let output = testing::run(|out| stream.begin(OWN, REQUESTED, out));
    output.result.unwrap();
    let clear = output
        .events
        .iter()
        .position(|event| {
            matches!(
                event,
                ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                    session_id: 5,
                    event: CastAnswer::Pending { spell_id: None, .. },
                }))
            )
        })
        .unwrap();
    let began = output
        .events
        .iter()
        .position(|event| {
            matches!(
                event,
                ClientEvent::World(WorldEvent::Spell(SpellUpdate::Began { caster_id: OWN, .. }))
            )
        })
        .unwrap();
    assert!(stream.held());
    assert!(clear < began);
    assert!(began < one_gem_receipt(&output.events, 11, &CastProducerOutcome::StatePublished));
    let end = testing::run(|out| stream.mana(REQUESTED, out));
    end.result.unwrap();
    no_settlement(&end.events);
}

#[test]
fn gem_receipt_follows_instant_mana_without_begin() {
    let mut stream = CastStream::new(ServerProtocol::EqEmu, 5);
    send_gem(&mut stream, 12);
    let output = testing::run(|out| stream.mana(REQUESTED, out));
    output.result.unwrap();
    let mana = output
        .events
        .iter()
        .position(|event| {
            matches!(
                event,
                ClientEvent::World(WorldEvent::Spell(SpellUpdate::Mana {
                    keep_casting: false,
                    ..
                }))
            )
        })
        .unwrap();
    assert!(!stream.held());
    assert!(mana < one_gem_receipt(&output.events, 12, &CastProducerOutcome::StatePublished));
}

fn rejected_gem(stream: &mut CastStream, id: u64) {
    let command = gem_press(stream, id);
    let output = submit(stream, command);
    output.result.unwrap();
    assert_eq!(output.sent.len(), 0);
    let (rejection, reason) = output
        .events
        .iter()
        .enumerate()
        .find_map(|(index, event)| match event {
            ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                session_id: 5,
                event: CastAnswer::Rejected { reason, .. },
            })) => Some((index, reason.clone())),
            _ => None,
        })
        .expect("legacy refusal");
    assert!(
        rejection < one_gem_receipt(&output.events, id, &CastProducerOutcome::Refused { reason })
    );
}

#[test]
fn gem_receipt_for_the_same_spell_refuses_only_the_second_press() {
    let mut stream = CastStream::new(ServerProtocol::EqEmu, 5);
    send_gem(&mut stream, 13);
    assert!(stream.held());
    rejected_gem(&mut stream, 14);
    assert!(stream.held());
    let output = testing::run(|out| stream.mana(REQUESTED, out));
    output.result.unwrap();
    one_gem_receipt(&output.events, 13, &CastProducerOutcome::StatePublished);
}

#[test]
fn gem_receipt_for_a_changed_slot_follows_the_local_refusal() {
    let mut stream = CastStream::new(ServerProtocol::EqEmu, 5);
    stream.world.player.corrected().unwrap().memorized_spells[0] = None;
    rejected_gem(&mut stream, 15);
}

#[test]
fn gem_receipt_for_timeout_is_unconfirmed_even_if_begin_arrives_late() {
    let mut stream = CastStream::new(ServerProtocol::EqEmu, 5);
    send_gem(&mut stream, 16);
    let output = testing::run(|out| {
        stream
            .features
            .tick(out.now + Duration::from_secs(6), &mut stream.world, out)
    });
    output.result.unwrap();
    let notice = output
        .events
        .iter()
        .position(|event| {
            matches!(
                event,
                ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                    session_id: 5,
                    event: CastAnswer::RequestUnconfirmed { .. },
                }))
            )
        })
        .unwrap();
    assert!(!stream.held());
    assert!(notice < one_gem_receipt(&output.events, 16, &CastProducerOutcome::Unconfirmed));
    let late = testing::run(|out| stream.begin(OWN, REQUESTED, out));
    late.result.unwrap();
    no_settlement(&late.events);
    assert!(stream.held());
}

#[test]
fn gem_receipt_for_a_song_stop_follows_singing_clear_without_a_new_cast() {
    let mut stream = CastStream::new(ServerProtocol::EqEmu, 5);
    stream.world.player.corrected().unwrap().class = Some(8);
    send_gem(&mut stream, 17);
    let started = testing::run(|out| stream.begin(OWN, REQUESTED, out));
    started.result.unwrap();
    assert!(started.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::CastAnswer(Admitted {
            session_id: 5,
            event: CastAnswer::Singing { spell_id: Some(_) },
        }))
    )));
    let stop = gem_press(&stream, 18);
    let output = submit(&mut stream, stop);
    output.result.unwrap();
    assert_eq!(output.sent.len(), 1);
    assert!(!output.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::CastAnswer(Admitted {
            event: CastAnswer::Pending {
                spell_id: Some(_),
                ..
            },
            ..
        }))
    )));
    let cleared = output
        .events
        .iter()
        .position(|event| {
            matches!(
                event,
                ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                    session_id: 5,
                    event: CastAnswer::Singing { spell_id: None },
                }))
            )
        })
        .unwrap();
    assert!(cleared < one_gem_receipt(&output.events, 18, &CastProducerOutcome::NoCastWait));
}

#[test]
fn producer_death_and_new_admission_never_resurrect_old_custody() {
    let mut stream = CastStream::new(ServerProtocol::EqEmu, 5);
    let command = stream.click();
    submit(&mut stream, command).result.unwrap();
    let output = testing::run(|out| {
        stream.hear(
            vec![Message::Event(WorldEvent::ZoningAnswer(Admitted {
                session_id: 5,
                event: ZoningAnswer::DeathBind,
            }))],
            out,
        )
    });
    output.result.unwrap();
    no_settlement(&output.events);
    assert!(!stream.held());
    let output = testing::run(|out| stream.mana(REQUESTED, out));
    output.result.unwrap();
    no_settlement(&output.events);
    let mut fresh = CastStream::new(ServerProtocol::EqEmu, 6);
    let output = testing::run(|out| fresh.mana(REQUESTED, out));
    output.result.unwrap();
    no_settlement(&output.events);
    assert!(!fresh.held());
}

#[test]
fn producer_belt_reuses_its_id_and_only_its_refresh_slot_settles() {
    let mut stream = CastStream::new(ServerProtocol::EqEmu, 5);
    // The stock provider deliberately withholds belt use. Exercise the
    // opted-in casting owner here, as in the belt-use tests.
    assert!(!stream
        .features
        .capabilities()
        .contains(&Capability::UsingPotionBelt));
    stream.features.provided = vec![Box::new(
        crate::client::session::casting::Casting::with_titanium_combat(
            true,
            Duration::from_secs(4300),
        )
        .with_cast_stop()
        .with_melody()
        .with_belt_use(),
    )];
    assert!(stream
        .features
        .capabilities()
        .contains(&Capability::UsingPotionBelt));
    let _item = stream.click();
    *stream.world.belt = Some(Box::new([
        Some(BeltItem {
            item_id: 42,
            icon: 1,
            name: "Synthetic item".into(),
        }),
        None,
        None,
        None,
    ]));
    let command = ClientCommand::Inventory(Stamp::now(5).on(InventoryCommand::UseBelt(BeltUse {
        request_id: 1,
        belt_slot: 0,
        target_id: OWN,
        installed_class_spell: None,
    })));
    let sent = submit(&mut stream, command);
    sent.result.unwrap();
    assert_eq!(sent.sent.len(), 1);
    assert_eq!(sent.sent[0].opcode, eq_network_game::inventory::CAST_OPCODE);
    let expected = [
        u32::from(spells::BELT_CAST_SLOT),
        u32::from(REQUESTED),
        22,
        u32::from(OWN),
        0,
    ];
    assert_eq!(
        sent.sent[0].body.as_slice(),
        expected.map(u32::to_le_bytes).as_flattened()
    );
    no_settlement(&sent.events);
    let refresh = |slot| {
        Message::Event(WorldEvent::Spell(SpellUpdate::BarRefresh {
            slot,
            spell_id: u32::from(REQUESTED),
            reduction_ms: 0,
        }))
    };
    let wrong =
        testing::run(|out| stream.hear(vec![refresh(u32::from(spells::ITEM_CAST_SLOT))], out));
    wrong.result.unwrap();
    no_settlement(&wrong.events);
    assert!(stream.held());
    let right =
        testing::run(|out| stream.hear(vec![refresh(u32::from(spells::BELT_CAST_SLOT))], out));
    right.result.unwrap();
    let actual = right
        .events
        .iter()
        .position(|event| {
            matches!(
                event,
                ClientEvent::World(WorldEvent::Spell(SpellUpdate::BarRefresh { .. }))
            )
        })
        .unwrap();
    assert!(
        actual
            < settlement(
                &right.events,
                CastProducerKey::BeltUse { request_id: 1 },
                &CastProducerOutcome::StatePublished
            )
    );
    assert!(!stream.held());
}

#[test]
fn producer_hit_interrupt_settles_only_after_existing_cleared_state() {
    let mut stream = CastStream::new(ServerProtocol::EqEmu, 5);
    let command = stream.click();
    submit(&mut stream, command).result.unwrap();
    let output = testing::run(|out| stream.hear(vec![Message::HitInterrupt], out));
    output.result.unwrap();
    let clear = output
        .events
        .iter()
        .position(|event| {
            matches!(
                event,
                ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                    event: CastAnswer::Cleared { .. },
                    ..
                }))
            )
        })
        .unwrap();
    assert!(
        clear
            < settlement(
                &output.events,
                CastProducerKey::ItemUse { request_id: 1 },
                &CastProducerOutcome::StatePublished
            )
    );
    assert!(!stream.held());
}

#[test]
fn producer_song_stop_settles_its_key_at_once_and_once() {
    let mut stream = CastStream::new(ServerProtocol::EqEmu, 5);
    let (command, _) = song_clicks(&mut stream);
    submit(&mut stream, command).result.unwrap();
    let stop = ClientCommand::Casting(Stamp::now(5).on(CastCommand::StopSong));
    let stopping = submit(&mut stream, stop);
    stopping.result.unwrap();
    assert_eq!(stopping.sent.len(), 1);
    settlement(
        &stopping.events,
        CastProducerKey::ItemUse { request_id: 1 },
        &CastProducerOutcome::Unconfirmed,
    );
    assert!(!stream.held());
    let output = testing::run(|out| stream.begin(OWN, UNRELATED, out));
    output.result.unwrap();
    no_settlement(&output.events);
    let old = testing::run(|out| stream.mana(REQUESTED, out));
    old.result.unwrap();
    no_settlement(&old.events);
    assert!(stream.held());
    let new = testing::run(|out| stream.mana(UNRELATED, out));
    new.result.unwrap();
    no_settlement(&new.events);
    assert!(!stream.held());
}

#[test]
fn producer_missed_note_after_a_stop_of_the_same_song_reaches_the_host_and_settles() {
    let mut stream = CastStream::new(ServerProtocol::EqEmu, 5);
    song_clicks(&mut stream);
    let press = stream.gem();
    submit(&mut stream, press).result.unwrap();
    testing::run(|out| stream.begin(OWN, REQUESTED, out))
        .result
        .unwrap();
    let stop = ClientCommand::Casting(Stamp::now(5).on(CastCommand::StopSong));
    submit(&mut stream, stop).result.unwrap();
    let press = stream.gem();
    submit(&mut stream, press).result.unwrap();
    let missed = |events: &[ClientEvent]| {
        events.iter().position(|event| {
            matches!(
                event,
                ClientEvent::World(WorldEvent::Spell(SpellUpdate::Mana { spell_id, .. }))
                    if *spell_id == u32::from(REQUESTED)
            )
        })
    };
    // It could be the answer to the stop, until no other comes.
    let answer = testing::run(|out| stream.mana(REQUESTED, out));
    answer.result.unwrap();
    assert_eq!(missed(&answer.events), None);
    no_settlement(&answer.events);
    assert!(stream.held());
    let later = testing::run(|out| {
        out.now += Duration::from_secs(1);
        stream.features.tick(out.now, &mut stream.world, out)?;
        settle(&mut stream.features, &mut stream.world, out, true)
    });
    assert!(later.result.unwrap().is_none());
    assert!(
        missed(&later.events).unwrap()
            < settlement(
                &later.events,
                CastProducerKey::Gem { request_id: 1 },
                &CastProducerOutcome::StatePublished
            )
    );
    assert!(!stream.held());
}

#[test]
fn producer_failed_root_callback_emits_no_state_published_receipt() {
    let mut stream = CastStream::new(ServerProtocol::EqEmu, 5);
    let command = stream.click();
    submit(&mut stream, command).result.unwrap();
    let config = crate::client::ClientConfig::new("ACCOUNT", "PASSWORD", "Server", "Tester");
    let mut seen = Vec::new();
    let mut handler = |event| {
        let fail = matches!(
            &event,
            ClientEvent::World(WorldEvent::Spell(SpellUpdate::Began { .. }))
        );
        seen.push(event);
        anyhow::ensure!(!fail, "synthetic root callback failure");
        Ok(())
    };
    let mut log = crate::client::Events::new(&config, &mut handler);
    let output = testing::run(|out| {
        stream.begin(
            OWN,
            REQUESTED,
            &mut Out {
                now: out.now,
                sink: &mut *out.sink,
                log: &mut log,
                wire: out.wire,
                sender: out.sender,
            },
        )
    });
    assert!(output.result.is_err());
    drop(log);
    no_settlement(&seen);
}

#[test]
fn gem_receipt_for_stale_or_old_admission_uses_the_original_stamp() {
    for (admission, age) in [(4, Duration::ZERO), (5, Duration::from_secs(2))] {
        let mut stream = CastStream::new(ServerProtocol::EqEmu, 5);
        let mut command = gem_press(&stream, 19);
        let ClientCommand::Casting(Stamped { stamp, .. }) = &mut command else {
            unreachable!()
        };
        stamp.session_id = admission;
        stamp.created = Instant::now().checked_sub(age).unwrap();
        let output = submit(&mut stream, command);
        output.result.unwrap();
        assert_eq!(output.sent.len(), 0);
        assert!(output.events.iter().any(|event| matches!(event,
            ClientEvent::World(WorldEvent::CastAnswer(Admitted { session_id,
                event: CastAnswer::ProducerSettled { producer: CastProducerKey::Gem { request_id: 19 }, outcome: CastProducerOutcome::Refused { .. } },
            })) if *session_id == admission)));
    }
}
