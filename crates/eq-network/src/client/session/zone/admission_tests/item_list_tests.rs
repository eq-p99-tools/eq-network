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
        assert!(response.sent.is_empty());
        let Event::Check { prompt_id, number } = single(&response, 7) else {
            panic!("missing check")
        };
        (*prompt_id, *number)
    }

    fn population(&mut self) -> u64 {
        let response = self.offer(Poll::Population { players: 9 });
        assert!(response.sent.is_empty());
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
    assert!(result.sent.is_empty());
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
    assert!(no.sent.is_empty());
    assert_eq!(single(&no, 7), &Event::Resolved { prompt_id });
    refused(&zone.act(7, join(prompt_id)), 7, Some(prompt_id));
    let finished = zone.act(7, Command::Confirm { prompt_id: check });
    assert_eq!(single(&finished, 7), &Event::Resolved { prompt_id: check });
    assert!(finished.sent.is_empty());
}

#[test]
fn a_repeat_retires_the_check_until_callback_or_replacement() {
    let mut zone = Admission::new(ServerProtocol::Project1999);
    let (first, number) = zone.check();
    assert_eq!(number, None);
    let repeat = zone.offer(Poll::Presence);
    packet(&repeat, [3, 0, 0, 0, 0]);
    assert!(repeat.events.is_empty());
    let confirm = |prompt_id| Command::Confirm { prompt_id };
    let late = zone.act(7, confirm(first));
    assert!(late.sent.is_empty());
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
        assert!(reply.sent.is_empty());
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
        assert!(again.sent.is_empty());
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
        assert!(done.sent.is_empty());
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
