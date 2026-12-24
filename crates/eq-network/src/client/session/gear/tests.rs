use super::super::feature::testing;
use super::*;
use eq_network_game::{
    appearance::{
        titanium_player_state, titanium_weapon_clips, titanium_wear, SpawnStates, WearChange,
    },
    command::EncodedCommand,
    inventory::{HeldWeapon, Inventory, InventoryItem, InventoryUpdate},
    listing::titanium_show_helm,
    stamp::Stamp,
    world::SpawnKind,
};
use std::num::NonZeroU16;

const SESSION: u64 = 5;
const PLAYER: u16 = 7;

/// An item with this material, whose model has the number 100 above it.
fn worn(slot: i32, material: u16) -> InventoryItem {
    let mut item = testing::item(slot);
    item.details.base_held_model = NonZeroU16::new(100 + material);
    item.rules.titanium_worn = Some(armor(material));
    item
}

fn armor(material: u16) -> WornLook {
    WornLook {
        material,
        color: 0xff00_0000 + u32::from(material),
    }
}

/// What `worn` shows in a hand.
fn held(material: u16) -> WornLook {
    WornLook {
        material: 100 + material,
        color: 0,
    }
}

/// An admitted player who shows their helm and wears one item on the head,
/// chest and both wrists and in the main hand.
fn world() -> World {
    let mut world = World::new(SESSION);
    let mut player = testing::player(PLAYER);
    player.appearance.show_helm = true;
    world.player.admit(player);
    *world.admitted = Some(Instant::now());
    *world.own_spawn = Some(PLAYER);
    let mut inventory = Inventory::default();
    inventory.apply(InventoryUpdate::Snapshot(vec![
        worn(2, 1),
        worn(17, 2),
        worn(9, 3),
        worn(10, 4),
        worn(13, 5),
    ]));
    *world.inventory = inventory.into();
    world
}

/// A feature that has seen what `world` wears.
fn gear(world: &mut World) -> Gear {
    let mut gear = Gear::default();
    assert_eq!(turn(&mut gear, world), (vec![], vec![]));
    gear
}

/// What a turn tells the zone, and the player's own changes it tells the
/// host.
fn turn(gear: &mut Gear, world: &mut World) -> (Vec<EncodedCommand>, Vec<WearChange>) {
    let ran = testing::run(|out| gear.tick(out.now, world, out));
    ran.result.unwrap();
    let own = ran
        .events
        .into_iter()
        .map(|event| match event {
            ClientEvent::World(WorldEvent::WearChange(change)) => change,
            other => panic!("{other:?}"),
        })
        .collect();
    (ran.sent, own)
}

fn set(gear: &mut Gear, world: &mut World, command: SettingCommand) -> Vec<EncodedCommand> {
    let command = ClientCommand::Setting(Stamp::now(SESSION).on(command));
    assert!(gear.owns(&command));
    let ran = testing::run(|out| gear.handle(&command, world, out));
    ran.result.unwrap();
    assert_eq!(ran.events.len(), 0);
    ran.sent
}

fn told(slot: TextureSlot, look: WornLook) -> EncodedCommand {
    titanium_wear(PLAYER, slot, look).unwrap()
}

/// The main hand's new look as it is told, with the empty other hand's.
fn told_main(look: WornLook) -> [EncodedCommand; 2] {
    [
        told(TextureSlot::Primary, look),
        told(TextureSlot::Secondary, WornLook::default()),
    ]
}

fn change(world: &mut World, update: InventoryUpdate) {
    let mut inventory: Inventory = (**world.inventory).clone();
    inventory.apply(update);
    *world.inventory = inventory.into();
}

fn take_off(world: &mut World, slot: i32) {
    change(world, InventoryUpdate::Remove(InventorySlot(slot)));
}

fn put_on(world: &mut World, item: InventoryItem) {
    change(world, InventoryUpdate::Set(vec![item]));
}

fn shown(world: &World, slot: TextureSlot) -> u32 {
    world.player.as_ref().unwrap().appearance.material(slot)
}

#[test]
fn what_comes_off_or_goes_on_shows_on_the_player_and_is_told_once() {
    let mut world = world();
    let mut gear = gear(&mut world);
    assert_eq!(
        set(
            &mut gear,
            &mut world,
            SettingCommand::TellArmor { on: true }
        ),
        []
    );
    let nothing = WornLook::default();

    take_off(&mut world, 17);
    let bare = turn(&mut gear, &mut world);
    assert_eq!(bare.0, [told(TextureSlot::Chest, nothing)]);
    assert_eq!(bare.1, [nothing.on(PLAYER, TextureSlot::Chest)]);
    assert_eq!(turn(&mut gear, &mut world), (vec![], vec![]));

    put_on(&mut world, worn(17, 9));
    let dressed = turn(&mut gear, &mut world);
    assert_eq!(dressed.0, [told(TextureSlot::Chest, armor(9))]);
    assert_eq!(shown(&world, TextureSlot::Chest), 9);

    // One weapon for another, then none.
    put_on(&mut world, worn(13, 6));
    let (sent, own) = turn(&mut gear, &mut world);
    assert_eq!(sent, told_main(held(6)));
    assert_eq!(own, [held(6).on(PLAYER, TextureSlot::Primary)]);
    take_off(&mut world, 13);
    let (sent, _) = turn(&mut gear, &mut world);
    assert_eq!(sent, told_main(nothing));
    assert_eq!(shown(&world, TextureSlot::Primary), 0);

    // An item that looks the same, and one that shows nowhere, say nothing.
    put_on(&mut world, worn(17, 9));
    put_on(&mut world, worn(15, 8));
    assert_eq!(turn(&mut gear, &mut world), (vec![], vec![]));
}

#[test]
fn both_hands_are_told_when_one_changes_the_changed_one_first() {
    let mut world = world();
    let mut gear = gear(&mut world);
    put_on(&mut world, worn(14, 6));
    let (sent, own) = turn(&mut gear, &mut world);
    let main = told(TextureSlot::Primary, held(5));
    let off = |material| told(TextureSlot::Secondary, held(material));
    assert_eq!(sent, [off(6), main]);
    assert_eq!(own, [held(6).on(PLAYER, TextureSlot::Secondary)]);
    // A set that swaps both tells each once.
    change(
        &mut world,
        InventoryUpdate::Set(vec![worn(13, 7), worn(14, 8)]),
    );
    let (sent, own) = turn(&mut gear, &mut world);
    assert_eq!(sent, [told(TextureSlot::Primary, held(7)), off(8)]);
    assert_eq!(own.len(), 2);
}

#[test]
fn either_wrist_shows_on_the_one_texture_slot() {
    let mut world = world();
    let mut gear = gear(&mut world);
    set(
        &mut gear,
        &mut world,
        SettingCommand::TellArmor { on: true },
    );
    for (slot, look) in [(10, WornLook::default()), (9, armor(6)), (10, armor(8))] {
        if look == WornLook::default() {
            take_off(&mut world, slot);
        } else {
            put_on(&mut world, worn(slot, look.material));
        }
        let (sent, _) = turn(&mut gear, &mut world);
        assert_eq!(sent, [told(TextureSlot::Wrist, look)]);
        assert_eq!(shown(&world, TextureSlot::Wrist), u32::from(look.material));
    }
}

#[test]
fn armor_below_the_neck_is_told_only_as_the_host_says() {
    let mut world = world();
    let mut gear = gear(&mut world);
    for slot in [2, 13, 17] {
        take_off(&mut world, slot);
    }
    let (sent, own) = turn(&mut gear, &mut world);
    let nothing = WornLook::default();
    assert_eq!(
        sent,
        [
            told(TextureSlot::Head, nothing),
            told(TextureSlot::Primary, nothing),
            told(TextureSlot::Secondary, nothing)
        ]
    );
    // The player's own look follows all the same.
    assert_eq!(own.len(), 3);
    assert_eq!(shown(&world, TextureSlot::Chest), 0);
}

#[test]
fn an_illusion_that_draws_no_armor_leaves_only_the_hands_told() {
    for (race, armored) in [(2, true), (128, true), (75, false)] {
        let mut world = world();
        let mut gear = gear(&mut world);
        set(
            &mut gear,
            &mut world,
            SettingCommand::TellArmor { on: true },
        );
        let mut own = testing::spawn(PLAYER, SpawnKind::Player);
        own.race = race;
        world.spawns.insert(own);
        for slot in [2, 13, 17] {
            take_off(&mut world, slot);
        }
        let (sent, own) = turn(&mut gear, &mut world);
        assert_eq!(sent.len(), if armored { 4 } else { 2 }, "race {race}");
        assert!(sent.ends_with(&told_main(WornLook::default())));
        assert_eq!(own.len(), 3);
        // The helm option itself goes out under any.
        let helm = set(
            &mut gear,
            &mut world,
            SettingCommand::ShowHelm { show: false },
        );
        assert_eq!(helm, [titanium_show_helm(PLAYER, false).unwrap()]);
    }
}

#[test]
fn a_refused_or_unread_change_is_settled_by_what_the_server_says_next() {
    let mut world = world();
    let mut gear = gear(&mut world);
    // The weapon goes to a bag on the player's word, and comes back.
    let weapon = worn(13, 5);
    take_off(&mut world, 13);
    turn(&mut gear, &mut world);
    put_on(&mut world, weapon.clone());
    let (sent, _) = turn(&mut gear, &mut world);
    assert_eq!(sent, told_main(held(5)));

    // While the inventory waits for a refresh nothing is known; the refresh
    // is compared with what showed before it.
    change(&mut world, InventoryUpdate::Invalidated);
    assert_eq!(turn(&mut gear, &mut world), (vec![], vec![]));
    change(&mut world, InventoryUpdate::Snapshot(vec![weapon]));
    let (sent, own) = turn(&mut gear, &mut world);
    assert_eq!(sent, [told(TextureSlot::Head, WornLook::default())]);
    assert_eq!(own.len(), 4);

    // An item whose record names no look leaves what showed.
    let mut unread = worn(13, 5);
    unread.rules.titanium_worn = None;
    put_on(&mut world, unread);
    assert_eq!(turn(&mut gear, &mut world), (vec![], vec![]));
}

#[test]
fn nothing_is_told_before_the_admission_or_of_a_dead_player() {
    let mut world = world();
    let mut gear = gear(&mut world);
    take_off(&mut world, 13);
    *world.admitted = None;
    assert_eq!(turn(&mut gear, &mut world), (vec![], vec![]));
    *world.admitted = Some(Instant::now());
    world.lifecycle.mark_dead();
    assert_eq!(turn(&mut gear, &mut world), (vec![], vec![]));
}

#[test]
fn the_helm_is_told_while_the_option_is_on() {
    let mut world = world();
    let mut gear = gear(&mut world);
    let option = |show| titanium_show_helm(PLAYER, show).unwrap();
    let bare = told(TextureSlot::Head, WornLook::default());

    let hidden = set(
        &mut gear,
        &mut world,
        SettingCommand::ShowHelm { show: false },
    );
    assert_eq!(hidden, [bare.clone(), option(false)]);
    assert_eq!(&option(false).body[2..4], &43u16.to_le_bytes());
    // Another helm while it is off is the player's own business.
    put_on(&mut world, worn(2, 8));
    let (sent, own) = turn(&mut gear, &mut world);
    assert_eq!(sent, []);
    assert_eq!(own, [armor(8).on(PLAYER, TextureSlot::Head)]);
    let back = set(
        &mut gear,
        &mut world,
        SettingCommand::ShowHelm { show: true },
    );
    assert_eq!(back, [option(true), told(TextureSlot::Head, armor(8))]);

    take_off(&mut world, 2);
    assert_eq!(turn(&mut gear, &mut world).0, [bare]);
    // A bare head has no more to tell than the option.
    for show in [false, true] {
        let sent = set(&mut gear, &mut world, SettingCommand::ShowHelm { show });
        assert_eq!(sent, [option(show)]);
    }
}

#[test]
fn the_profiles_dyes_color_what_is_put_on() {
    let mut world = world();
    let mut gear = gear(&mut world);
    let mut colors = [0; 9];
    colors[TextureSlot::Chest.index()] = 0xff12_3456;
    let dyes = Message::Dyes(Dyes::new(colors));
    assert!(gear.hears(&dyes, &world));
    gear.admit(&dyes, &mut world, Instant::now()).unwrap();
    put_on(&mut world, worn(17, 9));
    let (_, own) = turn(&mut gear, &mut world);
    assert_eq!(own[0].tint, Some([0x12, 0x34, 0x56]));
}

/// A weapon that looks like `worn` and asks for clips of its material's
/// number.
fn weapon(slot: i32, material: u16) -> InventoryItem {
    let mut item = worn(slot, material);
    item.rules.titanium_weapon = Some(HeldWeapon {
        strikes: true,
        clips: material.into(),
    });
    item
}

fn state(states: SpawnStates, on: bool) -> EncodedCommand {
    titanium_player_state(PLAYER, states, on)
}

fn states(world: &World) -> SpawnStates {
    world.player.as_ref().unwrap().appearance.states
}

/// A player with these items, before the first turn of a zone.
fn holding(items: Vec<InventoryItem>) -> (Gear, World) {
    let mut world = world();
    change(&mut world, InventoryUpdate::Snapshot(items));
    (Gear::default(), world)
}

#[test]
fn a_weapon_in_a_hand_is_a_stance_told_before_the_hands() {
    let (primary, secondary) = (SpawnStates::PRIMARY_WEAPON, SpawnStates::SECONDARY_WEAPON);
    let clips = |number| titanium_weapon_clips(PLAYER, number);
    let (mut gear, mut world) = holding(vec![]);
    assert_eq!(turn(&mut gear, &mut world).0, []);

    put_on(&mut world, weapon(13, 5));
    let [main, off] = told_main(held(5));
    assert_eq!(
        turn(&mut gear, &mut world).0,
        [state(primary, true), clips(5), main.clone(), off]
    );
    assert_eq!(states(&world), primary);
    // One in the other hand has no clips to tell of.
    put_on(&mut world, weapon(14, 6));
    let off = told(TextureSlot::Secondary, held(6));
    assert_eq!(
        turn(&mut gear, &mut world).0,
        [state(secondary, true), off.clone(), main]
    );
    // Another weapon in the main hand is the same stance with other clips.
    put_on(&mut world, weapon(13, 7));
    let main = told(TextureSlot::Primary, held(7));
    assert_eq!(turn(&mut gear, &mut world).0, [clips(7), main, off.clone()]);
    take_off(&mut world, 13);
    let bare = told(TextureSlot::Primary, WornLook::default());
    assert_eq!(
        turn(&mut gear, &mut world).0,
        [state(primary, false), clips(-1), bare, off]
    );
    assert_eq!(states(&world), secondary);
}

#[test]
fn the_states_are_told_in_the_programs_order() {
    // An instrument that strikes is a weapon too.
    let mut instrument = weapon(13, 5);
    instrument.rules.item_type = 23;
    let (mut gear, mut world) = holding(vec![instrument, weapon(14, 6)]);
    assert_eq!(
        turn(&mut gear, &mut world).0,
        [
            state(SpawnStates::INSTRUMENT, true),
            state(SpawnStates::PRIMARY_WEAPON, true),
            state(SpawnStates::SECONDARY_WEAPON, true),
            titanium_weapon_clips(PLAYER, 5),
        ]
    );
}

#[test]
fn what_the_player_holds_on_the_way_in_is_told_once() {
    let (primary, secondary) = (SpawnStates::PRIMARY_WEAPON, SpawnStates::SECONDARY_WEAPON);
    let items = vec![weapon(13, 5), weapon(14, 6), worn(17, 2)];
    let (mut gear, mut world) = holding(items.clone());
    let clips = titanium_weapon_clips(PLAYER, 5);
    assert_eq!(
        turn(&mut gear, &mut world),
        (
            vec![state(primary, true), state(secondary, true), clips.clone()],
            vec![]
        )
    );
    assert_eq!(turn(&mut gear, &mut world), (vec![], vec![]));
    // A server that kept a state needs no word on it.
    let (mut gear, mut world) = holding(items);
    world
        .player
        .stands(primary.with(SpawnStates::STUNNED), true);
    assert_eq!(
        turn(&mut gear, &mut world).0,
        [state(secondary, true), clips]
    );
    // With empty hands the program tells nothing.
    let (mut gear, mut world) = holding(vec![worn(17, 2)]);
    world.player.stands(primary, true);
    assert_eq!(turn(&mut gear, &mut world).0, []);
}
