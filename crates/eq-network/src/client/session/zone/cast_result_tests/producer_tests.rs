//! Keyed producer settlement through the real admitted dispatcher and receive loop.
use super::*;
use eq_network_game::{
    knights::KnightAbility,
    spells::{CastProducerKey, CastProducerOutcome},
};

fn submit(
    stream: &mut CastStream,
    command: ClientCommand,
) -> testing::Outcome<Result<Option<ZoneExit>>> {
    testing::run_on(stream.server.wire(), |out| {
        apply_commands_now(
            &[command],
            &mut stream.features,
            &mut stream.world,
            out,
            true,
        )
    })
}

fn settlement(
    events: &[ClientEvent],
    key: CastProducerKey,
    outcome: &CastProducerOutcome,
) -> usize {
    events
        .iter()
        .position(|event| {
            matches!(event,
        ClientEvent::World(WorldEvent::CastAnswer(Admitted {
            session_id: 5, event: CastAnswer::ProducerSettled { producer, outcome: actual },
        })) if *producer == key && actual == outcome)
        })
        .expect("exact keyed settlement")
}

fn no_settlement(events: &[ClientEvent]) {
    assert!(!events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::CastAnswer(Admitted {
            event: CastAnswer::ProducerSettled { .. },
            ..
        }))
    )));
}

fn discipline(stream: &mut CastStream, id: u64) -> ClientCommand {
    stream.world.player.corrected().unwrap().disciplines = Some(vec![u32::from(REQUESTED)]);
    ClientCommand::Casting(Stamp::now(5).on(CastCommand::Discipline {
        request_id: id,
        spell_id: u32::from(REQUESTED),
        timer: 1,
        target_id: OWN,
        timed_self: false,
    }))
}

fn knight(stream: &mut CastStream, id: u64) -> ClientCommand {
    stream.world.player.corrected().unwrap().class = Some(5);
    stream.world.player.corrected().unwrap().level = 1;
    stream
        .world
        .spawns
        .insert(testing::spawn(8, eq_network_game::world::SpawnKind::Npc));
    *stream.world.target = crate::client::session::targeting::Target::from(8);
    ClientCommand::Casting(Stamp::now(5).on(CastCommand::KnightAbility {
        request_id: id,
        ability: KnightAbility::HarmTouch,
        target: stream.world.target.state(),
    }))
}

#[test]
fn producer_pending_clear_then_begin_then_settlement_is_ordered() {
    let mut stream = CastStream::new(ServerProtocol::EqEmu, 5);
    let command = stream.click();
    let sent = submit(&mut stream, command);
    sent.result.unwrap();
    assert_eq!(sent.sent.len(), 1);
    no_settlement(&sent.events);
    let output = testing::run(|out| stream.begin(OWN, REQUESTED, out));
    output.result.unwrap();
    let clear = output
        .events
        .iter()
        .position(|event| {
            matches!(
                event,
                ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                    event: CastAnswer::Pending { spell_id: None, .. },
                    ..
                }))
            )
        })
        .unwrap();
    let begin = output
        .events
        .iter()
        .position(|event| {
            matches!(
                event,
                ClientEvent::World(WorldEvent::Spell(SpellUpdate::Began { caster_id: OWN, .. }))
            )
        })
        .unwrap();
    let settled = settlement(
        &output.events,
        CastProducerKey::ItemUse { request_id: 1 },
        &CastProducerOutcome::StatePublished,
    );
    assert!(clear < begin && begin < settled);
    assert!(stream.held());
}

#[test]
fn producer_instant_discipline_settles_after_actual_mana_without_begin() {
    let mut stream = CastStream::new(ServerProtocol::EqEmu, 5);
    let command = discipline(&mut stream, 41);
    let sent = submit(&mut stream, command);
    sent.result.unwrap();
    assert_eq!(sent.sent.len(), 1);
    no_settlement(&sent.events);
    let output = testing::run(|out| stream.mana(REQUESTED, out));
    output.result.unwrap();
    let mana = output
        .events
        .iter()
        .position(|event| {
            matches!(
                event,
                ClientEvent::World(WorldEvent::Spell(SpellUpdate::Mana {
                    keep_casting: false,
                    ..
                }))
            )
        })
        .unwrap();
    assert!(
        mana < settlement(
            &output.events,
            CastProducerKey::Discipline { request_id: 41 },
            &CastProducerOutcome::StatePublished
        )
    );
    assert!(!stream.held());
}

#[test]
fn producer_instant_knight_alias_settles_after_actual_mana_and_not_reuse() {
    let mut stream = CastStream::new(ServerProtocol::EqEmu, 5);
    let command = knight(&mut stream, 42);
    let sent = submit(&mut stream, command);
    sent.result.unwrap();
    assert_eq!(sent.sent.len(), 1);
    assert!(sent
        .events
        .iter()
        .any(|event| matches!(event, ClientEvent::World(WorldEvent::KnightAnswer(_)))));
    no_settlement(&sent.events);
    let output = testing::run(|out| stream.mana(2821, out));
    output.result.unwrap();
    let mana = output
        .events
        .iter()
        .position(|event| {
            matches!(
                event,
                ClientEvent::World(WorldEvent::Spell(SpellUpdate::Mana { spell_id: 2821, .. }))
            )
        })
        .unwrap();
    assert!(
        mana < settlement(
            &output.events,
            CastProducerKey::KnightAbility { request_id: 42 },
            &CastProducerOutcome::StatePublished
        )
    );
    assert!(!stream.held());
}

#[test]
fn producer_ack_expiry_reports_keyed_uncertainty_after_legacy_notice() {
    let mut stream = CastStream::new(ServerProtocol::EqEmu, 5);
    let command = stream.click();
    submit(&mut stream, command).result.unwrap();
    let output = testing::run(|out| {
        stream
            .features
            .tick(out.now + Duration::from_secs(6), &mut stream.world, out)
    });
    output.result.unwrap();
    let legacy = output
        .events
        .iter()
        .position(|event| {
            matches!(
                event,
                ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                    event: CastAnswer::RequestUnconfirmed { .. },
                    ..
                }))
            )
        })
        .unwrap();
    assert!(
        legacy
            < settlement(
                &output.events,
                CastProducerKey::ItemUse { request_id: 1 },
                &CastProducerOutcome::Unconfirmed
            )
    );
    assert!(!stream.held());
}

#[test]
fn producer_resource_refusal_settles_only_the_second_key() {
    let mut stream = CastStream::new(ServerProtocol::EqEmu, 5);
    let first = stream.click();
    let mut second = first.clone();
    let ClientCommand::Inventory(Stamped {
        command: InventoryCommand::Use(request),
        ..
    }) = &mut second
    else {
        unreachable!()
    };
    request.request_id = 2;
    submit(&mut stream, first).result.unwrap();
    let refused = submit(&mut stream, second);
    refused.result.unwrap();
    assert_eq!(refused.sent.len(), 0);
    assert!(refused.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::CastAnswer(Admitted {
            event: CastAnswer::ProducerSettled {
                producer: CastProducerKey::ItemUse { request_id: 2 },
                outcome: CastProducerOutcome::Refused { .. },
            },
            ..
        }))
    )));
    assert!(stream.held());
    let result = testing::run(|out| stream.mana(REQUESTED, out));
    result.result.unwrap();
    settlement(
        &result.events,
        CastProducerKey::ItemUse { request_id: 1 },
        &CastProducerOutcome::StatePublished,
    );
}
