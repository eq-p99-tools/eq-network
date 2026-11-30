//! Blocking, cancellable session engine for native applications and the CLI.
//!
//! The host supplies credentials and validation metadata, starts a worker, and
//! consumes events on its UI thread. It owns credential persistence and logs.
//! This example stops on a full or closed queue rather than dropping records.
//!
//! ```no_run
//! use eq_network::{chat::OutboundChat, client::{CancellationToken,
//!     Client, ClientCommand, ClientConfig, ClientIdentity, RunOptions}};
//! use std::{sync::mpsc, thread};
//!
//! # fn example() -> anyhow::Result<()> {
//! let config = ClientConfig::new("EXAMPLE_ACCOUNT", "EXAMPLE_PASSWORD",
//!     "Project 1999: Green (Velious, PvE)", "ExampleCharacter");
//! // Supply short metadata chosen by the host app (1 to 15 bytes per field).
//! let identity = ClientIdentity::new("example-device", "example-user");
//! let client = Client::new(config, identity)?;
//! let cancel = CancellationToken::default();
//! let worker_cancel = cancel.clone();
//! let (events, receiver) = mpsc::sync_channel(512);
//! let (commands, command_queue) = mpsc::sync_channel(32);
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
    /// Refuse login, world and zone servers outside this machine and its private
    /// network, so test tooling can never reach a public server.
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
            GameDialect::Rof2 => anyhow::bail!("the RoF2 client generation cannot log in yet"),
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

/// A confirmed login rejection that cannot be resolved by reconnecting.
/// Hosts can downcast the error returned by `Client::run` to present a specific message.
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
/// Returned by [`Client::run_with_commands`] before gameplay can begin.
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
    /// A command the host queued before a fresh login, dropped unread so
    /// that nothing asked for in the ended session acts in the next one.
    /// It names the command's kind and why, never its contents.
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
        })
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
    /// A confirmed credential rejection returns `LoginError` without reconnecting.
    /// A handler error terminates the run, without reconnecting or invoking it again.
    /// If a zone handshake completes without a usable player snapshot, the
    /// run can continue receiving records with [`ConnectionStage::Recording`].
    /// Network waits and retry delays observe cancellation; system DNS resolution
    /// remains a blocking platform call. Sessions close when the run unwinds.
    ///
    /// # Errors
    ///
    /// Returns a [`LoginError`] for rejected credentials and otherwise returns
    /// transport, protocol, cancellation, or event-handler errors.
    pub fn run(
        &self,
        cancel: &CancellationToken,
        options: RunOptions,
        mut handler: impl FnMut(ClientEvent) -> Result<()>,
    ) -> Result<()> {
        self.run_inner(cancel, options, None, &mut handler)
    }

    /// Connect and process commands from a nonblocking host-owned queue.
    /// Before the zone admits the player, the queue answers the lists the
    /// session sends: the login server's worlds, when no world is
    /// configured, and the world's characters, when no character is. Other
    /// commands are consumed only after zone admission. Before each fresh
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
    /// Returns a [`LoginError`] for rejected credentials or a
    /// [`PlayerAdmissionError`] if the zone handshake completed without a usable
    /// player snapshot. Neither is retried. Also returns transport, protocol,
    /// cancellation, command, or event-handler errors.
    pub fn run_with_commands(
        &self,
        cancel: &CancellationToken,
        options: RunOptions,
        commands: &Receiver<ClientCommand>,
        mut handler: impl FnMut(ClientEvent) -> Result<()>,
    ) -> Result<()> {
        self.run_inner(cancel, options, Some(commands), &mut handler)
    }

    fn run_inner(
        &self,
        cancel: &CancellationToken,
        options: RunOptions,
        commands: Option<&Receiver<ClientCommand>>,
        handler: &mut dyn FnMut(ClientEvent) -> Result<()>,
    ) -> Result<()> {
        let mut events = Events::new(&self.config, handler);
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
                return events.status(ConnectionState::Stopped, 0, None);
            }
            if attempt > 0 {
                drop_queued(commands, &mut events)?;
            }
            events.reset();
            events.status(ConnectionState::Connecting, 0, None)?;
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
                return events.status(ConnectionState::Stopped, 0, None);
            }
            events.status(ConnectionState::Disconnected, 0, None)?;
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
        events.send(ClientEvent::CommandDropped {
            command: command.name(),
            reason: "The connection was lost before it was sent; ask again once back in."
                .to_owned(),
        })?;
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
    /// When this run's zone admitted the player, if it did.
    ready: Option<Instant>,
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
            ready: None,
        }
    }

    fn reset(&mut self) {
        let run_id = rand::random::<u64>();
        self.session_id = format!("{run_id:016x}");
        self.spell_tables = session::spell_tables::Sequence::new(run_id);
        self.liquid_inputs = session::hazards::Observations::default();
        self.gaps = gaps::Tally::default();
        self.ready = None;
        self.zone.clear();
        self.messages = 0;
        self.movement_packets_sent = 0;
        self.server.clone_from(&self.config.server);
        self.character.clone_from(&self.config.character);
    }

    fn send(&mut self, event: ClientEvent) -> Result<()> {
        if matches!(event, ClientEvent::Progress(ConnectionStage::Ready)) {
            self.ready.get_or_insert_with(Instant::now);
        }
        let revision = self.liquid_inputs.observe(&event);
        (self.handler)(event).map_err(EventDeliveryError)?;
        if let Some(revision) = revision {
            (self.handler)(ClientEvent::World(revision)).map_err(EventDeliveryError)?;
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

    /// Tells of the repeats that are due.
    fn tick_gaps(&mut self) -> Result<()> {
        for gap in self.gaps.due(Instant::now()) {
            self.send(ClientEvent::Gap(Box::new(gap)))?;
        }
        Ok(())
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

/// Resolves a server to the IPv4 address both client generations use, refusing
/// one outside this machine and its private network when `local_only` is set.
fn endpoint(host: &str, port: u16, local_only: bool) -> Result<std::net::SocketAddr> {
    use std::net::ToSocketAddrs;
    let address = (host, port)
        .to_socket_addrs()?
        .find(std::net::SocketAddr::is_ipv4)
        .context("no IPv4 address for server")?;
    ensure!(
        !local_only || is_local(address.ip()),
        "local-only session refused the non-local server {address}"
    );
    Ok(address)
}

/// Loopback, private (RFC 1918) and link-local addresses.
fn is_local(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(ip) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        std::net::IpAddr::V6(ip) => ip.is_loopback(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat;
    use eq_network_game::{stamp::Stamp, zoning::LeaveCommand};

    #[test]
    fn timestamps_preserve_unix_seconds_and_millisecond_utc_records() {
        for (input, seconds, record) in [
            ("1970-01-01T00:00:00Z", 0, "1970-01-01T00:00:00.000Z"),
            (
                "1970-01-01T00:00:00.999999999Z",
                0,
                "1970-01-01T00:00:00.999Z",
            ),
            (
                "1969-12-31T23:59:59.999999999Z",
                -1,
                "1969-12-31T23:59:59.999Z",
            ),
            ("1969-12-31T23:59:59Z", -1, "1969-12-31T23:59:59.000Z"),
            (
                "1969-12-31T23:59:58.999999999Z",
                -2,
                "1969-12-31T23:59:58.999Z",
            ),
            (
                "2024-02-29T23:59:59.987654321Z",
                1_709_251_199,
                "2024-02-29T23:59:59.987Z",
            ),
            (
                "2024-03-01T08:59:59.987654321+09:00",
                1_709_251_199,
                "2024-02-29T23:59:59.987Z",
            ),
        ] {
            let at = input.parse::<jiff::Timestamp>().unwrap();
            assert_eq!(unix_seconds(at), seconds, "{input}");
            assert_eq!(RECORD_TIMESTAMP.timestamp_to_string(&at), record, "{input}");
        }
        // Whole-second flooring is valid even at the library's range limits.
        for at in [jiff::Timestamp::MIN, jiff::Timestamp::MAX] {
            assert_eq!(unix_seconds(at), at.as_second());
        }
    }

    #[test]
    fn timestamp_fields_keep_their_public_json_types() {
        let status =
            SessionStatus::new(ConnectionState::Connecting, "synthetic").with_timestamp(-1);
        assert_eq!(serde_json::to_value(status).unwrap()["timestamp"], -1);
        let record = Record::new(
            "Test Server",
            "ExampleCharacter",
            "testzone",
            "synthetic",
            1,
            RecordEvent::Chat(chat(4)),
        );
        let timestamp = &record.timestamp;
        assert_eq!(timestamp.len(), "2026-10-03T17:42:05.000Z".len());
        assert!(timestamp.ends_with('Z'));
        assert!(timestamp.parse::<jiff::Timestamp>().is_ok());
        assert_eq!(
            serde_json::to_value(&record).unwrap()["timestamp"],
            *timestamp
        );
        // Imported strings stay verbatim, as before.
        let record = record.with_timestamp("2024-03-01T08:59:59.987+09:00");
        assert_eq!(
            serde_json::to_value(record).unwrap()["timestamp"],
            "2024-03-01T08:59:59.987+09:00",
        );
    }

    #[test]
    fn installed_files_use_the_checksum_cache_on_every_server() {
        // Building a client opens no connection; nothing here reaches a server.
        for protocol in [
            ServerProtocol::Project1999,
            ServerProtocol::Quarm,
            ServerProtocol::EqEmu,
            ServerProtocol::Takp,
        ] {
            for local_only in [false, true] {
                crate::assets::cache_rows(&|directory, settings| {
                    let mut config =
                        ClientConfig::for_protocol(protocol, "ACCOUNT", "PASSWORD", "Server", "");
                    config.host = "127.0.0.1".into();
                    config.local_only = local_only;
                    Client::new(config, ClientIdentity::new("host", "user"))
                        .unwrap()
                        .with_installed_assets(directory.into(), Some(settings))
                        .assets
                });
            }
        }
    }

    #[test]
    fn local_only_sessions_refuse_public_servers() {
        assert!(endpoint("127.0.0.1", 5998, true).is_ok());
        assert!(endpoint("172.19.88.182", 5998, true).is_ok());
        assert!(endpoint("192.168.1.20", 9000, true).is_ok());
        let public = endpoint("8.8.8.8", 5998, true).unwrap_err().to_string();
        assert!(public.contains("local-only"), "{public}");
        assert!(endpoint("8.8.8.8", 5998, false).is_ok());
    }

    #[test]
    fn protocol_names_are_stable_and_p99_aliases_remain_readable() {
        assert_eq!(
            serde_json::to_string(&ServerProtocol::Project1999).unwrap(),
            r#""project1999""#
        );
        for name in [r#""project1999""#, r#""p99""#, r#""project_1999""#] {
            assert_eq!(
                serde_json::from_str::<ServerProtocol>(name).unwrap(),
                ServerProtocol::Project1999
            );
        }
        assert_eq!(
            "QUARM".parse::<ServerProtocol>().unwrap(),
            ServerProtocol::Quarm
        );
    }

    #[test]
    fn configured_server_filters_must_fit_the_generations_packet() {
        use eq_network_game::filters::{FilterCategory, FilterMode};
        let mut config = ClientConfig::for_protocol(ServerProtocol::EqEmu, "u", "p", "", "");
        assert!(config.validate().is_ok());
        config
            .server_filters
            .set(FilterCategory::MeleeCrits, FilterMode::GroupOnly);
        assert!(config.validate().is_err());
        // EQMac has no damage-over-time word, so any mode for it is left out.
        let mut config = ClientConfig::for_protocol(ServerProtocol::Quarm, "u", "p", "", "");
        config
            .server_filters
            .set(FilterCategory::DamageOverTime, FilterMode::Show);
        assert!(config.validate().is_ok());
    }

    #[test]
    fn the_rof2_placeholder_has_no_name_to_choose_it_by() {
        let rof2 = ServerProtocol::EqEmuRof2;
        for name in [
            "eqemu-rof2",
            "eqemu_rof2",
            "eq_emu_rof2",
            "EqEmuRof2",
            "rof2",
        ] {
            let refused = name.parse::<ServerProtocol>().unwrap_err();
            assert!(
                refused.to_string().starts_with("unknown server protocol"),
                "{name}: {refused}"
            );
        }
        // Its serde name only round-trips what the crate itself writes.
        let written = serde_json::to_string(&rof2).unwrap();
        assert_eq!(written, r#""eq_emu_rof2""#);
        assert_eq!(
            serde_json::from_str::<ServerProtocol>(&written).unwrap(),
            rof2
        );
        assert!(serde_json::from_str::<ServerProtocol>(r#""eqemu_rof2""#).is_err());
        assert_eq!(GameDialect::from(rof2), GameDialect::Rof2);
        assert_eq!(rof2.default_endpoint(), ("127.0.0.1", 5999));
        assert!(rof2.is_stock());
    }

    #[test]
    fn a_rof2_configuration_is_refused_before_anything_is_sent() {
        let server = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        server
            .set_read_timeout(Some(Duration::from_millis(300)))
            .unwrap();
        let port = server.local_addr().unwrap().port();
        let configured = |protocol| {
            let mut config =
                ClientConfig::for_protocol(protocol, "ACCOUNT", "PASSWORD", "Server", "");
            config.host = "127.0.0.1".into();
            config.port = port;
            Client::new(config, ClientIdentity::new("host", "user"))
        };
        assert!(configured(ServerProtocol::EqEmu).is_ok());
        let refused = configured(ServerProtocol::EqEmuRof2).err().unwrap();
        assert_eq!(
            refused.to_string(),
            "the RoF2 client generation cannot log in yet"
        );
        let mut datagram = [0; 512];
        let received = server.recv_from(&mut datagram).unwrap_err();
        assert!(
            matches!(
                received.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ),
            "{received}"
        );
    }

    fn chat(channel: u32) -> ChatEvent {
        let mut packet = vec![0; 148];
        packet[64..70].copy_from_slice(b"Sender");
        packet[132..136].copy_from_slice(&channel.to_le_bytes());
        packet.extend(b"Example message\0");
        chat::parse(0x1004, &packet, false).unwrap().unwrap()
    }

    #[test]
    fn reconnects_stop_at_the_cap_and_count_again_only_after_a_settled_stay() {
        let delay = Duration::from_secs(30);
        let options = RunOptions::default();
        assert_eq!(options.reconnect_attempts, 5);
        // Five in a row, numbered from 1, then the run ends.
        let mut attempt = 0;
        let mut told = Vec::new();
        while let Some(next) = next_attempt(attempt, &options, None, delay, false) {
            told.push(next);
            attempt = next;
        }
        assert_eq!(told, [1, 2, 3, 4, 5]);
        // A zone that admitted and dropped before the delay does not reset.
        assert_eq!(
            next_attempt(5, &options, Some(Duration::from_secs(29)), delay, false),
            None
        );
        // One that stayed for the delay starts the count again.
        assert_eq!(
            next_attempt(5, &options, Some(delay), delay, false),
            Some(1)
        );
        // A confirmed rejection, reconnect off, or no attempts: none.
        assert_eq!(next_attempt(0, &options, None, delay, true), None);
        let off = RunOptions {
            reconnect: false,
            ..RunOptions::default()
        };
        assert_eq!(next_attempt(0, &off, None, delay, false), None);
        let none = RunOptions {
            reconnect_attempts: 0,
            ..RunOptions::default()
        };
        assert_eq!(next_attempt(0, &none, Some(delay), delay, false), None);
    }

    #[test]
    fn commands_queued_before_a_fresh_login_are_dropped_and_told_by_kind_only() {
        use crate::chat::OutboundChat;
        let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "Tester");
        let (queue, commands) = std::sync::mpsc::sync_channel(8);
        for command in [
            ClientCommand::SendChat(OutboundChat::Tell {
                recipient: "Someone".into(),
                message: "a secret".into(),
            }),
            ClientCommand::SelectCharacter {
                selection_id: 1,
                slot: 0,
                player_trade: eq_network_game::exchange::PlayerTrade::Everyone,
            },
            ClientCommand::Leave(
                Stamp {
                    session_id: 3,
                    created: Instant::now(),
                }
                .on(LeaveCommand::Camp),
            ),
        ] {
            queue.send(command).unwrap();
        }
        let mut dropped = Vec::new();
        let mut handler = |event| {
            if let ClientEvent::CommandDropped { command, reason } = event {
                dropped.push((command, reason));
            }
            Ok(())
        };
        let mut events = Events::new(&config, &mut handler);
        drop_queued(Some(&commands), &mut events).unwrap();
        // Each once, by kind, and nothing of what it said or to whom.
        assert_eq!(
            dropped
                .iter()
                .map(|(command, _)| *command)
                .collect::<Vec<_>>(),
            ["SendChat", "SelectCharacter", "Camp"]
        );
        for (_, reason) in &dropped {
            assert!(!reason.contains("secret") && !reason.contains("Someone"));
            assert!(!reason.contains("Tester"));
        }
        assert!(commands.try_recv().is_err());
        // A command sent after the drain is the next login's to read.
        queue
            .send(ClientCommand::SendChat(OutboundChat::Say("ok".into())))
            .unwrap();
        assert!(commands.try_recv().is_ok());
    }

    #[test]
    fn a_gap_names_only_the_zone_that_named_itself_in_its_stage() {
        let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "Tester");
        let mut zones = Vec::new();
        let mut handler = |event| {
            if let ClientEvent::Gap(gap) = event {
                zones.push((gap.stage, gap.zone));
            }
            Ok(())
        };
        let mut events = Events::new(&config, &mut handler);
        events.reset();
        let unlisted = || GapKind::Unlisted;
        events.begin_stage(GapStage::Zone).unwrap();
        events.gap(1, None, &[], unlisted()).unwrap();
        events.name_zone("qeynos");
        events.gap(2, None, &[], unlisted()).unwrap();
        events.begin_stage(GapStage::World).unwrap();
        events.gap(3, None, &[], unlisted()).unwrap();
        events.begin_stage(GapStage::Zone).unwrap();
        events.gap(4, None, &[], unlisted()).unwrap();
        events.name_zone("misty");
        events.gap(5, None, &[], unlisted()).unwrap();
        events.end_stage().unwrap();
        drop(events);
        assert_eq!(
            zones,
            [
                (GapStage::Zone, String::new()),
                (GapStage::Zone, "qeynos".to_owned()),
                (GapStage::World, String::new()),
                (GapStage::Zone, String::new()),
                (GapStage::Zone, "misty".to_owned()),
            ]
        );
    }

    #[test]
    fn records_preserve_flat_json_filtering_and_per_session_ids() {
        let mut config = ClientConfig::new(
            "EXAMPLE_ACCOUNT",
            "EXAMPLE_PASSWORD",
            "Test Server",
            "ExampleCharacter",
        );
        config.channels = Some(HashSet::from([ChannelName::Auction]));
        let mut received = Vec::new();
        let mut handler = |event| {
            received.push(event);
            Ok(())
        };
        let mut events = Events::new(&config, &mut handler);
        events.reset();
        events
            .record("testzone", RecordEvent::Chat(chat(8)))
            .unwrap();
        events
            .record("testzone", RecordEvent::Chat(chat(4)))
            .unwrap();
        events
            .record(
                "testzone",
                RecordEvent::DecodeError(DecodeError {
                    kind: "decode_error",
                    opcode: 0x1004,
                    payload_hex: "00".into(),
                    error: "synthetic truncation".into(),
                }),
            )
            .unwrap();
        assert_eq!(events.messages, 2);
        events.reset();
        events
            .record("testzone", RecordEvent::Chat(chat(4)))
            .unwrap();

        let records: Vec<_> = received
            .into_iter()
            .map(|event| match event {
                ClientEvent::Record(record) => serde_json::to_value(record).unwrap(),
                _ => panic!("unexpected event"),
            })
            .collect();
        assert_eq!(records.len(), 3);
        let record = &records[0];
        assert_eq!(record["type"], "chat");
        assert_eq!(record["channel_name"], "auction");
        assert_eq!(record["channel"], 4);
        assert_eq!(record["text"], "Example message");
        assert_eq!(record["sender"], "Sender");
        assert_eq!(record["server"], "Test Server");
        assert_eq!(record["character"], "ExampleCharacter");
        assert_eq!(record["zone"], "testzone");
        assert_eq!(record["message_id"], 1);
        assert!(record.get("event").is_none() && record.get("payload_hex").is_none());
        let timestamp = record["timestamp"].as_str().unwrap();
        assert!(timestamp.parse::<jiff::Timestamp>().is_ok());
        assert_eq!(timestamp.len(), "2026-10-03T17:42:05.000Z".len());
        assert!(timestamp.ends_with('Z'));
        assert_eq!(records[1]["type"], "decode_error");
        assert_eq!(records[1]["message_id"], 2);
        assert_eq!(records[1]["payload_hex"], "00");
        assert_eq!(records[1]["session_id"], record["session_id"]);
        assert_eq!(records[2]["message_id"], 1);
        assert_ne!(records[2]["session_id"], record["session_id"]);
        let serialized = serde_json::to_string(&records).unwrap();
        assert!(
            !serialized.contains("EXAMPLE_ACCOUNT") && !serialized.contains("EXAMPLE_PASSWORD")
        );
    }

    #[test]
    fn default_channels_include_unknown_and_empty_filter_suppresses_chat() {
        let mut config = ClientConfig::new(
            "EXAMPLE_ACCOUNT",
            "EXAMPLE_PASSWORD",
            "Test Server",
            "ExampleCharacter",
        );
        assert!(config.logs(&chat(999)));
        config.channels = Some(HashSet::new());
        assert!(!config.logs(&chat(999)) && !config.logs(&chat(4)));
    }
}
