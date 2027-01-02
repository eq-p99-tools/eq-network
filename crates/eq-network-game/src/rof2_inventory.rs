//! What `RoF2` says of the player's items: the whole inventory at zone entry
//! (`OP_CharInventory`) and one item with what it holds (`OP_ItemPacket`),
//! inferred from `EQEmu`'s `SerializeItem` and the structs in
//! `common/patches/rof2_structs.h`.
//!
//! `RoF2` sends an item as a packed record, not as Titanium's text: a fixed
//! header, then in a fixed order strings and fixed structs, and last the
//! contents of a bag or the augments of a common item, each behind its place
//! number. The walk below reads each part in that order, so a record's end is
//! known without trusting any length it does not carry.
//!
//! An item's own place is the header's kind, slot and place in a bag
//! ([`InventorySlot::from_rof2`] turns it into the one vocabulary). What the
//! vocabulary has no address for (the power source, the ninth and tenth
//! pack, the bank beyond its sixteenth place) is counted and told, not
//! guessed at. A record's contents keep the place number written before
//! them; their own headers name only where the bag begins.
use crate::inventory::{
    ClickEffect, ClickKind, InventoryItem, InventorySlot, InventoryUpdate, ItemActivation,
    ItemPlacement, AUGMENT_SOCKETS,
};
use crate::items::{ItemDetails, ItemStat};
use crate::read::{byte, half, signed_half, signed_word, span, word};
use anyhow::{bail, ensure, Context, Result};
use std::collections::BTreeSet;

#[cfg(test)]
mod tests;

/// `OP_CharInventory` (`utils/patches/patch_RoF2.conf`; inferred).
pub const CHAR_INVENTORY_OPCODE: u16 = 0x5ca6;
/// `OP_ItemPacket` (`utils/patches/patch_RoF2.conf`; inferred).
pub const ITEM_PACKET_OPCODE: u16 = 0x368e;

/// `OP_MoveItem`, both ways (`utils/patches/patch_RoF2.conf`; inferred).
pub const MOVE_ITEM_OPCODE: u16 = 0x32ee;
/// `OP_DeleteItem` (`utils/patches/patch_RoF2.conf`; inferred).
pub const DELETE_ITEM_OPCODE: u16 = 0x18ad;
/// `OP_DeleteCharge` (`utils/patches/patch_RoF2.conf`; inferred).
pub const DELETE_CHARGE_OPCODE: u16 = 0x01b8;

/// The largest packet read, as a guard against a body that lies about its
/// count.
const MAX_BYTES: usize = 4 << 20;
/// The most items read from one packet, contents included.
const MAX_ITEMS: usize = 2048;
/// How deep contents nest: an item, what a bag holds, an augment in that.
const MAX_DEPTH: u8 = 2;

/// The header every item begins with (`ItemSerializationHeader`).
const HEADER: usize = 77;
/// What an evolving item adds after the header (`EvolvingItem_Struct`).
const EVOLVING: usize = 25;
/// What follows the ornament strings (`ItemSerializationHeaderFinish`).
const FINISH: usize = 26;
/// The item's definition (`ItemBodyStruct`).
const BODY: usize = 255;
/// Bag and book data and the augment sockets (`ItemSecondaryBodyStruct`).
const SECONDARY: usize = 74;
/// Stacking and the potion belt (`ItemTertiaryBodyStruct`).
const TERTIARY: usize = 76;
/// Each of the six effect structs.
const EFFECT: usize = 30;
/// The last struct (`ItemQuaternaryBodyStruct`).
const QUATERNARY: usize = 171;

/// What one packet says, and how many of its items have no address in the
/// vocabulary.
#[derive(Debug, PartialEq)]
pub struct Items {
    /// The update the packet makes.
    pub update: InventoryUpdate,
    /// Items, with what they hold, left out for want of an address.
    pub skipped: usize,
}

/// An `InventorySlot_Struct`: the kind, an unread half, the slot, the place
/// in a bag, the augment socket and an unread half (`rof2_structs.h`).
const PLACE: usize = 12;

/// One place as `RoF2` writes it; the augment socket is left at none.
fn write_place(place: Option<(i16, i16, i16)>) -> [u8; PLACE] {
    let (kind, slot, within) = place.unwrap_or((-1, -1, -1));
    let mut out = [0; PLACE];
    let halves = [kind, 0, slot, within, -1, 0].map(i16::to_le_bytes);
    for (target, half) in out.chunks_mut(2).zip(halves) {
        target.copy_from_slice(&half);
    }
    out
}

/// `OP_MoveItem` for a move already planned: both places in `RoF2`'s
/// numbers, then how many of a stack go, zero for a whole item
/// (`MoveItem_Struct`, `rof2_structs.h`; inferred).
///
/// # Errors
/// Rejects a slot `RoF2` has no place for.
pub fn move_item(
    from: InventorySlot,
    to: InventorySlot,
    quantity: crate::inventory::MoveQuantity,
) -> Result<crate::command::EncodedCommand> {
    let place = |slot: InventorySlot| slot.to_rof2().context("no RoF2 inventory place");
    let count = match quantity {
        crate::inventory::MoveQuantity::Whole => 0,
        crate::inventory::MoveQuantity::Count(count) => count.get(),
    };
    let mut body = write_place(Some(place(from)?)).to_vec();
    body.extend(write_place(Some(place(to)?)));
    body.extend(count.to_le_bytes());
    Ok(crate::command::EncodedCommand {
        opcode: MOVE_ITEM_OPCODE,
        body,
    })
}

/// What the server says of a move or a deletion: both places and a count,
/// read as Titanium's three mutation packets are (`Client::SwapItem`,
/// `Client::DeleteItemInInventory`). A destination of kind -1 is the
/// invalid one. None for another opcode.
///
/// # Errors
/// Rejects a body that is not 28 bytes.
pub fn mutation(opcode: u16, body: &[u8]) -> Result<Option<InventoryUpdate>> {
    if !matches!(
        opcode,
        MOVE_ITEM_OPCODE | DELETE_ITEM_OPCODE | DELETE_CHARGE_OPCODE
    ) {
        return Ok(None);
    }
    ensure!(
        body.len() == 2 * PLACE + 4,
        "invalid inventory mutation length"
    );
    let place = |at: usize| -> Result<Option<InventorySlot>> {
        Ok(InventorySlot::from_rof2(
            signed_half(body, at)?,
            signed_half(body, at + 4)?,
            signed_half(body, at + 6)?,
        ))
    };
    let from = place(0)?;
    let invalid = signed_half(body, PLACE)? == -1;
    let quantity = word(body, 2 * PLACE)?;
    // A place the vocabulary has no address for cannot be updated in
    // place, so the whole inventory is asked for again.
    let Some(from) = from else {
        return Ok(Some(InventoryUpdate::Invalidated));
    };
    Ok(Some(match (opcode, invalid) {
        (MOVE_ITEM_OPCODE, true) if matches!(quantity, 0 | u32::MAX) => {
            InventoryUpdate::Remove(from)
        }
        (DELETE_ITEM_OPCODE | DELETE_CHARGE_OPCODE, true) if quantity == u32::MAX => {
            InventoryUpdate::Consume {
                slot: from,
                charge: opcode == DELETE_CHARGE_OPCODE,
            }
        }
        (_, true) => InventoryUpdate::Unknown(from),
        (_, false) => InventoryUpdate::Invalidated,
    }))
}

/// What an inventory packet says; None for an opcode, or an item packet of
/// a kind, that is not the player's own items.
///
/// # Errors
/// Rejects a packet that is too large, truncated, or names one place twice.
pub fn read(opcode: u16, body: &[u8]) -> Result<Option<Items>> {
    ensure!(body.len() <= MAX_BYTES, "inventory packet too large");
    match opcode {
        CHAR_INVENTORY_OPCODE => snapshot(body).map(Some),
        ITEM_PACKET_OPCODE => item_packet(body),
        _ => Ok(None),
    }
}

/// `OP_CharInventory`: a count, then that many items back to back.
fn snapshot(body: &[u8]) -> Result<Items> {
    let count = usize::try_from(word(body, 0)?)?;
    ensure!(count <= MAX_ITEMS, "too many inventory items");
    let mut reader = Walk::new(body, 4);
    let mut placed = Placed::default();
    for _ in 0..count {
        placed.root(reader.item(0)?)?;
    }
    placed.finish(InventoryUpdate::Snapshot)
}

/// `OP_ItemPacket`: a kind, then one item with what it holds. Only the
/// kinds that put an item in the player's own places, or the world
/// container's, are read here.
fn item_packet(body: &[u8]) -> Result<Option<Items>> {
    // `ItemPacketCharInventory`, `ItemPacketTrade`, `ItemPacketLimbo` and
    // `ItemPacketWorldContainer` (`common/eq_packet_structs.h`).
    let kind = word(body, 0)?;
    if !matches!(kind, 0x67 | 0x69 | 0x6a | 0x6b) {
        return Ok(None);
    }
    let mut placed = Placed::default();
    placed.root(Walk::new(body, 4).item(0)?)?;
    let root = placed.items.first().map(|item| item.slot);
    if kind == 0x67 && !root.is_some_and(InventorySlot::is_held) {
        return Ok(None);
    }
    // The cursor holds what the server summons, and what it holds with it.
    if kind == 0x6a {
        ensure!(
            root == Some(InventorySlot::CURSOR),
            "summoned item is not on the cursor"
        );
        return placed.finish(InventoryUpdate::Cursor).map(Some);
    }
    placed.finish(InventoryUpdate::Set).map(Some)
}

/// The slot type `RoF2` gives a corpse's items (`typeCorpse`,
/// `common/patches/rof2_limits.h`; inferred).
const CORPSE_TYPE: i16 = 11;
/// A corpse's first and last main slot on the `RoF2` wire, which the server's
/// own numbers pass through unchanged (`ServerToRoF2CorpseMainSlot`; inferred).
pub const CORPSE_SLOTS: std::ops::RangeInclusive<u16> = 23..=56;

/// `OP_ItemPacket` of kind `ItemPacketLoot`: one item on a corpse, with the
/// slot it sits in there. None for another opcode or kind. What the item
/// holds is not read: a loot window lists each place on its own.
///
/// # Errors
/// Rejects a truncated item, or one that does not sit in a corpse's slots.
pub fn corpse_item(opcode: u16, body: &[u8]) -> Result<Option<(u16, InventoryItem)>> {
    if opcode != ITEM_PACKET_OPCODE || word(body, 0)? != 0x66 {
        return Ok(None);
    }
    ensure!(body.len() <= MAX_BYTES, "inventory packet too large");
    let record = Walk::new(body, 4).item(0)?;
    let (kind, slot, _) = record.place;
    let slot = u16::try_from(slot)
        .ok()
        .filter(|slot| CORPSE_SLOTS.contains(slot));
    let (CORPSE_TYPE, Some(slot)) = (kind, slot) else {
        bail!("loot item is not in a corpse slot");
    };
    let mut item = record.item;
    item.slot = InventorySlot(i32::from(slot));
    item.augments = record.augments;
    Ok(Some((slot, item)))
}

/// `RoF2`'s `ItemPacketMerchant` kind of `OP_ItemPacket`.
const MERCHANT_KIND: u32 = 0x64;
/// The kind of place a merchant's stock is addressed by (`typeMerchant`).
const MERCHANT_TYPE: u8 = 9;

/// `OP_ItemPacket` of kind `ItemPacketMerchant`: one item in a merchant's
/// stock, with the list slot, the unit price and the units left that its
/// header names (`SerializeItem`). None for another opcode or kind. A count
/// that reads negative is the server's unlimited, which is left as zero as
/// Titanium's reader leaves it.
///
/// # Errors
/// Rejects a truncated item, or one whose header is not a merchant's.
pub fn merchant_item(opcode: u16, body: &[u8]) -> Result<Option<crate::merchant::MerchantItem>> {
    if opcode != ITEM_PACKET_OPCODE || word(body, 0)? != MERCHANT_KIND {
        return Ok(None);
    }
    ensure!(body.len() <= MAX_BYTES, "inventory packet too large");
    let header = body.get(4..).context("truncated merchant item")?;
    ensure!(
        byte(header, 25)? == MERCHANT_TYPE,
        "merchant item is not in a merchant's list"
    );
    let slot = u32::from(half(header, 26)?);
    let price = word(header, 32)?;
    let count = i32::from_le_bytes(word(header, 36)?.to_le_bytes());
    let record = Walk::new(body, 4).item(0)?;
    let mut item = record.item;
    item.slot = InventorySlot(0);
    item.augments = record.augments;
    Ok(Some(crate::merchant::MerchantItem {
        slot,
        price,
        quantity: u32::try_from(count.max(0))?,
        item,
    }))
}

/// The items read so far, in their places.
#[derive(Default)]
struct Placed {
    items: Vec<InventoryItem>,
    skipped: usize,
}

impl Placed {
    /// Puts a root record in the place its header names.
    fn root(&mut self, record: Record) -> Result<()> {
        let (kind, slot, place) = record.place;
        if let Some(slot) = InventorySlot::from_rof2(kind, slot, place) {
            self.place(record, slot)
        } else {
            self.skipped += record.count();
            Ok(())
        }
    }

    /// Adds a record at `slot`, then a bag's contents at theirs.
    fn place(&mut self, record: Record, slot: InventorySlot) -> Result<()> {
        ensure!(self.items.len() < MAX_ITEMS, "too many inventory items");
        let mut item = record.item;
        item.slot = slot;
        item.augments = record.augments;
        self.items.push(item);
        for (index, child) in record.contents {
            match u8::try_from(index).ok().and_then(|index| slot.child(index)) {
                Some(slot) => self.place(child, slot)?,
                None => self.skipped += child.count(),
            }
        }
        Ok(())
    }

    /// The update, once no place is held twice.
    fn finish(self, update: fn(Vec<InventoryItem>) -> InventoryUpdate) -> Result<Items> {
        let mut slots = BTreeSet::new();
        ensure!(
            self.items.iter().all(|item| slots.insert(item.slot)),
            "duplicate inventory slot"
        );
        Ok(Items {
            update: update(self.items),
            skipped: self.skipped,
        })
    }
}

/// One item as the packet wrote it.
struct Record {
    /// The header's kind, slot and place in a bag.
    place: (i16, i16, i16),
    item: InventoryItem,
    /// A common item's augments by socket.
    augments: [Option<u32>; AUGMENT_SOCKETS],
    /// A bag's contents behind their place numbers.
    contents: Vec<(u32, Record)>,
}

impl Record {
    /// This item and everything it holds.
    fn count(&self) -> usize {
        1 + self
            .contents
            .iter()
            .map(|(_, record)| record.count())
            .sum::<usize>()
    }
}

/// A position in a packet.
struct Walk<'a> {
    body: &'a [u8],
    at: usize,
}

impl<'a> Walk<'a> {
    const fn new(body: &'a [u8], at: usize) -> Self {
        Self { body, at }
    }

    /// The next `width` bytes.
    fn take(&mut self, width: usize) -> Result<&'a [u8]> {
        let bytes = span(self.body, self.at, width)?;
        self.at += width;
        Ok(bytes)
    }

    /// The next text, up to its NUL.
    fn text(&mut self) -> Result<&'a [u8]> {
        let rest = self.body.get(self.at..).context("truncated item")?;
        let end = rest
            .iter()
            .position(|byte| *byte == 0)
            .context("unterminated item text")?;
        self.at += end + 1;
        rest.get(..end).context("truncated item")
    }

    /// One item and, behind it, what it holds.
    fn item(&mut self, depth: u8) -> Result<Record> {
        ensure!(depth <= MAX_DEPTH, "inventory nesting limit exceeded");
        let header = self.take(HEADER)?;
        let evolving = byte(header, 76)? > 0;
        if evolving {
            self.take(EVOLVING)?;
        }
        // The two ornament strings, for the main hand and the off hand.
        self.text()?;
        self.text()?;
        let class = byte(self.take(FINISH)?, 25)?;
        // The name is left out, with its NUL, where it is empty.
        let name = if self.body.get(self.at) == Some(&0) {
            &[][..]
        } else {
            self.text()?
        };
        let lore = self.text()?;
        let model = self.text()?;
        self.take(1)?;
        let body = self.take(BODY)?;
        self.text()?;
        let secondary = self.take(SECONDARY)?;
        self.text()?;
        let tertiary = self.take(TERTIARY)?;
        let effects = self.effects()?;
        self.take(QUATERNARY)?;
        let facts = Facts {
            header,
            body,
            secondary,
            tertiary,
            effects,
        };
        let mut record = facts.record(name, lore, model)?;
        let count = usize::try_from(word(self.take(4)?, 0)?)?;
        ensure!(count <= 10, "too many item contents");
        for _ in 0..count {
            let index = word(self.take(4)?, 0)?;
            record.contents.push((index, self.item(depth + 1)?));
        }
        if class == 0 {
            record.take_augments()?;
        }
        Ok(record)
    }

    /// The click, proc, worn, focus, scroll and bard effects: each a fixed
    /// struct, a name and a word.
    fn effects(&mut self) -> Result<[&'a [u8]; 6]> {
        let mut effects = [&[][..]; 6];
        for effect in &mut effects {
            *effect = self.take(EFFECT)?;
            self.text()?;
            self.take(4)?;
        }
        Ok(effects)
    }
}

impl Record {
    /// A common item's contents are its augments: the id of each by socket.
    fn take_augments(&mut self) -> Result<()> {
        for (index, augment) in self.contents.drain(..) {
            ensure!(augment.contents.is_empty(), "augment with children");
            let socket = usize::try_from(index)?;
            // `RoF2` has a sixth socket; the vocabulary has five.
            if socket == AUGMENT_SOCKETS {
                continue;
            }
            *self
                .augments
                .get_mut(socket)
                .context("augment outside its sockets")? = Some(augment.item.details.id);
        }
        Ok(())
    }
}

/// The fixed parts of one item, read in order and not yet interpreted.
struct Facts<'a> {
    header: &'a [u8],
    body: &'a [u8],
    secondary: &'a [u8],
    tertiary: &'a [u8],
    effects: [&'a [u8]; 6],
}

impl Facts<'_> {
    /// The item these parts make, with no place of its own yet.
    fn record(&self, name: &[u8], lore: &[u8], model: &[u8]) -> Result<Record> {
        let (header, body) = (self.header, self.body);
        let place = (
            i16::from(byte(header, 25)?),
            signed_half(header, 26)?,
            signed_half(header, 28)?,
        );
        let stack = word(self.tertiary, 50)?;
        let bag_slots = byte(self.secondary, 33)?;
        ensure!(bag_slots <= 10, "too many bag slots");
        let item = InventoryItem {
            activation: self.activation()?,
            scroll_spell: effect_id(self.effects[4])?,
            book: None,
            rules: ItemPlacement {
                no_drop: byte(body, 9)? == 0 || word(header, 60)? != 0,
                attuneable: byte(body, 10)? > 0,
                stack_size: stack,
                size: byte(body, 11)?,
                bag_size: byte(self.secondary, 34)?,
                bag_type: byte(self.secondary, 32)?,
                bag_weight_reduction: byte(self.secondary, 35)?,
                item_type: byte(body, 158)?,
                potion_belt: byte(self.tertiary, 45)? != 0,
                deity_mask: word(body, 80)?,
                ..ItemPlacement::default()
            },
            slot: InventorySlot(0),
            details: self.details(name, lore, model)?,
            stack_count: (stack > 0).then(|| word(header, 17)).transpose()?,
            charges: signed_word(header, 56)?,
            bag_slots,
            augments: [None; AUGMENT_SOCKETS],
        };
        Ok(Record {
            place,
            item,
            augments: [None; AUGMENT_SOCKETS],
            contents: Vec::new(),
        })
    }

    /// The click effect and the instance's last use.
    fn activation(&self) -> Result<ItemActivation> {
        let click = self.effects[0];
        let effect = effect_id(click)?
            .map(|spell_id| -> Result<ClickEffect> {
                Ok(ClickEffect {
                    spell_id,
                    kind: ClickKind::of(u8::try_from(word(click, 5)?)?),
                    required_level: byte(click, 4)?,
                    effect_level: byte(click, 9)?,
                    cast_time_ms: u32::try_from(signed_word(click, 14)?).unwrap_or(0),
                    recast_delay_seconds: word(click, 18)?,
                    recast_type: word(click, 22)?,
                })
            })
            .transpose()?;
        Ok(ItemActivation {
            maximum_charges: signed_word(click, 10)?,
            effect,
            recast_timestamp: word(self.header, 52)?,
        })
    }

    /// What the definition says of the item.
    fn details(&self, name: &[u8], lore: &[u8], model: &[u8]) -> Result<ItemDetails> {
        let body = self.body;
        let id = word(body, 0)?;
        let name = String::from_utf8_lossy(name).into_owned();
        let lore = String::from_utf8_lossy(lore).into_owned();
        ensure!(id != 0 && !name.is_empty(), "missing item identity");
        let mut flags = Vec::new();
        for (set, label) in [
            (byte(body, 8)? == 0, "NO RENT"),
            (byte(body, 9)? == 0, "NO DROP"),
            (byte(body, 116)? != 0, "MAGIC"),
            (lore.starts_with('*'), "LORE"),
        ] {
            if set {
                flags.push(label.to_owned());
            }
        }
        Ok(ItemDetails {
            base_held_model: crate::items::base_held_model(&String::from_utf8_lossy(model)),
            equipment: None,
            bonuses: None,
            id,
            name,
            lore,
            weight_tenths: u32::try_from(signed_word(body, 4)?).unwrap_or(0),
            slots: word(body, 12)?,
            classes: word(body, 72)?,
            races: word(body, 76)?,
            flags,
            stats: self.stats()?,
            price: Some(word(body, 16)?),
            icon: Some(word(body, 20)?),
        })
    }

    /// The nonzero statistics, in the order and under the names Titanium's
    /// definitions give them.
    fn stats(&self) -> Result<Vec<ItemStat>> {
        let body = self.body;
        let mut stats = Vec::new();
        let mut add = |label: &str, value: i32| {
            if value != 0 {
                stats.push(ItemStat {
                    label: label.to_owned(),
                    value,
                });
            }
        };
        let small = |at: usize| byte(body, at).map(|value| i32::from(value.cast_signed()));
        for (label, at) in [
            ("Cold", 31),
            ("Disease", 32),
            ("Poison", 33),
            ("Magic resist", 34),
            ("Fire", 35),
            ("STR", 37),
            ("STA", 38),
            ("AGI", 39),
            ("DEX", 40),
            ("CHA", 41),
            ("INT", 42),
            ("WIS", 43),
        ] {
            add(label, small(at)?);
        }
        for (label, at) in [("HP", 44), ("Mana", 48), ("AC", 56)] {
            add(label, signed_word(body, at)?);
        }
        for (label, at) in [("Required level", 121), ("Recommended level", 125)] {
            add(label, i32::try_from(word(body, at)?)?);
        }
        for (label, at) in [("Delay", 142), ("Range", 145)] {
            add(label, i32::from(byte(body, at)?));
        }
        add("Damage", i32::try_from(word(body, 146)?)?);
        for (label, effect) in [
            ("Click spell", 0),
            ("Proc spell", 1),
            ("Worn spell", 2),
            ("Focus spell", 3),
            ("Scroll spell", 4),
        ] {
            add(
                label,
                i32::try_from(
                    effect_id(self.effects.get(effect).copied().unwrap_or_default())?.unwrap_or(0),
                )?,
            );
        }
        Ok(stats)
    }
}

/// The spell an effect struct names; None for the sentinels that say none.
fn effect_id(effect: &[u8]) -> Result<Option<u32>> {
    let id = signed_word(effect, 0)?;
    Ok(match id {
        -1 | 0 | 0xffff => None,
        id => Some(u32::try_from(id).or_else(|_| bail!("effect spell out of range"))?),
    })
}
