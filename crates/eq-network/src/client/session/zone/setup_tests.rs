//! Zone feature construction from synthetic connection preferences, without sockets.
use super::*;
use crate::client::{ClientConfig, ServerProtocol};

const PROTOCOLS: [ServerProtocol; 5] = [
    ServerProtocol::Takp,
    ServerProtocol::EqEmu,
    ServerProtocol::Project1999,
    ServerProtocol::Quarm,
    ServerProtocol::EqEmuRof2,
];

fn config(protocol: ServerProtocol, local_only: bool) -> ClientConfig {
    let mut config = ClientConfig::for_protocol(
        protocol,
        "TestAccount",
        "TestPassword",
        "TestServer",
        "Tester",
    );
    config.local_only = local_only;
    config
}

fn from_config(config: &ClientConfig) -> (World, Features) {
    let world = World::for_zone(7, config);
    let setup = zone_setup(config);
    let features = Features::from_setup(servers::server_type(config.protocol), &setup);
    (world, features)
}

#[test]
fn local_only_adds_only_what_could_harm_another_s_server() {
    for protocol in PROTOCOLS {
        let (world, anywhere) = from_config(&config(protocol, false));
        assert!(!world.local_eqemu(), "{protocol:?}");
        let (world, local) = from_config(&config(protocol, true));
        // Removing a test creature stays with the local test server.
        assert_eq!(
            world.local_eqemu(),
            protocol == ServerProtocol::EqEmu,
            "{protocol:?}"
        );
        // Stock EQEmu's task requests can crash a zone.
        let mut capabilities = local.capabilities();
        assert_eq!(
            capabilities.contains(&Capability::Tasks),
            protocol == ServerProtocol::EqEmu,
            "{protocol:?}"
        );
        capabilities.retain(|capability| *capability != Capability::Tasks);
        assert_eq!(anywhere.capabilities(), capabilities);
        assert_eq!(anywhere.choices(), local.choices());
    }
}

#[test]
fn requests_once_kept_local_are_offered_wherever_the_server_has_them() {
    for (capability, servers) in [
        (
            Capability::AlternateAdvancement,
            &[ServerProtocol::EqEmu, ServerProtocol::Takp][..],
        ),
        (
            Capability::BazaarSearching,
            &[
                ServerProtocol::EqEmu,
                ServerProtocol::Takp,
                ServerProtocol::Quarm,
            ],
        ),
        (
            Capability::GroundDropping,
            &[ServerProtocol::EqEmu, ServerProtocol::Project1999],
        ),
    ] {
        for protocol in PROTOCOLS {
            let (_, features) = from_config(&config(protocol, false));
            assert_eq!(
                features.capabilities().contains(&capability),
                servers.contains(&protocol),
                "{protocol:?} {capability:?}"
            );
        }
    }
}
