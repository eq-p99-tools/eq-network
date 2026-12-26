//! Layout reference: `EQEmu`'s Titanium `SerializeItem` and `patch_Titanium.conf`.
use super::{InventoryItem, InventorySlot, InventoryUpdate, ItemPlacement};
use crate::read::{byte, rest, signed_word, word};
use anyhow::{bail, ensure, Context, Result};
use std::collections::BTreeSet;

const MAX_BYTES: usize = 1024 * 1024;
const MAX_ITEMS: usize = 1024;

/// Decodes inventory-bearing packets; merchant, loot and chat-link views are
/// excluded. An item that does not read is kept in its slot as unreadable
/// ([`InventoryItem::unreadable`]), and everything beside it is kept too.
///
/// # Errors
/// Rejects excessive sizes, a packet that ends inside an item, items that
/// name no slot and duplicate slots.
pub fn decode(opcode: u16, body: &[u8]) -> Result<Option<InventoryUpdate>> {
    match opcode {
        0x5394 => Ok(Some(InventoryUpdate::Snapshot(read_items(body, None)?))),
        0x3397 => {
            ensure!(body.len() >= 4, "truncated item packet");
            let kind = word(body, 0)?;
            if !matches!(kind, 0x67 | 0x69 | 0x6a | 0x6b) {
                return Ok(None);
            }
            let mut items = read_items(rest(body, 4)?, None)?;
            let root = items.first().context("empty item update")?.slot;
            if kind == 0x6b {
                // What an opened world container holds: Titanium numbers its
                // ten places 0 to 9 here, and 4000 to 4009 in moves.
                let index = root.0;
                ensure!((0..=9).contains(&index), "invalid world container place");
                items.truncate(1);
                for item in &mut items {
                    item.slot = InventorySlot(4000 + index);
                }
                return Ok(Some(InventoryUpdate::Set(items)));
            }
            // One root item and optional bag contents, not another bulk snapshot.
            ensure!(
                items
                    .iter()
                    .skip(1)
                    .all(|item| item.slot.parent().is_some_and(|(p, _)| p == root)),
                "multiple root items in item update"
            );
            if kind == 0x67 && !root.is_held() {
                return Ok(None);
            }
            if kind == 0x6a {
                ensure!(root == InventorySlot(30), "summoned item is not on cursor");
                return Ok(Some(InventoryUpdate::Cursor(items)));
            }
            Ok(Some(InventoryUpdate::Set(items)))
        }
        // `OP_ClearObject`: a nonzero flag clears the whole container;
        // zero clears the addressed place in the open container.
        0x21ed => {
            ensure!(body.len() == 8, "invalid world container clear length");
            if byte(body, 0)? != 0 {
                Ok(Some(InventoryUpdate::WorldEmptied))
            } else {
                let index = signed_word(body, 4)?;
                ensure!((0..=9).contains(&index), "invalid world container place");
                Ok(Some(InventoryUpdate::Remove(InventorySlot(4000 + index))))
            }
        }
        0x420f | 0x4d81 | 0x1c4a => {
            ensure!(body.len() == 12, "invalid inventory mutation length");
            let from = signed_word(body, 0)?;
            let to = word(body, 4)?;
            let quantity = word(body, 8)?;
            // MoveItem to the invalid destination removes the whole instance.
            // P99's scribe response uses zero; EQEmu also uses the all-ones sentinel.
            // Do not apply this interpretation to DeleteItem or DeleteCharge.
            if opcode == 0x420f && to == u32::MAX && matches!(quantity, 0 | u32::MAX) {
                Ok(Some(InventoryUpdate::Remove(InventorySlot(from))))
            } else if matches!(opcode, 0x4d81 | 0x1c4a) && to == u32::MAX && quantity == u32::MAX {
                Ok(Some(InventoryUpdate::Consume {
                    slot: InventorySlot(from),
                    charge: opcode == 0x1c4a,
                }))
            } else if to == u32::MAX {
                // DeleteItem/DeleteCharge have per-charge and resync variants.
                // What is left in the slot is not known: never guess a count.
                Ok(Some(InventoryUpdate::Unknown(InventorySlot(from))))
            } else {
                // Two slots, and any bag contents.
                Ok(Some(InventoryUpdate::Invalidated))
            }
        }
        _ => Ok(None),
    }
}

/// Parses one serialized item as if it lay in `location`, so that the bag
/// contents of a view outside the inventory (a trade partner's slot) get
/// addresses. A view holds nothing the player could keep using, so one that
/// does not read is refused whole.
pub(crate) fn parse_at(body: &[u8], location: InventorySlot) -> Result<Vec<InventoryItem>> {
    let items = read_items(body, Some(location))?;
    ensure!(
        items.first().is_some_and(|item| item.slot == location)
            && items
                .iter()
                .skip(1)
                .all(|item| item.slot.parent().is_some_and(|(bag, _)| bag == location)),
        "more than one item in a view"
    );
    readable(items)
}

/// Parses serialized Titanium items of a loot or merchant view, which is
/// refused whole when an item in it does not read.
pub(crate) fn parse(body: &[u8]) -> Result<Vec<InventoryItem>> {
    readable(read_items(body, None)?)
}

fn readable(items: Vec<InventoryItem>) -> Result<Vec<InventoryItem>> {
    for item in &items {
        if let Some(unreadable) = &item.rules.unreadable {
            bail!("{}", unreadable.reason);
        }
    }
    Ok(items)
}

/// Reads serialized items, each in the slot it names or the one item at
/// `location`. The server ends each with a NUL, so one item that does not
/// read costs its own slot ([`InventoryItem::unreadable`]) and no other.
///
/// # Errors
/// Rejects what leaves the slots themselves in doubt: a packet that is too
/// large or ends inside an item, an item that names no slot, and two items
/// in one slot.
fn read_items(body: &[u8], location: Option<InventorySlot>) -> Result<Vec<InventoryItem>> {
    ensure!(body.len() <= MAX_BYTES, "inventory packet too large");
    let mut items = Vec::new();
    for serialized in body.split_inclusive(|byte| *byte == 0) {
        let serialized = serialized.strip_suffix(&[0]).context("unterminated item")?;
        match Record::read(serialized) {
            Ok(record) => {
                let slot = match location {
                    Some(slot) => slot,
                    None => {
                        InventorySlot(record.header[2].parse().context("invalid inventory slot")?)
                    }
                };
                place(&record, slot, &mut items)?;
            }
            Err(error) => {
                let Some(slot) = location.or_else(|| named_slot(serialized)) else {
                    return Err(error);
                };
                ensure!(items.len() < MAX_ITEMS, "too many inventory items");
                items.push(InventoryItem::unreadable(slot, &error.to_string()));
            }
        }
    }
    let mut slots = BTreeSet::new();
    ensure!(
        items.iter().all(|item| slots.insert(item.slot)),
        "duplicate inventory slot"
    );
    Ok(items)
}

/// The slot the header of an item names whose text falls apart after it.
fn named_slot(serialized: &[u8]) -> Option<InventorySlot> {
    let slot = serialized.split(|byte| *byte == b'|').nth(2)?;
    let slot = InventorySlot(std::str::from_utf8(slot).ok()?.parse().ok()?);
    slot.is_held().then_some(slot)
}

/// One item's text taken apart, before anything in it is interpreted: what
/// is wrong inside a record cannot move where the next one starts.
struct Record<'a> {
    header: [&'a str; 11],
    fields: Vec<&'a str>,
    /// What its ten child places hold: a common item's are its augment
    /// sockets, any other's its contents.
    children: Vec<(u8, Record<'a>)>,
}

impl<'a> Record<'a> {
    fn read(serialized: &'a [u8]) -> Result<Self> {
        let mut text = std::str::from_utf8(serialized).context("inventory is not UTF-8")?;
        let record = Self::nested(&mut text, 0)?;
        ensure!(text.is_empty(), "invalid item framing");
        Ok(record)
    }

    /// Reads one record and its children. Only an augment may sit two deep,
    /// on an item in a bag.
    fn nested(text: &mut &'a str, depth: usize) -> Result<Self> {
        ensure!(depth <= 2, "inventory nesting limit exceeded");
        let wrapper = format!("{}\"", "\\".repeat(depth.saturating_sub(1)));
        let quote = format!("{}\"", "\\".repeat(depth));
        if depth > 0 {
            take(text, &wrapper)?;
        }
        let mut header = [""; 11];
        for field in &mut header {
            (*field, *text) = text.split_once('|').context("truncated item header")?;
        }
        take(text, &quote)?;
        let (fields, rest) = text
            .split_once(quote.as_str())
            .context("unterminated item definition")?;
        *text = rest;
        let mut children = Vec::new();
        for index in 0..10 {
            take(text, "|")?;
            if text.starts_with(&quote) {
                children.push((index, Self::nested(text, depth + 1)?));
            }
        }
        if depth > 0 {
            take(text, &wrapper)?;
        }
        Ok(Self {
            header,
            fields: fields.split('|').collect(),
            children,
        })
    }

    /// Whether the children are augments. `EQEmu` keeps one contents map per
    /// instance: a bag's slots, or a common item's augment sockets
    /// (`GetAugment` is `GetItem` on a common item), even where a common
    /// record claims room (ours, 6.570 G1).
    fn common(&self) -> bool {
        self.fields.first() == Some(&"0")
    }

    /// Whether the item, or an augment in it, is no-drop by its definition
    /// or attuned as an instance; None where a flag does not read and none
    /// that does says so. The program asks every class alike (0x5e06a0), and
    /// `EQEmu`'s `IsDroppable` asks a common item's augments too. What a bag
    /// holds is asked slot by slot (`Inventory::cursor_no_drop`).
    fn no_drop(&self) -> Option<bool> {
        let flag = |text: &str| text.parse::<u8>().ok().map(|flag| flag > 0);
        // The definition's byte is nonzero for a droppable item.
        let defined = crate::items::field(&self.fields, 7).ok().and_then(flag);
        let mut answers = vec![defined.map(|droppable| !droppable), flag(self.header[9])];
        if self.common() {
            answers.extend(self.children.iter().map(|(_, augment)| augment.no_drop()));
        }
        if answers.contains(&Some(true)) {
            Some(true)
        } else if answers.contains(&None) {
            None
        } else {
            Some(false)
        }
    }

    /// Whether the definition of the item, or of an augment in it, says that
    /// it attunes when worn (`Attuneable`).
    fn attuneable(&self) -> bool {
        let own = crate::items::field(&self.fields, 125)
            .is_ok_and(|flag| flag.parse::<u8>().is_ok_and(|flag| flag > 0));
        let mut augments = self.children.iter().filter(|_| self.common());
        own || augments.any(|(_, augment)| augment.attuneable())
    }

    /// Interprets the record as the item in `slot`, without its contents.
    ///
    /// # Errors
    /// Rejects invalid fields, and augments that do not fit their sockets.
    fn item(&self, slot: InventorySlot) -> Result<InventoryItem> {
        let (header, fields) = (&self.header, &self.fields);
        let details = crate::items::definition(fields)?;
        let field = |index: usize| crate::items::field(fields, index);
        let number =
            |i: usize| -> Result<u32> { field(i)?.parse().context("invalid inventory number") };
        let class = field(0)?;
        let bag_slots = u8::try_from(number(97)?).context("invalid bag size")?;
        ensure!(bag_slots <= 10, "too many bag slots");
        let no_drop = self.no_drop();
        // SerializeItem supplies the instance's serial in its header.
        let ground_drop_serial = (no_drop == Some(false))
            .then(|| header[6].parse().ok())
            .flatten();
        Ok(InventoryItem {
            activation: super::ItemActivation::decode(fields, header[7])?,
            scroll_spell: {
                let id = field(154)?.parse::<i64>().context("invalid scroll spell")?;
                u32::try_from(id)
                    .ok()
                    .filter(|id| !matches!(*id, 0 | 0xffff | u32::MAX))
            },
            book: crate::books::Book::from_titanium_item(class, field(100)?, field(102)?)?,
            rules: ItemPlacement {
                unreadable: None,
                titanium_item_class: class.parse().ok(),
                titanium_link_hash: crate::items::owned::hash(
                    header,
                    fields,
                    self.children.is_empty(),
                ),
                // Titanium item fields: class 0 (common), Light at index 43.
                titanium_light: match class {
                    "0" => field(43)?.parse().ok(),
                    "1" | "2" => Some(0),
                    _ => None,
                },
                titanium_worn: super::WornLook::titanium(fields).ok(),
                titanium_weapon: self.weapon().ok(),
                ground_drop_serial,
                no_drop: no_drop == Some(true),
                attuneable: self.attuneable(),
                eqmac: None,
                stack_size: number(131)?,
                size: u8::try_from(number(8)?)?,
                bag_size: u8::try_from(number(98)?)?,
                bag_type: u8::try_from(number(96)?)?,
                bag_weight_reduction: u8::try_from(number(99)?)?,
                item_type: u8::try_from(number(56)?)?,
                // `SerializeItem` writes `PotionBelt` two fields before
                // the stack size.
                potion_belt: number(129)? != 0,
                deity_mask: number(31)?,
            },
            slot,
            details,
            stack_count: match number(133)? {
                0 => None,
                1 => Some(header[0].parse().context("invalid stack quantity")?),
                _ => bail!("invalid stackable flag"),
            },
            charges: header[8].parse().context("invalid item charges")?,
            bag_slots,
            augments: self.augments(slot)?,
        })
    }

    /// What the item is as a weapon: it strikes where it or an augment in it
    /// does damage (program read of 0x5e0540).
    ///
    /// # Errors
    /// Rejects fields that are missing or no numbers.
    fn weapon(&self) -> Result<super::HeldWeapon> {
        let mut weapon = super::HeldWeapon::titanium(&self.fields)?;
        if self.common() {
            for (_, augment) in &self.children {
                weapon.strikes |= super::HeldWeapon::titanium(&augment.fields)?.strikes;
            }
        }
        Ok(weapon)
    }

    /// The ids of a common item's augments, by socket.
    fn augments(&self, slot: InventorySlot) -> Result<[Option<u32>; super::AUGMENT_SOCKETS]> {
        let mut augments = [None; super::AUGMENT_SOCKETS];
        if self.common() {
            for (index, augment) in &self.children {
                let socket = augments
                    .get_mut(usize::from(*index))
                    .context("augment outside its sockets")?;
                ensure!(augment.children.is_empty(), "augment with children");
                *socket = Some(augment.item(slot)?.details.id);
            }
        }
        Ok(augments)
    }

    /// What the record still says of an item that does not read: its name
    /// and picture, and its weight where nothing it holds could change it.
    fn unreadable(&self, slot: InventorySlot, reason: &str) -> InventoryItem {
        let mut item = InventoryItem::unreadable(slot, reason);
        let text = |index: usize| crate::items::field(&self.fields, index).unwrap_or_default();
        item.details.id = text(4).parse().unwrap_or_default();
        if !text(1).is_empty() {
            item.details.name = text(1).into();
        }
        item.details.icon = text(11).parse().ok();
        if let Ok(weight) = text(5).parse() {
            // Contents weigh for themselves where they have a slot of their
            // own; augments are not summed.
            let placed = !self.common() && slot.child(0).is_some();
            if placed || self.children.is_empty() {
                item.set_unreadable_weight(weight);
            }
        }
        item
    }
}

/// Adds the item a record holds at `slot`, then a container's contents at
/// theirs. An item that does not read, or holds what it cannot, is there but
/// unreadable; what a container it claims to be holds stays in its place.
fn place(record: &Record<'_>, slot: InventorySlot, items: &mut Vec<InventoryItem>) -> Result<()> {
    ensure!(items.len() < MAX_ITEMS, "too many inventory items");
    let contents = if record.common() {
        &[]
    } else {
        record.children.as_slice()
    };
    let item = record.item(slot).and_then(|item| {
        // A bag's record carries all ten places, and `EQEmu` fills any place
        // a move put an item in, past the bag's size too
        // (`MoveRules::bag_places`).
        ensure!(
            contents.is_empty() || item.bag_slots > 0,
            "item outside container capacity"
        );
        ensure!(
            contents.is_empty() || slot.child(0).is_some(),
            "unsupported container address"
        );
        Ok(item)
    });
    items.push(item.unwrap_or_else(|error| record.unreadable(slot, &error.to_string())));
    for (index, child) in contents {
        if let Some(slot) = slot.child(*index) {
            place(child, slot, items)?;
        }
    }
    Ok(())
}

fn take(text: &mut &str, token: &str) -> Result<()> {
    *text = text.strip_prefix(token).context("invalid item framing")?;
    Ok(())
}
