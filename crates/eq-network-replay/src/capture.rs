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
}

impl Conversation {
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

/// Every SOE session in a capture's datagrams. A session starts at a
/// client's session request; its server's response sets up two replay
/// sessions, one reading each direction's datagrams.
#[must_use]
pub fn conversations(datagrams: &[Datagram]) -> Vec<Conversation> {
    struct Open {
        conversation: Conversation,
        from_server: Option<Session>,
        from_client: Option<Session>,
    }
    let mut open: Vec<Open> = Vec::new();
    let mut done = Vec::new();
    for datagram in datagrams {
        let payload = &datagram.payload;
        if payload.starts_with(&[0, 1]) && payload.len() >= 14 {
            if let Some(index) = open.iter().position(|o| {
                o.conversation.client == datagram.source
                    && o.conversation.server == datagram.destination
            }) {
                done.push(open.swap_remove(index).conversation);
            }
            open.push(Open {
                conversation: Conversation {
                    client: datagram.source,
                    server: datagram.destination,
                    started: datagram.micros,
                    packets: Vec::new(),
                    ended: None,
                    unreadable: 0,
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
        if session.conversation.ended.is_some() {
            continue;
        }
        let reader = match direction {
            Direction::Server => session.from_server.as_mut(),
            Direction::Client => session.from_client.as_mut(),
        };
        let Some(reader) = reader else {
            continue;
        };
        let Some(parts) = split(reader, payload) else {
            session.conversation.unreadable += 1;
            continue;
        };
        for part in parts {
            match reader.replay_datagram(part) {
                Ok(applications) => {
                    session
                        .conversation
                        .packets
                        .extend(applications.into_iter().map(|application| Packet {
                            micros: datagram.micros,
                            direction,
                            opcode: application.opcode,
                            body: application.body,
                        }));
                }
                Err(error) => {
                    session.conversation.ended = Some(format!("{direction:?} datagram: {error:#}"));
                    break;
                }
            }
        }
    }
    done.extend(open.into_iter().map(|o| o.conversation));
    done.sort_by_key(|c| c.started);
    done
}

/// The datagrams one captured record holds: usually the record itself, but a
/// receiving computer can join datagrams that arrive together, all of one
/// size but for a shorter last one, before its capture sees them. The program
/// that owns the socket still gets them one by one. `None` when neither the
/// record nor any such split of it carries the session's CRC.
fn split<'a>(session: &Session, record: &'a [u8]) -> Option<Vec<&'a [u8]>> {
    // An out-of-session notice and the negotiation response, which the client
    // sends back, carry no CRC.
    if matches!(record, [0, 0x02 | 0x1d, ..]) || session.sealed(record) {
        return Some(vec![record]);
    }
    (1..record.len())
        .find(|&size| record.chunks(size).all(|part| session.sealed(part)))
        .map(|size| record.chunks(size).collect())
}

/// Reads a capture file into its sessions.
///
/// # Errors
/// Returns an error when the file cannot be read or is not a capture.
pub fn read(path: &std::path::Path) -> Result<Vec<Conversation>> {
    let bytes = std::fs::read(path)?;
    Ok(conversations(&crate::pcap::datagrams(&bytes)?))
}
