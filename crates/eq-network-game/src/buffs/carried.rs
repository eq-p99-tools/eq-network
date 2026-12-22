//! What a spell's effects add to the player who carries it: one rule for
//! every total read from worn items, buffs and landings (speed, strength,
//! stamina, breath, resists, mana).
//!
//! Each total picks the effects it reads and decides what an unread term
//! means for it. How one term is worked out is decided here alone.
use super::{scale_instrument_effect, Buff, SpellEffect};
use crate::{items::WornEffect, vision::Application, GameDialect};

/// The instrument modifier of a spell nobody plays, in tenths.
const NEUTRAL: u32 = 10;
/// The worn effect type of an item's passive spell.
const PASSIVE: u32 = 2;
/// The buff record type whose summed effects count the other way: the
/// program's buff cache (Titanium 0x41002f) takes them away instead of adding
/// them (0x410551). A drain's caster holds one.
const REVERSED: u8 = 4;

/// Whether the program keeps only an effect's strongest value rather than the
/// sum over every buff. Its buff cache sends these ids past the step that a
/// record of type 4 reverses (0x410642, 0x410619 and 0x4105f0).
const fn keeps_strongest(effect: u32) -> bool {
    matches!(
        effect,
        3 | 0x0b
            | 0x62
            | 0x72
            | 0x77
            | 0xa8..=0xb4
            | 0xb6
            | 0xb8..=0xba
            | 0xbc
            | 0xc3..=0xc5
            | 0xc8
    )
}

/// Whether an instrument leaves the effect's amount alone. The cache takes the
/// two hastes and the third with their own logic before it scales the rest
/// (0x4102a6).
const fn unscaled(effect: u32) -> bool {
    matches!(effect, 0x0b | 0x62 | 0x77)
}

/// Whether the amount is a penalty to a resist: fire, cold, poison, disease or
/// magic. The cache raises one by half on a server with player killing
/// (0x4104dd to 0x410548).
const fn resist_penalty(effect: u32, amount: i64) -> bool {
    matches!(effect, 46..=50) && amount < 0
}

/// An effect's total with one more amount in it. Most amounts add up; where
/// the program keeps the strongest, the worst penalty wins, and without a
/// penalty the best gain. That order is read for speed (3) and inferred for the
/// other effects kept by strength.
#[must_use]
pub fn total_with(effect: u32, total: i64, amount: i64) -> i64 {
    if !keeps_strongest(effect) {
        total.saturating_add(amount)
    } else if total < 0 || amount < 0 {
        total.min(amount)
    } else {
        total.max(amount)
    }
}

/// A landing is taken without its instrument ([`Carried::landed`]), the strict
/// side for the stun saves.
impl From<&Application<'_>> for Carried {
    fn from(application: &Application<'_>) -> Self {
        match application {
            Application::Record(buff) => Self::record(buff),
            Application::Landing(effect) => Self::landed(effect),
        }
    }
}

/// How a carried spell's amounts count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Direction {
    AsWritten,
    Reversed,
    /// A buff record of type 0, which the program holds for an empty slot.
    Unknown,
}

/// A spell whose effects count on the player, with what its amounts are
/// worked out from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Carried {
    spell: u32,
    level: u16,
    instrument: u32,
    direction: Direction,
    settled: bool,
    penalties_raised: bool,
}

impl Carried {
    /// An item's worn spell, cast at the item's own level or, where it names
    /// none, at the player's. None for a worn effect that isn't passive.
    #[must_use]
    pub fn worn(worn: &WornEffect, player_level: u16) -> Option<Self> {
        if worn.effect_type != PASSIVE {
            return None;
        }
        Some(Self {
            spell: worn.spell_id,
            level: match worn.level {
                0 => player_level,
                level => u16::try_from(level).ok()?,
            },
            instrument: NEUTRAL,
            direction: Direction::AsWritten,
            settled: true,
            penalties_raised: false,
        })
    }

    /// A buff record, received or modelled.
    #[must_use]
    pub fn record(buff: &Buff) -> Self {
        Self {
            spell: buff.spell_id,
            level: u16::from(buff.caster_level),
            instrument: u32::from(buff.bard_modifier),
            direction: match buff.effect_type {
                0 => Direction::Unknown,
                REVERSED => Direction::Reversed,
                _ => Direction::AsWritten,
            },
            settled: true,
            penalties_raised: false,
        }
    }

    /// A landing where nothing is known of its caster. Its instrument is left
    /// out: the program scales by it only for a Bard's spell.
    #[must_use]
    pub fn landed(effect: &SpellEffect) -> Self {
        Self {
            instrument: NEUTRAL,
            ..Self::landing(effect, None)
        }
    }

    /// A landing as its action gave it, in the direction of the record the
    /// program would hold for it. Without one it counts as the spell is
    /// written.
    #[must_use]
    pub fn landing(effect: &SpellEffect, held: Option<&Self>) -> Self {
        Self {
            spell: u32::from(effect.spell_id),
            level: effect.caster_level,
            instrument: effect.instrument_modifier,
            direction: held.map_or(Direction::AsWritten, |held| held.direction),
            settled: false,
            penalties_raised: false,
        }
    }

    /// The buff on a server with this player killing ruleset
    /// ([`WorldRules::pvp`](crate::rules::WorldRules::pvp)), which only a total of
    /// resists asks for.
    #[must_use]
    pub const fn under_pvp_rule(mut self, rule: u32) -> Self {
        self.penalties_raised = rule != 0;
        self
    }

    /// The spell.
    #[must_use]
    pub const fn spell(&self) -> u32 {
        self.spell
    }

    /// The level its amounts are worked out at, 0 where none is known.
    #[must_use]
    pub const fn level(&self) -> u16 {
        self.level
    }

    /// Whether what it adds to a sum is known to come on top of the rest. A
    /// landing may replace a buff already counted. A total that takes the
    /// strongest term rather than the sum needs no such proof.
    #[must_use]
    pub const fn settled(&self) -> bool {
        self.settled
    }

    /// Whether no instrument changed its strength.
    #[must_use]
    pub const fn plain(&self) -> bool {
        matches!(self.instrument, 0 | NEUTRAL)
    }

    /// Whether its effects are known to count as the spell writes them, for
    /// one that has no amount to turn round ([`Self::amount`] already does).
    #[must_use]
    pub fn as_written(&self) -> bool {
        self.direction == Direction::AsWritten
    }

    /// What one of its effects adds, None where that can't be worked out.
    /// `effect` and `formula` are the effect's, and `at_level` evaluates it at
    /// a level.
    ///
    /// Formulas 60 and 70 are unread. Without a caster level only a fixed
    /// amount is known.
    pub fn amount(
        &self,
        dialect: GameDialect,
        effect: u32,
        formula: u32,
        at_level: impl FnOnce(u16) -> Option<i64>,
    ) -> Option<i64> {
        if matches!(formula, 60 | 70) || (self.level == 0 && !matches!(formula, 0 | 100)) {
            return None;
        }
        let written = at_level(self.level)?;
        let amount = if unscaled(effect) {
            written
        } else {
            scale_instrument_effect(dialect, written, self.instrument)?
        };
        let amount = if self.penalties_raised && resist_penalty(effect, amount) {
            amount.checked_add(amount / 2)?
        } else {
            amount
        };
        match self.direction {
            Direction::AsWritten => Some(amount),
            Direction::Reversed if keeps_strongest(effect) => Some(amount),
            Direction::Reversed => amount.checked_neg(),
            Direction::Unknown => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buff(effect_type: u8, caster_level: u8, bard_modifier: u8) -> Buff {
        Buff {
            spell_id: 42,
            caster_level,
            effect_type,
            bard_modifier,
            duration_ticks: 10,
            counters: 0,
            caster_id: 0,
        }
    }

    const STRENGTH: u32 = 4;

    /// Ten and a point a level, or a fixed ten.
    fn amount(carried: Carried, dialect: GameDialect, formula: u32) -> Option<i64> {
        carried.amount(dialect, STRENGTH, formula, |level| {
            Some(match formula {
                100 => 10,
                _ => 10 + i64::from(level),
            })
        })
    }

    #[test]
    fn a_record_of_type_four_counts_the_other_way() {
        use GameDialect::Titanium;
        for (record_type, expected) in [(2, Some(30)), (4, Some(-30)), (0, None)] {
            let carried = Carried::record(&buff(record_type, 20, 10));
            assert_eq!(amount(carried, Titanium, 102), expected);
            assert_eq!(carried.as_written(), record_type == 2);
        }
        // The instrument scales the amount before it is turned round.
        let song = Carried::record(&buff(4, 20, 21));
        assert_eq!(amount(song, Titanium, 102), Some(-63));
        assert!(!song.plain());
    }

    #[test]
    fn a_reversed_record_leaves_an_effect_kept_by_strength_as_it_is() {
        let carried = Carried::record(&buff(4, 20, 10));
        let amount = |effect| carried.amount(GameDialect::Titanium, effect, 100, |_| Some(10));
        for summed in [4, 7, 14, 40, 46, 99, 159, 234, 246, 262] {
            assert_eq!(amount(summed), Some(-10), "{summed}");
        }
        for strongest in [3, 11, 98, 114, 119, 168, 195] {
            assert_eq!(amount(strongest), Some(10), "{strongest}");
        }
    }

    #[test]
    fn an_effect_kept_by_strength_takes_the_worst_penalty_or_the_best_gain() {
        let total = |effect, amounts: &[i64]| {
            amounts
                .iter()
                .fold(0, |total, amount| total_with(effect, total, *amount))
        };
        for (amounts, summed, strongest) in [
            (&[10, 25, 10][..], 45, 25),
            (&[10, -5, -20, 30], 15, -20),
            (&[], 0, 0),
        ] {
            assert_eq!(total(STRENGTH, amounts), summed);
            assert_eq!(total(3, amounts), strongest);
            assert_eq!(total(195, amounts), strongest);
        }
    }

    #[test]
    fn a_landing_keeps_its_instrument_only_where_the_caster_is_known() {
        let effect = SpellEffect {
            target_id: 7,
            caster_id: 7,
            caster_level: 20,
            instrument_modifier: 21,
            spell_id: 42,
            spell_level: 1,
            effect_flag: 4,
            push: None,
        };
        let amount = |carried| amount(carried, GameDialect::Titanium, 100);
        assert_eq!(amount(Carried::landing(&effect, None)), Some(21));
        assert_eq!(amount(Carried::landed(&effect)), Some(10));
        let applied = Carried::from(&Application::Landing(&effect));
        assert_eq!(applied, Carried::landed(&effect));
        assert!(!applied.settled());
        // A landing counts in the direction of the record it is held as.
        let held = Carried::record(&buff(4, 20, 10));
        assert_eq!(amount(Carried::landing(&effect, Some(&held))), Some(-21));
    }

    #[test]
    fn a_missing_level_leaves_only_fixed_amounts_known() {
        let carried = Carried::record(&buff(2, 0, 10));
        assert_eq!(amount(carried, GameDialect::Titanium, 100), Some(10));
        assert_eq!(amount(carried, GameDialect::Titanium, 102), None);
        for unread in [60, 70] {
            let levelled = Carried::record(&buff(2, 20, 10));
            assert_eq!(amount(levelled, GameDialect::Titanium, unread), None);
        }
    }

    #[test]
    fn an_instrument_is_read_by_the_connected_generation() {
        let song = Carried::record(&buff(2, 20, 21));
        assert_eq!(amount(song, GameDialect::Titanium, 100), Some(21));
        assert_eq!(amount(song, GameDialect::EqMac, 100), None);
    }

    #[test]
    fn an_instrument_leaves_the_hastes_as_they_are() {
        let song = Carried::record(&buff(2, 20, 21));
        let amount = |effect| song.amount(GameDialect::Titanium, effect, 100, |_| Some(10));
        for unscaled in [0x0b, 0x62, 0x77] {
            assert_eq!(amount(unscaled), Some(10), "{unscaled}");
        }
        assert_eq!(amount(3), Some(21));
    }

    #[test]
    fn player_killing_raises_a_penalty_to_a_resist_by_half() {
        let amount = |rule, effect, value| {
            Carried::record(&buff(2, 20, 10))
                .under_pvp_rule(rule)
                .amount(GameDialect::Titanium, effect, 100, |_| Some(value))
        };
        for resist in 46..=50 {
            assert_eq!(amount(0, resist, -5), Some(-5), "{resist}");
            assert_eq!(amount(4, resist, -5), Some(-7), "{resist}");
            assert_eq!(amount(4, resist, 5), Some(5), "{resist}");
        }
        for other in [45, 51, 111] {
            assert_eq!(amount(4, other, -5), Some(-5), "{other}");
        }
    }

    #[test]
    fn a_worn_spell_takes_the_players_level_only_where_it_names_none() {
        let worn = |effect_type, level| WornEffect {
            spell_id: 42,
            effect_type,
            level,
            level2: 0,
        };
        let at = |level| {
            let carried = Carried::worn(&worn(2, level), 30).unwrap();
            assert!(carried.settled());
            amount(carried, GameDialect::EqMac, 102)
        };
        assert_eq!(at(0), Some(40));
        assert_eq!(at(5), Some(15));
        assert_eq!(Carried::worn(&worn(1, 5), 30), None);
        assert_eq!(Carried::worn(&worn(2, 70_000), 30), None);
    }
}
