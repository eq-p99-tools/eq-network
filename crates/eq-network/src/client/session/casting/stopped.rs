//! The casts a song stop let go of, for as long as the server can still
//! answer them.
//!
//! The program forgets its cast when it sends the stop (0x40f06d, read R16),
//! so the next one goes at once and can be on its way before the server has
//! answered the stopped one. No answer names the request it is for. The
//! server takes requests in order, though, so every answer to a stopped cast
//! comes before the first answer to the cast after it, and an answer that
//! could belong to either is the stopped cast's.
use super::Source;
use std::time::{Duration, Instant};

/// How long an answer to a stopped cast is looked for.
const KEPT: Duration = super::ACK_TIMEOUT;

/// A cast that goes out this long after a stop takes the next answer that fits
/// it: the server has answered the stop by then, if it answers at all.
const ANSWERED: Duration = Duration::from_secs(1);

/// One cast a song stop let go of.
pub(super) struct StoppedCast {
    /// The spell the server knows it by: the one it began, else the one
    /// asked for.
    pub spell: u32,
    /// The spell asked for, where the server began another.
    pub requested: Option<u32>,
    pub source: Option<Source>,
    /// The server has not said that it began.
    pub start_owed: bool,
    /// When the request that the server may still answer went out: the cast
    /// itself where its start is owed, else the stop.
    pub asked: Instant,
}

impl StoppedCast {
    fn names(&self, spell: u32) -> bool {
        self.spell == spell || self.requested == Some(spell)
    }
}

struct Kept {
    cast: StoppedCast,
    since: Instant,
    /// Another cast went out after the stop.
    followed: bool,
    /// The server answered a later cast, so by its order it owes this one
    /// nothing more, or it had the time to.
    passed: bool,
}

/// The stopped casts still kept, oldest first.
#[derive(Default)]
pub(super) struct StoppedCasts(Vec<Kept>);

impl StoppedCasts {
    pub fn stop(&mut self, cast: StoppedCast, now: Instant) {
        self.0.push(Kept {
            cast,
            since: now,
            followed: false,
            passed: false,
        });
    }

    /// A new cast went out. An answer naming its spell can't be for a stopped
    /// cast the server is already past.
    pub fn submitted(&mut self, spell: u32, now: Instant) {
        for kept in &mut self.0 {
            kept.followed = true;
            kept.passed |= now.saturating_duration_since(kept.since) >= ANSWERED;
        }
        self.0
            .retain(|kept| !(kept.passed && kept.cast.names(spell)));
    }

    /// The server answered the cast that went out after the stops, which it
    /// knows by these spells: from here on they name that cast.
    pub fn passed(&mut self, spells: [Option<u32>; 2]) {
        self.0.retain(|kept| {
            !(kept.followed && spells.into_iter().flatten().any(|s| kept.cast.names(s)))
        });
        for kept in &mut self.0 {
            kept.passed = kept.followed;
        }
    }

    /// Whether the player's own cast start is the one a stopped cast still
    /// owes, which it then owes no more.
    pub fn takes_start(&mut self, spell: u32) -> bool {
        self.0
            .iter_mut()
            .find(|kept| kept.cast.start_owed && kept.cast.names(spell))
            .is_some_and(|kept| std::mem::take(&mut kept.cast.start_owed))
    }

    /// Whether the end of a cast of this spell, on this slot where the answer
    /// has one, is a stopped cast's and another cast has gone out since: when
    /// the stopped one's request went out. A cast that ends before it began was
    /// refused and owes no start.
    pub fn takes_end(&mut self, spell: u32, slot: Option<u32>) -> Option<Instant> {
        self.0
            .iter_mut()
            .find(|kept| {
                kept.cast.names(spell)
                    && slot.is_none_or(|slot| Source::accepts_refresh(kept.cast.source, slot))
            })
            .and_then(|kept| {
                kept.cast.start_owed = false;
                kept.followed.then_some(kept.cast.asked)
            })
    }

    /// Whether an answer that names no spell can still be a stopped cast's:
    /// when the oldest such cast's request went out.
    pub fn may_answer(&self) -> Option<Instant> {
        self.0
            .iter()
            .filter(|kept| !kept.passed)
            .map(|kept| kept.cast.asked)
            .min()
    }

    /// Forgets the casts whose answers are no longer looked for.
    pub fn expire(&mut self, now: Instant) {
        self.0
            .retain(|kept| now.saturating_duration_since(kept.since) < KEPT);
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}
