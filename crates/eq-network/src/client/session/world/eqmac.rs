//! `EQMac`'s world stage, as the `MacPC` world server runs it: the client logs
//! in with the account's session key, the world lists the characters, the
//! client creates or enters one, and the world hands it off to its zone. The
//! world sends no file manifest and has no protection.
//!
//! Between zones the client logs in again saying it is zoning: the world
//! skips the list and names the character in play (`OP_EnterWorld`), the
//! client enters it again, and the world hands it off to its new zone (TAKP
//! `world/client.cpp` `HandleSendLoginInfoPacket`, `SendEnterWorld`).
use super::{tell, unavailable};
use crate::{
    client::{
        selection::{Choice, Selection},
        session::{
            creation::Creating, cstr, login::Credentials, put_string, record_chat, servers,
            CharacterSession, ZoneDestination,
        },
        ClientEvent, ConnectionStage, Events,
    },
    old_transport::OldSession,
    world::WorldEvent,
};
use anyhow::{ensure, Context, Result};
use eq_network_game::{
    channels::{self, ChatService},
    creation::EQMAC_APPROVE_NAME_OPCODE,
    rules,
    zoning::EQMAC_UNAVAILABLE_OPCODE,
};
use std::{
    net::SocketAddr,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const WORLD_LOGIN: u16 = 0x5818;
const WORLD_CHARACTER_LIST: u16 = 0x4740;
const WORLD_ENTER: u16 = 0x0180;
const WORLD_ZONE_SERVER: u16 = 0x0480;

/// `EQMac`'s world stage: authenticate to the `MacPC` world server, choose a
/// character, and follow its handoff.
pub(in crate::client::session) fn world(
    context: &CharacterSession<'_>,
    ip: &str,
    (world_only, zoning): (bool, bool),
    log: &mut Events<'_>,
) -> Result<Option<ZoneDestination>> {
    let config = &context.config;
    world_at(
        context,
        crate::client::endpoint(ip, 9000, config.local_only, Some(log))?,
        (world_only, zoning),
        log,
    )
}

/// Runs the world lifecycle at a resolved endpoint, including idle selection.
#[allow(clippy::too_many_lines)]
fn world_at(
    context: &CharacterSession<'_>,
    address: SocketAddr,
    (world_only, zoning): (bool, bool),
    log: &mut Events<'_>,
) -> Result<Option<ZoneDestination>> {
    let mut deletion = super::super::deletion::Owner::new()?;
    let result = world_owned(context, address, (world_only, zoning), &mut deletion, log);
    let ended = deletion.ended(log);
    result.and_then(|value| ended.map(|()| value))
}

#[allow(clippy::too_many_lines)]
fn world_owned(
    context: &CharacterSession<'_>,
    address: SocketAddr,
    (world_only, zoning): (bool, bool),
    deletion: &mut super::super::deletion::Owner,
    log: &mut Events<'_>,
) -> Result<Option<ZoneDestination>> {
    let config = &context.config;
    let stop = context.stop;
    let mut session = OldSession::connect_cancellable(address, stop.flag())?;
    session.send(WORLD_LOGIN, &*world_login(context.credentials, zoning)?)?;
    let server = servers::server_type(config.protocol);
    let mut deadline = Instant::now() + Duration::from_secs(60);
    let mut entered = false;
    let mut selection = None;
    let mut chosen = None;
    // A creation awaiting the world's approval of its name, or its new list.
    let mut creating: Option<Creating> = None;
    loop {
        ensure!(!stop.is_cancelled(), "shutdown requested");
        ensure!(
            !creating.as_ref().is_some_and(Creating::expired),
            "Character creation timed out. Reconnect to check whether the character was created."
        );
        deletion.tick(log)?;
        if !entered {
            let choice = match &selection {
                Some(list) => Selection::poll(
                    list,
                    context.commands,
                    Some((&context.server_filters, eq_network_game::GameDialect::EqMac)),
                    log,
                )?,
                None => None,
            };
            match choice {
                // EQMac's official generator is local; never send Titanium's opcode.
                Some(Choice::GenerateName(list, request, _, _)) => {
                    super::super::creation::names::answer(list, request, None, log)?;
                }
                Some(Choice::Enter(name, trade)) if creating.is_none() && !deletion.blocked() => {
                    context.player_trade.set(trade);
                    chosen = Some(name);
                }
                Some(Choice::Create(character)) if creating.is_none() && !deletion.blocked() => {
                    creating = Creating::start(server.creation(), character, &mut session, log)?;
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
                Some(choice @ (Choice::Enter(..) | Choice::Create(_))) => {
                    choice.dropped("A character is being created or deleted", log)?;
                }
                None => (),
            }
            if let Some(name) = chosen.take() {
                let mut enter = [0; 64];
                put_string(&mut enter, &name)?;
                session.send(WORLD_ENTER, &enter)?;
                log.character.clone_from(&name);
                chosen = Some(name);
                entered = true;
                deadline = Instant::now() + Duration::from_secs(60);
                log.send(ClientEvent::Progress(ConnectionStage::ConnectingZone))?;
            }
        }
        ensure!(
            selection.is_some() && !entered || Instant::now() < deadline,
            "world handshake timed out"
        );
        let Some(packet) = session.receive()? else {
            continue;
        };
        let chatted = record_chat(config, "", &packet, log)?;
        log.diagnostic(format!(
            "Quarm world received 0x{:04x} ({} bytes)",
            packet.opcode,
            packet.body.len()
        ))?;
        match packet.opcode {
            // Between zones, the world names the character in play, which the
            // client enters again.
            WORLD_ENTER if zoning && !entered => {
                chosen = Some(reenter(&mut session, &packet.body, log)?);
                entered = true;
                deadline = Instant::now() + Duration::from_secs(60);
            }
            // Name approved: send the creation; any refusal ends this attempt.
            EQMAC_APPROVE_NAME_OPCODE if creating.is_some() => {
                if let Some(attempt) = creating.take() {
                    creating = attempt.answered(&packet.body, &mut session, log)?;
                }
            }
            // The first list, or the one with a character just created.
            WORLD_CHARACTER_LIST
                if !entered
                    && (creating.is_none()
                        || creating.as_ref().is_some_and(Creating::requested)) =>
            {
                let entries = super::character_list(
                    server,
                    config.protocol.into(),
                    (packet.opcode, &packet.body),
                    log,
                )?;
                let initial = selection.is_none() && creating.is_none();
                if let Some(attempt) = creating.take() {
                    attempt.created(&entries, log)?;
                } else if initial {
                    log.send(ClientEvent::Progress(ConnectionStage::SelectingCharacter))?;
                    if world_only {
                        session.close()?;
                        return Ok(None);
                    }
                }
                let (list, automatic) = Selection::new(
                    entries,
                    if initial { &config.character } else { "" },
                    server
                        .creation()
                        .map(super::super::creation::Creation::rules),
                    deletion.connection_id(),
                    server.rules().deletion.value,
                    log,
                )?;
                deletion.observe(&list, log)?;
                selection = Some(list);
                chosen = automatic;
            }
            EQMAC_UNAVAILABLE_OPCODE => {
                let error = unavailable(&packet.body, log)?;
                session.close()?;
                return Err(error);
            }
            WORLD_ZONE_SERVER if entered => {
                let (host, port) = zone_destination(&packet.body)?;
                session.close()?;
                return Ok(Some(ZoneDestination {
                    character: chosen.context("zone handoff before character selection")?,
                    host,
                    port,
                    // EQMac's world sends no file manifest, and has no protection.
                    checksums: Vec::new(),
                    shield: None,
                }));
            }
            _ => {
                if !zoning && packet.opcode == rules::EQMAC_LOG_SERVER_OPCODE {
                    context.load_initial_trade_policy(
                        rules::eqmac_world_name(&packet.body).ok().as_deref(),
                    );
                }
                if !news(packet.opcode, &packet.body, log)? && !chatted {
                    super::unheard(server.wire(), packet.opcode, &packet.body, log)?;
                }
            }
        }
    }
}

#[cfg(test)]
mod transport_tests;

/// Tells the host what the world says of itself, as TAKP's and Quarm's
/// worlds send it: its short name and rules, the expansions it lets the
/// account play and its chat server. Any other message says nothing of it.
///
/// # Errors
/// Returns an error when the host's event handler fails.
fn news(opcode: u16, body: &[u8], log: &mut Events<'_>) -> Result<bool> {
    match opcode {
        rules::EQMAC_LOG_SERVER_OPCODE => {
            let name = rules::eqmac_world_name(body);
            tell(
                name.map(|short_name| WorldEvent::WorldName { short_name }),
                "World short name",
                (opcode, body),
                log,
            )?;
            tell(
                rules::eqmac_rules(body).map(WorldEvent::Rules),
                "World rules",
                (opcode, body),
                log,
            )
        }
        rules::EQMAC_EXPANSIONS_OPCODE => tell(
            rules::expansions(body).map(WorldEvent::Expansions),
            "Expansion mask",
            (opcode, body),
            log,
        ),
        channels::EQMAC_CHANNELS_OPCODE => tell(
            channels::offer(ChatService::Channels, body).map(WorldEvent::ChatServer),
            "Chat server offer",
            (opcode, body),
            log,
        ),
        _ => Ok(false),
    }
}

#[cfg(test)]
fn character_exists(body: &[u8], character: &str) -> Result<bool> {
    ensure!(body.len() >= 640, "truncated EQMac character list");
    Ok(body[..640]
        .as_chunks::<64>()
        .0
        .iter()
        .any(|name| cstr(name).eq_ignore_ascii_case(character.as_bytes())))
}

/// Enters the character in play again, as the world names it between zones.
fn reenter(session: &mut OldSession, named: &[u8], log: &mut Events<'_>) -> Result<String> {
    let name = log.character.clone();
    ensure!(
        cstr(named).eq_ignore_ascii_case(name.as_bytes()),
        "the world named another character between zones"
    );
    let mut enter = [0; 64];
    put_string(&mut enter, &name)?;
    session.send(WORLD_ENTER, &enter)?;
    log.send(ClientEvent::Progress(ConnectionStage::ConnectingZone))?;
    Ok(name)
}

/// The 200-byte login of the Windows and Intel Mac clients: the account and
/// session key, and whether the client is zoning (TAKP
/// `common/patches/mac_structs.h` `LoginInfo_Struct`, the flag at 192).
fn world_login(credentials: &Credentials, zoning: bool) -> Result<Zeroizing<[u8; 200]>> {
    let mut body = Zeroizing::new([0; 200]);
    body[192] = u8::from(zoning);
    put_string(&mut body[..127], &credentials.account)?;
    let key_start = credentials.account.len() + 1;
    ensure!(
        key_start + credentials.key.len() <= 127,
        "TAKP session fields are too large"
    );
    body[key_start..key_start + credentials.key.len()].copy_from_slice(&credentials.key);
    Ok(body)
}

/// Read the world-to-zone endpoint advertised by an `EQMac` world server.
pub(in crate::client::session) fn zone_destination(body: &[u8]) -> Result<(String, u16)> {
    ensure!(body.len() >= 130, "truncated EQMac zone handoff");
    let host = std::str::from_utf8(cstr(&body[..128]))?.to_owned();
    // Unlike the Titanium handoff, EQMac carries this port in network byte order.
    let port = u16::from_be_bytes(body[128..130].try_into().unwrap());
    ensure!(!host.is_empty() && port != 0, "invalid EQMac zone endpoint");
    Ok((host, port))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::session::world::tests::{heard, unreadable_at_world};
    use eq_network_game::{channels::ChatServer, rules::Expansions};

    #[test]
    fn an_eqmac_world_tells_its_name_rules_expansions_and_chat_server() {
        let mut settings = [0_u8; 244];
        settings[4] = 1;
        settings[32..41].copy_from_slice(b"testworld");
        let events = heard(|log| {
            news(0xc341, &settings, log).unwrap();
            news(0xd841, &7_u32.to_le_bytes(), log).unwrap();
            news(
                0x0980,
                b"chat.example.test,7778,testworld.Tester,0123ABCD\0",
                log,
            )
            .unwrap();
            // Quarm's zones send 24 bytes of rules, and no name.
            news(0xc341, &settings[..24], log).unwrap();
            assert!(!news(0x4740, &[0; 8], log).unwrap());
        });
        assert!(matches!(
            &events[..],
            [
                ClientEvent::World(WorldEvent::WorldName { short_name }),
                ClientEvent::World(WorldEvent::Rules(world)),
                ClientEvent::World(WorldEvent::Expansions(Expansions(7))),
                ClientEvent::World(WorldEvent::ChatServer(ChatServer {
                    service: ChatService::Channels,
                    ..
                })),
                ClientEvent::Gap(gap),
                ClientEvent::Diagnostic(unnamed),
                ClientEvent::World(WorldEvent::Rules(zone)),
            ] if short_name == "testworld"
                && unreadable_at_world(gap, 0xc341, "invalid EQMac log-server settings length")
                && world.pvp == 1
                && world.locale == Some(0)
                && zone.locale.is_none()
                && unnamed.starts_with("World short name unreadable")
        ));
    }

    #[test]
    fn world_login_is_the_200_byte_windows_eqmac_form() {
        let credentials = Credentials {
            account: "LS#12345".into(),
            key: *b"ABCDEFGHIJ",
        };
        let body = world_login(&credentials, false).unwrap();
        assert_eq!(body.len(), 200);
        assert_eq!(cstr(&body[..127]), b"LS#12345");
        assert_eq!(&body[9..19], b"ABCDEFGHIJ");
        assert!(body[19..].iter().all(|&byte| byte == 0));
        // Between zones it says so, at 192, and only there.
        let zoning = world_login(&credentials, true).unwrap();
        assert_eq!(zoning[192], 1);
        assert_eq!(zoning[..192], body[..192]);
        assert_eq!(zoning[193..], body[193..]);
    }

    #[test]
    fn zone_handoff_uses_network_byte_order_for_the_port() {
        // EQMacEmu `world/client.cpp` serializes ntohs(GetCPort()) in this field.
        let mut body = [0; 130];
        put_string(&mut body[..128], "203.0.113.20").unwrap();
        body[128..].copy_from_slice(&7000u16.to_be_bytes());
        assert_eq!(
            zone_destination(&body).unwrap(),
            ("203.0.113.20".into(), 7000)
        );
        assert!(zone_destination(&body[..129]).is_err());
        body[128..].fill(0);
        assert!(zone_destination(&body).is_err());
    }

    #[test]
    fn character_list_uses_ten_fixed_64_byte_name_fields() {
        let mut body = vec![0; 1620];
        put_string(&mut body[3 * 64..4 * 64], "ExampleCharacter").unwrap();
        assert!(character_exists(&body, "examplecharacter").unwrap());
        assert!(!character_exists(&body, "MissingCharacter").unwrap());
        assert!(character_exists(&body[..639], "ExampleCharacter").is_err());
    }
}
