//! Guarded utility actions through the ordinary admitted zone dispatcher.
use super::super::feature::testing;
use super::*;
use crate::client::ServerProtocol;
use eq_network_game::{rules::SpellScribeSelector, socials::SocialCommand, stamp::Stamp};

fn command(session_id: u64) -> ClientCommand {
    ClientCommand::Social(Stamp::now(session_id).on(SocialCommand::SpellScribe))
}

fn visit(protocol: ServerProtocol) -> (Features, World) {
    let mut world = World::new(5);
    *world.own_spawn = Some(7);
    world.player.admit(testing::player(7));
    *world.admitted.write(&OWNER) = Some(Instant::now());
    let server = servers::server_type(protocol);
    (
        Features::new(server, "Tester", eq_network_game::food::AutoEat::default()),
        world,
    )
}

fn submit(
    features: &mut Features,
    world: &mut World,
    request: ClientCommand,
) -> testing::Outcome<Result<Option<ZoneExit>>> {
    testing::run(|out| apply_commands_now(&[request], features, world, out, true))
}

#[test]
fn spellscribe_requires_both_received_guards_on_each_titanium_policy() {
    for protocol in [ServerProtocol::Project1999, ServerProtocol::EqEmu] {
        for selector in [None, Some(0), Some(1), Some(u32::MAX)] {
            for profile_type in [None, Some(0), Some(1), Some(3)] {
                let (mut features, mut world) = visit(protocol);
                *world.spell_scribe_selector = selector.map(SpellScribeSelector);
                world.player.corrected().unwrap().titanium_profile_type = profile_type;
                let outcome = submit(&mut features, &mut world, command(5));
                outcome.result.unwrap();
                let enabled = selector.is_some_and(|value| value != 0) && profile_type == Some(0);
                if enabled {
                    assert_eq!(
                        outcome.sent,
                        [eq_network_game::spell_scribe::titanium_request("Tester").unwrap()]
                    );
                    assert_eq!(outcome.events.len(), 0, "no local success");
                } else {
                    assert_eq!(outcome.sent, Vec::new());
                }
                assert_eq!(
                    world.player.as_ref().unwrap().titanium_profile_type,
                    profile_type
                );
            }
        }
    }
}

#[test]
fn spellscribe_rechecks_profile_replacement_and_ordinary_admission_authority() {
    let (mut features, mut world) = visit(ServerProtocol::Project1999);
    *world.spell_scribe_selector = Some(SpellScribeSelector(1));
    let old_admission = submit(&mut features, &mut world, command(4));
    assert_eq!(old_admission.sent, Vec::new());
    let mut replacement = testing::player(7);
    replacement.titanium_profile_type = Some(2);
    world.player.admit(replacement);
    assert_eq!(
        submit(&mut features, &mut world, command(5)).sent,
        Vec::new()
    );
    world.player.admit(testing::player(7));
    assert_eq!(submit(&mut features, &mut world, command(5)).sent.len(), 1);
    *world.admitted.write(&OWNER) = None;
    assert_eq!(
        submit(&mut features, &mut world, command(5)).sent,
        Vec::new()
    );
}

#[test]
fn spellscribe_is_unoffered_on_other_generations_and_stale_requests_never_send() {
    for protocol in [
        ServerProtocol::Takp,
        ServerProtocol::Quarm,
        ServerProtocol::EqEmuRof2,
    ] {
        let (mut features, mut world) = visit(protocol);
        *world.spell_scribe_selector = Some(SpellScribeSelector(1));
        assert_eq!(
            submit(&mut features, &mut world, command(5)).sent,
            Vec::new()
        );
        assert!(!features
            .capabilities()
            .contains(&Capability::SpellScribeUtility));
    }
    let (mut features, mut world) = visit(ServerProtocol::Project1999);
    *world.spell_scribe_selector = Some(SpellScribeSelector(1));
    let stale = ClientCommand::Social(
        Stamp {
            session_id: 5,
            created: Instant::now().checked_sub(Duration::from_secs(60)).unwrap(),
        }
        .on(SocialCommand::SpellScribe),
    );
    assert_eq!(submit(&mut features, &mut world, stale).sent, Vec::new());
}

struct FailingSink(usize);

impl super::super::feature::Sink for FailingSink {
    fn send(&mut self, _: &eq_network_game::command::EncodedCommand) -> Result<()> {
        self.0 += 1;
        anyhow::bail!("synthetic send failure")
    }

    fn send_unreliable(&mut self, packet: &eq_network_game::command::EncodedCommand) -> Result<()> {
        self.send(packet)
    }

    fn last_received_seconds(&self) -> u64 {
        0
    }
}

#[test]
fn spellscribe_failed_send_does_not_publish_success_or_change_the_profile() {
    let (mut features, mut world) = visit(ServerProtocol::Project1999);
    *world.spell_scribe_selector = Some(SpellScribeSelector(1));
    let before = world.player.as_ref().unwrap().clone();
    let mut failure = FailingSink(0);
    let outcome = testing::run(|out| {
        let mut failed = Out {
            sink: &mut failure,
            log: &mut *out.log,
            wire: out.wire,
            sender: out.sender,
            now: out.now,
        };
        apply_commands_now(&[command(5)], &mut features, &mut world, &mut failed, true)
    });
    assert!(outcome.result.is_err());
    assert_eq!(failure.0, 1);
    assert_eq!(outcome.sent, Vec::new());
    assert_eq!(outcome.events.len(), 0);
    assert_eq!(world.player.as_ref(), Some(&before));
}

#[test]
fn spellscribe_own_aggregate_invalidates_until_a_confirmed_profile_replacement() {
    let (mut features, mut world) = visit(ServerProtocol::Project1999);
    *world.spell_scribe_selector = Some(SpellScribeSelector(1));
    let mut body = vec![0; 389];
    body[..4].copy_from_slice(&7_u32.to_le_bytes());
    let outcome = testing::run(|out| {
        hear(
            eq_network_game::message::titanium(
                eq_network_game::spell_scribe::TITANIUM_PROFILE_TRANSITION_OPCODE,
                &body,
            ),
            &mut features,
            &mut world,
            out,
            true,
        )
    });
    outcome.result.unwrap();
    assert_eq!(world.player.as_ref().unwrap().titanium_profile_type, None);
    assert!(outcome.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::ProfileTypeInvalidated(
            eq_network_game::stamp::Admitted {
                session_id: 5,
                event: 7
            }
        ))
    )));
    assert_eq!(
        submit(&mut features, &mut world, command(5)).sent,
        Vec::new()
    );
    world.player.admit(testing::player(7));
    assert_eq!(submit(&mut features, &mut world, command(5)).sent.len(), 1);
}

#[test]
fn spellscribe_other_high_bit_short_cosmetic_and_stale_transitions_do_not_invalidate() {
    let (mut features, mut world) = visit(ServerProtocol::Project1999);
    *world.spell_scribe_selector = Some(SpellScribeSelector(1));
    for (raw, length) in [(8_u32, 389), (0x1_0007, 389), (0, 389), (7, 388)] {
        let mut body = vec![0; length];
        body[..4].copy_from_slice(&raw.to_le_bytes());
        let outcome = testing::run(|out| {
            hear(
                eq_network_game::message::titanium(
                    eq_network_game::spell_scribe::TITANIUM_PROFILE_TRANSITION_OPCODE,
                    &body,
                ),
                &mut features,
                &mut world,
                out,
                true,
            )
        });
        outcome.result.unwrap();
        assert_eq!(
            world.player.as_ref().unwrap().titanium_profile_type,
            Some(0)
        );
    }
    let controls = vec![
        Message::Event(WorldEvent::Appearance {
            spawn_id: 7,
            change: eq_network_game::appearance::AppearanceChange::Size(6.0),
        }),
        Message::Event(WorldEvent::ProfileTypeInvalidated(
            eq_network_game::stamp::Admitted {
                session_id: 4,
                event: 7,
            },
        )),
    ];
    testing::run(|out| hear(controls, &mut features, &mut world, out, true))
        .result
        .unwrap();
    assert_eq!(
        world.player.as_ref().unwrap().titanium_profile_type,
        Some(0)
    );
    assert_eq!(submit(&mut features, &mut world, command(5)).sent.len(), 1);
}
