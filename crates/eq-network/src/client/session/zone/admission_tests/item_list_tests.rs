use super::*;

#[test]
fn only_a_repeat_of_an_unresolved_check_sends_the_fixed_action() {
    let mut config = config();
    config.protocol = ServerProtocol::Project1999;
    let identity = ClientIdentity::new("example-host", "example-user");
    let credentials = credentials();
    for (count, actions) in [(1, 0), (2, 1), (3, 1), (4, 2)] {
        let mut script = Script::titanium(1.0);
        for _ in 0..count {
            script.packet(0x1253, vec![2]);
        }
        let mut handler = |_| Ok(());
        let stop = CancellationToken::default();
        let context = super::context(&config, &identity, &credentials, &stop, None);
        script.stop_when_drained = Some(stop.clone());
        let exit = run_script(
            &context,
            &mut script,
            &mut Events::new(&config, &mut handler),
        )
        .unwrap();
        assert!(matches!(exit, ZoneExit::Stopped));
        assert_eq!(script.list_packets, vec![vec![3, 0, 0, 0, 0]; actions]);
        assert_eq!(
            script.sent.iter().filter(|&&op| op == 0x1253).count(),
            actions,
            "after {count} checks"
        );
    }
}

use crate::client::session::feature::testing;
use eq_network_game::item_list::{ItemListCommand as Command, ItemListEvent as Event, Poll};

struct Admission {
    features: Features,
    world: World,
}

impl Admission {
    fn new(protocol: ServerProtocol) -> Self {
        let mut world = World::new(7);
        *world.admitted.write(&OWNER) = Some(Instant::now());
        *world.own_spawn = Some(7);
        world.player.admit(testing::player(7));
        Self {
            features: Features::new(
                servers::server_type(protocol),
                "Tester",
                eq_network_game::food::AutoEat::default(),
            ),
            world,
        }
    }

    fn offer(&mut self, poll: Poll) -> testing::Outcome<()> {
        testing::run(|out| {
            hear(
                vec![Message::ItemList(poll)],
                &mut self.features,
                &mut self.world,
                out,
                true,
            )
            .unwrap();
        })
    }

    fn act(&mut self, id: u64, command: Command) -> testing::Outcome<()> {
        testing::run(|out| {
            let request = ClientCommand::ItemList(Stamp::now(id).on(command));
            assert_eq!(request.capability(), Some(Capability::ItemLists));
            apply_commands_now(&[request], &mut self.features, &mut self.world, out, true).unwrap();
        })
    }

    fn check(&mut self) -> (u64, Option<u32>) {
        let response = self.offer(Poll::Presence);
        assert_eq!(response.sent, []);
        let Event::Check { prompt_id, number } = single(&response, 7) else {
            panic!("missing check")
        };
        (*prompt_id, *number)
    }

    fn population(&mut self) -> u64 {
        let response = self.offer(Poll::Population { players: 9 });
        assert_eq!(response.sent, []);
        let Event::Population {
            prompt_id,
            players: 9,
        } = single(&response, 7)
        else {
            panic!("missing offer")
        };
        *prompt_id
    }
}

fn single(result: &testing::Outcome<()>, id: u64) -> &Event {
    let mut iter = result.events.iter().filter_map(|e| {
        if let ClientEvent::World(WorldEvent::ItemList(event)) = e {
            assert_eq!(event.session_id, id);
            Some(&event.event)
        } else {
            None
        }
    });
    let first = iter.next().expect("one item list event");
    assert!(iter.next().is_none());
    first
}
fn refused(result: &testing::Outcome<()>, id: u64, prompt: Option<u64>) {
    assert_eq!(result.sent, []);
    assert!(
        matches!(single(result,id),Event::Refused{prompt_id,reason} if *prompt_id==prompt && !reason.is_empty())
    );
}
fn packet(result: &testing::Outcome<()>, expected: [u8; 5]) {
    assert_eq!(result.sent.len(), 1);
    assert_eq!(result.sent[0].opcode, 0x1253);
    assert_eq!(result.sent[0].body, expected);
}

#[test]
fn status_is_distinct_from_the_players_decision_on_the_latest_offer() {
    let mut zone = Admission::new(ServerProtocol::Project1999);
    assert!(zone
        .features
        .capabilities()
        .contains(&Capability::ItemLists));
    packet(&zone.act(7, Command::Status), [1, 0, 0, 0, 0]);
    let old = zone.population();
    let current = zone.population();
    let check = zone.check().0;
    assert_ne!(check, current);
    assert_ne!(old, current);
    let join = |prompt_id| Command::Join {
        prompt_id,
        accept: true,
    };
    for stale in [check, old] {
        refused(&zone.act(7, join(stale)), 7, Some(stale));
    }
    refused(&zone.act(6, join(current)), 6, Some(current));
    let yes = zone.act(7, join(current));
    packet(&yes, [1, 1, 0, 0, 0]);
    assert_eq!(single(&yes, 7), &Event::Resolved { prompt_id: current });
    refused(&zone.act(7, join(current)), 7, Some(current));
    let prompt_id = zone.population();
    let no = zone.act(
        7,
        Command::Join {
            prompt_id,
            accept: false,
        },
    );
    assert_eq!(no.sent, []);
    assert_eq!(single(&no, 7), &Event::Resolved { prompt_id });
    refused(&zone.act(7, join(prompt_id)), 7, Some(prompt_id));
    let finished = zone.act(7, Command::Confirm { prompt_id: check });
    assert_eq!(single(&finished, 7), &Event::Resolved { prompt_id: check });
    assert_eq!(finished.sent, []);
}

#[test]
fn a_repeat_retires_the_check_until_callback_or_replacement() {
    let mut zone = Admission::new(ServerProtocol::Project1999);
    let (first, number) = zone.check();
    assert_eq!(number, None);
    let repeat = zone.offer(Poll::Presence);
    packet(&repeat, [3, 0, 0, 0, 0]);
    assert_eq!(repeat.events.len(), 0);
    let confirm = |prompt_id| Command::Confirm { prompt_id };
    let late = zone.act(7, confirm(first));
    assert_eq!(late.sent, []);
    assert_eq!(single(&late, 7), &Event::Removed { prompt_id: first });
    refused(&zone.act(7, confirm(first)), 7, Some(first));
    let old = zone.check().0;
    packet(&zone.offer(Poll::Presence), [3, 0, 0, 0, 0]);
    let current = zone.check().0;
    assert_ne!(old, current);
    refused(&zone.act(7, confirm(old)), 7, Some(old));
    refused(
        &zone.act(
            7,
            Command::Answer {
                prompt_id: old,
                number: 1,
            },
        ),
        7,
        Some(old),
    );
    refused(&zone.act(6, confirm(current)), 6, Some(current));
    packet(&zone.offer(Poll::Presence), [3, 0, 0, 0, 0]);
}

fn numeric(zone: &mut Admission) -> (u64, u32) {
    // After 21 callbacks the threshold exceeds even a draw of 100.
    for _ in 0..22 {
        let (prompt_id, code) = zone.check();
        if let Some(n) = code {
            return (prompt_id, n);
        }
        let reply = zone.act(7, Command::Confirm { prompt_id });
        assert_eq!(reply.sent, []);
        assert_eq!(single(&reply, 7), &Event::Resolved { prompt_id });
    }
    panic!("numeric check never offered")
}

#[test]
fn the_typed_number_stays_local_and_the_dialog_still_needs_confirmation() {
    for (answer, repeat) in [(false, true), (true, true), (true, false)] {
        let mut zone = Admission::new(ServerProtocol::Project1999);
        let (prompt_id, number) = numeric(&mut zone);
        assert!((1000..=9999).contains(&number));
        let confirm = Command::Confirm { prompt_id };
        let wrong = zone.act(
            7,
            Command::Answer {
                prompt_id,
                number: 0,
            },
        );
        assert!(wrong.sent.is_empty() && wrong.events.is_empty());
        let again = zone.act(7, confirm);
        assert_eq!(again.sent, []);
        assert_eq!(
            single(&again, 7),
            &Event::Check {
                prompt_id,
                number: Some(number)
            }
        );
        if answer {
            let typed = zone.act(7, Command::Answer { prompt_id, number });
            assert!(typed.sent.is_empty() && typed.events.is_empty());
        }
        if repeat {
            packet(&zone.offer(Poll::Presence), [3, 0, 0, 0, 0]);
        }
        let done = zone.act(7, confirm);
        assert_eq!(done.sent, []);
        assert_eq!(
            single(&done, 7),
            &if repeat {
                Event::Removed { prompt_id }
            } else {
                Event::Resolved { prompt_id }
            }
        );
    }
}

#[test]
fn other_servers_and_the_wrong_admission_refuse_item_list_requests() {
    for server in [
        ServerProtocol::EqEmu,
        ServerProtocol::Takp,
        ServerProtocol::Quarm,
        ServerProtocol::EqEmuRof2,
    ] {
        let mut zone = Admission::new(server);
        assert!(!zone
            .features
            .capabilities()
            .contains(&Capability::ItemLists));
        refused(&zone.act(7, Command::Status), 7, None);
        refused(&zone.act(7, Command::Confirm { prompt_id: 1 }), 7, Some(1));
    }
    let mut zone = Admission::new(ServerProtocol::Project1999);
    refused(&zone.act(6, Command::Status), 6, None);
    zone.world = World::new(7);
    refused(&zone.act(7, Command::Status), 7, None);
}

fn setting(id: u64, enabled: bool) -> ClientCommand {
    let stamp = Stamp {
        session_id: id,
        created: Instant::now().checked_sub(Duration::from_secs(60)).unwrap(),
    };
    ClientCommand::Setting(
        stamp.on(eq_network_game::settings::SettingCommand::ListPolls { enabled }),
    )
}

fn choose(zone: &mut Admission, id: u64, enabled: bool) -> testing::Outcome<()> {
    testing::run(|out| {
        apply_commands_now(
            &[setting(id, enabled)],
            &mut zone.features,
            &mut zone.world,
            out,
            true,
        )
        .unwrap();
    })
}

#[test]
fn the_choice_is_off_by_default_and_confirms_only_the_live_plain_prompt() {
    assert!(!config().answer_list_polls);
    let mut zone = Admission::new(ServerProtocol::Project1999);
    let offer = zone.population();
    let (prompt_id, number) = zone.check();
    assert_eq!(number, None);
    let old = choose(&mut zone, 6, true);
    assert_eq!(old.sent, []);
    let enabled = choose(&mut zone, 7, true);
    assert_eq!(enabled.sent, []);
    assert_eq!(single(&enabled, 7), &Event::Confirmed { prompt_id });
    let duplicate = choose(&mut zone, 7, true);
    assert!(duplicate.sent.is_empty() && duplicate.events.is_empty());
    refused(
        &zone.act(7, Command::Confirm { prompt_id }),
        7,
        Some(prompt_id),
    );
    packet(
        &zone.act(
            7,
            Command::Join {
                prompt_id: offer,
                accept: true,
            },
        ),
        [1, 1, 0, 0, 0],
    );
    choose(&mut zone, 7, false);
    assert_ne!(zone.check().0, prompt_id);
}

#[test]
fn enabling_after_a_miss_does_not_confirm_the_check() {
    let mut zone = Admission::new(ServerProtocol::Project1999);
    let (prompt_id, number) = numeric(&mut zone);
    packet(&zone.offer(Poll::Presence), [3, 0, 0, 0, 0]);
    let enabled = choose(&mut zone, 7, true);
    assert!(enabled.sent.is_empty() && enabled.events.is_empty());
    let late = zone.act(7, Command::Answer { prompt_id, number });
    assert!(late.sent.is_empty() && late.events.is_empty());
    let done = zone.act(7, Command::Confirm { prompt_id });
    assert_eq!(single(&done, 7), &Event::Removed { prompt_id });
    assert_eq!(zone.offer(Poll::Presence).sent, []);
}

#[test]
fn the_option_confirms_a_numbered_prompt_only_after_the_player_enters_the_right_number() {
    for enable_first in [true, false] {
        let mut zone = Admission::new(ServerProtocol::Project1999);
        let (prompt_id, number) = numeric(&mut zone);
        if enable_first {
            let set = choose(&mut zone, 7, true);
            assert!(set.sent.is_empty() && set.events.is_empty());
        }
        let wrong = zone.act(
            7,
            Command::Answer {
                prompt_id,
                number: 0,
            },
        );
        assert!(wrong.sent.is_empty() && wrong.events.is_empty());
        let still_open = zone.act(7, Command::Confirm { prompt_id });
        assert_eq!(
            single(&still_open, 7),
            &Event::Check {
                prompt_id,
                number: Some(number)
            }
        );
        let typed = zone.act(7, Command::Answer { prompt_id, number });
        let response = if enable_first {
            typed
        } else {
            assert!(typed.sent.is_empty() && typed.events.is_empty());
            choose(&mut zone, 7, true)
        };
        assert_eq!(response.sent, []);
        assert_eq!(single(&response, 7), &Event::Confirmed { prompt_id });
        refused(
            &zone.act(7, Command::Confirm { prompt_id }),
            7,
            Some(prompt_id),
        );
        assert_eq!(zone.offer(Poll::Presence).sent, []);
    }
}

#[test]
fn the_choice_can_change_during_death_but_only_for_this_admission() {
    let mut setup = servers::Setup::new("Tester", eq_network_game::food::AutoEat::default());
    let choice = std::rc::Rc::new(Cell::new(false));
    setup.answer_list_polls = std::rc::Rc::clone(&choice);
    let mut zone = Admission::new(ServerProtocol::Project1999);
    zone.features = Features::from_setup(servers::server_type(ServerProtocol::Project1999), &setup);
    let death = WorldEvent::Death(eq_network_game::zoning::Death {
        spawn_id: 7,
        killer_id: 0,
        corpse_id: 9,
        bind_zone_id: 2,
        killing_blow: None,
        corpse_name: None,
    });
    testing::run(|out| {
        zone.features
            .observe(&Message::Event(death), &mut zone.world, out)
            .unwrap();
    });
    assert!(zone.world.lifecycle.is_dead());
    choose(&mut zone, 6, true);
    assert!(!choice.get());
    choose(&mut zone, 7, true);
    assert!(choice.get());
    refused(&zone.act(7, Command::Status), 7, None);
    choose(&mut zone, 7, false);
    assert!(!choice.get());
}

#[test]
fn a_transfer_keeps_only_the_characters_choice_and_starts_with_a_plain_check() {
    let mut config = config();
    config.protocol = ServerProtocol::Project1999;
    let identity = ClientIdentity::new("example-host", "example-user");
    let credentials = credentials();
    let stop = CancellationToken::default();
    let (sender, commands) = mpsc::channel();
    let mut visit = CharacterSession::new(
        &config,
        &identity,
        &credentials,
        &stop,
        None,
        Some(&commands),
    );
    let mut admissions = Vec::new();
    let mut confirmed = Vec::new();
    let mut handler = |event| {
        match event {
            ClientEvent::World(WorldEvent::Entered { session_id, .. }) => {
                if admissions.is_empty() {
                    sender.send(setting(session_id, true))?;
                }
                admissions.push(session_id);
            }
            ClientEvent::World(WorldEvent::ItemList(Admitted {
                session_id,
                event: Event::Confirmed { .. },
            })) => confirmed.push(session_id),
            ClientEvent::World(WorldEvent::ItemList(_)) => panic!("expected a plain confirmation"),
            _ => {}
        }
        Ok(())
    };
    let mut log = Events::new(&config, &mut handler);
    let mut first = Script::titanium(1.0);
    first.packet(0x1253, vec![2]);
    first.transfer();
    let exit = run_script(&visit, &mut first, &mut log).unwrap();
    assert!(matches!(exit, ZoneExit::Direct(_)));
    assert_eq!(first.list_packets.len(), 0);
    visit.on_zone_exit(&exit);
    let mut second = Script::titanium(1.0);
    second.packet(0x1253, vec![2]);
    second.stop_when_drained = Some(stop.clone());
    run_script(&visit, &mut second, &mut log).unwrap();
    assert_eq!(second.list_packets.len(), 0);
    drop(log);
    assert_eq!(admissions.len(), 2);
    assert_eq!(admissions, confirmed);
    assert!(visit.answer_list_polls.get());
    visit.on_zone_exit(&ZoneExit::CharacterSelect);
    assert!(!visit.answer_list_polls.get());
    config.answer_list_polls = true;
    let mut fresh = CharacterSession::new(&config, &identity, &credentials, &stop, None, None);
    assert!(fresh.answer_list_polls.get());
    fresh.answer_list_polls.set(false);
    fresh.on_zone_exit(&ZoneExit::CharacterSelect);
    assert!(fresh.answer_list_polls.get());
}
