//! Made-up items, packed as `RoF2` packs them.
use super::*;

/// One item: its place, id, name, stack, kind (0 common, 1 bag), the
/// bag's slot count and what it holds behind their place numbers.
struct Made<'a> {
    place: (u8, u16, u16),
    id: u32,
    name: &'a str,
    stack: u32,
    class: u8,
    bag_slots: u8,
    contents: Vec<(u32, Vec<u8>)>,
}

impl<'a> Made<'a> {
    fn new(place: (u8, u16, u16), id: u32, name: &'a str) -> Self {
        Self {
            place,
            id,
            name,
            stack: 0,
            class: 0,
            bag_slots: 0,
            contents: Vec::new(),
        }
    }

    fn pack(&self) -> Vec<u8> {
        let mut out = vec![0; HEADER];
        out[17..21].copy_from_slice(&1_u32.max(self.stack).to_le_bytes());
        out[25] = self.place.0;
        out[26..28].copy_from_slice(&self.place.1.to_le_bytes());
        out[28..30].copy_from_slice(&self.place.2.to_le_bytes());
        out[30..32].copy_from_slice(&0xffff_u16.to_le_bytes());
        out[56..60].copy_from_slice(&u32::MAX.to_le_bytes());
        // Two empty ornament names.
        out.extend([0, 0]);
        let mut finish = [0; FINISH];
        finish[25] = self.class;
        out.extend(finish);
        out.extend(self.name.bytes().chain([0]));
        // Lore, model, and the extra NUL.
        out.extend([0, 0, 0]);
        let mut body = [0; BODY];
        body[0..4].copy_from_slice(&self.id.to_le_bytes());
        body[8] = 1;
        body[9] = 1;
        body[37] = 5;
        out.extend(body);
        // The charm file.
        out.push(0);
        let mut secondary = [0; SECONDARY];
        secondary[33] = self.bag_slots;
        out.extend(secondary);
        // The file name.
        out.push(0);
        let mut tertiary = [0; TERTIARY];
        tertiary[50..54].copy_from_slice(&self.stack.to_le_bytes());
        out.extend(tertiary);
        for _ in 0..6 {
            out.extend([0; EFFECT]);
            out.extend([0; 5]);
        }
        out.extend([0; QUATERNARY]);
        out.extend(
            u32::try_from(self.contents.len())
                .unwrap_or(0)
                .to_le_bytes(),
        );
        for (index, bytes) in &self.contents {
            out.extend(index.to_le_bytes());
            out.extend(bytes);
        }
        out
    }
}

fn inventory(items: &[Vec<u8>]) -> Vec<u8> {
    let mut out = u32::try_from(items.len())
        .unwrap_or(0)
        .to_le_bytes()
        .to_vec();
    out.extend(items.iter().flatten());
    out
}

fn packet(kind: u32, item: &[u8]) -> Vec<u8> {
    let mut out = kind.to_le_bytes().to_vec();
    out.extend(item);
    out
}

fn snapshot_items(body: &[u8]) -> Items {
    read(CHAR_INVENTORY_OPCODE, body)
        .expect("a well-formed inventory reads")
        .expect("the opcode is read")
}

fn slots(items: &Items) -> Vec<(u32, i32)> {
    let (InventoryUpdate::Snapshot(list)
    | InventoryUpdate::Set(list)
    | InventoryUpdate::Cursor(list)) = &items.update
    else {
        panic!("not an item update");
    };
    list.iter()
        .map(|item| (item.details.id, item.slot.0))
        .collect()
}

#[test]
fn an_empty_inventory_is_four_zero_bytes() {
    let items = snapshot_items(&[0, 0, 0, 0]);
    assert_eq!(slots(&items), []);
    assert_eq!(items.skipped, 0);
}

#[test]
fn items_land_in_the_places_their_headers_name() {
    let worn = Made::new((0, 2, 0xffff), 1001, "Cap").pack();
    let ammo = Made::new((0, 22, 0xffff), 1002, "Arrows").pack();
    let pack = Made::new((0, 24, 0xffff), 1003, "Sack").pack();
    let bank = Made::new((1, 3, 0xffff), 1004, "Gem").pack();
    let items = snapshot_items(&inventory(&[worn, ammo, pack, bank]));
    assert_eq!(
        slots(&items),
        [(1001, 2), (1002, 21), (1003, 23), (1004, 2003)]
    );
}

#[test]
fn a_stack_keeps_its_count_and_a_single_item_has_none() {
    let mut stack = Made::new((0, 23, 0xffff), 2001, "Arrows");
    stack.stack = 20;
    let single = Made::new((0, 0, 0xffff), 2002, "Ring");
    let items = snapshot_items(&inventory(&[stack.pack(), single.pack()]));
    let InventoryUpdate::Snapshot(list) = items.update else {
        panic!("not a snapshot");
    };
    assert_eq!(list[0].stack_count, Some(20));
    assert_eq!(list[1].stack_count, None);
}

#[test]
fn a_bags_contents_sit_at_its_places_and_nothing_is_left_over() {
    let mut bag = Made::new((0, 23, 0xffff), 3001, "Backpack");
    bag.class = 1;
    bag.bag_slots = 8;
    bag.contents = vec![
        (0, Made::new((0, 23, 0), 3002, "Bread").pack()),
        (3, Made::new((0, 23, 3), 3003, "Water").pack()),
    ];
    let items = snapshot_items(&inventory(&[bag.pack()]));
    // The pack is slot 22; its places 0 and 3 are 251 and 254.
    assert_eq!(slots(&items), [(3001, 22), (3002, 251), (3003, 254)]);
}

#[test]
fn a_common_items_contents_are_its_augments() {
    let mut sword = Made::new((0, 13, 0xffff), 4001, "Sword");
    sword.contents = vec![(1, Made::new((0, 13, 1), 4002, "Gem").pack())];
    let items = snapshot_items(&inventory(&[sword.pack()]));
    let InventoryUpdate::Snapshot(list) = items.update else {
        panic!("not a snapshot");
    };
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].augments, [None, Some(4002), None, None, None]);
}

#[test]
fn an_item_without_an_address_is_counted_with_what_it_holds() {
    let mut source = Made::new((0, 21, 0xffff), 5001, "Power source");
    source.class = 1;
    source.bag_slots = 2;
    source.contents = vec![(0, Made::new((0, 21, 0), 5002, "Inside").pack())];
    let kept = Made::new((0, 0, 0xffff), 5003, "Ring").pack();
    let items = snapshot_items(&inventory(&[source.pack(), kept]));
    assert_eq!(slots(&items), [(5003, 0)]);
    assert_eq!(items.skipped, 2);
}

#[test]
fn a_summoned_item_goes_to_the_cursor_and_others_are_set() {
    let held = Made::new((0, 33, 0xffff), 6001, "Rune").pack();
    let items = read(ITEM_PACKET_OPCODE, &packet(0x6a, &held))
        .expect("reads")
        .expect("is read");
    assert!(matches!(items.update, InventoryUpdate::Cursor(_)));
    assert_eq!(slots(&items), [(6001, 30)]);
    let worn = Made::new((0, 5, 0xffff), 6002, "Belt").pack();
    let items = read(ITEM_PACKET_OPCODE, &packet(0x69, &worn))
        .expect("reads")
        .expect("is read");
    assert!(matches!(items.update, InventoryUpdate::Set(_)));
}

#[test]
fn packets_that_are_not_the_players_items_are_left_alone() {
    let item = Made::new((9, 0, 0xffff), 7001, "Wares").pack();
    for kind in [0x00, 0x64, 0x66, 0x6c] {
        assert_eq!(
            read(ITEM_PACKET_OPCODE, &packet(kind, &item)).expect("reads"),
            None,
            "kind {kind:#x}"
        );
    }
    assert_eq!(read(0x1234, &[0; 8]).expect("reads"), None);
}

#[test]
fn a_truncated_or_repeated_item_is_refused() {
    let one = Made::new((0, 0, 0xffff), 8001, "Ring").pack();
    let mut short = inventory(std::slice::from_ref(&one));
    short.truncate(short.len() - 1);
    assert!(read(CHAR_INVENTORY_OPCODE, &short).is_err());
    assert!(read(CHAR_INVENTORY_OPCODE, &inventory(&[one.clone(), one])).is_err());
    let mut lying = vec![0xff, 0xff, 0xff, 0x7f];
    lying.extend([0; 8]);
    assert!(read(CHAR_INVENTORY_OPCODE, &lying).is_err());
}

#[test]
fn the_definition_fills_the_details() {
    let item = Made::new((0, 0, 0xffff), 9001, "Fine Ring").pack();
    let items = snapshot_items(&inventory(&[item]));
    let InventoryUpdate::Snapshot(list) = items.update else {
        panic!("not a snapshot");
    };
    let details = &list[0].details;
    assert_eq!((details.id, details.name.as_str()), (9001, "Fine Ring"));
    assert_eq!(details.stats.first().map(|stat| stat.value), Some(5));
    assert_eq!(list[0].charges, -1);
}

fn place(kind: i16, slot: i16, within: i16) -> Vec<u8> {
    write_place(Some((kind, slot, within))).to_vec()
}

#[test]
fn a_move_names_both_places_in_the_wire_numbers() {
    use crate::inventory::MoveQuantity;
    // Titanium's cursor (30) is 33 here, and bag 22's place 3 is (0, 23, 3).
    let sent = move_item(
        InventorySlot(30),
        InventorySlot(254),
        MoveQuantity::Count(std::num::NonZeroU32::new(4).expect("nonzero")),
    )
    .expect("both places have numbers");
    assert_eq!(sent.opcode, MOVE_ITEM_OPCODE);
    let mut expected = place(0, 33, -1);
    expected.extend(place(0, 23, 3));
    expected.extend(4_u32.to_le_bytes());
    assert_eq!(sent.body, expected);
    assert_eq!(sent.body.len(), 28);
    let whole = move_item(InventorySlot(0), InventorySlot(30), MoveQuantity::Whole)
        .expect("both places have numbers");
    assert_eq!(whole.body[24..], [0; 4]);
}

#[test]
fn a_move_to_a_place_with_no_number_is_refused() {
    use crate::inventory::MoveQuantity;
    assert!(move_item(InventorySlot(0), InventorySlot(9999), MoveQuantity::Whole).is_err());
}

fn mutation_body(from: Vec<u8>, to: Vec<u8>, count: u32) -> Vec<u8> {
    let mut body = from;
    body.extend(to);
    body.extend(count.to_le_bytes());
    body
}

#[test]
fn the_server_emptying_a_place_removes_it_and_a_swap_asks_again() {
    let gone = mutation_body(place(0, 33, -1), place(-1, -1, -1), 0);
    assert_eq!(
        mutation(MOVE_ITEM_OPCODE, &gone).expect("reads"),
        Some(InventoryUpdate::Remove(InventorySlot(30)))
    );
    let moved = mutation_body(place(0, 4, -1), place(0, 5, -1), 0);
    assert_eq!(
        mutation(MOVE_ITEM_OPCODE, &moved).expect("reads"),
        Some(InventoryUpdate::Invalidated)
    );
    let unlisted = mutation_body(place(0, 21, -1), place(-1, -1, -1), 0);
    assert_eq!(
        mutation(MOVE_ITEM_OPCODE, &unlisted).expect("reads"),
        Some(InventoryUpdate::Invalidated)
    );
}

#[test]
fn a_deleted_charge_or_item_is_consumed_and_a_part_is_not_guessed() {
    let all = mutation_body(place(0, 24, -1), place(-1, -1, -1), u32::MAX);
    assert_eq!(
        mutation(DELETE_CHARGE_OPCODE, &all).expect("reads"),
        Some(InventoryUpdate::Consume {
            slot: InventorySlot(23),
            charge: true
        })
    );
    assert_eq!(
        mutation(DELETE_ITEM_OPCODE, &all).expect("reads"),
        Some(InventoryUpdate::Consume {
            slot: InventorySlot(23),
            charge: false
        })
    );
    let some = mutation_body(place(0, 24, -1), place(-1, -1, -1), 3);
    assert_eq!(
        mutation(DELETE_CHARGE_OPCODE, &some).expect("reads"),
        Some(InventoryUpdate::Unknown(InventorySlot(23)))
    );
}

#[test]
fn a_mutation_of_the_wrong_length_or_opcode_is_not_taken() {
    assert!(mutation(MOVE_ITEM_OPCODE, &[0; 27]).is_err());
    assert_eq!(mutation(0x1234, &[0; 28]).expect("reads"), None);
}

#[test]
fn the_sixth_augment_socket_has_no_place_and_does_not_spoil_the_item() {
    let mut sword = Made::new((0, 13, 0xffff), 4101, "Sword");
    sword.contents = vec![
        (0, Made::new((0, 13, 0), 4102, "First").pack()),
        (5, Made::new((0, 13, 5), 4103, "Sixth").pack()),
    ];
    let items = snapshot_items(&inventory(&[sword.pack()]));
    let InventoryUpdate::Snapshot(list) = items.update else {
        panic!("not a snapshot");
    };
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].augments, [Some(4102), None, None, None, None]);
}

#[test]
fn a_corpse_item_is_read_in_the_slot_the_server_numbered() {
    let item = Made::new((11, 25, 0xffff), 5001, "Rat Ear").pack();
    let (slot, item) = corpse_item(ITEM_PACKET_OPCODE, &packet(0x66, &item))
        .expect("reads")
        .expect("a loot item");
    assert_eq!(slot, 25);
    assert_eq!(item.slot, InventorySlot(25));
    assert_eq!(item.details.id, 5001);
}

#[test]
fn a_loot_item_outside_a_corpse_is_refused_and_other_packets_are_not_loot() {
    for place in [
        (11, 22, 0xffff),
        (11, 57, 0xffff),
        (0, 25, 0xffff),
        (3, 25, 0xffff),
    ] {
        let item = Made::new(place, 5001, "Rat Ear").pack();
        assert!(
            corpse_item(ITEM_PACKET_OPCODE, &packet(0x66, &item)).is_err(),
            "{place:?}"
        );
    }
    let item = Made::new((11, 25, 0xffff), 5001, "Rat Ear").pack();
    assert_eq!(
        corpse_item(ITEM_PACKET_OPCODE, &packet(0x69, &item)).unwrap(),
        None
    );
    assert_eq!(
        corpse_item(MOVE_ITEM_OPCODE, &packet(0x66, &item)).unwrap(),
        None
    );
}

fn stocked(place: (u8, u16, u16), price: u32, count: i32) -> Vec<u8> {
    let mut item = Made::new(place, 5001, "Rat Ear").pack();
    item[32..36].copy_from_slice(&price.to_le_bytes());
    item[36..40].copy_from_slice(&count.to_le_bytes());
    packet(0x64, &item)
}

#[test]
fn a_merchants_item_carries_its_list_slot_price_and_count() {
    let stock = merchant_item(ITEM_PACKET_OPCODE, &stocked((9, 7, 0xffff), 1250, 3))
        .expect("reads")
        .expect("a merchant item");
    assert_eq!((stock.slot, stock.price, stock.quantity), (7, 1250, 3));
    assert_eq!(stock.item.details.id, 5001);
    // The server's -1 is an unlimited supply, which has no count to keep.
    let endless = merchant_item(ITEM_PACKET_OPCODE, &stocked((9, 8, 0xffff), 5, -1))
        .unwrap()
        .unwrap();
    assert_eq!(endless.quantity, 0);
}

#[test]
fn an_item_outside_a_merchants_list_is_refused_and_other_packets_are_not_stock() {
    for kind in [0, 1, 11] {
        assert!(
            merchant_item(ITEM_PACKET_OPCODE, &stocked((kind, 7, 0xffff), 1, 1)).is_err(),
            "{kind}"
        );
    }
    let mut other = stocked((9, 7, 0xffff), 1, 1);
    other[0] = 0x66;
    assert_eq!(merchant_item(ITEM_PACKET_OPCODE, &other).unwrap(), None);
    assert_eq!(
        merchant_item(MOVE_ITEM_OPCODE, &stocked((9, 7, 0xffff), 1, 1)).unwrap(),
        None
    );
    assert!(merchant_item(ITEM_PACKET_OPCODE, &stocked((9, 7, 0xffff), 1, 1)[..30]).is_err());
}
