//! A session that waits to a deadline and can be woken.

use super::{
    tests::{packet, session},
    Session,
};
use std::{
    net::UdpSocket,
    thread,
    time::{Duration, Instant},
};

/// Far enough away that only a packet or a wake can end the wait in time.
fn far() -> Instant {
    Instant::now() + Duration::from_secs(30)
}

/// Well short of [`far`], and long enough for a loaded machine.
const PROMPT: Duration = Duration::from_secs(10);

fn send(peer: &UdpSocket, session: &Session, bytes: &[u8]) {
    peer.send_to(bytes, session.socket.local_addr().unwrap())
        .unwrap();
}

#[test]
fn a_session_that_only_receives_reads_its_socket_itself() {
    let (mut session, peer) = session();
    let frame = packet(&session, 9, 0, b"\x04\x10hello");
    send(&peer, &session, &frame);
    assert_eq!(session.receive().unwrap().unwrap().body, b"hello");
    assert!(session.inbox.is_none());
}

#[test]
fn a_packet_ends_the_wait_long_before_the_deadline() {
    let (mut session, peer) = session();
    let frame = packet(&session, 9, 0, b"\x04\x10hello");
    let address = session.socket.local_addr().unwrap();
    let began = Instant::now();
    let sending = thread::spawn(move || {
        thread::sleep(Duration::from_millis(20));
        peer.send_to(&frame, address).unwrap();
    });
    let received = session.receive_until(far()).unwrap().unwrap();
    assert_eq!(
        (received.opcode, received.body),
        (0x1004, b"hello".to_vec())
    );
    assert!(began.elapsed() < PROMPT);
    sending.join().unwrap();
}

#[test]
fn a_wake_ends_the_wait_long_before_the_deadline() {
    let (mut session, _peer) = session();
    let waker = session.waker().unwrap();
    let began = Instant::now();
    let waking = thread::spawn(move || {
        thread::sleep(Duration::from_millis(20));
        waker.wake();
    });
    assert!(session.receive_until(far()).unwrap().is_none());
    assert!(began.elapsed() < PROMPT);
    waking.join().unwrap();
}

/// The zone loop holds its connection boxed, behind the trait.
#[test]
fn a_wake_ends_the_wait_of_a_boxed_session_too() {
    fn waker_of(session: &mut impl crate::Transport) -> Option<crate::Waker> {
        session.waker()
    }
    fn wait(session: &mut impl crate::Transport, deadline: Instant) -> bool {
        session.receive_until(deadline).unwrap().is_none()
    }
    let (session, _peer) = session();
    let mut boxed: Box<dyn crate::Transport> = Box::new(session);
    let waker = waker_of(&mut boxed).expect("a boxed session gives its waker");
    let began = Instant::now();
    let waking = thread::spawn(move || {
        thread::sleep(Duration::from_millis(20));
        waker.wake();
    });
    assert!(wait(&mut boxed, far()));
    assert!(began.elapsed() < PROMPT);
    waking.join().unwrap();
}

#[test]
fn the_wait_ends_at_its_deadline_when_nothing_arrives() {
    let (mut session, _peer) = session();
    let deadline = Instant::now() + Duration::from_millis(30);
    assert!(session.receive_until(deadline).unwrap().is_none());
    assert!(Instant::now() >= deadline);
}

#[test]
fn a_plain_receive_still_works_once_a_thread_reads_the_socket() {
    let (mut session, peer) = session();
    assert!(session.waker().is_some());
    // Nothing has arrived: it gives up at the read timeout, as before.
    let began = Instant::now();
    assert!(session.receive().unwrap().is_none());
    assert!(began.elapsed() < PROMPT);
    let frame = packet(&session, 9, 0, b"\x04\x10hello");
    send(&peer, &session, &frame);
    let began = Instant::now();
    loop {
        if let Some(received) = session.receive().unwrap() {
            assert_eq!(received.body, b"hello");
            break;
        }
        assert!(began.elapsed() < PROMPT, "the packet never arrived");
    }
}

#[test]
fn packets_keep_their_order_through_the_reader() {
    let (mut session, peer) = session();
    for (sequence, body) in [(0, &b"\x04\x10one"[..]), (1, b"\x04\x10two")] {
        let frame = packet(&session, 9, sequence, body);
        send(&peer, &session, &frame);
    }
    let mut bodies = Vec::new();
    let began = Instant::now();
    while bodies.len() < 2 {
        if let Some(received) = session.receive_until(far()).unwrap() {
            bodies.push(received.body);
        }
        assert!(began.elapsed() < PROMPT, "the packets never arrived");
    }
    assert_eq!(bodies, [b"one".to_vec(), b"two".to_vec()]);
}
