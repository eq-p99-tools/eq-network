//! Native timer response, exact current-offer identity and click ordering.
use super::super::feature::testing;
use super::*;
use eq_network_game::popups::{Popup, PopupAction};

fn popup() -> Popup {
    Popup {
        title: "Synthetic".into(),
        text: "Question".into(),
        buttons: 1,
        duration: Some(Duration::from_secs(10)),
        popup_id: 42,
        negative_id: 65,
        timeout_id: 77,
    }
}

fn open(feature: &mut Dialogs, world: &mut World, popup: Popup, now: Instant) -> u64 {
    let opened = testing::run(|out| {
        out.now = now;
        feature.observe(&Message::Event(WorldEvent::Popup(popup)), world, out)
    });
    opened.result.unwrap();
    assert_eq!(opened.sent, []);
    feature.popup.as_ref().unwrap().serial
}

fn choose(session_id: u64, serial: u64, action: PopupAction, now: Instant) -> ClientCommand {
    ClientCommand::Answer(
        Stamp {
            session_id,
            created: now,
        }
        .on(AnswerCommand::Popup { serial, action }),
    )
}

#[test]
fn a_question_with_button_value_100_closes_only_on_the_chosen_answer() {
    for (action, index, id) in [
        (PopupAction::Positive, 0_u32, 42_u32),
        (PopupAction::Negative, 1, 65),
        (PopupAction::Negative, 1, 0),
    ] {
        let mut feature = Dialogs::default();
        let mut world = World::new(5);
        let now = Instant::now();
        let serial = open(
            &mut feature,
            &mut world,
            Popup {
                buttons: 100,
                negative_id: if id == 0 { 0 } else { 65 },
                ..popup()
            },
            now,
        );
        let clicked = testing::run(|out| {
            out.now = now;
            feature.handle(&choose(5, serial, action, now), &mut world, out)
        });
        clicked.result.unwrap();
        if id == 0 {
            assert!(clicked.sent.is_empty());
        } else {
            assert_eq!(clicked.sent.len(), 1);
            assert_eq!(clicked.sent[0].opcode, popups::POPUP_RESPONSE_OPCODE);
            assert_eq!(
                clicked.sent[0].body,
                [index.to_le_bytes(), id.to_le_bytes()].concat()
            );
        }
        assert!(matches!(clicked.events.as_slice(),
            [ClientEvent::World(WorldEvent::PopupAnswer(Admitted {
                session_id: 5, event: PopupAnswer::Closed { serial: closed },
            }))] if *closed == serial));
        assert!(feature.popup.is_none());
    }
}

#[test]
fn a_popup_timer_uses_only_its_nonzero_id_once_after_the_strict_deadline() {
    for timeout_id in [0, 77, u32::MAX] {
        let mut feature = Dialogs::default();
        let mut world = World::new(5);
        let now = Instant::now();
        let serial = open(
            &mut feature,
            &mut world,
            Popup {
                timeout_id,
                ..popup()
            },
            now,
        );
        let deadline = now + Duration::from_secs(10);
        let equal = testing::run(|out| feature.tick(deadline, &mut world, out));
        equal.result.unwrap();
        assert!(equal.sent.is_empty() && equal.events.is_empty());
        assert!(feature.popup.is_some());
        let expired_at = deadline + Duration::from_nanos(1);
        let expired = testing::run(|out| feature.tick(expired_at, &mut world, out));
        expired.result.unwrap();
        if timeout_id == 0 {
            assert_eq!(expired.sent, []);
        } else {
            assert_eq!(expired.sent.len(), 1);
            assert_eq!(expired.sent[0].opcode, popups::POPUP_RESPONSE_OPCODE);
            assert_eq!(
                expired.sent[0].body,
                [2_u32.to_le_bytes(), timeout_id.to_le_bytes()].concat()
            );
        }
        assert!(matches!(expired.events.as_slice(),
            [ClientEvent::World(WorldEvent::PopupAnswer(Admitted {
                session_id: 5, event: PopupAnswer::Closed { serial: closed },
            }))] if *closed == serial));
        assert!(feature.popup.is_none());
        let repeat = testing::run(|out| feature.tick(expired_at, &mut world, out));
        repeat.result.unwrap();
        assert!(repeat.sent.is_empty() && repeat.events.is_empty());
    }
}

#[test]
fn a_popup_click_wins_through_equality_but_after_expiry_only_the_timer_responds() {
    for action in [PopupAction::Positive, PopupAction::Negative] {
        for offset in [-1_i64, 0, 1] {
            let mut feature = Dialogs::default();
            let mut world = World::new(5);
            let now = Instant::now();
            let serial = open(&mut feature, &mut world, popup(), now);
            let deadline = now + Duration::from_secs(10);
            let clicked_at = if offset < 0 {
                deadline.checked_sub(Duration::from_nanos(1)).unwrap()
            } else {
                deadline + Duration::from_nanos(offset.unsigned_abs())
            };
            let command = choose(5, serial, action, clicked_at);
            let clicked = testing::run(|out| {
                out.now = clicked_at;
                feature.handle(&command, &mut world, out)
            });
            clicked.result.unwrap();
            let (index, id) = if offset > 0 {
                (2_u32, 77_u32)
            } else if action == PopupAction::Positive {
                (0, 42)
            } else {
                (1, 65)
            };
            assert_eq!(clicked.sent.len(), 1);
            assert_eq!(
                clicked.sent[0].body,
                [index.to_le_bytes(), id.to_le_bytes()].concat()
            );
            assert!(feature.popup.is_none());
            let repeated = testing::run(|out| {
                out.now = clicked_at + Duration::from_secs(1);
                feature.handle(&command, &mut world, out)?;
                feature.tick(out.now, &mut world, out)
            });
            repeated.result.unwrap();
            assert_eq!(repeated.sent, []);
        }
    }
}

#[test]
fn replacement_and_old_clicks_never_borrow_the_new_popups_response_ids() {
    for identical in [true, false] {
        let mut feature = Dialogs::default();
        let mut world = World::new(5);
        let now = Instant::now();
        let old_serial = open(&mut feature, &mut world, popup(), now);
        let replacement = if identical {
            popup()
        } else {
            Popup {
                popup_id: 101,
                negative_id: 102,
                timeout_id: 103,
                ..popup()
            }
        };
        let expected_timeout = replacement.timeout_id;
        let new_serial = open(
            &mut feature,
            &mut world,
            replacement,
            now + Duration::from_secs(5),
        );
        assert_ne!(old_serial, new_serial);
        for command in [
            choose(
                5,
                old_serial,
                PopupAction::Positive,
                now + Duration::from_secs(6),
            ),
            choose(
                4,
                new_serial,
                PopupAction::Negative,
                now + Duration::from_secs(6),
            ),
        ] {
            let stale = testing::run(|out| {
                out.now = now + Duration::from_secs(6);
                feature.handle(&command, &mut world, out)
            });
            stale.result.unwrap();
            assert_eq!(stale.sent, []);
            assert_eq!(feature.popup.as_ref().unwrap().serial, new_serial);
        }
        let old_deadline =
            testing::run(|out| feature.tick(now + Duration::from_secs(11), &mut world, out));
        old_deadline.result.unwrap();
        assert_eq!(old_deadline.sent, []);
        let new_deadline =
            testing::run(|out| feature.tick(now + Duration::from_secs(16), &mut world, out));
        new_deadline.result.unwrap();
        assert_eq!(new_deadline.sent.len(), 1);
        assert_eq!(
            new_deadline.sent[0].body,
            [2_u32.to_le_bytes(), expected_timeout.to_le_bytes()].concat()
        );
    }
}

#[test]
fn local_dismissal_and_lifecycle_retirement_never_send_a_timeout_response() {
    for retirement in ["dismiss", "death", "admission", "handoff", "zone offer"] {
        let mut feature = Dialogs::default();
        let mut world = World::new(5);
        let now = Instant::now();
        let serial = open(&mut feature, &mut world, popup(), now);
        let retired = testing::run(|out| {
            out.now = now + Duration::from_secs(1);
            match retirement {
                "dismiss" => feature.handle(
                    &choose(5, serial, PopupAction::Dismiss, out.now),
                    &mut world,
                    out,
                )?,
                "death" => world.died(),
                "admission" => world = World::new(6),
                "handoff" => feature.observe(&Message::Handoff(Vec::new()), &mut world, out)?,
                "zone offer" => feature.observe(
                    &Message::ZoneOffer(eq_network_game::zoning::ZoneOffer {
                        zone_id: 54,
                        instance_id: 0,
                        position: Position::default(),
                        reason: 0,
                        to_bind: false,
                        solicited: true,
                    }),
                    &mut world,
                    out,
                )?,
                _ => unreachable!(),
            }
            feature.tick(now + Duration::from_secs(20), &mut world, out)
        });
        retired.result.unwrap();
        assert!(retired.sent.is_empty(), "{retirement}");
        assert!(feature.popup.is_none(), "{retirement}");
        assert!(matches!(retired.events.as_slice(),
            [ClientEvent::World(WorldEvent::PopupAnswer(Admitted {
                session_id: 5, event: PopupAnswer::Closed { serial: closed },
            }))] if *closed == serial));
    }
}

#[test]
fn an_untimed_popup_never_sends_a_timer_response() {
    let mut feature = Dialogs::default();
    let mut world = World::new(5);
    let now = Instant::now();
    open(
        &mut feature,
        &mut world,
        Popup {
            duration: None,
            ..popup()
        },
        now,
    );
    let later = testing::run(|out| feature.tick(now + Duration::from_secs(3600), &mut world, out));
    later.result.unwrap();
    assert!(later.sent.is_empty() && later.events.is_empty());
    assert!(feature.popup.is_some());
}
