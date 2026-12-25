//! The chat server link: one connection per character's stay in the world,
//! opened from the world's Titanium chat-channel offer where the server type
//! opens one, and the zone feature that takes its commands and tells what it
//! hears (recording checklist 6.509).
//!
//! The link runs on its own thread so that it can never stall the game
//! session (reviewer C1): commands reach it through a bounded queue, a full
//! one refusing the command; what it hears waits in a bounded queue the zone
//! drains, a full one dropping the oldest and telling so once. Whatever ends
//! it, refused address, failed connect, refused login, a lost connection or
//! something unreadable, is one [`ChannelLink::Lost`] and nothing more: the
//! world and zone go on. It sends nothing but the login and the commands the
//! player gives (reviewer C3); the transport sends its own keepalives.
//!
//! Once the login is taken, the link checks every 5 s how long the server
//! has been silent and ends after more than 30 s, as the Titanium program
//! does (read R49-12 a, checklist 6.616). [I] What counts as a word from the
//! server is unread, so anything the transport takes counts, its acks and
//! keepalives among them, which an idle healthy link still gets.
//!
//! Nothing it logs or tells names the server's address, the key or the
//! mailbox (reviewer C2).

use super::{
    feature::{Feature, Handled, Out, Refused, World},
    ClientCommand,
};
use crate::{
    client::{ClientEvent, GapKind},
    world::{Capability, WorldEvent},
};
use anyhow::Result;
use eq_network_game::chat_server::{self, ChannelEvent, ChannelLink, LinkLoss, Login};
use eq_network_game::{chat::ChatCommand, stamp::Stamp, stamp::Stamped};
use eq_network_transport::Transport;
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError},
        Arc, Mutex, PoisonError,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

/// Commands waiting for the link at most; this library's own bound.
pub(super) const OUTBOUND: usize = 16;
/// What the link heard, waiting for the zone, at most; this library's own
/// bound.
pub(super) const INBOUND: usize = 256;

pub(super) trait ChatTransport: Transport + Send {
    fn established(&mut self);
    fn unanswered_for(&self) -> Duration;
}

impl ChatTransport for crate::transport::Session {
    fn established(&mut self) {
        self.set_titanium_chat_timeouts();
    }

    fn unanswered_for(&self) -> Duration {
        self.unacknowledged_for()
    }
}

/// Opens the transport to the chat server a login names.
pub(super) type Connect =
    dyn Fn(&Login, bool, &AtomicBool) -> Result<Box<dyn ChatTransport>, LinkLoss> + Send + Sync;

// Every opcode the link sends fits the chat stream's one byte, which the
// transport would otherwise refuse with an error rather than cut short.
const _: () = assert!(
    chat_server::LOGIN_OPCODE <= 0xff
        && chat_server::LOGIN_OPCODE != 0
        && chat_server::COMMAND_OPCODE <= 0xff
        && chat_server::COMMAND_OPCODE != 0
);

/// The production connection: the offered address through the same checks
/// as a zone's ([`crate::client::endpoint`]), then the modern transport with
/// one-byte opcodes, as a chat server's stream carries them (`EQEmu`'s
/// `ucs/clientlist.cpp`, `opcode_size = 1`). The Titanium program's login
/// (read R49-12 a) is the opcode 0x01 then a 0, which this reproduces.
fn connect(
    login: &Login,
    local_only: bool,
    stop: &AtomicBool,
) -> Result<Box<dyn ChatTransport>, LinkLoss> {
    let server = login.server();
    let address = crate::client::endpoint(&server.host, server.port, local_only, None)
        .map_err(|_| LinkLoss::Address)?;
    crate::transport::Session::connect_cancellable(address, false, stop)
        .map(|session| Box::new(session.with_one_byte_opcodes()) as Box<dyn ChatTransport>)
        .map_err(|_| LinkLoss::Connect)
}

/// What the link heard, for the zone to tell.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum News {
    /// It came up or ended.
    Link(ChannelLink),
    /// The chat server told something.
    Event(ChannelEvent),
    /// The chat server sent something a channels link leaves unread: its
    /// opcode and length only.
    Unread { opcode: u16, length: usize },
    /// This many were dropped when the queue was full.
    Dropped(u64),
    /// Why the link ended, for the log: never the address, key or mailbox.
    Why(String),
}

/// What the link's thread and the session share.
#[derive(Default)]
struct Inbound {
    news: VecDeque<News>,
    dropped: u64,
    up: bool,
    /// The thread has told the link lost, or ended.
    ended: bool,
}

impl Inbound {
    fn push(&mut self, news: News) {
        if self.news.len() >= INBOUND {
            self.news.pop_front();
            self.dropped += 1;
        }
        self.news.push_back(news);
    }
}

/// How long a login may go unanswered before the link ends: this library's
/// own bound, inferred (the program's own is asked as R49-12 d).
pub(super) const LOGIN_WAIT: Duration = Duration::from_secs(30);

/// How often a logged-in link checks the server's silence (read R49-12 a:
/// every 5000 ms).
pub(super) const SILENCE_CHECK: Duration = Duration::from_secs(5);
/// The whole seconds of silence past which a logged-in link ends (read
/// R49-12 a: a value over 30000 ms).
pub(super) const SILENCE_LIMIT_SECS: u64 = 30;

/// A link while its thread runs.
struct Running {
    outbound: SyncSender<Vec<u8>>,
    inbound: Arc<Mutex<Inbound>>,
    stop: Arc<AtomicBool>,
    /// The thread is in its address and connect step, which a stop cannot
    /// cut short while the offered host resolves.
    connecting: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Running {
    fn close(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            // Past its connect step the thread checks its stop at least every
            // receive wait, so it is waited for. In the step it is left to end
            // on its own once the step returns, holding only the connector
            // and its queues, telling nothing (reviewer F2).
            if !self.connecting.load(Ordering::Acquire) {
                let _ = thread.join();
            }
        }
    }
}

/// The character's chat server link, kept across zones.
pub(in crate::client) struct ChatLink {
    connect: Arc<Connect>,
    /// How long a login may go unanswered.
    login_wait: Duration,
    /// How often a logged-in link checks the server's silence.
    silence_check: Duration,
    running: Mutex<Option<Running>>,
    /// What a closed link left untold, kept for the next drain.
    left: Mutex<Vec<News>>,
}

impl Default for ChatLink {
    fn default() -> Self {
        Self::with(Arc::new(connect))
    }
}

impl ChatLink {
    /// A link that connects with `connect`.
    pub(super) fn with(connect: Arc<Connect>) -> Self {
        Self {
            connect,
            login_wait: LOGIN_WAIT,
            silence_check: SILENCE_CHECK,
            running: Mutex::new(None),
            left: Mutex::new(Vec::new()),
        }
    }

    /// The same link with another bound on an unanswered login.
    #[cfg(test)]
    pub(super) fn waiting(mut self, login_wait: Duration) -> Self {
        self.login_wait = login_wait;
        self
    }

    /// The same link checking the server's silence this often.
    #[cfg(test)]
    pub(super) fn checking(mut self, silence_check: Duration) -> Self {
        self.silence_check = silence_check;
        self
    }

    /// Opens a link from a login, closing any open one first: one connect
    /// per offer, never a retry (reviewer C2).
    pub(super) fn open(&self, login: Login, local_only: bool) {
        self.close();
        let (outbound, commands) = mpsc::sync_channel(OUTBOUND);
        let inbound = Arc::new(Mutex::new(Inbound::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let connecting = Arc::new(AtomicBool::new(true));
        let thread = {
            // The thread holds the connector, never the link, so dropping
            // the link closes it.
            let thread = Thread {
                connect: Arc::clone(&self.connect),
                login,
                local_only,
                login_wait: self.login_wait,
                silence_check: self.silence_check,
                commands,
                inbound: Arc::clone(&inbound),
                stop: Arc::clone(&stop),
                connecting: Arc::clone(&connecting),
            };
            std::thread::Builder::new()
                .name("chat-link".into())
                .spawn(move || {
                    let loss = run(&thread);
                    let mut inbound = thread
                        .inbound
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    inbound.up = false;
                    inbound.ended = true;
                    if let Some(reason) = loss {
                        inbound.push(News::Link(ChannelLink::Lost { reason }));
                    }
                })
        };
        let Ok(thread) = thread else {
            self.left
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(News::Link(ChannelLink::Lost {
                    reason: LinkLoss::Connect,
                }));
            return;
        };
        *self.running.lock().unwrap_or_else(PoisonError::into_inner) = Some(Running {
            outbound,
            inbound,
            stop,
            connecting,
            thread: Some(thread),
        });
    }

    /// Closes the link and waits for its thread to end.
    pub(in crate::client) fn close(&self) {
        let running = self
            .running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(running) = running {
            running.close();
        }
    }

    /// Whether a link was opened from an offer and not closed since, up,
    /// coming up or lost.
    pub(super) fn opened(&self) -> bool {
        self.running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    /// Whether the link's thread is running.
    #[cfg(test)]
    pub(super) fn running(&self) -> bool {
        self.running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .and_then(|running| running.thread.as_ref())
            .is_some_and(|thread| !thread.is_finished())
    }

    /// Hands a command to the link; the reason it was not, in this
    /// library's words. Nothing is kept for later (reviewer C4).
    pub(super) fn send(&self, text: &str) -> Result<(), &'static str> {
        let running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(running) = running.as_ref() else {
            return Err("There is no chat server link");
        };
        {
            let inbound = running
                .inbound
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if inbound.ended {
                return Err("The chat server link has ended");
            }
            if !inbound.up {
                return Err("The chat server has not taken the login");
            }
        }
        let body =
            chat_server::command(text).map_err(|_| "That chat channel command cannot be sent")?;
        match running.outbound.try_send(body) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err("Too many chat channel commands are waiting"),
            Err(TrySendError::Disconnected(_)) => Err("The chat server link has ended"),
        }
    }

    /// What the link heard since the last drain.
    pub(super) fn drain(&self) -> Vec<News> {
        let mut news =
            std::mem::take(&mut *self.left.lock().unwrap_or_else(PoisonError::into_inner));
        if let Some(running) = self
            .running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            let mut inbound = running
                .inbound
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            news.extend(inbound.news.drain(..));
            if inbound.dropped > 0 {
                news.push(News::Dropped(std::mem::take(&mut inbound.dropped)));
            }
        }
        news
    }
}

impl Drop for ChatLink {
    fn drop(&mut self) {
        self.close();
    }
}

/// What the link's thread holds: the connector and its own queues, never
/// the link.
struct Thread {
    connect: Arc<Connect>,
    login: Login,
    local_only: bool,
    login_wait: Duration,
    silence_check: Duration,
    commands: Receiver<Vec<u8>>,
    inbound: Arc<Mutex<Inbound>>,
    stop: Arc<AtomicBool>,
    connecting: Arc<AtomicBool>,
}

/// The program's keep-alive check (read R49-12 a): once every `every`,
/// whether the server has been silent past [`SILENCE_LIMIT_SECS`].
fn silent(transport: &dyn ChatTransport, checked: &mut Instant, every: Duration) -> bool {
    if checked.elapsed() < every {
        return false;
    }
    *checked = Instant::now();
    transport.last_received_seconds() > SILENCE_LIMIT_SECS
}

/// Tells the log why the link ended.
fn why(thread: &Thread, text: String) {
    thread
        .inbound
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(News::Why(text));
}

/// The link's thread: connects, logs in, then carries commands out and what
/// the server says in until it is stopped or fails; why it failed, or None
/// when it was stopped.
fn run(thread: &Thread) -> Option<LinkLoss> {
    let Thread {
        connect,
        login,
        local_only,
        login_wait,
        silence_check,
        commands,
        inbound,
        stop,
        connecting,
    } = thread;
    let connected = connect(login, *local_only, stop);
    connecting.store(false, Ordering::Release);
    let mut transport = match connected {
        Ok(transport) => transport,
        Err(_) if stop.load(Ordering::Relaxed) => return None,
        Err(loss) => {
            why(thread, format!("could not connect ({loss:?})"));
            return Some(loss);
        }
    };
    if stop.load(Ordering::Relaxed) {
        // Closed while it connected: nothing is sent, nothing told.
        let _ = transport.close();
        return None;
    }
    if let Err(error) = transport.send(chat_server::LOGIN_OPCODE, &login.body()) {
        why(thread, format!("the login could not be sent: {error}"));
        let _ = transport.close();
        return Some(LinkLoss::Login);
    }
    let asked = Instant::now();
    let mut up = false;
    let mut checked = Instant::now();
    let lost = |up: bool| {
        if up {
            LinkLoss::Dropped
        } else {
            LinkLoss::Login
        }
    };
    loop {
        if stop.load(Ordering::Relaxed) {
            let _ = transport.close();
            return None;
        }
        if !up && asked.elapsed() >= *login_wait {
            // A server that keeps the connection but never takes the login
            // ends the link once (reviewer F1).
            why(thread, "the server never answered the login".to_owned());
            let _ = transport.close();
            return Some(LinkLoss::Login);
        }
        if up && silent(&*transport, &mut checked, *silence_check) {
            // Whether the program says anything then is unread.
            why(thread, "the server was silent too long".to_owned());
            let _ = transport.close();
            return Some(LinkLoss::Dropped);
        }
        loop {
            match commands.try_recv() {
                Ok(body) => {
                    if let Err(error) = transport.send(chat_server::COMMAND_OPCODE, &body) {
                        why(thread, format!("a command could not be sent: {error}"));
                        return Some(lost(up));
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    let _ = transport.close();
                    return None;
                }
            }
        }
        let packet = match transport.receive() {
            Ok(Some(packet)) => packet,
            Ok(None) => {
                if let Some(termination) = transport.termination() {
                    why(
                        thread,
                        format!("the server ended the session ({termination:?})"),
                    );
                    return Some(lost(up));
                }
                // The modern transport waits inside receive; a transport
                // that does not is still not spun on.
                std::thread::sleep(Duration::from_millis(2));
                continue;
            }
            Err(error) => {
                why(thread, format!("the transport failed: {error}"));
                return Some(lost(up));
            }
        };
        if let Err(text) = heard(inbound, &packet, &mut up) {
            why(thread, text);
            let _ = transport.close();
            return Some(LinkLoss::Malformed);
        }
    }
}

/// Takes one message from the server: the login's answer brings the link
/// up; anything else is told, or left unread. Why, when it is unreadable.
fn heard(
    inbound: &Mutex<Inbound>,
    packet: &eq_network_transport::Application,
    up: &mut bool,
) -> Result<(), String> {
    if packet.opcode == chat_server::KEEP_ALIVE_OPCODE {
        // The server's keep-alive: it counts as a word from the server, as
        // anything the transport takes does, and says nothing more.
        return Ok(());
    }
    let mut inbound = inbound.lock().unwrap_or_else(PoisonError::into_inner);
    if packet.opcode == chat_server::LOGIN_OPCODE {
        // The server's mailboxes answer a login it took.
        if !*up {
            *up = true;
            inbound.up = true;
            inbound.push(News::Link(ChannelLink::Up));
        }
        return Ok(());
    }
    match chat_server::read(packet.opcode, &packet.body) {
        Ok(Some(event)) => inbound.push(News::Event(event)),
        Ok(None) => inbound.push(News::Unread {
            opcode: packet.opcode,
            length: packet.body.len(),
        }),
        Err(error) => {
            return Err(format!(
                "opcode {:#04x} ({} bytes) was unreadable: {error}",
                packet.opcode,
                packet.body.len()
            ))
        }
    }
    Ok(())
}

/// Opens the character's chat link from the world's Titanium chat-channel
/// offer, where the server type opens one; an offer of anything else, or a
/// malformed one, opens nothing (the offer's own reading reports it). True
/// when a link was opened.
pub(super) fn offered(
    server: &dyn super::servers::ServerType,
    link: &Arc<ChatLink>,
    body: &[u8],
    local_only: bool,
) -> bool {
    if !server.chat_channels() {
        return false;
    }
    match Login::titanium(body) {
        Ok(Some(login)) => {
            link.open(login, local_only);
            true
        }
        Ok(None) | Err(_) => false,
    }
}

/// The zone's side of the link: takes chat channel commands and tells what
/// the link heard.
pub(super) struct Channels {
    link: Arc<ChatLink>,
    /// The character's one pace for all chat (6.523).
    pace: super::chat_pace::SharedPace,
}

impl Channels {
    pub(super) const fn new(link: Arc<ChatLink>, pace: super::chat_pace::SharedPace) -> Self {
        Self { link, pace }
    }
}

/// The name a chat-server opcode a channels link leaves unread goes by in
/// the gap log.
const fn unread_name(opcode: u16) -> &'static str {
    match opcode {
        chat_server::BUDDY_OPCODE => "chat server OP_Buddy",
        chat_server::IGNORE_OPCODE => "chat server OP_Ignore",
        0x0d..=0x14 => "chat server mail",
        _ => "chat server",
    }
}

impl Feature for Channels {
    fn capabilities(&self) -> Vec<Capability> {
        vec![Capability::ChatChannels]
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(
            command,
            ClientCommand::Chat(Stamped {
                command: ChatCommand::Channel { .. },
                ..
            })
        )
    }

    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        let ClientCommand::Chat(Stamped {
            stamp: Stamp { session_id, .. },
            command: ChatCommand::Channel { text, .. },
        }) = command
        else {
            return Ok(());
        };
        if *session_id != world.session_id() {
            return Err(Refused::because("That was meant for an earlier zone visit").into());
        }
        // Only what a host asked for is paced; the link's own login is not,
        // and a command the link refuses is not counted.
        match super::chat_pace::paced(
            &self.pace,
            super::chat_pace::Kind::of_channel(text),
            out.now,
            || self.link.send(text),
        ) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(reason)) => Err(Refused::because(reason).into()),
            Err(paced) => Err(Refused::because(paced.reason()).into()),
        }
    }

    fn tick(
        &mut self,
        _now: std::time::Instant,
        _world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        for news in self.link.drain() {
            match news {
                News::Link(link) => out
                    .log
                    .send(ClientEvent::World(WorldEvent::ChannelLink(link)))?,
                News::Event(event) => out
                    .log
                    .send(ClientEvent::World(WorldEvent::Channel(event)))?,
                News::Unread { opcode, length } => out.log.gap_unsampled(
                    opcode,
                    Some(unread_name(opcode)),
                    length,
                    GapKind::Unread {
                        reason: "the chat server's mail, friends and ignore lists are not built"
                            .to_owned(),
                    },
                )?,
                News::Dropped(count) => out.log.diagnostic(format!(
                    "Chat server link: {count} messages dropped while the queue was full"
                ))?,
                News::Why(text) => out
                    .log
                    .diagnostic(format!("Chat server link ended: {text}"))?,
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
