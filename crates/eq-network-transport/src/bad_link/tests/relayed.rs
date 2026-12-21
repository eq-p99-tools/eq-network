//! Negotiation and first messages through a [`Relay`], in real time.

use super::{
    super::{Relay, Tally},
    message, millis, seconds, Conditions,
};
use crate::modern::{Application, Session};
use std::{
    net::{Ipv4Addr, UdpSocket},
    thread,
    time::Instant,
};

const MESSAGES: usize = 5;

/// Connects through a relay, and has each side send and receive a few
/// messages and see its own acknowledged.
fn talk(conditions: &Conditions, echo_response: bool) -> [Tally; 2] {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let relay = Relay::start(
        socket.local_addr().unwrap(),
        conditions.clone(),
        conditions.clone(),
        1,
    )
    .unwrap();
    let server = thread::spawn(move || {
        let mut session = Session::serve(socket, seconds(20)).unwrap();
        exchange(&mut session, 1);
        session
    });
    let mut client = Session::connect(relay.address(), echo_response).unwrap();
    exchange(&mut client, 0);
    let _server = server.join().unwrap();
    relay.tallies()
}

fn exchange(session: &mut Session, side: usize) {
    for index in 0..MESSAGES {
        let (opcode, body) = message(side, index);
        session.send(opcode, &body).unwrap();
    }
    let mut received = Vec::new();
    let mut settled = None;
    let began = Instant::now();
    // Stay a while after the last one, to answer what is resent and to
    // notice anything that comes a second time.
    while settled.is_none_or(|settled: Instant| settled.elapsed() < millis(2500)) {
        assert!(began.elapsed() < seconds(30), "{} arrived", received.len());
        if let Some(Application { opcode, body }) = session.receive().unwrap() {
            received.push((opcode, body));
        }
        if settled.is_none() && received.len() == MESSAGES {
            settled = Some(Instant::now());
        }
    }
    let sent: Vec<_> = (0..MESSAGES)
        .map(|index| message(1 - side, index))
        .collect();
    assert_eq!(received, sent);
    assert_eq!(crate::bad_link::tests::End::unacknowledged(session), 0);
}

#[test]
fn a_session_opens_and_talks_when_the_first_copy_of_everything_is_lost() {
    let conditions = Conditions {
        lose_first_copies: true,
        ..Conditions::default()
    };
    for tally in talk(&conditions, true) {
        assert!(tally.lost > 5, "{tally}");
    }
}

/// The answer comes after the request has gone out again, so the client
/// sees it twice over, the second time in the middle of the session.
#[test]
fn a_session_opens_once_when_the_answer_is_slow_and_doubled() {
    let conditions = Conditions {
        delay: millis(700),
        duplicate_percent: 100,
        ..Conditions::default()
    };
    for tally in talk(&conditions, false) {
        assert!(tally.duplicated > 5, "{tally}");
    }
}

#[test]
fn a_relay_only_reaches_this_computer() {
    let start = |server: &str| {
        Relay::start(
            server.parse().unwrap(),
            Conditions::default(),
            Conditions::default(),
            0,
        )
    };
    assert!(start("127.0.0.1:9000").is_ok());
    for elsewhere in ["192.0.2.1:5998", "0.0.0.0:5998", "[::1]:5998"] {
        assert!(start(elsewhere).is_err(), "{elsewhere}");
    }
}
