//! The book edits whose results arrive asynchronously, and which answer
//! settles which.
use super::BookIntent;
use crate::client::ClientCommand;
use eq_network_game::spells::{BookActionStatus, SpellUpdate};
use eq_network_game::{spells::SpellbookCommand, stamp::Stamped};

/// An edit as its answer names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Edit {
    /// Emptying a gem of this spell.
    Forget(u8, u32),
    /// Deleting the spell in this book slot.
    Delete(u16),
    /// Swapping two book slots.
    Swap(u16, u16),
    /// Scribing (mode 0) into a book slot or memorizing (mode 1) into a gem.
    Slot { slot: u32, spell_id: u32, mode: u32 },
}

impl Edit {
    pub(super) fn command(command: &ClientCommand) -> Option<Self> {
        Some(match *command {
            ClientCommand::Spellbook(Stamped {
                command: SpellbookCommand::Forget { gem, spell_id, .. },
                ..
            }) => Self::Forget(gem, spell_id),
            ClientCommand::Spellbook(Stamped {
                command: SpellbookCommand::Delete { slot, .. },
                ..
            }) => Self::Delete(slot),
            ClientCommand::Spellbook(Stamped {
                command: SpellbookCommand::Swap { from, to, .. },
                ..
            }) => Self::Swap(from, to),
            ClientCommand::Spellbook(Stamped {
                command: SpellbookCommand::Scribe { slot, spell_id, .. },
                ..
            }) => Self::Slot {
                slot: u32::from(slot),
                spell_id,
                mode: 0,
            },
            ClientCommand::Spellbook(Stamped {
                command: SpellbookCommand::Memorize { gem, spell_id, .. },
                ..
            }) => Self::Slot {
                slot: u32::from(gem),
                spell_id,
                mode: 1,
            },
            _ => return None,
        })
    }

    /// What a prepared scribe or memorization asks for.
    pub(super) fn prepared(intent: &BookIntent) -> Self {
        let (slot, spell_id, mode) = match *intent {
            BookIntent::Memorize { gem, spell_id } => (u32::from(gem), spell_id, 1),
            BookIntent::Scribe { slot, spell_id, .. } => (u32::from(slot), spell_id, 0),
        };
        Self::Slot {
            slot,
            spell_id,
            mode,
        }
    }

    /// An empty sentinel can answer any forget of the same gem.
    pub(super) fn shares_reply(self, other: Self) -> bool {
        match (self, other) {
            (Self::Forget(first, _), Self::Forget(second, _)) => first == second,
            _ => self == other,
        }
    }

    /// Whether it is a scribe, whose scroll the server takes from the cursor
    /// when it answers.
    pub(super) fn scribes(self) -> bool {
        matches!(self, Self::Slot { mode: 0, .. })
    }

    /// Whether the server's line that the player's level is too low answers
    /// it: a scribe or a memorization.
    pub(super) fn needs_level(self) -> bool {
        matches!(self, Self::Slot { mode: 0 | 1, .. })
    }

    /// Whether this update is its answer: a deletion's says whether it
    /// succeeded.
    pub(super) fn settled_by(self, update: &SpellUpdate) -> bool {
        match (self, update) {
            (Self::Forget(gem, spell), update) => update.clears_gem(u32::from(gem), spell),
            (Self::Delete(expected), SpellUpdate::BookDeletion { slot, .. }) => expected == *slot,
            (Self::Swap(a, b), SpellUpdate::BookSwap { from, to }) => a == *from && b == *to,
            (
                Self::Slot {
                    slot,
                    spell_id,
                    mode,
                },
                SpellUpdate::Slot {
                    slot: received_slot,
                    spell_id: received_spell,
                    mode: received_mode,
                },
            ) => slot == *received_slot && spell_id == *received_spell && mode == *received_mode,
            _ => false,
        }
    }
}

/// How an edit stands that this update answered.
pub(super) fn outcome(update: &SpellUpdate) -> BookActionStatus {
    if matches!(update, SpellUpdate::BookDeletion { success: false, .. }) {
        BookActionStatus::Rejected("Server rejected spellbook deletion".into())
    } else {
        BookActionStatus::Confirmed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edit_is_settled_by_its_exact_slot_spell_and_mode() {
        for (intent, mode) in [
            (
                BookIntent::Memorize {
                    gem: 2,
                    spell_id: 73,
                },
                1,
            ),
            (
                BookIntent::Scribe {
                    revision: 1,
                    slot: 2,
                    spell_id: 73,
                },
                0,
            ),
        ] {
            let edit = Edit::prepared(&intent);
            assert_eq!(edit.scribes(), mode == 0);
            for (slot, spell_id, received, settles) in [
                (2, 73, mode, true),
                (3, 73, mode, false),
                (2, 74, mode, false),
                (2, 73, 3, false),
                (2, 73, 1 - mode, false),
            ] {
                let update = SpellUpdate::Slot {
                    slot,
                    spell_id,
                    mode: received,
                };
                assert_eq!(edit.settled_by(&update), settles);
            }
            assert!(!edit.settled_by(&SpellUpdate::BookDeletion {
                slot: 2,
                success: true
            }));
        }
        for (slot, success) in [(3, true), (3, false), (4, true)] {
            let update = SpellUpdate::BookDeletion { slot, success };
            assert_eq!(Edit::Delete(3).settled_by(&update), slot == 3);
            assert_eq!(outcome(&update) == BookActionStatus::Confirmed, success);
        }
        let swapped = |from, to| SpellUpdate::BookSwap { from, to };
        assert!(Edit::Swap(3, 4).settled_by(&swapped(3, 4)));
        assert!(!Edit::Swap(3, 4).settled_by(&swapped(4, 3)));
    }

    #[test]
    fn any_forget_of_a_gem_shares_its_reply() {
        assert!(Edit::Forget(2, 73).shares_reply(Edit::Forget(2, 74)));
        assert!(!Edit::Forget(2, 73).shares_reply(Edit::Forget(3, 73)));
        assert!(!Edit::Delete(2).shares_reply(Edit::Delete(3)));
    }
}
