//! The player's bandolier sets and potion belt on Titanium: the profile's
//! copy told at each admission (6.559), and the player's saving and
//! clearing of a set and setting and clearing of a belt slot (6.564), and
//! the swap to a set (6.566). No use from the belt is sent from here.
//!
//! Stock `EQEmu` answers none of the four (`Client::CreateBandolier`,
//! `Client::RemoveBandolier`, `Client::Handle_OP_PotionBelt`), so after
//! each send the session changes its own copy the way the server changes
//! its copy, and tells the host the whole new set list or belt. That is the
//! session's mirror; the next admission's profile is the server's word.
//!
//! The server bounds neither the set nor the name, and stores any item
//! number its item table has without asking whether the player holds it.
//! The session sends only sets and belt slots 1 to 4, names of 1 to 31
//! plain letters, and a belt item the player wears or carries that is a
//! potion or made for the belt.
//!
//! A swap moves up to eight items and the server tells the client none of
//! the moves (`Client::SetBandolier`). The session works out every one
//! ([`bandolier::swap()`]) and applies them as its prediction, settled as an
//! ordinary move is, or refuses and sends nothing.
//!
//! Every Titanium server tells the profile's copy. Stock `EQEmu` alone
//! takes the sets' commands; the belt's wait for their own live rows.
use super::{
    actions,
    feature::{Feature, Handled, NotDone, Out, Refused, World},
    inventory::REFUSAL_WINDOW,
    ClientCommand, ClientEvent,
};
use anyhow::Result;
use eq_network_game::bandolier::BandolierCommand;
use eq_network_game::{
    bandolier::{self, BandolierSet, BeltItem, BELT_SLOTS, SETS, WEAPON_SLOTS},
    inventory::{Inventory, InventoryItem, InventorySlot, InventoryUpdate},
    message::Message,
    request::Request,
    world::WorldEvent,
};
use std::{collections::BTreeMap, time::Instant};

/// What lets this feature, and no other, write its part of the shared world.
pub(super) struct Owner(());

/// This feature's token for [`super::feature::Owned::write`].
const OWNER: Owner = Owner(());

/// What a swap sent changed, for as long as the server may refuse it.
///
/// A swap goes only from an inventory known to match the server's, so the
/// server makes the moves the session predicts, with one exception: inside
/// the `Character:BandolierSwapDelay` of a server that sets one, it makes
/// none and sends every item the player holds again
/// (`Client::SendTopLevelInventory`), saying nothing of the empty slots.
#[derive(Debug)]
struct Swapped {
    at: Instant,
    /// The inventory's revision right after the swap.
    revision: u64,
    changed: BTreeMap<InventorySlot, Changed>,
}

/// What a slot held before a swap that changed it, and after.
#[derive(Debug)]
struct Changed {
    before: Option<InventoryItem>,
    after: Option<InventoryItem>,
}

impl Swapped {
    /// Whether a refusal of it may still arrive.
    fn pending(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.at) < REFUSAL_WINDOW
    }
}

/// The first of these swaps, oldest first, that a record shows the server
/// did not make. It sends no item for one it makes.
///
/// A record of what the last swap to change its slot put there says nothing
/// new. Any other is held against what each swap found there, the newest
/// first: an older one may have found the same item in the same place.
fn refused_by(swaps: &[Swapped], record: &InventoryItem, now: Instant) -> Option<usize> {
    let shows = |held: &Option<InventoryItem>| {
        InventoryItem::same_slot_contents(held.as_ref(), Some(record))
    };
    let mut changes = swaps
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, swap)| swap.pending(now))
        .filter_map(|(place, swap)| Some((place, swap.changed.get(&record.slot)?)))
        .peekable();
    if shows(&changes.peek()?.1.after) {
        return None;
    }
    changes
        .find(|(_, changed)| shows(&changed.before))
        .map(|(place, _)| place)
}

/// The inventory with every slot these swaps changed, oldest first, as it was
/// before the first of them that changed it.
fn undone(swaps: Vec<Swapped>, inventory: &Inventory) -> Vec<InventoryItem> {
    let mut before = BTreeMap::new();
    for (slot, changed) in swaps.into_iter().flat_map(|swap| swap.changed) {
        before.entry(slot).or_insert(changed.before);
    }
    inventory
        .items()
        .values()
        .filter(|item| !before.contains_key(&item.slot))
        .cloned()
        .chain(before.values().flatten().cloned())
        .collect()
}

/// The program's line for a swap that finds no room for what it takes off.
const NO_ROOM: u32 = 9342;
/// Why a set is not saved yet.
const SAVE_WAITS: &str = "Wait until your inventory is known to save a set.";
/// Why nothing is sent while the profile's copy could not be read.
const UNKNOWN: &str = "Your bandolier could not be read; it is read again when you zone.";

type Sets = [Option<BandolierSet>; SETS];
type Belt = [Option<BeltItem>; BELT_SLOTS];

/// What the session knows of the sets and the belt at this admission.
#[derive(Debug, Default)]
enum Known {
    /// No profile has said.
    #[default]
    Unread,
    /// The profile's copy could not be read.
    Unknown,
    /// The profile's copy, changed by what the session sent since.
    Read { sets: Box<Sets>, belt: Box<Belt> },
}

/// Which commands a server takes, each once its live rows pass.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Offered {
    /// Sets saved and cleared.
    pub(super) sets: bool,
    /// Swaps to a set.
    pub(super) swap: bool,
    /// Belt slots set and cleared.
    pub(super) belt: bool,
}

/// Tells the profile's sets and belt, and where offered, saves and clears
/// a set, swaps to one, and sets and clears a belt slot.
#[derive(Debug, Default)]
pub(super) struct Bandolier {
    known: Known,
    offered: Offered,
    /// The swaps the server may still refuse, oldest first.
    swapped: Vec<Swapped>,
    /// Parts of the profile heard before the other.
    staged_sets: Option<Box<Sets>>,
    staged_belt: Option<Box<Belt>>,
}

impl Bandolier {
    /// Tells the profile's copy and takes no command.
    pub(super) fn reading() -> Self {
        Self::default()
    }

    /// Takes the commands `offered` names.
    pub(super) fn sending(offered: Offered) -> Self {
        Self {
            offered,
            ..Self::default()
        }
    }

    /// Records what a message says of the sets and the belt, and shows
    /// the belt to the other features (6.568 B1).
    fn hear(&mut self, message: &Message, world: &mut World) {
        let before = std::mem::discriminant(&self.known);
        let changed = self.heard(message);
        if changed || std::mem::discriminant(&self.known) != before {
            self.show_belt(world);
        }
    }

    /// The belt the other features read: this feature's copy, or `None`.
    fn show_belt(&self, world: &mut World) {
        *world.belt.write(&OWNER) = match &self.known {
            Known::Read { belt, .. } => Some(belt.clone()),
            Known::Unread | Known::Unknown => None,
        };
    }

    /// Records what a message says; whether the copy changed.
    fn heard(&mut self, message: &Message) -> bool {
        match message {
            Message::Event(WorldEvent::Bandoliers(sets)) => {
                self.staged_sets = Some(sets.clone());
            }
            Message::Event(WorldEvent::PotionBelt(belt)) => {
                self.staged_belt = Some(belt.clone());
            }
            Message::Event(WorldEvent::BandoliersUnknown) => {
                self.known = Known::Unknown;
                self.staged_sets = None;
                self.staged_belt = None;
                return true;
            }
            _ => return false,
        }
        // The profile tells the sets, then the belt.
        if let (Some(sets), Some(belt)) = (&self.staged_sets, &self.staged_belt) {
            self.known = Known::Read {
                sets: sets.clone(),
                belt: belt.clone(),
            };
            self.staged_sets = None;
            self.staged_belt = None;
            return true;
        }
        false
    }

    fn save(
        command: &ClientCommand,
        set: u8,
        name: &str,
        sets: &mut Sets,
        known: bool,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Result<bool, NotDone> {
        if let Err(error) = bandolier::save(set, name) {
            return refused(command, &format!("Choose {error}."), out);
        }
        let inventory = &world.inventory;
        if !known {
            return refused(command, SAVE_WAITS, out);
        }
        out.request(&Request::SaveBandolier {
            set,
            name: name.to_owned(),
        })?;
        // The server copies the set's name, and the id, icon and name of
        // what is worn in each weapon slot, an empty slot as nothing
        // (`Client::CreateBandolier`).
        sets[usize::from(set)] = Some(BandolierSet {
            name: name.to_owned(),
            items: WEAPON_SLOTS.map(|slot| inventory.items().get(&slot).map(belt_item)),
        });
        Ok(true)
    }

    /// Sends the swap to `set` when every move it makes is known, and
    /// applies them as the session's prediction.
    fn swap(
        command: &ClientCommand,
        set: u8,
        sets: &Sets,
        known: bool,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<Option<Swapped>, NotDone> {
        if let Err(error) = bandolier::swap_to(set) {
            return refused(command, &format!("Choose {error}."), out).map(|_| None);
        }
        let Some(chosen) = &sets[usize::from(set)] else {
            return refused(command, "That set is empty.", out).map(|_| None);
        };
        // The program tests for no stun, cast, trade, merchant or container
        // (0x4bf5ba). Whatever these leave open of the inventory, `known`
        // and `actions::needs` wait for. The dead hold nothing to swap.
        if world.lifecycle.is_dead() {
            return refused(command, "You can't swap sets now.", out).map(|_| None);
        }
        if !known {
            return refused(command, bandolier::SWAP_WAITS, out).map(|_| None);
        }
        let items = match bandolier::swap(chosen, &world.inventory) {
            Ok(items) => items,
            Err(reason) => {
                let line = (reason == bandolier::NO_ROOM).then_some(NO_ROOM);
                actions::refuse_officially(command, (reason, line), out.log)?;
                return Ok(None);
            }
        };
        out.request(&Request::SwapBandolier(set))?;
        // The server sends no item updates for the swap; its own moves are
        // settled by silence as an ordinary move's are.
        let held = world.inventory.items().clone();
        super::inventory::change(InventoryUpdate::Prediction(items), world, out)?;
        let after = world.inventory.items();
        let changed = held
            .keys()
            .chain(after.keys())
            .filter(|slot| !InventoryItem::same_slot_contents(held.get(slot), after.get(slot)))
            .map(|slot| {
                let [before, after] = [held.get(slot).cloned(), after.get(slot).cloned()];
                (*slot, Changed { before, after })
            })
            .collect();
        Ok(Some(Swapped {
            at: out.now,
            revision: world.inventory.revision(),
            changed,
        }))
    }

    fn clear(
        command: &ClientCommand,
        set: u8,
        sets: &mut Sets,
        out: &mut Out<'_, '_>,
    ) -> Result<bool, NotDone> {
        if let Err(error) = bandolier::clear(set) {
            return refused(command, &format!("Choose {error}."), out);
        }
        let held = &mut sets[usize::from(set)];
        if held.is_none() {
            return refused(command, "That set is already empty.", out);
        }
        out.request(&Request::ClearBandolier(set))?;
        // The server empties the name and each item's number and icon; the
        // item names it leaves are no item (`Client::RemoveBandolier`).
        *held = None;
        Ok(true)
    }

    fn set_belt(
        command: &ClientCommand,
        (slot, item_id): (u8, u32),
        belt: &mut Belt,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Result<bool, NotDone> {
        if let Err(error) = bandolier::set_belt(slot, item_id) {
            return refused(command, &format!("Choose {error}."), out);
        }
        let inventory = &world.inventory;
        if !inventory.received() || inventory.stale() {
            return refused(
                command,
                "Wait until your inventory is known to fill the belt.",
                out,
            );
        }
        // Worn, or in the packs and their bags: never the cursor, nor
        // either bank (inferred, R49-45 c).
        let Some(item) = inventory.items().values().find(|item| {
            item.details.id == item_id
                && (item.slot.is_equipment() || item.slot.is_carried())
                && inventory.custody_known(item.slot)
        }) else {
            return refused(command, "You do not carry that item.", out);
        };
        if item.rules.item_type != bandolier::POTION && !item.rules.potion_belt {
            return refused(command, "Only a potion goes on the belt.", out);
        }
        out.request(&Request::SetPotionBelt { slot, item_id })?;
        // The server takes the id, icon and name from its own item record
        // (`Client::Handle_OP_PotionBelt`); the session from the one it holds.
        belt[usize::from(slot)] = Some(belt_item(item));
        Ok(true)
    }

    fn clear_belt(
        command: &ClientCommand,
        slot: u8,
        belt: &mut Belt,
        out: &mut Out<'_, '_>,
    ) -> Result<bool, NotDone> {
        let Some(held) = belt.get_mut(usize::from(slot)) else {
            return refused(command, "Choose a belt slot from 1 to 4.", out);
        };
        let Some(item) = held else {
            return refused(command, "That belt slot is already empty.", out);
        };
        out.request(&Request::ClearPotionBelt {
            slot,
            item_id: item.item_id,
        })?;
        *held = None;
        Ok(true)
    }
}

/// What a set or the belt keeps of an item.
fn belt_item(item: &InventoryItem) -> BeltItem {
    BeltItem {
        item_id: item.details.id,
        icon: item.details.icon.unwrap_or(0),
        name: item.details.name.clone(),
    }
}

/// Refuses in the session's words; nothing was sent.
fn refused(command: &ClientCommand, reason: &str, out: &mut Out<'_, '_>) -> Result<bool, NotDone> {
    actions::refuse(command, reason, out.log)?;
    Ok(false)
}

impl Feature for Bandolier {
    fn capabilities(&self) -> Vec<crate::world::Capability> {
        [
            (self.offered.sets, crate::world::Capability::Bandoliers),
            (self.offered.swap, crate::world::Capability::BandolierSwap),
            (self.offered.belt, crate::world::Capability::PotionBelt),
        ]
        .into_iter()
        .filter_map(|(offered, capability)| offered.then_some(capability))
        .collect()
    }

    fn hears(&self, message: &Message, _world: &World) -> bool {
        matches!(
            message,
            Message::Event(
                WorldEvent::Bandoliers(_)
                    | WorldEvent::PotionBelt(_)
                    | WorldEvent::BandoliersUnknown
            )
        )
    }

    fn admit(&mut self, message: &Message, world: &mut World, _now: Instant) -> Result<()> {
        self.hear(message, world);
        Ok(())
    }

    fn admitted(&mut self, _world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        // The zone's own inventory replaces what any swap predicted.
        self.swapped.clear();
        match &self.known {
            Known::Unread => Ok(()),
            Known::Unknown => out
                .log
                .send(ClientEvent::World(WorldEvent::BandoliersUnknown)),
            Known::Read { sets, belt } => {
                out.log
                    .send(ClientEvent::World(WorldEvent::Bandoliers(sets.clone())))?;
                out.log
                    .send(ClientEvent::World(WorldEvent::PotionBelt(belt.clone())))
            }
        }
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        let ClientCommand::Bandolier(stamped) = command else {
            return false;
        };
        match stamped.command {
            BandolierCommand::Save { .. } | BandolierCommand::Clear { .. } => self.offered.sets,
            BandolierCommand::Swap { .. } => self.offered.swap,
            BandolierCommand::SetPotion { .. } | BandolierCommand::ClearPotion { .. } => {
                self.offered.belt
            }
        }
    }

    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        let ClientCommand::Bandolier(stamped) = command else {
            return Ok(());
        };
        // The server confirms no move. One that has had its time to be
        // refused is made.
        let known = world.inventory.moves_settled();
        let Known::Read { sets, belt } = &mut self.known else {
            return Err(Refused::because(UNKNOWN).into());
        };
        if let BandolierCommand::Swap { set, .. } = &stamped.command {
            // Another swap may follow a swap at once, if nothing has changed
            // since: a refusal undoes the refused swap and those after it. A
            // save may not, as nothing would tell what the server then saved.
            let known = known
                || self
                    .swapped
                    .last()
                    .is_some_and(|swapped| swapped.revision == world.inventory.revision());
            if let Some(swapped) = Self::swap(command, *set, sets, known, world, out)? {
                self.swapped.retain(|earlier| earlier.pending(out.now));
                self.swapped.push(swapped);
            }
            return Ok(());
        }
        let (sent, event) = match &stamped.command {
            BandolierCommand::Save { set, name, .. } => (
                Self::save(command, *set, name, sets, known, world, out)?,
                WorldEvent::Bandoliers(sets.clone()),
            ),
            BandolierCommand::Clear { set, .. } => (
                Self::clear(command, *set, sets, out)?,
                WorldEvent::Bandoliers(sets.clone()),
            ),
            BandolierCommand::SetPotion { slot, item_id, .. } => (
                Self::set_belt(command, (*slot, *item_id), belt, world, out)?,
                WorldEvent::PotionBelt(belt.clone()),
            ),
            BandolierCommand::ClearPotion { slot, .. } => (
                Self::clear_belt(command, *slot, belt, out)?,
                WorldEvent::PotionBelt(belt.clone()),
            ),
            BandolierCommand::Swap { .. } => return Ok(()),
        };
        if sent {
            if matches!(event, WorldEvent::PotionBelt(_)) {
                self.show_belt(world);
            }
            out.log.send(ClientEvent::World(event))?;
        }
        Ok(())
    }

    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        // The zone tells the host these itself once the player is in.
        self.hear(message, world);
        // The inventory's own feature has applied the records by now.
        if let Message::Event(WorldEvent::Inventory(InventoryUpdate::Set(records))) = message {
            // A later swap was worked out from the refused one's result, so
            // it goes too, and the records are held against what is left.
            let mut made = self.swapped.len();
            while let Some(refused) = records
                .iter()
                .find_map(|record| refused_by(&self.swapped[..made], record, out.now))
            {
                made = refused;
            }
            if made < self.swapped.len() {
                let items = undone(self.swapped.split_off(made), &world.inventory);
                super::inventory::change(InventoryUpdate::Prediction(items), world, out)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
