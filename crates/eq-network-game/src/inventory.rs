//! Titanium inventory state and validated moves, independent of transport and UI.
mod actions;
mod activation;
mod banking;
mod destruction;
mod eqmac;
mod ground_drop;
mod titanium;
mod weight;
mod worn;
pub use actions::{
    titanium_move, InventoryActor, InventoryMove, MoveQuantity, MoveRules, MoveSequence,
    MOVE_OPCODE,
};
pub use activation::{
    titanium_belt_cast, titanium_item_cast, ClickEffect, ClickKind, ItemActivation, ItemUse,
    CAST_OPCODE, ITEM_LEVEL_LINE, ITEM_NOT_WORN_LINE, ITEM_NO_CHARGES_LINE,
};
pub use banking::banker_in_range;
pub use destruction::{titanium_destroy, InventoryDestroy};
pub(crate) use eqmac::details as eqmac_details;
pub(crate) use eqmac::merchant_stock as eqmac_merchant_stock;
pub(crate) use eqmac::record_at as eqmac_record_at;
pub(crate) use eqmac::trade_view as eqmac_trade_view;
pub use eqmac::{
    decode as decode_eqmac, decode_quarm, decode_with as decode_eqmac_with,
    move_item as eqmac_move, takp_item_hit_points, EqMacItemRules, EqMacStackFlag,
    ItemHitPointCount, ItemRules, UnsettledItem, Wearer,
};
pub use ground_drop::{titanium_ground_drop, InventoryDrop, InventoryDropProjection, NoDrop};
pub use titanium::decode;
pub(crate) use titanium::{parse as parse_items, parse_at};
pub use weight::{DisplayWeight, WeightUnavailable, MAX_CARRIED_WEIGHT};
pub use worn::{Dyes, HandStance, HeldWeapon, WornLook};

use crate::items::ItemDetails;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::num::NonZeroU32;

/// The cursor; items pushed onto it queue behind the one shown there.
const CURSOR: InventorySlot = InventorySlot::CURSOR;

/// Titanium inventory bags have ten addressable child slots
/// (`EQEmu` `common/patches/titanium_limits.h`, `invbag::SLOT_COUNT`).
const BAG_SLOT_COUNT: u8 = 10;

/// A Titanium inventory address; unknown slots retain their original number.
/// The named slots and ranges below are the one vocabulary for them.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct InventorySlot(pub i32);

impl InventorySlot {
    /// The cursor, where a picked-up item rides.
    pub const CURSOR: Self = Self(30);

    /// The address of an `EQMac` slot, which numbers the cursor 0 where
    /// Titanium has the charm, has no charm, and numbers each bag's contents
    /// one lower (TAKP `common/patches/mac_limits.h`); None for a number
    /// `EQMac` does not use.
    #[must_use]
    pub const fn from_eqmac(slot: i32) -> Option<Self> {
        match slot {
            0 => Some(Self::CURSOR),
            1..=29 | 2000..=2007 | 3000..=3007 | 4000..=4009 => Some(Self(slot)),
            250..=339 | 2030..=2109 | 3030..=3109 => Some(Self(slot + 1)),
            _ => None,
        }
    }

    /// The `EQMac` number of this slot, the inverse of
    /// [`InventorySlot::from_eqmac`]; None where `EQMac` has no such slot, as
    /// for the charm.
    #[must_use]
    pub const fn to_eqmac(self) -> Option<i32> {
        match self.0 {
            30 => Some(0),
            1..=29 | 2000..=2007 | 3000..=3007 | 4000..=4009 => Some(self.0),
            251..=340 | 2031..=2110 | 3031..=3110 => Some(self.0 - 1),
            _ => None,
        }
    }

    /// The address of a `RoF2` slot, which names a place by its kind of
    /// inventory, its slot and, inside a bag, its place in it, with -1 for
    /// none (`InventorySlot_Struct`, `common/patches/rof2_structs.h`; kinds
    /// and slot numbers from `rof2_limits.h`; inferred). `RoF2` numbers the
    /// worn slots as Titanium does up to the waist, then has a power source
    /// at 21, the ammo slot at 22, ten carried packs at 23 to 32 and the
    /// cursor at 33. None for a place Titanium's vocabulary has no address for: the power
    /// source, the ninth and tenth pack, the bank beyond its sixteenth place,
    /// and the kinds that are not the player's own possessions.
    #[must_use]
    pub fn from_rof2(kind: i16, slot: i16, place: i16) -> Option<Self> {
        let (kind, slot, place) = (i32::from(kind), i32::from(slot), i32::from(place));
        let inside = (0..i32::from(BAG_SLOT_COUNT)).contains(&place);
        let contents = |first: i32, roots: i32| {
            (inside && (0..roots).contains(&slot)).then(|| Self(first + slot * 10 + place))
        };
        let root = |first: i32, roots: i32| {
            (place == -1 && (0..roots).contains(&slot)).then(|| Self(first + slot))
        };
        match kind {
            0 if place == -1 => match slot {
                0..=20 | 23..=30 => Some(Self(if slot >= 23 { slot - 1 } else { slot })),
                22 => Some(Self(21)),
                33 => Some(Self::CURSOR),
                _ => None,
            },
            0 if inside => match slot {
                23..=30 => Some(Self(251 + (slot - 23) * 10 + place)),
                33 => Some(Self(331 + place)),
                _ => None,
            },
            1 => root(2000, 16).or_else(|| contents(2031, 16)),
            2 => root(2500, 2).or_else(|| contents(2531, 2)),
            3 => root(3000, 8).or_else(|| contents(3031, 8)),
            4 => root(4000, 10),
            _ => None,
        }
    }

    /// The `RoF2` kind, slot and place of this slot, the inverse of
    /// [`InventorySlot::from_rof2`]; None where `RoF2` has no such slot.
    #[must_use]
    pub fn to_rof2(self) -> Option<(i16, i16, i16)> {
        let n = self.0;
        let inside = |first: i32, kind: i32| {
            let index = n - first;
            (kind, index / 10, index % 10)
        };
        let (kind, slot, place) = match n {
            0..=20 => (0, n, -1),
            21 => (0, 22, -1),
            22..=29 => (0, n + 1, -1),
            30 => (0, 33, -1),
            251..=330 => {
                let (kind, pack, place) = inside(251, 0);
                (kind, pack + 23, place)
            }
            331..=340 => (0, 33, n - 331),
            2000..=2015 => (1, n - 2000, -1),
            2031..=2190 => inside(2031, 1),
            2500..=2501 => (2, n - 2500, -1),
            2531..=2550 => inside(2531, 2),
            3000..=3007 => (3, n - 3000, -1),
            3031..=3110 => inside(3031, 3),
            4000..=4009 => (4, n - 4000, -1),
            _ => return None,
        };
        Some((
            i16::try_from(kind).ok()?,
            i16::try_from(slot).ok()?,
            i16::try_from(place).ok()?,
        ))
    }

    /// Where the player's own items lie, which a server's item update may
    /// name: worn, carried, on the cursor, in the bank or the shared bank,
    /// and in a bag in any of them. Not the trade slots, nor the world
    /// container's.
    #[must_use]
    pub const fn is_held(self) -> bool {
        matches!(
            self.0,
            0..=30 | 251..=340 | 2000..=2015 | 2031..=2190 | 2500..=2501 | 2531..=2550
        )
    }

    /// Worn equipment, from the charm to the ammo slot.
    #[must_use]
    pub const fn is_equipment(self) -> bool {
        matches!(self.0, 0..=21)
    }

    /// One of the eight carried pack slots, which may hold a bag.
    #[must_use]
    pub const fn is_pack(self) -> bool {
        matches!(self.0, 22..=29)
    }

    /// Carried in the inventory: a pack slot or what a carried bag holds.
    /// Neither the cursor nor a bag on it is carried.
    #[must_use]
    pub const fn is_carried(self) -> bool {
        matches!(self.0, 22..=29 | 251..=330)
    }

    /// What a bag on the cursor holds.
    #[must_use]
    pub const fn is_in_cursor_bag(self) -> bool {
        matches!(self.0, 331..=340)
    }

    /// One of the ten slots of the world container open for the player, such
    /// as a forge: 4000 to 4009.
    #[must_use]
    pub const fn is_world(self) -> bool {
        matches!(self.0, 4000..=4009)
    }

    /// Classic personal bank roots and their contents; shared bank is unsupported.
    #[must_use]
    pub const fn is_personal_bank(self) -> bool {
        matches!(self.0, 2000..=2007 | 2031..=2110)
    }

    /// One of the player's eight trade slots, which the give window shows the
    /// first four of. An item enters one only from the cursor, while a give or
    /// trade window is open.
    #[must_use]
    pub const fn is_trade(self) -> bool {
        matches!(self.0, 3000..=3007)
    }

    /// A trade slot or what a bag in one holds.
    #[must_use]
    pub const fn is_in_trade(self) -> bool {
        matches!(self.0, 3000..=3007 | 3031..=3110)
    }

    /// Parent container and zero-based index for a known bag-content address.
    /// The carried bags' contents are 251 to 330, a cursor bag's 331 to 340,
    /// the bank bags' 2031 to 2190, the shared bank bags' 2531 to 2550 and the
    /// trade slots' bags' 3031 to 3110.
    #[must_use]
    pub fn parent(self) -> Option<(Self, u8)> {
        for (start, end, parent) in [
            (251, 330, 22),
            (331, 340, 30),
            (2031, 2190, 2000),
            (2531, 2550, 2500),
            (3031, 3110, 3000),
        ] {
            if (start..=end).contains(&self.0) {
                let offset = self.0 - start;
                let count = i32::from(BAG_SLOT_COUNT);
                return Some((
                    Self(parent + offset / count),
                    u8::try_from(offset % count).ok()?,
                ));
            }
        }
        None
    }

    /// Resolves a bag index without using the child's serialized placeholder slot.
    #[must_use]
    pub fn child(self, index: u8) -> Option<Self> {
        if index >= BAG_SLOT_COUNT {
            return None;
        }
        let count = i32::from(BAG_SLOT_COUNT);
        let base = match self.0 {
            22..=29 => 251 + (self.0 - 22) * count,
            30 => 331,
            2000..=2015 => 2031 + (self.0 - 2000) * count,
            2500..=2501 => 2531 + (self.0 - 2500) * count,
            3000..=3007 => 3031 + (self.0 - 3000) * count,
            _ => return None,
        };
        Some(Self(base + i32::from(index)))
    }

    /// Human-readable slot name; unsupported addresses remain visible.
    #[must_use]
    pub fn label(self) -> String {
        const EQUIPMENT: [&str; 22] = [
            "Charm",
            "Left ear",
            "Head",
            "Face",
            "Right ear",
            "Neck",
            "Shoulders",
            "Arms",
            "Back",
            "Left wrist",
            "Right wrist",
            "Ranged",
            "Hands",
            "Primary",
            "Secondary",
            "Left finger",
            "Right finger",
            "Chest",
            "Legs",
            "Feet",
            "Waist",
            "Ammo",
        ];
        if let Some((parent, index)) = self.parent() {
            return format!("{} / {}", parent.label(), index + 1);
        }
        match self.0 {
            0..=21 => usize::try_from(self.0)
                .ok()
                .and_then(|index| EQUIPMENT.get(index))
                .unwrap_or(&"Equipment")
                .to_string(),
            22..=29 => format!("Pack {}", self.0 - 21),
            30 => "Cursor".into(),
            2000..=2015 => format!("Bank {}", self.0 - 1999),
            2500..=2501 => format!("Shared bank {}", self.0 - 2499),
            3000..=3007 => format!("Trade {}", self.0 - 2999),
            _ => format!("Slot {}", self.0),
        }
    }
}

/// What is known of an item that could not be read
/// ([`InventoryItem::unreadable`]).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct UnreadableItem {
    /// Why it could not be read.
    pub reason: String,
    /// Whether [`ItemDetails::weight_tenths`] still is the item's weight.
    /// Without it, anything that counts the item has no weight to give.
    pub weight_known: bool,
}

/// Placement constraints from the server's item definition.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ItemPlacement {
    /// Why the item can only sit where it is: its record did not read, or
    /// the server changed it in a way that did not. None for any other item.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unreadable: Option<UnreadableItem>,
    /// Class byte from the Titanium item definition, when present and readable.
    #[serde(skip)]
    pub titanium_item_class: Option<u8>,
    /// Titanium link hash computed from the complete supported item record.
    /// Used for composition only, never for inventory reconciliation.
    #[serde(skip)]
    pub titanium_link_hash: Option<u32>,
    /// Raw Titanium Light field for a common item, or explicit zero for
    /// a known non-common item. Missing/malformed metadata stays unavailable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub titanium_light: Option<u8>,
    /// The item's own material and color, from its Titanium record; its
    /// model is [`ItemDetails::base_held_model`]. Used for the player's look
    /// only ([`Inventory::titanium_worn`]), never for inventory
    /// reconciliation.
    #[serde(skip)]
    pub titanium_worn: Option<WornLook>,
    /// What the item is as a weapon in the hand, from its Titanium record.
    /// Used for the player's stance only ([`Inventory::titanium_stance`]),
    /// never for inventory reconciliation.
    #[serde(skip)]
    pub titanium_weapon: Option<HeldWeapon>,
    /// Titanium instance serial when its received definition is eligible for
    /// the ordinary drop action. Unknown or restricted items have no value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ground_drop_serial: Option<NonZeroU32>,
    /// Whether the received Titanium record says no-drop, by its definition
    /// or because the instance is attuned, for the item or an augment in it.
    /// False also where that is unknown.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub no_drop: bool,
    /// Whether putting the item on attunes it, or an augment in it, and so
    /// makes it no-drop (Titanium's `Attuneable` field). False also where
    /// that is unknown.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub attuneable: bool,
    /// Common-item `EQMac` restrictions, retaining unknown values for inspection.
    pub eqmac: Option<EqMacItemRules>,
    /// Maximum stack quantity from the server definition; zero means unknown.
    pub stack_size: u32,
    /// Item size category.
    pub size: u8,
    /// Largest size category accepted by this container.
    pub bag_size: u8,
    /// Container specialization (for example a quiver).
    pub bag_type: u8,
    /// Percentage of contents' weight removed by the container (0..=100).
    pub bag_weight_reduction: u8,
    /// Item category, including weapon handedness.
    pub item_type: u8,
    /// Whether the item's definition lets the potion belt hold it
    /// (Titanium's `PotionBelt` field); false where the generation has none.
    pub potion_belt: bool,
    /// Deity restrictions; zero is unrestricted.
    pub deity_mask: u32,
}

/// One occupied slot, retaining instance quantities separately from static stats.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct InventoryItem {
    /// Server-supplied click effect and instance reuse information; never inferred from the name.
    pub activation: ItemActivation,
    /// Spell taught by a scroll, when supplied by the server item definition.
    pub scroll_spell: Option<u32>,
    /// What the item reads as, when it is a book or a note.
    pub book: Option<crate::books::Book>,
    /// Server definition constraints used when placing an item.
    pub rules: ItemPlacement,
    /// Exact inventory location.
    pub slot: InventorySlot,
    /// Item definition delivered with the instance, suitable for local
    /// inspection, with the item's picture.
    pub details: ItemDetails,
    /// Stack quantity, only for items marked stackable by the server.
    pub stack_count: Option<u32>,
    /// Remaining instance charges; negative sentinel values are preserved.
    pub charges: i32,
    /// Number of usable container slots, zero for non-containers.
    pub bag_slots: u8,
    /// The id of the augment in each of a common item's sockets, or `None`
    /// for an empty one. Titanium serializes them as the item's children
    /// (`EQEmu`'s `GetAugment` is `GetItem` on a common item); `EQMac` has
    /// none.
    pub augments: [Option<u32>; AUGMENT_SOCKETS],
}

/// Titanium's augment sockets on an item (`EQEmu`'s
/// `invaug::SOCKET_COUNT` for Titanium).
pub const AUGMENT_SOCKETS: usize = 5;

impl InventoryItem {
    /// Whether any socket holds an augment. What the augments add (weight,
    /// stats, effects) is not summed yet, so anything derived from this
    /// item reads as unknown (6.570 G2).
    #[must_use]
    pub fn augmented(&self) -> bool {
        self.augments.iter().any(Option::is_some)
    }

    /// The place of an item that is in `slot` but could not be read. The slot
    /// is taken, never empty, and the item can do nothing: its definition
    /// offers no use, and moving, selling, destroying or trading it is
    /// refused ([`Inventory::usable`]). What it adds when worn
    /// is not known, nor is its weight.
    #[must_use]
    pub fn unreadable(slot: InventorySlot, reason: &str) -> Self {
        Self {
            activation: ItemActivation::default(),
            scroll_spell: None,
            book: None,
            rules: ItemPlacement {
                unreadable: Some(UnreadableItem {
                    reason: reason.to_owned(),
                    weight_known: false,
                }),
                // No item type servers use, so that it passes for no weapon,
                // food or tool.
                item_type: u8::MAX,
                ..ItemPlacement::default()
            },
            slot,
            details: ItemDetails {
                base_held_model: None,
                equipment: None,
                bonuses: None,
                id: 0,
                name: "Unreadable item".to_owned(),
                lore: String::new(),
                weight_tenths: 0,
                slots: 0,
                classes: 0,
                races: 0,
                flags: Vec::new(),
                stats: Vec::new(),
                price: None,
                icon: None,
            },
            stack_count: None,
            charges: 0,
            bag_slots: 0,
            augments: Default::default(),
        }
    }

    /// Gives an unreadable item the weight its record still says.
    fn set_unreadable_weight(&mut self, weight_tenths: u32) {
        if let Some(unreadable) = &mut self.rules.unreadable {
            unreadable.weight_known = true;
            self.details.weight_tenths = weight_tenths;
        }
    }

    /// Whether the item could not be read ([`InventoryItem::unreadable`]).
    #[must_use]
    pub const fn is_unreadable(&self) -> bool {
        self.rules.unreadable.is_some()
    }

    /// Whether the item's weight is known.
    fn weight_known(&self) -> bool {
        self.rules
            .unreadable
            .as_ref()
            .is_none_or(|unreadable| unreadable.weight_known)
    }

    /// Build a Titanium chat link from the metadata retained with this record.
    ///
    /// # Errors
    /// Rejects missing hash metadata and IDs that cannot form ordinary links.
    pub fn titanium_link(&self) -> anyhow::Result<crate::chat::ItemLink> {
        crate::items::owned::link(self)
    }

    /// Compare slot contents for placement decisions. Model IDs and the
    /// instance serial used to authorize a ground drop are checked separately.
    #[must_use]
    pub fn same_slot_contents(left: Option<&Self>, right: Option<&Self>) -> bool {
        match (left, right) {
            (Some(left), Some(right))
                if left.details.base_held_model != right.details.base_held_model
                    || left.rules.ground_drop_serial != right.rules.ground_drop_serial
                    || left.rules.titanium_link_hash != right.rules.titanium_link_hash
                    || left.rules.titanium_light != right.rules.titanium_light
                    || left.rules.titanium_worn != right.rules.titanium_worn =>
            {
                let mut comparable = left.clone();
                comparable.details.base_held_model = right.details.base_held_model;
                comparable.rules.ground_drop_serial = right.rules.ground_drop_serial;
                comparable.rules.titanium_link_hash = right.rules.titanium_link_hash;
                comparable.rules.titanium_light = right.rules.titanium_light;
                comparable.rules.titanium_worn = right.rules.titanium_worn;
                &comparable == right
            }
            _ => left == right,
        }
    }
}

/// Authoritative updates and explicitly identified local predictions.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum InventoryUpdate {
    /// Whether a bandaging waits for the bandage to leave the inventory.
    /// False too when none left: the stock shown is the stock held, and no
    /// slot stays uncertain.
    BandageStockPending(bool),
    /// The self-bandage ended or expired without covering stock evidence.
    /// Only these carried slots may differ from the last received inventory.
    BandageStockUncertain(Vec<InventorySlot>),
    /// Local post-send projection, not a server acknowledgment.
    Prediction(Vec<InventoryItem>),
    /// Local whole-cursor removal after a successful destroy submission. It
    /// remains uncertain across silence settlement; only received state settles it.
    DestroyCursor,
    /// Local whole-cursor removal after submission, not a received item receipt.
    GroundDropProjected(InventoryDropProjection),
    /// Submission may have reached the server. Keep the local removal and
    /// withdraw inventory readiness; never retry or restore it automatically.
    GroundDropUncertain(InventoryDropProjection),
    /// The server put a submitted item on the ground. These instances, by
    /// item id and serial, are the item and what it held: they weigh on the
    /// player no longer. Placement evidence is as it was.
    GroundDropLanded(Vec<(u32, NonZeroU32)>),
    /// An in-process replica, preserving local predictions as local state.
    LocalReplica(Box<Inventory>),
    /// One server-reported stack unit or charge consumed.
    Consume {
        /// Slot affected by the server.
        slot: InventorySlot,
        /// True for a charge, false for a stack unit or whole non-stack item.
        charge: bool,
    },
    /// Full zone-admission inventory, including populated bag slots.
    Snapshot(Vec<InventoryItem>),
    /// A replacement root or bag slot plus any serialized children.
    Set(Vec<InventoryItem>),
    /// An item (and any bag contents) pushed onto the cursor, as Titanium's limbo
    /// packet does: it shows there when the cursor is empty and otherwise waits
    /// behind the item there until that one leaves. Servers never resend the
    /// queue to Titanium clients, which move the next item up themselves.
    Cursor(Vec<InventoryItem>),
    /// Server explicitly removes a whole slot, including its container contents.
    Remove(InventorySlot),
    /// A unit or charge the server used up from the item in a slot, which
    /// stays there: a stack loses a unit and anything else a charge. `EQMac`
    /// servers say no more (`OP_DeleteCharge`), where Titanium's say which
    /// with [`InventoryUpdate::Consume`].
    Used(InventorySlot),
    /// Units the server took without sending an item update, as for a sale: a
    /// stack loses `quantity` units and any other item leaves its slot.
    Deduct {
        /// Slot the units came from.
        slot: InventorySlot,
        /// Units taken from a stack.
        quantity: u32,
    },
    /// The server used up some of what a slot holds, and how much could not
    /// be read. What is left there is unreadable until the server says; the
    /// other slots are as they were.
    Unknown(InventorySlot),
    /// A mutation needs a refreshed definition before quantities can be trusted.
    Invalidated,
    /// Ordinary moves passed the refusal window or, on the `EQMac` servers, the
    /// server answered a later request. This does not confirm custody.
    /// Unresolved station transfers and destructive submissions keep their
    /// prediction origins. Servers such as `EQEmu` never acknowledge an
    /// ordinary successful move and can resend the slots of a refused one.
    Settled,
    /// The give or trade window closed: what the trade slots held left them,
    /// handed over, or on its way back as the server's item updates. Servers
    /// empty the slots without saying so.
    TradeEmptied,
    /// The world container open for the player emptied: a combine used what
    /// it held, or it closed and the server put what was left back in the
    /// inventory, as its item updates say (`OP_ClearObject`).
    WorldEmptied,
    /// The local station view was displaced. Its untagged updates can no longer
    /// be attributed; carried slots still require their own evidence.
    WorldDetached,
}

/// Current inventory projection; an absent snapshot is distinct from an empty one.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[allow(clippy::struct_excessive_bools)] // Admission, invalidation, prediction and correction are distinct state.
pub struct Inventory {
    items: BTreeMap<InventorySlot, InventoryItem>,
    /// Items waiting behind the cursor's, each with its bag contents.
    queued: VecDeque<Vec<InventoryItem>>,
    received: bool,
    stale: bool,
    revision: u64,
    predicted: bool,
    unconfirmed: BTreeMap<InventorySlot, Option<InventoryItem>>,
    /// Unresolved changed slots for each prediction, in submission order.
    /// This is evidence bookkeeping, never a queue that delays sending.
    #[serde(skip)]
    predictions: VecDeque<BTreeSet<InventorySlot>>,
    /// Predicted slots that have yet to receive a covering inventory record.
    /// Retained when the general move policy settles by silence.
    #[serde(skip)]
    projected_custody: BTreeMap<InventorySlot, ProjectedCustody>,
    /// A record contradicted a cursor move inside its refusal window, so the
    /// server may have refused the move and still hold the item there. The
    /// server's next word on the cursor answers that, and so does the end of
    /// the window: a refusal resends the cursor's slot too.
    #[serde(skip)]
    cursor_projection_blocked: bool,
    /// A projected handoff may leave a return until the trade slots empty and
    /// the refusal window after that settles.
    #[serde(skip)]
    trade_cursor: TradeCursor,
    /// Carried endpoints touched by a station move, including empty slots.
    /// A station clear or a detached view does not cover these slots itself;
    /// the refusal window after it settles them.
    #[serde(skip)]
    station_carried: BTreeSet<InventorySlot>,
    /// Identity of a single whole item placed directly from the cursor.
    #[serde(skip)]
    station_cursor_return: Option<(u32, NonZeroU32)>,
    #[serde(skip)]
    bandage_stock_pending: bool,
    #[serde(skip)]
    bandage_stock_uncertain: BTreeSet<InventorySlot>,
    /// Slots whose history included affecting or unreadable equipment since
    /// the last full snapshot or existing policy-driven settlement. Unversioned
    /// partial updates cannot certify which pending prefix the server applied.
    #[serde(skip)]
    equipment_uncertainty: BTreeSet<InventorySlot>,
    #[serde(skip)]
    station_equipment_uncertainty: BTreeSet<InventorySlot>,
    /// Origins of plain whole-item relocations, separate from slot confirmation.
    #[serde(skip)]
    relocations: BTreeMap<InventorySlot, InventorySlot>,
    /// Property-only baseline for plain carried relocations followed by a new
    /// cursor arrival. Placement origins remain unresolved. Cursor queue
    /// alternatives can only make this weight bound heavier than the server.
    #[serde(skip)]
    weight_rebased: BTreeSet<InventorySlot>,
    /// An affecting transition invalidated the narrow arrival weight proof.
    #[serde(skip)]
    weight_history_uncertain: bool,
    /// A display forecast may follow only ordinary carried moves from a known
    /// baseline. This never relaxes the movement or custody weight proof.
    #[serde(skip)]
    display_weight_forecast: bool,
    /// Conserved units in a finite root-slot footprint, not confirmed placement.
    #[serde(skip)]
    stack_weight: Option<stack_weight::StackWeightBound>,
    correcting: bool,
    /// Original cursor mass retained after explicit destructive submission,
    /// until a covering record, a snapshot or the refusal window: `EQEmu`
    /// accepts a destroy in silence and refuses one by resending the cursor.
    destroyed: Vec<destruction::RemovedCursor>,
    #[serde(skip)]
    destroy_route: Option<destruction::DestroyRoute>,
    #[serde(skip)]
    destroy_received_cursor: bool,
    /// Whole instance mass retained independently of projected placement.
    #[serde(serialize_with = "ground_drop::serialize_drop_mass")]
    drop_mass: BTreeMap<(u32, NonZeroU32), InventoryItem>,
    #[serde(skip)]
    drop_mass_unknown: bool,
    /// A slot-only reduction may make placement stale without increasing mass.
    #[serde(skip)]
    drop_fall_bound: Option<u64>,
    #[serde(skip)]
    cursor_revision: u64,
    /// Submission result deduplication is distinct from uncertain mass.
    #[serde(skip)]
    drop_projection_revision: Option<u64>,
    #[serde(skip)]
    drop_cursor: ground_drop::CursorBasis,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct ProjectedCustody {
    bandage: bool,
    cursor: bool,
    station: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum TradeCursor {
    #[default]
    Clear,
    Offered {
        id: u32,
        serial: NonZeroU32,
        weight_tenths: u32,
    },
    Uncertain,
}

impl Inventory {
    /// A local Titanium light estimate from the displayed inventory. A
    /// complete known set without an eligible source yields zero.
    /// Native eqgame.exe 0x474597 scans worn roots 0..21 in ascending order,
    /// choosing the first greatest rank (0x439546), then considers only
    /// types 9..=13 in top-level general slots 22..30, with the last winning.
    /// Children, ammo, cursor and bank do not participate in this scan.
    #[must_use]
    pub fn titanium_carried_light(&self) -> Option<u8> {
        const RANK: [u8; 16] = [0, 1, 2, 3, 6, 7, 8, 9, 10, 3, 7, 9, 4, 5, 4, 5];
        if !self.received() || self.stale() {
            return None;
        }
        let mut light = 0;
        let mut rank = 0;
        for (&InventorySlot(slot), item) in self.items.range(InventorySlot(0)..InventorySlot(30)) {
            if slot == 21 {
                continue;
            }
            let kind = item.rules.titanium_light?;
            let strength = *RANK.get(usize::from(kind))?;
            if slot < 21 {
                if strength > rank {
                    light = kind;
                    rank = strength;
                }
            } else if (9..=13).contains(&kind) {
                light = kind;
            }
        }
        Some(light)
    }

    /// Whether the view includes locally removed, unconfirmed drop custody.
    /// This retains mass evidence; it is not an action lock or a receipt.
    #[must_use]
    pub fn ground_drop_projected(&self) -> bool {
        !self.drop_mass.is_empty() || self.drop_mass_unknown
    }

    /// Whether this instance left by a drop and still weighs on the player.
    #[must_use]
    pub fn drop_weighs(&self, id: u32, serial: NonZeroU32) -> bool {
        self.drop_mass.contains_key(&(id, serial))
    }

    /// Whether a slot has escaped projection since its last covering record.
    /// Callers still require a current inventory and an item in that slot.
    #[must_use]
    pub fn custody_known(&self, slot: InventorySlot) -> bool {
        !self.projected_custody.contains_key(&slot) && !self.bandage_stock_uncertain(slot)
    }

    /// Whether what the player wears and carries is known as well as the
    /// official client knows it: the server supplied it, and every change
    /// made since has had its time to be refused.
    ///
    /// `EQEmu` confirms no successful move, so a slot moved into keeps its
    /// projected custody ([`Inventory::custody_known`]) until the server next
    /// sends it, which may be never. This asks for less: nothing predicted
    /// is still inside the refusal window, and no station or trade window, no
    /// drop and no bandage leaves open what a slot holds.
    #[must_use]
    pub fn moves_settled(&self) -> bool {
        self.received()
            && !self.stale()
            && !self.predicted()
            && self.unresolved_predictions() == 0
            && !self.station_moves_unconfirmed()
            && !self.handoff_returns_unsettled()
            && !self.ground_drop_projected()
            && self.bandage_stock_uncertain.is_empty()
    }

    /// Whether the visible Titanium cursor can take an ordinary station move.
    /// Ordered item moves update that projection. This does not establish
    /// received cursor placement or authorize destruction or a ground drop.
    #[must_use]
    pub fn projected_cursor_empty(&self) -> bool {
        self.projected_cursor_known()
            && !self
                .items
                .keys()
                .any(|&slot| slot == CURSOR || slot.is_in_cursor_bag())
    }

    /// Whether the visible Titanium cursor, empty or not, is all the server
    /// holds there: nothing waits behind it, and no destroy, drop or trade
    /// leaves it open.
    #[must_use]
    pub fn projected_cursor_known(&self) -> bool {
        self.received()
            && !self.stale()
            && self.destroyed.is_empty()
            && !self.cursor_projection_blocked
            && self.trade_cursor == TradeCursor::Clear
            && self.queued.is_empty()
    }

    /// An active self-bandage is awaiting stock evidence.
    #[must_use]
    pub const fn bandage_stock_pending(&self) -> bool {
        self.bandage_stock_pending
    }

    /// A retired bandage attempt may have spent stock in this slot or its bag contents.
    #[must_use]
    pub fn bandage_stock_uncertain(&self, slot: InventorySlot) -> bool {
        self.bandage_stock_uncertain
            .iter()
            .any(|&stock| stock == slot || stock.parent().is_some_and(|(parent, _)| parent == slot))
    }

    /// A moved station slot remains provisional, including an emptied place.
    #[must_use]
    pub fn station_moves_unconfirmed(&self) -> bool {
        self.projected_custody.keys().any(|slot| slot.is_world())
    }

    /// Whether the ordinary Titanium refusal window can retire any moves
    /// or a destroy, while keeping unresolved station transfers separate.
    #[must_use]
    pub fn has_settleable_moves(&self) -> bool {
        let station_pending = self.station_moves_unconfirmed();
        self.handoff_returns_settleable()
            || !self.destroyed.is_empty()
            || self.cursor_projection_blocked
            || self.weight_history_uncertain
            || !self.weight_rebased.is_empty()
            || self
                .stack_weight
                .as_ref()
                .is_some_and(stack_weight::StackWeightBound::active)
            || !self.equipment_uncertainty.is_empty()
            || self.unconfirmed.keys().any(|&slot| {
                !(station_pending
                    && self
                        .projected_custody
                        .get(&slot)
                        .is_some_and(|custody| custody.station))
            })
    }

    /// A station or trade route still holds carried weight or equipment
    /// uncertain until its window closes and the refusal window settles it.
    #[must_use]
    pub fn handoff_returns_unsettled(&self) -> bool {
        !self.station_carried.is_empty()
            || !self.station_equipment_uncertainty.is_empty()
            || self.trade_cursor != TradeCursor::Clear
    }

    /// A station or trade route whose window closed (station cleared or
    /// detached, trade slots empty). `EQEmu` sends what it hands back as item
    /// records in the same frame as the close, so once the refusal window
    /// passes after the close they have covered the slots they landed in.
    #[must_use]
    pub fn handoff_returns_settleable(&self) -> bool {
        (!self.station_moves_unconfirmed()
            && (!self.station_carried.is_empty() || !self.station_equipment_uncertainty.is_empty()))
            || (self.trade_cursor != TradeCursor::Clear && !self.trade_escrow_open())
    }

    /// Whether a trade or give window still holds, or is predicted to hold,
    /// anything.
    fn trade_escrow_open(&self) -> bool {
        self.items
            .keys()
            .chain(self.projected_custody.keys())
            .any(|slot| slot.is_in_trade())
    }

    /// A local move may have changed which carried slot supplies a bandage.
    #[must_use]
    pub fn bandage_placement_unconfirmed(&self) -> bool {
        !self.bandage_stock_uncertain.is_empty()
            || self
                .projected_custody
                .values()
                .any(|custody| custody.bandage)
    }

    /// Monotonic local revision used to reject stale UI intents.
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }
    /// Whether any contents include post-send predictions.
    #[must_use]
    pub const fn predicted(&self) -> bool {
        self.predicted || !self.destroyed.is_empty() || self.bandage_stock_pending
    }

    /// Number of local predictions with slots still awaiting server evidence.
    /// A covering update resolves only those slots, across all affected entries;
    /// it is not a positive acknowledgment of any individual move.
    #[must_use]
    pub fn unresolved_predictions(&self) -> usize {
        self.predictions.len()
    }

    /// Whether any unresolved stat-bearing equipment history may change item
    /// bonuses or a worn effect. Only explicitly decoded zero bonuses with known
    /// equipment rules and no worn effect are neutral. This includes intermediate
    /// moves: returning to the original slots does not clear an affecting history.
    /// Unversioned partial slot updates cannot retire it; a full snapshot or
    /// existing policy-driven settlement starts a new contribution baseline.
    /// False does not confirm inventory placement or establish carried weight.
    /// Callers must still require a received, non-stale inventory. An
    /// augmented item worn now is uncertain too, since what its augments add
    /// is not summed, and so is an unreadable one.
    #[must_use]
    pub fn equipment_stats_uncertain(&self) -> bool {
        // An augment's stats and effects are not summed yet (6.570 G2).
        self.items
            .iter()
            .any(|(slot, item)| slot.is_equipment() && (item.augmented() || item.is_unreadable()))
            || self.equipment_history_uncertain()
    }

    /// Whether moves not yet settled leave it open which items are worn: the
    /// part of [`Inventory::equipment_stats_uncertain`] that no worn item
    /// can answer for. As there, false says nothing by itself: callers must
    /// still require a received, non-stale inventory.
    #[must_use]
    pub fn equipment_history_uncertain(&self) -> bool {
        !self.equipment_uncertainty.is_empty()
            || !self.station_equipment_uncertainty.is_empty()
            || self
                .bandage_stock_uncertain
                .iter()
                .any(|slot| slot.is_equipment())
    }

    /// Slots changed by pending predictions and their contents before the first change.
    /// An empty origin is retained too: predicted removal or insertion is not confirmation.
    /// Origins remain until a covering server update, a settlement or a complete
    /// snapshot arrives. Authoritative consumption also removes a consumed item's
    /// traced origin without confirming independent moves.
    pub fn prediction_origins(
        &self,
    ) -> impl Iterator<Item = (InventorySlot, Option<&InventoryItem>)> {
        self.unconfirmed
            .iter()
            .map(|(slot, item)| (*slot, item.as_ref()))
    }

    /// Items ordered by their wire slot, including bag contents.
    #[must_use]
    pub const fn items(&self) -> &BTreeMap<InventorySlot, InventoryItem> {
        &self.items
    }

    /// The item in a slot, for an action on it; None for an empty slot. The
    /// one place an action is refused because the item could not be read.
    /// Whether a slot is taken is for [`Inventory::items`] to say, which
    /// holds such an item too.
    ///
    /// # Errors
    /// Refuses an item that could not be read, in words for the player.
    pub fn usable(&self, slot: InventorySlot) -> Result<Option<&InventoryItem>, &'static str> {
        match self.items.get(&slot) {
            Some(item) if item.is_unreadable() => {
                Err("That item could not be read, so it cannot be used")
            }
            item => Ok(item),
        }
    }

    /// Whether the server has supplied a complete snapshot.
    #[must_use]
    pub const fn received(&self) -> bool {
        self.received
    }

    /// Whether an unsupported or malformed update makes the displayed snapshot stale.
    #[must_use]
    pub const fn stale(&self) -> bool {
        self.stale || self.correcting
    }

    /// Whether a contradictory server update left other predicted slots unresolved.
    #[must_use]
    pub const fn awaiting_correction(&self) -> bool {
        self.correcting
    }

    /// Items waiting behind the cursor's, next first, each with its bag contents.
    pub fn queued(&self) -> impl Iterator<Item = &[InventoryItem]> {
        self.queued.iter().map(Vec::as_slice)
    }

    /// Applies a fully decoded update; a new snapshot replaces previous admission data.
    pub fn apply(&mut self, update: InventoryUpdate) {
        if let InventoryUpdate::LocalReplica(inventory) = update {
            *self = *inventory;
            return;
        }
        if let InventoryUpdate::GroundDropProjected(projection)
        | InventoryUpdate::GroundDropUncertain(projection) = &update
        {
            let repeated = self
                .drop_projection_revision
                .is_some_and(|revision| revision >= projection.revision);
            if self.cursor_revision > projection.revision || repeated {
                if matches!(update, InventoryUpdate::GroundDropUncertain(_)) {
                    self.stale = true;
                    self.drop_mass_unknown = true;
                    self.drop_fall_bound = None;
                }
                return;
            }
        }
        if matches!(&update, InventoryUpdate::Cursor(_)) {
            self.display_weight_forecast = false;
        }
        let drop_history = self.ground_drop_projected();
        self.revision = self.revision.wrapping_add(1);
        if self.ground_drop_projected() && ground_drop::unidentified_cursor_mutation(&update) {
            // A slot-only update can refer to an item that followed the
            // submitted one. Keep the last view and require a fresh snapshot.
            self.stale = true;
            return;
        }
        self.drop_fall_bound = None;
        self.retain_cursor_mass_before_change(&update);
        self.cover_drop_mass_instances(&update);
        let cursor_covered = match &update {
            InventoryUpdate::Snapshot(_)
            | InventoryUpdate::Prediction(_)
            | InventoryUpdate::DestroyCursor => true,
            InventoryUpdate::Set(items) => items.first().is_some_and(|item| item.slot == CURSOR),
            InventoryUpdate::Cursor(_) => !self.items.contains_key(&CURSOR),
            InventoryUpdate::Remove(slot) => *slot == CURSOR,
            _ => false,
        };
        let dropped = matches!(update, InventoryUpdate::GroundDropProjected(_));
        let received_cursor = self.observe_drop_cursor(&update);
        self.change(update);
        // Advance the local cursor view normally. Drop shadow mass retains
        // uncertainty about the server's current cursor independently.
        while !self.items.contains_key(&CURSOR) {
            let Some(next) = self.queued.pop_front() else {
                break;
            };
            // A received queue group supplies only this next item's identity.
            // Promotion neither acknowledges an earlier command nor requests Destroy.
            self.destroy_route = None;
            self.destroy_received_cursor = self.received()
                && !self.stale()
                && matches!(next.as_slice(), [item] if item.slot == CURSOR);
            self.rebase_arriving_items(&next);
            self.items
                .extend(next.into_iter().map(|item| (item.slot, item)));
            // Titanium 0x497ba9 clears the visible slot. Its next update
            // (0x499650) puts one waiting item there. Only that received
            // group supplies the identity for a new drop.
            if dropped && !self.stale {
                self.record_drop_cursor();
            }
        }
        // A correction under way concerns other slots, or ends with this
        // record; a drop waits for it either way.
        if received_cursor && !self.stale {
            self.record_drop_cursor();
        }
        // The drop serial exists only for positively eligible instances. Do
        // not add drop-history metadata to ordinary unoffered inventories.
        if cursor_covered
            && (self.cursor_revision != 0
                || matches!(self.drop_cursor, ground_drop::CursorBasis::Item(_)))
        {
            self.cursor_revision = self.revision;
        }
        self.finish_drop_weight(drop_history);
    }

    fn change(&mut self, update: InventoryUpdate) {
        if self.observe_destruction(&update) {
            return;
        }
        let returned = match update {
            InventoryUpdate::Remove(slot) => self.refused_station_pickup(slot),
            _ => None,
        };
        self.follow(update);
        if let Some(item) = returned {
            // The refused item never left the container.
            self.unconfirmed.remove(&item.slot);
            self.items.insert(item.slot, item);
            self.resolved();
        }
    }

    fn follow(&mut self, update: InventoryUpdate) {
        self.observe_stack_weight(&update);
        let arrival = self.rebase_cursor_arrival(&update);
        self.observe_rebased_weight(&update, arrival);
        self.retain_relocations(&update);
        match update {
            InventoryUpdate::BandageStockPending(pending) => {
                self.bandage_stock_pending = pending;
                if !pending {
                    self.bandage_stock_uncertain.clear();
                }
            }
            InventoryUpdate::BandageStockUncertain(slots) => {
                self.bandage_stock_pending = false;
                self.bandage_stock_uncertain.extend(slots);
            }
            InventoryUpdate::Prediction(items) => self.predict(items),
            InventoryUpdate::DestroyCursor => self.destroy_with_drop_mass(),
            InventoryUpdate::GroundDropProjected(drop) => self.project_ground_drop(drop),
            InventoryUpdate::GroundDropUncertain(drop) => self.project_uncertain_drop(drop),
            InventoryUpdate::GroundDropLanded(landed) => {
                self.drop_mass
                    .retain(|instance, _| !landed.contains(instance));
            }
            InventoryUpdate::LocalReplica(_) => unreachable!("replica handled before reduction"),
            InventoryUpdate::Consume { slot, charge } => {
                let spent_bandage = !charge
                    && self.bandage_stock_uncertain.contains(&slot)
                    && self.items.get(&slot).is_some_and(|item| {
                        item.rules.item_type == crate::bind_wound::BANDAGE
                            && item.stack_count != Some(0)
                    });
                let consumed = self
                    .items
                    .get(&slot)
                    .filter(|item| {
                        !charge
                            && !item.is_unreadable()
                            && item.stack_count.is_none()
                            && item.bag_slots == 0
                    })
                    .cloned();
                self.consume(slot, charge);
                if spent_bandage {
                    // An exact late deletion settles the same possible sources
                    // as an in-window deletion. No other stack was spent.
                    self.bandage_stock_uncertain.clear();
                } else if !charge {
                    self.bandage_stock_uncertain.remove(&slot);
                }
                self.reconcile_consumed(slot, consumed.as_ref());
            }
            InventoryUpdate::Snapshot(items) => self.replace_snapshot(items),
            InventoryUpdate::Set(items) => self.replace_items(items, arrival),
            InventoryUpdate::Cursor(items) => {
                self.station_cursor_return = None;
                let queued: usize = self.queued.iter().map(Vec::len).sum();
                if self.items.len() + queued + items.len() > 1024 {
                    self.stale = true;
                } else if self.items.contains_key(&CURSOR) {
                    self.queued.push_back(items);
                } else {
                    // Nothing was predicted into an empty cursor, so there is
                    // nothing here to confirm or contradict.
                    self.items
                        .extend(items.into_iter().map(|item| (item.slot, item)));
                }
            }
            InventoryUpdate::Remove(slot) => {
                if slot == CURSOR
                    && matches!(self.destroyed.as_slice(), [removed] if removed.origin.is_none())
                {
                    self.destroyed.clear();
                }
                if slot == CURSOR {
                    self.cursor_projection_blocked = false;
                    self.trade_cursor = TradeCursor::Clear;
                }
                self.cover_station_carried(slot);
                self.reconcile(slot, &[]);
                self.remove(slot);
            }
            InventoryUpdate::Used(slot) => self.use_up(slot),
            InventoryUpdate::Deduct { slot, quantity } => self.deduct(slot, quantity),
            InventoryUpdate::Unknown(slot) => self.mark_unknown(slot),
            InventoryUpdate::Invalidated => self.stale = true,
            InventoryUpdate::TradeEmptied => {
                self.items.retain(|slot, _| !slot.is_in_trade());
                self.projected_custody.retain(|slot, _| !slot.is_in_trade());
                // A prediction into a trade slot is resolved: the item is gone.
                self.unconfirmed.retain(|slot, _| !slot.is_in_trade());
                self.resolved();
            }
            InventoryUpdate::WorldEmptied | InventoryUpdate::WorldDetached => {
                self.items.retain(|slot, _| !slot.is_world());
                self.projected_custody.retain(|slot, _| !slot.is_world());
                for custody in self.projected_custody.values_mut() {
                    custody.station = false;
                }
                self.unconfirmed.retain(|slot, _| !slot.is_world());
                self.resolved();
            }
            InventoryUpdate::Settled => self.settle_predictions(),
        }
    }

    /// The item a server's delete takes back from an unconfirmed pickup out
    /// of a world container, still in its place.
    ///
    /// A pickup that would break a lore rule is refused by every server's
    /// `Client::SwapItem` with a delete of the destination and the
    /// duplicate-lore line; the item stays in the container (6.598 C7). This
    /// applies only when the deleted slot was empty before an unconfirmed
    /// prediction, now holds exactly what one unconfirmed world place held
    /// before, and that place is empty.
    fn refused_station_pickup(&self, slot: InventorySlot) -> Option<InventoryItem> {
        if slot.is_world() || !matches!(self.unconfirmed.get(&slot), Some(None)) {
            return None;
        }
        let held = self.items.get(&slot)?;
        let mut places = self.unconfirmed.iter().filter_map(|(place, before)| {
            before.as_ref().filter(|before| {
                place.is_world()
                    && !self.items.contains_key(place)
                    && prediction::same_item(before, held)
            })
        });
        let item = places.next()?;
        places.next().is_none().then(|| item.clone())
    }

    fn settle_predictions(&mut self) {
        let station_pending = self.station_moves_unconfirmed();
        // An unrefused destroy took the item: `EQEmu` deletes it without a
        // record and refuses only by resending the cursor.
        self.destroyed.clear();
        self.cursor_projection_blocked = false;
        if let Some(route) = &mut self.destroy_route {
            route.weight_uncertain_before = false;
        }
        self.unconfirmed.retain(|slot, _| {
            station_pending
                && self
                    .projected_custody
                    .get(slot)
                    .is_some_and(|custody| custody.station)
        });
        if !station_pending {
            // The station cleared or detached a refusal window ago: what it
            // returned or produced came as item records covering their slots.
            self.station_carried.clear();
            self.station_equipment_uncertainty.clear();
            self.station_cursor_return = None;
        }
        if !self.trade_escrow_open() {
            // A handed-back item arrives with the window's close as its own
            // record; one the receiver kept is not coming back.
            self.trade_cursor = TradeCursor::Clear;
        }
        self.equipment_uncertainty.clear();
        self.weight_rebased.clear();
        self.weight_history_uncertain = false;
        self.display_weight_forecast = false;
        self.stack_weight = None;
        self.resolved();
    }

    fn replace_items(&mut self, items: Vec<InventoryItem>, arrival: bool) {
        let additional = items
            .iter()
            .filter(|item| !self.items.contains_key(&item.slot))
            .count();
        if self.items.len() + additional > 1024 {
            self.stale = true;
            return;
        }
        if let Some(root) = items.first() {
            if root.slot == CURSOR {
                self.cursor_projection_blocked = false;
                self.trade_cursor = TradeCursor::Clear;
            } else {
                self.cover_returned_cursor_instance(root);
            }
            if arrival {
                self.cover_arrival(root.slot);
            } else {
                self.reconcile(root.slot, &items);
            }
            self.cover_station_carried(root.slot);
            self.remove(root.slot);
        }
        for item in items {
            self.items.insert(item.slot, item);
        }
    }

    /// Replaces every inventory baseline with a complete received snapshot.
    fn replace_snapshot(&mut self, items: Vec<InventoryItem>) {
        self.destroyed.clear();
        self.destroy_route = None;
        self.destroy_received_cursor = false;
        self.drop_mass.clear();
        self.drop_projection_revision = None;
        self.drop_mass_unknown = false;
        self.drop_fall_bound = None;
        self.items = items.into_iter().map(|item| (item.slot, item)).collect();
        self.queued.clear();
        self.received = true;
        self.predicted = false;
        self.stale = false;
        self.unconfirmed.clear();
        self.predictions.clear();
        self.projected_custody.clear();
        self.cursor_projection_blocked = false;
        self.trade_cursor = TradeCursor::Clear;
        self.station_carried.clear();
        self.station_cursor_return = None;
        self.bandage_stock_pending = false;
        self.bandage_stock_uncertain.clear();
        self.equipment_uncertainty.clear();
        self.station_equipment_uncertainty.clear();
        self.weight_rebased.clear();
        self.weight_history_uncertain = false;
        self.display_weight_forecast = false;
        self.stack_weight = None;
        self.correcting = false;
    }

    /// The server changed what `slot` holds in a way this projection cannot
    /// follow. Only that slot is in doubt, so only it is withheld, taken by
    /// an unreadable item until the server names its contents. An item known
    /// there keeps its name and its weight, which using it up only lowers.
    fn mark_unknown(&mut self, slot: InventorySlot) {
        if slot == CURSOR || slot.is_in_cursor_bag() || !(slot.is_held() || slot.is_world()) {
            // More may wait behind the cursor's item, and a drop or a destroy
            // may still be out: which item this was about is not known.
            self.stale = true;
            return;
        }
        let mut unknown = InventoryItem::unreadable(slot, "what is left of it is not known");
        if let Some(item) = self.items.remove(&slot) {
            unknown.details.id = item.details.id;
            unknown.details.icon = item.details.icon;
            if item.weight_known() && !item.augmented() {
                unknown.set_unreadable_weight(item.details.weight_tenths);
            }
            unknown.details.name = item.details.name;
        }
        self.items.insert(slot, unknown);
    }

    /// Units the server took from `slot` without an item update.
    fn deduct(&mut self, slot: InventorySlot, quantity: u32) {
        if !self.items.contains_key(&slot) {
            // The server took something this projection does not have.
            self.mark_unknown(slot);
            return;
        }
        // The server took what it held there, and this projection has an
        // item there too: a prediction that put it there was right.
        for covered in self.covered(slot) {
            self.unconfirmed.remove(&covered);
        }
        self.resolved();
        match self.items.get_mut(&slot) {
            Some(item) if item.stack_count.is_some_and(|count| count > quantity) => {
                item.stack_count = item.stack_count.map(|count| count - quantity);
            }
            _ => self.spend_last(slot),
        }
    }

    /// A charge, or one unit of a stack or the whole item, the server took
    /// from `slot`.
    fn consume(&mut self, slot: InventorySlot, charge: bool) {
        match self.items.get_mut(&slot) {
            Some(item) if charge => {
                if item.charges > 0 {
                    item.charges -= 1;
                }
            }
            Some(item) if item.stack_count.is_some_and(|count| count > 1) => {
                item.stack_count = item.stack_count.map(|count| count - 1);
            }
            Some(_) => self.spend_last(slot),
            None if charge => self.mark_unknown(slot),
            None => (),
        }
    }

    /// The server used up the last of what `slot` holds, as far as this
    /// projection knows. How much an unreadable item holds it does not know,
    /// so that one stays until the server names the slot's contents: an empty
    /// slot would let a move go onto what is left.
    fn spend_last(&mut self, slot: InventorySlot) {
        if !self
            .items
            .get(&slot)
            .is_some_and(InventoryItem::is_unreadable)
        {
            self.remove(slot);
        }
    }

    /// A unit or charge the server used up from the item in `slot`, which
    /// stays there.
    fn use_up(&mut self, slot: InventorySlot) {
        match self.items.get_mut(&slot) {
            Some(item) => match item.stack_count {
                Some(count) if count > 1 => item.stack_count = Some(count - 1),
                // The server kept a stack this projection counts as one.
                Some(_) => self.mark_unknown(slot),
                None if item.charges > 0 => item.charges -= 1,
                None => (),
            },
            // The server used up what this projection does not have.
            None => self.mark_unknown(slot),
        }
    }

    /// Replays accumulated pre-admission state without mistaking partial data for a snapshot.
    #[must_use]
    pub fn admission_updates(&self) -> Vec<InventoryUpdate> {
        if self.ground_drop_projected() || !self.destroyed.is_empty() {
            return vec![InventoryUpdate::LocalReplica(Box::new(self.clone()))];
        }
        let mut updates = if self.received {
            vec![InventoryUpdate::Snapshot(
                self.items.values().cloned().collect(),
            )]
        } else {
            self.items
                .values()
                .cloned()
                .map(|item| InventoryUpdate::Set(vec![item]))
                .collect()
        };
        updates.extend(self.queued.iter().cloned().map(InventoryUpdate::Cursor));
        if self.stale() {
            updates.push(InventoryUpdate::Invalidated);
        }
        updates
    }

    fn remove(&mut self, slot: InventorySlot) {
        let outside = |key: InventorySlot| {
            key != slot && key.parent().is_none_or(|(parent, _)| parent != slot)
        };
        self.items.retain(|key, _| outside(*key));
        self.projected_custody.retain(|key, _| outside(*key));
        self.bandage_stock_uncertain.retain(|key| outside(*key));
    }

    fn cover_station_carried(&mut self, root: InventorySlot) {
        if root == CURSOR {
            self.station_cursor_return = None;
        }
        let outside = |slot: InventorySlot| {
            slot != root && slot.parent().is_none_or(|(parent, _)| parent != root)
        };
        self.station_carried.retain(|&slot| outside(slot));
        self.station_equipment_uncertainty
            .retain(|&slot| outside(slot));
    }

    fn cover_returned_cursor_instance(&mut self, root: &InventoryItem) {
        if !root.slot.is_carried()
            || self.items.contains_key(&CURSOR)
            || !self.queued.is_empty()
            || root.stack_count.is_some()
            || root.bag_slots != 0
        {
            return;
        }
        let Some(serial) = root.rules.ground_drop_serial else {
            return;
        };
        let id = root.details.id;
        if matches!(self.trade_cursor, TradeCursor::Offered { id: offered, serial: sent, .. }
            if (offered, sent) == (id, serial))
        {
            self.trade_cursor = TradeCursor::Clear;
        } else if self.station_cursor_return == Some((id, serial)) {
            // EQEmu can return an ingredient straight to a pack slot on
            // close. The receipt covers this cursor route, not other moves.
            self.cover_station_carried(CURSOR);
        } else {
            return;
        }
        self.projected_custody.remove(&CURSOR);
        self.unconfirmed.remove(&CURSOR);
        self.resolved();
    }

    /// A slot update confirms only that slot and its serialized container contents.
    /// Contradictions freeze new moves until every outstanding slot is authoritative
    /// or settled.
    fn reconcile(&mut self, root: InventorySlot, authoritative: &[InventoryItem]) {
        if root != CURSOR
            && self.projected_custody.iter().any(|(&slot, custody)| {
                // Past its refusal window the move was made, and a record is
                // only what became of the slot since.
                custody.cursor
                    && self.unconfirmed.contains_key(&slot)
                    && (slot == root || slot.parent().is_some_and(|(parent, _)| parent == root))
                    && !InventoryItem::same_slot_contents(
                        self.items.get(&slot),
                        authoritative.iter().find(|item| item.slot == slot),
                    )
            })
        {
            self.cursor_projection_blocked = true;
        }
        for slot in self.covered(root) {
            let actual = authoritative.iter().find(|item| item.slot == slot);
            if !InventoryItem::same_slot_contents(self.items.get(&slot), actual) {
                self.correcting = true;
            }
            self.unconfirmed.remove(&slot);
        }
        self.resolved();
    }

    /// Unconfirmed slots a server update for `root` covers: the slot and its
    /// container contents.
    fn covered(&self, root: InventorySlot) -> Vec<InventorySlot> {
        self.unconfirmed
            .keys()
            .copied()
            .filter(|slot| *slot == root || slot.parent().is_some_and(|(parent, _)| parent == root))
            .collect()
    }

    /// Ends a correction once no prediction is left unconfirmed.
    fn resolved(&mut self) {
        // Evidence is slot-specific and may arrive out of order. Retain the
        // original prediction order without guessing which move was accepted.
        for prediction in &mut self.predictions {
            prediction.retain(|slot| self.unconfirmed.contains_key(slot));
        }
        self.predictions.retain(|prediction| !prediction.is_empty());
        self.predicted = !self.unconfirmed.is_empty() || !self.destroyed.is_empty();
        if !self.predicted {
            self.correcting = false;
            self.weight_rebased.clear();
            self.stack_weight = None;
        } else if self.destroyed.is_empty() && self.only_station_transfers_unconfirmed() {
            // A station's places are never echoed while it stays open, so
            // they stay unconfirmed until it closes (`station_moves_unconfirmed`).
            // They cannot hold a correction open: the slots it was about are
            // settled, as `has_settleable_moves` already treats them.
            self.correcting = false;
        }
    }

    /// Whether every unconfirmed slot is an open station's own transfer.
    fn only_station_transfers_unconfirmed(&self) -> bool {
        self.station_moves_unconfirmed()
            && self.unconfirmed.keys().all(|slot| {
                self.projected_custody
                    .get(slot)
                    .is_some_and(|custody| custody.station)
            })
    }
}

/// What the player does with the items they carry. Each arrives under one
/// [`Stamp`](crate::stamp::Stamp) in a [`Stamped`](crate::stamp::Stamped)
/// envelope, and each grows stale with age: none is replayed after a stall.
#[derive(Clone, Debug, PartialEq)]
pub enum InventoryCommand {
    /// Activate the click effect on a current carried or equipped item.
    Use(ItemUse),
    /// Use the item a potion belt slot names, as an item click from the
    /// first slot the player wears or carries it in (6.568).
    UseBelt(crate::bandolier::BeltUse),
    /// Move an inventory item using the admitted session state.
    Move(InventoryMove),
    /// Explicitly destroy the confirmed whole cursor item or stack.
    Destroy(Box<InventoryDestroy>),
    /// Drop the exact current ordinary cursor item into the zone.
    Drop(Box<InventoryDrop>),
}

impl InventoryCommand {
    /// The command's name, without any payload, for diagnostics.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Use(_) => "UseItem",
            Self::UseBelt(_) => "UseBeltItem",
            Self::Move(_) => "MoveInventory",
            Self::Destroy(_) => "DestroyItem",
            Self::Drop(_) => "DropItem",
        }
    }
}

mod arrivals;
mod prediction;
mod stack_weight;

#[cfg(test)]
pub(crate) mod tests;
#[cfg(test)]
mod unreadable_tests;

/// What became of an item request, for one admission in an
/// [`Admitted`](crate::stamp::Admitted) envelope.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum InventoryAnswer {
    /// Local item-use validation/submission result, not proof that its effect landed.
    ItemUse {
        /// Caller-generated correlation ID.
        request_id: u64,
        /// None means transport submission succeeded; otherwise a local rejection.
        error: Option<String>,
        /// The installed client's own line for a rejection (`eqstr_us.txt`),
        /// where the program says one.
        string_id: Option<u32>,
    },
    /// Result of local validation and transport submission, not a server acknowledgment.
    Action {
        /// Inventory revision the request referenced.
        revision: u64,
        /// Local projection identity echoed from the request, never a wire ACK.
        sequence: Option<MoveSequence>,
        /// The worker's post-send prediction, applied exactly once by the host.
        /// None on refusal. This replaces a separate Inventory prediction event.
        update: Option<InventoryUpdate>,
        /// Validation failure; None means the request was handed to transport.
        error: Option<String>,
    },
}
