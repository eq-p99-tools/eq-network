use super::super::{actions, feature::testing};
use super::*;
use crate::client::ConnectionStage;
use eq_network_game::alternate_advancement::{Points, Progress, Rank, Selection, Timer};
use eq_network_game::hazards::HazardAnswer;
use eq_network_game::stamp::Stamp;

fn entered(out: &mut Out<'_, '_>) -> Result<()> {
    out.log.send(ClientEvent::World(WorldEvent::Entered {
        capabilities: vec![eq_network_game::world::Capability::Drowning],
        choices: Vec::new(),
        session_id: 5,
        zone: "synthetic".into(),
        zone_id: 1,
        player: Box::new(testing::player(7)),
        far_clip: None,
        server: eq_network_game::server_rules::Server::EqEmu,
    }))
}

#[test]
fn staged_facts_are_one_ordered_batch_between_admission_and_ready() {
    let mut feature = AlternateAdvancement::default();
    let mut world = World::new(5);
    let mut facts = vec![
        Update::Selections(Some(Vec::new())),
        Update::Selections(Some(vec![Selection { id: 1, value: 99 }])),
    ];
    facts.extend((1..=113).map(|id| Update::Definition {
        id,
        rank: Some(Rank {
            id,
            hotkey_sid: 0,
            hotkey_sid2: 0,
            title_sid: 0,
            desc_sid: 0,
            required_level: 1,
            cost: 1,
            sequence: id,
            rank: 1,
            prereq_skill: 0,
            prereq_minpoints: 0,
            kind: 1,
            spellid: -1,
            spell_type: 0,
            spell_refresh: 0,
            classes: 2,
            max_level: 1,
            last_id: -1,
            next_id: -1,
            cost2: 1,
            effects: Vec::new(),
        }),
    }));
    // Points, experience and a timer stage in received order too.
    facts.extend([
        Update::Points(Some(Points {
            aapoints_spent: 1,
            aapoints: 2,
            exp_aa: 3,
        })),
        Update::Progress(Some(Progress {
            experience: 165,
            unspent: 2,
            percentage: 50,
        })),
        Update::Timer(Timer {
            begin: 1,
            ability: 9,
            end: 2,
        }),
    ]);
    let before = testing::run(|_| {
        for update in &facts {
            feature
                .admit(
                    &Message::AlternateAdvancement(update.clone()),
                    &mut world,
                    Instant::now(),
                )
                .unwrap();
        }
    });
    assert!(before.events.is_empty());
    let outcome = testing::run(|out| {
        entered(out)?;
        feature.admitted(&mut world, out)?;
        out.log.send(ClientEvent::Progress(ConnectionStage::Ready))
    });
    outcome.result.unwrap();
    assert_eq!(facts.len(), 118);
    assert!(matches!(outcome.events.as_slice(), [
        ClientEvent::World(WorldEvent::Entered { session_id: 5, .. }),
        ClientEvent::World(WorldEvent::HazardAnswer(Admitted { session_id: 5, event: HazardAnswer::LiquidRevision { revision: 0 } })),
        ClientEvent::World(WorldEvent::AdvancementAnswer(Admitted { session_id: 5, event: AdvancementAnswer::Updated { updates } })),
        ClientEvent::World(WorldEvent::HazardAnswer(Admitted { session_id: 5, event: HazardAnswer::LiquidRevision { revision: 1 } })),
        ClientEvent::Progress(ConnectionStage::Ready),
    ] if updates == &facts));
}

#[test]
fn empty_stage_sends_nothing_and_ongoing_facts_publish_immediately() {
    let mut feature = AlternateAdvancement::default();
    let mut world = World::new(5);
    let empty = testing::run(|out| feature.admitted(&mut world, out));
    empty.result.unwrap();
    assert!(empty.events.is_empty());
    let outcome = testing::run(|out| {
        entered(out)?;
        feature.observe(
            &Message::AlternateAdvancement(Update::Unknown),
            &mut world,
            out,
        )
    });
    outcome.result.unwrap();
    assert!(matches!(&outcome.events[2..], [
        ClientEvent::World(WorldEvent::AdvancementAnswer(Admitted { session_id: 5, event: AdvancementAnswer::Updated { updates } })),
        ClientEvent::World(WorldEvent::HazardAnswer(Admitted { session_id: 5, event: HazardAnswer::LiquidRevision { revision: 1 } })),
    ] if updates == &[Update::Unknown]));
}

#[test]
fn the_staging_bound_retains_exact_limit_then_withdraws_on_overflow() {
    for overflow in [false, true] {
        let mut feature = AlternateAdvancement::default();
        let mut world = World::new(5);
        // Points and experience staged before an overflow are withdrawn
        // with it, not silently lost.
        let mut facts: Vec<_> = (1..MAX_STAGED - 1)
            .map(|id| Update::Definition {
                id: u32::try_from(id).unwrap(),
                rank: None,
            })
            .collect();
        facts.extend([
            Update::Points(Some(Points {
                aapoints_spent: 1,
                aapoints: 2,
                exp_aa: 3,
            })),
            Update::Progress(Some(Progress {
                experience: 1,
                unspent: 2,
                percentage: 3,
            })),
        ]);
        assert_eq!(facts.len(), MAX_STAGED);
        for update in &facts {
            feature
                .admit(
                    &Message::AlternateAdvancement(update.clone()),
                    &mut world,
                    Instant::now(),
                )
                .unwrap();
        }
        if overflow {
            for update in [Update::Unknown, Update::Selections(Some(Vec::new()))] {
                feature
                    .admit(
                        &Message::AlternateAdvancement(update),
                        &mut world,
                        Instant::now(),
                    )
                    .unwrap();
            }
        }
        let outcome = testing::run(|out| feature.admitted(&mut world, out));
        outcome.result.unwrap();
        let expected = if overflow { OVERFLOW.to_vec() } else { facts };
        assert!(matches!(outcome.events.as_slice(), [
            ClientEvent::World(WorldEvent::AdvancementAnswer(Admitted { session_id: 5, event: AdvancementAnswer::Updated { updates } })),
        ] if updates == &expected));
    }
}

/// A rank definition with the fields the gates read; the rest zero.
fn rank(id: u32, last_id: i32, cost: u32, required_level: u32, spellid: i32) -> Rank {
    Rank {
        id,
        hotkey_sid: 0,
        hotkey_sid2: 0,
        title_sid: 0,
        desc_sid: 0,
        required_level,
        cost,
        sequence: id,
        rank: 1,
        prereq_skill: 0,
        prereq_minpoints: 0,
        kind: 1,
        spellid,
        spell_type: 0,
        spell_refresh: 0,
        // A Wizard's bit (class 12).
        classes: 1 << 12,
        max_level: 3,
        last_id,
        next_id: -1,
        cost2: cost,
        effects: Vec::new(),
    }
}

fn offer(id: u32, rank: Rank) -> Update {
    Update::Definition {
        id,
        rank: Some(rank),
    }
}

fn points(aapoints: u32) -> Update {
    Update::Points(Some(Points {
        aapoints_spent: 0,
        aapoints,
        exp_aa: 0,
    }))
}

fn progress(unspent: u16) -> Update {
    Update::Progress(Some(Progress {
        experience: 0,
        unspent,
        percentage: 0,
    }))
}

/// An admitted level-51 Wizard whose sends are listed, with the facts
/// staged and published.
fn admitted(facts: &[Update]) -> (AlternateAdvancement, World) {
    let mut world = World::new(5);
    let mut player = testing::player(7);
    player.level = 51;
    player.class = Some(12);
    world.player.admit(player);
    let mut feature = AlternateAdvancement::listed();
    for update in facts {
        feature
            .admit(
                &Message::AlternateAdvancement(update.clone()),
                &mut world,
                Instant::now(),
            )
            .unwrap();
    }
    testing::run(|out| feature.admitted(&mut world, out))
        .result
        .unwrap();
    (feature, world)
}

fn run(
    feature: &mut AlternateAdvancement,
    world: &mut World,
    command: &ClientCommand,
) -> testing::Outcome<Result<()>> {
    let outcome = testing::run(|out| feature.handle(command, world, out));
    outcome.result.as_ref().unwrap();
    outcome
}

/// The refusal told, if any; a refused request sends nothing, and a
/// sent one is told no refusal.
fn refusal(outcome: &testing::Outcome<Result<()>>) -> Option<Refusal> {
    let refusal = outcome.events.iter().find_map(|event| match event {
        ClientEvent::World(WorldEvent::AdvancementAnswer(Admitted {
            session_id: 5,
            event: AdvancementAnswer::Refused { refusal, .. },
        })) => *refusal,
        _ => None,
    });
    assert_eq!(refusal.is_some(), outcome.sent.is_empty());
    refusal
}

fn train(rank_id: u32) -> ClientCommand {
    ClientCommand::Advancement(Stamp::now(5).on(AdvancementCommand::Train { rank_id }))
}

fn observe(feature: &mut AlternateAdvancement, world: &mut World, update: Update) {
    testing::run(|out| feature.observe(&Message::AlternateAdvancement(update), world, out))
        .result
        .unwrap();
}

/// The table of a Wizard who owns rank 10 of one ability (11 follows
/// it) and none of another (20), plus ranks the gates refuse.
fn table() -> Vec<Update> {
    vec![
        // The profile's form: an ability's first rank, by its id.
        Update::Selections(Some(vec![Selection { id: 10, value: 1 }])),
        offer(10, rank(10, -1, 1, 51, 2_000)),
        offer(11, rank(11, 10, 3, 51, 2_000)),
        offer(20, rank(20, -1, 2, 51, -1)),
        // Its rank before is not in the table.
        offer(31, rank(31, 30, 1, 51, -1)),
        offer(40, rank(40, -1, 9, 51, -1)),
        offer(50, rank(50, -1, 1, 52, -1)),
        offer(
            60,
            Rank {
                classes: 1 << 1,
                ..rank(60, -1, 1, 1, -1)
            },
        ),
        points(3),
    ]
}

#[test]
fn only_the_listed_feature_lists_and_owns_the_sends() {
    let feature = AlternateAdvancement::default();
    assert_eq!(feature.capabilities(), Vec::new());
    assert!(!feature.owns(&train(11)));
    let listed = AlternateAdvancement::listed();
    assert_eq!(
        listed.capabilities(),
        vec![crate::world::Capability::AlternateAdvancement]
    );
    assert!(listed.owns(&train(11)));
}

#[test]
fn training_a_first_rank_accepts_zero_and_negative_previous_ids() {
    for previous in [0, -1] {
        let (mut feature, mut world) = admitted(&[
            Update::Selections(Some(Vec::new())),
            offer(20, rank(20, previous, 2, 51, -1)),
            points(2),
        ]);
        let sent = run(&mut feature, &mut world, &train(20));
        assert_eq!(refusal(&sent), None);
        assert_eq!(sent.sent.len(), 1);
        assert_eq!(sent.sent[0].body[4], 20);
    }
}

#[test]
fn a_train_goes_only_for_an_offered_unowned_rank_the_player_can_buy() {
    let (mut feature, mut world) = admitted(&table());
    for (rank_id, expected) in [
        (99, Refusal::NotOffered),
        // Owned by the selection, and by the rank that follows it.
        (10, Refusal::Owned),
        (31, Refusal::PreviousNotOwned),
        (40, Refusal::TooFewPoints),
        (50, Refusal::LevelTooLow),
        (60, Refusal::WrongClass),
    ] {
        let outcome = run(&mut feature, &mut world, &train(rank_id));
        assert_eq!(refusal(&outcome), Some(expected), "{rank_id}");
    }
    let sent = run(&mut feature, &mut world, &train(11));
    assert_eq!(
        (sent.sent[0].opcode, sent.sent[0].body.as_slice()),
        (
            0x0681,
            [3, 0, 0, 0, 11, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0].as_slice()
        )
    );
    // One train in flight: the next waits for the answer.
    let waiting = run(&mut feature, &mut world, &train(20));
    assert_eq!(refusal(&waiting), Some(Refusal::AwaitingAnswer));
    // OP_RespondAA names the exact owned rank, and AAExpUpdate ends
    // the answer with the points left.
    observe(
        &mut feature,
        &mut world,
        Update::Selections(Some(vec![Selection { id: 11, value: 4 }])),
    );
    let still = run(&mut feature, &mut world, &train(20));
    assert_eq!(refusal(&still), Some(Refusal::AwaitingAnswer));
    observe(&mut feature, &mut world, progress(0));
    let poor = run(&mut feature, &mut world, &train(20));
    assert_eq!(refusal(&poor), Some(Refusal::TooFewPoints));
    observe(&mut feature, &mut world, progress(2));
    let bought = run(&mut feature, &mut world, &train(20));
    assert_eq!(bought.sent[0].body[4], 20);
    assert_eq!(refusal(&bought), None);
    // An answer that never comes frees the next train after the wait.
    feature.training.as_mut().unwrap().sent = Instant::now().checked_sub(TRAIN_WAIT).unwrap();
    let after = run(&mut feature, &mut world, &train(11));
    assert_eq!(refusal(&after), Some(Refusal::Owned));
}

#[test]
fn what_is_not_known_or_withdrawn_refuses_a_train() {
    // No selections, no points.
    for missing in [0, 1] {
        let mut facts = table();
        facts.remove(if missing == 0 { 0 } else { facts.len() - 1 });
        let (mut feature, mut world) = admitted(&facts);
        let outcome = run(&mut feature, &mut world, &train(20));
        assert_eq!(refusal(&outcome), Some(Refusal::Unknown));
    }
    // An unknown level or class.
    for player in [0, 1] {
        let (mut feature, mut world) = admitted(&table());
        let known = world.player.corrected().unwrap();
        if player == 0 {
            known.level = 0;
        } else {
            known.class = None;
        }
        let outcome = run(&mut feature, &mut world, &train(20));
        assert_eq!(refusal(&outcome), Some(Refusal::Unknown));
    }
    // The current level counts: a level gained this admission.
    let (mut feature, mut world) = admitted(&table());
    world.player.corrected().unwrap().level = 52;
    let outcome = run(&mut feature, &mut world, &train(50));
    assert_eq!(refusal(&outcome), None);
    // Each withdrawal clears its part of the view.
    for withdrawal in [
        Update::Definition { id: 20, rank: None },
        Update::DefinitionsUnknown,
        Update::Unknown,
    ] {
        let (mut feature, mut world) = admitted(&table());
        observe(&mut feature, &mut world, withdrawal);
        let outcome = run(&mut feature, &mut world, &train(20));
        assert_eq!(refusal(&outcome), Some(Refusal::NotOffered));
    }
    for withdrawal in [
        Update::Selections(None),
        Update::Points(None),
        Update::Progress(None),
    ] {
        let (mut feature, mut world) = admitted(&table());
        observe(&mut feature, &mut world, withdrawal);
        let outcome = run(&mut feature, &mut world, &train(20));
        assert_eq!(refusal(&outcome), Some(Refusal::Unknown));
    }
    // An overflowed stage withdraws everything.
    let mut facts = table();
    facts.extend(
        (1000..1000 + u32::try_from(MAX_STAGED).unwrap())
            .map(|id| offer(id, rank(id, -1, 1, 1, -1))),
    );
    let (mut feature, mut world) = admitted(&facts);
    let outcome = run(&mut feature, &mut world, &train(20));
    assert_eq!(refusal(&outcome), Some(Refusal::NotOffered));
}

#[test]
fn the_view_keeps_at_most_its_bound_of_definitions() {
    let (mut feature, mut world) = admitted(&table());
    let kept = feature.view.definitions.len();
    let first = 1000;
    let last = first + u32::try_from(MAX_DEFINITIONS - kept).unwrap();
    for id in first..=last {
        observe(&mut feature, &mut world, offer(id, rank(id, -1, 1, 1, -1)));
    }
    assert_eq!(feature.view.definitions.len(), MAX_DEFINITIONS);
    let past = run(&mut feature, &mut world, &train(last));
    assert_eq!(refusal(&past), Some(Refusal::NotOffered));
    // A kept one is still replaced in place.
    observe(&mut feature, &mut world, offer(20, rank(20, -1, 1, 1, -1)));
    let kept = run(&mut feature, &mut world, &train(20));
    assert_eq!(refusal(&kept), None);
}

#[test]
fn an_activation_goes_for_an_owned_rank_with_an_ability_at_a_pace() {
    let (mut feature, mut world) = admitted(&table());
    let activate = |rank_id, target| {
        ClientCommand::Advancement(
            Stamp::now(5).on(AdvancementCommand::Activate { rank_id, target }),
        )
    };
    for (rank_id, target, expected) in [
        (99, None, Refusal::NotOffered),
        // Not owned; owned with no ability; spawn 0.
        (11, None, Refusal::NotActivatable),
        (20, None, Refusal::NotActivatable),
        (10, Some(0), Refusal::OutOfRange),
    ] {
        let outcome = run(&mut feature, &mut world, &activate(rank_id, target));
        assert_eq!(refusal(&outcome), Some(expected), "{rank_id}");
    }
    let used = run(&mut feature, &mut world, &activate(10, Some(300)));
    assert_eq!(
        used.sent[0].body,
        [0, 0, 0, 0, 10, 0, 0, 0, 44, 1, 0, 0, 0, 0, 0, 0]
    );
    let again = run(&mut feature, &mut world, &activate(10, None));
    assert_eq!(refusal(&again), Some(Refusal::TooSoon));
    feature.activated = Instant::now().checked_sub(PACE);
    let later = run(&mut feature, &mut world, &activate(10, None));
    assert_eq!(refusal(&later), None);
    assert_eq!(later.sent.len(), 1);
}

#[test]
fn a_maxed_ability_above_rank_one_is_unowned_until_the_exact_ids_come() {
    // Rank 72 is the last of an ability whose first rank is 70: the
    // table offers it alone, with nothing after it, and the profile
    // names only the first rank (F1).
    let (mut feature, mut world) = admitted(&[
        Update::Selections(Some(vec![Selection { id: 70, value: 3 }])),
        offer(72, rank(72, 71, 1, 51, 3_000)),
        points(3),
    ]);
    let activate = ClientCommand::Advancement(Stamp::now(5).on(AdvancementCommand::Activate {
        rank_id: 72,
        target: None,
    }));
    let early = run(&mut feature, &mut world, &activate);
    assert_eq!(refusal(&early), Some(Refusal::NotActivatable));
    // Nor can it be bought: the rank before is not offered.
    let bought = run(&mut feature, &mut world, &train(72));
    assert_eq!(refusal(&bought), Some(Refusal::PreviousNotOwned));
    // OP_RespondAA names the exact owned rank.
    observe(
        &mut feature,
        &mut world,
        Update::Selections(Some(vec![Selection { id: 72, value: 6 }])),
    );
    let used = run(&mut feature, &mut world, &activate);
    assert_eq!(refusal(&used), None);
    assert_eq!(used.sent[0].body[4], 72);
}

#[test]
fn a_split_of_zero_turns_it_off_and_above_one_hundred_is_refused() {
    let (mut feature, mut world) = admitted(&[]);
    let split = |percentage| {
        ClientCommand::Advancement(Stamp::now(5).on(AdvancementCommand::SetSplit { percentage }))
    };
    let refused = run(&mut feature, &mut world, &split(101));
    assert_eq!(refusal(&refused), Some(Refusal::OutOfRange));
    let off = run(&mut feature, &mut world, &split(0));
    assert_eq!(
        off.sent[0].body,
        [2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
    );
    let soon = run(&mut feature, &mut world, &split(50));
    assert_eq!(refusal(&soon), Some(Refusal::TooSoon));
    feature.split = Instant::now().checked_sub(PACE);
    let set = run(&mut feature, &mut world, &split(50));
    assert_eq!(
        set.sent[0].body,
        [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 50, 0, 0, 0]
    );
}

#[test]
fn a_request_for_an_earlier_admission_is_refused_without_a_reason_kind() {
    let command = train(11);
    let reason = actions::stale(
        &ClientCommand::Advancement(Stamp::now(4).on(AdvancementCommand::Train { rank_id: 11 })),
        5,
        Instant::now(),
    )
    .unwrap();
    let outcome = testing::run(|out| actions::refuse(&command, reason, out.log));
    assert!(outcome.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::AdvancementAnswer(Admitted {
            session_id: 5,
            event: AdvancementAnswer::Refused { refusal: None, .. }
        }))
    )));
}

/// A request run on another generation's wire.
fn run_on(
    wire: &'static dyn super::super::wire::Wire,
    feature: &mut AlternateAdvancement,
    world: &mut World,
    command: &ClientCommand,
) -> testing::Outcome<Result<()>> {
    let outcome = testing::run_on(wire, |out| feature.handle(command, world, out));
    outcome.result.as_ref().unwrap();
    outcome
}

#[test]
fn on_eqmac_only_the_split_goes_until_the_clients_aa_data() {
    use super::super::wire::EqMac;
    let (mut feature, mut world) = admitted(&[]);
    let activate = |rank_id, target| {
        ClientCommand::Advancement(
            Stamp::now(5).on(AdvancementCommand::Activate { rank_id, target }),
        )
    };
    for (command, expected) in [
        (train(0), Refusal::NotOffered),
        (train(227), Refusal::NotOffered),
        // M1: a Mac id the server would take, held for R49-41b.
        (train(12), Refusal::Unknown),
        (activate(300, None), Refusal::NotOffered),
        // M2: TAKP's text names no target.
        (activate(12, Some(300)), Refusal::OutOfRange),
        // M3: passive or not is the client's data.
        (activate(12, None), Refusal::Unknown),
    ] {
        let outcome = run_on(&EqMac, &mut feature, &mut world, &command);
        assert_eq!(refusal(&outcome), Some(expected), "{command:?}");
        feature.activated = None;
    }

    let split = |percentage| {
        ClientCommand::Advancement(Stamp::now(5).on(AdvancementCommand::SetSplit { percentage }))
    };
    // M4: turning it on needs a known level of 51 or more.
    for (level, expected) in [(0, Refusal::Unknown), (50, Refusal::LevelTooLow)] {
        world.player.corrected().unwrap().level = level;
        let outcome = run_on(&EqMac, &mut feature, &mut world, &split(50));
        assert_eq!(refusal(&outcome), Some(expected), "{level}");
    }
    // Turning it off goes at any level.
    let off = run_on(&EqMac, &mut feature, &mut world, &split(0));
    assert_eq!(refusal(&off), None);
    assert_eq!(
        (
            off.sent[0].opcode,
            &off.sent[0].body[..4],
            off.sent[0].body.len()
        ),
        (0x1442, b"off\0".as_slice(), 256)
    );
    feature.split = None;
    world.player.corrected().unwrap().level = 51;
    let on = run_on(&EqMac, &mut feature, &mut world, &split(50));
    assert_eq!(&on.sent[0].body[..6], b"on 50\0");
    feature.split = None;
    let over = run_on(&EqMac, &mut feature, &mut world, &split(101));
    assert_eq!(refusal(&over), Some(Refusal::OutOfRange));
}

#[test]
fn rof2_sends_no_aa_request() {
    use super::super::wire::Rof2;
    let (mut feature, mut world) = admitted(&table());
    for command in [
        train(11),
        ClientCommand::Advancement(Stamp::now(5).on(AdvancementCommand::Activate {
            rank_id: 10,
            target: None,
        })),
        ClientCommand::Advancement(
            Stamp::now(5).on(AdvancementCommand::SetSplit { percentage: 50 }),
        ),
    ] {
        let outcome = run_on(&Rof2, &mut feature, &mut world, &command);
        assert_eq!(refusal(&outcome), Some(Refusal::NotOffered), "{command:?}");
    }
}
