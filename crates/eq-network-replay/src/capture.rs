//! A capture's SOE sessions: which datagrams belong to which session, and
//! the application packets each carries, read through the same transport
//! session the client runs live.

use crate::pcap::Datagram;
use anyhow::Result;
use eq_network_transport::modern::Session;
use std::net::SocketAddr;

/// Which way an application packet went.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Direction {
    /// From the server to the client.
    Server,
    /// From the client to the server.
    Client,
}

impl Direction {
    /// The letter a clip writes for it.
    #[must_use]
    pub const fn letter(self) -> char {
        match self {
            Self::Server => 'S',
            Self::Client => 'C',
        }
    }
}

/// What a session's server is, guessed from what it sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// A login server: account names and credentials pass here, so it is
    /// never cut into a clip.
    Login,
    /// A world server: the character list and entering the world.
    World,
    /// A zone server.
    Zone,
}

impl Stage {
    /// The word a clip writes for it.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Login => "login",
            Self::World => "world",
            Self::Zone => "zone",
        }
    }

    /// The stage a clip's word names.
    #[must_use]
    pub fn from_word(word: &str) -> Option<Self> {
        [Self::Login, Self::World, Self::Zone]
            .into_iter()
            .find(|stage| stage.word() == word)
    }
}

/// One application packet of a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Packet {
    /// When the datagram that completed it was captured, in microseconds
    /// since the Unix epoch.
    pub micros: u64,
    /// Which way it went.
    pub direction: Direction,
    /// Its application opcode.
    pub opcode: u16,
    /// Its body, without the opcode.
    pub body: Vec<u8>,
}

/// One SOE session found in a capture.
#[derive(Debug)]
pub struct Conversation {
    /// The client's address.
    pub client: SocketAddr,
    /// The server's address.
    pub server: SocketAddr,
    /// When the client asked for the session.
    pub started: u64,
    /// Its application packets, both ways, in capture order.
    pub packets: Vec<Packet>,
    /// Why reading stopped early, if it did: what a live session would
    /// have failed with.
    pub ended: Option<String>,
    /// Captured records that no session datagram could be read from, whole
    /// or split: damaged, or cut short by the capture.
    pub unreadable: usize,
    /// Reliable packets left out of `packets`, because one before them is
    /// not in the capture. Nothing reliable after such a gap can be read, and
    /// past the transport's budget for held packets it is not counted either.
    pub held: usize,
}

impl Conversation {
    /// What of the session could not be read, if anything: a clip cut from
    /// it, or a look at its packets, may miss some.
    #[must_use]
    pub fn missing(&self) -> Option<String> {
        let mut missing = Vec::new();
        if self.unreadable > 0 {
            missing.push(format!("unreadable records: {}", self.unreadable));
        }
        if self.held > 0 {
            missing.push(format!("packets unread behind a gap: {}", self.held));
        }
        (!missing.is_empty()).then(|| missing.join(", "))
    }

    /// What the server is, from the packets it sent.
    #[must_use]
    pub fn stage(&self) -> Stage {
        let sent = |opcodes: &[u16]| {
            self.packets
                .iter()
                .any(|p| p.direction == Direction::Server && opcodes.contains(&p.opcode))
        };
        // Player profile, zone entry, zone header.
        if sent(&[0x75df, 0x7213, 0x0920]) {
            Stage::Zone
        // Character list, world validation, zone handoff.
        } else if sent(&[0x4513, 0x1251, 0x61b6]) {
            Stage::World
        } else {
            Stage::Login
        }
    }
}

/// A session being read: one replay session for each direction, once the
/// server has answered.
struct Open {
    conversation: Conversation,
    from_server: Option<Session>,
    from_client: Option<Session>,
}

impl Open {
    /// Reads one captured record that went `direction`.
    fn read(&mut self, direction: Direction, record: &Datagram) {
        if self.conversation.ended.is_some() {
            return;
        }
        let reader = match direction {
            Direction::Server => self.from_server.as_mut(),
            Direction::Client => self.from_client.as_mut(),
        };
        let Some(reader) = reader else {
            return;
        };
        let Some(datagrams) = reader.recorded_datagrams(&record.payload) else {
            self.conversation.unreadable += 1;
            return;
        };
        for datagram in datagrams {
            match reader.replay_datagram(datagram) {
                Ok(applications) => {
                    self.conversation
                        .packets
                        .extend(applications.into_iter().map(|application| Packet {
                            micros: record.micros,
                            direction,
                            opcode: application.opcode,
                            body: application.body,
                        }));
                }
                Err(error) => {
                    self.conversation.ended = Some(format!("{direction:?} datagram: {error:#}"));
                    return;
                }
            }
        }
    }

    fn finish(mut self) -> Conversation {
        let readers = [self.from_server, self.from_client];
        self.conversation.held = readers
            .iter()
            .flatten()
            .map(Session::held_behind_a_gap)
            .sum();
        self.conversation
    }
}

/// Every SOE session in a capture's datagrams. A session starts at a
/// client's session request; its server's response sets up two replay
/// sessions, one reading each direction's datagrams.
#[must_use]
pub fn conversations(datagrams: &[Datagram]) -> Vec<Conversation> {
    let mut open: Vec<Open> = Vec::new();
    let mut done = Vec::new();
    for datagram in datagrams {
        let payload = &datagram.payload;
        if payload.starts_with(&[0, 1]) && payload.len() >= 14 {
            if let Some(index) = open.iter().position(|o| {
                o.conversation.client == datagram.source
                    && o.conversation.server == datagram.destination
            }) {
                done.push(open.swap_remove(index).finish());
            }
            open.push(Open {
                conversation: Conversation {
                    client: datagram.source,
                    server: datagram.destination,
                    started: datagram.micros,
                    packets: Vec::new(),
                    ended: None,
                    unreadable: 0,
                    held: 0,
                },
                from_server: None,
                from_client: None,
            });
            continue;
        }
        let Some(session) = open.iter_mut().find(|o| {
            (o.conversation.client == datagram.source
                && o.conversation.server == datagram.destination)
                || (o.conversation.client == datagram.destination
                    && o.conversation.server == datagram.source)
        }) else {
            continue;
        };
        let direction = if datagram.source == session.conversation.server {
            Direction::Server
        } else {
            Direction::Client
        };
        if direction == Direction::Server && payload.starts_with(&[0, 2]) {
            if session.from_server.is_none() {
                match (Session::replay(payload), Session::replay(payload)) {
                    (Ok(server), Ok(client)) => {
                        session.from_server = Some(server);
                        session.from_client = Some(client);
                    }
                    (Err(error), _) | (_, Err(error)) => {
                        session.conversation.ended = Some(error.to_string());
                    }
                }
            }
            continue;
        }
        session.read(direction, datagram);
    }
    done.extend(open.into_iter().map(Open::finish));
    done.sort_by_key(|c| c.started);
    done
}

/// Reads a capture file into its sessions.
///
/// # Errors
/// Returns an error when the file cannot be read or is not a capture.
pub fn read(path: &std::path::Path) -> Result<Vec<Conversation>> {
    let bytes = std::fs::read(path)?;
    Ok(conversations(&crate::pcap::datagrams(&bytes)?))
}
