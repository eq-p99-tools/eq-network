use super::super::super::feature::testing;
use super::*;
use crate::client::session::{feature::Feature, ClientEvent};
use eq_network_game::{abilities::AbilityAnswer, server_rules::BandageStock, stamp::Admitted};
use eq_network_game::{
    inventory::{Inventory, InventoryUpdate},
    message::Message,
    world::{Position, WorldEvent},
};

/// An admitted player (7) with these skills, standing beside an NPC (42)
/// and a player (46) ten units away, and an NPC (43) twenty units away.
fn player(skills: &[(usize, u32)]) -> World {
    let mut world = World::new(5);
    let mut player = testing::player(7);
    let mut values = vec![0; 100];
    for &(skill, value) in skills {
        values[skill] = value;
    }
    player.skills = Some(values);
    world.player.admit(player);
    *world.own_spawn = Some(7);
    world.spawns.insert(testing::spawn(7, SpawnKind::Player));
    world.spawns.insert(testing::spawn(42, SpawnKind::Npc));
    for (id, kind, x) in [(43, SpawnKind::Npc, 20.0), (46, SpawnKind::Player, 10.0)] {
        let mut spawn = testing::spawn(id, kind);
        spawn.position = Position {
            x,
            ..Position::default()
        };
        world.spawns.insert(spawn);
    }
    world.posture.observed(PostureState::Standing);
    world
}

fn carrying(world: &mut World, items: &[(i32, u8)]) {
    let items = items
        .iter()
        .map(|&(slot, item_type)| {
            let mut item = testing::item(slot);
            item.rules.item_type = item_type;
            if slot == 22 {
                item.bag_slots = 8;
            }
            item
        })
        .collect();
    let mut inventory = Inventory::default();
    inventory.apply(InventoryUpdate::Snapshot(items));
    *world.inventory = inventory.into();
}

fn press(
    abilities: &mut Abilities,
    world: &World,
    (ability, in_liquid): (Ability, bool),
    now: Instant,
) -> testing::Outcome<Result<()>> {
    testing::run(|out| abilities.use_class_tool((5, ability), in_liquid, world, out, now))
}

/// The program's line for the one refusal, or for the use.
fn line(outcome: &testing::Outcome<Result<()>>) -> Option<u32> {
    outcome.result.as_ref().unwrap();
    let mut events = &outcome.events[..];
    if let [ClientEvent::World(WorldEvent::RequestWait(_)), rest @ ..] = events {
        events = rest;
    }
    match events {
        [ClientEvent::World(WorldEvent::AbilityAnswer(Admitted {
            event: AbilityAnswer::Refused { string_id, .. } | AbilityAnswer::Used { string_id, .. },
            ..
        })), ..] => *string_id,
        other => panic!("{other:?}"),
    }
}

fn opcodes(outcome: &testing::Outcome<Result<()>>) -> Vec<u16> {
    outcome.sent.iter().map(|sent| sent.opcode).collect()
}

#[test]
fn pick_notifications_and_short_replies_leave_the_cast_and_split_hold_in_place() {
    use crate::client::session::actions::Held;
    use crate::client::session::ClientCommand;
    use eq_network_game::knights::KnightAbility::{HarmTouch, LayOnHands};
    use eq_network_game::stamp::Stamp;
    use eq_network_game::{abilities::PICK_POCKET_OPCODE, money::CoinCommand, spells::CastCommand};

    let now = Instant::now();
    let mut abilities = Abilities::new(&Ability::ALL, BandageStock::Unwatched);
    let mut world = player(&[(67, 5)]);
    *world.target = crate::client::session::targeting::Target::from(42);
    let sent = press(&mut abilities, &world, (Ability::Begging, false), now);
    assert_eq!(opcodes(&sent), [0x13e7]);
    let stamp = Stamp::now(5);
    let spell = ClientCommand::Casting(stamp.on(CastCommand::Spell {
        request_id: 1,
        gem: 0,
        spell_id: 14,
        target_id: 7,
    }));
    let split = ClientCommand::Coins(stamp.on(CoinCommand::Split {
        coins: eq_network_game::world::Coins::default(),
    }));
    let change = ClientCommand::Coins(stamp.on(CoinCommand::Change));
    let mut packet = [0_u8; 84];
    for (value, length, held) in [(255, 84, true), (7, 83, true), (7, 84, false)] {
        packet[12] = value;
        for message in eq_network_game::message::titanium(PICK_POCKET_OPCODE, &packet[..length]) {
            testing::run(|out| abilities.observe(&message, &mut world, out))
                .result
                .unwrap();
        }
        let holds = Held::new(abilities.holds(&world, now));
        assert_eq!(holds.conflict(&spell).is_some(), held);
        for ability in [LayOnHands, HarmTouch] {
            let knight = ClientCommand::Casting(stamp.on(CastCommand::KnightAbility {
                request_id: 1,
                ability,
                target: world.target.state(),
            }));
            assert_eq!(holds.conflict(&knight).is_some(), held);
        }
        assert_eq!(holds.conflict(&split).is_some(), held);
        assert_eq!(holds.conflict(&change), None);
    }
}

#[test]
fn two_sent_asks_need_two_answers_and_admission_clears_any_remaining_hold() {
    use eq_network_game::abilities::{AskAnswer, AskOutcome};

    let mut abilities = Abilities::new(&Ability::ALL, BandageStock::Unwatched);
    let mut world = player(&[(67, 5)]);
    *world.target = crate::client::session::targeting::Target::from(42);
    let beg = (Ability::Begging, false);
    let now = Instant::now();
    let later = now + Duration::from_secs(60);
    assert_eq!(opcodes(&press(&mut abilities, &world, beg, now)), [0x13e7]);
    assert_eq!(
        opcodes(&press(&mut abilities, &world, beg, now)),
        [0_u16; 0]
    );
    assert_eq!(
        opcodes(&press(&mut abilities, &world, beg, later)),
        [0x13e7]
    );
    let answer = Message::Event(WorldEvent::AskAnswered(AskAnswer {
        ability: Ability::Begging,
        outcome: AskOutcome::Failed,
    }));
    for expected in [1, 0, 0] {
        abilities.admit(&answer, &mut world, later).unwrap();
        assert_eq!(abilities.asks_waiting(), expected);
    }
    let later = later + Duration::from_secs(60);
    assert_eq!(
        opcodes(&press(&mut abilities, &world, beg, later)),
        [0x13e7]
    );
    testing::run(|out| abilities.admitted(&mut world, out))
        .result
        .unwrap();
    assert_eq!(abilities.asks_waiting(), 0);
}

#[test]
fn an_ask_the_server_never_answers_holds_spells_only_for_so_long() {
    use eq_network_game::abilities::{AskAnswer, AskOutcome};

    let pending = |events: &[ClientEvent]| {
        events
            .iter()
            .filter_map(|event| match event {
                ClientEvent::World(WorldEvent::AbilityAnswer(Admitted {
                    event: AbilityAnswer::PendingAsks { count },
                    ..
                })) => Some(*count),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    for ability in [Ability::Begging, Ability::PickPockets] {
        let mut abilities = Abilities::new(&Ability::ALL, BandageStock::Unwatched);
        let mut world = player(&[(67, 5), (48, 5)]);
        world.player.corrected().unwrap().class = Some(9);
        *world.target = crate::client::session::targeting::Target::from(42);
        let now = Instant::now();
        let tick = |abilities: &mut Abilities, world: &mut World, seconds| {
            let outcome = testing::run(|out| {
                abilities.tick(out.now + Duration::from_secs(seconds), world, out)
            });
            outcome.result.unwrap();
            pending(&outcome.events)
        };
        assert_eq!(
            press(&mut abilities, &world, (ability, false), now)
                .sent
                .len(),
            1
        );
        assert_eq!(tick(&mut abilities, &mut world, 5), [0_u32; 0]);
        assert_eq!(abilities.holds(&world, now).len(), 1);
        assert_eq!(tick(&mut abilities, &mut world, 11), [0]);
        assert_eq!(abilities.holds(&world, now), []);
        // The next one is held and answered on its own account.
        let later = now + Duration::from_secs(60);
        assert_eq!(
            press(&mut abilities, &world, (ability, false), later)
                .sent
                .len(),
            1
        );
        assert_eq!(abilities.asks_waiting(), 1);
        for expected in [0, 0] {
            let answer = Message::Event(WorldEvent::AskAnswered(AskAnswer {
                ability,
                outcome: AskOutcome::Failed,
            }));
            abilities.admit(&answer, &mut world, later).unwrap();
            assert_eq!(abilities.asks_waiting(), expected);
        }
    }
}

#[test]
fn fishing_checks_run_in_the_programs_order_and_a_standing_cast_shows_the_pole() {
    let mut abilities = Abilities::new(&Ability::ALL, BandageStock::Unwatched);
    let mut world = player(&[]);
    let now = Instant::now();
    // Everything wrong at once: each fix shows the next line.
    carrying(&mut world, &[(30, 0), (22, 0), (251, POLE)]);
    *world.attacking = true;
    let fish = |in_liquid| (Ability::Fishing, in_liquid);
    for (in_liquid, expected) in [(true, 0x9d), (false, 0x9e)] {
        let outcome = press(&mut abilities, &world, fish(in_liquid), now);
        assert_eq!(line(&outcome), Some(expected));
        assert_eq!(outcome.sent, []);
    }
    carrying(&mut world, &[(22, 0), (251, POLE)]);
    assert_eq!(
        line(&press(&mut abilities, &world, fish(false), now)),
        Some(0x9f)
    );
    *world.attacking = false;
    // The pole is in a bag, not in hand.
    assert_eq!(
        line(&press(&mut abilities, &world, fish(false), now)),
        Some(0xa1)
    );
    carrying(&mut world, &[(22, 0)]);
    assert_eq!(
        line(&press(&mut abilities, &world, fish(false), now)),
        Some(0xa0)
    );
    carrying(&mut world, &[(14, POLE)]);
    assert_eq!(
        line(&press(&mut abilities, &world, fish(false), now)),
        Some(0xa2)
    );
    carrying(&mut world, &[(14, POLE), (22, 0), (252, BAIT)]);
    let cast = press(&mut abilities, &world, fish(false), now);
    assert_eq!(line(&cast), Some(0xa3));
    assert_eq!(opcodes(&cast), [0x2acf, 0x0b36]);
    assert_eq!(cast.sent[0].body, [7, 0, 5, 5]);
    assert_eq!(cast.sent[1].body, [0_u8; 0]);
    // The wait runs first and says nothing of the program's.
    let again = press(&mut abilities, &world, fish(false), now);
    assert_eq!(line(&again), None);
    assert_eq!(again.sent, []);
    // With the server's word that it is ready again, the program's own
    // two-second flag still holds the next cast.
    abilities
        .admit(
            &Message::Event(WorldEvent::SkillReady(55)),
            &mut world,
            Instant::now(),
        )
        .unwrap();
    let soon = now + Duration::from_millis(1500);
    assert_eq!(
        line(&press(&mut abilities, &world, fish(false), soon)),
        Some(0x9c)
    );
    // Sitting, the player fishes without casting the pole.
    world.posture.observed(PostureState::Sitting);
    let later = now + Duration::from_millis(2100);
    let seated = press(&mut abilities, &world, fish(false), later);
    assert_eq!(opcodes(&seated), [0x0b36]);
    assert_eq!(line(&seated), Some(0xa3));
}

#[test]
fn a_frozen_player_uses_none_of_them() {
    let mut abilities = Abilities::new(&Ability::ALL, BandageStock::Unwatched);
    let mut world = player(&[(48, 20), (62, 20)]);
    world.posture.observed(PostureState::Frozen);
    for ability in [Ability::Fishing, Ability::PickPockets, Ability::SenseTraps] {
        let outcome = press(&mut abilities, &world, (ability, false), Instant::now());
        assert_eq!(line(&outcome), Some(0x3050), "{ability:?}");
        assert_eq!(outcome.sent, []);
    }
}

#[test]
fn pick_pockets_asks_of_an_npc_close_by_with_the_players_own_skill() {
    let mut abilities = Abilities::new(&Ability::ALL, BandageStock::Unwatched);
    let mut world = player(&[(48, 37)]);
    let pick = (Ability::PickPockets, false);
    let now = Instant::now();
    assert_eq!(
        line(&press(&mut abilities, &world, pick, now)),
        Some(0x3075)
    );
    *world.target = crate::client::session::targeting::Target::from(43);
    *world.attacking = true;
    assert_eq!(
        line(&press(&mut abilities, &world, pick, now)),
        Some(0x3078)
    );
    *world.attacking = false;
    assert_eq!(
        line(&press(&mut abilities, &world, pick, now)),
        Some(0x307e)
    );
    // A player's pockets: never your own, and only with both open to
    // player combat.
    *world.target = crate::client::session::targeting::Target::from(7);
    assert_eq!(
        line(&press(&mut abilities, &world, pick, now)),
        Some(0x3079)
    );
    *world.target = crate::client::session::targeting::Target::from(46);
    assert_eq!(
        line(&press(&mut abilities, &world, pick, now)),
        Some(0x307a)
    );
    let set = |world: &mut World, id, level: Option<u8>| {
        let mut spawn = world.spawns.visible(id).unwrap().clone();
        spawn.appearance.pvp = true;
        spawn.level = level.unwrap_or(spawn.level);
        world.spawns.insert(spawn);
    };
    let open = |world: &mut World, id| set(world, id, None);
    open(&mut world, 46);
    assert_eq!(
        line(&press(&mut abilities, &world, pick, now)),
        Some(0x307b)
    );
    open(&mut world, 7);
    // Within five levels each way, its line not yet told apart.
    let own_level = world.spawns.visible(7).unwrap().level;
    set(&mut world, 46, Some(own_level + 6));
    assert_eq!(line(&press(&mut abilities, &world, pick, now)), None);
    assert_eq!(press(&mut abilities, &world, pick, now).sent, []);
    set(&mut world, 46, Some(own_level + 5));
    let mut fresh = Abilities::new(&Ability::ALL, BandageStock::Unwatched);
    let player_picked = press(&mut fresh, &world, pick, now);
    assert_eq!(line(&player_picked), None);
    assert_eq!(opcodes(&player_picked), [0x2ad8]);
    *world.target = crate::client::session::targeting::Target::from(42);
    let picked = press(&mut abilities, &world, pick, now);
    assert_eq!(line(&picked), None);
    assert_eq!(
        picked.sent[0].body,
        [42, 0, 0, 0, 7, 0, 0, 0, 37, 0, 0, 0, 0xff, 0, 0, 0, 0, 0]
    );
    assert_eq!(opcodes(&picked), [0x2ad8]);
    // Its own ten-second wait, apart from Begging's: the host hears of
    // it, with no line of the program's (6.447), and nothing is sent.
    let waiting = press(&mut abilities, &world, pick, now);
    assert_eq!(line(&waiting), None);
    assert_eq!(waiting.sent, []);
    let mut beggar = player(&[(48, 37), (67, 5)]);
    *beggar.target = crate::client::session::targeting::Target::from(42);
    assert_eq!(
        opcodes(&press(
            &mut abilities,
            &beggar,
            (Ability::Begging, false),
            now
        )),
        [0x13e7]
    );
    let later = now + Duration::from_secs(10);
    assert_eq!(
        opcodes(&press(&mut abilities, &world, pick, later)),
        [0x2ad8]
    );
}

#[test]
fn under_the_worlds_ruleset_four_a_players_pockets_ask_eligibility_and_levels() {
    let pick = (Ability::PickPockets, false);
    let now = Instant::now();
    let set = |world: &mut World, id, pvp: bool, level: u8| {
        let mut spawn = world.spawns.visible(id).unwrap().clone();
        spawn.appearance.pvp = pvp;
        spawn.level = level;
        world.spawns.insert(spawn);
    };
    let refusal = |world: &World| {
        line(&press(
            &mut Abilities::new(&Ability::ALL, BandageStock::Unwatched),
            world,
            pick,
            now,
        ))
    };
    let mut world = player(&[(48, 37)]);
    *world.target = crate::client::session::targeting::Target::from(46);
    *world.ruleset = Some(4);
    // Neither flag is asked of the target; the player's own stands in
    // for the program's eligibility test.
    set(&mut world, 46, false, 20);
    set(&mut world, 7, false, 20);
    assert_eq!(refusal(&world), Some(0x307c));
    set(&mut world, 7, true, 20);
    assert_eq!(refusal(&world), None);
    // Five levels either way pass; six either way, or a target of level
    // 5 or lower, get the one line.
    for (level, expected) in [
        (25, None),
        (15, None),
        (26, Some(0x307d)),
        (14, Some(0x307d)),
    ] {
        set(&mut world, 46, false, level);
        assert_eq!(refusal(&world), expected, "target level {level}");
    }
    set(&mut world, 7, true, 4);
    set(&mut world, 46, false, 5);
    assert_eq!(refusal(&world), Some(0x307d));
    set(&mut world, 46, false, 6);
    assert_eq!(refusal(&world), None);
    // Any other ruleset keeps the flags and asks no levels.
    *world.ruleset = Some(0);
    assert_eq!(refusal(&world), Some(0x307a));
    set(&mut world, 46, true, 60);
    set(&mut world, 7, false, 4);
    assert_eq!(refusal(&world), Some(0x307b));
    set(&mut world, 7, true, 4);
    let picked = press(
        &mut Abilities::new(&Ability::ALL, BandageStock::Unwatched),
        &world,
        pick,
        now,
    );
    assert_eq!(line(&picked), None);
    assert_eq!(opcodes(&picked), [0x2ad8]);
}

#[test]
fn begging_wants_an_npc_close_by_and_the_player_seen() {
    let mut abilities = Abilities::new(&Ability::ALL, BandageStock::Unwatched);
    let mut world = player(&[(67, 12)]);
    let beg = (Ability::Begging, false);
    let now = Instant::now();
    assert_eq!(line(&press(&mut abilities, &world, beg, now)), Some(0x3071));
    *world.target = crate::client::session::targeting::Target::from(46);
    assert_eq!(line(&press(&mut abilities, &world, beg, now)), Some(0x3071));
    *world.target = crate::client::session::targeting::Target::from(43);
    *world.attacking = true;
    assert_eq!(line(&press(&mut abilities, &world, beg, now)), Some(0x3072));
    *world.attacking = false;
    assert_eq!(line(&press(&mut abilities, &world, beg, now)), Some(0x3073));
    *world.target = crate::client::session::targeting::Target::from(42);
    let mut unseen = world.spawns.get(7).unwrap().clone();
    unseen.invisible = true;
    world.spawns.insert(unseen);
    assert_eq!(line(&press(&mut abilities, &world, beg, now)), Some(0x3074));
    let mut seen = world.spawns.get(7).unwrap().clone();
    seen.invisible = false;
    world.spawns.insert(seen);
    let begged = press(&mut abilities, &world, beg, now);
    assert_eq!(opcodes(&begged), [0x13e7]);
    assert_eq!(begged.sent[0].body[8], 12);
}

#[test]
fn begging_and_pick_pockets_reach_flat_from_origin_to_origin_and_refuse_a_corpse() {
    // Read R49-31 b: the flat (x, y) distance, height ignored, at most 15.
    let mut abilities = Abilities::new(&Ability::ALL, BandageStock::Unwatched);
    let mut world = player(&[(48, 20), (67, 20)]);
    let now = Instant::now();
    let place = |world: &mut World, id, kind, (x, z): (f32, f32)| {
        let mut spawn = testing::spawn(id, kind);
        spawn.position = Position {
            x,
            z,
            ..Position::default()
        };
        world.spawns.insert(spawn);
    };
    // 15 away flat and 40 up: in reach.
    place(&mut world, 44, SpawnKind::Npc, (15.0, 40.0));
    *world.target = crate::client::session::targeting::Target::from(44);
    assert_eq!(
        opcodes(&press(
            &mut abilities,
            &world,
            (Ability::Begging, false),
            now
        )),
        [0x13e7]
    );
    assert_eq!(
        opcodes(&press(
            &mut abilities,
            &world,
            (Ability::PickPockets, false),
            now
        )),
        [0x2ad8]
    );
    // Just past 15 flat: out of reach, whatever the height.
    let mut fresh = Abilities::new(&Ability::ALL, BandageStock::Unwatched);
    place(&mut world, 44, SpawnKind::Npc, (15.1, 0.0));
    assert_eq!(
        line(&press(&mut fresh, &world, (Ability::Begging, false), now)),
        Some(0x3073)
    );
    assert_eq!(
        line(&press(
            &mut fresh,
            &world,
            (Ability::PickPockets, false),
            now
        )),
        Some(0x307e)
    );
    // A corpse of either kind gets the program's line (read R49-31 e).
    for kind in [SpawnKind::NpcCorpse, SpawnKind::PlayerCorpse] {
        place(&mut world, 45, kind, (1.0, 0.0));
        *world.target = crate::client::session::targeting::Target::from(45);
        let picked = press(&mut fresh, &world, (Ability::PickPockets, false), now);
        assert_eq!(line(&picked), Some(0x3076), "{kind:?}");
        assert_eq!(picked.sent, []);
    }
}

#[test]
fn the_trap_skills_send_their_treasure_messages_only_at_a_treasure() {
    let mut abilities = Abilities::new(&Ability::ALL, BandageStock::Unwatched);
    let mut world = player(&[(17, 5), (62, 5)]);
    let now = Instant::now();
    // No target is needed.
    let sensed = press(&mut abilities, &world, (Ability::SenseTraps, false), now);
    assert_eq!(opcodes(&sensed), [0x5666]);
    let mut chest = testing::spawn(50, SpawnKind::Npc);
    chest.class = Some(TREASURE_CLASS);
    world.spawns.insert(chest);
    *world.target = crate::client::session::targeting::Target::from(50);
    let disarmed = press(&mut abilities, &world, (Ability::DisarmTraps, false), now);
    assert_eq!(opcodes(&disarmed), [0x41b9]);
    let later = now + Duration::from_secs(10);
    let sensed = press(&mut abilities, &world, (Ability::SenseTraps, false), later);
    assert_eq!(opcodes(&sensed), [0x07a8]);
    // Without the skill, nothing goes.
    let untrained = player(&[]);
    let outcome = press(
        &mut abilities,
        &untrained,
        (Ability::SenseTraps, false),
        later,
    );
    assert_eq!(outcome.sent, []);
}

#[test]
fn pick_lock_acts_only_on_a_treasure_and_otherwise_says_nothing() {
    let mut abilities = Abilities::new(&Ability::ALL, BandageStock::Unwatched);
    let mut world = player(&[(35, 5)]);
    let pick = (Ability::PickLock, false);
    let now = Instant::now();
    for target in [None, Some(42)] {
        *world.target = target.map_or_else(Default::default, |id| {
            crate::client::session::targeting::Target::from(id)
        });
        let outcome = press(&mut abilities, &world, pick, now);
        outcome.result.as_ref().unwrap();
        assert_eq!((outcome.sent.len(), outcome.events.len()), (0, 0));
    }
    let mut chest = testing::spawn(50, SpawnKind::Npc);
    chest.class = Some(TREASURE_CLASS);
    world.spawns.insert(chest);
    *world.target = crate::client::session::targeting::Target::from(50);
    let picked = press(&mut abilities, &world, pick, now);
    assert_eq!(opcodes(&picked), [0x069d]);
    assert_eq!(picked.sent[0].body, Vec::<u8>::new());
}

#[test]
fn tracking_asks_for_the_list_then_sends_its_second_message() {
    let mut abilities = Abilities::new(&Ability::ALL, BandageStock::Unwatched);
    let world = player(&[(53, 5)]);
    let pressed = press(
        &mut abilities,
        &world,
        (Ability::Tracking, false),
        Instant::now(),
    );
    pressed.result.as_ref().unwrap();
    assert_eq!(opcodes(&pressed), [0x5d11, 0x6177]);
    assert!(pressed.sent.iter().all(|sent| sent.body.is_empty()));
}
