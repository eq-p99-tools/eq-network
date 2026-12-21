//! The `EQMac` zone handshake, as Project Quarm's zones run it: the client
//! sends its data rate and its entry; the zone sends the player's profile,
//! their own spawn and the weather, and the client asks for the zone, then
//! its spawns; the zone reports experience, which the client echoes; and once
//! the zone says the avatar is ready, the client sends its filters, announces
//! its DLL version and sends its first position. The zone names the player's
//! spawn in an appearance of its own, and the player is admitted once that,
//! the own spawn and the ready avatar are all in. Quarm's version checks, at
//! any time, are the wire's to answer.
use super::{Admission, Handshake, HandshakeComplete, Zone};
use crate::client::session::{feature::World, put_string, ClientEvent, ConnectionStage};
use crate::world::PlayerState;
use anyhow::{bail, ensure, Result};
use eq_network_game::{
    clock, filters,
    quarm::{
        self, ZONE_AVATAR_READY, ZONE_CHANGE_REQUEST, ZONE_CLIENT_UPDATE, ZONE_DATA_RATE,
        ZONE_ENTRY, ZONE_EXPERIENCE_READY, ZONE_NEW, ZONE_PLAYER_PROFILE, ZONE_REQUEST_NEW,
        ZONE_REQUEST_SPAWNS, ZONE_SPAWN_APPEARANCE, ZONE_WEATHER,
    },
    zones, GameDialect,
};
use eq_network_transport::Application;

/// How far the `EQMac` handshake has come; it only moves forward.
#[derive(Clone, Copy, Debug, Eq, PartialEq, PartialOrd, Ord)]
enum Step {
    /// The entry was sent.
    Entering,
    /// The weather came and the client asked for the zone.
    Requested,
    /// The zone described itself and the client asked for its spawns.
    Described,
    /// The client echoed the zone's experience report.
    Answered,
    /// The avatar is ready and the client sent its first position.
    Ready,
    /// The handshake is complete and the zone named the own-spawn ID.
    Complete,
}

/// The `EQMac` handshake in progress.
pub(in crate::client) struct EqMacAdmission {
    character: String,
    profile: Option<Vec<u8>>,
    own_spawn: Option<quarm::OwnSpawn>,
    /// The player's spawn, as the zone's appearance named it.
    assigned_id: Option<u16>,
    zone: Option<Zone>,
    step: Step,
    /// Whether the packet read last was used.
    took: bool,
}

impl EqMacAdmission {
    /// Sends the client's data rate and asks the zone to admit the character.
    ///
    /// # Errors
    /// Returns an error when the entry cannot be sent.
    pub(in crate::client) fn start(
        character: &str,
        handshake: &mut Handshake<'_, '_>,
    ) -> Result<Self> {
        handshake
            .session
            .send(ZONE_DATA_RATE, &10.0f32.to_le_bytes())?;
        let mut entry = [0; 68];
        put_string(&mut entry[4..], character)?;
        handshake.session.send(ZONE_ENTRY, &entry)?;
        handshake
            .log
            .send(ClientEvent::Progress(ConnectionStage::LoadingCharacter))?;
        Ok(Self {
            character: character.to_owned(),
            profile: None,
            own_spawn: None,
            assigned_id: None,
            zone: None,
            step: Step::Entering,
            took: false,
        })
    }

    /// The admitted player: their profile, placed where their own spawn
    /// stands, under the spawn the zone named.
    fn player(&self, spawn_id: u16, spawn: &quarm::OwnSpawn) -> Result<(PlayerState, Option<u16>)> {
        let profile = self.profile.as_deref().unwrap_or_default();
        let mut player = quarm::profile(profile, &self.character)?;
        let zone_id = quarm::profile_zone(profile)?;
        player.spawn_id = spawn_id;
        player.position = spawn.position;
        player.size = spawn.size;
        player.walk_speed = spawn.walk_speed;
        player.run_speed = spawn.run_speed;
        player.appearance = spawn.appearance;
        Ok((player, zone_id))
    }
}

impl Admission for EqMacAdmission {
    fn stage(&self) -> &'static str {
        match self.step {
            Step::Entering => "Entering",
            Step::Requested => "Requested",
            Step::Described => "Described",
            Step::Answered => "Answered",
            Step::Ready => "Ready",
            Step::Complete => "Complete",
        }
    }

    fn read(
        &mut self,
        packet: &mut Application,
        world: &mut World,
        handshake: &mut Handshake<'_, '_>,
    ) -> Result<Option<HandshakeComplete>> {
        self.took = self.step != Step::Complete;
        if !self.took {
            return Ok(None);
        }
        match packet.opcode {
            ZONE_PLAYER_PROFILE => self.profile = Some(packet.body.clone()),
            ZONE_ENTRY if self.own_spawn.is_none() => {
                let spawn = quarm::own_spawn(&packet.body, &self.character)?;
                // The player stands where the zone put them until they can move.
                world.body.place(spawn.position);
                self.own_spawn = Some(spawn);
            }
            ZONE_SPAWN_APPEARANCE => {
                // Other appearances, malformed ones too, are the features' news.
                let assigned = quarm::assigned_id(&packet.body).ok().flatten();
                self.took = assigned.is_some();
                if let Some(id) = assigned {
                    world.body.own(id);
                    *world.own_spawn.write(&super::OWNER) = Some(id);
                    self.assigned_id = Some(id);
                }
            }
            ZONE_WEATHER if self.step == Step::Entering => {
                handshake.session.send(ZONE_REQUEST_NEW, &[])?;
                self.step = Step::Requested;
            }
            ZONE_NEW if self.zone.is_none() => {
                ensure!(packet.body.len() >= 96, "truncated EQMac zone description");
                let name =
                    String::from_utf8_lossy(crate::client::session::cstr(&packet.body[64..96]))
                        .into_owned();
                handshake.log.name_zone(&name);
                handshake.log.status(
                    crate::client::ConnectionState::Zoning,
                    *world.packets,
                    Some(handshake.session.last_received_seconds()),
                    handshake.session.ping_times(),
                )?;
                handshake.session.send(ZONE_REQUEST_SPAWNS, &[])?;
                self.zone = Some(Zone {
                    name,
                    far_clip: crate::world::eqmac_far_clip(&packet.body),
                    sky: clock::eqmac_zone_sky(&packet.body),
                    description: zones::eqmac_description(&packet.body).ok(),
                });
                self.step = self.step.max(Step::Described);
            }
            ZONE_EXPERIENCE_READY if self.step == Step::Described => {
                handshake.session.send(ZONE_EXPERIENCE_READY, &[])?;
                self.step = Step::Answered;
            }
            ZONE_AVATAR_READY if self.step == Step::Answered => {
                ensure!(
                    self.profile.is_some(),
                    "zone became ready before player profile"
                );
                let filters = filters::encode(GameDialect::EqMac, handshake.filters)?;
                handshake.session.send(filters.opcode, &filters.body)?;
                // The first position completes the entry and triggers the
                // server's version check.
                handshake
                    .session
                    .send(ZONE_SPAWN_APPEARANCE, &quarm::dll_version_message(false))?;
                handshake.session.send(ZONE_CLIENT_UPDATE, &[0; 15])?;
                self.step = Step::Ready;
                handshake
                    .log
                    .send(ClientEvent::Progress(ConnectionStage::EnteringWorld))?;
            }
            ZONE_CHANGE_REQUEST => bail!("server requested a new zone during admission"),
            _ => self.took = false,
        }
        let (Step::Ready, Some(spawn), Some(spawn_id), true) = (
            self.step,
            self.own_spawn.as_ref(),
            self.assigned_id,
            self.zone.is_some(),
        ) else {
            return Ok(None);
        };
        let player = self.player(spawn_id, spawn).map(|(player, zone_id)| {
            // Only a validated admission profile establishes this identity.
            // Its current zone is independent of the bind point or zone name.
            *world.zone.write(&super::OWNER) = (zone_id.unwrap_or(0), 0);
            player
        });
        self.step = Step::Complete;
        Ok(self
            .zone
            .take()
            .map(|zone| HandshakeComplete { player, zone }))
    }

    fn took(&self) -> bool {
        self.took
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{session::Events, ClientConfig};
    use eq_network_game::{stamp::Admitted, zoning::ZoningAnswer};
    use eq_network_game::{stamp::Stamp, zoning::ZoningCommand};
    use eq_network_transport::Transport;
    use std::time::Instant;

    /// The codec crate's synthetic, encrypted profile for "Example".
    const PROFILE: &str = "ae05f5a6083907c71a8fa0b9df18601d2fadb4d6b80a3099d83162b5c95015d3bd8bd662ad969f16538260e8249c5a9d1c78803e51a3f8d3d48f5ca3fb28b2bff7a48403366d5c880b3422059ae86574971744def74907496b270882";

    /// The same synthetic profile, with current zone 321 and a distinct bind 4.
    const PROFILE_ZONE: &str = "72e17a744e4e1a7acdc3985de0f38d18f66dc5a5e7207c9f131aa3358db866e6a92da79cb3e49521d4ae6b3c6790e4add73ad9b79babb128e264a328ca71e3fdb05525a573f0a7eb57952d0707e213ed9812b21cee0157d7881400e0bf3b98361bc1b108c8";

    /// The same synthetic profile, with unrepresentable current zone 70000 and bind 4.
    const PROFILE_ZONE_UNKNOWN: &str = "f72425a992f31887d3977ec9661b7d83908d407bae54ac5bcba0032b4ac0a8c079852dfd5240c5dca93139f3ca5b19666288bfeff8f0e41933556e60b7563aa605d2003a4aeb5df71bdf4fa55668a072a9db041022d540945b3df48ac984564f5e6f03a7ea0908";

    /// A connection that remembers what the client sent.
    #[derive(Default)]
    struct Recorded(Vec<(u16, Vec<u8>)>);

    impl Transport for Recorded {
        fn send(&mut self, opcode: u16, body: &[u8]) -> Result<()> {
            self.0.push((opcode, body.to_vec()));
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

    /// Decode a synthetic profile through the handshake for feature tests.
    fn admitted_profile(profile: &str) -> World {
        let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "Example");
        let mut handler = |_| Ok(());
        let mut log = Events::new(&config, &mut handler);
        let mut wire = Recorded::default();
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
        let mut admission = EqMacAdmission::start("Example", &mut handshake).unwrap();
        let mut own = [0; 356];
        own[5..12].copy_from_slice(b"Example");
        own[80..84].copy_from_slice(&42.0f32.to_le_bytes());
        let mut description = [0; 572];
        description[64..71].copy_from_slice(b"example");
        for (opcode, body) in [
            (ZONE_PLAYER_PROFILE, hex::decode(profile).unwrap()),
            (ZONE_ENTRY, own.to_vec()),
            (ZONE_SPAWN_APPEARANCE, vec![0, 0, 16, 0, 7, 0, 0, 0]),
            (ZONE_WEATHER, Vec::new()),
            (ZONE_NEW, description.to_vec()),
            (ZONE_EXPERIENCE_READY, Vec::new()),
            (ZONE_AVATAR_READY, Vec::new()),
        ] {
            if let Some(HandshakeComplete { player, .. }) = admission
                .read(
                    &mut Application { opcode, body },
                    &mut world,
                    &mut handshake,
                )
                .unwrap()
            {
                world.player.admit(player.unwrap());
                *world.admitted = Some(Instant::now());
            }
        }
        assert!(world.ready());
        world
    }

    #[test]
    fn the_admitted_profile_supplies_zone_line_identity_and_preserves_unknown() {
        use crate::client::session::{
            feature::{testing, Feature},
            motion::Motion,
            transfers::{Home, Transfers},
            wire::EqMac,
            ClientCommand,
        };
        use eq_network_game::{world::WorldEvent, zoning::ZoneLineDestination};

        for (profile, zone_id) in [(PROFILE_ZONE, 321), (PROFILE, 0), (PROFILE_ZONE_UNKNOWN, 0)] {
            let mut world = admitted_profile(profile);
            assert_eq!(world.zone, (zone_id, 0));
            let mut motion = Motion::new(false, false, None);
            testing::run_on(&EqMac, |out| motion.admitted(&mut world, out))
                .result
                .unwrap();
            let mut transfers = Transfers::new("Example", Home::Offered);
            let request = ClientCommand::Zoning(
                Stamp {
                    session_id: world.session_id(),
                    created: Instant::now(),
                }
                .on(ZoningCommand::CrossLine {
                    destination: ZoneLineDestination::Absolute {
                        zone_id: 4,
                        position: world.body.position().unwrap(),
                    },
                    position: world.body.position().unwrap(),
                }),
            );
            let outcome =
                testing::run_on(&EqMac, |out| transfers.handle(&request, &mut world, out));
            outcome.result.unwrap();
            if zone_id == 0 {
                assert_eq!(outcome.sent, Vec::new());
                assert!(world.lifecycle.pending().is_none());
                assert!(matches!(
                    outcome.events.as_slice(),
                    [ClientEvent::World(WorldEvent::ZoningAnswer(Admitted { event: ZoningAnswer::LineRejected { reason, .. }, .. }))]
                        if reason == "zone identity is unavailable"
                ));
            } else {
                // The shared wire harness speaks as Tester.
                assert_eq!(outcome.sent, [quarm::zone_change("Tester", 4, 0).unwrap()]);
                assert_eq!(world.lifecycle.pending().unwrap().zone_id, 4);
            }
        }
    }

    #[test]
    fn the_handshake_answers_the_zone_in_turn_and_admits_once_the_spawn_is_named() {
        let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "Example");
        let mut handler = |_| Ok(());
        let mut log = Events::new(&config, &mut handler);
        let mut wire = Recorded::default();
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
        let mut admission = EqMacAdmission::start("Example", &mut handshake).unwrap();
        let mut read = |admission: &mut EqMacAdmission, world: &mut World, opcode, body: &[u8]| {
            admission
                .read(
                    &mut Application {
                        opcode,
                        body: body.to_vec(),
                    },
                    world,
                    &mut handshake,
                )
                .unwrap()
        };
        let mut own = [0; 356];
        own[5..12].copy_from_slice(b"Example");
        own[80..84].copy_from_slice(&42.0f32.to_le_bytes());
        // The zone's 572-byte header: its name, far clip and description.
        let mut description = [0; 572];
        description[64..71].copy_from_slice(b"example");
        description[96..103].copy_from_slice(b"Example");
        description[512..516].copy_from_slice(&300.0f32.to_le_bytes());
        // A version check during the entry is the wire's to answer.
        assert!(read(
            &mut admission,
            &mut world,
            ZONE_SPAWN_APPEARANCE,
            &[0, 0, 0, 1, 0, 0, 4, 0]
        )
        .is_none());
        assert!(read(
            &mut admission,
            &mut world,
            ZONE_PLAYER_PROFILE,
            &hex::decode(PROFILE).unwrap()
        )
        .is_none());
        assert!(read(&mut admission, &mut world, ZONE_ENTRY, &own).is_none());
        assert!(read(&mut admission, &mut world, ZONE_WEATHER, &[]).is_none());
        assert_eq!(admission.stage(), "Requested");
        assert!(read(&mut admission, &mut world, ZONE_NEW, &description).is_none());
        assert!(read(&mut admission, &mut world, ZONE_EXPERIENCE_READY, &[]).is_none());
        assert!(read(&mut admission, &mut world, ZONE_AVATAR_READY, &[]).is_none());
        // Ready, but the zone has not named the player's spawn yet.
        assert_eq!(admission.stage(), "Ready");
        assert!(world.admitted.is_none());
        let HandshakeComplete { player, zone } = read(
            &mut admission,
            &mut world,
            ZONE_SPAWN_APPEARANCE,
            &[0, 0, 16, 0, 7, 0, 0, 0],
        )
        .expect("the named spawn admits the player");
        let player = player.unwrap();
        assert_eq!((player.spawn_id, player.level), (7, 12));
        assert!((player.position.x - 42.0).abs() < f32::EPSILON);
        assert_eq!(zone.name, "example");
        assert_eq!(zone.far_clip, Some(300.0));
        assert!(zone.sky.is_some());
        assert_eq!(
            zone.description.map(|description| description.long_name),
            Some("Example".to_owned())
        );
        assert_eq!(world.own_spawn, Some(7));
        assert!(!world.ready());
        // Once complete, the handshake takes nothing more.
        assert!(read(&mut admission, &mut world, ZONE_AVATAR_READY, &[]).is_none());
        drop(read);
        let sent: Vec<u16> = wire.0.iter().map(|(opcode, _)| *opcode).collect();
        assert_eq!(
            sent,
            [
                ZONE_DATA_RATE,
                ZONE_ENTRY,
                ZONE_REQUEST_NEW,
                ZONE_REQUEST_SPAWNS,
                ZONE_EXPERIENCE_READY,
                quarm::ZONE_SERVER_FILTER,
                ZONE_SPAWN_APPEARANCE,
                ZONE_CLIENT_UPDATE,
            ]
        );
        assert_eq!(wire.0[6].1, quarm::dll_version_message(false));
    }

    #[test]
    fn readiness_before_the_profile_ends_the_admission() {
        let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "Example");
        let mut handler = |_| Ok(());
        let mut log = Events::new(&config, &mut handler);
        let mut wire = Recorded::default();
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
        let mut admission = EqMacAdmission::start("Example", &mut handshake).unwrap();
        let mut description = [0; 96];
        description[64..71].copy_from_slice(b"example");
        for (opcode, body) in [
            (ZONE_WEATHER, Vec::new()),
            (ZONE_NEW, description.to_vec()),
            (ZONE_EXPERIENCE_READY, Vec::new()),
        ] {
            admission
                .read(
                    &mut Application { opcode, body },
                    &mut world,
                    &mut handshake,
                )
                .unwrap();
        }
        let mut ready = Application {
            opcode: ZONE_AVATAR_READY,
            body: Vec::new(),
        };
        assert!(admission
            .read(&mut ready, &mut world, &mut handshake)
            .is_err());
    }
}
