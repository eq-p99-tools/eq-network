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
            Box::new(Spellbook::default()),
        ],
        choices: vec![],
        spell_landing_flag: None,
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
