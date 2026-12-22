//! Manual book actions through the admitted zone dispatcher and real preparation.
use super::super::{casting::Casting, feature::testing, spellbook::Spellbook};
use super::*;
use eq_network_game::{
    command::EncodedCommand,
    spells::{self, BookActionStatus, CastCommand, SpellBook, SpellUpdate},
    world::PostureState,
};

fn fixture(posture: Option<PostureState>) -> (Features, World) {
    let mut features = Features {
        provided: vec![
            Box::new(Casting::with_titanium_combat(true, Duration::from_secs(60))),
            Box::new(Spellbook::new(super::super::spellbook::Edits::default())),
        ],
        choices: vec![],
        server: eq_network_game::server_rules::Server::EqEmu,
        answers_list_polls: false,
        dialect: eq_network_game::GameDialect::Titanium,
        server_filters_at_once: false,
        gameplay_departures: true,
    };
    let mut world = World::new(1);
    *world.admitted.write(&OWNER) = Some(Instant::now());
    *world.own_spawn = Some(7);
    let mut player = testing::player(7);
    player.class = Some(1);
    player.memorized_spells[0] = Some(202);
    world.player.admit(player);
    if let Some(posture) = posture {
        world.posture.observed(posture);
    }
    let mut profile = vec![0; 19592];
    // Memorization needs a known spell. Scribing needs a different, unlearned one.
    profile[2312..2316].copy_from_slice(&73_u32.to_le_bytes());
    let book = SpellBook::titanium_profile(&profile).unwrap();
    features
        .admit(
            &Message::Event(WorldEvent::SpellBook(book.clone())),
            &mut world,
            Instant::now(),
        )
        .unwrap();
    let mut scroll = testing::item(30);
    scroll.scroll_spell = Some(74);
    let mut inventory = eq_network_game::inventory::Inventory::default();
    inventory.apply(eq_network_game::inventory::InventoryUpdate::Snapshot(vec![
        scroll,
    ]));
    *world.inventory = inventory.into();
    book.check_scribe(&world.inventory, world.inventory.revision(), 2, 74)
        .expect("a valid, unlearned cursor scroll and an empty book slot");
    (features, world)
}

fn submit(
    features: &mut Features,
    world: &mut World,
    command: ClientCommand,
) -> testing::Outcome<Result<Option<ZoneExit>>> {
    testing::run(|out| apply_commands_now(&[command], features, world, out, true))
}

fn begin(features: &mut Features, world: &mut World, acknowledged: bool) {
    let sent = submit(
        features,
        world,
        ClientCommand::Casting(Stamp::now(1).on(CastCommand::Spell {
            request_id: 1,
            gem: 0,
            spell_id: 202,
            target_id: 7,
        })),
    );
    sent.result.unwrap();
    assert_eq!(sent.sent.len(), 1);
    if acknowledged {
        testing::run(|out| {
            features.observe(
                &Message::Event(WorldEvent::Spell(SpellUpdate::Began {
                    caster_id: 7,
                    spell_id: 202,
                    duration_ms: 60_000,
                })),
                world,
                out,
            )
        })
        .result
        .unwrap();
    }
}

fn casting_option(enabled: bool) -> ClientCommand {
    ClientCommand::Casting(Stamp::now(1).on(CastCommand::SetOptions {
        request_id: 1,
        act_while_casting: enabled,
    }))
}

fn book_option(enabled: bool) -> ClientCommand {
    ClientCommand::Spellbook(Stamp::now(1).on(SpellbookCommand::SetOptions {
        request_id: 1,
        memorize_without_sitting: enabled,
    }))
}

fn action(scribe: bool, world: &World) -> ClientCommand {
    ClientCommand::Spellbook(Stamp::now(1).on(if scribe {
        SpellbookCommand::Scribe {
            revision: world.inventory.revision(),
            slot: 2,
            spell_id: 74,
        }
    } else {
        SpellbookCommand::Memorize {
            gem: 2,
            spell_id: 73,
            preparation: None,
        }
    }))
}

fn status(events: &[ClientEvent], expected: &BookActionStatus) -> bool {
    events.iter().any(|event| {
        matches!(event,
        ClientEvent::World(WorldEvent::BookAction(actual)) if actual == expected)
    })
}

fn check(
    scribe: bool,
    posture: Option<PostureState>,
    no_sit: Option<bool>,
    act_while_casting: Option<bool>,
    acknowledged: bool,
    allowed: bool,
) {
    let (mut features, mut world) = fixture(posture);
    begin(&mut features, &mut world, acknowledged);
    for option in act_while_casting
        .map(casting_option)
        .into_iter()
        .chain(no_sit.map(book_option))
    {
        let output = submit(&mut features, &mut world, option);
        output.result.unwrap();
        assert_eq!(
            output.sent,
            Vec::<EncodedCommand>::new(),
            "options are local"
        );
    }
    let command = action(scribe, &world);
    let output = submit(&mut features, &mut world, command);
    output.result.unwrap();
    assert_eq!(
        world.posture.current(),
        posture,
        "a book action must not change posture mid-cast"
    );
    let expected = if allowed && !scribe && no_sit == Some(true) {
        vec![spells::titanium_memorize(2, 73)]
    } else {
        vec![]
    };
    assert_eq!(
        output.sent, expected,
        "no sit or cast-stop request may escape"
    );
    assert_eq!(
        status(&output.events, &BookActionStatus::Preparing),
        allowed
    );
    if allowed {
        let later =
            testing::run(|out| features.tick(out.now + Duration::from_secs(6), &mut world, out));
        later.result.unwrap();
        let expected = if scribe {
            vec![spells::titanium_scribe(2, 74)]
        } else if no_sit == Some(true) {
            vec![]
        } else {
            vec![spells::titanium_memorize(2, 73)]
        };
        assert_eq!(later.sent, expected);
        assert!(
            status(&output.events, &BookActionStatus::AwaitingReply)
                || status(&later.events, &BookActionStatus::AwaitingReply)
        );
        assert!(!status(&output.events, &BookActionStatus::Confirmed));
        assert!(!status(&later.events, &BookActionStatus::Confirmed));
    } else {
        assert!(output.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::BookAction(BookActionStatus::Rejected(_)))
        )));
    }
    assert!(
        features
            .holds(&world, Instant::now())
            .iter()
            .any(|(resource, _)| *resource == actions::Resource::Casting),
        "cast custody remains"
    );
}

#[test]
fn standing_memorize_with_installed_no_sit_releases_without_posture_or_stop() {
    check(
        false,
        Some(PostureState::Standing),
        Some(true),
        Some(true),
        true,
        true,
    );
}

#[test]
fn standing_memorize_without_no_sit_stays_held_and_emits_nothing() {
    check(
        false,
        Some(PostureState::Standing),
        Some(false),
        Some(true),
        true,
        false,
    );
}

#[test]
fn seated_memorize_releases_without_duplicate_sitting() {
    check(
        false,
        Some(PostureState::Sitting),
        Some(false),
        Some(true),
        true,
        true,
    );
}

#[test]
fn standing_scribe_stays_held_even_with_no_sit_installed() {
    for no_sit in [false, true] {
        check(
            true,
            Some(PostureState::Standing),
            Some(no_sit),
            Some(true),
            true,
            false,
        );
    }
}

#[test]
fn seated_scribe_releases_without_posture_or_stop_and_keeps_reply_custody() {
    for no_sit in [false, true] {
        check(
            true,
            Some(PostureState::Sitting),
            Some(no_sit),
            Some(true),
            true,
            true,
        );
    }
}

#[test]
fn casting_default_and_explicit_off_keep_all_book_actions_held() {
    for option in [None, Some(false)] {
        for scribe in [false, true] {
            for posture in [PostureState::Standing, PostureState::Sitting] {
                check(scribe, Some(posture), Some(true), option, true, false);
            }
        }
    }
}

#[test]
fn unknown_posture_and_default_no_sit_do_not_authorize_a_sit_mid_cast() {
    for scribe in [false, true] {
        check(scribe, None, None, Some(true), true, false);
        check(
            scribe,
            Some(PostureState::Standing),
            None,
            Some(true),
            true,
            false,
        );
    }
    check(false, None, Some(true), Some(true), true, true);
}

#[test]
fn safe_posture_and_options_never_release_an_unacknowledged_cast_request() {
    for scribe in [false, true] {
        for posture in [PostureState::Standing, PostureState::Sitting] {
            check(scribe, Some(posture), Some(true), Some(true), false, false);
        }
    }
}

fn book_request(created: Instant, admission: u64, request_id: u64, enabled: bool) -> ClientCommand {
    ClientCommand::Spellbook(
        Stamp {
            session_id: admission,
            created,
        }
        .on(SpellbookCommand::SetOptions {
            request_id,
            memorize_without_sitting: enabled,
        }),
    )
}

fn answer(
    output: &testing::Outcome<Result<Option<ZoneExit>>>,
) -> &eq_network_game::stamp::Admitted<spells::SpellbookAnswer> {
    assert_eq!(output.sent, Vec::<EncodedCommand>::new());
    output
        .events
        .iter()
        .find_map(|event| match event {
            ClientEvent::World(WorldEvent::SpellbookAnswer(answer)) => Some(answer),
            _ => None,
        })
        .expect("every option request has a correlated local answer")
}

fn expect_applied(output: &testing::Outcome<Result<Option<ZoneExit>>>, id: u64, enabled: bool) {
    assert!(output.result.is_ok());
    assert_eq!(
        answer(output),
        &eq_network_game::stamp::Admitted {
            session_id: 1,
            event: spells::SpellbookAnswer::OptionsApplied {
                request_id: id,
                options: spells::SpellbookOptions {
                    memorize_without_sitting: enabled
                },
            },
        }
    );
}

fn expect_refused(output: &testing::Outcome<Result<Option<ZoneExit>>>, admission: u64, id: u64) {
    assert!(output.result.is_ok());
    let answer = answer(output);
    assert_eq!(answer.session_id, admission);
    assert!(
        matches!(&answer.event, spells::SpellbookAnswer::OptionsRefused { request_id, reason }
        if *request_id == id && !reason.is_empty())
    );
}

#[test]
fn book_options_correlate_initial_false_order_equal_stamp_choices_and_exact_duplicates() {
    let (mut features, mut world) = fixture(Some(PostureState::Standing));
    assert_eq!(*world.book_options, spells::SpellbookOptions::default());
    let now = Instant::now();
    let off = book_request(now, 1, 1, false);
    let output = submit(&mut features, &mut world, off);
    expect_applied(&output, 1, false);
    let on = book_request(now, 1, 2, true);
    let output = submit(&mut features, &mut world, on.clone());
    expect_applied(&output, 2, true);
    let duplicate = submit(&mut features, &mut world, on);
    expect_applied(&duplicate, 2, true);
    for request in [
        book_request(now, 1, 1, false),
        book_request(now, 1, 2, false),
        book_request(
            now.checked_sub(Duration::from_millis(1)).unwrap(),
            1,
            3,
            false,
        ),
    ] {
        let ClientCommand::Spellbook(Stamped {
            command: SpellbookCommand::SetOptions { request_id, .. },
            ..
        }) = &request
        else {
            unreachable!()
        };
        let id = *request_id;
        let output = submit(&mut features, &mut world, request);
        expect_refused(&output, 1, id);
        assert!(world.book_options.memorize_without_sitting);
    }
    let output = submit(&mut features, &mut world, book_request(now, 1, 3, false));
    expect_applied(&output, 3, false);
    assert!(!world.book_options.memorize_without_sitting);
}

#[test]
fn book_option_refusals_preserve_choice_and_report_request_admission() {
    let (mut features, mut world) = fixture(Some(PostureState::Standing));
    let output = submit(&mut features, &mut world, book_option(true));
    expect_applied(&output, 1, true);
    let output = submit(
        &mut features,
        &mut world,
        book_request(Instant::now(), 2, 2, false),
    );
    expect_refused(&output, 2, 2);
    features.gameplay_departures = false;
    let output = submit(
        &mut features,
        &mut world,
        book_request(Instant::now(), 1, 2, false),
    );
    expect_refused(&output, 1, 2);
    features.gameplay_departures = true;
    *world.admitted.write(&OWNER) = None;
    let output = submit(
        &mut features,
        &mut world,
        book_request(Instant::now(), 1, 2, false),
    );
    expect_refused(&output, 1, 2);
    assert!(world.book_options.memorize_without_sitting);
    let (mut fresh, mut fresh_world) = fixture(Some(PostureState::Standing));
    assert!(!fresh_world.book_options.memorize_without_sitting);
    let output = submit(&mut fresh, &mut fresh_world, book_option(false));
    expect_applied(&output, 1, false);
}

#[test]
fn same_batch_disable_and_changed_posture_recheck_the_installed_book_policy() {
    let (mut features, mut world) = fixture(Some(PostureState::Standing));
    let output = submit(&mut features, &mut world, book_option(true));
    expect_applied(&output, 1, true);
    begin(&mut features, &mut world, true);
    submit(&mut features, &mut world, casting_option(true))
        .result
        .unwrap();
    let commands = [
        book_request(Instant::now(), 1, 2, false),
        action(false, &world),
    ];
    let output =
        testing::run(|out| apply_commands_now(&commands, &mut features, &mut world, out, true));
    expect_applied(&output, 2, false);
    assert!(!status(&output.events, &BookActionStatus::Preparing));
    assert_eq!(world.posture.current(), Some(PostureState::Standing));
    world.posture.observed(PostureState::Sitting);
    let command = action(false, &world);
    assert_eq!(features.refusal(&command, &world, Instant::now()), None);
    world.posture.observed(PostureState::Standing);
    let output = submit(&mut features, &mut world, command);
    output.result.unwrap();
    assert_eq!(output.sent, Vec::<EncodedCommand>::new());
    assert!(!status(&output.events, &BookActionStatus::Preparing));
}

#[test]
fn refused_book_option_keeps_preparation_and_valid_change_cancels_without_stopping_cast() {
    let (mut features, mut world) = fixture(Some(PostureState::Sitting));
    let off = book_option(false);
    let output = submit(&mut features, &mut world, off);
    expect_applied(&output, 1, false);
    begin(&mut features, &mut world, true);
    submit(&mut features, &mut world, casting_option(true))
        .result
        .unwrap();
    let command = action(false, &world);
    let output = submit(&mut features, &mut world, command);
    output.result.unwrap();
    assert!(status(&output.events, &BookActionStatus::Preparing));
    let output = submit(
        &mut features,
        &mut world,
        book_request(Instant::now(), 1, 1, true),
    );
    expect_refused(&output, 1, 1);
    assert!(!output.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::BookAction(BookActionStatus::Cancelled(_)))
    )));
    let output = submit(
        &mut features,
        &mut world,
        book_request(Instant::now(), 1, 2, true),
    );
    expect_applied(&output, 2, true);
    assert!(output.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::BookAction(BookActionStatus::Cancelled(_)))
    )));
    let later =
        testing::run(|out| features.tick(out.now + Duration::from_secs(6), &mut world, out));
    later.result.unwrap();
    assert_eq!(later.sent, Vec::<EncodedCommand>::new());
    assert!(features
        .holds(&world, Instant::now())
        .iter()
        .any(|(resource, _)| *resource == actions::Resource::Casting));
}

#[test]
fn a_new_admission_drops_applied_no_sit_and_rejects_old_admission_requests() {
    let (mut previous, mut old_world) = fixture(Some(PostureState::Standing));
    let output = submit(&mut previous, &mut old_world, book_option(true));
    expect_applied(&output, 1, true);
    let (mut fresh, _) = fixture(Some(PostureState::Standing));
    let mut world = World::new(2);
    *world.admitted.write(&OWNER) = Some(Instant::now());
    *world.own_spawn = Some(7);
    world.player.admit(testing::player(7));
    assert!(!world.book_options.memorize_without_sitting);
    let output = submit(
        &mut fresh,
        &mut world,
        book_request(Instant::now(), 1, 99, true),
    );
    expect_refused(&output, 1, 99);
    assert!(!world.book_options.memorize_without_sitting);
    let output = submit(
        &mut fresh,
        &mut world,
        book_request(Instant::now(), 2, 1, false),
    );
    assert_eq!(
        answer(&output),
        &eq_network_game::stamp::Admitted {
            session_id: 2,
            event: spells::SpellbookAnswer::OptionsApplied {
                request_id: 1,
                options: spells::SpellbookOptions::default(),
            },
        }
    );
}
