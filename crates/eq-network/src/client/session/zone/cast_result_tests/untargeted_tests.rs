//! A cast or an item click with nothing targeted (0x413605, read R48b a).
use super::*;

/// The gem cast or item click of `stream`, aimed at `target`.
fn aimed(stream: &mut CastStream, item: bool, target: u16) -> ClientCommand {
    let mut command = if item { stream.click() } else { stream.gem() };
    match &mut command {
        ClientCommand::Casting(Stamped {
            command: CastCommand::Spell { target_id, .. },
            ..
        }) => *target_id = target,
        ClientCommand::Inventory(Stamped {
            command: InventoryCommand::Use(request),
            ..
        }) => request.target_id = target,
        other => panic!("unexpected cast: {other:?}"),
    }
    command
}

/// The bodies sent for one cast, and whether casting then waits.
fn sent(protocol: ServerProtocol, item: bool, target: u16) -> (Vec<Vec<u8>>, bool) {
    let mut stream = CastStream::new(protocol, 5);
    let command = aimed(&mut stream, item, target);
    let outcome = testing::run_on(stream.server.wire(), |out| {
        apply_commands_now(
            &[command],
            &mut stream.features,
            &mut stream.world,
            out,
            true,
        )
    });
    outcome.result.unwrap();
    let bodies = outcome.sent.into_iter().map(|packet| packet.body).collect();
    (bodies, stream.held())
}

#[test]
fn titanium_casts_and_clicks_with_no_target_name_none() {
    for protocol in [ServerProtocol::EqEmu, ServerProtocol::Project1999] {
        for item in [false, true] {
            let (bodies, held) = sent(protocol, item, 0);
            assert_eq!(bodies.len(), 1, "{protocol:?} item {item}");
            assert_eq!(bodies[0].len(), 20);
            assert_eq!(bodies[0][12..16], [0; 4], "{protocol:?} item {item}");
            assert!(held);
            // A named target the player does not see is still refused.
            assert_eq!(sent(protocol, item, 99), (Vec::new(), false));
        }
    }
}

#[test]
fn the_mac_era_servers_get_no_cast_without_a_target() {
    for protocol in [ServerProtocol::Quarm, ServerProtocol::Takp] {
        for item in [false, true] {
            assert_eq!(sent(protocol, item, 0), (Vec::new(), false));
            assert_eq!(sent(protocol, item, OWN).0.len(), 1);
        }
    }
}
