//! Player queue requests retain their native wire and server-owned outcome.
use super::*;
use crate::client::session::feature::Sink;
use eq_network_game::command::EncodedCommand;

fn queue(command: ReportCommand) -> ClientCommand {
    queue_at(command, Instant::now())
}

fn queue_at(command: ReportCommand, created: Instant) -> ClientCommand {
    ClientCommand::Report(
        Stamp {
            session_id: 5,
            created,
        }
        .on(command),
    )
}

#[test]
fn petition_view_delete_share_one_instant_without_changing_staff_report_pacing() {
    let mut feature = Reports::new(Listed::EQEMU);
    let mut world = World::new(5);
    let outcome = testing::run(|out| {
        feature.handle(&petition("Synthetic request."), &mut world, out)?;
        let deadline = feature.sent;
        feature.handle(&queue(ReportCommand::ViewPetition), &mut world, out)?;
        feature.handle(&queue(ReportCommand::DeletePetition), &mut world, out)?;
        assert_eq!(feature.sent, deadline);
        feature.handle(&petition("Another request."), &mut world, out)
    });
    outcome.result.unwrap();
    assert_eq!(
        outcome.sent.iter().map(|p| p.opcode).collect::<Vec<_>>(),
        [
            reports::TITANIUM_PETITION_OPCODE,
            reports::TITANIUM_VIEW_PETITION_OPCODE,
            reports::TITANIUM_DELETE_PETITION_OPCODE
        ]
    );
    for packet in outcome.sent.iter().skip(1) {
        assert_eq!(packet.body, b"Tester\0");
    }
    assert_eq!(
        sent(&outcome.events),
        [
            ReportKind::Petition,
            ReportKind::PetitionQueue,
            ReportKind::PetitionQueue
        ]
    );
    assert_eq!(
        refusals(&outcome.events),
        [(
            ReportKind::Petition,
            "Wait a little before sending another petition.".to_owned()
        )]
    );
}

#[test]
fn fresh_queue_requests_send_each_time_at_zero_twelve_and_one_hundred_eighty_seconds() {
    let mut feature = Reports::new(Listed::EQEMU);
    let mut world = World::new(5);
    let outcome = testing::run(|out| -> Handled {
        let start = out.now;
        for seconds in [0, 0, 12, 180] {
            out.now = start + Duration::from_secs(seconds);
            for command in [ReportCommand::ViewPetition, ReportCommand::DeletePetition] {
                feature.handle(&queue_at(command, out.now), &mut world, out)?;
            }
        }
        Ok(())
    });
    outcome.result.unwrap();
    assert_eq!(outcome.sent.len(), 8);
    assert_eq!(sent(&outcome.events), vec![ReportKind::PetitionQueue; 8]);
    assert_eq!(refusals(&outcome.events), []);
    assert_eq!(feature.sent, [None; 3]);
}

struct Broken;

#[test]
fn queue_requests_preserve_each_staff_report_deadline_before_and_after_recovery() {
    let mut feature = Reports::new(Listed::EQEMU);
    let mut world = World::new(5);
    let outcome = testing::run(|out| -> Handled {
        let start = out.now;
        for command in [
            petition("Synthetic request."),
            bug("Synthetic report."),
            feedback("Synthetic note."),
        ] {
            feature.handle(&command, &mut world, out)?;
        }
        for command in [ReportCommand::ViewPetition, ReportCommand::DeletePetition] {
            feature.handle(&queue(command), &mut world, out)?;
        }
        assert_eq!(feature.sent, [Some(start); 3]);
        for command in [
            petition("Second request."),
            bug("Second report."),
            feedback("Second note."),
        ] {
            feature.handle(&command, &mut world, out)?;
        }
        out.now = start + BETWEEN;
        for command in [
            petition("Later request."),
            bug("Later report."),
            feedback("Later note."),
        ] {
            feature.handle(&command, &mut world, out)?;
        }
        for command in [ReportCommand::ViewPetition, ReportCommand::DeletePetition] {
            feature.handle(&queue(command), &mut world, out)?;
        }
        assert_eq!(feature.sent, [Some(start + BETWEEN); 3]);
        Ok(())
    });
    outcome.result.unwrap();
    assert_eq!(outcome.sent.len(), 10);
    assert_eq!(
        refusals(&outcome.events)
            .into_iter()
            .map(|(kind, _)| kind)
            .collect::<Vec<_>>(),
        [ReportKind::Petition, ReportKind::Bug, ReportKind::Feedback]
    );
}

impl Sink for Broken {
    fn send(&mut self, _: &EncodedCommand) -> anyhow::Result<()> {
        anyhow::bail!("synthetic send failure")
    }
    fn send_unreliable(&mut self, _: &EncodedCommand) -> anyhow::Result<()> {
        anyhow::bail!("synthetic send failure")
    }
    fn last_received_seconds(&self) -> u64 {
        0
    }
}

#[test]
fn failed_queue_sends_have_no_sent_event_or_cooldown_and_next_fresh_request_can_send() {
    let mut feature = Reports::new(Listed::EQEMU);
    let mut world = World::new(5);
    let outcome = testing::run(|out| {
        for command in [
            queue(ReportCommand::ViewPetition),
            queue(ReportCommand::DeletePetition),
            petition("Synthetic request."),
        ] {
            let mut broken = Broken;
            let mut failed = Out {
                now: out.now,
                sink: &mut broken,
                log: &mut *out.log,
                wire: out.wire,
                sender: out.sender,
            };
            assert!(feature.handle(&command, &mut world, &mut failed).is_err());
        }
    });
    assert_eq!(outcome.sent, []);
    assert_eq!(sent(&outcome.events), []);
    assert_eq!(refusals(&outcome.events), []);
    assert_eq!(feature.sent, [None; 3]);
    let next = testing::run(|out| {
        feature.handle(&queue(ReportCommand::ViewPetition), &mut world, out)?;
        feature.handle(&queue(ReportCommand::DeletePetition), &mut world, out)
    });
    next.result.unwrap();
    assert_eq!(next.sent.len(), 2);
    assert_eq!(sent(&next.events), [ReportKind::PetitionQueue; 2]);
}

#[test]
fn unsupported_queue_dialects_remain_refused_without_pacing_or_packets() {
    for wire in [
        &crate::client::session::wire::EqMac as &dyn crate::client::session::wire::Wire,
        &crate::client::session::wire::Rof2,
    ] {
        let mut feature = Reports::new(Listed::EQEMU);
        let mut world = World::new(5);
        let outcome = testing::run_on(wire, |out| {
            feature.handle(&queue(ReportCommand::ViewPetition), &mut world, out)?;
            feature.handle(&queue(ReportCommand::DeletePetition), &mut world, out)
        });
        outcome.result.unwrap();
        assert_eq!(outcome.sent, []);
        assert_eq!(sent(&outcome.events), []);
        assert_eq!(refusals(&outcome.events).len(), 2);
        assert_eq!(feature.sent, [None; 3]);
    }
}
