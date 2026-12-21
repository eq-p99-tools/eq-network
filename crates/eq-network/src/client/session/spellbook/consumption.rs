//! Correlates a confirmed book insertion with its subsequent cursor removal.
use super::BookIntent;
use eq_network_game::{
    inventory::{Inventory, InventorySlot, InventoryUpdate},
    spells::SpellUpdate,
};
use std::time::Instant;

#[derive(Default)]
pub(super) struct ScribeConsumption(Option<Receipt>);

struct Receipt {
    revision: u64,
    book_slot: u32,
    spell_id: u32,
    /// When the server confirmed the scribe; its cursor removal follows.
    confirmed: Option<std::time::Instant>,
    /// The scribe's reply did not come in time, so the receipt no longer
    /// holds the cursor; it stays only to read a late answer.
    timed_out: bool,
}

/// How long a confirmed scribe waits for the cursor removal that follows it.
const REMOVAL_WINDOW: std::time::Duration = std::time::Duration::from_secs(5);

impl ScribeConsumption {
    /// Records only a validated request that transport has accepted.
    pub fn sent(&mut self, intent: &BookIntent) {
        if let BookIntent::Scribe {
            revision,
            slot,
            spell_id,
        } = *intent
        {
            self.0 = Some(Receipt {
                revision,
                book_slot: u32::from(slot),
                spell_id,
                confirmed: None,
                timed_out: false,
            });
        }
    }

    /// Requires both the exact book update and the outstanding edit's
    /// confirmation, or, for a scribe that timed out, the exact book update
    /// alone: the server's late word that its cursor removal follows.
    pub fn observe(&mut self, update: &SpellUpdate, edit_confirmed: bool, now: Instant) {
        if let Some(receipt) = self.0.as_mut() {
            if (edit_confirmed || receipt.timed_out)
                && receipt.confirmed.is_none()
                && matches!(update, SpellUpdate::Slot { slot, spell_id, mode: 0 }
                if *slot == receipt.book_slot && *spell_id == receipt.spell_id)
            {
                receipt.confirmed = Some(now);
            }
        }
    }

    /// The server refused the scribe before touching the cursor, so its
    /// scroll stays where it is and nothing will consume it.
    pub fn refused(&mut self) {
        self.0.take_if(|receipt| receipt.confirmed.is_none());
    }

    /// The scribe of this spell into this book slot went unanswered: its
    /// receipt stops holding the cursor (recording checklist 6.462). Any
    /// other custody is left as it is.
    pub fn timed_out(&mut self, book_slot: u32, spell_id: u32) {
        if let Some(receipt) = self.0.as_mut().filter(|receipt| {
            receipt.confirmed.is_none()
                && receipt.book_slot == book_slot
                && receipt.spell_id == spell_id
        }) {
            receipt.timed_out = true;
        }
    }

    /// Whether a confirmed scribe still waits for its cursor removal. The
    /// server confirms first and removes the scroll next, so moving items in
    /// between would move a scroll it has already consumed.
    pub fn awaiting_cursor(&self, now: Instant) -> bool {
        self.0.as_ref().is_some_and(|receipt| {
            receipt
                .confirmed
                .is_some_and(|at| now.saturating_duration_since(at) < REMOVAL_WINDOW)
        })
    }

    /// An unconfirmed scribe can still affect the cursor after the book is
    /// free, until its reply times out.
    pub fn unconfirmed(&self) -> bool {
        self.0
            .as_ref()
            .is_some_and(|receipt| receipt.confirmed.is_none() && !receipt.timed_out)
    }

    /// An uncertain scribe keeps its custody hold until received cursor evidence
    /// accounts for the scroll. An attributed removal needs an exact book
    /// confirmation and inventory revision. A queued refill may precede it.
    pub fn reconcile(
        &mut self,
        inventory: &Inventory,
        update: InventoryUpdate,
        now: std::time::Instant,
    ) -> InventoryUpdate {
        let Some(mut receipt) = self.0.take() else {
            return update;
        };
        let cursor = InventorySlot(30);
        if receipt.confirmed.is_none() {
            // Whole-slot evidence can account for the old scroll. A consume
            // can decrement its stack, and a cursor addition can queue behind it.
            let replaces_scroll = |item: &eq_network_game::inventory::InventoryItem| {
                item.scroll_spell != Some(receipt.spell_id)
            };
            let cursor_changed = match &update {
                InventoryUpdate::Remove(slot) if *slot == cursor => true,
                InventoryUpdate::Snapshot(items) => items
                    .iter()
                    .find(|item| item.slot == cursor)
                    .is_none_or(replaces_scroll),
                InventoryUpdate::Set(items) => items
                    .iter()
                    .any(|item| item.slot == cursor && replaces_scroll(item)),
                _ => false,
            };
            if !cursor_changed {
                self.0 = Some(receipt);
            }
            return update;
        }
        if inventory.revision() == receipt.revision
            && !inventory.stale()
            && inventory.items().get(&cursor).is_some_and(|item| {
                item.scroll_spell == Some(receipt.spell_id)
                    && item.stack_count.is_none()
                    && item.bag_slots == 0
            })
        {
            match update {
                InventoryUpdate::Remove(slot) if slot == cursor => InventoryUpdate::Consume {
                    slot: cursor,
                    charge: false,
                },
                InventoryUpdate::Cursor(_) => {
                    receipt.revision = receipt.revision.wrapping_add(1);
                    self.0 = Some(receipt);
                    update
                }
                _ => update,
            }
        } else if receipt.timed_out {
            self.late(receipt, update, now)
        } else {
            update
        }
    }

    /// A late answer to a scribe whose custody was released (recording
    /// checklist 6.526): the server used up the scroll, but the player may
    /// have moved items since, so the model cannot say where it went. The
    /// server sends the confirmation and the cursor removal from one
    /// handler, and answers what the player sent later only after both, so
    /// the first update naming the cursor after the confirmation is the
    /// scroll's. Updates that leave the cursor alone pass it by; anything
    /// else that names the cursor, a snapshot, an invalidation or the end of
    /// [`REMOVAL_WINDOW`] ends the receipt.
    fn late(
        &mut self,
        receipt: Receipt,
        update: InventoryUpdate,
        now: std::time::Instant,
    ) -> InventoryUpdate {
        let cursor = InventorySlot(30);
        let within = receipt
            .confirmed
            .is_some_and(|at| now.saturating_duration_since(at) < REMOVAL_WINDOW);
        if !within {
            return update;
        }
        if update == InventoryUpdate::Remove(cursor) {
            return InventoryUpdate::Invalidated;
        }
        let leaves_cursor = match &update {
            InventoryUpdate::Set(items) => items.iter().all(|item| item.slot != cursor),
            InventoryUpdate::Remove(slot)
            | InventoryUpdate::Consume { slot, .. }
            | InventoryUpdate::Used(slot)
            | InventoryUpdate::Unknown(slot)
            | InventoryUpdate::Deduct { slot, .. } => *slot != cursor,
            _ => false,
        };
        if leaves_cursor {
            self.0 = Some(receipt);
        }
        update
    }
}

#[cfg(test)]
pub(super) mod tests;
