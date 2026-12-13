use super::*;

fn named(applies: Applies, slot: u32, spell_id: u32, record_type: u8) -> Message {
    Message::Event(WorldEvent::Buff(BuffUpdate {
        applies,
        slot,
        spell_id,
        record_type,
        entity_id: 7,
        buff: (applies == Applies::BySpell).then(|| buff(spell_id)),
    }))
}

fn selection(revision: u64, slot: u32, spell_id: u32) -> ClientCommand {
    cancel_of(Request {
        revision,
        slot,
        spell_id,
        beneficial: Some(true),
        cancellable: Some(true),
        placement: cancel::Placement::Received,
    })
}

#[test]
fn server_order_named_move_and_missing_record_cancel_only_the_corrected_slot() {
    for missing in [false, true] {
        let (mut buffs, mut world, _) = fixture();
        buffs.snapshot(&if missing {
            vec![None]
        } else {
            vec![Some(buff(42))]
        });
        let outcome = testing::run(|out| {
            buffs.observe(&named(Applies::BySpell, 4, 42, 2), &mut world, out)?;
            assert_eq!(
                buffs.slots.as_ref().unwrap(),
                &BTreeMap::from([(4, buff(42))])
            );
            buffs.handle(&selection(2, 0, 42), &mut world, out)?;
            buffs.handle(&selection(2, 4, 42), &mut world, out)
        });
        outcome.result.unwrap();
        assert_eq!(
            outcome.sent,
            [cancel::titanium_packet(7, 4, &buff(42)).unwrap()]
        );
        assert!(matches!(
            progress(&outcome.events).as_slice(),
            [Progress::Refused(_), Progress::Submitted]
        ));
    }
}

#[test]
fn server_order_fade_corrects_type_and_protects_unrelated_occupants() {
    let (mut buffs, mut world, _) = fixture();
    let mut inverse = buff(42);
    inverse.effect_type = 4;
    buffs.snapshot(&[Some(inverse), None, None, Some(buff(43))]);
    let outcome = testing::run(|out| {
        buffs.observe(&named(Applies::FadeBySpell, 3, 42, 2), &mut world, out)?;
        assert_eq!(
            buffs.slots.as_ref().unwrap(),
            &BTreeMap::from([(3, buff(43))])
        );
        buffs.handle(&selection(2, 3, 43), &mut world, out)?;
        // A modelled request cannot bypass the same ambiguous occupant gate.
        let mut model = Request {
            revision: 2,
            slot: 3,
            spell_id: 44,
            beneficial: Some(true),
            cancellable: Some(true),
            placement: cancel::Placement::Modelled(buff(44)),
        };
        buffs.handle(&cancel_of(model.clone()), &mut world, out)?;
        buffs.observe(&named(Applies::BySpell, 3, 44, 2), &mut world, out)?;
        model.revision = 3;
        model.placement = cancel::Placement::Received;
        buffs.handle(&cancel_of(model), &mut world, out)
    });
    outcome.result.unwrap();
    assert_eq!(
        outcome.sent,
        [cancel::titanium_packet(7, 3, &buff(44)).unwrap()]
    );
    assert!(matches!(
        progress(&outcome.events).as_slice(),
        [
            Progress::Refused(_),
            Progress::Refused(_),
            Progress::Submitted
        ]
    ));
}

#[test]
fn server_order_unknown_invalid_and_sentinel_records_add_no_slot_authority() {
    for slot in [
        eq_network_game::buffs::UNKNOWN_SLOT,
        eq_network_game::buffs::placement::TITANIUM_PLAYER_SLOTS,
    ] {
        let (mut buffs, mut world, _) = fixture();
        let outcome = testing::run(|out| {
            buffs.observe(&named(Applies::BySpell, slot, 44, 2), &mut world, out)?;
            buffs.observe(
                &named(Applies::FadeBySpell, 3, u32::MAX, 2),
                &mut world,
                out,
            )?;
            buffs.observe(&named(Applies::FadeBySpell, 3, 0xffff, 2), &mut world, out)?;
            assert_eq!(
                buffs.slots.as_ref().unwrap(),
                &BTreeMap::from([(3, buff(42))])
            );
            assert!(buffs.uncertain.is_empty());
            buffs.handle(&selection(4, 3, 42), &mut world, out)
        });
        outcome.result.unwrap();
        assert_eq!(outcome.sent.len(), 1);
    }
}

#[test]
fn server_order_snapshot_and_connection_reset_clear_ambiguous_evidence() {
    let (mut buffs, mut world, _) = fixture();
    let outcome = testing::run(|out| {
        buffs.observe(&named(Applies::FadeBySpell, 3, 44, 2), &mut world, out)?;
        assert!(buffs.uncertain.contains(&3));
        buffs.snapshot(&[Some(buff(42))]);
        assert!(buffs.uncertain.is_empty());
        buffs.observe(&named(Applies::FadeBySpell, 0, 44, 2), &mut world, out)?;
        assert!(buffs.uncertain.contains(&0));
        buffs.connection_ended(&mut world);
        assert!(buffs.uncertain.is_empty());
        Ok::<(), anyhow::Error>(())
    });
    outcome.result.unwrap();
}

#[test]
fn server_order_wrong_slot_fade_is_not_confirmation_of_the_selected_slot() {
    for modelled in [false, true] {
        let (mut buffs, mut world, command) = fixture();
        let command = if modelled {
            cancel_of(Request {
                revision: 1,
                slot: 0,
                spell_id: 44,
                beneficial: Some(true),
                cancellable: Some(true),
                placement: cancel::Placement::Modelled(buff(44)),
            })
        } else {
            command
        };
        let outcome = testing::run(|out| {
            buffs.handle(&command, &mut world, out)?;
            buffs.observe(
                &named(Applies::FadeBySpell, 4, if modelled { 44 } else { 42 }, 2),
                &mut world,
                out,
            )?;
            if modelled {
                assert!(buffs.pending.is_some());
                buffs.tick(out.now + WAIT, &mut world, out)?;
            }
            Ok::<(), anyhow::Error>(())
        });
        outcome.result.unwrap();
        assert_eq!(
            progress(&outcome.events),
            [
                Progress::Submitted,
                if modelled {
                    Progress::Unresolved
                } else {
                    Progress::Changed
                }
            ]
        );
    }
}
