//! The round trip times a session keeps for `/netstats`.

use super::{
    tests::{packet, session},
    PingTimes,
};
use std::time::{Duration, Instant};

fn ago(millis: u64) -> Instant {
    Instant::now()
        .checked_sub(Duration::from_millis(millis))
        .unwrap()
}

#[test]
fn every_time_is_0_until_measured() {
    let (session, _peer) = session();
    assert_eq!(session.ping_times(), PingTimes::default());
}

#[test]
fn the_statistics_exchange_gives_the_last_low_high_and_mean() {
    let (mut session, _peer) = session();
    for (token, millis) in [(5u16, 80), (6, 40)] {
        session.stats_request = Some((token, ago(millis)));
        session
            .accept(&packet(&session, 8, token, &[0; 36]))
            .unwrap();
        assert!(session.stats_request.is_none());
    }
    // An answer to an earlier request is not a round trip.
    session.stats_request = Some((7, ago(500)));
    session.accept(&packet(&session, 8, 6, &[0; 36])).unwrap();
    let ping = session.ping_times();
    assert!((40..140).contains(&ping.last), "{ping:?}");
    assert_eq!(ping.master, ping.last);
    assert_eq!(ping.low, ping.last);
    assert!((80..180).contains(&ping.high), "{ping:?}");
    assert!(
        ping.average > ping.low && ping.average < ping.high,
        "{ping:?}"
    );
    assert_eq!(ping.reliable_average, 0);
}

#[test]
fn the_reliable_mean_counts_packets_acknowledged_on_their_first_send() {
    let (mut session, _peer) = session();
    for payload in *b"abc" {
        session.send(1, &[payload]).unwrap();
    }
    session.pending[0].sent = ago(200);
    // Resent: its acknowledgment cannot say which send it answers.
    session.pending[1].sent = ago(10);
    session.pending[1].attempts = 2;
    session.pending[2].sent = ago(300);
    session.accept(&packet(&session, 0x11, 2, &[])).unwrap();
    session.accept(&packet(&session, 0x15, 1, &[])).unwrap();
    assert!(session.pending.is_empty());
    let reliable = session.ping_times().reliable_average;
    assert!((250..350).contains(&reliable), "{reliable}");
    assert_eq!(session.ping_times().last, 0);
}
