//! Connections that stop for a while, or for good.

use super::{
    converse, for_both_generations, message, millis, seconds, seeds, Conditions, End, Side,
    Simulation, TURN,
};
use crate::{
    clock::held::HeldClock,
    legacy::OldSession,
    modern::{Session, SessionTermination},
    socket::refusal::Refusal,
};
use std::{io::ErrorKind, time::Duration};

/// A link that carries nothing from `from` to `to`.
fn cut(from: Duration, to: Duration) -> Conditions {
    Conditions {
        delay: millis(40),
        outages: vec![from..to],
        ..Conditions::default()
    }
}

fn an_outage_shorter_than_the_retries_loses_nothing<E: End>() {
    let mut simulation = Simulation::<E>::even(&cut(seconds(2), seconds(14)), 0);
    converse(&mut simulation, seconds(16));
    // What piled up is through within a resend of the end.
    simulation.settle(E::RETRY + seconds(1));
    assert!(simulation.tallies().iter().all(|tally| tally.cut > 100));
}

/// Only the answers are lost: the far side has every message at once, and
/// takes none of the resends for a new one.
fn messages_resent_for_lost_answers_arrive_once<E: End>() {
    let clear = Conditions {
        delay: millis(40),
        ..Conditions::default()
    };
    let mut simulation = Simulation::<E>::new([clear, cut(Duration::ZERO, seconds(12))], 0);
    for index in 0..20 {
        simulation.send(0, message(0, index));
    }
    simulation.turns(seconds(1));
    assert_eq!(simulation.sides[1].received, 20);
    assert!(simulation.sides[0].session.unacknowledged() > 0);
    simulation.turns(seconds(10));
    assert_eq!(simulation.sides[1].received, 20);
    simulation.settle(E::RETRY + seconds(2));
}

fn an_outage_that_never_ends_ends_both_sessions<E: End>() {
    let mut simulation = Simulation::<E>::even(&cut(seconds(2), seconds(3600)), 0);
    converse(&mut simulation, seconds(3));
    let received = [0, 1].map(|side: usize| simulation.sides[side].received);
    simulation.turns(seconds(60));
    for (side, received) in simulation.sides.iter_mut().zip(received) {
        let why = side.ended.as_deref().unwrap();
        assert!(why.starts_with("server did not acknowledge a"), "{why}");
        // What had arrived stands; nothing more is made up for the rest.
        assert_eq!(side.received, received);
    }
}

/// The computer itself is without a network for a while, so the system
/// refuses to send.
fn a_computer_that_loses_its_network_keeps_its_session<E: End>() {
    let mut kinds = vec![
        ErrorKind::NetworkUnreachable,
        ErrorKind::NetworkDown,
        ErrorKind::HostUnreachable,
        ErrorKind::AddrNotAvailable,
        ErrorKind::PermissionDenied,
    ];
    if cfg!(windows) {
        kinds.push(ErrorKind::InvalidInput);
    }
    for kind in kinds {
        let mut simulation = Simulation::<E>::even(&Conditions::default(), 0);
        converse(&mut simulation, seconds(1));
        let offered = |simulation: &Simulation<E>| simulation.tallies().map(|tally| tally.offered);
        let before = offered(&simulation);
        let refusal = Refusal::with(kind);
        converse(&mut simulation, seconds(12));
        drop(refusal);
        assert_eq!(offered(&simulation), before, "{kind}");
        converse(&mut simulation, seconds(1));
        simulation.settle(E::RETRY + seconds(1));
    }
}

fn a_network_that_stays_away_ends_the_session<E: End>() {
    let mut simulation = Simulation::<E>::even(&Conditions::default(), 0);
    let _refusal = Refusal::with(ErrorKind::NetworkUnreachable);
    simulation.send(0, message(0, 0));
    simulation.turns(seconds(10));
    assert_eq!(simulation.sides[0].ended, None);
    simulation.turns(seconds(25));
    let why = simulation.sides[0].ended.as_deref().unwrap();
    assert!(why.starts_with("server did not acknowledge a"), "{why}");
}

fn any_other_failure_to_send_is_told_at_once<E: End>() {
    let mut simulation = Simulation::<E>::even(&Conditions::default(), 0);
    let _refusal = Refusal::with(ErrorKind::ConnectionRefused);
    let (opcode, body) = message(0, 0);
    assert!(simulation.sides[0].session.send(opcode, &body).is_err());
}

for_both_generations!(
    an_outage_shorter_than_the_retries_loses_nothing,
    messages_resent_for_lost_answers_arrive_once,
    an_outage_that_never_ends_ends_both_sessions,
    a_computer_that_loses_its_network_keeps_its_session,
    a_network_that_stays_away_ends_the_session,
    any_other_failure_to_send_is_told_at_once,
);

/// A crowded zone's arrival all behind one lost packet: the profile, 800
/// spawns, and small packets among them. All of it is held, so nothing but
/// the lost packet is sent twice.
#[test]
fn a_zone_arrival_waits_whole_behind_one_lost_packet() {
    let mut simulation = Simulation::<Session>::even(&cut(Duration::ZERO, TURN), 0);
    let body = |length: usize, index: usize| -> Vec<u8> {
        (0..length)
            .map(|at| (at * at + index * 7).to_le_bytes()[0])
            .collect()
    };
    simulation.send(1, (0x0920, body(96, 0)));
    simulation.turn();
    simulation.send(1, (0x75df, body(19_592, 1)));
    // The lost packet and the profile's parts, and then one a message.
    let parts = simulation.sides[1].session.unacknowledged() - 2;
    for index in 0..800 {
        simulation.send(1, (0x7213, body(385, index)));
        if index % 10 == 0 {
            simulation.send(1, (0x7c32, body(8, index)));
        }
        if index % 20 == 19 {
            simulation.turn();
        }
    }
    let packets = u64::try_from(simulation.sides[1].sent.len() + parts).unwrap();
    simulation.turns(millis(400));
    assert_eq!(simulation.sides[0].received, 0);
    assert_eq!(simulation.sides[1].session.unacknowledged(), 1);
    simulation.settle(Session::RETRY);
    let sent = simulation.tallies()[1].offered;
    assert_eq!(sent, packets + 1, "{packets} packets");
}

/// A Mac server closes right behind its last messages, and its closing
/// packet may arrive before some of them.
#[test]
fn a_closing_packet_that_overtakes_messages_loses_none() {
    let conditions = Conditions {
        delay: millis(40),
        jitter: millis(300),
        ..Conditions::default()
    };
    for seed in seeds() {
        let mut simulation = Simulation::<OldSession>::even(&conditions, seed);
        converse(&mut simulation, seconds(1));
        simulation.sides[1].session.close().unwrap();
        simulation.turns(seconds(1));
        let [client, server] = &simulation.sides;
        assert_eq!(
            client.received,
            server.sent.len(),
            "{}",
            simulation.report()
        );
        assert_eq!(client.ended.as_deref(), Some("server closed session"));
    }
}

/// A Titanium zone waits three minutes, not fifteen seconds.
#[test]
fn a_titanium_zone_outlasts_an_outage_of_most_of_three_minutes() {
    let mut simulation = Simulation::<Session>::even(&cut(seconds(2), seconds(170)), 0);
    for side in &mut simulation.sides {
        side.session.wait_as_a_titanium_zone();
    }
    for index in 0..60 {
        simulation.send(0, message(0, index));
        simulation.send(1, message(1, index));
        simulation.turns(seconds(3));
    }
    simulation.settle(seconds(3));
}

#[test]
fn a_titanium_zone_ends_after_three_minutes_of_outage() {
    let mut simulation = Simulation::<Session>::even(&cut(seconds(2), seconds(3600)), 0);
    simulation.sides[0].session.wait_as_a_titanium_zone();
    simulation.turns(seconds(1));
    simulation.send(0, message(0, 0));
    simulation.turns(seconds(4));
    // Sent during the outage, and never heard of again.
    simulation.send(0, message(0, 1));
    simulation.turns(seconds(170));
    assert_eq!(simulation.sides[0].ended, None);
    simulation.turns(seconds(15));
    assert!(simulation.sides[0].ended.is_some());
    assert_eq!(simulation.sides[1].received, 1);
}

/// A position is worth sending once: it is neither resent nor waited for,
/// and the messages around it still arrive in order.
#[test]
fn lost_positions_are_let_go_and_hold_up_nothing() {
    const POSITION: u16 = 0x14cb;
    let conditions = Conditions {
        delay: millis(40),
        loss_percent: 30,
        ..Conditions::default()
    };
    let clock = HeldClock::hold();
    let [mut near, mut far] = [1, 2].map(|seed| Side::<Session>::new(conditions.clone(), seed));
    let (mut now, mut positions, mut chat) = (Duration::ZERO, Vec::new(), Vec::new());
    for turn in 0..3000u32 {
        if turn < 1000 && turn % 10 == 0 {
            let number = (turn / 10).to_le_bytes();
            near.session.send_unreliable(POSITION, &number).unwrap();
            near.session.send(0x1004, &number).unwrap();
        }
        near.dispatch(now);
        while let Some(datagram) = near.out.arrived(now) {
            for application in far.receive(Some(&datagram)) {
                let number = u32::from_le_bytes(application.body.try_into().unwrap());
                if application.opcode == POSITION {
                    positions.push(number);
                } else {
                    chat.push(number);
                }
            }
        }
        far.receive(None);
        far.dispatch(now);
        while let Some(datagram) = far.out.arrived(now) {
            near.receive(Some(&datagram));
        }
        near.receive(None);
        clock.advance(TURN);
        now += TURN;
    }
    assert_eq!(chat, (0..100).collect::<Vec<_>>());
    assert!((40..95).contains(&positions.len()), "{}", positions.len());
    assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(near.session.unacknowledged(), 0);
}

/// A quiet connection carries only the session statistics each side asks for
/// twice a minute. With both asking, one exchange can go missing.
#[test]
fn a_quiet_connection_lives_through_a_lost_statistics_exchange() {
    let mut simulation = Simulation::<Session>::even(&cut(seconds(35), seconds(45)), 0);
    // The far side asks at other times than the near side does.
    simulation.sides[1].session.ask_later(seconds(15));
    simulation.turns(seconds(300));
    assert!(simulation.sides.iter().all(|side| side.ended.is_none()));
    assert_eq!(simulation.tallies()[0].cut, 1);
}

/// Only the client asks for statistics. Losing either half leaves the
/// client without a reply for a full minute, even on a healthy link.
fn quiet_connection(lost: usize, timeouts: fn(&mut Session)) {
    let mut links = [(); 2].map(|()| Conditions {
        delay: millis(40),
        ..Conditions::default()
    });
    links[lost] = cut(seconds(39), seconds(41));
    let mut simulation = Simulation::<Session>::new(links, 0);
    for side in &mut simulation.sides {
        timeouts(&mut side.session);
    }
    simulation.sides[1].session.ask_later(seconds(300));
    simulation.turns(seconds(10));
    assert_eq!(simulation.tallies()[0].offered, 0);
    simulation.turns(seconds(1));
    assert_eq!(simulation.tallies().map(|s| s.delivered), [1, 1]);
    simulation.turns(seconds(30));
    assert_eq!(simulation.tallies()[lost].cut, 1);
    simulation.turns(seconds(29));
    assert_eq!(simulation.tallies()[0].offered, 2);
    simulation.turns(seconds(1));
    for side in &simulation.sides {
        assert_eq!(side.ended, None, "{}", simulation.report());
    }
    let [asks, replies] = simulation.tallies();
    assert_eq!(asks.offered, 3);
    assert_eq!(replies.delivered, 2);
    simulation.send(0, message(0, 0));
    simulation.settle(seconds(2));
}

#[test]
fn a_quiet_titanium_world_recovers_from_a_lost_request() {
    quiet_connection(0, Session::set_titanium_world_timeouts);
}

#[test]
fn a_quiet_titanium_world_recovers_from_a_lost_reply() {
    quiet_connection(1, Session::set_titanium_world_timeouts);
}

#[test]
fn an_established_titanium_chat_link_can_miss_a_statistics_exchange() {
    for lost in [0, 1] {
        quiet_connection(lost, Session::set_titanium_chat_timeouts);
    }
}

#[test]
fn an_idle_titanium_chat_link_has_no_receive_deadline() {
    let mut simulation = Simulation::<Session>::even(&cut(Duration::ZERO, seconds(300)), 0);
    simulation.sides[0].session.set_titanium_chat_timeouts();
    simulation.turns(seconds(181));
    let near = &simulation.sides[0];
    assert_eq!(near.ended, None);
    assert_eq!(near.session.unacknowledged_for(), Duration::ZERO);
    assert_eq!(simulation.tallies()[0].offered, 6);
}

#[test]
fn incoming_chat_does_not_restart_the_oldest_unanswered_send() {
    let mut simulation =
        Simulation::<Session>::new([cut(Duration::ZERO, seconds(35)), Conditions::default()], 0);
    simulation.sides[0].session.set_titanium_chat_timeouts();
    simulation.send(0, message(0, 0));
    simulation.turns(seconds(29));
    simulation.send(1, message(1, 0));
    simulation.turns(seconds(1));
    let near = &simulation.sides[0];
    assert_eq!(near.ended, None);
    assert_eq!(near.received, 1);
    assert_eq!(near.session.unacknowledged_for(), seconds(30));
    simulation.turn();
    let near = &simulation.sides[0];
    assert_eq!(near.ended, None);
    assert_eq!(near.session.unacknowledged_for(), seconds(30) + TURN);
}

/// Without the owner's shorter check, transport has its own deadline.
#[test]
fn the_chat_transport_backstop_counts_from_the_first_send() {
    let mut simulation = Simulation::<Session>::even(&cut(Duration::ZERO, seconds(100)), 0);
    simulation.sides[0].session.set_titanium_chat_timeouts();
    simulation.send(0, message(0, 0));
    simulation.turns(seconds(90));
    simulation.turn();
    assert_eq!(simulation.sides[0].ended, None);
    simulation.turns(seconds(1));
    assert_eq!(
        simulation.sides[0].ended.as_deref(),
        Some("server did not acknowledge a reliable packet")
    );
}

#[test]
fn a_titanium_world_ends_at_three_minutes_without_a_receive() {
    let mut simulation = Simulation::<Session>::even(&cut(Duration::ZERO, seconds(300)), 0);
    simulation.sides[0].session.set_titanium_world_timeouts();
    simulation.turns(seconds(180));
    assert_eq!(simulation.sides[0].ended, None);
    assert_eq!(simulation.tallies()[0].offered, 6);
    simulation.turn();
    assert_eq!(
        simulation.sides[0].ended.as_deref(),
        Some("server stopped responding")
    );
}

#[test]
fn a_titanium_world_keeps_the_ordinary_retry_limit() {
    let mut simulation = Simulation::<Session>::even(&cut(Duration::ZERO, seconds(60)), 0);
    simulation.sides[0].session.set_titanium_world_timeouts();
    simulation.send(0, message(0, 0));
    simulation.turns(seconds(15));
    assert_eq!(simulation.sides[0].ended, None);
    simulation.turn();
    assert_eq!(
        simulation.sides[0].ended.as_deref(),
        Some("server did not acknowledge a reliable packet")
    );
}

/// A goodbye is said once. Where it is lost, the other side finds out by
/// itself, and where it arrives twice, the first one counts.
#[test]
fn a_lost_goodbye_is_noticed_and_a_doubled_one_counts_once() {
    let mut lost = Simulation::<Session>::even(&cut(seconds(1), seconds(2)), 0);
    lost.turns(millis(1500));
    lost.sides[0].session.close().unwrap();
    lost.turns(seconds(55));
    assert_eq!(lost.sides[1].ended, None);
    lost.turns(seconds(6));
    assert_eq!(
        lost.sides[1].ended.as_deref(),
        Some("server stopped responding")
    );
    drop(lost);

    let doubled = Conditions {
        duplicate_percent: 100,
        ..Conditions::default()
    };
    let mut heard = Simulation::<Session>::even(&doubled, 0);
    heard.send(0, message(0, 0));
    heard.sides[0].session.close().unwrap();
    heard.turns(seconds(1));
    let side = &heard.sides[1];
    assert_eq!(side.received, 1);
    assert_eq!(
        side.session.termination(),
        Some(SessionTermination::PeerDisconnected { reason: None })
    );
}
