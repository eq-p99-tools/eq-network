//! What follows a logout. TAKP and Quarm answer a camp first, and let the
//! account in again only once the zone has told the world server and closed.
use super::*;
use eq_network_game::{
    command::titanium_camp,
    quarm::{
        ZONE_AVATAR_READY, ZONE_CAMP, ZONE_CHANGE, ZONE_CHANGE_REQUEST, ZONE_DEPART, ZONE_ENTRY,
        ZONE_EXPERIENCE_READY, ZONE_LOGOUT_REPLY, ZONE_NEW, ZONE_PLAYER_PROFILE,
        ZONE_SPAWN_APPEARANCE, ZONE_WEATHER,
    },
    world::CampStatus,
    zoning::LeaveCommand,
};

/// The codec crate's synthetic, encrypted profile for "Example".
const PROFILE: &str = "ae05f5a6083907c71a8fa0b9df18601d2fadb4d6b80a3099d83162b5c95015d3bd8bd662ad969f16538260e8249c5a9d1c78803e51a3f8d3d48f5ca3fb28b2bff7a48403366d5c880b3422059ae86574971744def74907496b270882";

/// A zone that takes the player in and answers a logout.
struct LastVisit {
    packets: VecDeque<Application>,
    /// How many turns it is quiet after that before it closes. Without a
    /// number it never does.
    quiet: Option<u32>,
    /// How many turns the player's side listened after the last packet.
    listened: u32,
    /// When the zone closed.
    ended: Option<Instant>,
    sent: Vec<u16>,
    /// Whether the player's side closed the connection.
    closed: bool,
}

impl LastVisit {
    fn titanium() -> Self {
        let mut script = Script::titanium(1.0);
        script.packet(0x3cdc, Vec::new());
        Self::of(script.incoming)
    }

    /// The zone also says `before` ahead of its reply to the logout.
    fn eqmac(before: Vec<(u16, Vec<u8>)>) -> Self {
        let mut own = vec![0; 356];
        own[5..12].copy_from_slice(b"Example");
        let mut description = vec![0; 572];
        description[64..71].copy_from_slice(b"example");
        let mut packets = vec![
            (ZONE_PLAYER_PROFILE, hex::decode(PROFILE).unwrap()),
            (ZONE_ENTRY, own),
            (ZONE_SPAWN_APPEARANCE, vec![0, 0, 16, 0, 7, 0, 0, 0]),
            (ZONE_WEATHER, Vec::new()),
            (ZONE_NEW, description),
            (ZONE_EXPERIENCE_READY, Vec::new()),
            (ZONE_AVATAR_READY, Vec::new()),
        ];
        packets.extend(before);
        packets.push((ZONE_LOGOUT_REPLY, vec![0; 2]));
        let packets = packets.into_iter();
        Self::of(
            packets
                .map(|(opcode, body)| Application { opcode, body })
                .collect(),
        )
    }

    fn of(packets: VecDeque<Application>) -> Self {
        Self {
            packets,
            quiet: Some(3),
            listened: 0,
            ended: None,
            sent: Vec::new(),
            closed: false,
        }
    }

    /// Plays the visit to its end. A player who `camps` does so as soon as
    /// the zone has taken them in, and is answered at once.
    fn play(&mut self, protocol: ServerProtocol, character: &str, camps: bool) -> ZoneExit {
        let config =
            ClientConfig::for_protocol(protocol, "ACCOUNT", "PASSWORD", "Test Server", character);
        let identity = ClientIdentity::new("example-host", "example-user");
        let credentials = credentials();
        let stop = CancellationToken::default();
        let (sender, commands) = mpsc::channel();
        let context = context(&config, &identity, &credentials, &stop, Some(&commands));
        let mut camped = 0;
        let mut handler = |event| {
            match event {
                ClientEvent::World(WorldEvent::Entered { session_id, .. }) if camps => {
                    sender.send(ClientCommand::Leave(
                        Stamp::now(session_id).on(LeaveCommand::Camp),
                    ))?;
                }
                ClientEvent::World(WorldEvent::Camp(CampStatus::Camped)) => camped += 1,
                _ => (),
            }
            Ok(())
        };
        let exit = run_connected(
            &context,
            servers::server_type(protocol),
            self,
            &mut None,
            Vec::new(),
            &mut Events::new(&config, &mut handler),
            Instant::now,
        )
        .unwrap();
        assert_eq!(camped, u32::from(camps), "{protocol:?}");
        exit
    }
}

impl Transport for LastVisit {
    fn send(&mut self, opcode: u16, _body: &[u8]) -> Result<()> {
        self.sent.push(opcode);
        Ok(())
    }

    fn receive(&mut self) -> Result<Option<Application>> {
        if let Some(packet) = self.packets.pop_front() {
            return Ok(Some(packet));
        }
        self.listened += 1;
        if self.quiet.is_some_and(|quiet| self.listened > quiet) {
            self.ended = Some(Instant::now());
            anyhow::bail!("server closed session");
        }
        Ok(None)
    }

    fn close(&mut self) -> Result<()> {
        self.closed = true;
        Ok(())
    }

    fn last_received_seconds(&self) -> u64 {
        0
    }
}

#[test]
fn a_camp_on_the_mac_servers_lasts_until_the_zone_has_closed() {
    for protocol in [ServerProtocol::Takp, ServerProtocol::Quarm] {
        let mut visit = LastVisit::eqmac(Vec::new());
        let exit = visit.play(protocol, "Example", true);
        assert!(matches!(exit, ZoneExit::CharacterSelect), "{protocol:?}");
        assert!(visit.sent.contains(&ZONE_CAMP), "{protocol:?}");
        assert_eq!(visit.listened, 4, "{protocol:?}");
        assert!(!visit.closed, "{protocol:?}: nothing is left to close");
        // The zone tells the world server first, but on another connection.
        let since = visit.ended.unwrap().elapsed();
        assert!(since >= WORLD_TOLD, "{protocol:?} {since:?}");
    }
}

#[test]
fn a_zone_change_on_the_mac_servers_goes_on_with_the_reply() {
    for protocol in [ServerProtocol::Takp, ServerProtocol::Quarm] {
        let mut offer = vec![0; 24];
        offer[0] = 2;
        let mut approved = vec![0; 76];
        approved[..7].copy_from_slice(b"Example");
        approved[64] = 2;
        approved[72] = 1;
        let mut visit =
            LastVisit::eqmac(vec![(ZONE_CHANGE_REQUEST, offer), (ZONE_CHANGE, approved)]);
        let exit = visit.play(protocol, "Example", false);
        assert!(matches!(exit, ZoneExit::World), "{protocol:?}");
        assert!(visit.sent.contains(&ZONE_DEPART), "{protocol:?}");
        assert_eq!(visit.listened, 0, "{protocol:?}");
        assert!(visit.closed, "{protocol:?}");
    }
}

#[test]
fn a_camp_on_a_titanium_server_ends_with_the_reply() {
    for protocol in [ServerProtocol::EqEmu, ServerProtocol::Project1999] {
        let mut visit = LastVisit::titanium();
        let exit = visit.play(protocol, "Tester", true);
        assert!(matches!(exit, ZoneExit::CharacterSelect), "{protocol:?}");
        assert!(visit.sent.contains(&titanium_camp().opcode), "{protocol:?}");
        assert_eq!(visit.listened, 0, "{protocol:?}");
        assert!(visit.closed, "{protocol:?}");
    }
}

#[test]
fn a_zone_that_never_closes_holds_the_player_no_longer_than_the_limit() {
    let limit = Duration::from_millis(20);
    let stop = CancellationToken::default();
    let mut visit = LastVisit::of(VecDeque::new());
    visit.quiet = None;
    let began = Instant::now();
    assert!(!closes(&mut visit, &stop, limit));
    assert!(began.elapsed() >= limit);
    assert!(visit.listened > 0);

    // Nor does it hold a player who quits.
    stop.cancel();
    let listened = visit.listened;
    assert!(!closes(&mut visit, &stop, LOGOUT_CLOSE));
    assert_eq!(visit.listened, listened);
    let began = Instant::now();
    pause(&stop, LOGOUT_CLOSE);
    assert!(began.elapsed() < LOGOUT_CLOSE / 2);
}
