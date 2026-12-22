//! The actor's received appearance and the observer's ordinary See Invisible effect.
use crate::{
    buffs::{Buff, SpellEffect},
    world::{SpawnKind, SpawnState},
    GameDialect,
};
use serde::Serialize;

/// Raw appearance kind 3, with the interpreting client generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Invisibility {
    /// Titanium's parameter. Values other than 0 and 1 are not classified here.
    Titanium(u32),
    /// Mac-era parameter. Observer-dependent visibility is not projected for it.
    EqMac(u32),
}

impl Invisibility {
    /// The parameter as `dialect` reads it. `RoF2` reads as Titanium's,
    /// inferred (6.518): stock `EQEmu` sends both the same values
    /// (`Mob::SetInvisible` through `Mob::SendAppearancePacket`, which
    /// `ENCODE(OP_SpawnAppearance)` passes through), and only the Titanium
    /// program's reading of them is known.
    pub(crate) const fn from_wire(dialect: GameDialect, value: u32) -> Self {
        match dialect {
            GameDialect::Titanium | GameDialect::Rof2 => Self::Titanium(value),
            GameDialect::EqMac => Self::EqMac(value),
        }
    }

    /// Records the actor's appearance independently of any observer.
    pub const fn apply(self, spawn: &mut SpawnState) {
        match self {
            Self::Titanium(value) => {
                spawn.invisible = value != 0;
                spawn.appearance.titanium_invisibility = Some(value);
            }
            Self::EqMac(value) => {
                spawn.invisible = value != 0;
                spawn.appearance.titanium_invisibility = None;
            }
        }
    }
}

/// The invisibility part of eligibility, for a spawn the client already knows.
/// Titanium eqgame.exe 0x47e7ee reads the actor's ordinary flag and checks
/// the observer's positive SPA 13 (0x41d3c6). The handler at 0x45242f also
/// checks SPA 13 before clearing a selected actor on kind 3. The separate
/// GM gate and unclassified nonzero values stay hidden in this projection.
/// Distance, ray, entity kind and identity checks still belong to the caller.
#[must_use]
pub const fn can_see(spawn: &SpawnState, sees_invisible: bool) -> bool {
    !spawn.invisible
        || (sees_invisible
            && matches!(spawn.kind, SpawnKind::Player | SpawnKind::Npc)
            && matches!(spawn.appearance.titanium_invisibility, Some(1))
            && matches!(spawn.appearance.titanium_gm, Some(0)))
}

/// A spell on the player, as the server told of it. [`Carried`] says how its
/// amounts count.
///
/// [`Carried`]: crate::buffs::Carried
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Application<'a> {
    /// The record in a buff slot. The same spell may hold two.
    Record(&'a Buff),
    /// An action whose spell took hold and that no slot was given for yet. It
    /// may be of a spell that doesn't last, which adds nothing.
    Landing(&'a SpellEffect),
}

/// Look up the See Invisible property of an observed buff using the host's
/// installed and server-selected spell definitions. A landing has an icon
/// observation but no slot, so the catalog must also resolve it as lasting.
pub trait SightCatalog: std::fmt::Debug + Send + Sync {
    /// Whether the known application grants positive Titanium SPA 13.
    fn sees_invisible(&self, spell_id: u32, caster_level: u16, landed: bool) -> bool;

    /// Whether the known application grants a positive Titanium SPA 40
    /// (divine aura), under which the program ignores a stun (R49-6b:
    /// 0x417839 tests effect 40's total). False, the default, where the
    /// host does not know.
    fn grants_divine_aura(&self, _spell_id: u32, _caster_level: u16, _landed: bool) -> bool {
        false
    }

    /// Whether the spell binds, as Titanium SPA 25 (Bind Affinity), which
    /// the spell-landing routine 0x414913 takes as the bind (read R49-22i):
    /// the bind table slot, its base less 1, 0 outside 0 to 4. None, the
    /// default, where the spell has no SPA 25 or the host does not know.
    fn bind_slot(&self, _spell_id: u32) -> Option<u8> {
        None
    }

    /// The total of a Titanium SPA over everything the player carries, as
    /// the program's buff cache holds it (built at 0x41002f, read at
    /// 0x417b9c): the hit roll's stun-bash chance (0xe7) and its two stun
    /// saves (0x125, 0xc3; read R49-50b). 0, the default, where the host does
    /// not know.
    ///
    /// The host supplies only each effect's amount from its spell data.
    /// [`Carried::amount`] and [`total_with`] hold the rest of the cache's
    /// rule, and a host must not write its own.
    ///
    /// It gets every application at once, because the cache doesn't add
    /// every SPA up: it keeps the strongest value of some (0xc3 is one), and a
    /// record's type and bard modifier change what it adds to the others.
    ///
    /// [`Carried::amount`]: crate::buffs::Carried::amount
    /// [`total_with`]: crate::buffs::total_with
    fn effect_total(&self, _carried: &[Application<'_>], _spa: u16) -> i32 {
        0
    }

    /// The spell's recast time from the installed spell data, which the
    /// Titanium program's knight specials wait out locally after the
    /// server refreshes their gem (R49-29 b: the spell's +0x1c). `None`,
    /// the default, where the host does not know.
    fn recast(&self, _spell_id: u32) -> Option<std::time::Duration> {
        None
    }
}

/// What the session knows of the player's own sight, for one admission in an
/// [`Admitted`](crate::stamp::Admitted) envelope.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum SightAnswer {
    /// Worker projection of received own buffs using the host's effective Titanium spell data.
    Observer {
        /// Whether a known active effect grants ordinary see-invisibility.
        sees_invisible: bool,
    },
}
