//! Drive the retry clock with a loopback peer, without waiting for a real outage.
use super::{
    tests::{packet, session},
    Session,
};
use std::{net::UdpSocket, time::Duration};

fn titanium_zone() -> (Session, UdpSocket) {
    let (link, peer) = session();
    (link.with_titanium_zone_timeouts(), peer)
}

#[test]
fn a_quiet_zone_can_recover_after_the_warning_without_losing_its_pending_packet() {
    let (mut link, _peer) = titanium_zone();
    link.send(1, b"still pending").unwrap();
    let start = link.pending[0].sent;
    link.last_receive = start;
    for second in 1..=70 {
        link.service_reliability(start + Duration::from_secs(second))
            .unwrap();
    }
    assert_eq!(link.pending.len(), 1);
    assert_eq!(link.sent_count.get(), 71);
    assert_eq!(link.last_receive, start);
    link.accept(&packet(&link, 0x15, 0, &[])).unwrap();
    assert!(link.pending.is_empty());
    assert_eq!(link.reliable_count, 0);
}

#[test]
fn an_unacknowledged_gap_ages_from_first_send_despite_other_traffic() {
    let (mut link, _peer) = titanium_zone();
    link.send(1, b"gap").unwrap();
    let start = link.pending[0].sent;
    link.send(1, b"next").unwrap();
    link.accept(&packet(&link, 0x11, 1, &[])).unwrap();
    assert_eq!(link.pending.len(), 1);
    assert_eq!(link.pending[0].sequence, 0);
    link.last_receive = start + Duration::from_secs(170);
    link.service_reliability(start + Duration::from_secs(180))
        .unwrap();
    assert_eq!(link.sent_count.get(), 3);
    // At the next due retry the packet is over age, even after the resend.
    let error = link
        .service_reliability(start + Duration::from_secs(181))
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "server did not acknowledge a reliable packet"
    );
    assert_eq!(link.sent_count.get(), 3);
}

#[test]
fn receive_silence_has_a_separate_three_minute_limit_in_a_titanium_zone() {
    let (mut link, _peer) = titanium_zone();
    let start = link.last_receive;
    link.service_reliability(start + Duration::from_millis(179_999))
        .unwrap();
    let error = link
        .service_reliability(start + Duration::from_secs(180))
        .unwrap_err();
    assert_eq!(error.to_string(), "server stopped responding");
}

#[test]
fn other_sessions_keep_the_existing_attempt_and_receive_limits() {
    let (mut link, _peer) = session();
    link.send(1, b"ordinary").unwrap();
    let start = link.pending[0].sent;
    for second in 1..15 {
        link.service_reliability(start + Duration::from_secs(second))
            .unwrap();
    }
    let error = link
        .service_reliability(start + Duration::from_secs(15))
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "server did not acknowledge a reliable packet"
    );
    let (mut quiet, _peer) = session();
    let error = quiet
        .service_reliability(quiet.last_receive + Duration::from_secs(60))
        .unwrap_err();
    assert_eq!(error.to_string(), "server stopped responding");
}
