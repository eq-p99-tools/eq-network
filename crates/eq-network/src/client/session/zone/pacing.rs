//! How evenly the zone loop turns.
//!
//! The loop serves the window's commands and every timer once a turn, and a
//! turn ends when a packet arrives or the socket's read timeout passes. The
//! gap between two turns is therefore the longest a command can have sat in
//! its queue and the latest a due timer can be served. This counts those gaps
//! so a session's own log says how the loop was paced.

use std::time::{Duration, Instant};

/// A gap at least this long counts as a slow turn.
const SLOW: Duration = Duration::from_millis(25);

/// The turns of the zone loop since the last report.
#[derive(Debug, Default)]
pub(super) struct Pacing {
    /// When the last turn began.
    last: Option<Instant>,
    /// Gaps measured.
    turns: u32,
    /// Sum of the gaps.
    total: Duration,
    /// The longest gap.
    longest: Duration,
    /// Gaps of [`SLOW`] or more.
    slow: u32,
    /// Commands taken.
    commands: u32,
    /// Sum, over the commands, of the gap before the turn that took each.
    command_total: Duration,
    /// The longest such gap.
    command_longest: Duration,
}

impl Pacing {
    /// Begins a turn and returns the gap since the last one began.
    pub(super) fn turn(&mut self, now: Instant) -> Duration {
        let gap = self
            .last
            .map_or(Duration::ZERO, |last| now.saturating_duration_since(last));
        if self.last.is_some() {
            self.turns = self.turns.saturating_add(1);
            self.total = self.total.saturating_add(gap);
            self.longest = self.longest.max(gap);
            if gap >= SLOW {
                self.slow = self.slow.saturating_add(1);
            }
        }
        self.last = Some(now);
        gap
    }

    /// Counts the commands a turn took. Each arrived at some point in `gap`,
    /// the time since the turn before, so `gap` bounds how long it waited.
    pub(super) fn took(&mut self, commands: usize, gap: Duration) {
        let Ok(count) = u32::try_from(commands) else {
            return;
        };
        if count == 0 {
            return;
        }
        self.commands = self.commands.saturating_add(count);
        self.command_total = self.command_total.saturating_add(gap.saturating_mul(count));
        self.command_longest = self.command_longest.max(gap);
    }

    /// Describes the turns since the last report and starts counting again.
    /// Says nothing where no gap was measured.
    pub(super) fn report(&mut self) -> Option<String> {
        let last = self.last;
        let told = std::mem::take(self);
        self.last = last;
        if told.turns == 0 {
            return None;
        }
        let commands = if told.commands == 0 {
            String::new()
        } else {
            format!(
                "; {} commands waited at most {} ms (mean bound {} ms)",
                told.commands,
                told.command_longest.as_millis(),
                (told.command_total / told.commands).as_millis(),
            )
        };
        Some(format!(
            "Zone loop: {} turns, mean gap {} ms, longest {} ms, {} of {} ms or more{commands}",
            told.turns,
            (told.total / told.turns).as_millis(),
            told.longest.as_millis(),
            told.slow,
            SLOW.as_millis(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(start: Instant, millis: u64) -> Instant {
        start + Duration::from_millis(millis)
    }

    #[test]
    fn the_first_turn_measures_no_gap() {
        let mut pacing = Pacing::default();
        assert_eq!(pacing.turn(Instant::now()), Duration::ZERO);
        assert_eq!(pacing.report(), None);
    }

    #[test]
    fn a_report_tells_the_mean_the_longest_and_the_slow_gaps() {
        let start = Instant::now();
        let mut pacing = Pacing::default();
        pacing.turn(start);
        assert_eq!(pacing.turn(after(start, 10)), Duration::from_millis(10));
        pacing.turn(after(start, 60));
        pacing.turn(after(start, 90));
        assert_eq!(
            pacing.report().as_deref(),
            Some("Zone loop: 3 turns, mean gap 30 ms, longest 50 ms, 2 of 25 ms or more")
        );
    }

    #[test]
    fn a_report_bounds_how_long_commands_waited() {
        let start = Instant::now();
        let mut pacing = Pacing::default();
        pacing.turn(start);
        let gap = pacing.turn(after(start, 40));
        pacing.took(2, gap);
        let gap = pacing.turn(after(start, 50));
        pacing.took(0, gap);
        let gap = pacing.turn(after(start, 60));
        pacing.took(1, gap);
        assert_eq!(
            pacing.report().as_deref(),
            Some(
                "Zone loop: 3 turns, mean gap 20 ms, longest 40 ms, 1 of 25 ms or more; \
                 3 commands waited at most 40 ms (mean bound 30 ms)"
            )
        );
    }

    #[test]
    fn a_report_starts_the_count_again_but_keeps_the_last_turn() {
        let start = Instant::now();
        let mut pacing = Pacing::default();
        pacing.turn(start);
        pacing.turn(after(start, 10));
        assert!(pacing.report().is_some());
        assert_eq!(pacing.report(), None);
        assert_eq!(pacing.turn(after(start, 30)), Duration::from_millis(20));
        assert_eq!(
            pacing.report().as_deref(),
            Some("Zone loop: 1 turns, mean gap 20 ms, longest 20 ms, 0 of 25 ms or more")
        );
    }
}
