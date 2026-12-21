//! The time a session's timers read.
//!
//! A session asks this module, not [`Instant`], what time it is. It is the
//! same thing outside this crate's own tests; those can hold the clock and
//! move it by hand, so that minutes of retries and silence take no real time
//! and come out the same on every run.

use std::time::{Duration, Instant};

/// The time now.
#[cfg(not(test))]
pub(crate) fn now() -> Instant {
    Instant::now()
}

/// The time now, or the time this thread's test holds the clock at.
#[cfg(test)]
pub(crate) fn now() -> Instant {
    held::now()
}

/// How long ago `earlier` was; nothing for a time still to come.
pub(crate) fn since(earlier: Instant) -> Duration {
    now().saturating_duration_since(earlier)
}

/// A clock a test moves by hand.
#[cfg(test)]
pub(crate) mod held {
    use std::{
        cell::Cell,
        marker::PhantomData,
        time::{Duration, Instant},
    };

    thread_local! {
        static HELD: Cell<Option<Instant>> = const { Cell::new(None) };
    }

    pub(super) fn now() -> Instant {
        HELD.get().unwrap_or_else(Instant::now)
    }

    /// Holds this thread's clock until it is dropped.
    pub(crate) struct HeldClock {
        /// Holding is a thread's own business, so the holder stays on it.
        _thread: PhantomData<*const ()>,
    }

    impl HeldClock {
        /// Holds the clock at the present.
        pub(crate) fn hold() -> Self {
            assert!(HELD.get().is_none(), "this thread's clock is already held");
            HELD.set(Some(Instant::now()));
            Self {
                _thread: PhantomData,
            }
        }

        /// Moves the held clock on.
        #[allow(clippy::unused_self)] // Only the holder may move it.
        pub(crate) fn advance(&self, by: Duration) {
            HELD.set(HELD.get().map(|now| now + by));
        }
    }

    impl Drop for HeldClock {
        fn drop(&mut self) {
            HELD.set(None);
        }
    }

    #[test]
    fn a_held_clock_moves_only_by_hand_and_lets_go() {
        let clock = HeldClock::hold();
        let start = super::now();
        assert_eq!(super::now(), start);
        clock.advance(Duration::from_secs(3));
        assert_eq!(super::since(start), Duration::from_secs(3));
        assert_eq!(
            super::since(super::now() + Duration::from_secs(1)),
            Duration::ZERO
        );
        drop(clock);
        assert!(HELD.get().is_none());
    }
}
