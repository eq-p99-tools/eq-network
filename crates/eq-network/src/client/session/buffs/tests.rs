use super::super::feature::testing;
use super::*;
use eq_network_game::stamp::Stamp;

mod server_order;

#[test]
fn failing_the_first_or_second_send_keeps_the_submitted_prefix_explicit() {
    use super::super::feature::Sink;
    use eq_network_game::{command::EncodedCommand, request::Sender};
    struct Fails {
        accepted: usize,
        before_failure: usize,
    }
    impl Sink for Fails {
        fn send(&mut self, _packet: &EncodedCommand) -> Result<()> {
            anyhow::ensure!(
                self.accepted < self.before_failure,
                "constructed send failure"
            );
            self.accepted += 1;
            Ok(())
        }
        fn send_unreliable(&mut self, _packet: &EncodedCommand) -> Result<()> {
            anyhow::bail!("constructed send failure")
        }
        fn last_received_seconds(&self) -> u64 {
            0
        }
    }
    for (cancel, before_failure) in [
        (BuffCancel::OneRecord, 0),
        (BuffCancel::FadeThenClear, 0),
        (BuffCancel::FadeThenClear, 1),
    ] {
        let (mut buffs, mut world, command) = fixture();
        buffs.cancel = cancel;
        let config =
            crate::client::ClientConfig::new("EXAMPLE", "EXAMPLE", "Constructed", "Constructed");
        let mut events = Vec::new();
        let mut handler = |event| {
            events.push(event);
            Ok(())
        };
        let mut log = super::super::Events::new(&config, &mut handler);
        let mut sink = Fails {
            accepted: 0,
            before_failure,
        };
        let result = buffs.handle(
            &command,
            &mut world,
            &mut Out {
                now: Instant::now(),
                sink: &mut sink,
                log: &mut log,
                wire: &super::super::wire::Titanium,
                sender: Sender {
                    name: "Constructed",
                    spawn_id: Some(7),
                },
            },
        );
        assert!(result.is_err());
        assert_eq!(sink.accepted, before_failure);
        drop(log);
        if before_failure == 0 {
            assert!(events.is_empty());
            assert!(buffs.pending.is_none());
        } else {
            assert_eq!(progress(&events), [Progress::PartiallySubmitted]);
            assert!(buffs.pending.is_some());
        }
        assert_eq!(buffs.slots.as_ref().unwrap()[&3].spell_id, 42);
    }
}

fn buff(spell_id: u32) -> Buff {
    Buff {
        spell_id,
        caster_level: 12,
        effect_type: 2,
        bard_modifier: 10,
        duration_ticks: 30,
        counters: 0,
        caster_id: 7,
    }
}

/// A cancellation as a host sends it now, for admission 5.
fn cancel_of(request: Request) -> ClientCommand {
    ClientCommand::Buff(Stamp::now(5).on(BuffCommand::Cancel(request)))
}

fn fixture() -> (Buffs, World, ClientCommand) {
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    world.player.admit(testing::player(7));
    let mut buffs = Buffs::new(BuffCancel::OneRecord);
    buffs.snapshot(&[None, None, None, Some(buff(42))]);
    buffs.revision = 1;
    let command = cancel_of(Request {
        revision: 1,
        slot: 3,
        spell_id: 42,
        beneficial: Some(true),
        cancellable: Some(true),
        placement: eq_network_game::buffs::cancel::Placement::Received,
    });
    (buffs, world, command)
}

#[test]
fn a_mac_cancellation_is_one_twenty_byte_record_and_only_for_a_beneficial_buff() {
    let wire = &crate::client::session::wire::EqMac;
    let (_, mut world, command) = fixture();
    let fresh = || {
        let mut buffs = Buffs::new(BuffCancel::MacRecord);
        buffs.snapshot(&[None, None, None, Some(buff(42))]);
        buffs.revision = 1;
        buffs
    };
    let mut buffs = fresh();
    let outcome = testing::run_on(wire, |out| buffs.handle(&command, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(
        outcome.sent,
        [cancel::eqmac_packet(7, 3, &buff(42)).unwrap()]
    );
    assert_eq!(outcome.sent[0].body.len(), 20);
    assert_eq!(progress(&outcome.events), [Progress::Submitted]);
    // A harmful or unknown buff, and a modelled slot, send nothing,
    // though TAKP would fade any spell named.
    let ClientCommand::Buff(Stamped {
        command: BuffCommand::Cancel(request),
        ..
    }) = &command
    else {
        unreachable!()
    };
    for changed in [
        Request {
            beneficial: Some(false),
            ..request.clone()
        },
        Request {
            beneficial: None,
            ..request.clone()
        },
        Request {
            placement: cancel::Placement::Modelled(buff(42)),
            slot: 0,
            ..request.clone()
        },
    ] {
        let mut buffs = fresh();
        let command = cancel_of(changed);
        let outcome = testing::run_on(wire, |out| buffs.handle(&command, &mut world, out));
        assert_eq!(outcome.sent, []);
    }
}

fn progress(events: &[ClientEvent]) -> Vec<Progress> {
    events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::World(WorldEvent::BuffCancellation(update)) => {
                Some(update.progress.clone())
            }
            _ => None,
        })
        .collect()
}

fn update(entity_id: u32, spell_id: u32, replacement: Option<Buff>) -> Message {
    Message::Event(WorldEvent::Buff(BuffUpdate {
        applies: eq_network_game::buffs::Applies::Received,
        record_type: 0,
        entity_id,
        slot: 3,
        spell_id,
        buff: replacement,
    }))
}

#[test]
fn p99_pair_changes_no_membership_until_a_received_named_fade() {
    let (mut buffs, mut world, command) = fixture();
    buffs.cancel = BuffCancel::FadeThenClear;
    let [first, clear] = cancel::project1999_packets(7, 3, 42).unwrap();
    let outcome = testing::run(|out| {
        buffs.handle(&command, &mut world, out)?;
        let packet = |body| eq_network_game::message::titanium(0x6a53, body).remove(0);
        buffs.observe(&packet(&clear.body), &mut world, out)?;
        buffs.observe(&update(8, 42, None), &mut world, out)?;
        buffs.observe(&update(7, 43, None), &mut world, out)?;
        assert_eq!(buffs.slots.as_ref().unwrap()[&3].spell_id, 42);
        let mut untyped = first.body.clone();
        untyped[28] = 1;
        let mut fade = untyped.clone();
        fade[4] = 2;
        // The real named fade is authoritative despite the native type
        // mismatch; receiving its ordinary typed counterpart is harmless.
        buffs.observe(&packet(&untyped), &mut world, out)?;
        assert!(buffs.slots.as_ref().unwrap().is_empty());
        buffs.observe(&packet(&fade), &mut world, out)?;
        assert!(buffs.slots.as_ref().unwrap().is_empty());
        assert!(buffs.pending.is_none());
        Ok::<(), anyhow::Error>(())
    });
    outcome.result.unwrap();
    assert_eq!(outcome.sent, [first, clear]);
    assert_eq!(
        progress(&outcome.events),
        [Progress::Submitted, Progress::FadeObserved]
    );
}

#[test]
fn a_modelled_slot_sends_its_record_and_a_fade_of_its_spell_anywhere_is_observed() {
    let (mut buffs, mut world, _) = fixture();
    let mut record = buff(278);
    record.caster_level = 0;
    record.caster_id = 0;
    // After the correction below, the slots' revision is 2.
    let command = cancel_of(Request {
        revision: 2,
        slot: 0,
        spell_id: 278,
        beneficial: Some(true),
        cancellable: Some(true),
        placement: cancel::Placement::Modelled(record.clone()),
    });
    let outcome = testing::run(|out| {
        // An unidentified slot retains the old by-spell matching behavior;
        // it supplies no new slot authority for this modelled landing.
        let correction = Message::Event(WorldEvent::Buff(BuffUpdate {
            applies: Applies::BySpell,
            record_type: 2,
            entity_id: 7,
            slot: eq_network_game::buffs::UNKNOWN_SLOT,
            spell_id: 278,
            buff: Some(buff(278)),
        }));
        buffs.observe(&correction, &mut world, out)?;
        assert!(!buffs.slots.as_ref().unwrap().contains_key(&6));
        buffs.handle(&command, &mut world, out)?;
        // It fades by spell, naming slot 3.
        buffs.observe(&update(7, 278, None), &mut world, out)
    });
    outcome.result.unwrap();
    assert_eq!(
        outcome.sent,
        [cancel::titanium_packet(7, 0, &record).unwrap()]
    );
    assert_eq!(
        progress(&outcome.events),
        [Progress::Submitted, Progress::FadeObserved]
    );
    // A modelled slot a received record holds is refused.
    let ClientCommand::Buff(Stamped {
        command: BuffCommand::Cancel(mut request),
        ..
    }) = command
    else {
        unreachable!()
    };
    request.slot = 3;
    let outcome = testing::run(|out| buffs.handle(&cancel_of(request), &mut world, out));
    outcome.result.unwrap();
    assert_eq!(outcome.sent.len(), 0);
    assert!(matches!(
        progress(&outcome.events).as_slice(),
        [Progress::Refused(_)]
    ));
}

#[test]
fn submission_keeps_membership_until_a_matching_received_fade() {
    let (mut buffs, mut world, command) = fixture();
    let outcome = testing::run(|out| {
        buffs.handle(&command, &mut world, out)?;
        assert_eq!(buffs.slots.as_ref().unwrap()[&3].spell_id, 42);
        buffs.observe(&update(8, 42, None), &mut world, out)?;
        assert!(buffs.pending.is_some());
        buffs.observe(&update(7, 42, None), &mut world, out)
    });
    outcome.result.unwrap();
    assert_eq!(outcome.sent.len(), 1);
    assert_eq!(
        progress(&outcome.events),
        [Progress::Submitted, Progress::FadeObserved]
    );
    assert!(!buffs.slots.as_ref().unwrap().contains_key(&3));
    assert!(buffs.pending.is_none());
}

#[test]
fn replacement_and_late_fade_never_remove_or_cancel_the_new_spell() {
    let (mut buffs, mut world, command) = fixture();
    let outcome = testing::run(|out| {
        buffs.handle(&command, &mut world, out)?;
        buffs.observe(&update(7, 43, Some(buff(43))), &mut world, out)?;
        buffs.observe(&update(7, 42, None), &mut world, out)?;
        buffs.handle(&command, &mut world, out)
    });
    outcome.result.unwrap();
    assert_eq!(outcome.sent.len(), 1);
    assert_eq!(buffs.slots.as_ref().unwrap()[&3].spell_id, 43);
    let reports = progress(&outcome.events);
    assert_eq!(&reports[..2], [Progress::Submitted, Progress::Changed]);
    assert!(matches!(reports.last(), Some(Progress::Refused(_))));
}

#[test]
fn echoes_and_unidentified_fades_leave_cancellation_unresolved() {
    let (mut buffs, mut world, command) = fixture();
    let outcome = testing::run(|out| {
        buffs.handle(&command, &mut world, out)?;
        buffs.handle(&command, &mut world, out)?;
        buffs.observe(&update(7, 42, Some(buff(42))), &mut world, out)?;
        for spell in [0, 0xffff, u32::MAX] {
            buffs.observe(&update(7, spell, None), &mut world, out)?;
        }
        let since = buffs.pending.as_ref().unwrap().2;
        buffs.tick(
            (since + WAIT)
                .checked_sub(Duration::from_millis(1))
                .unwrap(),
            &mut world,
            out,
        )?;
        assert!(buffs.pending.is_some());
        buffs.tick(since + WAIT, &mut world, out)?;
        buffs.tick(since + WAIT + WAIT, &mut world, out)
    });
    outcome.result.unwrap();
    assert_eq!(outcome.sent.len(), 1);
    assert_eq!(buffs.slots.as_ref().unwrap()[&3].spell_id, 42);
    assert!(buffs.pending.is_none());
    assert!(matches!(
        progress(&outcome.events).as_slice(),
        [
            Progress::Submitted,
            Progress::Refused(_),
            Progress::Unresolved
        ]
    ));
}

#[test]
fn harmful_unknown_stale_empty_and_unslotted_selections_are_not_sent() {
    let (mut buffs, mut world, mut command) = fixture();
    let outcome = testing::run(|out| {
        let ClientCommand::Buff(Stamped {
            command: BuffCommand::Cancel(request),
            ..
        }) = &mut command
        else {
            unreachable!()
        };
        request.beneficial = Some(false);
        buffs.handle(&command, &mut world, out)?;
        let ClientCommand::Buff(Stamped {
            command: BuffCommand::Cancel(request),
            ..
        }) = &mut command
        else {
            unreachable!()
        };
        request.beneficial = None;
        buffs.handle(&command, &mut world, out)?;
        let ClientCommand::Buff(Stamped {
            command: BuffCommand::Cancel(request),
            ..
        }) = &mut command
        else {
            unreachable!()
        };
        request.beneficial = Some(true);
        request.revision = 0;
        buffs.handle(&command, &mut world, out)?;
        let ClientCommand::Buff(Stamped {
            command: BuffCommand::Cancel(request),
            ..
        }) = &mut command
        else {
            unreachable!()
        };
        request.revision = 1;
        request.slot = 0;
        buffs.handle(&command, &mut world, out)
    });
    outcome.result.unwrap();
    assert_eq!(outcome.sent, []);
    assert_eq!(progress(&outcome.events).len(), 4);
}

#[test]
fn disconnect_and_death_discard_pending_state() {
    for dead in [false, true] {
        let (mut buffs, mut world, command) = fixture();
        let outcome = testing::run(|out| {
            buffs.handle(&command, &mut world, out)?;
            if dead {
                world.died();
                // No further packet need arrive after the lifecycle owner
                // marks death. The next timer must drop the pending wait.
            } else {
                buffs.connection_ended(&mut world);
            }
            buffs.tick(Instant::now() + WAIT, &mut world, out)
        });
        outcome.result.unwrap();
        assert_eq!(progress(&outcome.events), [Progress::Submitted]);
        assert!(buffs.pending.is_none());
        if dead {
            assert_eq!(buffs.slots.as_ref().unwrap()[&3].spell_id, 42);
        } else {
            assert!(buffs.slots.is_none());
        }
    }
}

#[test]
fn a_refused_transfer_keeps_reducing_received_slots_without_an_old_wait() {
    let (mut buffs, mut world, command) = fixture();
    let now = Instant::now();
    let outcome = testing::run(|out| {
        buffs.handle(&command, &mut world, out)?;
        world.lifecycle.offer(
            eq_network_game::zoning::ZoneOffer {
                zone_id: 9,
                instance_id: 0,
                position: eq_network_game::world::Position::default(),
                reason: 0,
                to_bind: false,
                solicited: true,
            },
            now,
        )?;
        buffs.observe(&update(7, 43, Some(buff(43))), &mut world, out)?;
        assert!(buffs.pending.is_none());
        assert_eq!(buffs.revision, 2);
        world.lifecycle.finish(false, now)?;
        buffs.tick(now + WAIT, &mut world, out)?;
        let ClientCommand::Buff(Stamped {
            command: BuffCommand::Cancel(mut request),
            ..
        }) = command.clone()
        else {
            unreachable!()
        };
        request.revision = 2;
        request.spell_id = 43;
        buffs.handle(&cancel_of(request), &mut world, out)
    });
    outcome.result.unwrap();
    assert_eq!(outcome.sent.len(), 2);
    assert_eq!(
        progress(&outcome.events),
        [Progress::Submitted, Progress::Submitted]
    );
    assert_eq!(buffs.slots.as_ref().unwrap()[&3].spell_id, 43);
}
