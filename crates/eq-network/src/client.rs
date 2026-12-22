//! Blocking, cancellable session engine for native applications and the CLI.
//!
//! The host supplies credentials and validation metadata, starts a worker, and
//! consumes events on its UI thread. It owns credential persistence and logs.
//! This example stops on a full or closed queue rather than dropping records.
//!
//! ```no_run
//! use eq_network::{chat::OutboundChat, client::{CancellationToken, Client,
//!     ClientCommand, ClientConfig, ClientIdentity, CommandSender, RunOptions, Wake}};
//! use std::{sync::mpsc, thread};
//!
//! # fn example() -> anyhow::Result<()> {
//! let config = ClientConfig::new("EXAMPLE_ACCOUNT", "EXAMPLE_PASSWORD",
//!     "Project 1999: Green (Velious, PvE)", "ExampleCharacter");
//! // Supply short metadata chosen by the host app (1 to 15 bytes per field).
//! let identity = ClientIdentity::new("example-device", "example-user");
//! // A queued command then ends the zone session's wait for a packet.
//! let wake = Wake::new();
//! let client = Client::new(config, identity)?.with_wake(wake.clone());
//! let cancel = CancellationToken::default();
//! let worker_cancel = cancel.clone();
//! let (events, receiver) = mpsc::sync_channel(512);
//! let (commands, command_queue) = mpsc::sync_channel(32);
//! let commands = CommandSender::new(commands, wake);
//! let worker = thread::spawn(move || {
//!     client.run_with_commands(&worker_cancel, RunOptions::default(), &command_queue, |event| {
//!         events.try_send(event).map_err(|_| anyhow::anyhow!("UI event queue unavailable"))
//!     })
//! });
//! // After observing ConnectionStage::Ready, this is equivalent to `/say ok`.
//! commands.try_send(ClientCommand::SendChat(OutboundChat::Say("ok".into())))?;
//! // During the UI event loop, drain receiver.try_iter() and render the events.
//! // On Disconnect or app shutdown, cancel and await worker completion.
//! cancel.cancel();
//! worker.join().expect("session worker panicked")?;
//! # drop(receiver);
//! # Ok(())
//! # }
//! ```

mod gaps;
mod selection;
mod session;
mod wake;

pub use gaps::{
    Gap, GapKind, GapStage, INTERVAL as GAP_INTERVAL, MORE_KINDS, MOST_KINDS, SAMPLE_BYTES,
};

use crate::{
    assets::{AssetSource, Assets, InstalledAssets},
    chat::{ChannelName, ChatEvent},
};
use anyhow::{ensure, Context, Result};
use eq_network_game::GameDialect;
use eq_network_game::{movement::MotionAnswer, stamp::Admitted};
use eq_network_transport::modern::SessionTermination;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fmt,
    str::FromStr,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::Receiver,
        Arc,
    },
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

/// Receive records always carry precisely three fractional digits and UTC `Z`.
const RECORD_TIMESTAMP: jiff::fmt::temporal::DateTimePrinter =
    jiff::fmt::temporal::DateTimePrinter::new().precision(Some(3));

/// Unix seconds count the preceding whole second, including before the epoch.
fn unix_seconds(at: jiff::Timestamp) -> i64 {
    at.round(
        jiff::TimestampRound::new()
            .smallest(jiff::Unit::Second)
            .mode(jiff::RoundMode::Floor),
    )
    .expect("rounding down to a whole second stays within timestamp bounds")
    .as_second()
}

/// Typed work submitted by the host while a character is connected.
pub use eq_network_game::command::GameCommand as ClientCommand;
/// The selected network policy's installed-spell provider contract.
pub use eq_network_game::spell_tables::ProviderPolicy;
pub use wake::{CommandSender, Wake};

/// Wire protocol and client family used by a server.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ServerProtocol {
    /// Project 1999's Titanium/P99-V62 protocol.
    #[default]
    #[serde(alias = "p99", alias = "project_1999")]
    Project1999,
    /// Project Quarm's Windows TAKP/EQMac protocol.
    Quarm,
    /// A stock `EQEmu` server speaking the Titanium protocol, without P99's
    /// world validation and packet encryption (for example a local `AkkStack`).
    #[serde(alias = "eqemu")]
    EqEmu,
    /// A stock TAKP (`EQMacEmu`) server speaking the Windows TAKP/EQMac
    /// protocol, without Quarm's own rules (for example a local test server).
    Takp,
    /// A stock `EQEmu` server played with the `RoF2` client. A placeholder:
    /// a configuration naming it is refused before anything is sent, its
    /// generation's wire refuses every stage, and it offers no features. It
    /// has no name to choose it by ([`FromStr`] refuses it).
    EqEmuRof2,
}

impl ServerProtocol {
    /// Return the public login endpoint normally used by this protocol.
    #[must_use]
    pub const fn default_endpoint(self) -> (&'static str, u16) {
        match self {
            Self::Project1999 => ("login.eqemulator.net", 5998),
            Self::Quarm => ("loginserver.takproject.net", 6000),
            Self::EqEmu => ("127.0.0.1", 5998),
            Self::Takp => ("127.0.0.1", 6000),
            // Stock `EQEmu`'s login server listens here for clients newer
            // than Titanium (its default `login.json`).
            Self::EqEmuRof2 => ("127.0.0.1", 5999),
        }
    }

    /// Whether this is a stock emulator server (`EQEmu` or TAKP) rather than
    /// a public server with rules of its own, such as one run locally for
    /// testing.
    #[must_use]
    pub const fn is_stock(self) -> bool {
        match self {
            Self::EqEmu | Self::EqEmuRof2 | Self::Takp => true,
            Self::Project1999 | Self::Quarm => false,
        }
    }
}

impl From<ServerProtocol> for GameDialect {
    fn from(protocol: ServerProtocol) -> Self {
        match protocol {
            ServerProtocol::Project1999 | ServerProtocol::EqEmu => Self::Titanium,
            ServerProtocol::Quarm | ServerProtocol::Takp => Self::EqMac,
            ServerProtocol::EqEmuRof2 => Self::Rof2,
        }
    }
}

impl FromStr for ServerProtocol {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self> {
        match value.to_ascii_lowercase().as_str() {
            "p99" | "project1999" | "project_1999" => Ok(Self::Project1999),
            "quarm" => Ok(Self::Quarm),
            "eqemu" => Ok(Self::EqEmu),
            "takp" => Ok(Self::Takp),
            _ => anyhow::bail!("unknown server protocol {value:?}"),
        }
    }
}

/// Login secrets retained only for the lifetime of a client configuration.
#[derive(Clone)]
pub struct Credentials {
    account: Zeroizing<String>,
    password: Zeroizing<String>,
}

impl Credentials {
    /// Store an account name and password with zeroization on drop.
    pub fn new(account: impl Into<String>, password: impl Into<String>) -> Self {
        Self {
            account: Zeroizing::new(account.into()),
            password: Zeroizing::new(password.into()),
        }
    }

    /// Return the account name for packet encoding.
    #[must_use]
    pub fn account(&self) -> &str {
        self.account.as_str()
    }

    fn password(&self) -> &str {
        self.password.as_str()
    }
}

impl fmt::Debug for Credentials {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Credentials")
            .field("account", &"[REDACTED]")
            .field("password", &"[REDACTED]")
            .finish()
    }
}

/// Read the installed zone geometry for a boundary entered by ordinary motion.
/// Only a trusted asset reader should supply this policy.
pub trait InstalledZoneBoundaries: fmt::Debug + Send + Sync {
    /// The standing offset for the admitted player's installed model, when known.
    fn underworld_stand(
        &self,
        _player: &eq_network_game::world::PlayerState,
        _classic_reduced: bool,
    ) -> Option<f32> {
        None
    }

    /// Return the boundary entered between two accepted player positions in
    /// the admitted zone. Missing or unreadable geometry returns no route.
    fn entered(
        &self,
        zone: &str,
        from: eq_network_game::world::Position,
        to: eq_network_game::world::Position,
    ) -> Option<eq_network_game::zoning::ZoneLineDestination>;
}

/// Reads the host's incoming trade preference for an automatically entered character.
pub trait InitialPlayerTrade: fmt::Debug + Send + Sync {
    /// Gives the shared fallback before the world reports its short name, then
    /// the selected character's saved policy when that name becomes available.
    fn policy(
        &self,
        world: Option<&str>,
        character: &str,
    ) -> eq_network_game::exchange::PlayerTrade;
}

/// Connection and logging preferences.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct ClientConfig {
    /// Server family and protocol generation.
    pub protocol: ServerProtocol,
    /// Login server hostname or address.
    pub host: String,
    /// Login server UDP port.
    pub port: u16,
    /// Login credentials, redacted from diagnostics and zeroized on drop.
    pub credentials: Credentials,
    /// World-server display name selected after login; empty lists the
    /// login server's worlds for the player to choose from, which needs a
    /// command receiver.
    pub server: String,
    /// Character to enter automatically; empty requests interactive selection.
    pub character: String,
    /// Host's saved trade preference for automatic character entry.
    pub initial_player_trade: Option<std::sync::Arc<dyn InitialPlayerTrade>>,

    /// Whether decoded records retain raw packet representations.
    pub include_raw: bool,
    /// None logs every channel; an empty set logs no decoded chat.
    pub channels: Option<HashSet<ChannelName>>,
    /// Delay before starting a fresh session after a recoverable failure.
    pub reconnect_delay: Duration,
    /// Limit login, world and zone connections to loopback, private, link-local
    /// or shared IPv4 space. The address alone does not authenticate the peer.
    /// A session offers the same with it or without, but for what could harm
    /// another's server and so needs it: stock `EQEmu`'s task requests, which
    /// can crash a zone, and the test command `TargetCommand::DepopLocalNpc`.
    pub local_only: bool,
    /// What the session eats and drinks on its own for a hungry or thirsty
    /// player; by default nothing with modifiers.
    pub auto_eat: eq_network_game::food::AutoEat,
    /// Startup preference for automatic replies to server-driven P99 list
    /// presence polls. Disabled by default. Returning to character selection
    /// restores this preference. [`eq_network_game::settings::SettingCommand::ListPolls`] changes
    /// it for the current character across zones and cancels an owed reply
    /// on disable. Replies wait 3..=60 seconds as application policy; that
    /// delay is not native timing or evidence of server acceptance. Joining
    /// a list remains a separate player action.
    pub answer_list_polls: bool,
    /// The server filters the character starts with: sent at every zone-in
    /// until [`eq_network_game::settings::SettingCommand::ServerFilters`] changes them for the
    /// current character. Returning to character selection restores these.
    /// The default is the packet each generation's client is known to send
    /// ([`eq_network_game::filters`]).
    pub server_filters: eq_network_game::filters::ServerFilters,
    /// The host's machine, for the weekly report the official client
    /// makes to the world (see [`eq_network_game::sysinfo`]): the saved
    /// time of the last report, and the machine as the host measures it
    /// when one is due. `None`, the default, reports nothing: a host that
    /// does not measure its machine, or runs a server type never watched
    /// sending the report, stays as silent as it always has been.
    ///
    /// [`eq_network_game::sysinfo`]: eq_network_game::sysinfo::Machine
    pub sysinfo: Option<std::sync::Arc<dyn eq_network_game::sysinfo::Machine>>,
    /// Optional host lookup for observed Titanium vision buffs. Without installed
    /// mechanics ordinary invisibility remains gated as it was before.
    pub sight_catalog: Option<std::sync::Arc<dyn eq_network_game::vision::SightCatalog>>,
    /// Ends the zone session's wait when the host queues a command, so the
    /// command is taken at once. Without one a command is taken at the next
    /// packet or after at most 50 ms.
    pub wake: Option<Wake>,
    /// Installed WLD boundaries for P99's local pads. The current server
    /// admission and any indexed server route still control resolution.
    pub installed_zone_boundaries: Option<std::sync::Arc<dyn InstalledZoneBoundaries>>,
    /// The `EQMac` program's language minimum levels, read from the
    /// installed program and checked ([`LanguageLevels::checked`]). TAKP and
    /// Quarm train languages only with it (6.597); other server types ignore
    /// it.
    ///
    /// [`LanguageLevels::checked`]: eq_network_game::training::LanguageLevels::checked
    pub installed_language_levels: Option<eq_network_game::training::LanguageLevels>,
}

impl ClientConfig {
    /// Whether a session may send what could harm the server it is on, such
    /// as a request that can crash a zone: only where the login is limited to
    /// the player's own network, so that no one else's server is at risk. This
    /// is about the harm, not about what is tested yet, so a live check
    /// doesn't lift it.
    pub(super) const fn may_risk_the_server(&self) -> bool {
        self.local_only
    }

    /// Configure a character with the default login endpoint and all chat channels.
    pub fn new(
        user: impl Into<String>,
        pass: impl Into<String>,
        server: impl Into<String>,
        character: impl Into<String>,
    ) -> Self {
        Self::for_protocol(ServerProtocol::Project1999, user, pass, server, character)
    }

    /// Configure a character with a protocol's normal login endpoint.
    pub fn for_protocol(
        protocol: ServerProtocol,
        user: impl Into<String>,
        pass: impl Into<String>,
        server: impl Into<String>,
        character: impl Into<String>,
    ) -> Self {
        let (host, port) = protocol.default_endpoint();
        Self {
            protocol,
            host: host.into(),
            port,
            credentials: Credentials::new(user, pass),
            server: server.into(),
            character: character.into(),
            initial_player_trade: None,
            include_raw: false,
            channels: None,
            reconnect_delay: Duration::from_secs(30),
            local_only: false,
            auto_eat: eq_network_game::food::AutoEat::default(),
            answer_list_polls: false,
            server_filters: eq_network_game::filters::ServerFilters::default(),
            sysinfo: None,
            sight_catalog: None,
            wake: None,
            installed_zone_boundaries: None,
            installed_language_levels: None,
        }
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            !self.host.is_empty() && !self.host.contains('\0'),
            "required connection fields must be nonempty and contain no NUL"
        );
        ensure!(
            !self.server.contains('\0'),
            "server name must contain no NUL"
        );
        for value in [self.credentials.account(), self.credentials.password()] {
            ensure!(
                !value.is_empty() && !value.contains('\0'),
                "required credentials must be nonempty and contain no NUL"
            );
        }
        ensure!(self.port != 0, "login port must be nonzero");
        // EQMac's login packs both into 20-byte fields (`login/eqmac.rs`).
        // A generation with no login is refused here, before any socket opens.
        match GameDialect::from(self.protocol) {
            GameDialect::Titanium => {}
            GameDialect::EqMac => ensure!(
                self.credentials.account().len() < 20 && self.credentials.password().len() < 20,
                "EQMac login fields must fit in 19 bytes"
            ),
            GameDialect::Rof2 => anyhow::bail!(eq_network_game::ROF2_REFUSAL),
        }
        self.server_filters
            .check(GameDialect::from(self.protocol))
            .context("server filters")?;
        ensure!(
            self.character.len() < 64 && !self.character.contains('\0'),
            "character name exceeds protocol field size"
        );
        ensure!(
            self.reconnect_delay >= Duration::from_secs(10),
            "reconnect delay must be at least 10 seconds"
        );
        Ok(())
    }

    /// Return whether a decoded communication should be delivered to the caller.
    #[must_use]
    pub fn logs(&self, event: &ChatEvent) -> bool {
        self.channels
            .as_ref()
            .is_none_or(|channels| channels.contains(&event.channel_name))
    }
}

/// Host-provided metadata for the V62 validation packet. Each field must fit
/// within 15 UTF-8 bytes; the engine uppercases hostname before checking its size.
#[derive(Clone)]
#[non_exhaustive]
pub struct ClientIdentity {
    /// Short device hostname announced during P99 validation.
    pub hostname: String,
    /// Short operating-system username announced during P99 validation.
    pub username: String,
}

impl ClientIdentity {
    /// Construct host metadata for the P99 validation packet.
    pub fn new(hostname: impl Into<String>, username: impl Into<String>) -> Self {
        Self {
            hostname: hostname.into(),
            username: username.into(),
        }
    }
}

/// Cooperative shutdown, shared between the session worker and its owner.
#[derive(Clone, Debug, Default)]
pub struct CancellationToken(Arc<AtomicBool>);

impl CancellationToken {
    /// Request shutdown. A cancelled token remains cancelled; use a new one to reconnect.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    #[must_use]
    /// Return whether cooperative shutdown has been requested.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    fn flag(&self) -> &AtomicBool {
        &self.0
    }
}

impl From<Arc<AtomicBool>> for CancellationToken {
    /// Adopt an existing shutdown flag, for example one registered with a signal handler.
    fn from(flag: Arc<AtomicBool>) -> Self {
        Self(flag)
    }
}

/// Why a run ended without finishing: what [`Client::run`] and
/// [`Client::run_with_commands`] return. A host matches on it to choose its
/// words, or whether to log in again, and never has to downcast or read a
/// sentence. Every variant's `Display` is free of credentials.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RunError {
    /// The login server confirmed a rejection that reconnecting cannot
    /// resolve. It is never retried.
    #[error(transparent)]
    Login(LoginError),
    /// The zone handshake completed, but the player snapshot could not be
    /// decoded. It is never retried.
    #[error(transparent)]
    PlayerAdmission(PlayerAdmissionError),
    /// The host's event handler returned this error. The run ends without
    /// reconnecting and without calling the handler again.
    #[error("deliver client event: {0}")]
    Handler(#[source] anyhow::Error),
    /// The server ended the modern session, and reconnecting is off or its
    /// attempts are spent.
    #[error(transparent)]
    Terminated(SessionTermination),
    /// The connection, the protocol or the run's configuration failed, and
    /// reconnecting is off or its attempts are spent. Its words say how.
    #[error(transparent)]
    Failed(anyhow::Error),
}

impl RunError {
    /// Sorts the one error the session's inside carries into what the host
    /// is told. This is the only place the crate asks an error what it is
    /// on the host's behalf.
    fn of(error: anyhow::Error) -> Self {
        let error = match error.downcast::<EventDeliveryError>() {
            Ok(delivery) => return Self::Handler(delivery.0),
            Err(error) => error,
        };
        let error = match error.downcast::<LoginError>() {
            Ok(login) => return Self::Login(login),
            Err(error) => error,
        };
        let error = match error.downcast::<PlayerAdmissionError>() {
            Ok(admission) => return Self::PlayerAdmission(admission),
            Err(error) => error,
        };
        match error.downcast::<SessionTermination>() {
            Ok(termination) => Self::Terminated(termination),
            Err(error) => Self::Failed(error),
        }
    }
}

/// A confirmed login rejection that cannot be resolved by reconnecting.
/// [`Client::run`] returns it as [`RunError::Login`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum LoginError {
    /// The login server rejected the account/password pair.
    InvalidCredentials,
}

impl fmt::Display for LoginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidCredentials => f.write_str("Login account or password was rejected"),
        }
    }
}

impl std::error::Error for LoginError {}

/// The zone handshake completed, but the player snapshot could not be decoded.
/// [`Client::run_with_commands`] returns it as [`RunError::PlayerAdmission`]
/// before gameplay can begin.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlayerAdmissionError;

impl fmt::Display for PlayerAdmissionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("The zone connected, but your character data could not be read")
    }
}

impl std::error::Error for PlayerAdmissionError {}

/// Limits for one run; transient failures reconnect until cancellation by default.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct RunOptions {
    /// Reconnect after transient session failures, including modern peer
    /// termination. Each retry is a fresh login after the configured delay.
    pub reconnect: bool,
    /// How many fresh logins in a row may follow transient failures before
    /// the last failure is returned: 5 by default (our bound, 6.534; no read
    /// or server source gives one). The count starts again once a run has
    /// stayed in its zone for at least the reconnect delay. 0 reconnects
    /// never, as `reconnect: false` does.
    pub reconnect_attempts: u32,
    /// Stop after character selection without opening the zone connection.
    pub world_only: bool,
    /// Optional maximum time in the zone, including zone admission.
    pub zone_duration: Option<Duration>,
}

impl Default for RunOptions {
    fn default() -> Self {
        Self {
            reconnect: true,
            reconnect_attempts: 5,
            world_only: false,
            zone_duration: None,
        }
    }
}

/// Coarse connection state for health checks and user interfaces.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ConnectionState {
    /// A fresh login attempt is in progress.
    Connecting,
    /// An active zone connection. A record-only run can reach this state
    /// without a usable player snapshot.
    Connected,
    /// A zone handoff is in progress.
    Zoning,
    /// The current network session ended.
    Disconnected,
    /// The client stopped after cancellation or a non-reconnecting run.
    Stopped,
}

/// Periodic session state suitable for a UI status indicator or health adapter.
#[derive(Clone, Debug, Serialize)]
#[non_exhaustive]
pub struct SessionStatus {
    /// Current coarse connection state.
    pub state: ConnectionState,
    /// Unix timestamp when the status was emitted.
    pub timestamp: i64,
    /// Opaque numeric attempt identity, matching spell-table event context.
    /// Connecting establishes an actual start; world/zone transports retain it.
    /// Imported/display-only statuses can lack this authority.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<u64>,
    /// Display/logging label for the attempt. Use `run_id` for typed identity.
    pub session_id: String,
    /// Current short zone name, if known.
    pub zone: String,
    /// Number of communication records received in this attempt.
    pub messages: u64,
    /// Number of application packets received in this attempt.
    pub packets: u64,
    /// Successful player-position application-packet submissions in this run.
    /// Proposals, encoding, gated reports, failures and transport retransmits
    /// do not increment it. None means this status has no such observation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub movement_packets_sent: Option<u64>,
    /// Seconds since the last valid server datagram, if a session is active.
    pub last_received_seconds: Option<u64>,
    /// The connection's round trip times when the status was made, for
    /// `/netstats`; None where the session has no connection that measures
    /// them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ping: Option<eq_network_transport::PingTimes>,
}

impl SessionStatus {
    /// Create a display-only status snapshot. The label does not establish
    /// numeric attempt identity; use [`Self::with_run_id`] when it is known.
    #[must_use]
    pub fn new(state: ConnectionState, session_id: impl Into<String>) -> Self {
        Self {
            state,
            timestamp: unix_seconds(jiff::Timestamp::now()),
            run_id: None,
            session_id: session_id.into(),
            zone: String::new(),
            messages: 0,
            packets: 0,
            movement_packets_sent: None,
            last_received_seconds: None,
            ping: None,
        }
    }

    /// Attach an explicitly known numeric attempt identity without deriving
    /// it from the display label. Network-produced statuses always carry it.
    #[must_use]
    pub const fn with_run_id(mut self, run_id: u64) -> Self {
        self.run_id = Some(run_id);
        self
    }

    /// Replace the timestamp, primarily for imported or synthetic events.
    #[must_use]
    pub const fn with_timestamp(mut self, timestamp: i64) -> Self {
        self.timestamp = timestamp;
        self
    }

    /// Attach the current short zone name.
    #[must_use]
    pub fn with_zone(mut self, zone: impl Into<String>) -> Self {
        self.zone = zone.into();
        self
    }

    /// Attach current communication and application-packet counters.
    #[must_use]
    pub const fn with_counters(mut self, messages: u64, packets: u64) -> Self {
        self.messages = messages;
        self.packets = packets;
        self
    }

    /// Attach whole seconds since the last valid server datagram.
    #[must_use]
    pub const fn with_last_received(mut self, seconds: Option<u64>) -> Self {
        self.last_received_seconds = seconds;
        self
    }

    /// Attach the connection's round trip times.
    #[must_use]
    pub const fn with_ping(mut self, ping: Option<eq_network_transport::PingTimes>) -> Self {
        self.ping = ping;
        self
    }
}

/// A recognized communication opcode whose body could not be decoded.
#[derive(Clone, Debug, Serialize)]
#[non_exhaustive]
pub struct DecodeError {
    #[serde(rename = "type")]
    kind: &'static str,
    /// Raw application opcode.
    pub opcode: u16,
    /// Hex-encoded packet body retained for diagnosis.
    pub payload_hex: String,
    /// Decoder error without credentials or packet secrets.
    pub error: String,
}

impl DecodeError {
    /// Create a structured failure for one recognized communication packet.
    #[must_use]
    pub fn new(opcode: u16, payload_hex: impl Into<String>, error: impl Into<String>) -> Self {
        Self {
            kind: "decode_error",
            opcode,
            payload_hex: payload_hex.into(),
            error: error.into(),
        }
    }
}

/// Preserves the existing flat `chat/decode_error` JSON representation.
#[derive(Clone, Debug, Serialize)]
#[serde(untagged)]
#[non_exhaustive]
pub enum RecordEvent {
    /// Successfully decoded communication.
    Chat(ChatEvent),
    /// Communication packet that failed validation or decoding.
    DecodeError(DecodeError),
}

/// An owned communication record that can cross a thread or UI boundary.
#[derive(Clone, Debug, Serialize)]
#[non_exhaustive]
pub struct Record {
    /// RFC 3339 receive timestamp.
    pub timestamp: String,
    /// Selected world-server display name.
    pub server: String,
    /// Logged-in character name.
    pub character: String,
    /// Current short zone name.
    pub zone: String,
    /// Process-level session identifier.
    pub session_id: String,
    /// Monotonic record number within the session.
    pub message_id: u64,
    /// Decoded communication or decode failure.
    #[serde(flatten)]
    pub event: RecordEvent,
}

impl Record {
    /// Create a communication record with the current UTC receive time.
    #[must_use]
    pub fn new(
        server: impl Into<String>,
        character: impl Into<String>,
        zone: impl Into<String>,
        session_id: impl Into<String>,
        message_id: u64,
        event: RecordEvent,
    ) -> Self {
        Self {
            timestamp: RECORD_TIMESTAMP.timestamp_to_string(&jiff::Timestamp::now()),
            server: server.into(),
            character: character.into(),
            zone: zone.into(),
            session_id: session_id.into(),
            message_id,
            event,
        }
    }

    /// Replace the receive timestamp, primarily for imported or synthetic records.
    #[must_use]
    pub fn with_timestamp(mut self, timestamp: impl Into<String>) -> Self {
        self.timestamp = timestamp.into();
        self
    }
}

/// Ordered connection milestones, from the start of an attempt to zone admission.
/// These describe completed protocol work, not elapsed time or packet counts.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ConnectionStage {
    /// Opening the login-server transport.
    ConnectingLogin,
    /// Sending credentials and waiting for authentication.
    Authenticating,
    /// Requesting the login server's worlds and choosing one: the
    /// configured world, or the player's choice from the list.
    SelectingServer,
    /// Opening and authenticating the world-server transport.
    ConnectingWorld,
    /// Requesting and selecting the configured character.
    SelectingCharacter,
    /// Opening the assigned zone-server transport.
    ConnectingZone,
    /// Receiving character and zone initialization data.
    LoadingCharacter,
    /// Completing final zone admission acknowledgements.
    EnteringWorld,
    /// The player snapshot and staged world events have been delivered.
    Ready,
    /// The zone handshake completed without a usable player snapshot. A
    /// record-only run continues to receive communications from this zone.
    Recording,
}

mod transport_freshness;
pub use transport_freshness::{ReceiveClock, TransportFreshness};

/// Owned output produced by the native session engine.
///
/// Exhaustive on purpose, as [`crate::world::WorldEvent`] is: a host should
/// decide what to do with every kind of output.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum ClientEvent {
    /// World state for graphical clients; contains no login or profile secrets.
    World(crate::world::WorldEvent),
    /// On-demand diagnostic boundary; not movement admission or a wire report.
    MovementPacketSnapshot {
        /// Exact current zone admission which answered the request.
        session_id: u64,
        /// Echoed host correlation identity.
        request_id: u64,
        /// Typed worker-attempt identity, never inferred from a display label.
        run_id: u64,
        /// Successful player-position transport submissions in that attempt.
        sent: u64,
        /// Monotonic worker observation time, shared only within this process.
        #[serde(skip)]
        observed: Instant,
        /// Wall-clock milliseconds for logs; not an elapsed-time authority.
        unix_timestamp_ms: i64,
    },
    /// Periodic health and connection status.
    Status(SessionStatus),
    /// Completed connection milestone.
    Progress(ConnectionStage),
    /// Decoded communication record.
    Record(Box<Record>),
    /// A server message the session dropped or could not read: the first
    /// of its kind in a stage at once, repeats counted and told at most
    /// every ten seconds and when the stage ends ([`Gap`]).
    Gap(Box<Gap>),
    /// Numeric progress while answering a real server file-integrity request.
    /// None clears the temporary presentation; it never indicates acceptance.
    FilesChecking(Option<crate::assets::AssetProgress>),
    /// Credential-safe operational diagnostic.
    Diagnostic(String),
    /// Transient failure followed by a scheduled fresh session.
    Reconnecting {
        /// Credential-safe failure text.
        error: String,
        /// Delay before the next attempt.
        delay_seconds: u64,
        /// Which fresh login in a row this will be, from 1.
        attempt: u32,
        /// How many in a row may follow ([`RunOptions::reconnect_attempts`]).
        attempts: u32,
    },
    /// A command the host queued that the session took and will not carry
    /// out: queued before a fresh login, so that nothing asked for in the
    /// ended session acts in the next one, or while the player was choosing
    /// a world or character and no choice from the list shown. It names the
    /// command's kind and why, never its contents.
    CommandDropped {
        /// The command's kind ([`ClientCommand::name`]).
        command: &'static str,
        /// Why it was dropped, in our words.
        reason: String,
    },
}

/// A reusable native client. The caller owns the worker thread and event storage.
pub struct Client {
    config: ClientConfig,
    identity: ClientIdentity,
    assets: Box<dyn AssetSource>,
    transport_freshness: Option<transport_freshness::Observer>,
}

impl Client {
    /// Whether the selected server policy asks the host to estimate NPC
    /// consider difficulty from the classic level scale. All current policies
    /// display the received color. This setting does not change the reply.
    #[must_use]
    pub fn consider_npcs_by_level(&self) -> bool {
        session::consider_npcs_by_level(self.config.protocol)
    }

    /// How the selected server's chat handler grows Titanium item links
    /// before its own buffer limit. None means no extra host-side budget.
    #[must_use]
    pub fn titanium_chat_link_expansion(&self) -> Option<eq_network_game::chat::LinkExpansion> {
        session::titanium_chat_link_expansion(self.config.protocol)
    }

    /// Item placement rules used by the selected server's inventory owner.
    /// Available before connection so host projections use the same policy.
    /// None means the server type does not provide inventory movement.
    #[must_use]
    pub fn inventory_move_rules(&self) -> Option<eq_network_game::inventory::MoveRules> {
        session::inventory_move_rules(self.config.protocol)
    }

    /// The installed-spell provider required by the same selected server
    /// policy that emits spell-table facts. Available before connection so
    /// hosts need no protocol-name branch or first-packet latch.
    #[must_use]
    pub fn spell_table_policy(&self) -> ProviderPolicy {
        session::spell_tables::provider_policy(self.config.protocol)
    }

    /// Validate settings and use the checksum inventory bundled with the crate.
    ///
    /// # Errors
    ///
    /// Returns an error when configuration, identity metadata, or the bundled
    /// asset inventory is invalid.
    pub fn new(config: ClientConfig, mut identity: ClientIdentity) -> Result<Self> {
        config.validate()?;
        identity.hostname = identity.hostname.to_uppercase();
        for value in [&identity.hostname, &identity.username] {
            ensure!(
                !value.is_empty() && value.len() < 16 && !value.contains('\0'),
                "client identity fields must contain 1 to 15 bytes and no NUL"
            );
        }
        Ok(Self {
            config,
            identity,
            assets: Box::new(Assets::bundled()?),
            transport_freshness: None,
        })
    }

    /// Observe the live zone transport clock outside the ordinary event handler.
    /// The synchronous observer must be cheap, nonblocking and never panic.
    /// It should only replace a latest value in a worker-bound cell; worker teardown
    /// must clear that cell independently on panic or completion.
    #[must_use]
    pub fn with_transport_freshness(
        mut self,
        observer: std::sync::Arc<dyn Fn(TransportFreshness) + Send + Sync>,
    ) -> Self {
        self.transport_freshness = Some(observer);
        self
    }

    /// Supply installed vision mechanics for the selected Titanium spell provider.
    #[must_use]
    pub fn with_sight_catalog(
        mut self,
        catalog: std::sync::Arc<dyn eq_network_game::vision::SightCatalog>,
    ) -> Self {
        self.config.sight_catalog = Some(catalog);
        self
    }

    /// Let the host end the zone session's wait as it queues a command:
    /// keep a clone of `wake`, or send through a [`CommandSender`] made
    /// with one.
    #[must_use]
    pub fn with_wake(mut self, wake: Wake) -> Self {
        self.config.wake = Some(wake);
        self
    }

    /// Replace the bundled checksum inventory with an application-supplied one.
    ///
    /// # Errors
    ///
    /// Returns an error when the supplied inventory lacks required spell data.
    pub fn with_assets(mut self, assets: Assets) -> Result<Self> {
        assets.spells()?;
        self.assets = Box::new(assets);
        Ok(self)
    }

    /// Resolve installed-file checks only when a server requests them.
    ///
    /// On every server, P99 included, a requested file whose size and
    /// modification time match the cache in `settings`
    /// ([`CHECKSUM_CACHE_FILE`](crate::assets::CHECKSUM_CACHE_FILE)) is answered
    /// from the cache. The cache cannot see a same-size edit with a restored
    /// modification time; a refusal invalidates that challenge's files, and the
    /// next login rereads them. Without `settings` every requested file is read.
    #[must_use]
    pub fn with_installed_assets(
        mut self,
        directory: std::path::PathBuf,
        settings: Option<&std::path::Path>,
    ) -> Self {
        self.assets = Box::new(InstalledAssets::cached(directory, settings));
        self
    }

    /// Connect and deliver events synchronously until completion or cancellation.
    /// Run on a worker thread and keep the handler fast (typically enqueue events).
    /// A confirmed credential rejection returns [`RunError::Login`] without reconnecting.
    /// A handler error terminates the run, without reconnecting or invoking it again.
    /// If a zone handshake completes without a usable player snapshot, the
    /// run can continue receiving records with [`ConnectionStage::Recording`].
    /// Network waits and retry delays observe cancellation; system DNS resolution
    /// remains a blocking platform call. Sessions close when the run unwinds.
    ///
    /// # Errors
    ///
    /// Returns [`RunError::Login`] for rejected credentials,
    /// [`RunError::Handler`] with the handler's own error,
    /// [`RunError::Terminated`] when the server ended the session, and
    /// [`RunError::Failed`] for the connection, the protocol or the run's
    /// configuration.
    pub fn run(
        &self,
        cancel: &CancellationToken,
        options: RunOptions,
        mut handler: impl FnMut(ClientEvent) -> Result<()>,
    ) -> Result<(), RunError> {
        self.run_inner(cancel, options, None, &mut handler)
            .map_err(RunError::of)
    }

    /// Connect and process commands from a nonblocking host-owned queue.
    /// Before the zone admits the player, the queue answers the lists the
    /// session sends: the login server's worlds, when no world is
    /// configured, and the world's characters, when no character is. While
    /// such a list waits for its choice, any other command is dropped and
    /// told as [`ClientEvent::CommandDropped`]; otherwise commands wait for
    /// zone admission. Before each fresh
    /// login of a reconnect, every command still queued is dropped unread
    /// and told as [`ClientEvent::CommandDropped`]; a command sent once that
    /// login says `ConnectionState::Connecting` is read by it. A failed
    /// player admission, a confirmed login rejection and the end of the
    /// reconnect count leave pending commands in this host-owned receiver.
    /// Start a fresh queue for a separate run so unscoped commands such as
    /// `SendChat` cannot carry over. Dropping every sender disables input.
    ///
    /// # Errors
    ///
    /// Returns [`RunError::Login`] for rejected credentials or
    /// [`RunError::PlayerAdmission`] if the zone handshake completed without
    /// a usable player snapshot. Neither is retried. The others are as
    /// [`Self::run`] returns them.
    pub fn run_with_commands(
        &self,
        cancel: &CancellationToken,
        options: RunOptions,
        commands: &Receiver<ClientCommand>,
        mut handler: impl FnMut(ClientEvent) -> Result<()>,
    ) -> Result<(), RunError> {
        self.run_inner(cancel, options, Some(commands), &mut handler)
            .map_err(RunError::of)
    }

    fn run_inner(
        &self,
        cancel: &CancellationToken,
        options: RunOptions,
        commands: Option<&Receiver<ClientCommand>>,
        handler: &mut dyn FnMut(ClientEvent) -> Result<()>,
    ) -> Result<()> {
        let mut events = Events::new(&self.config, handler);
        events.set_transport_freshness(self.transport_freshness.clone());
        ensure!(
            !self.config.server.is_empty() || commands.is_some(),
            "choosing a world from the server list requires a command receiver"
        );
        ensure!(
            !self.config.character.is_empty() || commands.is_some() || options.world_only,
            "interactive character selection requires a command receiver"
        );
        let mut attempt = 0;
        loop {
            if cancel.is_cancelled() {
                return events.status(ConnectionState::Stopped, 0, None, None);
            }
            if attempt > 0 {
                drop_queued(commands, &mut events)?;
            }
            events.reset();
            events.status(ConnectionState::Connecting, 0, None, None)?;
            events.send(ClientEvent::Progress(ConnectionStage::ConnectingLogin))?;
            let result = session::run(
                &self.config,
                &self.identity,
                self.assets.as_ref(),
                cancel,
                &options,
                commands,
                &mut events,
            );
            if result
                .as_ref()
                .is_err_and(anyhow::Error::is::<EventDeliveryError>)
            {
                return result;
            }
            if result.is_ok() || cancel.is_cancelled() {
                return events.status(ConnectionState::Stopped, 0, None, None);
            }
            events.status(ConnectionState::Disconnected, 0, None, None)?;
            let fatal = result
                .as_ref()
                .is_err_and(|error| error.is::<LoginError>() || error.is::<PlayerAdmissionError>());
            let Some(next) = next_attempt(
                attempt,
                &options,
                events.ready.map(|ready| ready.elapsed()),
                self.config.reconnect_delay,
                fatal,
            ) else {
                // The queue stays the host's, as with reconnect off.
                return result;
            };
            attempt = next;
            events.send(ClientEvent::Reconnecting {
                error: format!("{:#}", result.unwrap_err()),
                delay_seconds: self.config.reconnect_delay.as_secs(),
                attempt,
                attempts: options.reconnect_attempts,
            })?;
            let retry = Instant::now()
                .checked_add(self.config.reconnect_delay)
                .context("reconnect delay exceeds clock range")?;
            while Instant::now() < retry && !cancel.is_cancelled() {
                std::thread::sleep(
                    retry
                        .saturating_duration_since(Instant::now())
                        .min(Duration::from_millis(200)),
                );
            }
        }
    }
}

/// Which fresh login in a row comes next after a failed run, or none: the
/// run ends with reconnect off, after a confirmed rejection, or once
/// `reconnect_attempts` have followed in a row (6.534). A run that stayed in
/// its zone for at least the reconnect delay starts the count again; one
/// admitted and dropped at once does not, so the cap still bounds it.
fn next_attempt(
    attempt: u32,
    options: &RunOptions,
    in_zone: Option<Duration>,
    delay: Duration,
    fatal: bool,
) -> Option<u32> {
    let attempt = if in_zone.is_some_and(|stayed| stayed >= delay) {
        0
    } else {
        attempt
    };
    (options.reconnect && !fatal && attempt < options.reconnect_attempts).then_some(attempt + 1)
}

/// Drops, unread, every command the host queued before a fresh login,
/// telling each one's kind: none was made for the next login's screens or
/// admission (6.534). This is the one point where the queue is drained,
/// just before the fresh login says `ConnectionState::Connecting`; a
/// command sent after that is read by the new login, even one composed
/// before the host saw `Reconnecting`, so hosts should prefer the
/// admission-scoped forms such as `SendChatInAdmission`.
fn drop_queued(commands: Option<&Receiver<ClientCommand>>, events: &mut Events<'_>) -> Result<()> {
    let Some(commands) = commands else {
        return Ok(());
    };
    while let Ok(command) = commands.try_recv() {
        events.drop_command(
            &command,
            "The connection was lost before it was sent; ask again once back in.",
        )?;
    }
    Ok(())
}

#[derive(Debug)]
struct EventDeliveryError(anyhow::Error);

impl fmt::Display for EventDeliveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "deliver client event: {}", self.0)
    }
}

impl std::error::Error for EventDeliveryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.0.as_ref())
    }
}

struct Events<'a> {
    config: &'a ClientConfig,
    handler: &'a mut dyn FnMut(ClientEvent) -> Result<()>,
    session_id: String,
    zone: String,
    messages: u64,
    movement_packets_sent: u64,
    /// The world played on: the configured one, or the player's choice.
    server: String,
    character: String,
    /// Typed spell-table ordering across this attempt's world/zone connections.
    spell_tables: session::spell_tables::Sequence,
    /// Tracks the delivered view used by local liquid damage proposals.
    liquid_inputs: session::hazards::Observations,
    /// The stage under way, and what it has left unread.
    gaps: gaps::Tally,
    /// The packet being read, until it is known what became of it.
    packet: Option<gaps::OpenPacket>,
    /// When this run's zone admitted the player, if it did.
    ready: Option<Instant>,
    /// Whether this attempt already sampled Titanium's unread rules tail.
    rules_tail_sampled: bool,
    freshness: transport_freshness::Projection,
}

impl<'a> Events<'a> {
    fn new(
        config: &'a ClientConfig,
        handler: &'a mut dyn FnMut(ClientEvent) -> Result<()>,
    ) -> Self {
        Self {
            config,
            handler,
            session_id: String::new(),
            zone: String::new(),
            messages: 0,
            movement_packets_sent: 0,
            server: config.server.clone(),
            character: config.character.clone(),
            spell_tables: session::spell_tables::Sequence::new(rand::random()),
            liquid_inputs: session::hazards::Observations::default(),
            gaps: gaps::Tally::default(),
            packet: None,
            ready: None,
            rules_tail_sampled: false,
            freshness: transport_freshness::Projection::default(),
        }
    }

    fn set_transport_freshness(&mut self, observer: Option<transport_freshness::Observer>) {
        self.freshness.retire();
        self.freshness = transport_freshness::Projection::new(self.spell_tables.run_id(), observer);
    }

    fn deliver(&mut self, event: ClientEvent) -> Result<()> {
        if let Err(error) = (self.handler)(event) {
            self.freshness.retire();
            return Err(EventDeliveryError(error).into());
        }
        Ok(())
    }

    fn reset(&mut self) {
        let run_id = rand::random::<u64>();
        self.freshness.reset(run_id);
        self.session_id = format!("{run_id:016x}");
        self.spell_tables = session::spell_tables::Sequence::new(run_id);
        self.liquid_inputs = session::hazards::Observations::default();
        self.gaps = gaps::Tally::default();
        self.packet = None;
        self.ready = None;
        self.rules_tail_sampled = false;
        self.zone.clear();
        self.messages = 0;
        self.movement_packets_sent = 0;
        self.server.clone_from(&self.config.server);
        self.character.clone_from(&self.config.character);
    }

    fn send(&mut self, event: ClientEvent) -> Result<()> {
        if matches!(
            &event,
            ClientEvent::World(crate::world::WorldEvent::ZoneTransfer(_))
        ) {
            self.freshness.retire();
        }
        if matches!(event, ClientEvent::Progress(ConnectionStage::Ready)) {
            self.ready.get_or_insert_with(Instant::now);
        }
        let revision = self.liquid_inputs.observe(&event);
        self.deliver(event)?;
        if let Some(revision) = revision {
            self.deliver(ClientEvent::World(revision))?;
        }
        Ok(())
    }

    fn diagnostic(&mut self, message: String) -> Result<()> {
        self.send(ClientEvent::Diagnostic(message))
    }

    /// Starts a stage of the session, telling first what the last one
    /// still had to tell of what it left unread. Its gaps name no zone
    /// until a zone stage's zone has named itself ([`Self::name_zone`]).
    fn begin_stage(&mut self, stage: GapStage) -> Result<()> {
        self.end_stage()?;
        self.packet = None;
        self.gaps.stage = stage;
        self.gaps.zone_named = false;
        Ok(())
    }

    /// Keeps the short name the zone being entered gives itself.
    fn name_zone(&mut self, name: &str) {
        name.clone_into(&mut self.zone);
        self.gaps.zone_named = true;
    }

    /// Tells what the stage under way still has to tell of what it left
    /// unread.
    fn end_stage(&mut self) -> Result<()> {
        for gap in self.gaps.drain() {
            self.send(ClientEvent::Gap(Box::new(gap)))?;
        }
        Ok(())
    }

    /// Counts a server message the stage under way left unread, telling of
    /// it when it is the first of its kind, or the repeats are due.
    fn gap(
        &mut self,
        opcode: u16,
        name: Option<&'static str>,
        body: &[u8],
        kind: GapKind,
    ) -> Result<()> {
        self.record_gap(opcode, name, body.len(), Some(body), kind)
    }

    /// Counts a message left unread by its opcode and length only: the
    /// record keeps no sample of its body, as for the chat server's mail and
    /// lists, whose bodies are the player's own.
    fn gap_unsampled(
        &mut self,
        opcode: u16,
        name: Option<&'static str>,
        length: usize,
        kind: GapKind,
    ) -> Result<()> {
        self.record_gap(opcode, name, length, None, kind)
    }

    fn record_gap(
        &mut self,
        opcode: u16,
        name: Option<&'static str>,
        length: usize,
        body: Option<&[u8]>,
        kind: GapKind,
    ) -> Result<()> {
        let at = Instant::now();
        let gap = Gap {
            stage: self.gaps.stage,
            dialect: self.config.protocol.into(),
            server: self.config.protocol,
            zone: match self.gaps.stage {
                GapStage::Zone if self.gaps.zone_named => self.zone.clone(),
                GapStage::Login | GapStage::World | GapStage::Zone => String::new(),
            },
            opcode,
            name,
            count: 1,
            min_length: length,
            max_length: length,
            kind,
            sample: None,
        };
        if let Some(mut gap) = self.gaps.count(gap, body.unwrap_or_default(), at) {
            if body.is_none() {
                gap.sample = None;
            }
            self.send(ClientEvent::Gap(Box::new(gap)))?;
        }
        Ok(())
    }

    /// Starts reading a packet, which [`session::coverage::Unheard::tell`]
    /// judges once everything has had its chance to take it.
    fn open_packet(&mut self, opcode: u16, name: Option<&'static str>, length: usize) {
        self.packet = Some(gaps::OpenPacket {
            opcode,
            name,
            length,
            taken: false,
        });
    }

    /// Something took the packet being read, or accounted for it.
    fn take_packet(&mut self) {
        if let Some(packet) = &mut self.packet {
            packet.taken = true;
        }
    }

    /// Ends the reading of a packet; whether anything took it.
    fn close_packet(&mut self) -> bool {
        self.packet.take().is_some_and(|packet| packet.taken)
    }

    /// Counts what the packet being read says as left unused, by the
    /// packet's opcode and length only. Does nothing between packets, as for
    /// what the session itself made happen.
    fn leave(&mut self, kind: GapKind) -> Result<()> {
        let Some(packet) = &mut self.packet else {
            return Ok(());
        };
        packet.taken = true;
        let gaps::OpenPacket {
            opcode,
            name,
            length,
            ..
        } = *packet;
        self.gap_unsampled(opcode, name, length, kind)
    }

    /// Counts what the packet being read says as dropped, for this reason:
    /// fixed words, which hold nothing of what it says.
    fn dropped(&mut self, reason: &'static str) -> Result<()> {
        self.leave(GapKind::Dropped {
            reason: reason.to_owned(),
        })
    }

    /// Counts what the packet being read says as holding nothing to use, for
    /// this reason, which is no gap.
    fn skipped(&mut self, reason: &'static str) -> Result<()> {
        self.leave(GapKind::Skipped {
            reason: reason.to_owned(),
        })
    }

    /// Tells of the repeats that are due.
    fn tick_gaps(&mut self) -> Result<()> {
        for gap in self.gaps.due(Instant::now()) {
            self.send(ClientEvent::Gap(Box::new(gap)))?;
        }
        Ok(())
    }

    /// Tells the host of a command taken from its queue that nothing will
    /// carry out: by its kind alone ([`ClientEvent::CommandDropped`]), after
    /// the result a move's caller waits for.
    fn drop_command(&mut self, command: &ClientCommand, reason: &str) -> Result<()> {
        self.refuse_move(command, reason)?;
        self.send(ClientEvent::CommandDropped {
            command: command.name(),
            reason: reason.to_owned(),
        })
    }

    /// Completes a move discarded outside normal zone action routing.
    fn refuse_move(&mut self, command: &ClientCommand, reason: &str) -> Result<()> {
        if let ClientCommand::Step(stamped) = command {
            self.send(ClientEvent::World(motion_refused(stamped.stamp, reason)))?;
        }
        Ok(())
    }

    fn status(
        &mut self,
        state: ConnectionState,
        packets: u64,
        last_received_seconds: Option<u64>,
        ping: Option<eq_network_transport::PingTimes>,
    ) -> Result<()> {
        self.send(ClientEvent::Status(SessionStatus {
            state,
            timestamp: unix_seconds(jiff::Timestamp::now()),
            run_id: Some(self.spell_tables.run_id()),
            session_id: self.session_id.clone(),
            zone: self.zone.clone(),
            messages: self.messages,
            packets,
            movement_packets_sent: Some(self.movement_packets_sent),
            last_received_seconds,
            ping,
        }))
    }

    fn record(&mut self, zone: &str, event: RecordEvent) -> Result<()> {
        if let RecordEvent::Chat(chat) = &event {
            if !self.config.logs(chat) {
                return Ok(());
            }
        }
        self.messages += 1;
        self.send(ClientEvent::Record(Box::new(Record {
            timestamp: RECORD_TIMESTAMP.timestamp_to_string(&jiff::Timestamp::now()),
            server: self.server.clone(),
            character: self.character.clone(),
            zone: zone.to_owned(),
            session_id: self.session_id.clone(),
            message_id: self.messages,
            event,
        })))
    }
}

fn motion_refused(
    stamp: eq_network_game::stamp::Stamp,
    reason: &str,
) -> eq_network_game::world::WorldEvent {
    eq_network_game::world::WorldEvent::MotionAnswer(Admitted {
        session_id: stamp.session_id,
        event: MotionAnswer::Refused {
            created: stamp.created,
            reason: reason.into(),
        },
    })
}

/// Resolve once and check the address the transport will actually use.
/// Login, world and zone report refusals. The separate chat link keeps
/// its offered address private and reports only its existing link loss.
fn endpoint(
    host: &str,
    port: u16,
    local_only: bool,
    log: Option<&mut Events<'_>>,
) -> Result<std::net::SocketAddr> {
    use std::net::ToSocketAddrs;
    let address = (host, port)
        .to_socket_addrs()?
        .find(std::net::SocketAddr::is_ipv4)
        .context("no IPv4 address for server")?;
    if local_only && !is_local(address.ip()) {
        let reason = format!("local-only session refused the non-local server {address}");
        if let Some(log) = log {
            log.diagnostic(reason.clone())?;
        }
        anyhow::bail!(reason);
    }
    Ok(address)
}

/// Include shared IPv4 space (RFC 6598) used by overlays such as Tailscale.
fn is_local(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(ip) => {
            ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                || matches!(ip.octets(), [100, 64..=127, _, _])
        }
        std::net::IpAddr::V6(ip) => ip.is_loopback(),
    }
}

#[cfg(test)]
mod tests;
