//! Logging in: the login server checks the account, lists the worlds and
//! hands out the session key the world and its zones check. Each client
//! generation logs in its own way: Titanium's is here, `RoF2`'s is
//! Titanium's with its own server opcodes, and `EQMac`'s is in [`eqmac`].
//! Each plays on the configured world, or lists the worlds for the player
//! to choose from when none is configured.
use super::{
    coverage::{Stage, Unheard},
    cstr, le32,
    wire::{Titanium, Wire},
};
use crate::{
    client::{
        selection::{configured_world, Worlds},
        CancellationToken, ClientCommand, ClientConfig, ClientEvent, ConnectionStage, Events,
        GapKind, LoginError,
    },
    transport::{Application, Session},
};
use anyhow::{bail, ensure, Context, Result};
use eq_network_game::{
    server_rules::Server,
    servers::{ServerChoice, ServerRefusal, ServerStatus},
    GameDialect,
};
use eq_network_login::{
    crypto::{des_decrypt, DesKeyIv},
    login::{encrypt_login_credentials, is_bad_password_login_result},
    server_list::{parse_server_list, ServerEntry},
};
use eq_network_transport::Transport;
use std::{
    sync::mpsc::Receiver,
    time::{Duration, Instant},
};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

pub(super) mod eqmac;

/// How long the login server has to answer, from the connection or from
/// the player's choice of world. The wait pauses while the player chooses,
/// as the world's does while its character list is up.
const ANSWER_LIMIT: Duration = Duration::from_secs(45);

/// The login server's session for the world: the account as the login
/// server named it, and the key the world and its zones check.
#[derive(Zeroize, ZeroizeOnDrop)]
pub(in crate::client) struct Credentials {
    /// The account: Titanium's number, or `EQMac`'s `LS#` name.
    pub(in crate::client) account: String,
    /// The session key.
    pub(in crate::client) key: [u8; 10],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LoginOpcode {
    Ready,
    Accepted,
    ServerList,
    PlayResponse,
    /// The owned-expansion list a login server may send newer clients
    /// before it accepts them. Nothing the client does depends on it.
    Expansions,
    Unknown(u16),
}

/// What `RoF2`'s login reads, and the expansion list it skips, for the
/// coverage table's test.
#[cfg(all(test, feature = "rof2"))]
pub(super) const fn rof2_reads() -> ([u16; 4], Option<u16>) {
    let opcodes = LoginOpcodes::ROF2;
    (
        [
            opcodes.ready,
            opcodes.accepted,
            opcodes.list,
            opcodes.play_response,
        ],
        opcodes.expansions,
    )
}

/// The opcodes a generation's login server answers with. The client's own
/// (session ready 1, credentials 2, list request 4, play 0x0d, complete 3)
/// are the same for every generation that logs in this way.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct LoginOpcodes {
    ready: u16,
    accepted: u16,
    list: u16,
    play_response: u16,
    expansions: Option<u16>,
}

impl LoginOpcodes {
    /// The Titanium client's.
    const TITANIUM: Self = Self {
        ready: 0x16,
        accepted: 0x17,
        list: 0x18,
        play_response: 0x21,
        expansions: None,
    };

    /// The `RoF2` client's: Titanium's exchange, with each of the server's
    /// four opcodes one higher and the expansion list at 0x31, as `EQEmu`'s
    /// login server keeps them for every client newer than Titanium
    /// (`loginserver/login_util/login_opcodes_sod.conf`; `loginserver/client.cpp`,
    /// `Client::SendExpansionPacketData`), inferred for `RoF2` (6.497).
    const ROF2: Self = Self {
        ready: 0x17,
        accepted: 0x18,
        list: 0x19,
        play_response: 0x22,
        expansions: Some(0x31),
    };

    /// The opcodes of a generation that logs in this way.
    ///
    /// # Errors
    /// `EQMac`'s login is its own exchange ([`eqmac`]).
    fn of(dialect: GameDialect) -> Result<Self> {
        match dialect {
            GameDialect::Titanium => Ok(Self::TITANIUM),
            GameDialect::Rof2 => Ok(Self::ROF2),
            GameDialect::EqMac => bail!("the EQMac client logs in its own way"),
        }
    }

    fn read(&self, value: u16) -> LoginOpcode {
        match value {
            value if value == self.ready => LoginOpcode::Ready,
            value if value == self.accepted => LoginOpcode::Accepted,
            value if value == self.list => LoginOpcode::ServerList,
            value if value == self.play_response => LoginOpcode::PlayResponse,
            value if Some(value) == self.expansions => LoginOpcode::Expansions,
            value => LoginOpcode::Unknown(value),
        }
    }
}

/// Titanium's login: authenticate, play on the configured world or the
/// player's choice from the list, and return the session's credentials and
/// the world's address.
pub(super) fn titanium(
    config: &ClientConfig,
    stop: &CancellationToken,
    commands: Option<&Receiver<ClientCommand>>,
    log: &mut Events<'_>,
) -> Result<(Credentials, String)> {
    exchange(&Titanium, config, stop, commands, log)
}

/// The `RoF2` client's login: Titanium's, with its login server's opcodes
/// ([`LoginOpcodes::ROF2`]).
#[cfg(feature = "rof2")]
pub(super) fn rof2(
    config: &ClientConfig,
    stop: &CancellationToken,
    commands: Option<&Receiver<ClientCommand>>,
    log: &mut Events<'_>,
) -> Result<(Credentials, String)> {
    exchange(&super::wire::Rof2, config, stop, commands, log)
}

/// How far the login has come, up to the server list, which [`WorldChoice`]
/// keeps from there. Each message is answered in its own phase alone, so once:
/// a repeat, or one that comes early, is told as unread.
enum Phase {
    /// Connected: the login server says it is ready.
    Opening,
    /// The credentials were sent.
    Authenticating,
    /// The login server took them, and the client asked for the list.
    Authenticated(Credentials),
}

/// The login exchange the Titanium client and its successors share, read
/// through the wire's generation's server opcodes. `wire` also names the
/// messages it leaves unread.
fn exchange(
    wire: &dyn Wire,
    config: &ClientConfig,
    stop: &CancellationToken,
    commands: Option<&Receiver<ClientCommand>>,
    log: &mut Events<'_>,
) -> Result<(Credentials, String)> {
    let opcodes = LoginOpcodes::of(wire.dialect())?;
    let mut session = Session::connect_cancellable(
        crate::client::endpoint(&config.host, config.port, config.local_only, Some(log))?,
        false,
        stop.flag(),
    )?;
    session.send(1, &session_ready())?;
    let mut deadline = Instant::now() + ANSWER_LIMIT;
    let mut phase = Phase::Opening;
    let mut choice = WorldChoice::default();
    let mut unheard = Unheard::new(Stage::Login);
    loop {
        let packet = match choice.next(&mut session, &mut deadline, stop, commands, log)? {
            Next::Chosen(world) => {
                play(&mut session, world)?;
                continue;
            }
            Next::Packet(packet) => packet,
        };
        match (opcodes.read(packet.opcode), &phase) {
            (LoginOpcode::Ready, Phase::Opening) => {
                log.send(ClientEvent::Progress(ConnectionStage::Authenticating))?;
                let mut body = vec![0; 10];
                body[0] = 3;
                body[5] = 2;
                body.extend(encrypt_login_credentials(
                    config.credentials.account(),
                    config.credentials.password(),
                    DesKeyIv::default(),
                ));
                session.send(2, &body)?;
                phase = Phase::Authenticating;
            }
            (LoginOpcode::Accepted, Phase::Authenticating) => {
                // The first `?` is a reply that could not be read, the
                // second the account's refusal.
                let credentials = read_reply(
                    "login reply",
                    &packet,
                    login_credentials(&packet.body),
                    log,
                )??;
                log.send(ClientEvent::Progress(ConnectionStage::SelectingServer))?;
                let mut request = vec![0; 10];
                request[0] = 4;
                session.send(4, &request)?;
                log.diagnostic("Login server authenticated the account".into())?;
                phase = Phase::Authenticated(credentials);
            }
            (LoginOpcode::ServerList, Phase::Authenticated(_)) if !choice.listed() => {
                let read = (|| {
                    ensure!(packet.body.len() >= 20, "truncated server list");
                    // The list reader takes the body behind a two-byte
                    // opcode, which it skips.
                    let mut body = 0x18u16.to_le_bytes().to_vec();
                    body.extend(&packet.body);
                    Ok(parse_server_list(&body).context("invalid server list")?.0)
                })();
                let servers = read_reply("server list", &packet, read, log)?;
                let servers = servers
                    .into_iter()
                    .map(|server| {
                        let shown = titanium_choice(&server);
                        (server, shown)
                    })
                    .collect();
                if let Some(world) = choice.list(servers, config, log)? {
                    play(&mut session, world)?;
                }
            }
            (LoginOpcode::PlayResponse, Phase::Authenticated(_)) if choice.asking() => {
                ensure!(packet.body.len() >= 20, "truncated world-entry response");
                if packet.body[10] == 0 {
                    let refusal = ServerRefusal::Message(le32(&packet.body[11..15]));
                    choice.refused(refusal, log)?;
                    continue;
                }
                session.send(3, &login_complete())?;
                session.close()?;
                let ip = choice.accepted(log)?.ip.clone();
                let Phase::Authenticated(credentials) = phase else {
                    bail!("play response before authentication");
                };
                log.send(ClientEvent::Progress(ConnectionStage::ConnectingWorld))?;
                return Ok((credentials, ip));
            }
            (LoginOpcode::Expansions, _) => log.diagnostic(format!(
                "Login server sent its expansion list (0x{:04x}, {} bytes), which the client doesn't need",
                packet.opcode,
                packet.body.len()
            ))?,
            // One it doesn't know, or one that comes again or out of turn.
            _ => unheard.tell(wire, packet.opcode, &packet.body, log)?,
        }
    }
}

/// What the login server answered, or, when it could not be read, the
/// error that ends the attempt, counted first as a gap. A refused account
/// is no gap and no error here: the session read that answer, and its
/// reader returns it as one ([`login_credentials`]). The error is the
/// reader's own fixed words, which name no account, password, key or
/// world, and the gap holds no body (the login stage is never sampled).
///
/// # Errors
/// Returns the reader's error, or an error when the host's event handler
/// fails.
pub(super) fn read_reply<T>(
    part: &str,
    packet: &Application,
    read: Result<T>,
    log: &mut Events<'_>,
) -> Result<T> {
    match read {
        Ok(read) => Ok(read),
        Err(error) => {
            log.gap(
                packet.opcode,
                None,
                &packet.body,
                GapKind::Unreadable {
                    part: part.to_owned(),
                    error: error.to_string(),
                },
            )?;
            Err(error)
        }
    }
}

/// The session-ready body: the 10-byte header with sequence 2, then a 16-bit
/// 8 at +10, where the Titanium client writes it (from the program:
/// titanium-login-l1-part2, L-b; the 09-27 P99 capture agrees).
fn session_ready() -> [u8; 12] {
    let mut ready = [0; 12];
    ready[0] = 2;
    ready[10] = 8;
    ready
}

/// The body the Titanium client sends as opcode 3 once the play response
/// accepts it, just before it ends the session: the 10-byte header with
/// sequence 6 and nothing else (the 09-27 P99 capture). `EQEmu`'s login
/// server has no handler for it.
fn login_complete() -> [u8; 10] {
    let mut complete = [0; 10];
    complete[0] = 6;
    complete
}

/// Asks the Titanium login server to play on a listed world.
fn play(session: &mut Session, world: &ServerEntry) -> Result<()> {
    let mut request = vec![0; 14];
    request[0] = 5;
    request[10..14].copy_from_slice(&world.runtime_id.to_le_bytes());
    session.send(0x0d, &request)
}

/// A Titanium list's world as the player sees it. `EQEmu`'s login server
/// marks a preferred world with type flag 8 (`ServerTypeFlags::Preferred`).
fn titanium_choice(server: &ServerEntry) -> ServerChoice {
    ServerChoice {
        name: server.name.clone(),
        status: ServerStatus::titanium(server.status),
        players: Some(server.player_count),
        preferred: server.list_id & 8 != 0,
    }
}

/// The world a login plays on: the configured one, or the player's choice
/// from the login server's list, which stays up through the login server's
/// refusals. `T` is a world as the generation's list gives it, which says
/// how to ask for it and where it is.
struct WorldChoice<T> {
    /// The list as the generation gives it, once it has come.
    listed: Option<Vec<T>>,
    /// The list the player chooses from, when no world is configured.
    worlds: Option<Worlds>,
    /// The world asked for, by its place in the list, until the login
    /// server answers.
    asked: Option<usize>,
}

impl<T> Default for WorldChoice<T> {
    fn default() -> Self {
        Self {
            listed: None,
            worlds: None,
            asked: None,
        }
    }
}

/// What a login waits on next.
enum Next<'a, T> {
    /// A packet from the login server.
    Packet(Application),
    /// The world the player chose, now asked for.
    Chosen(&'a T),
}

impl<T> WorldChoice<T> {
    /// Whether the login server's list has come.
    const fn listed(&self) -> bool {
        self.listed.is_some()
    }

    /// Whether the login server is answering for a world asked for.
    const fn asking(&self) -> bool {
        self.asked.is_some()
    }

    /// Takes the login server's list, each world as the generation gives it
    /// and as the player sees it, keeping the worlds the configured server
    /// type plays on: the configured world, to ask for at once, or none
    /// while the player chooses.
    ///
    /// # Errors
    /// Returns an error when the configured world is not kept or takes no
    /// players, or the host's event handler fails.
    fn list(
        &mut self,
        servers: Vec<(T, ServerChoice)>,
        config: &ClientConfig,
        log: &mut Events<'_>,
    ) -> Result<Option<&T>> {
        let server = config.protocol.server();
        let (kept, hidden): (Vec<_>, Vec<_>) = servers
            .into_iter()
            .partition(|(_, shown)| server.shows(&shown.name));
        let (listed, servers): (Vec<T>, Vec<ServerChoice>) = kept.into_iter().unzip();
        let listed = self.listed.insert(listed);
        let configured = config.server.as_str();
        // A world known to be another server's would be played under the
        // wrong rules, so it is refused and never left out in silence.
        for (_, shown) in &hidden {
            let Some(owner) = Server::owning(&shown.name).filter(|owner| *owner != server) else {
                continue;
            };
            let (owner, chosen) = (owner.name(), server.name());
            let wrong = format!(
                "\"{}\" is a {owner} world, and {chosen} was chosen: log in with {owner} instead",
                shown.name
            );
            let nothing_else = configured.is_empty() && servers.is_empty();
            if nothing_else || shown.name.eq_ignore_ascii_case(configured) {
                bail!(wrong);
            }
            log.diagnostic(format!("World left out of the list: {wrong}"))?;
        }
        if configured.is_empty() {
            self.worlds = Some(Worlds::publish(servers, log)?);
            return Ok(None);
        }
        ensure!(
            !hidden
                .iter()
                .any(|(_, shown)| shown.name.eq_ignore_ascii_case(configured)),
            "configured server is listed but hidden: the server type doesn't play on it"
        );
        let index = configured_world(&servers, configured)?;
        self.asked = Some(index);
        Ok(Some(&listed[index]))
    }

    /// The login server's next packet, or the player's choice of world
    /// while the list is up and no world is asked for. The deadline holds
    /// only while the player isn't choosing, and a choice gives the login
    /// server the whole limit again.
    ///
    /// # Errors
    /// Returns an error on shutdown, when the deadline passes, or when the
    /// connection fails.
    fn next(
        &mut self,
        session: &mut dyn Transport,
        deadline: &mut Instant,
        stop: &CancellationToken,
        commands: Option<&Receiver<ClientCommand>>,
        log: &mut Events<'_>,
    ) -> Result<Next<'_, T>> {
        loop {
            ensure!(!stop.is_cancelled(), "shutdown requested");
            match self.worlds.as_ref().filter(|_| self.asked.is_none()) {
                Some(worlds) => {
                    if let Some(index) = worlds.poll(commands, log)? {
                        self.asked = Some(index);
                        *deadline = Instant::now() + ANSWER_LIMIT;
                        let listed = self
                            .listed
                            .as_ref()
                            .context("a world chosen before the list")?;
                        return Ok(Next::Chosen(&listed[index]));
                    }
                }
                None => ensure!(
                    Instant::now() < *deadline,
                    "application handshake timed out"
                ),
            }
            if let Some(packet) = session.receive()? {
                return Ok(Next::Packet(packet));
            }
        }
    }

    /// The login server refused the world asked for: the player chooses
    /// again from the list, or the session ends for a configured world.
    ///
    /// # Errors
    /// Returns an error for a configured world, or when the host's event
    /// handler fails.
    fn refused(&mut self, refusal: ServerRefusal, log: &mut Events<'_>) -> Result<()> {
        self.asked = None;
        match &self.worlds {
            Some(worlds) => worlds.refused(refusal, log),
            None => bail!("login server refused the configured server: {refusal}"),
        }
    }

    /// The world the login server accepted, which the session plays on.
    ///
    /// # Errors
    /// Returns an error when no world was asked for.
    fn accepted(&mut self, log: &mut Events<'_>) -> Result<&T> {
        let index = self
            .asked
            .take()
            .context("play response before selection")?;
        if let Some(worlds) = &self.worlds {
            worlds.name(index).clone_into(&mut log.server);
        }
        let listed = self
            .listed
            .as_ref()
            .context("play response before the list")?;
        Ok(&listed[index])
    }
}

/// The error string `EQEmu`'s login server names in a refused login's reply
/// (`loginserver/client.cpp` `SendFailedLogin`): the account or password
/// was wrong.
const BAD_CREDENTIALS_STRING: u32 = 105;

/// Use the SSO crate's failure signature before parsing the successful session key.
/// `EQEmu`'s own refusal, success 0 with error string 105, also reads as a
/// wrong account or password, so the player is told so. A refusal is the
/// reply read, not a failure to read it: it is the inner result.
///
/// # Errors
/// Returns an error when the reply cannot be read.
fn login_credentials(body: &[u8]) -> Result<std::result::Result<Credentials, LoginError>> {
    // The SSO crate reads the reply behind Titanium's opcode, whichever
    // generation's login server sent it: the body is the same.
    let mut application = 0x17u16.to_le_bytes().to_vec();
    application.extend_from_slice(body);
    if is_bad_password_login_result(&application, DesKeyIv::default()) {
        return Ok(Err(LoginError::InvalidCredentials));
    }
    ensure!(body.len() >= 34, "invalid login response");
    let ciphertext = &body[10..];
    let clear = Zeroizing::new(des_decrypt(
        &ciphertext[..ciphertext.len() / 8 * 8],
        DesKeyIv::default(),
    )?);
    ensure!(clear.len() >= 23, "invalid login response");
    if clear[0] == 0 && le32(&clear[1..5]) == BAD_CREDENTIALS_STRING {
        return Ok(Err(LoginError::InvalidCredentials));
    }
    let account = le32(&clear[8..12]);
    ensure!(
        account != 0 && account != u32::MAX && clear[0] == 1,
        "login was rejected"
    );
    let key = cstr(&clear[12..23])
        .try_into()
        .context("invalid login session key")?;
    Ok(Ok(Credentials {
        account: account.to_string(),
        key,
    }))
}

#[cfg(test)]
pub(super) mod tests;
