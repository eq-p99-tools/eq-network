//! The world server: validating the client, the character list, choosing or
//! creating a character, and the handoff to its zone. Each client
//! generation runs it its own way: Titanium's is here, `EQMac`'s in
//! [`eqmac`], `RoF2`'s in [`rof2`].
use super::{
    creation::Creating, cstr, login::Credentials, put_string, record_chat, servers,
    servers::Shield, CharacterSession, ZoneDestination,
};
use crate::{
    assets::{parse_manifest, AssetSource, Assets},
    client::{
        selection::{Choice, Selection},
        ClientEvent, ClientIdentity, ConnectionStage, Events, GapKind,
    },
    transport::Session,
    world::WorldEvent,
};
use anyhow::{anyhow, ensure, Context, Result};
use eq_network_game::{channels, rules, zoning::TITANIUM_UNAVAILABLE_OPCODE};
use std::{
    net::{IpAddr, SocketAddr},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

pub(super) mod eqmac;
mod files;
#[cfg(feature = "rof2")]
pub(super) mod rof2;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum WorldOpcode {
    ApprovalChallenge,
    FileManifest,
    ValidationResult,
    CharacterList,
    ZoneHandoff,
    ApproveName,
    NameSuggestion,
    Guilds,
    EnterWorld,
    ZoneUnavailable,
    Unknown(u16),
}

impl From<u16> for WorldOpcode {
    fn from(value: u16) -> Self {
        match value {
            0x3c25 => Self::ApprovalChallenge,
            0x52a4 => Self::FileManifest,
            0x1251 => Self::ValidationResult,
            0x4513 => Self::CharacterList,
            0x61b6 => Self::ZoneHandoff,
            0x3ea6 => Self::ApproveName,
            eq_network_game::creation::names::OPCODE => Self::NameSuggestion,
            eq_network_game::listing::GUILDS_OPCODE => Self::Guilds,
            0x7cba => Self::EnterWorld,
            TITANIUM_UNAVAILABLE_OPCODE => Self::ZoneUnavailable,
            value => Self::Unknown(value),
        }
    }
}

/// Build the current P99 CRC1 client-validation response.
fn crc1(
    assets: &Assets,
    local_ip: IpAddr,
    identity: &ClientIdentity,
    mut addresses: Vec<std::net::Ipv4Addr>,
    key: &[u8],
) -> Result<Vec<u8>> {
    let spells = assets.spells()?;
    let mut body = vec![0; 2056];
    body[..4].copy_from_slice(&(!spells.crc32).to_le_bytes());
    body[4..8].copy_from_slice(&u32::try_from(spells.size)?.to_le_bytes());
    // Current V62 replaces the legacy random spell samples with this metadata
    // block. These fields also occur in successful, decoded stock responses.
    body[8..12].fill(0xff);
    body[45] = 1;
    body[46] = 27;
    put_string(&mut body[50..66], &identity.hostname)?;
    put_string(&mut body[66..82], &identity.username)?;
    // Sort a supplied list in network byte order without unspecified
    // entries. With no list, keep loopback then the connection address.
    addresses.retain(|address| !address.is_unspecified());
    if addresses.is_empty() {
        addresses.push(std::net::Ipv4Addr::LOCALHOST);
        if let IpAddr::V4(ip) = local_ip {
            if !ip.is_loopback() && !ip.is_unspecified() {
                addresses.push(ip);
            }
        }
    } else {
        addresses.sort_unstable();
    }
    // 493 whole addresses fit. The final two padding bytes stay zero.
    let (slots, _) = body[82..].as_chunks_mut::<4>();
    for (slot, address) in slots.iter_mut().zip(addresses) {
        *slot = address.octets();
    }
    crate::p99::session_xor(&mut body[..2048], key)?;
    Ok(body)
}

/// Warn about unscanned files while allowing the server to evaluate checksum zero.
fn file_response(assets: &Assets, manifest: &[u8], log: &mut Events<'_>) -> Result<Vec<u8>> {
    let response = assets.file_response(manifest)?;
    if !response.unknown_files.is_empty() {
        log.diagnostic(format!(
            "Warning: asset inventory has no entry for {}; sending checksum 0",
            response.unknown_files.join(", ")
        ))?;
    }
    Ok(response.body)
}

/// Decode the endpoint and, behind protection, the file manifest before
/// rekeying for destination admission.
#[cfg(test)]
pub(super) fn decode_destination(
    shield: Option<&dyn Shield>,
    packet: &[u8],
    assets: &dyn AssetSource,
    log: &mut Events<'_>,
) -> Result<(String, u16, Vec<u8>)> {
    decode_destination_serviced(
        shield,
        packet,
        assets,
        &crate::client::CancellationToken::default(),
        || {
            std::thread::sleep(Duration::from_millis(10));
            Ok(())
        },
        log,
    )
}

pub(super) fn decode_destination_serviced(
    shield: Option<&dyn Shield>,
    packet: &[u8],
    assets: &dyn AssetSource,
    stop: &crate::client::CancellationToken,
    service: impl FnMut() -> Result<()>,
    log: &mut Events<'_>,
) -> Result<(String, u16, Vec<u8>)> {
    ensure!(packet.len() >= 130, "invalid zone handoff");
    let host = std::str::from_utf8(cstr(&packet[..128]))?.to_owned();
    let port = u16::from_le_bytes(packet[128..130].try_into()?);
    ensure!(!host.is_empty() && port != 0, "invalid zone endpoint");
    // Stock EQEmu hands off only the endpoint; P99 appends an encrypted manifest.
    let Some(shield) = shield.filter(|_| packet.len() > 130) else {
        return Ok((host, port, Vec::new()));
    };
    let manifest = shield.zone_manifest(packet)?;
    let (measured, _) = files::measure(assets, &manifest, false, stop, service, log)?;
    Ok((host, port, file_response(&measured, &manifest, log)?))
}

/// [`character_list`], with nowhere to tell of a gap, for tests of what it
/// keeps.
#[cfg(test)]
pub(super) fn character_list_unheard(
    server: &dyn servers::ServerType,
    dialect: eq_network_game::GameDialect,
    body: &[u8],
) -> Result<Vec<eq_network_game::characters::CharacterChoice>> {
    let config = crate::client::ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "Tester");
    let mut handler = |_| Ok(());
    let mut log = Events::new(&config, &mut handler);
    character_list(server, dialect, (0x4513, body), &mut log)
}

/// Reads a world's character list, keeping what it says beyond names and
/// Titanium's levels and zones only where the server type's list is checked
/// to carry it. A list that cannot be read leaves a gap before it ends the
/// attempt; the decoders' errors are their own fixed words, never a name.
pub(super) fn character_list(
    server: &dyn servers::ServerType,
    dialect: eq_network_game::GameDialect,
    (opcode, body): (u16, &[u8]),
    log: &mut Events<'_>,
) -> Result<Vec<eq_network_game::characters::CharacterChoice>> {
    let entries = match eq_network_game::characters::decode(dialect, body) {
        Ok(entries) => entries,
        Err(error) => {
            log.gap(
                opcode,
                Some("the character list"),
                body,
                GapKind::Unreadable {
                    part: "character list".to_owned(),
                    error: error.to_string(),
                },
            )?;
            return Err(error);
        }
    };
    Ok(if server.rules().character_preview.value {
        entries
    } else {
        entries
            .into_iter()
            .map(|entry| entry.without_look(dialect))
            .collect()
    })
}

/// Logs in to the world with the exact login body and starts the server's
/// protection, if it has any, from that body.
fn open_world(
    session: &mut dyn eq_network_transport::Transport,
    server: &dyn servers::ServerType,
    credentials: &Credentials,
    zoning: bool,
) -> Result<Option<Box<dyn Shield>>> {
    let mut login_info = Zeroizing::new(vec![0; 464]);
    login_info[192] = 0xcc;
    login_info[188] = u8::from(zoning);
    let account = &credentials.account;
    login_info[..account.len()].copy_from_slice(account.as_bytes());
    login_info[account.len() + 1..account.len() + 1 + credentials.key.len()]
        .copy_from_slice(&credentials.key);
    let shield = server.protect(&login_info)?;
    session.send(0x4dd0, &login_info)?;
    Ok(shield)
}

/// The official client's weekly account of the machine the player enters
/// the world on, sent just before it enters. The world should hear it only
/// when all of these hold: the server type is one watched receiving it
/// (today only P99; every other type, `EQEmu` included, keeps the silent
/// default until its official client has been seen sending this), the host
/// measures its machine (`ClientConfig::sysinfo`, None until the app fills
/// it), and the newest of the saved report's time and this session's own
/// has aged past the week, the official gate itself
/// (`eq_network_game::sysinfo::is_due`). The machine is measured only then,
/// just before the record goes out.
///
/// The send time leaves with the session, twice over: in the
/// [`WorldEvent::SystemInfoReported`] the host uses to keep the stamp, and
/// in the session's own memory, so a zone crossing back through the world
/// inside the week stays quiet even before that stamp is saved.
///
/// [`WorldEvent::SystemInfoReported`]: crate::world::WorldEvent::SystemInfoReported
///
/// # Errors
/// Returns an error when the send fails or the host's event handler fails.
fn report_the_machine(
    session: &mut dyn eq_network_transport::Transport,
    server: &dyn servers::ServerType,
    context: &CharacterSession<'_>,
    log: &mut Events<'_>,
) -> Result<()> {
    if !server.rules().system_info.value {
        return Ok(());
    }
    let Some(machine) = context.config.sysinfo.as_ref() else {
        return Ok(());
    };
    let at = unix_seconds();
    if !eq_network_game::sysinfo::is_due(
        machine.last_reported(),
        context.sysinfo_reported_at.get(),
        at,
    ) {
        return Ok(());
    }
    let packet = machine.measure().encode();
    session.send(packet.opcode, &packet.body)?;
    context.sysinfo_reported_at.set(at);
    log.send(ClientEvent::World(WorldEvent::SystemInfoReported { at }))
}

/// Whole seconds since the epoch, the clock the official report keeps its
/// date and its week on. A clock that cannot tell says zero, which reads
/// as no report ever sent.
fn unix_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Sends the selected server name and starts the zone-handoff deadline.
fn enter_character(
    session: &mut dyn eq_network_transport::Transport,
    name: &str,
    log: &mut Events<'_>,
) -> Result<Instant> {
    let mut enter = [0; 72];
    put_string(&mut enter[..64], name)?;
    session.send(0x7cba, &enter)?;
    name.clone_into(&mut log.character);
    log.send(ClientEvent::Progress(ConnectionStage::ConnectingZone))?;
    Ok(Instant::now() + Duration::from_secs(60))
}

/// Tells the host what the world says of itself as the player logs in, or
/// why `what` could not be read, which leaves a gap. Says the message was
/// the world's news, read or not.
///
/// The gap's error is the decoder's own words, without the body: the
/// world's news names the world and its chat server's host, never the
/// account; the character a chat server offer names stays out of the error
/// too ("invalid chat server world or character").
fn tell(
    read: Result<WorldEvent>,
    what: &str,
    (opcode, body): (u16, &[u8]),
    log: &mut Events<'_>,
) -> Result<bool> {
    match read {
        Ok(event) => log.send(ClientEvent::World(event))?,
        Err(error) => {
            log.gap(
                opcode,
                None,
                body,
                GapKind::Unreadable {
                    part: what.to_owned(),
                    error: error.to_string(),
                },
            )?;
            log.diagnostic(format!("{what} unreadable: {error}"))?;
        }
    }
    Ok(true)
}

/// Counts a world message nothing in the world stage read.
fn unheard(
    wire: &dyn super::wire::Wire,
    opcode: u16,
    body: &[u8],
    log: &mut Events<'_>,
) -> Result<()> {
    let (name, gap) = super::coverage::world_gap(wire, opcode, body.len());
    log.gap(opcode, name, body, gap)?;
    log.diagnostic(format!(
        "World gap: unread 0x{opcode:04x} ({} bytes)",
        body.len()
    ))
}

/// Tells the host what the world says of itself, as `EQEmu`'s and P99's
/// worlds send it: its short name and rules, the expansions it lets the
/// account play and its chat server. Any other message says nothing of it.
///
/// # Errors
/// Returns an error when the host's event handler fails.
fn news(opcode: u16, body: &[u8], log: &mut Events<'_>) -> Result<bool> {
    match opcode {
        // Consumers name per-character files after the world, as the
        // official client does.
        rules::TITANIUM_LOG_SERVER_OPCODE => {
            let name = crate::world::titanium_world_name(body);
            tell(
                name.map(|short_name| WorldEvent::WorldName { short_name }),
                "World short name",
                (opcode, body),
                log,
            )?;
            let settings = rules::titanium_rules(body);
            let decoded = settings.is_ok();
            tell(
                settings.map(WorldEvent::Rules),
                "World rules",
                (opcode, body),
                log,
            )?;
            if decoded {
                rules_tail(body, log)?;
            }
            Ok(true)
        }
        rules::TITANIUM_EXPANSIONS_OPCODE => tell(
            rules::expansions(body).map(WorldEvent::Expansions),
            "Expansion mask",
            (opcode, body),
            log,
        ),
        _ => match channels::titanium(opcode, body).transpose() {
            Some(offer) => tell(
                offer.map(WorldEvent::ChatServer),
                "Chat server offer",
                (opcode, body),
                log,
            ),
            None => Ok(false),
        },
    }
}

/// Counts only the bytes beyond the native Titanium rules prefix. World/login
/// packets remain excluded from generic body sampling: their other fields may
/// contain names or error-reporting credentials. This explicit diagnostic keeps
/// only a bounded tail, once per attempt, and never enters the chat/UI route.
fn rules_tail(body: &[u8], log: &mut Events<'_>) -> Result<()> {
    // The receiver at 0x45c3d9 reads through offset 263. Keep this boundary in
    // step with rules::titanium_rules; no meaning is assigned to later bytes.
    const PREFIX: usize = 264;
    let tail = &body[PREFIX..];
    if tail.is_empty() {
        return Ok(());
    }
    log.gap_unsampled(
        rules::TITANIUM_LOG_SERVER_OPCODE,
        Some("OP_LogServer"),
        body.len(),
        GapKind::PartlyRead {
            parts: vec!["uninterpreted bytes after the 264-byte Titanium rules prefix"],
        },
    )?;
    if !log.rules_tail_sampled {
        let sample = &tail[..tail.len().min(crate::client::SAMPLE_BYTES)];
        log.diagnostic(format!(
            "World rules unread tail: offset={PREFIX} length={} sample_bytes={} sample_hex={}",
            tail.len(),
            sample.len(),
            hex::encode(sample),
        ))?;
        log.rules_tail_sampled = true;
    }
    Ok(())
}

/// The world's word that the zone the player is entering is down: tells the
/// host which zone, as far as the world names it, and gives the error that
/// ends the attempt at once.
///
/// # Errors
/// Returns an error when the host's event handler fails.
fn unavailable(body: &[u8], log: &mut Events<'_>) -> Result<anyhow::Error> {
    unavailable_for(body, None, log)
}

fn unavailable_for(
    body: &[u8],
    restored_selection: Option<(u64, u8)>,
    log: &mut Events<'_>,
) -> Result<anyhow::Error> {
    let zone = eq_network_game::zoning::unavailable(body).or_else(|error| {
        log.diagnostic(format!("Unavailable zone unnamed: {error}"))?;
        Ok::<_, anyhow::Error>(None)
    })?;
    log.send(ClientEvent::World(WorldEvent::ZoneUnavailable {
        zone: zone.clone(),
        restored_selection,
    }))?;
    Ok(zone.map_or_else(
        || anyhow!("the zone is unavailable"),
        |zone| anyhow!("zone {zone} is unavailable"),
    ))
}

/// Reads the character the world names as the player logs in: between
/// zones the one in play, which must be the session's own; otherwise
/// `EQEmu`'s automatic login (`World:EnableAutoLogin`), which the session
/// tells of and leaves to its own choice.
///
/// # Errors
/// Returns an error when the world names another character between zones,
/// or when the host's event handler fails.
fn named(body: &[u8], character: &str, zoning: bool, log: &mut Events<'_>) -> Result<()> {
    let name = cstr(body);
    if zoning {
        ensure!(
            name.is_empty() || name.eq_ignore_ascii_case(character.as_bytes()),
            "the world named another character between zones"
        );
    } else if !name.is_empty() {
        log.diagnostic(format!(
            "The world would enter {} by itself; the session keeps to its own choice",
            name.escape_ascii()
        ))?;
    }
    Ok(())
}

/// How far Titanium's world stage has come. The client answers each of the
/// world's messages in its own phase alone, so once each: a repeat, or one
/// that comes early or late, is told as unread. What ends the attempt (a
/// refused validation, a zone that is down) is heard in every phase.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Phase {
    /// The world login was sent; a protected world challenges it.
    Opening,
    /// The challenge came; the world's file notice is next.
    Challenged,
    /// The client answered the file manifest; the world's result is next.
    Answered,
    /// The world took the client: its characters are listed, created and
    /// chosen.
    Selecting,
    /// The client entered a character; the handoff is next.
    Entered,
}

/// The world took the client: asks it for the character list.
fn select_character(
    session: &mut dyn eq_network_transport::Transport,
    log: &mut Events<'_>,
) -> Result<Phase> {
    log.send(ClientEvent::Progress(ConnectionStage::SelectingCharacter))?;
    session.send(0x7752, &0u32.to_le_bytes())?;
    session.send(0x5e99, &[])?;
    Ok(Phase::Selecting)
}

/// Publishes a character list for the player to choose from, or for the
/// `configured` character, which it returns, to enter at once.
fn publish_list(
    context: &CharacterSession<'_>,
    list: (u16, &[u8]),
    configured: &str,
    deletion: &mut super::deletion::Owner,
    log: &mut Events<'_>,
) -> Result<(Selection, Option<String>)> {
    let server = servers::server_type(context.config.protocol);
    let entries = character_list(server, context.config.protocol.into(), list, log)?;
    publish_characters(server, entries, configured, deletion, log)
}

/// [`publish_list`], for a list already read.
fn publish_characters(
    server: &dyn servers::ServerType,
    entries: Vec<eq_network_game::characters::CharacterChoice>,
    configured: &str,
    deletion: &mut super::deletion::Owner,
    log: &mut Events<'_>,
) -> Result<(Selection, Option<String>)> {
    let (list, automatic) = Selection::new(
        entries,
        configured,
        server.rules().creation.value,
        deletion.connection_id(),
        server.rules().deletion.value,
        log,
    )?;
    deletion.observe(&list, log)?;
    Ok((list, automatic))
}

/// Titanium's world stage: complete world validation, select the
/// character, and follow its zone handoff.
pub(super) fn titanium(
    context: &CharacterSession<'_>,
    assets: &dyn AssetSource,
    ip: &str,
    flags: (bool, bool),
    log: &mut Events<'_>,
) -> Result<Option<ZoneDestination>> {
    let address = crate::client::endpoint(ip, 9000, context.config.local_only, Some(log))?;
    titanium_at(context, assets, address, flags, log)
}

/// Runs the world stage at a resolved endpoint.
fn titanium_at(
    context: &CharacterSession<'_>,
    assets: &dyn AssetSource,
    address: SocketAddr,
    flags: (bool, bool),
    log: &mut Events<'_>,
) -> Result<Option<ZoneDestination>> {
    let mut deletion = super::deletion::Owner::new()?;
    let result = titanium_owned(context, assets, address, flags, &mut deletion, log);
    let ended = deletion.ended(log);
    result.and_then(|value| ended.map(|()| value))
}

/// Only the two personalized-tutorial entries have the native loading retry flag.
/// Keep receiving while waiting. Duplicate refusals cannot accelerate the timer.
#[derive(Default)]
struct TutorialRetry {
    sent: u8,
    at: Option<Instant>,
}

impl TutorialRetry {
    fn schedule(&mut self, zone: Option<u32>, now: Instant) -> bool {
        if self.at.is_some() {
            return true;
        }
        if self.sent >= 20 || !matches!(zone.map(|id| id & 0xffff), Some(188 | 189)) {
            return false;
        }
        self.at = Some(now + Duration::from_millis(500));
        true
    }

    fn due(&mut self, now: Instant) -> bool {
        if self.at.is_some_and(|at| now >= at) {
            self.at = None;
            self.sent += 1;
            return true;
        }
        false
    }
}

#[allow(clippy::too_many_lines)]
fn titanium_owned(
    context: &CharacterSession<'_>,
    assets: &dyn AssetSource,
    address: SocketAddr,
    (world_only, zoning): (bool, bool),
    deletion: &mut super::deletion::Owner,
    log: &mut Events<'_>,
) -> Result<Option<ZoneDestination>> {
    let config = &context.config;
    let credentials = context.credentials;
    let stop = context.stop;
    let mut session = Session::connect_cancellable(address, true, stop.flag())?;
    session.set_titanium_world_timeouts();
    let server = servers::server_type(config.protocol);
    let mut shield = open_world(&mut session, server, credentials, zoning)?;
    let mut deadline = Instant::now() + Duration::from_secs(60);
    let mut phase = Phase::Opening;
    let mut tutorial = TutorialRetry::default();
    let mut selection = None;
    // After camping, the world sends the list once, before its empty file notice.
    let mut early_list: Option<Vec<u8>> = None;
    let mut file_packets = std::collections::VecDeque::new();
    // What the world asked for, kept to read its result by.
    let mut checked = Vec::new();
    let mut validation_operands = Vec::new();
    let mut chosen = None;
    // A creation awaiting the world's approval of its name, or its new list.
    let mut creating: Option<Creating> = None;
    let mut suggestions = super::creation::names::Suggestions::default();
    // Stock EQEmu marks a world session that created a character as bound for the
    // tutorial until the client sends OP_World_Client_CRC1 (world/client.cpp).
    let mut start_choice = super::creation::start::StartChoice::default();
    loop {
        ensure!(!stop.is_cancelled(), "shutdown requested");
        ensure!(
            !creating.as_ref().is_some_and(Creating::expired),
            "Character creation timed out. Reconnect to check whether the character was created."
        );
        if tutorial.due(Instant::now()) {
            if let Some(name) = chosen.as_deref() {
                deadline = enter_character(&mut session, name, log)?;
            }
        }
        deletion.tick(log)?;
        suggestions.tick(log)?;
        if phase != Phase::Entered {
            let choice = match &selection {
                Some(list) => Selection::poll(
                    list,
                    context.commands,
                    Some((&context.server_filters, server.dialect())),
                    log,
                )?,
                None => None,
            };
            match choice {
                Some(Choice::GenerateName(list, request, race, gender)) => {
                    if creating.is_none() && !deletion.blocked() {
                        suggestions.request((list, request, race, gender), &mut session, log)?;
                    } else {
                        super::creation::names::answer(list, request, None, log)?;
                    }
                }
                Some(Choice::Enter(name, trade)) if creating.is_none() && !deletion.blocked() => {
                    context.player_trade.set(trade);
                    chosen = Some(name);
                }
                Some(Choice::Create(character)) if creating.is_none() && !deletion.blocked() => {
                    creating = Creating::start(server.creation(), character, &mut session, log)?;
                }
                Some(choice @ (Choice::Enter(..) | Choice::Create(_))) => {
                    choice.dropped("A character is being created or deleted", log)?;
                }
                Some(Choice::Delete(request)) => {
                    if let Some(list) = selection.as_ref() {
                        deletion.request(
                            request,
                            list,
                            creating.is_some() || chosen.is_some(),
                            &mut session,
                            log,
                        )?;
                    }
                }
                None => (),
            }
            if let Some(name) = chosen.as_ref() {
                start_choice.enter(name, &mut session)?;
                // Once a week, just before it enters the world, the
                // official client tells this world what machine the player
                // is on (the P99 capture of 2026-10-31: the record went out
                // on this connection right before OP_EnterWorld).
                report_the_machine(&mut session, server, context, log)?;
                deadline = enter_character(&mut session, name, log)?;
                phase = Phase::Entered;
            }
        }
        ensure!(
            selection.is_some() && phase != Phase::Entered || Instant::now() < deadline,
            "world handshake timed out"
        );
        let Some(mut packet) = file_packets
            .pop_front()
            .map_or_else(|| session.receive(), |packet| Ok(Some(packet)))?
        else {
            continue;
        };
        if super::spell_tables::receive(
            server,
            eq_network_game::spell_tables::Stage::World,
            packet.opcode,
            &packet.body,
            log,
        )? {
            continue;
        }
        let chatted = record_chat(config, "", &packet, log)?;
        log.diagnostic(format!(
            "World received 0x{:04x} ({} bytes)",
            packet.opcode,
            packet.body.len()
        ))?;
        match WorldOpcode::from(packet.opcode) {
            WorldOpcode::NameSuggestion => suggestions.receive(&packet.body, log)?,
            WorldOpcode::EnterWorld => named(&packet.body, &config.character, zoning, log)?,
            WorldOpcode::ZoneUnavailable => {
                // Restore the interactive list only on its own world connection.
                // A world-only handoff has already left its former zone.
                if !zoning && context.commands.is_some() {
                    if let Some(list) = selection.as_mut() {
                        if phase == Phase::Entered {
                            let refused = list.entry_for(&log.character);
                            let slot = refused.map(|row| row.slot);
                            if tutorial
                                .schedule(refused.and_then(|row| row.zone_id), Instant::now())
                            {
                                continue;
                            }
                            tutorial = TutorialRetry::default();
                            list.reopen(server.rules().creation.value, log)?;
                            deletion.observe(list, log)?;
                            let _refusal = unavailable_for(
                                &packet.body,
                                slot.map(|slot| (list.scope().selection_id, slot)),
                                log,
                            )?;
                            chosen = None;
                            phase = Phase::Selecting;
                        } else {
                            unheard(server.wire(), packet.opcode, &packet.body, log)?;
                        }
                        continue;
                    }
                }
                let error = unavailable(&packet.body, log)?;
                session.close()?;
                return Err(error);
            }
            // Only protected servers expect an answer; stock EQEmu's is informational.
            WorldOpcode::ApprovalChallenge if phase == Phase::Opening => {
                if let Some(shield) = shield.as_mut() {
                    session.send(0x3c25, &shield.approve(&packet.body)?)?;
                }
                phase = Phase::Challenged;
            }
            // Captured Titanium zoning sessions receive an empty notification here,
            // with no world checksum response. The official client then repeats
            // its character entry before the server sends ZoneHandoff.
            WorldOpcode::FileManifest
                if zoning && packet.body.is_empty() && phase != Phase::Entered =>
            {
                chosen = Some(config.character.clone());
            }
            // Returning after camp, the world skips file validation (official capture).
            WorldOpcode::FileManifest
                if !zoning && packet.body.is_empty() && phase < Phase::Selecting =>
            {
                phase = select_character(&mut session, log)?;
                if let Some(body) = early_list.take() {
                    // The list kept from before the validation came as 0x4513.
                    let (list, automatic) =
                        publish_list(context, (0x4513, &body), &config.character, deletion, log)?;
                    selection = Some(list);
                    chosen = automatic;
                }
            }
            WorldOpcode::FileManifest if !packet.body.is_empty() && phase < Phase::Answered => {
                if let Some(shield) = shield.as_mut() {
                    shield.manifest(&mut packet.body)?;
                }
                let (measured, operands) = files::measure(
                    assets,
                    &packet.body,
                    true,
                    stop,
                    || files::service(&mut session, &mut file_packets, deadline),
                    log,
                )?;
                let mut response = file_response(&measured, &packet.body, log)?;
                if let Some(shield) = shield.as_ref() {
                    shield.answer(&mut response)?;
                }
                session.send(
                    0x5072,
                    &crc1(
                        &measured,
                        session.local_address()?.ip(),
                        context.identity,
                        shield
                            .as_ref()
                            .and(context.config.sysinfo.as_deref())
                            .map_or_else(Vec::new, eq_network_game::sysinfo::Machine::login_ipv4),
                        &credentials.key,
                    )?,
                )?;
                session.send(0x1251, &response)?;
                checked = parse_manifest(&packet.body)?;
                validation_operands = operands;
                phase = Phase::Answered;
            }
            WorldOpcode::ValidationResult
                if phase == Phase::Answered || packet.body.first() != Some(&0) =>
            {
                use files::Acceptance::{Plain, Warning};

                let read = files::accepted(&checked, &packet.body);
                // A warning with no known name calls every measurement into doubt,
                // just as a refusal does. Keep the list for any later reply.
                let doubted: &[String] = match &read {
                    Ok(Plain) => &[],
                    Ok(Warning(files)) if !files.is_empty() => files,
                    Ok(Warning(_)) | Err(_) => &validation_operands,
                };
                if !doubted.is_empty() && assets.refused(doubted).is_err() {
                    log.diagnostic(
                        "Unable to persist refused client-file cache invalidation".into(),
                    )?;
                }
                let answer = read?;
                // An early or late warning cannot request another character list.
                if phase == Phase::Answered {
                    phase = select_character(&mut session, log)?;
                    log.diagnostic("World accepted native V62 client validation".into())?;
                    if packet.body.len() > 1 {
                        log.diagnostic(format!(
                            "The world's acceptance was {}",
                            hex::encode(&packet.body)
                        ))?;
                    }
                }
                if let Warning(files) = answer {
                    log.diagnostic(if files.is_empty() {
                        "The world says some game files don't match its own".into()
                    } else {
                        format!(
                            "The world says these game files don't match its own: {}",
                            files.join(", ")
                        )
                    })?;
                    log.send(ClientEvent::FilesOutdated { files })?;
                }
            }
            // Name approved: send the creation; any refusal ends this attempt.
            WorldOpcode::ApproveName if creating.is_some() => {
                if let Some(attempt) = creating.take() {
                    creating = attempt.answered(&packet.body, &mut session, log)?;
                }
            }
            WorldOpcode::CharacterList
                if phase == Phase::Selecting
                    && creating.as_ref().is_some_and(Creating::requested) =>
            {
                let entries = character_list(
                    server,
                    config.protocol.into(),
                    (packet.opcode, &packet.body),
                    log,
                )?;
                if let Some(attempt) = creating.take() {
                    start_choice.created(server.rules().start_choice.value, attempt.start_choice());
                    attempt.created(&entries, log)?;
                }
                let (list, automatic) = publish_characters(server, entries, "", deletion, log)?;
                selection = Some(list);
                chosen = automatic;
            }
            // Kept, neither read nor answered yet: the empty file notice
            // publishes it. A world that checks files instead sends a list
            // of its own once it is asked, and the kept one goes unused.
            WorldOpcode::CharacterList if phase < Phase::Selecting => {
                early_list = Some(packet.body.clone());
            }
            WorldOpcode::CharacterList if phase == Phase::Selecting && creating.is_none() => {
                let configured = if selection.is_none() {
                    config.character.as_str()
                } else {
                    ""
                };
                let (list, automatic) = publish_list(
                    context,
                    (packet.opcode, &packet.body),
                    configured,
                    deletion,
                    log,
                )?;
                selection = Some(list);
                chosen = automatic;
            }
            // The guilds players' spawns name by number.
            WorldOpcode::Guilds => match eq_network_game::listing::titanium_guilds(&packet.body) {
                Ok(names) => log.send(ClientEvent::World(crate::world::WorldEvent::GuildNames(
                    names,
                )))?,
                Err(error) => log.diagnostic(format!("Guild list unreadable: {error}"))?,
            },
            WorldOpcode::ZoneHandoff => {
                ensure!(phase == Phase::Entered, "unsolicited zone handoff");
                let (host, port, checksums) = decode_destination_serviced(
                    shield.as_deref(),
                    &packet.body,
                    assets,
                    stop,
                    || files::service(&mut session, &mut file_packets, deadline),
                    log,
                )?;
                session.send(0x509d, &[])?;
                session.close()?;
                return Ok(Some(ZoneDestination {
                    character: chosen.context("zone handoff before character selection")?,
                    host,
                    port,
                    checksums,
                    shield,
                }));
            }
            _ => {
                if packet.opcode == channels::TITANIUM_CHANNELS_OPCODE {
                    super::chat_link::offered(
                        server,
                        &context.chat,
                        &packet.body,
                        context.config.local_only,
                    );
                }
                if packet.opcode == rules::TITANIUM_LOG_SERVER_OPCODE {
                    if let Ok(world_rules) = rules::titanium_rules(&packet.body) {
                        context.world_ruleset.set(Some(world_rules.pvp));
                        context
                            .spell_scribe_selector
                            .set(world_rules.spell_scribe_selector);
                    }
                }
                if !zoning && packet.opcode == rules::TITANIUM_LOG_SERVER_OPCODE {
                    context.load_initial_trade_policy(
                        crate::world::titanium_world_name(&packet.body)
                            .ok()
                            .as_deref(),
                    );
                }
                if !news(packet.opcode, &packet.body, log)? && !chatted {
                    unheard(server.wire(), packet.opcode, &packet.body, log)?;
                }
            }
        }
        // Stock EQEmu accepts the client without the V62 validation reply.
        if world_only && phase == Phase::Selecting {
            session.close()?;
            return Ok(None);
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
