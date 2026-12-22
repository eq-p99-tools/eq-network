use super::{
    super::feature::{testing, Handled, Refused},
    *,
};
use eq_network_game::movement::MotionAnswer;
use eq_network_game::{
    command::EncodedCommand,
    movement::{MotionSession, MovementMode, MovementRequest, StepCommand},
    request::Request,
    world::{Position, WorldEvent},
    zoning::ZoneOffer,
};
use eq_network_game::{doors::DoorAnswer, stamp::Admitted};
use eq_network_game::{doors::DoorCommand, stamp::Stamp, stamp::Stamped};

#[derive(Default)]
struct FailSecondMove(usize);

impl super::super::feature::Sink for FailSecondMove {
    fn send(&mut self, _: &EncodedCommand) -> Result<()> {
        panic!("this move batch has no reliable sends");
    }

    fn send_unreliable(&mut self, _: &EncodedCommand) -> Result<()> {
        self.0 += 1;
        ensure!(self.0 == 1, "scripted movement send failure");
        Ok(())
    }

    fn last_received_seconds(&self) -> u64 {
        0
    }
}

#[test]
fn every_dequeued_move_gets_one_stamped_result_even_when_a_send_ends_the_batch() {
    use super::super::motion::Motion;

    let now = Instant::now();
    let at = |millis| now.checked_sub(Duration::from_millis(millis)).unwrap();
    let mut world = World::new(5);
    *world.admitted.write(&super::OWNER) = Some(at(1000));
    *world.own_spawn = Some(7);
    world.player.admit(testing::player(7));
    let mut features = Features {
        provided: vec![Box::new(Motion::new(true, false, None))],
        choices: Vec::new(),
        server: eq_network_game::server_rules::Server::EqEmu,
        answers_list_polls: false,
        dialect: eq_network_game::GameDialect::Titanium,
        server_filters_at_once: false,
        gameplay_departures: false,
    };
    let original = Position::default();
    let request = |mode, session_id, created| {
        ClientCommand::Step(
            Stamp {
                session_id,
                created,
            }
            .on(StepCommand::Move(MovementRequest::new(mode, original))),
        )
    };
    let commands = [
        request(MovementMode::Fall, 4, at(120)),
        request(MovementMode::Forward, 5, at(115)),
        request(MovementMode::Fall, 5, at(100)),
        request(MovementMode::Fall, 5, at(20)),
        request(MovementMode::Fall, 4, at(10)),
        request(MovementMode::Fall, 5, now),
    ];
    let mut sink = FailSecondMove::default();
    let outcome = testing::run(|out| {
        features.admitted(&mut world, out)?;
        // Replace only the pacing gate so both checked samples reach the fake
        // transport during this single production command batch.
        world
            .body
            .admit(MotionSession::new(5, 7, original, at(1000))?.with_falls(true));
        apply_commands_now(
            &commands,
            &mut features,
            &mut world,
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
    assert_eq!(sink.0, 2);
    let Err(error) = outcome.result else {
        panic!("the scripted send failure should end the batch");
    };
    assert_eq!(error.to_string(), "scripted movement send failure");
    assert_eq!(world.body.position(), Some(original));
    let results: Vec<_> = outcome
        .events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
                session_id,
                event:
                    MotionAnswer::Sent {
                        created,
                        position,
                        refused,
                    },
            })) => {
                assert_eq!(*position, original);
                Some((*session_id, *created, refused.as_deref()))
            }
            ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
                session_id,
                event: MotionAnswer::Refused { created, reason },
            })) => Some((*session_id, *created, Some(reason.as_str()))),
            _ => None,
        })
        .collect();
    assert_eq!(
        results,
        [
            (4, at(120), Some("That was meant for an earlier zone visit")),
            (
                5,
                at(115),
                Some("player input is withdrawn; only vertical descent is allowed")
            ),
            (5, at(100), None),
            (5, at(20), Some("The zone connection ended")),
            (4, at(10), Some("The zone connection ended")),
            (5, now, Some("The zone connection ended")),
        ]
    );
}

#[derive(Clone, Copy)]
enum Transition {
    Death,
    Departure,
    Exit,
    SettleError,
}

/// Only the first command should reach this owner. Its outcome changes
/// whether subsequent commands may run, as a real feature's can.
impl Feature for Transition {
    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(
            command,
            ClientCommand::Door(Stamped {
                command: DoorCommand::Click { .. },
                ..
            })
        )
    }

    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        let ClientCommand::Door(Stamped {
            command: DoorCommand::Click { door_id, .. },
            ..
        }) = *command
        else {
            unreachable!("only door clicks are owned");
        };
        out.request(&Request::ClickDoor {
            door_id,
            held: None,
        })?;
        match self {
            Self::Death => world.lifecycle.mark_dead(),
            Self::Departure => {
                let now = Instant::now();
                world.lifecycle.offer(
                    ZoneOffer {
                        zone_id: 9,
                        instance_id: 0,
                        position: Position::default(),
                        reason: 0,
                        to_bind: false,
                        solicited: true,
                    },
                    now,
                )?;
                world.lifecycle.finish(Some((2, 0)), now)?;
            }
            Self::Exit => world.end(ZoneExit::CharacterSelect),
            Self::SettleError => world.happened(Message::LoggedOut),
        }
        Ok(())
    }
}

#[test]
fn a_transition_refuses_each_command_already_drained_behind_it() {
    for (transition, expected) in [
        (Transition::Death, "The player is dead"),
        (Transition::Departure, "The player is between zones"),
        (Transition::Exit, "The zone connection ended"),
    ] {
        let mut features = Features {
            provided: vec![Box::new(transition)],
            choices: Vec::new(),
            server: eq_network_game::server_rules::Server::EqEmu,
            answers_list_polls: false,
            dialect: eq_network_game::GameDialect::Titanium,
            server_filters_at_once: false,
            gameplay_departures: true,
        };
        let mut world = World::new(5);
        *world.admitted.write(&super::OWNER) = Some(Instant::now());
        world.player.admit(testing::player(7));
        let click = |door_id| {
            ClientCommand::Door(
                Stamp {
                    session_id: 5,
                    created: Instant::now(),
                }
                .on(DoorCommand::Click {
                    door_id,
                    point: None,
                }),
            )
        };
        let outcome = testing::run(|out| -> Result<()> {
            let exit = apply_commands_now(
                &[click(1), click(2), click(3)],
                &mut features,
                &mut world,
                out,
                true,
            )?;
            if matches!(transition, Transition::Exit) {
                assert!(matches!(exit, Some(ZoneExit::CharacterSelect)));
            } else {
                assert!(exit.is_none());
                // The next batch starts under the same hold.
                assert!(
                    apply_commands_now(&[click(4)], &mut features, &mut world, out, true)?
                        .is_none()
                );
            }
            Ok(())
        });
        outcome.result.unwrap();
        assert_eq!(outcome.sent.len(), 1, "{expected}");
        let refusals: Vec<_> = outcome
            .events
            .iter()
            .filter_map(|event| {
                if matches!(event, ClientEvent::Diagnostic(_)) {
                    return None;
                }
                let ClientEvent::World(WorldEvent::DoorAnswer(Admitted {
                    session_id: 5,
                    event:
                        DoorAnswer::Action {
                            door_id,
                            error: Some(reason),
                            ..
                        },
                })) = event
                else {
                    panic!("expected a refusal scoped to the original admission");
                };
                assert_eq!(reason, expected);
                Some(*door_id)
            })
            .collect();
        let doors = if matches!(transition, Transition::Exit) {
            &[2, 3][..]
        } else {
            &[2, 3, 4][..]
        };
        assert_eq!(refusals, doors);
    }
}

#[test]
fn settlement_failure_refuses_every_move_behind_the_completed_command() {
    let mut features = Features {
        provided: vec![Box::new(Transition::SettleError)],
        choices: vec![],
        server: eq_network_game::server_rules::Server::EqEmu,
        answers_list_polls: false,
        dialect: eq_network_game::GameDialect::Titanium,
        server_filters_at_once: false,
        gameplay_departures: false,
    };
    let mut world = World::new(5);
    let created = Instant::now();
    *world.admitted.write(&super::OWNER) = Some(created);
    *world.own_spawn = Some(7);
    world.player.admit(testing::player(7));
    let movement = |session_id| {
        ClientCommand::Step(
            Stamp {
                session_id,
                created,
            }
            .on(StepCommand::Move(MovementRequest::new(
                MovementMode::Forward,
                Position::default(),
            ))),
        )
    };
    let commands = [
        ClientCommand::Door(
            Stamp {
                session_id: 5,
                created,
            }
            .on(DoorCommand::Click {
                door_id: 1,
                point: None,
            }),
        ),
        movement(4),
        movement(5),
    ];
    let outcome =
        testing::run(|out| apply_commands_now(&commands, &mut features, &mut world, out, true));
    assert_eq!(outcome.sent.len(), 1);
    assert!(outcome
        .result
        .is_err_and(|error| error.to_string() == "server logged the character out"));
    let refused: Vec<_> = outcome
        .events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
                session_id,
                event: MotionAnswer::Refused { created, reason },
            })) => Some((*session_id, *created, reason.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(
        refused,
        [
            (4, created, "The zone connection ended"),
            (5, created, "The zone connection ended"),
        ]
    );
}

#[test]
fn a_delivery_error_does_not_attempt_to_publish_remaining_move_results() {
    let config = crate::client::ClientConfig::new("Tester", "Fixture", "Local", "Tester");
    let mut deliveries = 0;
    let mut handler = |_| {
        deliveries += 1;
        anyhow::bail!("scripted host delivery failure");
    };
    let mut log = Events::new(&config, &mut handler);
    let created = Instant::now();
    let command = ClientCommand::Step(
        Stamp {
            session_id: 5,
            created,
        }
        .on(StepCommand::Move(MovementRequest::new(
            MovementMode::Forward,
            Position::default(),
        ))),
    );
    let delivery = log
        .refuse_move(&command, "trigger delivery failure")
        .unwrap_err();
    let error = abort_commands(std::iter::once(&command), delivery, &mut log);
    assert!(error.is::<crate::client::EventDeliveryError>());
    assert_eq!(deliveries, 1);
}

/// Refuses door 1, loses the connection on door 9 and clicks every other.
struct Picky;

impl Feature for Picky {
    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(command, ClientCommand::Door(_))
    }

    fn carry_out(
        &mut self,
        command: &ClientCommand,
        _world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        let ClientCommand::Door(Stamped {
            command: DoorCommand::Click { door_id, .. },
            ..
        }) = *command
        else {
            unreachable!("only door clicks are sent here");
        };
        match door_id {
            1 => Err(Refused::because("That door is stuck").into()),
            9 => Err(anyhow::anyhow!("scripted connection failure").into()),
            _ => Ok(out.request(&Request::ClickDoor {
                door_id,
                held: None,
            })?),
        }
    }
}

#[test]
fn a_refusal_answers_its_command_and_only_a_fatal_error_ends_the_batch() {
    let mut features = Features {
        provided: vec![Box::new(Picky)],
        choices: Vec::new(),
        server: eq_network_game::server_rules::Server::EqEmu,
        answers_list_polls: false,
        dialect: eq_network_game::GameDialect::Titanium,
        server_filters_at_once: false,
        gameplay_departures: true,
    };
    let mut world = World::new(5);
    *world.admitted.write(&super::OWNER) = Some(Instant::now());
    world.player.admit(testing::player(7));
    let click = |door_id| {
        ClientCommand::Door(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(DoorCommand::Click {
                door_id,
                point: None,
            }),
        )
    };
    // The refused click is answered, and the click behind it goes out.
    let outcome = testing::run(|out| {
        apply_commands_now(&[click(1), click(2)], &mut features, &mut world, out, true)
    });
    assert!(matches!(outcome.result, Ok(None)));
    assert_eq!(outcome.sent.len(), 1);
    let [ClientEvent::World(WorldEvent::DoorAnswer(Admitted {
        session_id: 5,
        event:
            DoorAnswer::Action {
                door_id: 1,
                error: Some(reason),
                string_id: None,
            },
    })), ClientEvent::Diagnostic(noted)] = outcome.events.as_slice()
    else {
        panic!("the refused click should be answered once and noted once");
    };
    assert_eq!(reason, "That door is stuck");
    assert_eq!(noted, "Rejected ClickDoor command: That door is stuck");
    // A lost connection ends the batch: the click behind it never goes out.
    let outcome = testing::run(|out| {
        apply_commands_now(&[click(9), click(3)], &mut features, &mut world, out, true)
    });
    let Err(error) = outcome.result else {
        panic!("a lost connection should end the batch");
    };
    assert_eq!(error.to_string(), "scripted connection failure");
    assert_eq!(outcome.sent, []);
}

/// The show-helm option is Titanium's; `EQMac`'s codec has no packet for it.
#[test]
fn a_request_the_generation_cannot_carry_refuses_its_command_and_the_batch_goes_on() {
    let mut features = Features {
        provided: vec![
            Box::new(super::super::gear::Gear::default()),
            Box::new(Picky),
        ],
        choices: Vec::new(),
        server: eq_network_game::server_rules::Server::EqEmu,
        answers_list_polls: false,
        dialect: eq_network_game::GameDialect::EqMac,
        server_filters_at_once: false,
        gameplay_departures: true,
    };
    let mut world = World::new(5);
    *world.admitted.write(&super::OWNER) = Some(Instant::now());
    world.player.admit(testing::player(7));
    let helm = ClientCommand::Setting(
        Stamp::now(5).on(eq_network_game::settings::SettingCommand::ShowHelm { show: true }),
    );
    let click = ClientCommand::Door(Stamp::now(5).on(DoorCommand::Click {
        door_id: 2,
        point: None,
    }));
    let outcome = testing::run_on(&super::super::wire::EqMac, |out| {
        apply_commands_now(&[helm, click], &mut features, &mut world, out, true)
    });
    // The session goes on, and only the click behind the refusal went out.
    assert!(matches!(outcome.result, Ok(None)));
    assert_eq!(outcome.sent.len(), 1);
    let [ClientEvent::World(WorldEvent::ListingAnswer(Admitted {
        session_id: 5,
        event:
            eq_network_game::listing::ListingAnswer::Refused {
                reason,
                string_id: None,
            },
    })), ClientEvent::Diagnostic(noted)] = outcome.events.as_slice()
    else {
        panic!("the option should be refused once and noted once");
    };
    assert_eq!(reason, "the EQMac client cannot send ShowHelm(true) yet");
    assert_eq!(noted, &format!("Rejected ShowHelm command: {reason}"));
}
