//! The inventory as TAKP sends it on the `EQMac` wire: items as fixed
//! 360-byte records where Titanium's servers send text, the full inventory
//! compressed behind a count, and slots numbered `EQMac`'s way, which
//! [`InventorySlot::from_eqmac`] turns into the one vocabulary.
//!
//! Layout reference: TAKP (`EQMacEmu/Server` 047d0f8)
//! `common/patches/mac_structs.h` `Item_Struct` and
//! `PlayerItemsPacket_Struct`, filled by `MacItem` in
//! `common/patches/mac.cpp`, whose `ENCODE(OP_ItemPacket)` and
//! `ENCODE(OP_CharInventory)` choose the opcodes; the opcodes are
//! `utils/patches/patch_Mac.conf`'s, their bytes swapped. In
//! `zone/inventory.cpp`, `PutItemInInventory` and `SwapItemResync` send an
//! item in a slot, `PushItemOnCursor` and `SaveCursor` an item onto the
//! cursor, and `DeleteItemInInventory` an emptied slot or a unit or charge
//! used up.
use super::{
    ClickEffect, ClickKind, InventoryItem, InventorySlot, InventoryUpdate, ItemActivation,
    ItemPlacement, MoveQuantity,
};
use crate::command::EncodedCommand;
use crate::items::{EquipmentRules, ItemBonuses, ItemDetails, ItemStat, WornEffect};
use crate::read::{self, Short};
use anyhow::{anyhow, bail, ensure, Context, Result};
use std::collections::BTreeMap;

/// The common item's stack flag, distinct from TAKP's derived stackability.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[non_exhaustive]
pub enum EqMacStackFlag {
    /// Wire value zero: not stackable on Quarm.
    Unstackable,
    /// Wire value one: stackable on Quarm.
    Stackable,
    /// Wire value three: a spell-effect item, not stackable on Quarm.
    Effect,
    /// An unrecognized value; retain the observation but do not move the item.
    Unknown(u8),
}

impl EqMacStackFlag {
    fn of(value: u8) -> Self {
        match value {
            0 => Self::Unstackable,
            1 => Self::Stackable,
            3 => Self::Effect,
            unknown => Self::Unknown(unknown),
        }
    }
}

/// Source fields needed to validate Quarm moves without discarding observations.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[non_exhaustive]
pub struct EqMacItemRules {
    /// The record's stack flag at byte 276.
    pub stack_flag: EqMacStackFlag,
    /// Signed GM flag at byte 247. Minus one is restricted; unknown values stay raw.
    pub gm_flag: i8,
}

/// `OP_CharInventory`: everything the player holds, as the zone admits them.
const INVENTORY_OPCODE: u16 = 0xf641;
/// `OP_MerchantItemPacket`: an item now in a slot. TAKP sends it for every
/// item the server puts in place (its `ItemPacketTrade`), not only for
/// purchases.
const PLACED_OPCODE: u16 = 0x3140;
/// `OP_ItemPacket`, `OP_BookPacket` and `OP_ContainerPacket`: an item in a
/// slot, by its class. TAKP sends them only for item packets of kinds it
/// names no other opcode for (inferred unused), and tags each record of the
/// full inventory with them.
const ITEM_OPCODE: u16 = 0x6441;
const BOOK_OPCODE: u16 = 0x6541;
const CONTAINER_OPCODE: u16 = 0x6641;
/// `OP_SummonedItem`: an item onto the cursor.
const SUMMONED_OPCODE: u16 = 0x7841;
/// `OP_MoveItem`, which from the server only empties a slot.
const MOVE_OPCODE: u16 = 0x2c41;
/// `OP_DeleteCharge`: a unit or charge of the item in a slot used up.
const DELETE_CHARGE_OPCODE: u16 = 0x4741;
/// `OP_ObjectItemPacket`: an item the open world container holds, at its
/// place 0 to 9 (6.598).
const WORLD_ITEM_OPCODE: u16 = 0xfb40;
/// `OP_ClearObject`: the open world container emptied by a combine
/// (`ClearObject_Struct`, 8 bytes, `Clear` then seven unused).
const CLEAR_OBJECT_OPCODE: u16 = 0x0542;

/// An item record.
const RECORD: usize = 360;
/// A record of the full inventory: its tag, then the item.
const TAGGED: usize = 2 + RECORD;
/// The most items a full inventory may hold.
const MAX_ITEMS: usize = 1024;
/// The most items TAKP puts in a merchant's list
/// (`ENCODE(OP_ShopInventoryPacket)`).
const MERCHANT_ITEMS: usize = 80;
/// How many units make a full stack: `EQMac` items carry no stack size
/// (`common/item_data.h` `EQMAC_STACKSIZE`).
const STACK: u32 = 20;
/// The item types that stack, given charges (`common/item_data.cpp`
/// `IsStackable`): food, drink, combinables, bandages, small throwing
/// weapons, arrows, type 28, fishing bait and alcohol.
const STACKING_TYPES: [u8; 9] = [14, 15, 17, 18, 19, 27, 28, 37, 38];

/// How a server interprets the shared `EQMac` inventory record.
///
/// The client generation owns the record layout; the server policy chooses
/// the source of stackability. Both policies retain the raw stack and GM
/// flags in [`EqMacItemRules`] without granting permission to move an item.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ItemRules {
    /// TAKP derives stackability from item type and maximum charges.
    Takp,
    /// Quarm uses byte 276 for stackability, retaining TAKP's capacity rule.
    Quarm,
}

/// What TAKP's item packet says about the inventory: the full inventory, an
/// item in a slot or onto the cursor, an emptied slot, or a unit or charge
/// used up. Merchant, loot, trade, world container and linked item views
/// are left out.
///
/// # Errors
/// Rejects malformed records and compression, slots `EQMac` does not
/// number, bag contents outside their bag, and a summoned item anywhere but
/// the cursor.
pub fn decode(opcode: u16, body: &[u8]) -> Result<Option<InventoryUpdate>> {
    decode_with(opcode, body, ItemRules::Takp)
}

/// Quarm's inventory records. Unlike TAKP, Quarm's `ItemInstance::IsStackable`
/// uses the database stackable flag sent at byte 276; its loader still derives
/// stack capacity from item type and maximum charges.
///
/// # Errors
/// Rejects malformed records as [`decode`] does. Unknown stack flags remain
/// inspectable in [`EqMacItemRules`] and are rejected by Quarm's move planner.
pub fn decode_quarm(opcode: u16, body: &[u8]) -> Result<Option<InventoryUpdate>> {
    decode_with(opcode, body, ItemRules::Quarm)
}

/// What an `EQMac` inventory packet says under the server's item rules.
///
/// Use [`decode`] for TAKP or [`decode_quarm`] for Quarm when the policy is
/// fixed. The same rules apply to full inventories, placed items and cursor
/// refills. Non-inventory opcodes return `None` under either policy.
///
/// # Errors
/// Rejects malformed packets as [`decode`] does. The rules change only the
/// interpretation of stackability; raw GM and unknown stack flags remain
/// available for validation by the server's move rules.
pub fn decode_with(opcode: u16, body: &[u8], rules: ItemRules) -> Result<Option<InventoryUpdate>> {
    match opcode {
        INVENTORY_OPCODE => Ok(Some(InventoryUpdate::Snapshot(inventory(body, rules)?))),
        PLACED_OPCODE | ITEM_OPCODE | BOOK_OPCODE | CONTAINER_OPCODE => {
            let item = single(body, rules)?;
            Ok(item
                .slot
                .is_held()
                .then(|| InventoryUpdate::Set(vec![item])))
        }
        SUMMONED_OPCODE => {
            let item = single(body, rules)?;
            ensure!(
                item.slot == InventorySlot::CURSOR,
                "summoned item is not on cursor"
            );
            Ok(Some(InventoryUpdate::Cursor(vec![item])))
        }
        WORLD_ITEM_OPCODE => {
            // Both servers send the place itself (`SendItemPacket(i, ...)`),
            // and the Mac patch does not translate it: place 0 is not the
            // cursor here. Moves name the same place as 4000 to 4009.
            ensure!(body.len() == RECORD, "invalid EQMac item length");
            let record = Record(body);
            let place = record.short(184)?;
            ensure!((0..=9).contains(&place), "invalid world container place");
            let slot = InventorySlot(4000 + i32::from(place));
            Ok(Some(InventoryUpdate::Set(vec![
                record.placed(slot, item_at_for(&record, slot, rules))
            ])))
        }
        CLEAR_OBJECT_OPCODE => {
            // Both servers set `Clear` to 1; the Mac struct names no place.
            ensure!(
                body.len() == 8 && read::byte(body, 0)? != 0,
                "invalid EQMac world container clear"
            );
            Ok(Some(InventoryUpdate::WorldEmptied))
        }
        MOVE_OPCODE | DELETE_CHARGE_OPCODE => {
            let ([from, to, quantity], []) = body.as_chunks::<4>() else {
                bail!("invalid EQMac inventory mutation length");
            };
            // From the server, both name a slot and leave the rest all
            // ones. A second slot leaves the inventory unknown, and any other
            // count what the named slot holds.
            if *to != [0xff; 4] {
                return Ok(Some(InventoryUpdate::Invalidated));
            }
            let slot = InventorySlot::from_eqmac(i32::from_le_bytes(*from))
                .context("unknown EQMac inventory slot")?;
            if *quantity != [0xff; 4] {
                return Ok(Some(InventoryUpdate::Unknown(slot)));
            }
            Ok(Some(if opcode == MOVE_OPCODE {
                InventoryUpdate::Remove(slot)
            } else {
                InventoryUpdate::Used(slot)
            }))
        }
        _ => Ok(None),
    }
}

/// `EQMac`'s `OP_MoveItem` for a move already planned (`MoveItem_Struct`,
/// `common/patches/mac_structs.h`): both slots in `EQMac`'s numbers, then
/// how many of a stack go, zero for a whole item. TAKP merges onto the same
/// item only with a count, and swaps whole items (`Client::SwapItem`,
/// `zone/inventory.cpp`).
///
/// # Errors
/// Rejects a slot `EQMac` has no number for.
pub fn move_item(
    from: InventorySlot,
    to: InventorySlot,
    quantity: MoveQuantity,
) -> Result<EncodedCommand> {
    let number = |slot: InventorySlot| {
        slot.to_eqmac()
            .and_then(|slot| u32::try_from(slot).ok())
            .context("no EQMac inventory slot")
    };
    let count = match quantity {
        MoveQuantity::Whole => 0,
        MoveQuantity::Count(count) => count.get(),
    };
    let mut body = Vec::with_capacity(12);
    for value in [number(from)?, number(to)?, count] {
        body.extend_from_slice(&value.to_le_bytes());
    }
    Ok(EncodedCommand {
        opcode: MOVE_OPCODE,
        body,
    })
}

/// The full inventory. Its first byte counts what TAKP meant to send,
/// including the items it leaves out (IDs above 32767) and wrapping past
/// 255, so the records say how many there are: tagged records, compressed
/// with zlib. An empty inventory comes as two zero bytes, uncompressed. Bag
/// contents are records of their own, at their own slots.
fn inventory(body: &[u8], rules: ItemRules) -> Result<Vec<InventoryItem>> {
    if body == [0, 0] {
        return Ok(Vec::new());
    }
    ensure!(body.len() > 2, "truncated EQMac inventory");
    let data = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(
        read::rest(body, 2)?,
        MAX_ITEMS * TAGGED,
    )
    .map_err(|_| anyhow!("invalid or oversized EQMac inventory"))?;
    let (records, rest) = data.as_chunks::<TAGGED>();
    ensure!(rest.is_empty(), "partial EQMac inventory record");
    let items = records
        .iter()
        .map(|tagged| {
            let record = Record(&tagged[2..]);
            // Each record is tagged with the packet its class would come
            // as, which reads as opcodes do.
            let tag = u16::from_be_bytes([tagged[0], tagged[1]]);
            let slot = record.slot()?;
            Ok(record.placed(
                slot,
                record.class().and_then(|class| {
                    ensure!(
                        tag == class.opcode(),
                        "EQMac inventory record tagged for another class"
                    );
                    item_at_for(&record, slot, rules)
                }),
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    let bags: BTreeMap<_, _> = items.iter().map(|item| (item.slot, item)).collect();
    ensure!(bags.len() == items.len(), "duplicate inventory slot");
    ensure!(
        items
            .iter()
            .all(|item| item.slot.parent().is_none_or(|(bag, index)| bags
                .get(&bag)
                // How much a bag that did not read holds is not known.
                .is_some_and(|bag| bag.is_unreadable() || index < bag.bag_slots))),
        "item outside container capacity"
    );
    Ok(items)
}

/// What an item record says about the item itself, as a linked item's
/// inspection answers with it.
pub(crate) fn details(body: &[u8]) -> Result<ItemDetails> {
    ensure!(body.len() == RECORD, "invalid EQMac item length");
    definition(&Record(body))
}

/// A merchant's list as TAKP sends it (`ENCODE(OP_ShopInventoryPacket)`): a
/// count, then each item's class and record, compressed, as the full
/// inventory comes but with the class itself for a tag. `MacItem` fills a
/// listed record's slot with the item's place on the list, and its price
/// with the price before the merchant's rate
/// (`Client::BulkSendMerchantInventory`). Each comes as the item, placed at
/// its place on the list, its place and its price.
///
/// # Errors
/// Rejects malformed records and compression, more than 80 items, records
/// tagged for another class, and negative places or prices.
pub(crate) fn merchant_stock(
    body: &[u8],
    rules: ItemRules,
) -> Result<Vec<(InventoryItem, u32, u32)>> {
    ensure!(body.len() > 2, "truncated EQMac merchant list");
    let data = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(
        read::rest(body, 2)?,
        MERCHANT_ITEMS * TAGGED,
    )
    .map_err(|_| anyhow!("invalid or oversized EQMac merchant list"))?;
    let (records, rest) = data.as_chunks::<TAGGED>();
    ensure!(rest.is_empty(), "partial EQMac merchant record");
    records
        .iter()
        .map(|tagged| {
            let record = Record(&tagged[2..]);
            ensure!(
                i16::from_le_bytes([tagged[0], tagged[1]]) == record.short(178)?,
                "EQMac merchant record tagged for another class"
            );
            let place =
                u32::try_from(record.short(184)?).context("negative EQMac merchant place")?;
            let price =
                u32::try_from(record.signed_word(192)?).context("negative EQMac merchant price")?;
            let item = item_at_for(&record, InventorySlot(i32::try_from(place)?), rules)?;
            Ok((item, place, price))
        })
        .collect()
}

/// An item record the other player put in a trade, placed by the slot it
/// names at +0xb8 (TAKP program read N4): one of their eight trade slots,
/// as `place` finds it, at the official client's number for that place;
/// None for anything else, such as their bag's contents. One that doesn't
/// read is unreadable there.
///
/// # Errors
/// Rejects a short record.
pub(crate) fn trade_view(
    record: &[u8],
    place: impl Fn(i16) -> Option<u8>,
) -> Result<Option<(u8, InventoryItem)>> {
    ensure!(record.len() == RECORD, "invalid EQMac item length");
    let record = Record(record);
    let Some(index) = place(record.short(184)?) else {
        return Ok(None);
    };
    let slot = InventorySlot(crate::exchange::THEIR_FIRST_SLOT + i32::from(index));
    Ok(Some((index, record.placed(slot, item_at(&record, slot)))))
}

/// One item record, as a packet of its own carries it.
fn single(body: &[u8], rules: ItemRules) -> Result<InventoryItem> {
    ensure!(body.len() == RECORD, "invalid EQMac item length");
    item(&Record(body), rules)
}

/// An item record as an item in the slot it names, unreadable when only the
/// slot reads: every record is the same size, so nothing in one touches the
/// next.
fn item(record: &Record<'_>, rules: ItemRules) -> Result<InventoryItem> {
    let slot = record.slot()?;
    Ok(record.placed(slot, item_at_for(record, slot, rules)))
}

/// An item record as an item at `slot`.
fn item_at(record: &Record<'_>, slot: InventorySlot) -> Result<InventoryItem> {
    super::eqmac_record_at(record.0, slot, ItemRules::Takp)
}

/// Reads one shared item record under the server's rules at the caller's
/// slot. View decoders own their slot interpretation; reading a record does
/// not place an item in the player's inventory or acknowledge its delivery.
///
/// # Errors
/// Rejects a record that is not exactly 360 bytes or has malformed fields.
pub(crate) fn record_at(
    body: &[u8],
    slot: InventorySlot,
    rules: ItemRules,
) -> Result<InventoryItem> {
    ensure!(body.len() == RECORD, "invalid EQMac item length");
    item_at_for(&Record(body), slot, rules)
}

/// Reads the common layout using the selected server's stack semantics.
fn item_at_for(
    record: &Record<'_>,
    slot: InventorySlot,
    rules: ItemRules,
) -> Result<InventoryItem> {
    let class = record.class()?;
    let details = definition(record)?;
    let common = class == Class::Common;
    let container = class == Class::Container;
    let item_type = if common { record.byte(253)? } else { 0 };
    let maximum_charges = if common {
        i32::from(record.signed_byte(246)?)
    } else {
        0
    };
    let stack_capacity = common && maximum_charges > 0 && STACKING_TYPES.contains(&item_type);
    let stackable = match rules {
        ItemRules::Takp => stack_capacity,
        ItemRules::Quarm if common => record.byte(276)? == 1,
        ItemRules::Quarm => false,
    };
    // A stack's quantity where anything else keeps its charges (-1 for
    // unlimited).
    let charges = i32::from(record.signed_byte(278)?);
    let bag_slots = if container { record.byte(269)? } else { 0 };
    ensure!(bag_slots <= 10, "too many bag slots");
    let effect = Effect::of(record)?;
    let click = match effect.spell(&[1, 3, 4, 5]) {
        Some(spell_id) => Some(ClickEffect {
            spell_id: u32::from(spell_id),
            kind: ClickKind::of(u8::try_from(effect.kind)?),
            // TAKP sends one level for an effect, its Level, or its Level2
            // where that is zero, so the level a click needs is not known.
            required_level: 0,
            effect_level: effect.level,
            cast_time_ms: u32::try_from(record.signed_word(292)?)
                .context("invalid EQMac cast time")?,
            // `MacItem` leaves the recast time out.
            recast_delay_seconds: 0,
            recast_type: 0,
        }),
        None => None,
    };
    Ok(InventoryItem {
        activation: ItemActivation {
            maximum_charges,
            effect: click,
            recast_timestamp: 0,
        },
        scroll_spell: effect.spell(&[7]).map(u32::from),
        book: crate::books::Book::from_eqmac_item(
            record.short(178)?,
            record.byte(228)?,
            &record.text(231, 30)?,
        ),
        rules: ItemPlacement {
            unreadable: None,
            titanium_item_class: None,
            titanium_link_hash: None,
            titanium_light: None,
            titanium_worn: None,
            titanium_weapon: None,
            ground_drop_serial: None,
            no_drop: false,
            attuneable: false,
            eqmac: if common {
                Some(EqMacItemRules {
                    stack_flag: EqMacStackFlag::of(record.byte(276)?),
                    gm_flag: record.signed_byte(247)?,
                })
            } else {
                None
            },
            stack_size: if stack_capacity { STACK } else { 1 },
            size: record.byte(177)?,
            bag_size: if container { record.byte(271)? } else { 0 },
            bag_type: if container { record.byte(268)? } else { 0 },
            bag_weight_reduction: if container { record.byte(272)? } else { 0 },
            item_type,
            potion_belt: false,
            deity_mask: record.word(348)?,
        },
        slot,
        details,
        stack_count: if stackable {
            Some(u32::try_from(charges).context("invalid EQMac stack quantity")?)
        } else {
            None
        },
        charges: if stackable { 0 } else { charges },
        bag_slots,
        augments: Default::default(),
    })
}

/// What an item record says about the item itself, for inspection and for
/// what it adds when worn. Only common items carry statistics and class
/// and race restrictions: bags and books restrict no class or race.
fn definition(record: &Record<'_>) -> Result<ItemDetails> {
    let middle = Middle {
        record,
        common: record.class()? == Class::Common,
    };
    let id = u32::try_from(record.short(180)?)
        .ok()
        .filter(|id| *id != 0)
        .context("missing EQMac item ID")?;
    let name = record.text(0, 64)?;
    ensure!(!name.is_empty(), "missing EQMac item name");
    let lore = record.text(64, 80)?;
    let effect = Effect::of(record)?;
    Ok(ItemDetails {
        base_held_model: None,
        equipment: Some(EquipmentRules {
            required_level: u32::try_from(record.short(352)?)
                .context("invalid EQMac required level")?,
            recommended_level: u32::from(record.byte(324)?),
            // TAKP applies worn effects for common items alone
            // (`Client::AddItemBonuses`).
            worn: effect
                .spell(&[2])
                .filter(|_| middle.common)
                .map(|spell_id| WornEffect {
                    spell_id: u32::from(spell_id),
                    effect_type: 2,
                    level: u32::from(effect.level),
                    level2: u32::from(effect.level),
                }),
        }),
        bonuses: Some(ItemBonuses {
            strength: middle.signed(228)?,
            stamina: middle.signed(229)?,
            fire_resistance: None,
            cold_resistance: None,
            disease_resistance: None,
            poison_resistance: None,
            magic_resistance: None,
            armor_class: None,
            avoidance: None,
            attack: None,
            skill_modifier: None,
            agility: middle.signed(233)?,
            dexterity: middle.signed(231)?,
            charisma: middle.signed(230)?,
            intelligence: middle.signed(232)?,
            wisdom: middle.signed(234)?,
            hit_points: middle.short(240)?,
            mana: middle.short(242)?,
            // `EQMac` has no endurance.
            endurance: 0,
        }),
        id,
        name,
        flags: flags(&middle, &lore)?,
        lore,
        weight_tenths: u32::from(record.byte(174)?),
        slots: record.word(188)?,
        classes: if middle.common {
            record.word(268)?
        } else {
            u32::MAX
        },
        races: if middle.common {
            record.word(272)?
        } else {
            u32::MAX
        },
        stats: statistics(&middle, &effect)?,
        price: Some(u32::try_from(record.signed_word(192)?).context("invalid EQMac item price")?),
        icon: Some(u32::from(record.unsigned_short(182)?)),
    })
}

/// The item's flags, in Titanium's order.
fn flags(middle: &Middle<'_, '_>, lore: &str) -> Result<Vec<String>, Short> {
    let record = middle.record;
    Ok([
        (record.byte(175)? == 0, "NO RENT"),
        (record.byte(176)? == 0, "NO DROP"),
        (middle.common && record.byte(254)? != 0, "MAGIC"),
        (lore.starts_with('*'), "LORE"),
    ]
    .into_iter()
    .filter(|(set, _)| *set)
    .map(|(_, flag)| flag.to_owned())
    .collect())
}

/// The item's statistics that are not zero, labelled and ordered as
/// Titanium's are.
fn statistics(middle: &Middle<'_, '_>, effect: &Effect) -> Result<Vec<ItemStat>, Short> {
    let record = middle.record;
    let spell = |kinds: &[i8]| effect.spell(kinds).map_or(0, i32::from);
    Ok([
        ("Cold", middle.signed(237)?),
        ("Disease", middle.signed(238)?),
        ("Poison", middle.signed(239)?),
        ("Magic resist", middle.signed(235)?),
        ("Fire", middle.signed(236)?),
        ("STR", middle.signed(228)?),
        ("STA", middle.signed(229)?),
        ("AGI", middle.signed(233)?),
        ("DEX", middle.signed(231)?),
        ("CHA", middle.signed(230)?),
        ("INT", middle.signed(232)?),
        ("WIS", middle.signed(234)?),
        ("HP", middle.short(240)?),
        ("Mana", middle.short(242)?),
        ("AC", middle.short(244)?),
        ("Required level", i32::from(record.short(352)?)),
        ("Delay", middle.unsigned(249)?),
        ("Recommended level", i32::from(record.byte(324)?)),
        ("Range", middle.unsigned(252)?),
        ("Damage", middle.unsigned(250)?),
        ("Click spell", spell(&[1, 3, 4, 5])),
        ("Proc spell", spell(&[0])),
        ("Worn spell", spell(&[2])),
        ("Focus spell", i32::from(record.short(358)?).max(0)),
        ("Scroll spell", spell(&[7])),
    ]
    .into_iter()
    .filter(|(_, value)| *value != 0)
    .map(|(label, value)| ItemStat {
        label: label.into(),
        value,
    })
    .collect())
}

/// The middle of a record, which holds a common item's statistics and
/// restrictions; a bag's or a book's holds their own fields there, read as
/// none of those.
struct Middle<'r, 'a> {
    record: &'r Record<'a>,
    common: bool,
}

impl Middle<'_, '_> {
    fn signed(&self, at: usize) -> Result<i32, Short> {
        Ok(if self.common {
            i32::from(self.record.signed_byte(at)?)
        } else {
            0
        })
    }
    fn unsigned(&self, at: usize) -> Result<i32, Short> {
        Ok(if self.common {
            i32::from(self.record.byte(at)?)
        } else {
            0
        })
    }
    fn short(&self, at: usize) -> Result<i32, Short> {
        Ok(if self.common {
            i32::from(self.record.short(at)?)
        } else {
            0
        })
    }
}

/// An item's class, which decides what the middle of its record holds:
/// statistics, a bag's capacity, or a book's text name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Class {
    Common,
    Container,
    Book,
}

impl Class {
    /// The packet an item of this class comes as, which also tags its
    /// record in the full inventory.
    const fn opcode(self) -> u16 {
        match self {
            Self::Common => ITEM_OPCODE,
            Self::Container => CONTAINER_OPCODE,
            Self::Book => BOOK_OPCODE,
        }
    }
}

/// The one spell effect a record carries. `MacItem` sends an item's click
/// effect, else its scroll's, its proc's or its worn one, with the type
/// that says which; the copy past the record's middle holds it for every
/// class.
struct Effect {
    /// The spell, zero for none.
    spell: u16,
    /// The effect's type: 0 a proc, 1, 3, 4 and 5 clicks, 2 worn, 7 a
    /// scroll's.
    kind: i8,
    /// The effect's level.
    level: u8,
}

impl Effect {
    fn of(record: &Record<'_>) -> Result<Self, Short> {
        Ok(Self {
            spell: record.unsigned_short(280)?,
            kind: record.signed_byte(279)?,
            level: record.byte(277)?,
        })
    }

    /// The spell, when the effect is one of these types.
    fn spell(&self, kinds: &[i8]) -> Option<u16> {
        (self.spell != 0 && kinds.contains(&self.kind)).then_some(self.spell)
    }
}

/// One item record, read at `Item_Struct`'s offsets.
struct Record<'a>(&'a [u8]);

impl Record<'_> {
    fn byte(&self, at: usize) -> Result<u8, Short> {
        read::byte(self.0, at)
    }
    fn signed_byte(&self, at: usize) -> Result<i8, Short> {
        Ok(i8::from_le_bytes([read::byte(self.0, at)?]))
    }
    fn short(&self, at: usize) -> Result<i16, Short> {
        read::signed_half(self.0, at)
    }
    fn unsigned_short(&self, at: usize) -> Result<u16, Short> {
        read::half(self.0, at)
    }
    fn word(&self, at: usize) -> Result<u32, Short> {
        read::word(self.0, at)
    }
    fn signed_word(&self, at: usize) -> Result<i32, Short> {
        read::signed_word(self.0, at)
    }
    /// A text field, up to its first NUL.
    fn text(&self, at: usize, length: usize) -> Result<String, Short> {
        read::text(self.0, at, length)
    }
    /// The slot the record names.
    fn slot(&self) -> Result<InventorySlot> {
        InventorySlot::from_eqmac(i32::from(self.short(184)?))
            .context("unknown EQMac inventory slot")
    }
    /// The item read from this record for `slot`, or an unreadable one there
    /// with what the record still says: its name, picture and weight.
    fn placed(&self, slot: InventorySlot, read: Result<InventoryItem>) -> InventoryItem {
        read.unwrap_or_else(|error| {
            let mut item = InventoryItem::unreadable(slot, &error.to_string());
            if let Ok(id) = self.unsigned_short(180) {
                item.details.id = u32::from(id);
            }
            if let Ok(name) = self.text(0, 64) {
                if !name.is_empty() {
                    item.details.name = name;
                }
            }
            item.details.icon = self.unsigned_short(182).ok().map(u32::from);
            if let Ok(weight) = self.byte(174) {
                item.set_unreadable_weight(u32::from(weight));
            }
            item
        })
    }
    fn class(&self) -> Result<Class> {
        Ok(match self.short(178)? {
            0 => Class::Common,
            1 => Class::Container,
            2 => Class::Book,
            other => bail!("unknown EQMac item class {other}"),
        })
    }
}

mod hit_points;
pub use hit_points::{takp_item_hit_points, ItemHitPointCount, UnsettledItem, Wearer};

#[cfg(test)]
mod tests;
