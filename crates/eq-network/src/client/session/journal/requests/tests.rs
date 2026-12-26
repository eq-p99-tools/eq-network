use super::super::super::feature::{testing, Feature, World};
use super::super::{tests::Record, Journal};
use super::*;
use crate::client::ClientEvent;
use eq_network_game::{
    message::Message,
    tasks::{self, TaskKind},
    world::WorldEvent,
};
use eq_network_game::{stamp::Admitted, tasks::TaskAnswer};
use eq_network_game::{stamp::Stamp, tasks::TaskCommand};

const QUEST_3: TaskSlot = TaskSlot {
    kind: TaskKind::Quest,
    slot: 3,
};

fn message(opcode: u16, body: &[u8]) -> Message {
    let mut messages = eq_network_game::message::titanium(opcode, body);
    assert_eq!(messages.len(), 1, "{messages:?}");
    messages.remove(0)
}

/// `SendTaskSelector`'s offer of `tasks` from spawn 77.
fn offer(tasks: &[u32]) -> Message {
    from_giver(77, tasks)
}

fn from_giver(giver: u32, tasks: &[u32]) -> Message {
    let mut record = Record::default()
        .word(u32::try_from(tasks.len()).unwrap())
        .word(2)
        .word(giver);
    for task_id in tasks {
        record = record
            .word(*task_id)
            .word(0)
            .word(2)
            .string("Private Offer Words")
            .string("Private offer description")
            .word(0);
    }
    message(tasks::offers::OFFERS_OPCODE, &record.0)
}

fn described(slot: u32, task_id: u32) -> Message {
    let body = Record::default()
        .word(slot)
        .word(task_id)
        .byte(0)
        .word(2)
        .word(0)
        .string("Title")
        .word(0)
        .word(3)
        .word(1_700_000_000)
        .string("Words")
        .byte(1)
        .word(10)
        .word(1)
        .word(1)
        .string("")
        .string("")
        .word(0)
        .byte(0)
        .0;
    message(tasks::DESCRIPTION_OPCODE, &body)
}

fn removed(slot: u32) -> Message {
    message(
        tasks::REMOVAL_OPCODE,
        &Record::default().word(slot).word(2).0,
    )
}

fn completed(count: u32) -> Message {
    let mut record = Record::default().word(count);
    for task_id in 0..count {
        record = record.word(task_id + 1).string("Done").word(5);
    }
    message(tasks::COMPLETED_OPCODE, &record.0)
}

fn accept(generation: u64, task_id: u32) -> ClientCommand {
    ClientCommand::Task(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(TaskCommand::Accept {
            generation,
            task_id,
        }),
    )
}

fn cancel(generation: u64, at: TaskSlot) -> ClientCommand {
    ClientCommand::Task(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(TaskCommand::Cancel { generation, at }),
    )
}

fn history(index: u32) -> ClientCommand {
    ClientCommand::Task(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(TaskCommand::AskHistory { index }),
    )
}

fn timers() -> ClientCommand {
    ClientCommand::Task(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(TaskCommand::ListTimers),
    )
}

/// What one command did: the packets sent, and the refusal told, if any.
fn run(
    journal: &mut Journal,
    world: &mut World,
    command: &ClientCommand,
) -> (Vec<(u16, Vec<u8>)>, Option<String>) {
    assert!(journal.owns(command), "{command:?}");
    let told = testing::run(|out| journal.handle(command, world, out));
    told.result.unwrap();
    let refusal = told.events.iter().find_map(|event| match event {
        ClientEvent::World(WorldEvent::TaskAnswer(Admitted {
            session_id: 5,
            event: TaskAnswer::Refused { reason },
        })) => Some(reason.clone()),
        _ => None,
    });
    let sent = told
        .sent
        .into_iter()
        .map(|packet| (packet.opcode, packet.body))
        .collect();
    (sent, refusal)
}

fn hear(journal: &mut Journal, world: &mut World, news: &Message) -> Vec<ClientEvent> {
    let told = testing::run(|out| journal.observe(news, world, out));
    told.result.unwrap();
    told.events
}

fn sent_nothing(outcome: &(Vec<(u16, Vec<u8>)>, Option<String>)) -> bool {
    outcome.0.is_empty() && outcome.1.is_some()
}

#[test]
fn an_accept_goes_only_for_an_offered_task_while_its_npc_giver_is_held() {
    let mut journal = Journal::default();
    let mut world = World::new(5);
    assert!(sent_nothing(&run(
        &mut journal,
        &mut world,
        &accept(1, 1000)
    )));

    let events = hear(&mut journal, &mut world, &offer(&[1000, 1001]));
    assert!(matches!(
        &events[..],
        [ClientEvent::World(WorldEvent::TaskAnswer(Admitted { session_id: 5, event: TaskAnswer::Offered { generation: 1, offers } }))]
            if offers.giver == 77 && offers.tasks.len() == 2
    ));
    // Not offered, and task 0, are refused; the offer stands.
    assert!(sent_nothing(&run(
        &mut journal,
        &mut world,
        &accept(1, 999)
    )));
    assert!(sent_nothing(&run(&mut journal, &mut world, &accept(1, 0))));
    // The giver isn't a spawn the session holds: refused, and the offer goes.
    let gone = run(&mut journal, &mut world, &accept(1, 1000));
    assert!(sent_nothing(&gone), "{gone:?}");
    assert!(journal.requests.offer.is_none());

    // A corpse is no giver either.
    hear(&mut journal, &mut world, &offer(&[1000, 1001]));
    world
        .spawns
        .insert(testing::spawn(77, SpawnKind::NpcCorpse));
    assert!(sent_nothing(&run(
        &mut journal,
        &mut world,
        &accept(2, 1000)
    )));

    hear(&mut journal, &mut world, &offer(&[1000, 1001]));
    world.spawns.insert(testing::spawn(77, SpawnKind::Npc));
    let (sent, refusal) = run(&mut journal, &mut world, &accept(3, 1001));
    assert_eq!(refusal, None);
    assert_eq!(
        sent,
        [(0x207f, vec![2, 0, 0, 0, 0xe9, 0x03, 0, 0, 77, 0, 0, 0])]
    );
    // One send drops the offer, as EQEmu clears its own.
    assert!(sent_nothing(&run(
        &mut journal,
        &mut world,
        &accept(3, 1000)
    )));
}

#[test]
fn an_offer_in_the_players_own_name_is_taken_from_them() {
    let mut journal = Journal::default();
    let mut world = World::new(5);
    *world.own_spawn = Some(12);
    let of_own = hear_generation(&mut journal, &mut world, 12);
    let (sent, refusal) = run(&mut journal, &mut world, &accept(of_own, 1000));
    assert_eq!(refusal, None);
    assert_eq!(
        sent,
        [(0x207f, vec![2, 0, 0, 0, 0xe8, 0x03, 0, 0, 12, 0, 0, 0])]
    );
    // No spawn has id 0, whatever the session knows of its own.
    *world.own_spawn = None;
    let of_none = hear_generation(&mut journal, &mut world, 0);
    assert!(sent_nothing(&run(
        &mut journal,
        &mut world,
        &accept(of_none, 1000)
    )));
}

fn hear_generation(journal: &mut Journal, world: &mut World, giver: u32) -> u64 {
    let events = hear(journal, world, &from_giver(giver, &[1000]));
    let [ClientEvent::World(WorldEvent::TaskAnswer(Admitted {
        session_id: 5,
        event: TaskAnswer::Offered { generation, offers },
    }))] = events.as_slice()
    else {
        panic!("expected one admitted task offer");
    };
    assert_eq!(offers.giver, giver);
    *generation
}

#[test]
fn a_queued_accept_cannot_take_a_replacement_even_for_the_same_task() {
    for giver in [77_u8, 78] {
        let mut journal = Journal::default();
        let mut world = World::new(5);
        world.spawns.insert(testing::spawn(77, SpawnKind::Npc));
        world
            .spawns
            .insert(testing::spawn(giver.into(), SpawnKind::Npc));
        let first = hear_generation(&mut journal, &mut world, 77);
        let queued = accept(first, 1000);
        let next = hear_generation(&mut journal, &mut world, giver.into());
        assert!(next > first);
        assert!(sent_nothing(&run(&mut journal, &mut world, &queued)));
        let current = accept(next, 1000);
        assert_eq!(
            run(&mut journal, &mut world, &current),
            (
                vec![(0x207f, vec![2, 0, 0, 0, 0xe8, 0x03, 0, 0, giver, 0, 0, 0])],
                None
            )
        );
        assert!(sent_nothing(&run(&mut journal, &mut world, &current)));
    }
}

/// What a decline of giver 77's offer sends.
fn declined() -> (Vec<(u16, Vec<u8>)>, Option<String>) {
    let body = vec![2, 0, 0, 0, 0, 0, 0, 0, 77, 0, 0, 0];
    (vec![(0x207f, body)], None)
}

#[test]
fn a_queued_decline_cannot_dismiss_an_identical_reoffer() {
    let mut journal = Journal::default();
    let mut world = World::new(5);
    let decline =
        |generation| ClientCommand::Task(Stamp::now(5).on(TaskCommand::DeclineAll { generation }));
    let first = hear_generation(&mut journal, &mut world, 77);
    let queued = decline(first);
    let next = hear_generation(&mut journal, &mut world, 77);
    assert!(next > first);
    assert!(sent_nothing(&run(&mut journal, &mut world, &queued)));
    let current = decline(next);
    assert_eq!(run(&mut journal, &mut world, &current), declined());
    assert!(sent_nothing(&run(&mut journal, &mut world, &current)));
}

#[test]
fn a_task_already_held_is_not_accepted_again() {
    let mut journal = Journal::default();
    let mut world = World::new(5);
    world.spawns.insert(testing::spawn(77, SpawnKind::Npc));
    hear(&mut journal, &mut world, &described(3, 1000));
    hear(&mut journal, &mut world, &offer(&[1000]));
    assert!(sent_nothing(&run(
        &mut journal,
        &mut world,
        &accept(1, 1000)
    )));
    assert!(journal.requests.offer.is_some());
}

#[test]
fn an_offer_before_the_admission_is_refused_and_not_kept() {
    let mut journal = Journal::default();
    let mut world = World::new(5);
    journal
        .admit(&offer(&[1000]), &mut world, Instant::now())
        .unwrap();
    assert!(journal.requests.offer.is_none());
    let told = testing::run(|out| journal.admitted(&mut world, out));
    told.result.unwrap();
    let gaps: Vec<_> = told
        .events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::Gap(gap) => Some(gap),
            _ => None,
        })
        .collect();
    assert_eq!(gaps.len(), 1);
    assert_eq!(
        (gaps[0].opcode, gaps[0].sample.as_ref()),
        (tasks::offers::OFFERS_OPCODE, None)
    );
    let said = format!("{:?}", told.events);
    assert!(!said.contains("Private"), "{said}");
}

#[test]
fn a_decline_answers_with_task_zero_once_even_with_the_giver_gone() {
    let mut journal = Journal::default();
    let mut world = World::new(5);
    let decline = ClientCommand::Task(Stamp::now(5).on(TaskCommand::DeclineAll { generation: 1 }));
    assert!(sent_nothing(&run(&mut journal, &mut world, &decline)));
    hear(&mut journal, &mut world, &offer(&[1000]));
    assert_eq!(run(&mut journal, &mut world, &decline), declined());
    assert!(sent_nothing(&run(&mut journal, &mut world, &decline)));
    world.spawns.insert(testing::spawn(77, SpawnKind::Npc));
    assert!(sent_nothing(&run(
        &mut journal,
        &mut world,
        &accept(1, 1000)
    )));
}

#[test]
fn a_cancel_needs_a_held_entry_and_goes_once_until_the_removal() {
    let mut journal = Journal::default();
    let mut world = World::new(5);
    assert!(sent_nothing(&run(
        &mut journal,
        &mut world,
        &cancel(1, QUEST_3)
    )));
    for at in [
        TaskSlot {
            kind: TaskKind::Quest,
            slot: 19,
        },
        TaskSlot {
            kind: TaskKind::Task,
            slot: 1,
        },
    ] {
        assert!(sent_nothing(&run(&mut journal, &mut world, &cancel(1, at))));
    }
    hear(&mut journal, &mut world, &described(3, 1000));
    assert_eq!(
        run(&mut journal, &mut world, &cancel(1, QUEST_3)),
        (vec![(0x3ba8, vec![3, 0, 0, 0, 2, 0, 0, 0])], None)
    );
    // A second waits for the server's removal.
    assert!(sent_nothing(&run(
        &mut journal,
        &mut world,
        &cancel(1, QUEST_3)
    )));
    hear(&mut journal, &mut world, &removed(3));
    assert!(sent_nothing(&run(
        &mut journal,
        &mut world,
        &cancel(1, QUEST_3)
    )));
    hear(&mut journal, &mut world, &described(3, 1001));
    assert_eq!(
        run(&mut journal, &mut world, &cancel(2, QUEST_3)).0.len(),
        1
    );

    // A new zone holds no cancel and no offer.
    hear(&mut journal, &mut world, &offer(&[1000]));
    journal.connection_ended(&mut world);
    let requests = &journal.requests;
    assert!(requests.cancelling.is_empty() && requests.offer.is_none());
}

/// The generation the journal tells for the entry it describes.
fn entry_generation(journal: &mut Journal, world: &mut World, slot: u32, task_id: u32) -> u64 {
    let events = hear(journal, world, &described(slot, task_id));
    let [ClientEvent::World(WorldEvent::TaskAnswer(Admitted {
        session_id: 5,
        event: TaskAnswer::Described { generation, .. },
    }))] = events.as_slice()
    else {
        panic!("expected one admitted description");
    };
    *generation
}

#[test]
fn a_queued_cancel_cannot_reach_the_slot_s_next_entry_even_of_the_same_task() {
    for next_task in [1000, 1001] {
        let mut journal = Journal::default();
        let mut world = World::new(5);
        let first = entry_generation(&mut journal, &mut world, 3, 1000);
        let queued = cancel(first, QUEST_3);
        hear(&mut journal, &mut world, &removed(3));
        let next = entry_generation(&mut journal, &mut world, 3, next_task);
        assert!(next > first);
        assert!(sent_nothing(&run(&mut journal, &mut world, &queued)));
        // The refusal leaves the entry there open to its own cancel.
        assert_eq!(
            run(&mut journal, &mut world, &cancel(next, QUEST_3)),
            (vec![(0x3ba8, vec![3, 0, 0, 0, 2, 0, 0, 0])], None)
        );
    }
}

#[test]
fn an_entry_described_again_keeps_its_generation_and_another_task_does_not() {
    let mut journal = Journal::default();
    let mut world = World::new(5);
    let first = entry_generation(&mut journal, &mut world, 3, 1000);
    // The server describes an entry again after each of its steps.
    assert_eq!(entry_generation(&mut journal, &mut world, 3, 1000), first);
    let other_slot = entry_generation(&mut journal, &mut world, 4, 1002);
    assert!(other_slot > first);
    // Another task without a removal between is another entry too.
    let replaced = entry_generation(&mut journal, &mut world, 3, 1001);
    assert!(replaced > other_slot);
    assert!(sent_nothing(&run(
        &mut journal,
        &mut world,
        &cancel(first, QUEST_3)
    )));
}

#[test]
fn an_entry_told_at_the_admission_can_be_cancelled_by_its_generation() {
    let mut journal = Journal::default();
    let mut world = World::new(5);
    journal
        .admit(&described(3, 1000), &mut world, Instant::now())
        .unwrap();
    let told = testing::run(|out| journal.admitted(&mut world, out));
    told.result.unwrap();
    let [ClientEvent::World(WorldEvent::TaskAnswer(Admitted {
        event: TaskAnswer::Described { generation, .. },
        ..
    }))] = told.events.as_slice()
    else {
        panic!("expected one description at the admission");
    };
    let sent = run(&mut journal, &mut world, &cancel(*generation, QUEST_3)).0;
    assert_eq!(sent, [(0x3ba8, vec![3, 0, 0, 0, 2, 0, 0, 0])]);
}

#[test]
fn a_short_finished_list_replaces_the_old_rows_without_guessing_history_indices() {
    for before_admission in [true, false] {
        let mut journal = Journal::default();
        let mut world = World::new(5);
        let short = message(
            tasks::COMPLETED_OPCODE,
            &Record::default().word(3).word(77).string("Done").word(5).0,
        );
        let events = if before_admission {
            journal.admit(&short, &mut world, Instant::now()).unwrap();
            let told = testing::run(|out| journal.admitted(&mut world, out));
            told.result.unwrap();
            told.events
        } else {
            hear(&mut journal, &mut world, &completed(3));
            hear(&mut journal, &mut world, &short)
        };
        assert!(matches!(events.as_slice(), [
            ClientEvent::World(WorldEvent::TaskAnswer(Admitted {
                session_id: 5,
                event: TaskAnswer::Completed { list }
            }))
        ] if list.len() == 1 && list[0].task_id == 77));
        assert!(sent_nothing(&run(&mut journal, &mut world, &history(0))));
        assert!(sent_nothing(&run(&mut journal, &mut world, &history(1))));
        hear(&mut journal, &mut world, &completed(1));
        assert_eq!(
            run(&mut journal, &mut world, &history(0)),
            (vec![(0x5df4, vec![0; 4])], None)
        );
    }
}

#[test]
fn a_history_names_a_listed_task_and_is_paced() {
    let mut journal = Journal::default();
    let mut world = World::new(5);
    assert!(sent_nothing(&run(&mut journal, &mut world, &history(0))));
    hear(&mut journal, &mut world, &completed(2));
    assert!(sent_nothing(&run(&mut journal, &mut world, &history(2))));
    assert_eq!(
        run(&mut journal, &mut world, &history(1)),
        (vec![(0x5df4, vec![1, 0, 0, 0])], None)
    );
    assert!(sent_nothing(&run(&mut journal, &mut world, &history(0))));
    journal.requests.history_sent = Instant::now().checked_sub(PACE);
    assert_eq!(run(&mut journal, &mut world, &history(0)).0.len(), 1);

    let reply = Record::default().word(1).word(0).0;
    let events = hear(
        &mut journal,
        &mut world,
        &message(tasks::offers::HISTORY_OPCODE, &reply),
    );
    assert!(matches!(
        &events[..],
        [ClientEvent::World(WorldEvent::TaskAnswer(Admitted { session_id: 5, event: TaskAnswer::History { history } }))]
            if history.index == 1
    ));
}

#[test]
fn task_timers_are_paced() {
    let mut journal = Journal::default();
    let mut world = World::new(5);
    assert_eq!(
        run(&mut journal, &mut world, &timers()),
        (vec![(0x6a1d, vec![])], None)
    );
    assert!(sent_nothing(&run(&mut journal, &mut world, &timers())));
    journal.requests.timers_sent = Instant::now().checked_sub(PACE);
    assert_eq!(run(&mut journal, &mut world, &timers()).0.len(), 1);
}
