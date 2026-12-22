use super::{Answered, Late, Repeat, Rules, Waiting, MOST_KEPT, SETTLED};
use crate::client::{
    session::feature::{testing, Out, Sink},
    ClientEvent, GapKind,
};
use anyhow::Result;
use eq_network_game::{
    command::EncodedCommand,
    waits::{WaitState, WaitedRequest},
    world::WorldEvent,
};
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(5);
const AGAIN: Duration = Duration::from_secs(10);
/// The admission every turn here belongs to.
const SESSION: u64 = 5;

const SPENDS: Rules = Rules {
    whom: "the merchant",
    limit: LIMIT,
    repeat: Repeat::After(AGAIN),
    late: Late::Applies,
};

const HARMLESS: Rules = Rules {
    whom: "the guildmaster",
    limit: LIMIT,
    repeat: Repeat::AtOnce,
    late: Late::Applies,
};

fn waits<T>(rules: Rules) -> Waiting<T> {
    Waiting::under(WaitedRequest::Practice, rules)
}

/// A request of twelve bytes sent at `now`; how the host was told it stands.
fn sent<T>(waiting: &mut Waiting<T>, asked: T, now: Instant) -> Vec<WaitState> {
    let packet = eq_network_game::training::titanium_train(42, 7).unwrap();
    let outcome = testing::run(|out| {
        out.now = now;
        waiting.sent(asked, &packet, SESSION, out)
    });
    outcome.result.unwrap();
    states(&outcome.events)
}

/// How the host was told the requests stand.
fn states(events: &[ClientEvent]) -> Vec<WaitState> {
    events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::World(WorldEvent::RequestWait(wait)) => {
                assert_eq!(wait.session_id, SESSION);
                assert_eq!(wait.event.request, WaitedRequest::Practice);
                Some(wait.event.state)
            }
            _ => None,
        })
        .collect()
}

/// The records of what went unanswered: the opcode, name, length and kind.
fn gaps(events: &[ClientEvent]) -> Vec<(u16, Option<&'static str>, usize, GapKind)> {
    events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::Gap(gap) => {
                assert_eq!(gap.sample, None);
                Some((gap.opcode, gap.name, gap.max_length, gap.kind.clone()))
            }
            _ => None,
        })
        .collect()
}

fn seconds(count: u64) -> Duration {
    Duration::from_secs(count)
}

/// A connection whose server was last heard, and has left something we sent
/// unacknowledged, for so many seconds.
#[derive(Clone, Copy)]
struct Link {
    unheard: u64,
    /// When it was last heard, on a connection that keeps the time.
    heard_at: Option<Instant>,
    unacknowledged: u64,
}

/// A connection that is broken for so many seconds, both ways.
impl From<u64> for Link {
    fn from(broken: u64) -> Self {
        Self {
            unheard: broken,
            heard_at: None,
            unacknowledged: broken,
        }
    }
}

impl Sink for Link {
    fn send(&mut self, _: &EncodedCommand) -> Result<()> {
        anyhow::bail!("nothing may be sent again")
    }
    fn send_unreliable(&mut self, _: &EncodedCommand) -> Result<()> {
        anyhow::bail!("nothing may be sent again")
    }
    fn last_received_seconds(&self) -> u64 {
        self.unheard
    }
    fn last_received_at(&self) -> Option<Instant> {
        self.heard_at
    }
    fn unacknowledged_seconds(&self) -> u64 {
        self.unacknowledged
    }
}

/// One turn of the loop at `now`: whether a limit passed, and the lines the
/// log got.
fn turn<T>(waiting: &mut Waiting<T>, now: Instant, link: impl Into<Link>) -> (bool, Vec<String>) {
    let (expired, events) = events(waiting, now, link);
    let lines = events
        .into_iter()
        .filter_map(|event| match event {
            ClientEvent::Diagnostic(said) => Some(said),
            _ => None,
        })
        .collect();
    (expired, lines)
}

/// One turn of the loop at `now`: whether a limit passed, and all the host
/// was told.
fn events<T>(
    waiting: &mut Waiting<T>,
    now: Instant,
    link: impl Into<Link>,
) -> (bool, Vec<ClientEvent>) {
    let mut link = link.into();
    let outcome = testing::run(|out| {
        waiting.tick(
            now,
            SESSION,
            &mut Out {
                now,
                sink: &mut link,
                log: &mut *out.log,
                wire: out.wire,
                sender: out.sender,
            },
        )
    });
    (outcome.result.unwrap(), outcome.events)
}

#[test]
fn an_answer_in_time_ends_the_wait_without_a_word() {
    let start = Instant::now();
    let mut waiting = waits(SPENDS);
    sent(&mut waiting, 7, start);
    assert!(waiting.is_active());
    assert_eq!(
        waiting.check(|asked| *asked == 7).unwrap_err().reason(),
        "Wait for an answer from the merchant"
    );
    assert!(waiting.check(|asked| *asked == 8).is_ok());
    assert_eq!(
        turn(&mut waiting, start + LIMIT.saturating_sub(seconds(1)), 0),
        (false, vec![])
    );
    assert_eq!(waiting.answered(|asked| *asked == 8), None);
    assert_eq!(
        waiting.answered(|asked| *asked == 7),
        Some(Answered {
            asked: 7,
            in_time: true
        })
    );
    assert!(!waiting.is_active());
    assert!(waiting.check(|asked| *asked == 7).is_ok());
    assert_eq!(turn(&mut waiting, start + LIMIT * 9, 0), (false, vec![]));
}

#[test]
fn a_passed_limit_ends_the_hold_and_is_logged_once() {
    let start = Instant::now();
    let mut waiting = waits(SPENDS);
    sent(&mut waiting, 7, start);
    let (expired, lines) = turn(&mut waiting, start + LIMIT, 0);
    assert!(expired);
    assert_eq!(
        lines,
        ["Request 0x11d2 (practice) unanswered: stopped waiting after 5000 ms"]
    );
    assert!(!waiting.is_active());
    assert_eq!(waiting.late().collect::<Vec<_>>(), [&7]);
    assert_eq!(
        turn(&mut waiting, start + LIMIT + seconds(1), 0),
        (false, vec![])
    );
}

#[test]
fn what_could_spend_twice_may_not_go_again_until_the_first_is_given_up() {
    let start = Instant::now();
    let mut waiting = waits(SPENDS);
    sent(&mut waiting, 7, start);
    turn(&mut waiting, start + LIMIT, 0);
    let again = |waiting: &Waiting<i32>| waiting.check(|asked| *asked == 7);
    assert_eq!(
        again(&waiting).unwrap_err().reason(),
        "No answer from the merchant yet. Try again in a moment"
    );
    assert!(waiting.check(|asked| *asked == 8).is_ok());
    turn(&mut waiting, start + LIMIT + SETTLED, 0);
    turn(
        &mut waiting,
        start + LIMIT + AGAIN.saturating_sub(seconds(1)),
        0,
    );
    assert!(again(&waiting).is_err());
    turn(&mut waiting, start + LIMIT + AGAIN, 0);
    assert!(again(&waiting).is_ok());
    assert_eq!(waiting.late().count(), 0);
}

#[test]
fn what_is_the_same_done_twice_may_go_again_at_the_limit() {
    let start = Instant::now();
    let mut waiting = waits(HARMLESS);
    sent(&mut waiting, 7, start);
    assert!(waiting.check(|asked| *asked == 7).is_err());
    turn(&mut waiting, start + LIMIT, 0);
    assert!(waiting.check(|asked| *asked == 7).is_ok());
}

#[test]
fn a_late_answer_settles_the_request_once_at_every_stage() {
    let start = Instant::now();
    for after in [LIMIT, LIMIT + AGAIN, LIMIT * 100] {
        let mut waiting = waits(SPENDS);
        sent(&mut waiting, 7, start);
        turn(&mut waiting, start + LIMIT, 0);
        turn(&mut waiting, start + after, 0);
        assert_eq!(
            waiting.answered(|asked| *asked == 7),
            Some(Answered {
                asked: 7,
                in_time: false
            })
        );
        assert_eq!(waiting.answered(|asked| *asked == 7), None);
        assert!(waiting.check(|asked| *asked == 7).is_ok());
    }
}

#[test]
fn an_answer_goes_to_the_request_still_waited_for_then_to_older_ones() {
    let start = Instant::now();
    let mut waiting = waits(SPENDS);
    sent(&mut waiting, ("first", 7), start);
    turn(&mut waiting, start + LIMIT, 0);
    turn(&mut waiting, start + LIMIT + AGAIN, 0);
    sent(&mut waiting, ("second", 7), start + LIMIT + AGAIN);
    let mut take = || {
        waiting
            .answered(|(_, key)| *key == 7)
            .map(|answered| answered.asked.0)
    };
    assert_eq!(take(), Some("second"));
    assert_eq!(take(), Some("first"));
    assert_eq!(take(), None);
}

#[test]
fn a_broken_link_passes_no_limit() {
    let start = Instant::now();
    let mut waiting = waits(SPENDS);
    sent(&mut waiting, 7, start);
    // Nothing at all arrives for a minute: the request is no worse off than
    // everything else.
    for second in 3..=60 {
        assert_eq!(
            turn(&mut waiting, start + seconds(second), second),
            (false, vec![])
        );
    }
    assert!(waiting.is_active());
    // Heard again at 61 s, the server first gets the time to repeat what was
    // lost.
    let heard = start + seconds(61);
    assert!(!turn(&mut waiting, heard, 0).0);
    assert!(waiting.is_active());
    assert!(turn(&mut waiting, heard + SETTLED, 0).0);
    // The next stage waits for a live link too.
    turn(&mut waiting, heard + AGAIN * 3, 12);
    assert!(waiting.check(|asked| *asked == 7).is_err());
    let heard = heard + AGAIN * 3 + SETTLED;
    turn(&mut waiting, heard, 0);
    assert!(waiting.check(|asked| *asked == 7).is_err());
    turn(&mut waiting, heard + SETTLED, 0);
    assert!(waiting.check(|asked| *asked == 7).is_ok());
}

#[test]
fn a_quiet_server_ends_the_hold_but_the_same_waits_until_it_is_heard() {
    let start = Instant::now();
    let quiet = |second| Link {
        unheard: second,
        heard_at: None,
        unacknowledged: 0,
    };
    let mut waiting = waits(SPENDS);
    sent(&mut waiting, 7, start);
    // It acknowledged the request and then said nothing at all.
    assert!(!turn(&mut waiting, start + seconds(4), quiet(4)).0);
    assert!(turn(&mut waiting, start + LIMIT, quiet(5)).0);
    assert!(!waiting.is_active());
    for second in 6..=60 {
        turn(&mut waiting, start + seconds(second), quiet(second));
        assert!(waiting.check(|asked| *asked == 7).is_err());
    }
    let heard = start + seconds(61);
    // One datagram, and the server is quiet again.
    turn(&mut waiting, heard, quiet(0));
    assert!(waiting.check(|asked| *asked == 7).is_err());
    turn(&mut waiting, heard + SETTLED, quiet(SETTLED.as_secs()));
    assert!(waiting.check(|asked| *asked == 7).is_ok());
}

#[test]
fn one_datagram_after_the_limit_is_enough_wherever_it_falls_between_the_turns() {
    let start = Instant::now();
    let ended = start + LIMIT;
    let tick = Duration::from_millis(50);
    // Whole seconds tell a datagram within a second of the limit from none only
    // if the server is heard again; the exact time always does.
    for (after, exact) in [(0, true), (3, true), (20, true), (3, false), (20, false)] {
        for phase in 1..50 {
            let heard = ended + seconds(after) + Duration::from_millis(phase);
            let mut waiting = waits(SPENDS);
            sent(&mut waiting, 7, start);
            let mut now = ended;
            let given_up = loop {
                let last = if now < heard { start } else { heard };
                let quiet = Link {
                    unheard: now.duration_since(last).as_secs(),
                    heard_at: exact.then_some(last),
                    unacknowledged: 0,
                };
                turn(&mut waiting, now, quiet);
                if waiting.late().next().is_none() {
                    break now;
                }
                assert!(now < heard + AGAIN * 2, "{after} s and {phase} ms");
                now += tick;
            };
            let due = (ended + AGAIN).max(heard + SETTLED);
            // Whole seconds count from the earliest it can have come.
            let early = if exact { Duration::ZERO } else { seconds(1) };
            assert!(
                given_up + early >= due && given_up <= due + tick * 2,
                "{after} s and {phase} ms"
            );
        }
    }
}

#[test]
fn a_datagram_from_before_the_limit_is_no_reason_to_give_up() {
    let start = Instant::now();
    let mut waiting = waits(SPENDS);
    sent(&mut waiting, 7, start);
    let heard = start + LIMIT.saturating_sub(Duration::from_millis(200));
    for second in 5..60 {
        let now = start + seconds(second);
        let quiet = Link {
            unheard: now.saturating_duration_since(heard).as_secs(),
            heard_at: None,
            unacknowledged: 0,
        };
        turn(&mut waiting, now, quiet);
        assert!(waiting.check(|asked| *asked == 7).is_err());
    }
}

#[test]
fn a_silence_before_the_limit_does_not_move_it() {
    let start = Instant::now();
    let mut waiting = waits(SPENDS);
    sent(&mut waiting, 7, start);
    turn(&mut waiting, start, 3);
    assert!(!turn(&mut waiting, start + SETTLED, 0).0);
    assert!(turn(&mut waiting, start + LIMIT, 0).0);
}

#[test]
fn a_closed_window_releases_its_requests_and_keeps_them_for_late_answers() {
    let start = Instant::now();
    let mut waiting = waits(SPENDS);
    sent(&mut waiting, (9, 1), start);
    sent(&mut waiting, (8, 2), start);
    assert!(waiting.release(start, Late::Applies, |(merchant, _)| *merchant == 9));
    assert!(!waiting.release(start, Late::Applies, |(merchant, _)| *merchant == 9));
    assert_eq!(waiting.active().collect::<Vec<_>>(), [&(8, 2)]);
    assert!(waiting.check(|asked| *asked == (9, 1)).is_err());
    assert_eq!(waiting.open().collect::<Vec<_>>(), [&(8, 2), &(9, 1)]);
    waiting.clear();
    assert_eq!(waiting.open().count(), 0);
}

#[test]
fn only_so_many_old_requests_are_kept_and_never_at_the_cost_of_a_live_one() {
    let start = Instant::now();
    let mut waiting = waits(SPENDS);
    for asked in 0..=MOST_KEPT {
        sent(&mut waiting, asked, start);
    }
    turn(&mut waiting, start + LIMIT, 0);
    sent(&mut waiting, 99, start + LIMIT);
    let kept: Vec<_> = waiting.open().copied().collect();
    assert_eq!(kept.len(), MOST_KEPT + 1);
    assert_eq!((kept[0], kept[1]), (99, 1));
}

#[test]
fn the_host_hears_how_the_requests_stand_and_gets_one_record_of_the_silence() {
    use WaitState::{Late as Unanswered, Settled, Waiting as Waits};
    let start = Instant::now();
    let unanswered = (0x11d2, Some("practice"), 12, GapKind::Unanswered);
    let mut waiting = waits(SPENDS);
    assert_eq!(sent(&mut waiting, 7, start), [Waits]);
    assert_eq!(sent(&mut waiting, 8, start), []);
    waiting.answered(|asked| *asked == 8);
    let (_, told) = events(&mut waiting, start, 0);
    assert_eq!((states(&told), gaps(&told)), (vec![], vec![]));
    let (_, told) = events(&mut waiting, start + LIMIT, 0);
    assert_eq!(states(&told), [Unanswered]);
    assert_eq!(gaps(&told), std::slice::from_ref(&unanswered));
    turn(&mut waiting, start + LIMIT + SETTLED, 0);
    let (_, told) = events(&mut waiting, start + LIMIT + AGAIN, 0);
    assert_eq!((states(&told), gaps(&told)), (vec![Settled], vec![]));

    // Where the same may go again at once, the host still hears of it, and
    // that the matter is over as soon as the server was heard from.
    let mut waiting = waits(HARMLESS);
    sent(&mut waiting, 7, start);
    let (_, told) = events(&mut waiting, start + LIMIT, 0);
    assert_eq!(states(&told), [Unanswered]);
    assert_eq!(gaps(&told), [unanswered]);
    let heard = start + LIMIT + SETTLED;
    let (_, told) = events(&mut waiting, heard, 0);
    assert_eq!(states(&told), []);
    let quiet = Link {
        unheard: SETTLED.as_secs(),
        heard_at: None,
        unacknowledged: 0,
    };
    let (_, told) = events(&mut waiting, heard + SETTLED, quiet);
    assert_eq!(states(&told), [Settled]);
}

#[test]
fn an_answer_too_late_to_use_settles_its_request_and_is_not_taken() {
    let start = Instant::now();
    let mut waiting = waits(Rules {
        late: Late::Dropped,
        ..SPENDS
    });
    sent(&mut waiting, 7, start);
    // In time, it is as good as any.
    assert!(waiting.answered(|asked| *asked == 7).is_some());
    sent(&mut waiting, 7, start);
    turn(&mut waiting, start + LIMIT, 0);
    assert_eq!(waiting.answered(|asked| *asked == 7), None);
    assert!(waiting.check(|asked| *asked == 7).is_ok());
    assert_eq!(waiting.open().count(), 0);
}

#[test]
fn an_answer_that_names_no_request_is_taken_only_until_that_is_given_up() {
    let start = Instant::now();
    let rules = Rules {
        late: Late::AppliesUntilGivenUp,
        ..SPENDS
    };
    for (after, taken) in [(AGAIN.saturating_sub(seconds(1)), true), (AGAIN, false)] {
        let mut waiting = waits(rules);
        sent(&mut waiting, 7, start);
        turn(&mut waiting, start + LIMIT, 0);
        turn(&mut waiting, start + LIMIT + SETTLED, 0);
        turn(&mut waiting, start + LIMIT + after, 0);
        assert_eq!(waiting.answered(|asked| *asked == 7).is_some(), taken);
    }
}

#[test]
fn a_request_the_player_took_back_may_have_its_answer_dropped() {
    let start = Instant::now();
    let mut waiting = waits(SPENDS);
    sent(&mut waiting, 7, start);
    waiting.release(start, Late::Dropped, |asked| *asked == 7);
    assert_eq!(waiting.answered(|asked| *asked == 7), None);
    assert_eq!(waiting.open().count(), 0);
}

#[test]
fn what_never_left_is_not_waited_for() {
    /// A connection that fails.
    struct Broken;
    impl Sink for Broken {
        fn send(&mut self, _: &EncodedCommand) -> Result<()> {
            anyhow::bail!("synthetic send failure")
        }
        fn send_unreliable(&mut self, packet: &EncodedCommand) -> Result<()> {
            self.send(packet)
        }
        fn last_received_seconds(&self) -> u64 {
            0
        }
    }
    let mut waiting = waits(SPENDS);
    let request = eq_network_game::request::Request::EndTraining(42);
    let outcome = testing::run(|out| {
        waiting.ask(
            7,
            &request,
            SESSION,
            &mut Out {
                now: out.now,
                sink: &mut Broken,
                log: &mut *out.log,
                wire: out.wire,
                sender: out.sender,
            },
        )
    });
    assert!(outcome.result.is_err());
    assert!(!waiting.is_active());
    let outcome = testing::run(|out| waiting.ask(7, &request, SESSION, out));
    outcome.result.unwrap();
    assert_eq!(outcome.sent.len(), 1);
    assert!(waiting.is_active());
}
