use super::super::{
    exchange::{Exchange, Exchanging, Stage},
    feature::{testing, Feature},
    listing::Listing,
    looting::Looting,
    ClientCommand, ClientEvent,
};
use super::*;
use crate::client::{ClientConfig, ServerProtocol};
use eq_network_game::loot::LootCommand;
use eq_network_game::server_rules::Server;
use eq_network_game::{
    command::EncodedCommand,
    exchange::Partner,
    loot::LootUpdate,
    message::Message,
    movement::MotionSession,
    world::{Position, SpawnKind, WorldEvent},
};
use eq_network_game::{listing::ListingCommand, stamp::Stamp};
use std::time::Instant;

/// Player 7, admitted and standing where the profile left them, on a
/// server of this type.
fn standing(protocol: ServerProtocol) -> World {
    let mut config = ClientConfig::new("Example", "Fixture", "Local", "Tester");
    config.protocol = protocol;
    let mut world = World::for_zone(5, &config);
    let player = testing::player(7);
    let motion = MotionSession::new(5, 7, player.position, Instant::now()).unwrap();
    world.body.admit(motion);
    world.player.admit(player);
    *world.own_spawn = Some(7);
    world
}

/// The event save the program would send from where the player is now.
fn saved(world: &World, reason: u8) -> EncodedCommand {
    zoning::titanium_event_save(
        &zoning::Save {
            position: world.body.position(),
            vehicle: None,
        },
        reason,
    )
}

fn sends(world: &World, reason: u8) -> Vec<EncodedCommand> {
    let outcome = testing::run(|out| event(world, reason, out));
    outcome.result.unwrap();
    outcome.sent
}

#[test]
fn titanium_policies_take_each_existing_event_save_from_the_current_place() {
    for protocol in [ServerProtocol::EqEmu, ServerProtocol::Project1999] {
        event_saves_from_current_place(protocol);
    }
}

fn event_saves_from_current_place(protocol: ServerProtocol) {
    let mut world = standing(protocol);
    let profile = world.body.position().unwrap();
    // V1: the place is the spawn's at the save, not the profile's.
    let moved = Position {
        x: profile.x + 40.0,
        y: profile.y - 12.5,
        z: profile.z,
        heading: 100.75,
    };
    world.correct_own(moved, Instant::now()).unwrap();
    let now = world.body.position().unwrap();
    assert_eq!(
        (now.x, now.y, now.heading),
        (moved.x, moved.y, moved.heading)
    );
    for reason in [
        zoning::save_reason::ROLEPLAY,
        zoning::save_reason::ANONYMOUS,
        zoning::save_reason::MERCHANT_CLOSED,
        zoning::save_reason::LOOT_ENDED,
    ] {
        let sent = sends(&world, reason);
        assert_eq!(sent, [saved(&world, reason)], "reason {reason:#04x}");
        assert_eq!(sent[0].opcode, 0x736b);
        // The heading is cut to a whole number, as the zone save's is.
        assert_eq!(&sent[0].body[0x11..0x15], &100i32.to_le_bytes());
    }
}

#[test]
fn other_servers_take_no_event_saves_and_say_nothing() {
    for protocol in [
        ServerProtocol::Quarm,
        ServerProtocol::Takp,
        ServerProtocol::EqEmuRof2,
    ] {
        let world = standing(protocol);
        assert_eq!(withheld(&world), Some(Withheld::NotTaken));
        let outcome = testing::run(|out| event(&world, 0x0a, out));
        outcome.result.unwrap();
        assert!(outcome.sent.is_empty(), "{protocol:?}");
        assert!(outcome.events.is_empty(), "{protocol:?}");
    }
}

#[test]
fn the_dead_no_spawn_and_a_pending_merchant_or_trade_send_nothing() {
    let refused = |world: &World, why| {
        assert_eq!(withheld(world), Some(why));
        let outcome = testing::run(|out| event(world, 0x0b, out));
        outcome.result.unwrap();
        assert!(outcome.sent.is_empty(), "{why:?}");
        assert!(
            outcome
                .events
                .iter()
                .any(|event| matches!(event, ClientEvent::Diagnostic(_))),
            "{why:?}"
        );
    };
    let mut world = standing(ServerProtocol::EqEmu);
    world.lifecycle.mark_dead();
    refused(&world, Withheld::Dead);

    let mut world = standing(ServerProtocol::EqEmu);
    *world.own_spawn = None;
    refused(&world, Withheld::NoSpawn);
    let mut config = ClientConfig::new("Example", "Fixture", "Local", "Tester");
    config.protocol = ServerProtocol::EqEmu;
    refused(&World::for_zone(5, &config), Withheld::NoSpawn);

    let mut world = standing(ServerProtocol::EqEmu);
    world.saves.merchant_open = true;
    refused(&world, Withheld::Pending);

    let mut world = standing(ServerProtocol::EqEmu);
    *world.exchange = Exchanging::from(Exchange {
        with: 42,
        partner: Partner::Npc,
        stage: Stage::Open,
    });
    refused(&world, Withheld::Pending);
}

#[test]
fn roleplay_and_anonymous_save_after_their_appearance_update() {
    let mut world = standing(ServerProtocol::EqEmu);
    let mut listing = Listing::new(Server::EqEmu.rules(), false);
    for (command, reason) in [
        (
            ClientCommand::Listing(Stamp::now(5).on(ListingCommand::ToggleRoleplay)),
            zoning::save_reason::ROLEPLAY,
        ),
        (
            ClientCommand::Listing(Stamp::now(5).on(ListingCommand::ToggleAnonymous)),
            zoning::save_reason::ANONYMOUS,
        ),
    ] {
        listing.settled_for_tests();
        let outcome = testing::run(|out| listing.handle(&command, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent.len(), 2, "{command:?}");
        assert_eq!(outcome.sent[0].opcode, 0x7c32);
        assert_eq!(outcome.sent[1], saved(&world, reason));
    }
    // Away is no event save.
    listing.settled_for_tests();
    let away = ClientCommand::Listing(Stamp::now(5).on(ListingCommand::ToggleAway));
    let outcome = testing::run(|out| listing.handle(&away, &mut world, out));
    outcome.result.unwrap();
    assert!(outcome.sent.iter().all(|sent| sent.opcode != 0x736b));
}

#[test]
fn the_servers_end_of_an_open_loot_saves_and_a_stray_one_does_not() {
    let mut world = standing(ServerProtocol::EqEmu);
    world.spawns.insert(testing::spawn(8, SpawnKind::NpcCorpse));
    let mut looting = Looting::default();
    let closed = || Message::Event(WorldEvent::Loot(LootUpdate::Closed));
    let deliver = |looting: &mut Looting, world: &mut World| {
        let mut message = closed();
        looting.explain(&mut message, world, Instant::now());
        let outcome = testing::run(|out| looting.observe(&message, world, out));
        outcome.result.unwrap();
        outcome.sent
    };
    // No loot open: the close is withheld, and nothing saves.
    assert_eq!(deliver(&mut looting, &mut world), []);
    let open = ClientCommand::Looting(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(LootCommand::Open { corpse_id: 8 }),
    );
    testing::run(|out| looting.handle(&open, &mut world, out))
        .result
        .unwrap();
    assert_eq!(
        deliver(&mut looting, &mut world),
        [saved(&world, zoning::save_reason::LOOT_ENDED)]
    );
}

/// A catalog in which spell 35 is a bind (SPA 25, base 1) and no other.
#[derive(Debug)]
struct Binds;

impl eq_network_game::vision::SightCatalog for Binds {
    fn sees_invisible(&self, _spell_id: u32, _caster_level: u16, _landed: bool) -> bool {
        false
    }

    fn bind_slot(&self, spell_id: u32) -> Option<u8> {
        (spell_id == 35).then_some(0)
    }
}

/// Player 7 standing in an original-era zone with no bind areas, on a
/// server of this type, with the bind catalog.
fn binding(protocol: ServerProtocol) -> World {
    let mut world = standing(protocol);
    *world.zone = (2, 0);
    *world.time_type = 0;
    *world.sight = super::super::sight::Sight::new(Some(std::sync::Arc::new(Binds)));
    world
}

fn landing(spell_id: u16, caster_id: u16, target_id: u16) -> SpellEffect {
    SpellEffect {
        target_id,
        caster_id,
        caster_level: 50,
        instrument_modifier: 10,
        spell_id,
        spell_level: 0,
        effect_flag: eq_network_game::buffs::TOOK_HOLD,
        push: None,
    }
}

/// What the landing sends, and the world events the host hears.
fn lands(world: &World, effect: &SpellEffect) -> (Vec<EncodedCommand>, Vec<WorldEvent>) {
    let outcome = testing::run(|out| bind_landing(world, effect, out));
    outcome.result.unwrap();
    let heard = outcome
        .events
        .into_iter()
        .filter_map(|event| match event {
            ClientEvent::World(event) => Some(event),
            _ => None,
        })
        .collect();
    (outcome.sent, heard)
}

fn refused(string_id: u32) -> WorldEvent {
    WorldEvent::BindAnswer(Admitted {
        session_id: 5,
        event: BindAnswer::Refused { string_id },
    })
}

#[test]
fn a_self_bind_saves_with_reason_0x0e_from_where_the_player_is_now() {
    let mut world = binding(ServerProtocol::EqEmu);
    let profile = world.body.position().unwrap();
    let moved = Position {
        x: profile.x + 8.0,
        ..profile
    };
    world.correct_own(moved, Instant::now()).unwrap();
    let (sent, events) = lands(&world, &landing(35, 7, 7));
    assert_eq!(sent, [saved(&world, zoning::save_reason::BIND_LANDED)]);
    assert_eq!(sent[0].body[4], 0x0e);
    assert_eq!(events, []);
}

#[test]
fn only_a_bind_that_took_hold_on_the_player_counts() {
    let world = binding(ServerProtocol::EqEmu);
    // Not a bind in the catalog.
    assert_eq!(lands(&world, &landing(36, 7, 7)), (vec![], vec![]));
    // On another spawn: the program writes only its own character's.
    assert_eq!(lands(&world, &landing(35, 7, 9)), (vec![], vec![]));
    // Not taking hold.
    let mut effect = landing(35, 7, 7);
    effect.effect_flag = 0;
    assert_eq!(lands(&world, &effect), (vec![], vec![]));
    // A catalog that doesn't know, the default, sends nothing.
    let mut world = binding(ServerProtocol::EqEmu);
    *world.sight = super::super::sight::Sight::default();
    assert_eq!(lands(&world, &landing(35, 7, 7)), (vec![], vec![]));
}

#[test]
fn a_no_bind_zone_says_0x69_and_a_later_era_zone_0x103() {
    let mut world = binding(ServerProtocol::EqEmu);
    *world.zone = (202, 0);
    assert_eq!(
        lands(&world, &landing(35, 7, 7)),
        (vec![], vec![refused(binding::NO_BIND_HERE)])
    );
    *world.zone = (110, 0);
    assert_eq!(
        lands(&world, &landing(35, 7, 7)),
        (vec![], vec![refused(binding::CANNOT_BIND_HERE)])
    );
    // The zone header's time type 1 lets it through.
    *world.time_type = 1;
    assert_eq!(
        lands(&world, &landing(35, 7, 7)).0,
        [saved(&world, zoning::save_reason::BIND_LANDED)]
    );
}

#[test]
fn someone_elses_bind_saves_only_from_a_gm() {
    let mut world = binding(ServerProtocol::EqEmu);
    world.spawns.insert(testing::spawn(9, SpawnKind::Player));
    // Outside the areas and time types 2-4: the refusal.
    assert_eq!(
        lands(&world, &landing(35, 9, 7)),
        (vec![], vec![refused(binding::CANNOT_BIND_HERE)])
    );
    // Time type 2 binds without a save.
    *world.time_type = 2;
    assert_eq!(lands(&world, &landing(35, 9, 7)), (vec![], vec![]));
    // A GM caster's bind saves.
    *world.time_type = 0;
    let mut gm = testing::spawn(9, SpawnKind::Player);
    gm.appearance.titanium_gm = Some(1);
    world.spawns.insert(gm);
    assert_eq!(
        lands(&world, &landing(35, 9, 7)).0,
        [saved(&world, zoning::save_reason::BIND_LANDED)]
    );
}

#[test]
fn p99_saves_a_landed_bind_and_keeps_the_zone_refusal_without_saving() {
    let world = binding(ServerProtocol::Project1999);
    assert_eq!(
        lands(&world, &landing(35, 7, 7)),
        (
            vec![saved(&world, zoning::save_reason::BIND_LANDED)],
            vec![]
        )
    );
    let mut world = binding(ServerProtocol::Project1999);
    *world.zone = (110, 0);
    assert_eq!(
        lands(&world, &landing(35, 7, 7)),
        (vec![], vec![refused(binding::CANNOT_BIND_HERE)])
    );
    // Dead, or with a merchant or trade open: the save is withheld.
    let mut world = binding(ServerProtocol::EqEmu);
    world.saves.merchant_open = true;
    assert_eq!(lands(&world, &landing(35, 7, 7)).0, []);
}

#[test]
fn the_entities_feature_hears_the_landing() {
    let mut world = binding(ServerProtocol::EqEmu);
    let mut entities =
        super::super::entities::Entities::new(eq_network_game::GameDialect::Titanium);
    let message = Message::Event(WorldEvent::SpellEffect(landing(35, 7, 7)));
    let outcome = testing::run(|out| entities.observe(&message, &mut world, out));
    outcome.result.unwrap();
    assert_eq!(
        outcome.sent,
        [saved(&world, zoning::save_reason::BIND_LANDED)]
    );
}
