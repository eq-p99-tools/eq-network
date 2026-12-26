//! What a session holds while it waits for a missing packet.
use super::{
    tests::{packet, session},
    Session, MAX_ANSWERS, MAX_INFLATED, WINDOW,
};

/// An application whose compressed datagram is far smaller than it is.
fn zeros(length: usize) -> Vec<u8> {
    let mut body = vec![0; length];
    body[..2].copy_from_slice(&[4, 16]);
    body
}

/// Every application the session has ready.
fn drain(session: &mut Session) -> Vec<usize> {
    session
        .applications
        .drain(..)
        .map(|application| application.body.len() + 2)
        .collect()
}

#[test]
fn a_full_window_of_full_packets_waits_for_the_first() {
    let (mut session, _peer) = session();
    // As much as fits an uncompressed datagram of the negotiated size.
    let length = session.max_datagram - 4 - session.crc_bytes;
    let body = zeros(length);
    for sequence in 1..WINDOW {
        session
            .accept(&packet(&session, 9, sequence, &body))
            .unwrap();
    }
    assert_eq!(session.reorder.len(), usize::from(WINDOW) - 1);
    assert!(session.applications.is_empty());
    let first = packet(&session, 9, 0, &body);
    assert!(session.accept(&first).unwrap().is_some());
    assert_eq!(drain(&mut session), vec![length; usize::from(WINDOW) - 1]);
    assert_eq!((session.reorder.len(), session.reorder.bytes()), (0, 0));
}

/// Datagrams of a hundred bytes that inflate to 60 kB each: a whole window
/// of them would be 120 MB.
#[test]
fn packets_beyond_the_budget_are_left_for_the_server_to_resend() {
    const SENT: u16 = 50;
    let (mut session, _peer) = session();
    let body = zeros(60_000);
    let budget = usize::from(WINDOW) * session.max_datagram;
    for sequence in 1..SENT {
        session
            .accept(&packet(&session, 9, sequence, &body))
            .unwrap();
    }
    let held = session.reorder.len();
    assert_eq!(held, budget / body.len());
    assert!(session.reorder.bytes() <= budget);
    // Only what is held was acknowledged, and a repeat of it costs nothing.
    assert_eq!(session.sent_count.get(), u64::try_from(held).unwrap());
    session.accept(&packet(&session, 9, 1, &body)).unwrap();
    assert_eq!(session.reorder.len(), held);
    // The missing packet comes through a full window, and frees it.
    session.accept(&packet(&session, 9, 0, &body)).unwrap();
    assert_eq!(drain(&mut session).len(), held);
    assert_eq!((session.reorder.len(), session.reorder.bytes()), (0, 0));
    // The rest arrive with their resend.
    for sequence in session.next_receive..SENT {
        session
            .accept(&packet(&session, 9, sequence, &body))
            .unwrap();
        session.applications.clear();
    }
    assert_eq!(session.next_receive, SENT);
}

/// What a busy zone sends while the connection is down for some seconds.
#[test]
fn packets_beyond_the_window_are_left_for_the_server_to_resend() {
    const SENT: u16 = 3 * WINDOW;
    let (mut session, _peer) = session();
    let body = zeros(20);
    // The connection is back, and the first packets to arrive are new ones.
    for sequence in [WINDOW, WINDOW + 1, SENT - 1] {
        let ahead = packet(&session, 9, sequence, &body);
        assert!(session.accept(&ahead).unwrap().is_none());
    }
    // None is held, so none got a receipt.
    assert!(session.reorder.is_empty());
    assert_eq!(session.sent_count.get(), 0);
    // The server sends all of them again.
    for sequence in 0..SENT {
        let again = packet(&session, 9, sequence, &body);
        assert!(session.accept(&again).unwrap().is_some(), "{sequence}");
    }
    assert_eq!(session.next_receive, SENT);
}

#[test]
fn one_datagram_inflates_to_no_more_than_a_datagram_can_be() {
    let (mut session, _peer) = session();
    // The sequence number is part of what was compressed.
    let most = packet(&session, 9, 0, &zeros(MAX_INFLATED - 2));
    assert!(session.accept(&most).unwrap().is_some());
    let beyond = packet(&session, 9, 1, &zeros(MAX_INFLATED - 1));
    assert_eq!(
        session.accept(&beyond).unwrap_err().to_string(),
        "invalid compressed packet"
    );
}

/// A thousand small packets ahead of a missing one, all in one datagram.
#[test]
fn one_datagram_gets_no_more_than_its_share_of_answers() {
    const PARTS: u16 = 1000;
    let (mut session, _peer) = session();
    let mut parts = Vec::new();
    for sequence in 1..=PARTS {
        parts.extend([6, 0, 9]);
        parts.extend(sequence.to_be_bytes());
        parts.extend([4, 16]);
    }
    let combined = session.datagram(3, &parts);
    session.accept(&combined).unwrap();
    assert_eq!(session.reorder.len(), usize::from(PARTS));
    let sent = session.sent_count.get();
    assert_eq!(sent, u64::try_from(MAX_ANSWERS).unwrap());
    // A packet left without its receipt gets one when the server repeats it.
    let last = packet(&session, 9, PARTS, &[4, 16]);
    session.accept(&last).unwrap();
    assert_eq!(session.sent_count.get(), sent + 1);
}
