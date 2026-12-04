//! Layout reference: `EQEmu`'s Titanium `SerializeItem` and `patch_Titanium.conf`.
use super::{InventoryItem, InventorySlot, InventoryUpdate, ItemPlacement};
use crate::read::{byte, rest, signed_word, word};
use anyhow::{ensure, Context, Result};
use std::collections::BTreeSet;

const MAX_BYTES: usize = 1024 * 1024;
const MAX_ITEMS: usize = 1024;

/// Decodes inventory-bearing packets; merchant, loot and chat-link views are excluded.
///
/// # Errors
/// Rejects malformed framing, excessive sizes, duplicate slots and invalid item fields.
pub fn decode(opcode: u16, body: &[u8]) -> Result<Option<InventoryUpdate>> {
    match opcode {
        0x5394 => Ok(Some(InventoryUpdate::Snapshot(parse(body)?))),
        0x3397 => {
            ensure!(body.len() >= 4, "truncated item packet");
            let kind = word(body, 0)?;
            if !matches!(kind, 0x67 | 0x69 | 0x6a | 0x6b) {
                return Ok(None);
            }
            let mut items = parse(rest(body, 4)?)?;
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
            } else {
                // DeleteItem/DeleteCharge have per-charge and resync variants. Retain
                // the last known contents explicitly as stale instead of guessing counts.
                Ok(Some(InventoryUpdate::Invalidated))
            }
        }
        _ => Ok(None),
    }
}

/// Parses one serialized item as if it lay in `location`, so that the bag
/// contents of a view outside the inventory (a trade partner's slot) get
/// addresses.
pub(crate) fn parse_at(body: &[u8], location: InventorySlot) -> Result<Vec<InventoryItem>> {
    ensure!(body.len() <= MAX_BYTES, "inventory packet too large");
    let text = std::str::from_utf8(body).context("inventory is not UTF-8")?;
    let mut parser = Parser {
        text,
        items: Vec::new(),
    };
    parser.item(0, Some(location), false)?;
    ensure!(parser.text.is_empty(), "more than one item in a view");
    Ok(parser.items)
}

/// Parses serialized Titanium items, as used by inventory, loot and merchant views.
pub(crate) fn parse(body: &[u8]) -> Result<Vec<InventoryItem>> {
    ensure!(body.len() <= MAX_BYTES, "inventory packet too large");
    let text = std::str::from_utf8(body).context("inventory is not UTF-8")?;
    let mut parser = Parser {
        text,
        items: Vec::new(),
    };
    while !parser.text.is_empty() {
        parser.item(0, None, false)?;
    }
    let mut slots = BTreeSet::new();
    ensure!(
        parser.items.iter().all(|item| slots.insert(item.slot)),
        "duplicate inventory slot"
    );
    Ok(parser.items)
}

struct Parser<'a> {
    text: &'a str,
    items: Vec<InventoryItem>,
}
impl<'a> Parser<'a> {
    fn take(&mut self, token: &str) -> Result<()> {
        self.text = self
            .text
            .strip_prefix(token)
            .context("invalid item framing")?;
        Ok(())
    }
    fn field(&mut self) -> Result<&'a str> {
        let (value, rest) = self.text.split_once('|').context("truncated item header")?;
        self.text = rest;
        Ok(value)
    }

    /// Reads one item and its children: a bag's contents, placed in its
    /// slots, or a common item's augments (`augment` for one of those),
    /// kept as ids on the item. Only an augment may sit two deep, on an
    /// item in a bag.
    fn item(&mut self, depth: usize, location: Option<InventorySlot>, augment: bool) -> Result<()> {
        ensure!(
            (depth <= 1 || (depth == 2 && augment)) && self.items.len() < MAX_ITEMS,
            "inventory nesting or item limit exceeded"
        );
        let wrapper = format!("{}\"", "\\".repeat(depth.saturating_sub(1)));
        let quote = format!("{}\"", "\\".repeat(depth));
        if depth > 0 {
            self.take(&wrapper)?;
        }
        let mut header = [""; 11];
        for field in &mut header {
            *field = self.field()?;
        }
        self.take(&quote)?;
        let end = self
            .text
            .find(&quote)
            .context("unterminated item definition")?;
        let fields: Vec<_> = self.text[..end].split('|').collect();
        self.text = &self.text[end..];
        self.take(&quote)?;
        let details = crate::items::definition(&fields)?;
        let field = |index: usize| crate::items::field(&fields, index);
        let number =
            |i: usize| -> Result<u32> { field(i)?.parse().context("invalid inventory number") };
        let class = field(0)?;
        let bag_slots = u8::try_from(number(97)?).context("invalid bag size")?;
        ensure!(bag_slots <= 10, "too many bag slots");
        let serialized_slot: i32 = header[2].parse().context("invalid inventory slot")?;
        let slot = location.unwrap_or(InventorySlot(serialized_slot));
        // SerializeItem supplies the serial and attuned flag in the instance
        // header. The static NoDrop byte is nonzero for droppable items.
        let ground_drop_serial = (class == "0"
            && bag_slots == 0
            && field(7)?.parse::<u8>().is_ok_and(|flag| flag > 0)
            && header[9] == "0")
            .then(|| header[6].parse().ok())
            .flatten();
        let item_index = self.items.len();
        self.items.push(InventoryItem {
            activation: super::ItemActivation::decode(&fields, header[7])?,
            scroll_spell: {
                let id = field(154)?.parse::<i64>().context("invalid scroll spell")?;
                u32::try_from(id)
                    .ok()
                    .filter(|id| !matches!(*id, 0 | 0xffff | u32::MAX))
            },
            book: crate::books::Book::from_titanium_item(class, field(100)?, field(102)?)?,
            rules: ItemPlacement {
                titanium_item_class: class.parse().ok(),
                titanium_link_hash: None,
                // Titanium item fields: class 0 (common), Light at index 43.
                titanium_light: match class {
                    "0" => field(43)?.parse().ok(),
                    "1" | "2" => Some(0),
                    _ => None,
                },
                ground_drop_serial,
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
                _ => anyhow::bail!("invalid stackable flag"),
            },
            charges: header[8].parse().context("invalid item charges")?,
            bag_slots,
            augments: Default::default(),
        });
        let augmented = self.children(
            (depth, &quote),
            slot,
            (item_index, bag_slots),
            class == "0",
            augment,
        )?;
        if depth > 0 {
            self.take(&wrapper)?;
        } else {
            self.take("\0")?;
        }
        let empty_children = self.items.len() == item_index + 1 && !augmented;
        self.items
            .get_mut(item_index)
            .context("item not read")?
            .rules
            .titanium_link_hash = crate::items::owned::hash(&header, &fields, empty_children);
        Ok(())
    }

    /// Reads an item's ten child places: a common item's are its augment
    /// sockets, kept as ids on it, and any other's are contents placed in
    /// its slots. Whether any augment was read.
    fn children(
        &mut self,
        (depth, quote): (usize, &str),
        slot: InventorySlot,
        (item_index, bag_slots): (usize, u8),
        common: bool,
        augment: bool,
    ) -> Result<bool> {
        let mut augmented = false;
        for index in 0..10 {
            self.take("|")?;
            if self.text.starts_with(quote) {
                ensure!(!augment, "augment with children");
                // `EQEmu` keeps one contents map per instance: a bag's slots,
                // or a common item's augment sockets (`GetAugment` is
                // `GetItem` on a common item), even where a common record
                // claims room (ours, 6.570 G1).
                if common {
                    let socket = usize::from(index);
                    ensure!(
                        socket < super::AUGMENT_SOCKETS,
                        "augment outside its sockets"
                    );
                    self.item(depth + 1, Some(slot), true)?;
                    let socketed = self.items.pop().context("augment not read")?;
                    *self
                        .items
                        .get_mut(item_index)
                        .and_then(|item| item.augments.get_mut(socket))
                        .context("augment outside its sockets")? = Some(socketed.details.id);
                    augmented = true;
                } else {
                    // A bag's record carries all ten places, and `EQEmu`
                    // fills any place a move put an item in, past the
                    // bag's size too (`MoveRules::bag_places`).
                    ensure!(bag_slots > 0, "item outside container capacity");
                    let child = slot.child(index).context("unsupported container address")?;
                    self.item(depth + 1, Some(child), false)?;
                }
            }
        }
        Ok(augmented)
    }
}
