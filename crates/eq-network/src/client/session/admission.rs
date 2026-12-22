//! The zone handshake: the entry the client sends, what the zone sends
//! before the player can act, the client's answers, and the player it
//! admits. Each client generation has its own, behind [`Admission`]:
//! Titanium's is here, `EQMac`'s in [`eqmac`] and `RoF2`'s in [`rof2`].
//! Everything else the zone says meanwhile goes to the
//! features, which stage it for the admission.
use super::{
    bail, cstr, ensure, feature::World, le32, put_string, servers::Shield, ClientEvent,
    ConnectionStage, ConnectionState, Context, Events, Result,
};
use crate::world::{PlayerState, Position};
use eq_network_game::{
    filters,
    zones::{self, ZoneDescription},
    GameDialect,
};
use eq_network_transport::{Application, Transport};

mod eqmac;
#[cfg(feature = "rof2")]
mod rof2;
pub(in crate::client) use eqmac::EqMacAdmission;
#[cfg(feature = "rof2")]
pub(in crate::client) use rof2::Rof2Admission;
#[cfg(all(test, feature = "rof2"))]
pub(super) use rof2::READS as ROF2_READS;

/// What lets this feature, and no other, write its part of the shared world.
pub(super) struct Owner(());

/// This feature's token for [`super::feature::Owned::write`].
const OWNER: Owner = Owner(());

const PROFILE_OPCODE: u16 = 0x75df;
const WEATHER_OPCODE: u16 = 0x254d;
const SPAWN_OPCODE: u16 = 0x7213;
const DESCRIPTION_OPCODE: u16 = 0x0920;
const EXPERIENCE_OPCODE: u16 = 0x0587;
/// P99's zone refusing the client's validation: P99 only, never sent by
/// `EQEmu`, and not in the official Titanium program (Titanium sitting 6;
/// Settle results section 7). Reading it only ends the admission.
const REJECTED_OPCODE: u16 = 0x1252;
/// The Titanium profile's length.
const PROFILE_LENGTH: usize = 19592;
/// Where the profile keeps the player's saved position and heading.
const SAVED_POSITION: [usize; 4] = [13116, 13120, 13124, 13128];

/// What a zone handshake works with besides the world: the connection, the
/// world's protection and file checksums, and the host's events.
pub(in crate::client) struct Handshake<'a, 'e> {
    /// The zone connection.
    pub(in crate::client) session: &'a mut dyn Transport,
    /// The world's protection, on servers that have one.
    pub(in crate::client) shield: &'a mut Option<Box<dyn Shield>>,
    /// The login session's key, which the protection decrypts with.
    pub(in crate::client) key: &'a [u8],
    /// The file checksums the protection answers with.
    pub(in crate::client) checksums: &'a mut [u8],
    /// The host's events.
    pub(in crate::client) log: &'a mut Events<'e>,
    /// The character's server filters, sent at zone-in.
    pub(in crate::client) filters: &'a eq_network_game::filters::ServerFilters,
}

/// One client generation's zone handshake in progress.
pub(in crate::client) trait Admission {
    /// How far the handshake has come, for the host's diagnostics.
    fn stage(&self) -> &'static str;

    /// Takes one packet of the handshake, answering it as the client must.
    /// When the handshake finishes, returns the zone and the separate
    /// outcome of decoding the player snapshot.
    ///
    /// # Errors
    /// Returns an error when the zone refuses the character or sends a
    /// malformed part of the handshake.
    fn read(
        &mut self,
        packet: &mut Application,
        world: &mut World,
        handshake: &mut Handshake<'_, '_>,
    ) -> Result<Option<HandshakeComplete>>;

    /// Whether the packet [`Admission::read`] took last is the handshake's
    /// alone, which no decoder reads as well. False for most:
    /// `RoF2`'s own spawn is the exception, which comes under the number
    /// every other spawn comes under.
    fn kept(&self) -> bool {
        false
    }

    /// Whether the handshake used the packet [`Admission::read`] took last:
    /// false for one it does not read, and for one it reads only at another
    /// step or has already.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the zone's gap records are its first reader")
    )]
    fn took(&self) -> bool;
}

/// A completed handshake with the zone. The snapshot can fail independently
/// of the wire exchange.
pub(in crate::client) struct HandshakeComplete {
    pub(super) player: Result<PlayerState>,
    pub(super) zone: Zone,
}

/// How far Titanium's handshake has come. Each step takes only its own
/// messages: a repeat, or one that comes early or late, is left alone, so
/// the client answers each of the zone's messages once.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Stage {
    /// The entry was sent; the profile, the player's spawn and the weather
    /// arrive in any order.
    Entering,
    /// All three came and the client asked for the zone.
    Requested,
    /// The zone described itself; it reports experience next.
    Described,
    /// The client answered the first experience report; the second finishes
    /// the handshake.
    Answered,
    /// The handshake is complete.
    Complete,
}

/// The zone described during the handshake.
pub(in crate::client) struct Zone {
    /// Its short name.
    pub(in crate::client) name: String,
    /// Its far clip distance, when the description gives one.
    pub(super) far_clip: Option<f32>,
    /// Its sky and fog, when the description gives them.
    pub(super) sky: Option<eq_network_game::clock::ZoneSky>,
    /// The rest of its description, when it could be read. The zone reads
    /// every header, this one too, and tells of one it cannot read.
    pub(super) description: Option<ZoneDescription>,
}

/// Titanium's handshake in progress.
pub(super) struct TitaniumAdmission {
    character: String,
    /// A full turn in the headings a saved profile carries.
    revolution: f32,
    profile: Option<Vec<u8>>,
    spawn: Option<Vec<u8>>,
    weather: bool,
    zone: Option<Zone>,
    /// The step under way.
    stage: Stage,
    /// Whether the packet read last was used.
    took: bool,
}

impl TitaniumAdmission {
    /// Asks the zone to admit the character.
    ///
    /// # Errors
    /// Returns an error when the entry cannot be sent or the protection
    /// refuses it.
    pub(super) fn start(
        character: &str,
        revolution: f32,
        handshake: &mut Handshake<'_, '_>,
    ) -> Result<Self> {
        handshake.session.send(0x7752, &0u32.to_le_bytes())?;
        let mut entry = vec![0; 68];
        put_string(&mut entry[4..], character)?;
        if let Some(shield) = handshake.shield.as_mut() {
            shield.zone_entry(&entry)?;
        }
        handshake.session.send(SPAWN_OPCODE, &entry)?;
        handshake
            .log
            .send(ClientEvent::Progress(ConnectionStage::LoadingCharacter))?;
        Ok(Self {
            character: character.to_owned(),
            revolution,
            profile: None,
            spawn: None,
            weather: false,
            zone: None,
            stage: Stage::Entering,
            took: false,
        })
    }

    /// The player's profile: where the server saved them, and their zone.
    fn profile(&mut self, body: &[u8], world: &mut World) -> Result<()> {
        ensure!(
            body.len() == PROFILE_LENGTH,
            "unexpected Titanium player profile size"
        );
        let float = |offset: usize| {
            f32::from_le_bytes(body[offset..offset + 4].try_into().expect("bounded"))
        };
        ensure!(
            SAVED_POSITION
                .iter()
                .all(|offset| float(*offset).is_finite()),
            "invalid player position"
        );
        // The player stands where the server saved them until they can move.
        world.body.place(Position {
            x: float(13116),
            y: float(13120),
            z: float(13124),
            heading: crate::world::profile_heading(float(13128), self.revolution),
        });
        *world.zone.write(&OWNER) = (
            u16::from_le_bytes(body[13276..13278].try_into()?),
            u16::from_le_bytes(body[13278..13280].try_into()?),
        );
        self.profile = Some(body.to_vec());
        Ok(())
    }
}

impl Admission for TitaniumAdmission {
    fn stage(&self) -> &'static str {
        match self.stage {
            Stage::Entering => "Entering",
            Stage::Requested => "Requested",
            Stage::Described => "Described",
            Stage::Answered => "Answered",
            Stage::Complete => "Complete",
        }
    }

    /// Takes one packet of the handshake, answering it as the client must.
    /// Builds the snapshot from the profile and own spawn once the exchange
    /// has finished.
    fn read(
        &mut self,
        packet: &mut Application,
        world: &mut World,
        handshake: &mut Handshake<'_, '_>,
    ) -> Result<Option<HandshakeComplete>> {
        self.took = true;
        let mut completed = None;
        match (self.stage, packet.opcode) {
            (Stage::Entering, PROFILE_OPCODE) => self.profile(&packet.body, world)?,
            (Stage::Entering, WEATHER_OPCODE) => self.weather = true,
            (Stage::Entering, SPAWN_OPCODE) if self.spawn.is_none() => {
                if let Some(shield) = handshake.shield.as_mut() {
                    shield.player_spawn(&mut packet.body, handshake.key)?;
                }
                ensure!(
                    packet.body.len() == 385
                        && cstr(&packet.body[7..71])
                            .eq_ignore_ascii_case(self.character.as_bytes()),
                    "zone returned a different character spawn"
                );
                let id = u16::try_from(le32(&packet.body[340..344]))
                    .context("spawn ID exceeds Titanium position field")?;
                world.body.own(id);
                *world.own_spawn.write(&OWNER) = Some(id);
                // The own record uses the same kind byte as titanium_spawns.
                if packet.body[83] == 0 {
                    world.spawns.own_player(id);
                }
                self.spawn = Some(packet.body.clone());
            }
            (Stage::Requested, DESCRIPTION_OPCODE) => {
                ensure!(packet.body.len() >= 96, "truncated zone description");
                let name = String::from_utf8_lossy(cstr(&packet.body[64..96])).into_owned();
                handshake.log.name_zone(&name);
                handshake.log.status(
                    ConnectionState::Zoning,
                    *world.packets,
                    Some(handshake.session.last_received_seconds()),
                    handshake.session.ping_times(),
                )?;
                self.zone = Some(Zone {
                    name,
                    far_clip: crate::world::titanium_far_clip(&packet.body),
                    sky: eq_network_game::clock::titanium_zone_sky(&packet.body),
                    description: zones::titanium_description(&packet.body).ok(),
                });
                handshake.session.send(0x067a, &0u32.to_le_bytes())?;
                handshake.session.send(0x5e3a, &0u32.to_le_bytes())?;
                handshake.session.send(0x7752, &0u32.to_le_bytes())?;
                handshake.session.send(0x0322, &[])?;
                self.stage = Stage::Described;
            }
            (Stage::Described, EXPERIENCE_OPCODE) => {
                handshake.session.send(EXPERIENCE_OPCODE, &[])?;
                self.stage = Stage::Answered;
            }
            (Stage::Answered, EXPERIENCE_OPCODE) => {
                let filters = filters::encode(GameDialect::Titanium, handshake.filters)?;
                handshake.session.send(filters.opcode, &filters.body)?;
                handshake.session.send(0x5e20, &[])?;
                handshake.session.send(0x0c11, &1u32.to_le_bytes())?;
                self.stage = Stage::Complete;
                let player = crate::world::titanium_player(
                    self.profile.as_deref().unwrap_or_default(),
                    self.spawn.as_deref().unwrap_or_default(),
                    self.revolution,
                );
                completed = self
                    .zone
                    .take()
                    .map(|zone| HandshakeComplete { player, zone });
            }
            // A refusal ends the admission at any step of it.
            (
                Stage::Entering | Stage::Requested | Stage::Described | Stage::Answered,
                REJECTED_OPCODE,
            ) => bail!("server rejected zone validation"),
            _ => self.took = false,
        }
        if self.stage == Stage::Entering
            && self.profile.is_some()
            && self.spawn.is_some()
            && self.weather
        {
            if let Some(shield) = handshake.shield.as_ref() {
                // Latched before the send: a failed send ends the admission,
                // and the history stays closed either way.
                *world.validated.write(&OWNER) = true;
                shield.answer(handshake.checksums)?;
                handshake.session.send(0x1251, handshake.checksums)?;
            }
            handshake.session.send(0x7ac5, &[])?;
            handshake.session.send(0x367d, &[])?;
            handshake.session.send(0x5966, &[])?;
            self.stage = Stage::Requested;
            handshake
                .log
                .send(ClientEvent::Progress(ConnectionStage::EnteringWorld))?;
        }
        Ok(completed)
    }

    fn took(&self) -> bool {
        self.took
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::ClientConfig;

    /// A connection that remembers what the client sent.
    #[derive(Default)]
    struct Wire(Vec<u16>);

    impl Transport for Wire {
        fn send(&mut self, opcode: u16, _body: &[u8]) -> Result<()> {
            self.0.push(opcode);
            Ok(())
        }

        fn receive(&mut self) -> Result<Option<Application>> {
            Ok(None)
        }

        fn close(&mut self) -> Result<()> {
            Ok(())
        }

        fn last_received_seconds(&self) -> u64 {
            0
        }
    }

    fn packet(opcode: u16, body: Vec<u8>) -> Application {
        Application { opcode, body }
    }

    #[test]
    fn the_handshake_answers_the_zone_in_turn_and_admits_on_the_second_report() {
        let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "Tester");
        let mut handler = |_| Ok(());
        let mut log = Events::new(&config, &mut handler);
        let mut wire = Wire::default();
        let mut world = World::new(5);
        let mut shield = None;
        let mut checksums = [];
        let mut handshake = Handshake {
            session: &mut wire,
            shield: &mut shield,
            key: &[],
            checksums: &mut checksums,
            log: &mut log,
            filters: &eq_network_game::filters::ServerFilters::default(),
        };
        let mut admission = TitaniumAdmission::start("Tester", 512.0, &mut handshake).unwrap();
        let mut spawn = vec![0; 385];
        spawn[7..13].copy_from_slice(b"Tester");
        spawn[340..344].copy_from_slice(&9u32.to_le_bytes());
        let mut description = vec![0; 700];
        description[64..72].copy_from_slice(b"qeytoqrg");
        description[96..106].copy_from_slice(b"Test Hills");
        let mut read = |admission: &mut TitaniumAdmission, world: &mut World, opcode, body| {
            admission
                .read(&mut packet(opcode, body), world, &mut handshake)
                .unwrap()
        };
        // The profile, spawn and weather come in any order.
        assert!(read(&mut admission, &mut world, WEATHER_OPCODE, Vec::new()).is_none());
        assert!(read(&mut admission, &mut world, SPAWN_OPCODE, spawn).is_none());
        assert_eq!(world.own_spawn, Some(9));
        assert_eq!(admission.stage, Stage::Entering);
        read(
            &mut admission,
            &mut world,
            PROFILE_OPCODE,
            vec![0; PROFILE_LENGTH],
        );
        assert_eq!(admission.stage, Stage::Requested);
        // A report before the description is not one of the two.
        read(&mut admission, &mut world, EXPERIENCE_OPCODE, Vec::new());
        assert_eq!(admission.stage, Stage::Requested);
        read(&mut admission, &mut world, DESCRIPTION_OPCODE, description);
        assert_eq!(admission.stage, Stage::Described);
        read(&mut admission, &mut world, EXPERIENCE_OPCODE, Vec::new());
        assert_eq!(admission.stage, Stage::Answered);
        assert!(world.admitted.is_none());
        let HandshakeComplete { player, zone } =
            read(&mut admission, &mut world, EXPERIENCE_OPCODE, Vec::new()).unwrap();
        assert_eq!(player.unwrap().spawn_id, 9);
        assert_eq!(zone.name, "qeytoqrg");
        assert_eq!(zone.description.unwrap().long_name, "Test Hills");
        assert_eq!(admission.stage, Stage::Complete);
        assert!(!world.ready());
        // Once complete, the handshake takes nothing more.
        assert!(read(&mut admission, &mut world, EXPERIENCE_OPCODE, Vec::new()).is_none());
        drop(read);
        // Without a protection there is no validation exchange.
        assert!(!*world.validated);
        // Titanium's answers, in the order the client sends them.
        assert_eq!(
            wire.0,
            [
                0x7752,
                SPAWN_OPCODE,
                0x7ac5,
                0x367d,
                0x5966,
                0x067a,
                0x5e3a,
                0x7752,
                0x0322,
                EXPERIENCE_OPCODE,
                0x6563,
                0x5e20,
                0x0c11,
            ]
        );
    }

    /// The client answers each of the zone's messages once, at its own step:
    /// a repeat, or one that comes early or late, sends nothing and moves
    /// nothing, and the handshake still completes.
    #[test]
    fn a_repeated_early_or_late_message_is_left_alone() {
        let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "Tester");
        let mut handler = |_| Ok(());
        let mut log = Events::new(&config, &mut handler);
        let mut wire = Wire::default();
        let mut world = World::new(5);
        let mut shield = None;
        let mut checksums = [];
        let mut handshake = Handshake {
            session: &mut wire,
            shield: &mut shield,
            key: &[],
            checksums: &mut checksums,
            log: &mut log,
            filters: &eq_network_game::filters::ServerFilters::default(),
        };
        let mut admission = TitaniumAdmission::start("Tester", 512.0, &mut handshake).unwrap();
        let mut spawn = vec![0; 385];
        spawn[7..13].copy_from_slice(b"Tester");
        spawn[340..344].copy_from_slice(&9u32.to_le_bytes());
        let profile = vec![0; PROFILE_LENGTH];
        let mut description = vec![0; 700];
        description[64..72].copy_from_slice(b"qeytoqrg");
        let mut completed = 0;
        for (opcode, body, took) in [
            // Before the client asked for the zone.
            (DESCRIPTION_OPCODE, description.clone(), false),
            (EXPERIENCE_OPCODE, Vec::new(), false),
            (EXPERIENCE_OPCODE, Vec::new(), false),
            (PROFILE_OPCODE, profile.clone(), true),
            (SPAWN_OPCODE, spawn.clone(), true),
            (SPAWN_OPCODE, spawn.clone(), false),
            (WEATHER_OPCODE, Vec::new(), true),
            // After it asked.
            (PROFILE_OPCODE, profile.clone(), false),
            (WEATHER_OPCODE, Vec::new(), false),
            (EXPERIENCE_OPCODE, Vec::new(), false),
            (DESCRIPTION_OPCODE, description.clone(), true),
            (DESCRIPTION_OPCODE, description.clone(), false),
            (EXPERIENCE_OPCODE, Vec::new(), true),
            (DESCRIPTION_OPCODE, description, false),
            (EXPERIENCE_OPCODE, Vec::new(), true),
            // Once complete.
            (EXPERIENCE_OPCODE, Vec::new(), false),
            (PROFILE_OPCODE, profile, false),
            (SPAWN_OPCODE, spawn, false),
            (0x1234, Vec::new(), false),
        ] {
            let done = admission
                .read(&mut packet(opcode, body), &mut world, &mut handshake)
                .unwrap();
            assert_eq!(admission.took(), took, "0x{opcode:04x}");
            if let Some(done) = done {
                assert_eq!(done.player.unwrap().spawn_id, 9);
                completed += 1;
            }
        }
        assert_eq!(completed, 1);
        assert_eq!(
            wire.0,
            [
                0x7752,
                SPAWN_OPCODE,
                0x7ac5,
                0x367d,
                0x5966,
                0x067a,
                0x5e3a,
                0x7752,
                0x0322,
                EXPERIENCE_OPCODE,
                0x6563,
                0x5e20,
                0x0c11,
            ]
        );
    }

    /// A protection that notes what it was asked to do.
    #[derive(Default)]
    struct Noted(std::rc::Rc<std::cell::RefCell<Vec<&'static str>>>);

    impl Shield for Noted {
        fn approve(&mut self, _challenge: &[u8]) -> Result<Vec<u8>> {
            Ok(Vec::new())
        }

        fn manifest(&mut self, _body: &mut [u8]) -> Result<()> {
            Ok(())
        }

        fn answer(&self, _body: &mut [u8]) -> Result<()> {
            self.0.borrow_mut().push("answer");
            Ok(())
        }

        fn zone_manifest(&self, _handoff: &[u8]) -> Result<Vec<u8>> {
            Ok(Vec::new())
        }

        fn zone_entry(&mut self, entry: &[u8]) -> Result<()> {
            assert_eq!(&entry[4..10], b"Tester");
            self.0.borrow_mut().push("zone entry");
            Ok(())
        }

        fn player_spawn(&mut self, body: &mut [u8], session_key: &[u8]) -> Result<()> {
            assert_eq!(session_key, b"0123456789");
            assert_eq!(body.len(), 385);
            self.0.borrow_mut().push("player spawn");
            Ok(())
        }

        fn spawns(&self, _opcode: u16, _body: &mut [u8], _session_key: &[u8]) -> Result<()> {
            Ok(())
        }
    }

    #[test]
    fn p99s_protection_wraps_the_entry_the_own_spawn_and_the_checksums() {
        let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "Tester");
        let mut handler = |_| Ok(());
        let mut log = Events::new(&config, &mut handler);
        let mut wire = Wire::default();
        let mut world = World::new(5);
        let noted = Noted::default();
        let calls = std::rc::Rc::clone(&noted.0);
        let mut shield: Option<Box<dyn Shield>> = Some(Box::new(noted));
        let mut checksums = [0; 4];
        let mut handshake = Handshake {
            session: &mut wire,
            shield: &mut shield,
            key: b"0123456789",
            checksums: &mut checksums,
            log: &mut log,
            filters: &eq_network_game::filters::ServerFilters::default(),
        };
        let mut admission = TitaniumAdmission::start("Tester", 256.0, &mut handshake).unwrap();
        let mut spawn = vec![0; 385];
        spawn[7..13].copy_from_slice(b"Tester");
        spawn[340..344].copy_from_slice(&9u32.to_le_bytes());
        for (opcode, body) in [
            (SPAWN_OPCODE, spawn),
            (PROFILE_OPCODE, vec![0; PROFILE_LENGTH]),
            (WEATHER_OPCODE, Vec::new()),
        ] {
            // The admission notes the exchange as it makes it, before the
            // player is admitted and movement begins.
            assert!(!*world.validated);
            admission
                .read(&mut packet(opcode, body), &mut world, &mut handshake)
                .unwrap();
        }
        assert!(
            *world.validated,
            "the movement history stays closed (6.369)"
        );
        assert!(world.admitted.is_none());
        assert_eq!(*calls.borrow(), ["zone entry", "player spawn", "answer"]);
        // The protected client answers the zone's checksum request.
        assert_eq!(
            wire.0,
            [0x7752, SPAWN_OPCODE, 0x1251, 0x7ac5, 0x367d, 0x5966]
        );
    }

    #[test]
    fn a_different_character_or_a_rejection_ends_the_admission() {
        let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "Tester");
        let mut handler = |_| Ok(());
        let mut log = Events::new(&config, &mut handler);
        let mut wire = Wire::default();
        let mut world = World::new(5);
        let mut shield = None;
        let mut checksums = [];
        let mut handshake = Handshake {
            session: &mut wire,
            shield: &mut shield,
            key: &[],
            checksums: &mut checksums,
            log: &mut log,
            filters: &eq_network_game::filters::ServerFilters::default(),
        };
        let mut admission = TitaniumAdmission::start("Tester", 512.0, &mut handshake).unwrap();
        let mut other = vec![0; 385];
        other[7..12].copy_from_slice(b"Other");
        for (opcode, body) in [(SPAWN_OPCODE, other), (REJECTED_OPCODE, Vec::new())] {
            assert!(admission
                .read(&mut packet(opcode, body), &mut world, &mut handshake)
                .is_err());
        }
    }
}
