//! A client generation's packets: what the bytes of each generation's zone
//! packets say, behind one interface the zone session reads through.
//!
//! A generation is what the client speaks, not who runs the server: P99 and
//! `EQEmu` both speak Titanium, and Project Quarm speaks `EQMac`. What a
//! generation does not read yet is simply absent, as with every
//! [`ServerType`](super::servers::ServerType) feature.

#[cfg(feature = "rof2")]
use super::admission::Rof2Admission;
use super::{
    admission::{Admission, EqMacAdmission, Handshake, TitaniumAdmission},
    coverage::{self, ServerMessage},
    login::{self, Credentials},
    servers::Shield,
    world, CharacterSession, ZoneDestination,
};
use crate::chat::{self, ChatEvent};
use crate::{
    assets::AssetSource,
    client::{CancellationToken, ClientCommand, ClientConfig, Events},
};
use anyhow::{bail, Result};
use eq_network_game::{
    command::EncodedCommand,
    message::Message,
    movement::{SpeedState, Speeds},
    request::{self, Request, Sender},
    GameDialect,
};
use eq_network_transport::Transport;
use std::{
    net::SocketAddr,
    sync::{atomic::AtomicBool, mpsc::Receiver},
};

/// How fast a client generation lets the player move, and whether it counts
/// them as carrying too much.
pub(super) type SpeedRule = fn(&SpeedState) -> Speeds;

/// One client generation's zone packets.
pub(super) trait Wire: Sync {
    /// Session-private origin attached to the exact decoded message, never local news.
    fn received(
        &self,
        opcode: u16,
        body: &[u8],
        item_rules: eq_network_game::inventory::ItemRules,
    ) -> super::doors::Received {
        super::doors::Received::ordinary(self.messages(opcode, body, item_rules))
    }

    /// The generation itself.
    fn dialect(&self) -> GameDialect;

    /// What a zone packet says; nothing where the generation does not read
    /// the packet yet. Shared inventory layouts use the server's item rules.
    fn messages(
        &self,
        _opcode: u16,
        _body: &[u8],
        _item_rules: eq_network_game::inventory::ItemRules,
    ) -> Vec<Message> {
        Vec::new()
    }

    /// What the generation's client answers by itself whenever a packet
    /// arrives, during admission or normal play; nothing for most packets.
    fn answer(&self, _opcode: u16, _body: &[u8]) -> Option<EncodedCommand> {
        None
    }

    /// The communication a zone packet carries, if it carries any.
    ///
    /// # Errors
    /// Returns an error when a communication packet is malformed.
    fn chat(&self, _opcode: u16, _body: &[u8], _include_raw: bool) -> Result<Option<ChatEvent>> {
        Ok(None)
    }

    /// What the session does with a message the generation's servers send,
    /// from the generation's table; nothing for one no server is listed as
    /// sending.
    fn coverage(&self, _opcode: u16) -> Option<ServerMessage> {
        None
    }

    /// The fastest the generation's client lets the player fall under the
    /// zone's gravity (its header's, if it gave one), in world units per
    /// second; none where it is unread.
    fn fall_speed(&self, _gravity: Option<f32>) -> Option<f32> {
        None
    }

    /// The speed the generation's client starts a jump at, in world units
    /// per second; none where it is unread.
    fn jump_speed(&self) -> Option<f32> {
        None
    }

    /// How the generation's client closes an open give or trade window.
    fn window_closes(&self) -> eq_network_game::exchange::WindowCloses;

    /// How far the generation's client lets the player reach doors,
    /// objects, merchants and the one they bandage.
    fn reaches(&self) -> &'static eq_network_game::reach::Reaches;

    /// How the generation's client gates the player's own position
    /// updates; none where it is unread.
    fn update_gate(&self) -> Option<eq_network_game::movement::UpdateGate> {
        None
    }

    /// How the generation's client numbers the player's own updates, a
    /// per-generation constant.
    fn update_counter(&self) -> eq_network_game::movement::UpdateCounter;

    /// Whether the generation's client reports its movement history
    /// (Titanium's 0x6a1b, row 6.653); none where it is unread.
    fn sends_movement_history(&self) -> bool {
        false
    }

    /// How long the generation's client waits after its logout before it
    /// closes the zone connection itself, reply or not; none where unread.
    fn logout_close(&self) -> Option<std::time::Duration> {
        None
    }

    /// How fast the generation's client lets the player move, from what the
    /// session knows of them: None from the rule when the player can't
    /// move. No rule where it is unread, and then only a host's
    /// [`eq_network_game::movement::MotionCommand::Configure`] grants movement.
    fn speeds(&self) -> Option<SpeedRule> {
        None
    }

    /// The packet that asks the server for what the session wants.
    ///
    /// # Errors
    /// Refuses a request the generation has not been built for, and one
    /// whose values its packet cannot carry.
    fn encode(&self, request: &Request, _sender: Sender<'_>) -> Result<EncodedCommand> {
        bail!("this client generation cannot send {request:?} yet")
    }

    /// Logs in the way the generation's client does, playing on the
    /// configured world or, when none is, the one the player chooses from
    /// the login server's list through `commands`: the session's
    /// credentials and the world server's address.
    ///
    /// # Errors
    /// Returns an error when the login server refuses the account or the
    /// configured server, or the generation has no login yet.
    fn login(
        &self,
        _config: &ClientConfig,
        _stop: &CancellationToken,
        _commands: Option<&Receiver<ClientCommand>>,
        _log: &mut Events<'_>,
    ) -> Result<(Credentials, String)> {
        bail!("this client generation cannot log in yet")
    }

    /// Enters the world the way the generation's client does: validation,
    /// the character list, and the handoff to the chosen character's zone.
    /// `world_only` stops at the list; `zoning` re-enters the world between
    /// zones. None when the session ends at the list.
    ///
    /// # Errors
    /// Returns an error when the world refuses the client or the character,
    /// or the generation has no world stage yet.
    fn world(
        &self,
        _context: &CharacterSession<'_>,
        _assets: &dyn AssetSource,
        _ip: &str,
        _flags: (bool, bool),
        _log: &mut Events<'_>,
    ) -> Result<Option<ZoneDestination>> {
        bail!("this client generation cannot enter the world yet")
    }

    /// Reads a zone server's handoff of the player straight to another zone:
    /// its address, and the file checksums the protection answers with.
    ///
    /// # Errors
    /// Returns an error when the handoff is malformed, or the generation has
    /// no direct handoff.
    fn handoff(
        &self,
        _shield: Option<&dyn Shield>,
        _packet: &[u8],
        _assets: &dyn AssetSource,
        _stop: &CancellationToken,
        _log: &mut Events<'_>,
    ) -> Result<(String, u16, Vec<u8>)> {
        bail!("this client generation cannot hand off between zones yet")
    }

    /// Connects to a zone server the way the generation's client does.
    ///
    /// # Errors
    /// Returns an error when the connection fails or the generation has no
    /// zone connection yet.
    fn connect_zone(&self, _address: SocketAddr, _stop: &AtomicBool) -> Result<Box<dyn Transport>> {
        bail!("this client generation cannot connect to a zone yet")
    }

    /// Asks the zone to admit the character, starting the generation's
    /// handshake.
    ///
    /// # Errors
    /// Returns an error when the entry cannot be sent, or the generation has
    /// no handshake yet.
    fn admit(
        &self,
        _character: &str,
        _revolution: f32,
        _handshake: &mut Handshake<'_, '_>,
    ) -> Result<Box<dyn Admission>> {
        bail!("this client generation cannot enter a zone yet")
    }
}

/// The Titanium client's packets, which P99 and `EQEmu` speak.
pub(super) struct Titanium;

impl Wire for Titanium {
    fn received(
        &self,
        opcode: u16,
        body: &[u8],
        item_rules: eq_network_game::inventory::ItemRules,
    ) -> super::doors::Received {
        if opcode == 0x4c24 {
            return super::doors::Received::titanium_spawn(body);
        }
        super::doors::Received::ordinary(self.messages(opcode, body, item_rules))
    }

    fn dialect(&self) -> GameDialect {
        GameDialect::Titanium
    }

    fn messages(
        &self,
        opcode: u16,
        body: &[u8],
        _item_rules: eq_network_game::inventory::ItemRules,
    ) -> Vec<Message> {
        eq_network_game::message::titanium(opcode, body)
    }

    fn chat(&self, opcode: u16, body: &[u8], include_raw: bool) -> Result<Option<ChatEvent>> {
        chat::parse(opcode, body, include_raw)
    }

    fn coverage(&self, opcode: u16) -> Option<ServerMessage> {
        coverage::titanium(opcode)
    }

    fn window_closes(&self) -> eq_network_game::exchange::WindowCloses {
        eq_network_game::exchange::TITANIUM_CLOSES
    }

    fn reaches(&self) -> &'static eq_network_game::reach::Reaches {
        &eq_network_game::reach::TITANIUM
    }

    /// The Titanium program closes the zone connection 3 seconds after its
    /// `OP_Logout` (sitting 9, T18 part one).
    fn logout_close(&self) -> Option<std::time::Duration> {
        Some(std::time::Duration::from_secs(3))
    }

    /// No server checks a Titanium fall's speed (`EQEmu` reads no z in its
    /// movement checks), so the guard holds it to the program's own fall
    /// under the zone's gravity.
    fn fall_speed(&self, gravity: Option<f32>) -> Option<f32> {
        Some(eq_network_game::movement::fall_speed(gravity))
    }

    fn jump_speed(&self) -> Option<f32> {
        Some(eq_network_game::movement::JUMP_SPEED)
    }

    fn update_gate(&self) -> Option<eq_network_game::movement::UpdateGate> {
        Some(eq_network_game::movement::UpdateGate::Flagged {
            pack: |sample| sample.packet(),
            rule: eq_network_game::movement::TITANIUM_FLAGS,
        })
    }

    fn update_counter(&self) -> eq_network_game::movement::UpdateCounter {
        eq_network_game::movement::TITANIUM_UPDATE_COUNTER
    }

    fn sends_movement_history(&self) -> bool {
        true
    }

    fn speeds(&self) -> Option<SpeedRule> {
        Some(eq_network_game::movement::titanium_speeds)
    }

    fn encode(&self, request: &Request, sender: Sender<'_>) -> Result<EncodedCommand> {
        request::titanium(request, sender)
    }

    fn login(
        &self,
        config: &ClientConfig,
        stop: &CancellationToken,
        commands: Option<&Receiver<ClientCommand>>,
        log: &mut Events<'_>,
    ) -> Result<(Credentials, String)> {
        login::titanium(config, stop, commands, log)
    }

    fn world(
        &self,
        context: &CharacterSession<'_>,
        assets: &dyn AssetSource,
        ip: &str,
        flags: (bool, bool),
        log: &mut Events<'_>,
    ) -> Result<Option<ZoneDestination>> {
        world::titanium(context, assets, ip, flags, log)
    }

    fn handoff(
        &self,
        shield: Option<&dyn Shield>,
        packet: &[u8],
        assets: &dyn AssetSource,
        stop: &CancellationToken,
        log: &mut Events<'_>,
    ) -> Result<(String, u16, Vec<u8>)> {
        world::decode_destination_serviced(
            shield,
            packet,
            assets,
            stop,
            || {
                std::thread::sleep(std::time::Duration::from_millis(10));
                Ok(())
            },
            log,
        )
    }

    /// Titanium zones speak the modern transport, answering session
    /// requests.
    fn connect_zone(&self, address: SocketAddr, stop: &AtomicBool) -> Result<Box<dyn Transport>> {
        let session = crate::transport::Session::connect_cancellable(address, true, stop)?;
        Ok(Box::new(session.with_titanium_zone_timeouts()))
    }

    fn admit(
        &self,
        character: &str,
        revolution: f32,
        handshake: &mut Handshake<'_, '_>,
    ) -> Result<Box<dyn Admission>> {
        Ok(Box::new(TitaniumAdmission::start(
            character, revolution, handshake,
        )?))
    }
}

/// The `EQMac` client's packets, which Project Quarm and TAKP speak.
pub(super) struct EqMac;

impl Wire for EqMac {
    fn dialect(&self) -> GameDialect {
        GameDialect::EqMac
    }

    fn messages(
        &self,
        opcode: u16,
        body: &[u8],
        item_rules: eq_network_game::inventory::ItemRules,
    ) -> Vec<Message> {
        eq_network_game::message::eqmac_with(opcode, body, item_rules)
    }

    /// Quarm's DLL version checks.
    fn answer(&self, opcode: u16, body: &[u8]) -> Option<EncodedCommand> {
        eq_network_game::quarm::answer(opcode, body)
    }

    fn chat(&self, opcode: u16, body: &[u8], include_raw: bool) -> Result<Option<ChatEvent>> {
        chat::parse_for(GameDialect::EqMac, opcode, body, include_raw)
    }

    fn coverage(&self, opcode: u16) -> Option<ServerMessage> {
        coverage::eqmac(opcode)
    }

    fn fall_speed(&self, gravity: Option<f32>) -> Option<f32> {
        Some(eq_network_game::movement::fall_speed(gravity))
    }

    fn jump_speed(&self) -> Option<f32> {
        Some(eq_network_game::movement::JUMP_SPEED)
    }

    fn reaches(&self) -> &'static eq_network_game::reach::Reaches {
        &eq_network_game::reach::EQMAC
    }

    fn window_closes(&self) -> eq_network_game::exchange::WindowCloses {
        eq_network_game::exchange::EQMAC_CLOSES
    }

    fn update_gate(&self) -> Option<eq_network_game::movement::UpdateGate> {
        Some(eq_network_game::movement::UpdateGate::Flagged {
            pack: eq_network_game::quarm::client_update,
            rule: eq_network_game::movement::EQMAC_FLAGS,
        })
    }

    fn update_counter(&self) -> eq_network_game::movement::UpdateCounter {
        eq_network_game::movement::UpdateCounter::PerUpdate
    }

    fn speeds(&self) -> Option<SpeedRule> {
        Some(eq_network_game::movement::eqmac_speeds)
    }

    fn encode(&self, request: &Request, sender: Sender<'_>) -> Result<EncodedCommand> {
        request::eqmac(request, sender)
    }

    fn login(
        &self,
        config: &ClientConfig,
        stop: &CancellationToken,
        commands: Option<&Receiver<ClientCommand>>,
        log: &mut Events<'_>,
    ) -> Result<(Credentials, String)> {
        login::eqmac::login(config, stop, commands, log)
    }

    /// `EQMac`'s world sends no manifest; between zones it names the
    /// character in play rather than listing them all.
    fn world(
        &self,
        context: &CharacterSession<'_>,
        _assets: &dyn AssetSource,
        ip: &str,
        flags: (bool, bool),
        log: &mut Events<'_>,
    ) -> Result<Option<ZoneDestination>> {
        world::eqmac::world(context, ip, flags, log)
    }

    fn handoff(
        &self,
        _shield: Option<&dyn Shield>,
        packet: &[u8],
        _assets: &dyn AssetSource,
        _stop: &CancellationToken,
        _log: &mut Events<'_>,
    ) -> Result<(String, u16, Vec<u8>)> {
        let (host, port) = world::eqmac::zone_destination(packet)?;
        Ok((host, port, Vec::new()))
    }

    /// `EQMac` zones speak the legacy transport.
    fn connect_zone(&self, address: SocketAddr, stop: &AtomicBool) -> Result<Box<dyn Transport>> {
        Ok(Box::new(
            crate::old_transport::OldSession::connect_cancellable(address, stop)?,
        ))
    }

    /// `EQMac`'s handshake; the player stands where their own spawn puts
    /// them, so the profile's turn goes unused.
    fn admit(
        &self,
        character: &str,
        _revolution: f32,
        handshake: &mut Handshake<'_, '_>,
    ) -> Result<Box<dyn Admission>> {
        Ok(Box::new(EqMacAdmission::start(character, handshake)?))
    }
}

/// The `RoF2` client's packets: a placeholder. It logs in, enters the
/// world and the zone the way stock `EQEmu` expects the `RoF2` client to
/// (inferred, 6.497, 6.499 and 6.501), and reads the zone's spawn records
/// (6.510); everything else keeps the trait's refusal, so it sends nothing
/// in the zone and reads nothing more there.
/// Nothing reaches the login either: a configuration for the `RoF2`
/// generation is refused before a session starts.
pub(super) struct Rof2;

impl Wire for Rof2 {
    fn dialect(&self) -> GameDialect {
        GameDialect::Rof2
    }

    #[cfg(feature = "rof2")]
    fn coverage(&self, opcode: u16) -> Option<ServerMessage> {
        coverage::rof2(opcode)
    }

    /// Its spawn records only, as stock `EQEmu` writes them (inferred,
    /// 6.510).
    #[cfg(feature = "rof2")]
    fn messages(
        &self,
        opcode: u16,
        body: &[u8],
        _item_rules: eq_network_game::inventory::ItemRules,
    ) -> Vec<Message> {
        eq_network_game::message::rof2(opcode, body)
    }

    /// Its chat and the server's own lines, as stock `EQEmu` writes them
    /// (inferred, 6.521).
    #[cfg(feature = "rof2")]
    fn chat(&self, opcode: u16, body: &[u8], include_raw: bool) -> Result<Option<ChatEvent>> {
        chat::parse_for(GameDialect::Rof2, opcode, body, include_raw)
    }

    /// Titanium's rule, as the update counter is (inferred: the `RoF2`
    /// program's own is unread). The server's run and walk speeds are
    /// the `RoF2` profile's.
    fn speeds(&self) -> Option<SpeedRule> {
        Some(eq_network_game::movement::titanium_speeds)
    }

    /// The requests built for `RoF2` so far; the rest are refused by name.
    #[cfg(feature = "rof2")]
    fn encode(&self, request: &Request, sender: Sender<'_>) -> Result<EncodedCommand> {
        eq_network_game::rof2_requests::encode(request, sender)
    }

    #[cfg(feature = "rof2")]
    fn login(
        &self,
        config: &ClientConfig,
        stop: &CancellationToken,
        commands: Option<&Receiver<ClientCommand>>,
        log: &mut Events<'_>,
    ) -> Result<(Credentials, String)> {
        login::rof2(config, stop, commands, log)
    }

    #[cfg(feature = "rof2")]
    fn world(
        &self,
        context: &CharacterSession<'_>,
        assets: &dyn AssetSource,
        ip: &str,
        flags: (bool, bool),
        log: &mut Events<'_>,
    ) -> Result<Option<ZoneDestination>> {
        world::rof2::world(context, assets, ip, flags, log)
    }

    /// Stock `EQEmu`'s zones speak the modern transport to the `RoF2` client
    /// as they do to Titanium's (inferred, 6.501).
    #[cfg(feature = "rof2")]
    fn connect_zone(&self, address: SocketAddr, stop: &AtomicBool) -> Result<Box<dyn Transport>> {
        Ok(Box::new(crate::transport::Session::connect_cancellable(
            address, true, stop,
        )?))
    }

    #[cfg(feature = "rof2")]
    fn admit(
        &self,
        character: &str,
        revolution: f32,
        handshake: &mut Handshake<'_, '_>,
    ) -> Result<Box<dyn Admission>> {
        Ok(Box::new(Rof2Admission::start(
            character, revolution, handshake,
        )?))
    }

    fn window_closes(&self) -> eq_network_game::exchange::WindowCloses {
        // Titanium's, inferred for RoF2 (6.489).
        eq_network_game::exchange::TITANIUM_CLOSES
    }

    fn reaches(&self) -> &'static eq_network_game::reach::Reaches {
        // Titanium's, inferred for RoF2 (6.489).
        &eq_network_game::reach::TITANIUM
    }

    fn update_counter(&self) -> eq_network_game::movement::UpdateCounter {
        // Titanium's, inferred for RoF2 (6.489).
        eq_network_game::movement::TITANIUM_UPDATE_COUNTER
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eq_network_game::inventory::ItemRules;

    /// A player with a spawn.
    const PLAYER: Sender<'static> = Sender {
        name: "Tester",
        spawn_id: Some(7),
    };

    /// Bodies a server could send under any opcode: every short length,
    /// lengths around the fixed records' sizes, and each filled with
    /// zeros, with ones and with noise.
    fn hostile_bodies() -> Vec<Vec<u8>> {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut noise = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state.to_le_bytes()[0]
        };
        let lengths = (0..=40).chain([
            63, 64, 65, 99, 100, 127, 128, 255, 256, 257, 511, 512, 1023, 1024, 1791, 1792, 4096,
        ]);
        lengths
            .flat_map(|length| {
                [
                    vec![0; length],
                    vec![0xff; length],
                    (0..length).map(|_| noise()).collect(),
                ]
            })
            .collect()
    }

    /// Every opcode with every hostile body, for one generation. A panic
    /// here would end the player's session on the session thread.
    fn never_panics(wire: &(impl Wire + std::panic::RefUnwindSafe), rules: ItemRules) {
        let bodies = hostile_bodies();
        let mut panics = Vec::new();
        for opcode in 0..=u16::MAX {
            for body in &bodies {
                let read = std::panic::catch_unwind(|| {
                    let _ = wire.messages(opcode, body, rules);
                    let _ = wire.answer(opcode, body);
                    let _ = wire.chat(opcode, body, true);
                    let _ = wire.chat(opcode, body, false);
                });
                if read.is_err() {
                    panics.push((opcode, body.len(), body.first().copied()));
                    break;
                }
            }
        }
        assert!(
            panics.is_empty(),
            "{} opcodes panic on a hostile body (opcode, length, first byte): {panics:x?}",
            panics.len()
        );
    }

    #[test]
    fn titanium_reads_any_bytes_without_a_panic() {
        never_panics(&Titanium, ItemRules::Takp);
    }

    #[test]
    fn eqmac_reads_any_bytes_without_a_panic() {
        never_panics(&EqMac, ItemRules::Quarm);
    }

    #[test]
    fn rof2_reads_any_bytes_without_a_panic() {
        never_panics(&Rof2, ItemRules::Takp);
    }

    #[test]
    fn titanium_reads_what_the_titanium_decoders_read() {
        // A logout reply: the server ends the session.
        let read = Titanium.messages(0x3cdc, &[], ItemRules::Takp);
        assert!(matches!(read.as_slice(), [Message::LoggedOut]), "{read:?}");
    }

    #[test]
    fn each_generation_sends_its_own_camp_and_eqmac_nothing_it_has_not_built() {
        assert_eq!(
            Titanium.encode(&Request::Camp, PLAYER).unwrap(),
            eq_network_game::command::titanium_camp()
        );
        assert_eq!(
            EqMac.encode(&Request::Camp, PLAYER).unwrap(),
            eq_network_game::quarm::camp()
        );
        assert_eq!(
            EqMac.encode(&Request::Jump, PLAYER).unwrap(),
            eq_network_game::quarm::jump()
        );
        assert!(EqMac.encode(&Request::ShowHelm(true), PLAYER).is_err());
    }

    #[test]
    fn each_generation_sends_chat_its_own_way() {
        use eq_network_game::chat::OutboundChat;
        let say = Request::Command(eq_network_game::command::GameCommand::SendChat(
            OutboundChat::Say("Hail".into()),
        ));
        assert_eq!(Titanium.encode(&say, PLAYER).unwrap().opcode, 0x1004);
        assert_eq!(EqMac.encode(&say, PLAYER).unwrap().opcode, 0x0741);
    }

    #[test]
    fn each_generation_reads_its_own_layouts() {
        use eq_network_game::quarm::ZONE_LOGOUT_REPLY;
        // Each generation's logout reply means nothing to the other.
        assert!(EqMac.messages(0x3cdc, &[], ItemRules::Takp).is_empty());
        assert!(matches!(
            EqMac.messages(ZONE_LOGOUT_REPLY, &[], ItemRules::Takp)[..],
            [Message::LoggedOut]
        ));
        assert!(Titanium
            .messages(ZONE_LOGOUT_REPLY, &[], ItemRules::Takp)
            .is_empty());
        // An opcode that carries no communication in either generation.
        assert!(EqMac.chat(0x0001, &[], false).unwrap().is_none());
        assert!(Titanium.chat(0x0001, &[], false).unwrap().is_none());
    }

    /// Bodies to probe a generation's decoders with: none, a byte, and
    /// longer ones of two fills behind a plausible spawn id. Every decoder
    /// makes something of a single byte, if only an unreadable message, so
    /// the byte alone finds each one; the longer bodies are for a decoder
    /// that passes over what is too short.
    fn probes() -> Vec<Vec<u8>> {
        let mut bodies = vec![Vec::new()];
        for length in [1, 4, 16, 64, 256, 1024, 8192] {
            for fill in [0, 0xff] {
                let mut body = vec![fill; length];
                if length >= 2 {
                    body[..2].copy_from_slice(&7u16.to_le_bytes());
                }
                bodies.push(body);
            }
        }
        // The strict delegation decoder needs its exact 92-byte layout;
        // the generic spawn-ID prefix is not a known delegation ability.
        bodies.push(
            eq_network_game::raid::delegation::request(
                eq_network_game::raid::delegation::Role::MainAssist,
                "Member",
            )
            .expect("valid bounded native Raid delegation fixture")
            .body,
        );
        // Exact usable Find geometry: destination then a remaining y/x/z
        // triple; no target/request identity is present in these rows.
        bodies.push(
            [5.0f32, -2.0, 7.0, -8.0, 9.0, 10.0]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect(),
        );
        bodies
    }

    /// Whether a generation's zone decoders make anything of an opcode: a
    /// message, communication (or a malformed one), or an answer.
    fn decodes(wire: &dyn Wire, opcode: u16, bodies: &[Vec<u8>]) -> bool {
        bodies.iter().any(|body| {
            !wire.messages(opcode, body, ItemRules::Takp).is_empty()
                || !matches!(wire.chat(opcode, body, false), Ok(None))
                || wire.answer(opcode, body).is_some()
        })
    }

    #[test]
    fn each_generation_lists_as_read_exactly_what_its_decoders_read() {
        let bodies = probes();
        for (generation, wire) in [
            ("Titanium", &Titanium as &dyn Wire),
            ("EQMac", &EqMac),
            ("RoF2", &Rof2),
        ] {
            for opcode in 0..=u16::MAX {
                let listed = wire
                    .coverage(opcode)
                    .is_some_and(|message| message.readers().iter().any(|reader| reader.decodes()));
                let decoded = decodes(wire, opcode, &bodies);
                assert!(
                    decoded == listed,
                    "{generation} 0x{opcode:04x}: {}",
                    if decoded {
                        "its decoders read it, but its table does not list it read by them"
                    } else {
                        "its table lists it read by its decoders, which make nothing of it"
                    }
                );
            }
        }
    }

    #[test]
    fn the_rof2_placeholder_sends_nothing_and_reads_only_spawns() {
        use crate::client::{ClientConfig, ServerProtocol};
        use eq_network_game::chat::OutboundChat;
        let config = ClientConfig::for_protocol(
            ServerProtocol::EqEmuRof2,
            "ACCOUNT",
            "PASSWORD",
            "Server",
            "",
        );
        // Its login is built (and tested in `login`); only the feature
        // build accepts the configuration.
        #[cfg(feature = "rof2")]
        config.validate().unwrap();
        #[cfg(not(feature = "rof2"))]
        assert_eq!(
            config.validate().unwrap_err().to_string(),
            eq_network_game::ROF2_REFUSAL
        );
        // Its world stage and zone entry are built (and tested in
        // `world::rof2` and `admission::rof2`); the handoff between zones
        // still refuses.
        let assets = crate::assets::Assets {
            client: "none".into(),
            files: std::collections::BTreeMap::new(),
        };
        let mut handler = |_| Ok(());
        let mut log = Events::new(&config, &mut handler);
        let handoff = Rof2
            .handoff(
                None,
                &[0; 130],
                &assets,
                &CancellationToken::default(),
                &mut log,
            )
            .err()
            .unwrap();
        assert_eq!(
            handoff.to_string(),
            "this client generation cannot hand off between zones yet"
        );
        drop(log);
        // A chat line is built and a request `RoF2` has no number for is not.
        let say = Request::Command(eq_network_game::command::GameCommand::SendChat(
            OutboundChat::Say("Hail".into()),
        ));
        #[cfg(feature = "rof2")]
        assert_eq!(Rof2.encode(&say, PLAYER).unwrap().opcode, 0x2b2d);
        #[cfg(not(feature = "rof2"))]
        assert!(Rof2.encode(&say, PLAYER).is_err());
        #[cfg(feature = "rof2")]
        assert_eq!(Rof2.encode(&Request::Jump, PLAYER).unwrap().opcode, 0x31f4);
        let refused = Rof2.encode(&Request::MoveLog, PLAYER).unwrap_err();
        assert!(
            refused
                .to_string()
                .starts_with("this client generation cannot send"),
            "{refused}"
        );
        assert!(Rof2.messages(0x3cdc, &[], ItemRules::Takp).is_empty());
        // Its zone decoder (6.510) is there only with the build feature.
        #[cfg(feature = "rof2")]
        assert!(matches!(
            Rof2.messages(0x5089, &[0; 3], ItemRules::Takp)[..],
            [Message::Unreadable { .. }]
        ));
        assert!(Rof2.chat(0x1004, &[0; 200], false).unwrap().is_none());
        assert!(Rof2.coverage(0x1004).is_none());
        assert!(Rof2.fall_speed(None).is_none());
        assert!(Rof2.jump_speed().is_none());
        assert!(Rof2.logout_close().is_none());
        assert_eq!(Rof2.dialect(), GameDialect::Rof2);
    }

    #[test]
    fn rof2_moves_the_player_at_the_speeds_the_profile_gives() {
        let state = |rate| eq_network_game::movement::SpeedState {
            run: 0.7,
            walk: 0.46,
            level: 10,
            hit_points: None,
            rate,
            weight: 0,
            capacity: 100,
            sneaking: false,
            ducking: false,
            zone_id: 2,
            swimming_skill: None,
        };
        let rule = Rof2.speeds().expect("RoF2 has a speed rule");
        let moving = rule(&state(0)).motion.expect("a free player moves");
        assert!((moving.units_per_second - 29.866_667).abs() < 0.01);
        // A rooted player is granted no speed.
        let rooted = rule(&state(-10_000));
        assert!(rooted.motion.is_none() && rooted.rooted);
    }

    #[test]
    fn only_eqmac_answers_version_checks_by_itself() {
        use eq_network_game::quarm::{dll_version_message, ZONE_SPAWN_APPEARANCE};
        let check = [0, 0, 0, 1, 0, 0, 4, 0];
        let reply = EqMac.answer(ZONE_SPAWN_APPEARANCE, &check).unwrap();
        assert_eq!(reply.body, dll_version_message(true));
        assert!(Titanium.answer(ZONE_SPAWN_APPEARANCE, &check).is_none());
    }
}
