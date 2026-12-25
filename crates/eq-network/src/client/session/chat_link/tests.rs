use super::super::feature::testing;
use super::*;
use crate::transport::Application;
use eq_network_game::{chat::ChatAnswer, stamp::Admitted};

/// A key no test should find outside the login body.
const KEY: &str = "0123ABCD";

fn offer() -> Vec<u8> {
    format!("chat.example.test,7778,testworld.Tester,B{KEY}\0").into_bytes()
}

fn login() -> Login {
    Login::titanium(&offer()).unwrap().unwrap()
}

/// What a stub chat server does.
#[derive(Clone, Copy)]
enum Stub {
    /// Takes the login, then sends a channel message.
    Takes,
    /// Never answers.
    Stalls,
    /// Answers with something no chat server sends.
    Rubbish,
    /// Takes the login, then the connection fails.
    Drops,
    /// Takes the login, then floods messages.
    Floods,
    /// Takes the login, then waits long in each receive.
    Slow,
    /// Still sends to us but does not acknowledge our command.
    Unanswered,
    /// Says nothing for over three minutes.
    Quiet,
}

/// A stub transport, recording what the link sent.
struct Fake {
    stub: Stub,
    script: VecDeque<Application>,
    sent: Sent,
    logged_in: bool,
    established: bool,
}

fn strings(parts: &[&str]) -> Vec<u8> {
    parts
        .iter()
        .flat_map(|part| part.bytes().chain([0]))
        .collect()
}

impl Transport for Fake {
    fn send(&mut self, opcode: u16, body: &[u8]) -> Result<()> {
        self.sent.lock().unwrap().push((opcode, body.to_vec()));
        if opcode == chat_server::LOGIN_OPCODE && !self.logged_in {
            self.logged_in = true;
            match self.stub {
                Stub::Takes
                | Stub::Drops
                | Stub::Floods
                | Stub::Slow
                | Stub::Unanswered
                | Stub::Quiet => {
                    self.script.push_back(Application {
                        opcode: chat_server::LOGIN_OPCODE,
                        body: vec![1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0],
                    });
                }
                Stub::Stalls => {}
                Stub::Rubbish => self.script.push_back(Application {
                    opcode: 0x7777,
                    body: vec![0xff; 9],
                }),
            }
            match self.stub {
                Stub::Takes => self.script.push_back(Application {
                    opcode: chat_server::MESSAGE_OPCODE,
                    body: strings(&["test1", "testworld.Other", "hi"]),
                }),
                Stub::Floods => {
                    for n in 0..INBOUND + 20 {
                        self.script.push_back(Application {
                            opcode: chat_server::MESSAGE_OPCODE,
                            body: strings(&["", "", &format!("line {n}")]),
                        });
                    }
                    self.script.push_back(Application {
                        opcode: chat_server::BUDDY_OPCODE,
                        body: vec![9; 5],
                    });
                }
                Stub::Stalls
                | Stub::Rubbish
                | Stub::Drops
                | Stub::Slow
                | Stub::Unanswered
                | Stub::Quiet => {}
            }
        }
        Ok(())
    }

    fn receive(&mut self) -> Result<Option<Application>> {
        if let Some(packet) = self.script.pop_front() {
            return Ok(Some(packet));
        }
        match self.stub {
            Stub::Drops if self.logged_in => anyhow::bail!("gone"),
            Stub::Slow => {
                std::thread::sleep(Duration::from_millis(200));
                Ok(None)
            }
            _ => Ok(None),
        }
    }

    fn close(&mut self) -> Result<()> {
        self.sent.lock().unwrap().push((CLOSED, Vec::new()));
        Ok(())
    }

    fn last_received_seconds(&self) -> u64 {
        match self.stub {
            Stub::Quiet if self.logged_in => 181,
            _ => 0,
        }
    }
}

impl ChatTransport for Fake {
    fn established(&mut self) {
        assert!(self.logged_in);
        assert!(!self.established);
        self.established = true;
    }

    fn unanswered_for(&self) -> Duration {
        assert!(self.established);
        if self
            .sent
            .lock()
            .unwrap()
            .iter()
            .any(|(op, _)| *op == chat_server::COMMAND_OPCODE)
        {
            match self.stub {
                Stub::Unanswered => return Duration::from_millis(30_001),
                Stub::Quiet => return Duration::from_secs(30),
                _ => {}
            }
        }
        Duration::ZERO
    }
}

type Sent = Arc<Mutex<Vec<(u16, Vec<u8>)>>>;

/// What the fake records when the link closes it.
const CLOSED: u16 = 0xffff;

/// A link to a stub server, with what it sent and how often it
/// connected.
fn link(stub: Option<Stub>) -> (Arc<ChatLink>, Sent, Arc<Mutex<usize>>) {
    link_waiting(stub, LOGIN_WAIT)
}

fn link_waiting(stub: Option<Stub>, wait: Duration) -> (Arc<ChatLink>, Sent, Arc<Mutex<usize>>) {
    let sent: Sent = Arc::default();
    let connects = Arc::new(Mutex::new(0));
    let (into, count) = (Arc::clone(&sent), Arc::clone(&connects));
    let link = ChatLink::with(Arc::new(move |_login, _local, _stop| {
        *count.lock().unwrap() += 1;
        let Some(stub) = stub else {
            return Err(LinkLoss::Connect);
        };
        Ok(Box::new(Fake {
            stub,
            script: VecDeque::new(),
            sent: Arc::clone(&into),
            logged_in: false,
            established: false,
        }) as Box<dyn ChatTransport>)
    }))
    .waiting(wait);
    (Arc::new(link), sent, connects)
}

/// Whether `holds` comes true within two seconds, checked every 5 ms: a
/// wait for the link's own thread that ends as soon as the thread got
/// there, however loaded the machine is.
fn eventually(holds: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(2);
    while !holds() {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    true
}

/// Whether this many logins went out. From then on the last link opened is
/// past its connect step, where closing it no longer leaves its thread to
/// end by itself but waits for it.
fn logged_in(sent: &Sent, logins: usize) -> bool {
    eventually(|| {
        sent.lock()
            .unwrap()
            .iter()
            .filter(|(opcode, _)| *opcode == chat_server::LOGIN_OPCODE)
            .count()
            == logins
    })
}

/// Drains the link until `done` holds of all it told, or two seconds
/// pass.
fn until(link: &ChatLink, done: impl Fn(&[News]) -> bool) -> Vec<News> {
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut all = Vec::new();
    while Instant::now() < deadline {
        all.extend(link.drain());
        if done(&all) {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    all
}

#[test]
fn a_link_logs_in_comes_up_and_carries_commands_and_messages() {
    let (link, sent, connects) = link(Some(Stub::Takes));
    assert_eq!(link.send("/list"), Err("There is no chat server link"));
    link.open(login(), true);
    let news = until(&link, |news| {
        news.iter().any(|n| matches!(n, News::Event(_)))
    });
    assert_eq!(news[0], News::Link(ChannelLink::Up));
    assert_eq!(
        news[1],
        News::Event(ChannelEvent::Message {
            channel: "test1".into(),
            sender: "Other".into(),
            text: "hi".into(),
        })
    );
    link.send("/join test1").unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while sent.lock().unwrap().len() < 2 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    let sent = sent.lock().unwrap().clone();
    // The login first, then only what the player asked for (C3).
    assert_eq!(sent[0].0, chat_server::LOGIN_OPCODE);
    assert_eq!(
        sent[1],
        (chat_server::COMMAND_OPCODE, b"/join test1\0".to_vec())
    );
    assert_eq!(sent.len(), 2);
    assert_eq!(*connects.lock().unwrap(), 1);
    assert!(!format!("{news:?}").contains(KEY));
    link.close();
    assert!(!link.running());
    assert!(!link.opened());
}

#[test]
fn the_servers_keep_alive_keeps_the_link_and_tells_nothing() {
    let inbound = Mutex::new(Inbound::default());
    let mut up = true;
    let keep_alive = Application {
        opcode: chat_server::KEEP_ALIVE_OPCODE,
        body: Vec::new(),
    };
    assert_eq!(heard(&inbound, &keep_alive, &mut up), Ok(()));
    assert!(up);
    assert!(inbound.lock().unwrap().news.is_empty());
}

#[test]
fn refused_stalled_rubbish_and_dropped_links_end_once_and_never_retry() {
    for (stub, loss) in [
        (None, LinkLoss::Connect),
        (Some(Stub::Rubbish), LinkLoss::Malformed),
        (Some(Stub::Drops), LinkLoss::Dropped),
    ] {
        let (link, _, connects) = link(stub);
        link.open(login(), false);
        let news = until(&link, |news| {
            news.iter()
                .any(|n| matches!(n, News::Link(ChannelLink::Lost { .. })))
        });
        let lost: Vec<_> = news
            .iter()
            .filter(|n| matches!(n, News::Link(ChannelLink::Lost { .. })))
            .collect();
        assert_eq!(lost, [&News::Link(ChannelLink::Lost { reason: loss })]);
        // Why it ended is told first, for the log, without the key.
        let why: Vec<_> = news
            .iter()
            .filter_map(|n| match n {
                News::Why(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(why.len(), 1, "{loss:?}");
        assert!(!why[0].contains(KEY));
        assert!(!why[0].contains("chat.example.test"));
        if loss == LinkLoss::Malformed {
            assert!(why[0].starts_with("opcode 0x7777 (9 bytes) was unreadable"));
        }
        assert!(link.send("/list").is_err());
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(*connects.lock().unwrap(), 1, "{loss:?}");
        assert_eq!(link.drain().len(), 0);
    }
    // A server that never answers leaves the link down, refusing
    // commands, until it is closed; closing ends the thread.
    let (link, _, _) = link(Some(Stub::Stalls));
    link.open(login(), false);
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(
        link.send("/list"),
        Err("The chat server has not taken the login")
    );
    assert!(link.running());
    link.close();
    assert!(!link.running());
}

#[test]
fn a_second_offer_closes_the_first_link_and_a_drop_ends_the_thread() {
    let (link, sent, connects) = link(Some(Stub::Stalls));
    link.open(login(), false);
    assert!(logged_in(&sent, 1));
    link.open(login(), false);
    assert!(logged_in(&sent, 2));
    assert_eq!(*connects.lock().unwrap(), 2);
    assert!(link.running());
    // Dropping the session's link, as a camp, the character list, a
    // stop or a lost world or zone connection does, ends the thread:
    // it closes its transport before the drop returns.
    drop(link);
    let closes = sent
        .lock()
        .unwrap()
        .iter()
        .filter(|(opcode, _)| *opcode == CLOSED)
        .count();
    assert_eq!(closes, 2);
}

#[test]
fn a_camp_or_the_character_list_ends_the_link_and_its_thread() {
    let config = crate::client::ClientConfig::for_protocol(
        crate::client::ServerProtocol::EqEmu,
        "ACCOUNT",
        "PASSWORD",
        "Test Server",
        "Tester",
    );
    let identity = crate::client::ClientIdentity::new("example-host", "example-user");
    let credentials = super::super::login::Credentials {
        account: "LS#1".into(),
        key: *b"0123456789",
    };
    let stop = crate::client::CancellationToken::default();
    let mut session =
        super::super::CharacterSession::new(&config, &identity, &credentials, &stop, None, None);
    let (link, sent, _) = link(Some(Stub::Stalls));
    session.chat = Arc::clone(&link);
    link.open(login(), false);
    assert!(logged_in(&sent, 1));
    assert!(link.running());
    // A zone change keeps it.
    session.on_zone_exit(&super::super::ZoneExit::Direct(Vec::new()));
    assert!(link.running());
    session.on_zone_exit(&super::super::ZoneExit::CharacterSelect);
    assert!(!link.running());
    assert!(sent
        .lock()
        .unwrap()
        .iter()
        .any(|(opcode, _)| *opcode == CLOSED));
}

#[test]
fn a_link_ends_once_when_a_command_waits_past_30_seconds_even_with_incoming_traffic() {
    let (made, sent, connects) = link(Some(Stub::Unanswered));
    let active = Arc::into_inner(made).unwrap().checking(Duration::ZERO);
    active.open(login(), false);
    until(&active, |news| news.contains(&News::Link(ChannelLink::Up)));
    active.send("/list").unwrap();
    let news = until(&active, |news| {
        news.iter()
            .any(|n| matches!(n, News::Link(ChannelLink::Lost { .. })))
    });
    assert_eq!(
        news,
        [
            News::Why("the server did not acknowledge a reliable packet".to_owned()),
            News::Link(ChannelLink::Lost {
                reason: LinkLoss::Dropped
            })
        ]
    );
    assert!(eventually(|| !active.running()));
    let sent = sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 3, "login, command and close only");
    assert_eq!(sent[1].0, chat_server::COMMAND_OPCODE);
    assert_eq!(sent[2].0, CLOSED);
    assert_eq!(*connects.lock().unwrap(), 1);
    assert_eq!(active.drain(), []);
}

#[test]
fn a_quiet_link_with_nothing_outstanding_or_exactly_30_seconds_pending_stays_up() {
    let (made, sent, _) = link(Some(Stub::Quiet));
    let quiet = Arc::into_inner(made).unwrap().checking(Duration::ZERO);
    quiet.open(login(), false);
    until(&quiet, |news| news.contains(&News::Link(ChannelLink::Up)));
    for count in 2..=3 {
        quiet.send("/list").unwrap();
        assert!(eventually(|| sent.lock().unwrap().len() >= count));
        assert!(quiet.running());
        assert_eq!(quiet.drain(), []);
    }
    quiet.close();
    assert_eq!(sent.lock().unwrap().last().unwrap().0, CLOSED);
}

#[test]
fn the_acknowledgment_check_runs_every_5_seconds_past_30() {
    assert_eq!(ACK_CHECK, Duration::from_secs(5));
    assert_eq!(ACK_LIMIT, Duration::from_secs(30));
    let mut transport = Fake {
        stub: Stub::Quiet,
        script: VecDeque::new(),
        sent: Arc::default(),
        logged_in: true,
        established: false,
    };
    transport.established();
    transport
        .send(chat_server::COMMAND_OPCODE, b"/list")
        .unwrap();
    let start = Instant::now();
    let mut checked = start;
    let period = ACK_CHECK + Duration::from_millis(1);
    // Exactly 30 seconds outstanding is still in time.
    assert!(!overdue(
        &transport,
        &mut checked,
        ACK_CHECK,
        start + period
    ));
    assert_eq!(checked, start + period);
    transport.stub = Stub::Unanswered;
    // Even an overdue send must wait until the next check.
    assert!(!overdue(
        &transport,
        &mut checked,
        ACK_CHECK,
        start + period + ACK_CHECK
    ));
    assert_eq!(checked, start + period);
    assert!(overdue(
        &transport,
        &mut checked,
        ACK_CHECK,
        start + period * 2
    ));
}

#[test]
fn an_unanswered_login_ends_once_past_its_bound_and_says_so() {
    let (link, sent, connects) = link_waiting(Some(Stub::Stalls), Duration::from_millis(40));
    link.open(login(), false);
    let news = until(&link, |news| {
        news.iter()
            .any(|n| matches!(n, News::Link(ChannelLink::Lost { .. })))
    });
    assert_eq!(
        news,
        [
            News::Why("the server never answered the login".to_owned()),
            News::Link(ChannelLink::Lost {
                reason: LinkLoss::Login
            })
        ]
    );
    assert!(eventually(|| !link.running()));
    assert!(sent
        .lock()
        .unwrap()
        .iter()
        .any(|(opcode, _)| *opcode == CLOSED));
    // A lost link says it has ended, not that it is still coming up.
    assert_eq!(link.send("/list"), Err("The chat server link has ended"));
    assert_eq!(*connects.lock().unwrap(), 1);
    assert_eq!(link.drain(), []);
}

#[test]
fn closing_never_waits_on_a_connect_that_cannot_be_cut_short() {
    // A connector that ignores the stop until it is released, as the
    // offered host's resolution does.
    let (release, held) = mpsc::channel::<()>();
    let held = Mutex::new(held);
    let sent: Sent = Arc::default();
    let into = Arc::clone(&sent);
    let link = ChatLink::with(Arc::new(move |_login, _local, _stop| {
        let _ = held.lock().unwrap().recv();
        Ok(Box::new(Fake {
            stub: Stub::Takes,
            script: VecDeque::new(),
            sent: Arc::clone(&into),
            logged_in: false,
            established: false,
        }) as Box<dyn ChatTransport>)
    }));
    link.open(login(), false);
    std::thread::sleep(Duration::from_millis(20));
    let started = Instant::now();
    link.close();
    assert!(started.elapsed() < Duration::from_millis(200));
    assert!(!link.opened());
    release.send(()).unwrap();
    // After the release the thread closes what it connected, sends
    // nothing and tells nothing.
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline && sent.lock().unwrap().is_empty() {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(*sent.lock().unwrap(), [(CLOSED, Vec::new())]);
    assert_eq!(link.drain(), []);
}

#[test]
fn the_gap_log_keeps_an_unread_message_by_opcode_and_length_only() {
    let (link, _, _) = link(Some(Stub::Floods));
    let mut channels = Channels::new(
        Arc::clone(&link),
        super::super::chat_pace::SharedPace::default(),
    );
    let mut world = World::new(5);
    link.open(login(), false);
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut gaps = Vec::new();
    while Instant::now() < deadline && gaps.is_empty() {
        let outcome = testing::run(|out| channels.tick(Instant::now(), &mut world, out));
        outcome.result.unwrap();
        gaps.extend(outcome.events.into_iter().filter_map(|event| match event {
            ClientEvent::Gap(gap) => Some(gap),
            _ => None,
        }));
        std::thread::sleep(Duration::from_millis(5));
    }
    let [gap] = &gaps[..] else {
        panic!("one gap, not {gaps:?}");
    };
    assert_eq!(gap.opcode, chat_server::BUDDY_OPCODE);
    assert_eq!((gap.min_length, gap.max_length), (5, 5));
    assert_eq!(gap.sample, None);
}

#[test]
fn full_queues_drop_the_oldest_inbound_and_refuse_outbound() {
    let (link, _, _) = link(Some(Stub::Floods));
    link.open(login(), false);
    let news = until(&link, |news| {
        news.iter().any(|n| matches!(n, News::Unread { .. }))
    });
    // Up, then lines, the buddy list unread, and the count dropped.
    assert!(news.iter().any(|n| matches!(
        n,
        News::Unread {
            opcode: chat_server::BUDDY_OPCODE,
            length: 5
        }
    )));
    link.close();
    let (link, _, _) = link_slow();
    link.open(login(), false);
    until(&link, |news| news.contains(&News::Link(ChannelLink::Up)));
    let refused = (0..OUTBOUND * 3)
        .map(|_| link.send("/list"))
        .filter(Result::is_err)
        .collect::<Vec<_>>();
    assert!(refused.contains(&Err("Too many chat channel commands are waiting")));
    link.close();
}

/// Only what a host asked for counts toward the pace for all chat, and
/// only what the link took: refusals before the link is up and the
/// link's own login do not (6.523, reviewer L2 and L4).
#[test]
fn the_pace_counts_only_what_a_host_asked_and_the_link_took() {
    let (link, _, _) = link(Some(Stub::Takes));
    let pace = super::super::chat_pace::SharedPace::default();
    let mut channels = Channels::new(Arc::clone(&link), Arc::clone(&pace));
    let mut world = World::new(5);
    let mut ask = |text: &str| {
        let command = ClientCommand::Chat(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(ChatCommand::Channel { text: text.into() }),
        );
        let outcome = testing::run(|out| channels.handle(&command, &mut world, out));
        outcome.result.unwrap();
        outcome.events.into_iter().find_map(|event| match event {
            ClientEvent::World(WorldEvent::ChatAnswer(Admitted {
                event: ChatAnswer::ChannelRefused { reason, .. },
                ..
            })) => Some(reason),
            _ => None,
        })
    };
    for _ in 0..20 {
        assert_eq!(
            ask(";2 early").as_deref(),
            Some("There is no chat server link")
        );
    }
    link.open(login(), false);
    until(&link, |news| news.contains(&News::Link(ChannelLink::Up)));
    for line in 0..super::super::chat_pace::ANY_CHAT {
        assert_eq!(ask("/list"), None, "{line}");
    }
    let refused = ask(";2 a synthetic private line").expect("paced");
    assert!(
        refused.starts_with("You are sending chat too fast."),
        "{refused}"
    );
    assert!(!refused.contains("private"));
    link.close();
}

fn link_slow() -> (Arc<ChatLink>, Sent, Arc<Mutex<usize>>) {
    link(Some(Stub::Slow))
}

/// Whatever the chat server does, the zone's side of the link never
/// fails: the zone loop goes on (reviewer C1).
#[test]
fn the_zone_goes_on_whatever_the_chat_server_does() {
    for stub in [
        None,
        Some(Stub::Stalls),
        Some(Stub::Rubbish),
        Some(Stub::Drops),
        Some(Stub::Floods),
    ] {
        let (link, _, _) = link(stub);
        let mut channels = Channels::new(
            Arc::clone(&link),
            super::super::chat_pace::SharedPace::default(),
        );
        let mut world = World::new(5);
        link.open(login(), false);
        let command = ClientCommand::Chat(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(ChatCommand::Channel {
                text: "join test1".into(),
            }),
        );
        for _ in 0..20 {
            let outcome = testing::run(|out| {
                channels.tick(Instant::now(), &mut world, out)?;
                channels.handle(&command, &mut world, out)
            });
            outcome.result.unwrap();
            // Nothing a chat link does goes to the zone's connection.
            assert_eq!(outcome.sent, []);
            std::thread::sleep(Duration::from_millis(5));
        }
        link.close();
    }
}

#[test]
fn the_inbound_queue_is_bounded() {
    let mut inbound = Inbound::default();
    for n in 0..INBOUND + 3 {
        inbound.push(News::Unread {
            opcode: 1,
            length: n,
        });
    }
    assert_eq!(inbound.news.len(), INBOUND);
    assert_eq!(inbound.dropped, 3);
    assert_eq!(
        inbound.news[0],
        News::Unread {
            opcode: 1,
            length: 3
        }
    );
}

#[test]
fn only_a_server_type_that_opens_links_connects_from_an_offer() {
    use crate::client::ServerProtocol;
    for (protocol, opens) in [
        (ServerProtocol::EqEmu, true),
        (ServerProtocol::Project1999, true),
        (ServerProtocol::Quarm, false),
        (ServerProtocol::Takp, false),
        (ServerProtocol::EqEmuRof2, false),
    ] {
        let (link, _, connects) = link(Some(Stub::Stalls));
        let server = super::super::servers::server_type(protocol);
        assert_eq!(
            offered(server, &link, &offer(), false),
            opens,
            "{protocol:?}"
        );
        assert!(
            eventually(|| *connects.lock().unwrap() == usize::from(opens)),
            "{protocol:?}"
        );
        assert_eq!(link.opened(), opens);
        // The mail offer and a malformed one open nothing.
        link.close();
        let mail = format!("chat.example.test,7778,testworld.Tester,b{KEY}\0");
        assert!(!offered(server, &link, mail.as_bytes(), false));
        assert!(!offered(server, &link, b"garbled\0", false));
        assert!(!link.opened());
    }
}

#[test]
fn the_zone_refuses_commands_without_an_up_link_and_tells_what_it_heard() {
    let (link, _, _) = link(Some(Stub::Takes));
    let mut channels = Channels::new(
        Arc::clone(&link),
        super::super::chat_pace::SharedPace::default(),
    );
    let mut world = World::new(5);
    let created = Instant::now();
    let command = |session_id| {
        ClientCommand::Chat(
            Stamp {
                session_id,
                created,
            }
            .on(ChatCommand::Channel {
                text: "/list".into(),
            }),
        )
    };
    for (session_id, reason) in [
        (4, "That was meant for an earlier zone visit"),
        (5, "There is no chat server link"),
    ] {
        let outcome = testing::run(|out| channels.handle(&command(session_id), &mut world, out));
        outcome.result.unwrap();
        assert!(outcome.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::ChatAnswer(Admitted { event: ChatAnswer::ChannelRefused { reason: told, .. }, .. })) if told == reason
        )));
    }
    link.open(login(), false);
    // Wait without draining: the zone's tick is what drains.
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline
        && link
            .running
            .lock()
            .unwrap()
            .as_ref()
            .is_none_or(|running| running.inbound.lock().unwrap().news.len() < 2)
    {
        std::thread::sleep(Duration::from_millis(5));
    }
    let outcome = testing::run(|out| channels.tick(Instant::now(), &mut world, out));
    outcome.result.unwrap();
    assert!(outcome.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::ChannelLink(ChannelLink::Up))
    )));
    assert!(outcome.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::Channel(ChannelEvent::Message { .. }))
    )));
    let outcome = testing::run(|out| channels.handle(&command(5), &mut world, out));
    outcome.result.unwrap();
    assert!(outcome.events.iter().all(|event| !matches!(
        event,
        ClientEvent::World(WorldEvent::ChatAnswer(Admitted {
            event: ChatAnswer::ChannelRefused { .. },
            ..
        }))
    )));
    link.close();
    // A lost or closed link refuses again, and keeps nothing for later.
    let outcome = testing::run(|out| channels.handle(&command(5), &mut world, out));
    outcome.result.unwrap();
    assert!(outcome.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::ChatAnswer(Admitted {
            event: ChatAnswer::ChannelRefused { .. },
            ..
        }))
    )));
}
