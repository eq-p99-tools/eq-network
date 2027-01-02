//! Server-driven spell state, in Titanium's layouts and, through
//! [`decode_eqmac`](crate::spells::decode_eqmac) and
//! [`SpellBook::eqmac_profile`](crate::spells::SpellBook::eqmac_profile), in
//! `EQMac`'s.
use crate::command::EncodedCommand;
use crate::read::{between, byte, half, word};
use anyhow::{ensure, Result};
use serde::Serialize;

mod eqmac;
mod preparation;
pub use preparation::{
    BardMemorization, MemorizationCountdown, MemorizationInputs, MemorizationProgress,
};

pub use eqmac::{
    decode_eqmac, eqmac_cast, eqmac_delete, eqmac_forget, eqmac_item_cast, eqmac_memorize,
    eqmac_scribe, eqmac_swap, eqmac_token, DISCIPLINE_READY, EQMAC_BEGIN_OPCODE, EQMAC_BOOK_SLOTS,
    EQMAC_CAST_OPCODE, EQMAC_DELETE_OPCODE, EQMAC_INTERRUPT_OPCODE, EQMAC_MEMORIZE_OPCODE,
    EQMAC_SWAP_OPCODE,
};

/// The Titanium and `EQMac` casting slot for an ordinary item click.
pub const ITEM_CAST_SLOT: u16 = 10;

/// Titanium's casting slot for an item used from the potion belt
/// (`CastingSlot::PotionBelt`; inferred as the program's until read
/// R49-45 c, 6.568).
pub const BELT_CAST_SLOT: u16 = 11;

/// `OP_MemorizeSpell`: scribing, memorizing and forgetting, by mode.
pub const MEMORIZE_OPCODE: u16 = 0x308e;
/// Titanium's `OP_FormattedMessage`, a string-table line with arguments.
pub const TITANIUM_FORMATTED_OPCODE: u16 = 0x5a48;
/// The installed program's string a server sends when it refuses a scribe
/// or memorization for the player's level, with the level and the spell's
/// name as its arguments (`EQEmu`'s `SPELL_LEVEL_TO_LOW`).
pub const LEVEL_REFUSAL: u32 = 12048;
/// `OP_DeleteSpell`: a book entry removed.
pub const DELETE_OPCODE: u16 = 0x4f37;
/// `OP_SwapSpell`: two book entries exchanged.
pub const SWAP_OPCODE: u16 = 0x2126;

/// A packet with this opcode and body.
fn packet(opcode: u16, body: &[u8]) -> EncodedCommand {
    EncodedCommand {
        opcode,
        body: body.to_vec(),
    }
}

/// Local worker progress; submission is not confirmation of a server-side change.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum BookActionStatus {
    /// The sitting interval is running.
    Preparing,
    /// The request was submitted; wait for book/gem updates.
    Submitted,
    /// A tracked edit is awaiting its matching server reply.
    AwaitingReply,
    /// The reply wait ended without a matching result. No outcome is inferred.
    Unconfirmed,
    /// The server confirmed the outstanding tracked edit.
    Confirmed,
    /// A pending action was cancelled before submission.
    Cancelled(String),
    /// Validation rejected a requested action.
    Rejected(String),
}

/// Titanium `CastSpell` for a checked slot and a cast without an inventory item.
pub(crate) fn titanium_cast(slot: u8, spell_id: u32, target: u16) -> EncodedCommand {
    let mut body = Vec::with_capacity(20);
    for word in [u32::from(slot), spell_id, u32::MAX, u32::from(target), 0] {
        body.extend_from_slice(&word.to_le_bytes());
    }
    EncodedCommand {
        opcode: 0x304b,
        body,
    }
}

/// Report a change to the player's Meditate button on Project 1999.
#[must_use]
pub fn titanium_meditation(enabled: bool) -> EncodedCommand {
    packet(0x1254, &[u8::from(enabled)])
}

/// Titanium's empty `OP_ManaChange` request to stop singing.
#[must_use]
pub fn titanium_stop_song() -> EncodedCommand {
    packet(0x4839, &[])
}

/// Encodes removal of the spell currently occupying a gem, without deleting its book entry.
///
/// # Errors
/// Rejects invalid gems, empty slots, and stale spell identifiers.
pub fn forget_packet(gems: &[Option<u32>; 8], gem: u8, spell_id: u32) -> Result<EncodedCommand> {
    check_forget(gems, gem, spell_id)?;
    Ok(titanium_forget(gem, spell_id))
}

/// Checks forgetting a gem's spell: the gem must still hold it.
///
/// # Errors
/// Rejects invalid gems, empty slots, and stale spell identifiers.
pub fn check_forget(gems: &[Option<u32>; 8], gem: u8, spell_id: u32) -> Result<()> {
    ensure!(
        !matches!(spell_id, 0 | 0xffff | u32::MAX)
            && gems.get(usize::from(gem)) == Some(&Some(spell_id)),
        "gem is empty, invalid, or changed"
    );
    Ok(())
}

/// Titanium's `OP_MemorizeSpell` for a gem, by mode: scribing is 0,
/// memorizing 1 and forgetting 2.
fn titanium_gem(slot: u32, spell_id: u32, mode: u32) -> EncodedCommand {
    let mut body = [0; 16];
    body[..4].copy_from_slice(&slot.to_le_bytes());
    body[4..8].copy_from_slice(&spell_id.to_le_bytes());
    body[8..12].copy_from_slice(&mode.to_le_bytes());
    packet(MEMORIZE_OPCODE, &body)
}

/// Titanium's packet forgetting a gem's spell, already checked.
#[must_use]
pub fn titanium_forget(gem: u8, spell_id: u32) -> EncodedCommand {
    titanium_gem(u32::from(gem), spell_id, 2)
}

/// Titanium's packet memorizing a spell into a gem, already checked. No reuse
/// reduction is requested: the capture's nonzero trailing value is not copied
/// because its client-side provenance is unverified.
#[must_use]
pub fn titanium_memorize(gem: u8, spell_id: u32) -> EncodedCommand {
    titanium_gem(u32::from(gem), spell_id, 1)
}

/// Titanium's packet scribing the cursor's scroll into a book slot, already
/// checked.
#[must_use]
pub fn titanium_scribe(slot: u16, spell_id: u32) -> EncodedCommand {
    titanium_gem(u32::from(slot), spell_id, 0)
}

/// Titanium's `OP_DeleteSpell` for a book slot, already checked.
#[must_use]
pub fn titanium_delete(slot: u16) -> EncodedCommand {
    let mut body = [0; 8];
    body[..2].copy_from_slice(&slot.to_le_bytes());
    packet(DELETE_OPCODE, &body)
}

/// Titanium's `OP_SwapSpell` exchanging two book slots, already checked.
#[must_use]
pub fn titanium_swap(from: u16, to: u16) -> EncodedCommand {
    let mut body = [0; 8];
    body[..4].copy_from_slice(&u32::from(from).to_le_bytes());
    body[4..].copy_from_slice(&u32::from(to).to_le_bytes());
    packet(SWAP_OPCODE, &body)
}

/// Spellbook slots from the admitted profile; empty slots retain their indexes.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SpellBook {
    slots: Vec<Option<u32>>,
}

impl Default for SpellBook {
    fn default() -> Self {
        Self {
            slots: vec![None; 400],
        }
    }
}

impl SpellBook {
    /// A book of the slots a generation's profile holds, a spell's number in
    /// each or `None` where it holds none.
    #[cfg(feature = "rof2")]
    pub(crate) fn from_words(words: &[u32]) -> Self {
        Self {
            slots: words
                .iter()
                .map(|id| (!matches!(*id, 0 | 0xffff | u32::MAX)).then_some(*id))
                .collect(),
        }
    }

    /// Encodes a swap only if both slots still match the user's selection.
    /// Empty destination slots are allowed; the source must contain a spell.
    ///
    /// # Errors
    /// Rejects equal, invalid, empty-source, or changed slots.
    pub fn swap_packet(
        &self,
        from: u16,
        to: u16,
        from_spell: u32,
        to_spell: Option<u32>,
    ) -> Result<EncodedCommand> {
        self.check_swap(from, to, from_spell, to_spell)?;
        Ok(titanium_swap(from, to))
    }

    /// Checks a swap: both slots must still hold what the player saw.
    ///
    /// # Errors
    /// Rejects equal, invalid, empty-source, or changed slots.
    pub fn check_swap(
        &self,
        from: u16,
        to: u16,
        from_spell: u32,
        to_spell: Option<u32>,
    ) -> Result<()> {
        ensure!(
            from != to && !matches!(from_spell, 0 | 0xffff | u32::MAX),
            "invalid spell swap"
        );
        ensure!(
            self.slots.get(usize::from(from)) == Some(&Some(from_spell))
                && self.slots.get(usize::from(to)) == Some(&to_spell),
            "book slots changed or are invalid"
        );
        Ok(())
    }

    /// Encodes deletion only when the expected spell still occupies the selected book slot.
    /// This never changes local book contents; the reply determines success.
    ///
    /// # Errors
    /// Rejects invalid, empty, or replaced slots and sentinel spell identifiers.
    pub fn delete_packet(&self, slot: u16, spell_id: u32) -> Result<EncodedCommand> {
        self.check_delete(slot, spell_id)?;
        Ok(titanium_delete(slot))
    }

    /// Checks a deletion: the slot must still hold the spell.
    ///
    /// # Errors
    /// Rejects invalid, empty, or replaced slots and sentinel spell identifiers.
    pub fn check_delete(&self, slot: u16, spell_id: u32) -> Result<()> {
        ensure!(
            !matches!(spell_id, 0 | 0xffff | u32::MAX)
                && self.slots.get(usize::from(slot)) == Some(&Some(spell_id)),
            "book slot is empty, invalid, or changed"
        );
        Ok(())
    }

    /// Encodes scribing only for a current cursor scroll and an empty book slot.
    /// The server remains responsible for spell-level eligibility and consumption.
    ///
    /// # Errors
    /// Rejects stale inventory, changed scrolls, duplicate spells and occupied book slots.
    pub fn scribe_packet(
        &self,
        inventory: &crate::inventory::Inventory,
        revision: u64,
        slot: u16,
        spell_id: u32,
    ) -> Result<EncodedCommand> {
        self.check_scribe(inventory, revision, slot, spell_id)?;
        Ok(titanium_scribe(slot, spell_id))
    }

    /// Checks scribing: the cursor must still hold the scroll for the
    /// spell, the book slot must be empty, and the spell not yet scribed.
    ///
    /// # Errors
    /// Rejects stale inventory, changed scrolls, duplicate spells and occupied book slots.
    pub fn check_scribe(
        &self,
        inventory: &crate::inventory::Inventory,
        revision: u64,
        slot: u16,
        spell_id: u32,
    ) -> Result<()> {
        use anyhow::Context;
        ensure!(
            inventory.received() && !inventory.stale() && inventory.revision() == revision,
            "inventory changed or is unavailable"
        );
        let scroll = inventory
            .items()
            .get(&crate::inventory::InventorySlot(30))
            .context("put the scroll on the cursor first")?;
        ensure!(
            !matches!(spell_id, 0 | 0xffff | u32::MAX) && scroll.scroll_spell == Some(spell_id),
            "cursor scroll changed or has no spell"
        );
        ensure!(
            self.slots.get(usize::from(slot)) == Some(&None),
            "book slot is not empty"
        );
        ensure!(
            !self.slots.contains(&Some(spell_id)),
            "spell is already scribed"
        );
        Ok(())
    }
    /// Reads the 400 Titanium book slots from an exact-sized player profile.
    ///
    /// # Errors
    /// Rejects other profile dialects and truncated profiles.
    pub fn titanium_profile(profile: &[u8]) -> Result<Self> {
        ensure!(profile.len() == 19592, "invalid Titanium profile length");
        let slots = between(profile, 2312, 3912)?
            .as_chunks::<4>()
            .0
            .iter()
            .map(|bytes| {
                let id = word(bytes, 0).ok()?;
                (!matches!(id, 0 | 0xffff | u32::MAX)).then_some(id)
            })
            .collect();
        Ok(Self { slots })
    }

    /// Indexed book contents, including empty slots.
    #[must_use]
    pub fn slots(&self) -> &[Option<u32>] {
        &self.slots
    }

    /// Encodes a gem assignment only for spells confirmed in this book.
    ///
    /// # Errors
    /// Rejects invalid gems and spells that have not been scribed.
    pub fn memorize_packet(&self, gem: u8, spell_id: u32) -> Result<EncodedCommand> {
        self.check_memorize(gem, spell_id)?;
        Ok(titanium_memorize(gem, spell_id))
    }

    /// Checks memorizing: the gem must exist and the spell be in the book.
    ///
    /// # Errors
    /// Rejects invalid gems and spells that have not been scribed.
    pub fn check_memorize(&self, gem: u8, spell_id: u32) -> Result<()> {
        ensure!(
            gem < 8 && self.slots.contains(&Some(spell_id)),
            "spell is not scribed or gem is invalid"
        );
        Ok(())
    }

    /// Applies confirmed book changes without changing memorized slots.
    pub fn apply(&mut self, update: &SpellUpdate) {
        if let SpellUpdate::BookSwap { from, to } = *update {
            let (from, to) = (usize::from(from), usize::from(to));
            if from < self.slots.len() && to < self.slots.len() {
                self.slots.swap(from, to);
            }
            return;
        }
        let (slot, value) = match *update {
            SpellUpdate::Slot {
                slot,
                spell_id,
                mode: 0,
            } => (
                slot,
                (!matches!(spell_id, 0 | 0xffff | u32::MAX)).then_some(spell_id),
            ),
            SpellUpdate::BookDeletion {
                slot,
                success: true,
            } => (u32::from(slot), None),
            _ => return,
        };
        if let Ok(index) = usize::try_from(slot) {
            if let Some(entry) = self.slots.get_mut(index) {
                *entry = value;
            }
        }
    }
}

/// Server spell notification, independent of outbound requests.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum SpellUpdate {
    /// Server echo confirming the exchange of two book slots, including an empty destination.
    BookSwap {
        /// Source book index.
        from: u16,
        /// Destination book index.
        to: u16,
    },
    /// Reply to a book-slot deletion; failed replies must preserve the entry.
    BookDeletion {
        /// Book slot, independent of memorized gems, within the
        /// generation's book ([`book_size`]).
        slot: u16,
        /// Whether the server removed the entry.
        success: bool,
    },
    /// Mode-3 spell-bar refresh, carrying the server's reuse-time adjustment.
    /// This does not prove the spell affected its target.
    BarRefresh {
        /// Spell gem or another casting slot, in the receiving generation's
        /// own numbering: Titanium's as its encoder renumbers the server's
        /// (`ServerToTitaniumCastingSlot`), and `RoF2`'s as the server sends
        /// it, since the server's casting slots are `RoF2`'s (gems 0 to 11,
        /// the item 12, the discipline 13; 6.532). Consumers validate their
        /// own slots.
        slot: u32,
        /// Spell whose reuse timer should refresh.
        spell_id: u32,
        /// Milliseconds deducted from the local spell's base reuse time.
        /// Titanium's encoder does not copy it, so Titanium reads 0;
        /// `RoF2` gets the server's.
        reduction_ms: u32,
    },
    /// Server cancellation, including interrupts, fizzles and related casting failures.
    Interrupted {
        /// Caster whose spell stopped; nearby casters must not clear our cast.
        caster_id: u32,
        /// Server string-table identifier, retained without guessing its meaning.
        message_id: u32,
        /// The caster's name, which servers send to those nearby so the
        /// string can name them; None on the caster's own notice.
        caster_name: Option<String>,
    },
    /// Casting started; duration alone does not prove success.
    Began {
        /// Zone-local caster.
        caster_id: u16,
        /// Spell identifier.
        spell_id: u16,
        /// Casting duration in milliseconds.
        duration_ms: u32,
    },
    /// Spellbook or memorized-slot update.
    Slot {
        /// Slot index.
        slot: u32,
        /// Spell identifier.
        spell_id: u32,
        /// Zero scribes, one memorizes, two clears; unknown modes are retained.
        mode: u32,
    },
    /// Casting fields accompanying a resource update.
    Mana {
        /// Associated spell identifier.
        spell_id: u32,
        /// Resource change must not stop an active cast when true.
        keep_casting: bool,
    },
}

impl SpellUpdate {
    /// Whether a mode-2 clear can answer a forget of this gem and spell.
    /// An empty-slot sentinel can match any spell on the named gem.
    #[must_use]
    pub fn clears_gem(&self, gem: u32, expected_spell: u32) -> bool {
        matches!(*self, Self::Slot { slot, spell_id, mode: 2 }
            if slot == gem
                && (spell_id == expected_spell || matches!(spell_id, 0 | 0xffff | u32::MAX)))
    }

    /// Applies valid gem updates; book and unknown modes leave gems unchanged.
    pub fn apply_gems(&self, gems: &mut [Option<u32>; 8]) {
        if let Self::Slot {
            slot,
            spell_id,
            mode,
        } = *self
        {
            if let Ok(index) = usize::try_from(slot) {
                if let Some(gem) = gems.get_mut(index) {
                    match mode {
                        1 => {
                            *gem = (!matches!(spell_id, 0 | 0xffff | u32::MAX)).then_some(spell_id);
                        }
                        2 => *gem = None,
                        _ => (),
                    }
                }
            }
        }
    }
}

/// Decodes spell notifications without interpreting chat as state.
///
/// # Errors
/// Rejects malformed lengths and boolean values.
pub fn decode(opcode: u16, body: &[u8]) -> Result<Option<SpellUpdate>> {
    Ok(Some(match opcode {
        0x2126 => book_swap(body, book_size(crate::GameDialect::Titanium))?,
        0x4f37 => book_deletion(body, book_size(crate::GameDialect::Titanium))?,
        0x0b97 => interrupted(body)?,
        0x3990 => {
            ensure!(body.len() == 8, "invalid begin-cast length");
            SpellUpdate::Began {
                caster_id: half(body, 0)?,
                spell_id: half(body, 2)?,
                duration_ms: word(body, 4)?,
            }
        }
        0x308e => memorized(body)?,
        0x4839 => {
            ensure!(
                body.len() == 16 && byte(body, 12)? <= 1,
                "invalid spell-mana update"
            );
            SpellUpdate::Mana {
                spell_id: word(body, 8)?,
                keep_casting: byte(body, 12)? != 0,
            }
        }
        _ => return Ok(None),
    }))
}

/// How many slots a generation's spell book has, which bounds a swap's
/// and a deletion's slots: Titanium's 400 and `RoF2`'s 720, `EQEmu`'s
/// `SpellbookSize` for each (`common/patches/titanium_limits.h`,
/// `rof2_limits.h`), and `EQMac`'s 256 ([`EQMAC_BOOK_SLOTS`], which
/// its own reader bounds by).
#[must_use]
pub const fn book_size(dialect: crate::GameDialect) -> u32 {
    match dialect {
        crate::GameDialect::Titanium => 400,
        crate::GameDialect::EqMac => 256,
        crate::GameDialect::Rof2 => 720,
    }
}

/// Decodes `SwapSpell_Struct`, which stock `EQEmu` sends Titanium and `RoF2`
/// alike, with no encoder for either: the two slots of the client's own
/// request, echoed once both are inside the client's book of `book_size`
/// slots (`Client::Handle_OP_SwapSpell` in `zone/client_packet.cpp`).
///
/// # Errors
/// Rejects any length but 8 and a slot at or past the book's size.
pub(crate) fn book_swap(body: &[u8], book_size: u32) -> Result<SpellUpdate> {
    ensure!(body.len() == 8, "invalid book-swap length");
    let (from, to) = (word(body, 0)?, word(body, 4)?);
    ensure!(
        from < book_size && to < book_size,
        "invalid book-swap slots"
    );
    Ok(SpellUpdate::BookSwap {
        from: u16::try_from(from)?,
        to: u16::try_from(to)?,
    })
}

/// Decodes `DeleteSpell_Struct`, which stock `EQEmu` sends Titanium and
/// `RoF2` alike, with no encoder for either: the client's own request copied
/// back with its success byte set (`Client::Handle_OP_DeleteSpell`): the
/// signed 16-bit slot, padding, success and padding, which is not read. A
/// negative slot reads past every book, so it refuses.
///
/// # Errors
/// Rejects any length but 8, a slot that is negative or at or past the
/// book's size, and a success byte past 1.
pub(crate) fn book_deletion(body: &[u8], book_size: u32) -> Result<SpellUpdate> {
    ensure!(body.len() == 8, "invalid book-deletion length");
    let slot = half(body, 0)?;
    ensure!(
        u32::from(slot) < book_size && byte(body, 4)? <= 1,
        "invalid book-deletion fields"
    );
    Ok(SpellUpdate::BookDeletion {
        slot,
        success: byte(body, 4)? != 0,
    })
}

/// Decodes `MemorizeSpell_Struct` (16 bytes): the slot, the spell, the mode
/// and the reduction. Mode 3 is the spell bar's refresh; any other mode is
/// a slot's update (`Client::MemorizeSpell` in `zone/client.cpp`).
///
/// # Errors
/// Rejects any length but 16.
pub(crate) fn memorized(body: &[u8]) -> Result<SpellUpdate> {
    ensure!(body.len() == 16, "invalid spell-slot length");
    Ok(if word(body, 8)? == 3 {
        SpellUpdate::BarRefresh {
            slot: word(body, 0)?,
            spell_id: word(body, 4)?,
            reduction_ms: word(body, 12)?,
        }
    } else {
        SpellUpdate::Slot {
            slot: word(body, 0)?,
            spell_id: word(body, 4)?,
            mode: word(body, 8)?,
        }
    })
}

/// Decodes `InterruptCast_Struct`, which stock `EQEmu` sends Titanium and
/// `RoF2` alike, with no encoder for either: two words and an optional
/// NUL-terminated label, the caster's name, sent to those nearby
/// (`Mob::InterruptSpell` in `zone/spells.cpp`).
///
/// # Errors
/// Rejects a body shorter than 8 bytes, a label without its terminator, and
/// one that is not ASCII.
pub(crate) fn interrupted(body: &[u8]) -> Result<SpellUpdate> {
    ensure!(
        body.len() >= 8 && (body.len() == 8 || body.last() == Some(&0)),
        "invalid cast-interruption length or label"
    );
    let label = body
        .get(8..body.len().saturating_sub(1))
        .unwrap_or_default();
    ensure!(label.is_ascii(), "cast-interruption label is not ASCII");
    Ok(SpellUpdate::Interrupted {
        caster_id: word(body, 0)?,
        message_id: word(body, 4)?,
        caster_name: (!label.is_empty()).then(|| String::from_utf8_lossy(label).into_owned()),
    })
}

/// What the player asks of the spellbook and the spell gems. Each arrives
/// under one [`Stamp`](crate::stamp::Stamp) in a
/// [`Stamped`](crate::stamp::Stamped) envelope. Local options and closing
/// the book keep their original stamp without an age limit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpellbookCommand {
    /// Exchange two book slots after checking both expected contents.
    Swap {
        /// Populated source book slot.
        from: u16,
        /// Destination book slot, possibly empty.
        to: u16,
        /// Expected source spell.
        from_spell: u32,
        /// Expected destination spell or empty slot.
        to_spell: Option<u32>,
    },
    /// Scribe the scroll held on the cursor into an empty book slot.
    Scribe {
        /// Inventory revision observed when selecting the scroll.
        revision: u64,
        /// Empty spellbook slot, zero through 399.
        slot: u16,
        /// Spell taught by the current cursor scroll.
        spell_id: u32,
    },
    /// Request deletion of a known book entry; applications should confirm this with the user.
    Delete {
        /// Book slot to delete, zero through 399.
        slot: u16,
        /// Expected spell; changed selections must not delete a replacement.
        spell_id: u32,
    },
    /// Clear a memorized gem, preserving the spell in the book.
    Forget {
        /// Gem to clear, zero through seven.
        gem: u8,
        /// Spell expected in that gem; stale selections are rejected.
        spell_id: u32,
    },
    /// Begin timed memorization from the admitted character's spellbook.
    Memorize {
        /// Destination gem, zero through seven.
        gem: u8,
        /// Spell already present in the server-provided book.
        spell_id: u32,
        /// Some opts into update-driven preparation using these installed
        /// facts. None retains legacy library preparation for older callers.
        preparation: Option<MemorizationInputs>,
    },
    /// An ordinary client update opportunity during active memorization.
    /// This emits no packet until the shared preparation reaches zero.
    Poll,
    /// The host closed the spellbook. Titanium drops an unsent memorization
    /// started before the close's stamp. On Project 1999 the session also
    /// reports a stop if the player was meditating.
    Close,
    /// Report whether the player is meditating with the book open. Only
    /// Project 1999 offers this. Send false when the player stops.
    Meditate {
        /// Identity chosen by the host for this request in this admission.
        request_id: u64,
        /// True while the player sits with the button pressed.
        enabled: bool,
    },
    /// Change the automatic sitting and local preparation delay for memorization.
    SetOptions {
        /// Increasing identity within this admission, echoed in the local answer.
        /// Older stamps or non-increasing identities are refused; an exact
        /// duplicate of the latest applied request may be acknowledged again.
        request_id: u64,
        /// Memorize without automatic sitting or local delay; scribing is unchanged.
        memorize_without_sitting: bool,
    },
}

impl SpellbookCommand {
    /// Whether the command grows stale with age. Close keeps its original
    /// timestamp so a late close cannot end a newer preparation.
    #[must_use]
    pub const fn expires(&self) -> bool {
        match self {
            Self::Swap { .. }
            | Self::Scribe { .. }
            | Self::Delete { .. }
            | Self::Forget { .. }
            | Self::Memorize { .. }
            | Self::Poll => true,
            Self::Meditate { enabled, .. } => *enabled,
            Self::Close | Self::SetOptions { .. } => false,
        }
    }

    /// The command's name, without any payload, for diagnostics.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Swap { .. } => "SwapSpell",
            Self::Scribe { .. } => "ScribeSpell",
            Self::Delete { .. } => "DeleteSpell",
            Self::Forget { .. } => "ForgetSpell",
            Self::Memorize { .. } => "MemorizeSpell",
            Self::Poll => "PollSpellbook",
            Self::Meditate { .. } => "Meditate",
            Self::Close => "CloseSpellbook",
            Self::SetOptions { .. } => "SetBookOptions",
        }
    }
}

/// A manual book action whose preparation may require sitting.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SpellbookAction {
    /// Learn an already known spell in a gem.
    Memorize,
    /// Copy the cursor scroll into the book.
    Scribe,
}

/// Local preparation policy installed for one admission, defaulting off.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct SpellbookOptions {
    /// Skip automatic sitting and local delay for memorization only.
    pub memorize_without_sitting: bool,
}

impl SpellbookAction {
    /// Whether preparation asks to sit, even if an already seated stance makes
    /// that request a no-op. Scribing never uses the memorization departure.
    #[must_use]
    pub const fn requires_sitting(self, options: SpellbookOptions) -> bool {
        match self {
            Self::Memorize => !options.memorize_without_sitting,
            Self::Scribe => true,
        }
    }
}

/// Local spellbook results for one admission. These acknowledge no server
/// permission, book edit or change in mana.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum SpellbookAnswer {
    /// The session sent a change in meditation.
    MeditationReported {
        /// The host's request or None when the session stopped meditation.
        request_id: Option<u64>,
        /// The state sent to the server.
        enabled: bool,
    },
    /// The session could not take this request.
    MeditationRefused {
        /// Identity of the refused request.
        request_id: u64,
        /// The state requested by the host.
        enabled: bool,
        /// Why it could not be reported.
        reason: String,
    },
    /// The session installed the correlated choice.
    OptionsApplied {
        /// Identity of the option request.
        request_id: u64,
        /// Policy now installed in the session.
        options: SpellbookOptions,
    },
    /// The session kept its previous choice.
    OptionsRefused {
        /// Identity of the refused option request.
        request_id: u64,
        /// Why the choice was not installed.
        reason: String,
    },
}

/// Explicit local departures from the ordinary casting action restrictions.
/// A new zone admission starts with every option disabled. Hosts persist their
/// own choice and resend it only when gameplay departures are offered.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct CastingOptions {
    /// Let designated non-casting actions start during an ordinary cast.
    /// This does not authorize another cast, inventory moves, or server outcomes.
    pub act_while_casting: bool,
}

impl CastingOptions {
    /// Whether an acknowledged ordinary cast still holds the optional restrictions.
    /// An unacknowledged request remains held independently of this helper;
    /// song eligibility and other pending requests are judged separately.
    #[must_use]
    pub const fn holds_courtesy(self, cast_held: bool) -> bool {
        cast_held && !self.act_while_casting
    }

    /// Courtesy for a manual book action during an acknowledged ordinary cast.
    /// Supply the installed session options, not a desired or pending choice.
    /// Pending casts, songs, automation and other resources retain their own gates.
    #[must_use]
    pub const fn holds_spellbook_courtesy(
        self,
        cast_held: bool,
        action: SpellbookAction,
        posture: Option<crate::world::PostureState>,
        options: SpellbookOptions,
    ) -> bool {
        cast_held
            && (!self.act_while_casting
                || (action.requires_sitting(options)
                    && !matches!(posture, Some(crate::world::PostureState::Sitting))))
    }
}

/// What the player casts or stops casting. Each arrives under one
/// [`Stamp`](crate::stamp::Stamp) in a [`Stamped`](crate::stamp::Stamped)
/// envelope. Options do not expire with age; every command still names its admission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CastCommand {
    /// Set this admission's local casting policy; never sends a packet.
    /// Requires [`crate::world::Capability::GameplayDepartures`].
    SetOptions {
        /// Identity echoed in the session's local applied or refused response.
        request_id: u64,
        /// Permit only the designated client-side actions during an ordinary cast.
        act_while_casting: bool,
    },
    /// Cast a memorized spell; the server decides completion and resource use.
    Spell {
        /// Caller-generated identity, unique within this admission and producer kind.
        request_id: u64,
        /// Zero-based memorized slot, 0 through 7.
        gem: u8,
        /// Spell currently occupying the slot.
        spell_id: u32,
        /// The cast's target, scoped to this zone, or 0 with none, as the
        /// Titanium program sends it (0x413605, read R48b a). The host
        /// refuses a spell that needs one from its spell data; on TAKP and
        /// Quarm the session refuses 0.
        target_id: u16,
    },
    /// Request a manual stop of the current Bard song.
    StopSong,
    /// Titanium's `/stopcast` (0x46a75a, read R45): a Bard stops the song
    /// as [`crate::spells::CastCommand::StopSong`] does; anyone else sends the empty
    /// `OP_ManaChange`, and the cast ends when the server answers. The
    /// program refuses a mounted player, which the session doesn't decode:
    /// the host must refuse this for one (recording checklist 6.487).
    Stop,
    /// Use a discipline the server listed for the player (Titanium
    /// 0x4bb39d, read R48): the ordinary cast with the discipline slot. The
    /// host judges class, level and the spell's own refusals from its spell
    /// data; the session refuses a spell the server didn't list, one whose
    /// timer runs, and a timed self one while a discipline is active. On
    /// TAKP and Quarm the session sends the servers' number for the spell
    /// and class ([`crate::disciplines::eqmac`]) and refuses only a spell
    /// with none; the timer and target fields are unused there.
    Discipline {
        /// Caller-generated identity, unique within this admission and producer kind.
        request_id: u64,
        /// The discipline's spell, which must be in the server's list unless
        /// the server takes disciplines by name
        /// ([`ServerRules::disciplines_by_name`](crate::server_rules::ServerRules::disciplines_by_name)).
        spell_id: u32,
        /// The reuse timer the spell names (its spell data's timer slot).
        timer: u32,
        /// The cast's target: the current target's spawn, or 0 with none,
        /// for a self spell too (read R48b a).
        target_id: u16,
        /// Whether the spell has a duration and targets its caster: only
        /// such a discipline is refused while one is active (0x4bb039,
        /// read R48b b).
        timed_self: bool,
    },
    /// Ask when a discipline may next be used: the bare `/disc` of `EQMac`
    /// ([`crate::disciplines::eqmac::REUSE_QUESTION`]) and of a server that
    /// takes disciplines by name
    /// ([`crate::disciplines::titanium_reuse_question`]). The server answers
    /// with a line; the session keeps no timer of its own.
    AskDisciplineReuse,
    /// Cast a Paladin or Shadow Knight class ability at the selected target.
    KnightAbility {
        /// Caller-generated identity, unique within this admission and producer kind.
        request_id: u64,
        /// Which class ability was selected.
        ability: crate::knights::KnightAbility,
        /// The settled target selection, including an explicit self target.
        target: crate::targets::TargetState,
    },
}

impl CastCommand {
    /// Whether the command grows stale with age; options still require this admission.
    #[must_use]
    pub const fn expires(&self) -> bool {
        match self {
            Self::SetOptions { .. } => false,
            Self::Spell { .. }
            | Self::StopSong
            | Self::Stop
            | Self::Discipline { .. }
            | Self::AskDisciplineReuse
            | Self::KnightAbility { .. } => true,
        }
    }

    /// The command's name, without any payload, for diagnostics.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::SetOptions { .. } => "SetCastingOptions",
            Self::Spell { .. } => "CastSpell",
            Self::StopSong => "StopSong",
            Self::Stop => "StopCasting",
            Self::Discipline { .. } => "UseDiscipline",
            Self::AskDisciplineReuse => "AskDisciplineReuse",
            Self::KnightAbility { .. } => "UseKnightAbility",
        }
    }
}

/// Exact local intent identity, independent of a server spell or transaction.
/// IDs are caller-unique within one admission and the named producer kind.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize)]
pub enum CastProducerKey {
    /// A memorized spell press, including a click used only to stop a song.
    Gem {
        /// Original press identity.
        request_id: u64,
    },
    /// An inventory click, using its existing item-use identity.
    ItemUse {
        /// Original item-use identity.
        request_id: u64,
    },
    /// A potion-belt click, using its existing belt-use identity.
    BeltUse {
        /// Original belt-use identity.
        request_id: u64,
    },
    /// A discipline activation.
    Discipline {
        /// Original discipline identity.
        request_id: u64,
    },
    /// A knight special, preserving its separate ability and target checks.
    KnightAbility {
        /// Original knight-special identity.
        request_id: u64,
    },
}

/// Why the SDK can retire one local producer bridge. Never server success.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum CastProducerOutcome {
    /// Semantic refusal before submission; the original legacy answer is retained.
    Refused {
        /// Why this command was refused.
        reason: String,
    },
    /// Relevant state was published first: a received cast update, local clear,
    /// or replacement Pending. This identifies a local handoff, not its cause.
    StatePublished,
    /// The SDK released its existing acknowledgement or stop wait without a result.
    Unconfirmed,
    /// No cast wait is created, as for a song stop or a Mac-era discipline.
    NoCastWait,
}

/// What the session tells of the player's own casting and songs, each for one
/// admission in an [`Admitted`](crate::stamp::Admitted) envelope.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum CastAnswer {
    /// Retire only this exact local producer bridge. Admission comes
    /// from the enclosing answer; this does not identify a server transaction.
    ProducerSettled {
        /// Original local producer identity.
        producer: CastProducerKey,
        /// Why its bridge can be retired.
        outcome: CastProducerOutcome,
    },
    /// The local session installed this admission's casting policy.
    /// This is not a server acknowledgment or permission.
    OptionsApplied {
        /// Identity of the caller's option request.
        request_id: u64,
        /// Policy now installed in the session.
        options: CastingOptions,
    },
    /// The local session refused an option request; prior policy remains.
    OptionsRefused {
        /// Identity of the caller's option request.
        request_id: u64,
        /// Why the policy was not installed.
        reason: String,
    },
    /// Local worker-owned memorization gauge, not a server result.
    Memorization {
        /// Actual countdown snapshot; None ends or cancels preparation.
        progress: Option<MemorizationProgress>,
    },
    /// Local transport submission awaiting acknowledgement; never implies casting began.
    Pending {
        /// Pending spell, or None before the answering spell update.
        /// Own death clears the hold as part of the death event.
        spell_id: Option<u32>,
        /// The submitted gem, when this is a gem cast. Item/ability casts
        /// and clear notices carry None; consumers must not infer a gem
        /// merely because its spell matches an item effect.
        gem: Option<u8>,
    },
    /// A submitted cast received no matching update during the local acknowledgement wait.
    RequestUnconfirmed {
        /// Spell named by the unanswered request.
        spell_id: u32,
    },
    /// Local request context for the following compatible own `SpellUpdate::Began`.
    /// The received start may use the provider's known spell alias.
    LateBegin {
        /// Spell of the latest unanswered submission, before any retry.
        requested_spell: u32,
    },
    /// A song stop went out, and the session let go of any cast it held
    /// without waiting for the server's answer.
    SongStopUnconfirmed {
        /// The cast released locally, or None if there was no cast to release.
        spell_id: Option<u32>,
    },
    /// Whether the player, a Bard, is singing a song under the Titanium
    /// program's rules (read R49-21), each time it changes: its spell, or
    /// None once it ends. While one is sung, the session holds nothing
    /// because of it and a gem cast stops it instead (see
    /// docs/api/spells.md), so a host's own gates can follow. Each admission
    /// starts with none;
    /// the Mac-era server types never send it.
    Singing {
        /// The song's spell, or None when no song is sung.
        spell_id: Option<u32>,
    },
    /// A Bard's song stopped under the Titanium program's rules (read
    /// R49-21): the player's stop (`StopSong`, `/stopcast`, a gem click
    /// while singing, a forget's answer) or the server's cast update ending
    /// it. `string_id` is the line the program prints at the stop, 0x318f;
    /// the host shows it under its Bard songs filter. A gem click that stops
    /// the song gets this and no [`Self::Rejected`]. The Mac-era server types
    /// never send it.
    SongStopped {
        /// The song's spell.
        spell_id: u32,
        /// The program's line for the stop.
        string_id: u32,
    },
    /// A cast request failed local validation; existing cast state is unchanged.
    Rejected {
        /// Spell requested by the caller.
        spell_id: u32,
        /// Human-readable local rejection reason.
        reason: String,
        /// The installed client's own line for the refusal (`eqstr_us.txt`),
        /// where the program says one.
        string_id: Option<u32>,
    },
    /// The Titanium program's own roll on a hit cleared the player's cast
    /// locally (mode 1 of 0x40f8a0, read R49-50), with no line: the server
    /// was not told and may still finish it. A song's clear says
    /// [`Self::SongStopped`]; a song still in its cast window, which
    /// the session also holds as a cast, sends both.
    Cleared {
        /// The spell the player was casting.
        spell_id: u32,
    },
}

#[cfg(test)]
mod tests {
    #[test]
    fn book_courtesy_uses_the_action_applied_no_sit_and_known_seated_posture() {
        use super::{CastingOptions, SpellbookAction, SpellbookOptions};
        use crate::world::PostureState;
        assert_eq!(
            SpellbookOptions::default(),
            SpellbookOptions {
                memorize_without_sitting: false
            }
        );
        for (posture, no_sit, memorize_held, scribe_held) in [
            (Some(PostureState::Standing), false, true, true),
            (Some(PostureState::Standing), true, false, true),
            (Some(PostureState::Sitting), false, false, false),
            (Some(PostureState::Sitting), true, false, false),
            (Some(PostureState::Ducking), false, true, true),
            (Some(PostureState::Unknown(999)), false, true, true),
            (None, false, true, true),
            (None, true, false, true),
        ] {
            let options = SpellbookOptions {
                memorize_without_sitting: no_sit,
            };
            for (action, held) in [
                (SpellbookAction::Memorize, memorize_held),
                (SpellbookAction::Scribe, scribe_held),
            ] {
                assert_eq!(
                    CastingOptions {
                        act_while_casting: true
                    }
                    .holds_spellbook_courtesy(true, action, posture, options),
                    held
                );
                assert!(CastingOptions::default()
                    .holds_spellbook_courtesy(true, action, posture, options));
                for enabled in [false, true] {
                    assert!(!CastingOptions {
                        act_while_casting: enabled
                    }
                    .holds_spellbook_courtesy(false, action, posture, options));
                }
            }
        }
    }
    #[test]
    fn swap_waits_for_reply_and_preserves_gems_and_empty_slots() {
        let mut book = super::SpellBook::default();
        book.apply(&super::SpellUpdate::Slot {
            slot: 0,
            spell_id: 42,
            mode: 0,
        });
        book.apply(&super::SpellUpdate::Slot {
            slot: 399,
            spell_id: 73,
            mode: 0,
        });
        let body = book.swap_packet(0, 399, 42, Some(73)).unwrap().body;
        assert_eq!(body, [0, 0, 0, 0, 143, 1, 0, 0]);
        assert_eq!(book.slots()[0], Some(42));
        let update = super::decode(0x2126, &body).unwrap().unwrap();
        book.apply(&update);
        let mut gems = [Some(42); 8];
        update.apply_gems(&mut gems);
        assert_eq!(gems, [Some(42); 8]);
        assert_eq!((book.slots()[0], book.slots()[399]), (Some(73), Some(42)));
        assert!(book.swap_packet(0, 399, 42, Some(73)).is_err());
        assert!(book.swap_packet(0, 0, 73, Some(73)).is_err());
        assert!(book.swap_packet(400, 0, 73, Some(73)).is_err());
        let body = book.swap_packet(399, 1, 42, None).unwrap().body;
        book.apply(&super::decode(0x2126, &body).unwrap().unwrap());
        assert_eq!((book.slots()[399], book.slots()[1]), (None, Some(42)));
        assert!(super::decode(0x2126, &body[..7]).is_err());
        assert!(super::decode(0x2126, &[255; 8]).is_err());
    }

    #[test]
    fn deletion_reply_changes_only_the_confirmed_book_slot() {
        let mut book = super::SpellBook::default();
        book.apply(&super::SpellUpdate::Slot {
            slot: 399,
            spell_id: 42,
            mode: 0,
        });
        assert_eq!(
            book.delete_packet(399, 42).unwrap().body,
            [143, 1, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(book.slots()[399], Some(42));
        for (slot, spell) in [(400, 42), (0, 42), (399, 73), (399, 0), (399, u32::MAX)] {
            assert!(book.delete_packet(slot, spell).is_err());
        }
        let mut gems = [Some(42); 8];
        let mut packet = [0xa5; 8];
        packet[..2].copy_from_slice(&399u16.to_le_bytes());
        packet[4] = 0;
        let denied = super::decode(0x4f37, &packet).unwrap().unwrap();
        book.apply(&denied);
        assert_eq!(book.slots()[399], Some(42));
        packet[4] = 1;
        let accepted = super::decode(0x4f37, &packet).unwrap().unwrap();
        book.apply(&accepted);
        accepted.apply_gems(&mut gems);
        assert_eq!(book.slots()[399], None);
        assert_eq!(gems, [Some(42); 8]);
        book.apply(&accepted);
        assert_eq!(book.slots()[399], None);
        assert!(super::decode(0x4f37, &packet[..7]).is_err());
        packet[4] = 2;
        assert!(super::decode(0x4f37, &packet).is_err());
        packet[4] = 1;
        for invalid in [400u16, 0xffff] {
            packet[..2].copy_from_slice(&invalid.to_le_bytes());
            assert!(super::decode(0x4f37, &packet).is_err());
        }
    }

    use super::*;
    #[test]
    fn bar_refresh_retains_adjustment_without_replacing_gems() {
        let mut body = [0; 16];
        for (index, word) in [2u32, 42, 3, 1500].into_iter().enumerate() {
            body[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
        }
        let update = decode(0x308e, &body).unwrap().unwrap();
        assert_eq!(
            update,
            SpellUpdate::BarRefresh {
                slot: 2,
                spell_id: 42,
                reduction_ms: 1500
            }
        );
        let mut gems = [Some(99); 8];
        update.apply_gems(&mut gems);
        assert_eq!(gems, [Some(99); 8]);
        for length in 0..16 {
            assert!(decode(0x308e, &body[..length]).is_err());
        }
    }

    #[test]
    fn interruption_keeps_caster_reason_and_the_name_sent_to_those_nearby() {
        let mut body = Vec::from([7, 0, 0, 0, 42, 0, 0, 0]);
        let interrupted = |caster_name: Option<&str>| {
            Some(SpellUpdate::Interrupted {
                caster_id: 7,
                message_id: 42,
                caster_name: caster_name.map(str::to_owned),
            })
        };
        // The caster's own notice has no name.
        assert_eq!(decode(0x0b97, &body).unwrap(), interrupted(None));
        for length in 0..8 {
            assert!(decode(0x0b97, &body[..length]).is_err());
        }
        body.extend_from_slice(b"Synthetic caster");
        assert!(decode(0x0b97, &body).is_err());
        body.push(0);
        assert_eq!(
            decode(0x0b97, &body).unwrap(),
            interrupted(Some("Synthetic caster"))
        );
        // An empty label names no one.
        let empty = [7, 0, 0, 0, 42, 0, 0, 0, 0];
        assert_eq!(decode(0x0b97, &empty).unwrap(), interrupted(None));
    }
    #[test]
    fn forgetting_checks_current_gem_and_preserves_book() {
        let mut gems = [None; 8];
        gems[3] = Some(73);
        let mut profile = vec![0; 19592];
        profile[2312..2316].copy_from_slice(&73u32.to_le_bytes());
        let mut book = SpellBook::titanium_profile(&profile).unwrap();
        let before = book.clone();
        let body = forget_packet(&gems, 3, 73).unwrap().body;
        assert_eq!(body, [3, 0, 0, 0, 73, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0]);
        let update = decode(0x308e, &body).unwrap().unwrap();
        update.apply_gems(&mut gems);
        book.apply(&update);
        assert_eq!(gems[3], None);
        assert_eq!(book, before);
        assert!(forget_packet(&gems, 3, 73).is_err());
        assert!(forget_packet(&gems, 8, 73).is_err());
        gems[3] = Some(42);
        assert!(forget_packet(&gems, 3, 73).is_err());
        for sentinel in [0, 0xffff, u32::MAX] {
            gems[3] = Some(sentinel);
            assert!(forget_packet(&gems, 3, sentinel).is_err());
            SpellUpdate::Slot {
                slot: 3,
                spell_id: sentinel,
                mode: 1,
            }
            .apply_gems(&mut gems);
            assert_eq!(gems[3], None);
        }
    }
    #[test]
    fn profile_book_preserves_indexes_and_only_scribe_changes_the_book() {
        let mut profile = vec![0; 19592];
        profile[2312 + 399 * 4..2312 + 400 * 4].copy_from_slice(&73u32.to_le_bytes());
        let mut book = SpellBook::titanium_profile(&profile).unwrap();
        assert_eq!(book.slots().len(), 400);
        assert_eq!(book.slots()[399], Some(73));
        assert!(book.memorize_packet(8, 73).is_err());
        assert!(book.memorize_packet(0, 99).is_err());
        let packet = book.memorize_packet(2, 73).unwrap().body;
        assert_eq!(u32::from_le_bytes(packet[..4].try_into().unwrap()), 2);
        assert_eq!(u32::from_le_bytes(packet[8..12].try_into().unwrap()), 1);
        assert_eq!(book.slots()[0], None);
        book.apply(&SpellUpdate::Slot {
            slot: 0,
            spell_id: 42,
            mode: 1,
        });
        assert_eq!(book.slots()[0], None);
        book.apply(&SpellUpdate::Slot {
            slot: 0,
            spell_id: 42,
            mode: 0,
        });
        assert_eq!(book.slots()[0], Some(42));
        book.apply(&SpellUpdate::Slot {
            slot: 400,
            spell_id: 99,
            mode: 0,
        });
        assert_eq!(book.slots().len(), 400);
        assert!(SpellBook::titanium_profile(&profile[..19591]).is_err());
    }
    #[test]
    fn book_and_unknown_modes_never_replace_memorized_gems() {
        let mut gems = [None; 8];
        gems[0] = Some(42);
        for (slot, mode) in [(0, 0), (0, 99), (8, 1), (u32::MAX, 1)] {
            SpellUpdate::Slot {
                slot,
                spell_id: 71,
                mode,
            }
            .apply_gems(&mut gems);
            assert_eq!(gems[0], Some(42));
        }
        SpellUpdate::Slot {
            slot: 0,
            spell_id: 71,
            mode: 1,
        }
        .apply_gems(&mut gems);
        assert_eq!(gems[0], Some(71));
        let clear = SpellUpdate::Slot {
            slot: 0,
            spell_id: 42,
            mode: 2,
        };
        assert!(!clear.clears_gem(0, 71));
        clear.apply_gems(&mut gems);
        assert_eq!(gems[0], None);
    }
    #[test]
    fn truncation_and_invalid_boolean_are_rejected() {
        for (op, size) in [(0x3990, 8), (0x308e, 16), (0x4839, 16)] {
            for n in 0..size {
                assert!(decode(op, &vec![0; n]).is_err());
            }
        }
        let mut body = [0; 16];
        body[12] = 2;
        assert!(decode(0x4839, &body).is_err());
        assert_eq!(decode(0xffff, &[]).unwrap(), None);
    }
}
