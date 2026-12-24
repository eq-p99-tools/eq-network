//! Titanium disciplines: any the server listed, cast with the discipline
//! slot (0x4bb39d, read R48), and the received reuse and active state.
//! Two kinds the server alone judges: TAKP's and Quarm's `/disc` by number
//! (6.603 G1), refused here only for a spell with no number for the class,
//! and any spell the host names where the server takes disciplines by name.
use super::{rejected, Casting, DisciplineUse, Source};
use crate::client::session::{
    actions,
    feature::{Out, Refused, World},
    ClientCommand, ClientEvent,
};
use anyhow::Result;
use eq_network_game::{
    command::EncodedCommand,
    disciplines::{eqmac, titanium_cast, titanium_reuse_question, Active, Timers},
    message::Message,
    world::WorldEvent,
};
use eq_network_game::{disciplines::DisciplineAnswer, stamp::Admitted};
use std::time::{Duration, Instant};

/// An inferred one-second local duplicate guard independent of observed reuse
/// (recording checklist 6.403).
/// The native `eqgame.exe` 0x4bb39d checks a received group timer in seconds
/// and supplies no standalone one-second retry rule.
const RETRY_DELAY: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct DisciplineState {
    reuse: Timers,
    linked: Timers,
    active: Active,
    retry_at: Option<Instant>,
    staged_active: bool,
}

impl DisciplineState {
    /// Track only received reuse and exact active slot changes.
    pub(super) fn observe(
        &mut self,
        message: &Message,
        own: Option<u16>,
        now: Instant,
        staging: bool,
    ) {
        let Message::Event(event) = message else {
            return;
        };
        let active_changed = match event {
            WorldEvent::DisciplineReuse(reuse) => {
                self.reuse.set(*reuse, now);
                false
            }
            WorldEvent::LinkedReuse(reuse) => {
                self.linked.set(*reuse, now);
                false
            }
            WorldEvent::Discipline(discipline) => {
                self.active = discipline.map_or(Active::Inactive, Active::EqMac);
                true
            }
            WorldEvent::Buff(update) => {
                own.is_some_and(|own| self.active.observe_titanium(own, update))
            }
            _ => false,
        };
        if staging && active_changed {
            self.staged_active = true;
        }
    }

    /// Publish staged reuse and active state without replaying a buff update
    /// that the worker's buff reducer never applied.
    pub(super) fn report(&mut self, session_id: u64, out: &mut Out<'_, '_>) -> Result<()> {
        let now = out.now;
        let updates = self
            .reuse
            .updates(now)
            .map(WorldEvent::DisciplineReuse)
            .chain(self.linked.updates(now).map(WorldEvent::LinkedReuse));
        for event in updates {
            out.log.send(ClientEvent::World(event))?;
        }
        if std::mem::take(&mut self.staged_active) {
            out.log
                .send(ClientEvent::World(WorldEvent::DisciplineAnswer(Admitted {
                    session_id,
                    event: DisciplineAnswer::Admission { state: self.active },
                })))?;
        }
        Ok(())
    }

    /// The active effect is lost on own death; server reuse stays recorded.
    pub(super) fn clear_active(&mut self) {
        self.active = Active::Unknown;
    }

    /// A pending retry, an observed group wait, or, for a timed self
    /// discipline, an observed active one (0x4bb039, read R48b b) can refuse
    /// an otherwise eligible request.
    fn check(&self, timer: u32, timed_self: bool, now: Instant) -> Result<(), Refused> {
        Refused::unless(
            !(timed_self && matches!(self.active, Active::Titanium(_))),
            "A discipline is already active",
        )?;
        Refused::unless(
            self.reuse
                .remaining(timer, now)
                .is_none_or(|wait| wait.is_zero()),
            "The shared discipline timer is still running",
        )?;
        self.retry_ready(now)
    }

    /// The local one-second guard between two tries.
    fn retry_ready(&self, now: Instant) -> Result<(), Refused> {
        Refused::unless(
            self.retry_at.is_none_or(|retry| now >= retry),
            "Wait before trying a discipline again",
        )?;
        Ok(())
    }
}

impl Casting {
    /// Send a discipline the server listed and leave the result to the
    /// server's cast stream, active slot and reuse notices. The spell, its
    /// timer, its target and whether it is a timed self spell come from the
    /// host's spell data.
    pub(super) fn use_discipline(
        &mut self,
        command: &ClientCommand,
        (spell_id, timer, target_id, timed_self): (u32, u32, u16, bool),
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        match self.use_disciplines {
            DisciplineUse::EqMac => {
                let packet = eqmac_packet(spell_id, world);
                return self.leave_to_the_server(command, packet, world, out);
            }
            DisciplineUse::TitaniumByName => {
                let packet = titanium_cast(spell_id, target_id).map_err(Refused::by_rule);
                return self.leave_to_the_server(command, packet, world, out);
            }
            DisciplineUse::Unoffered | DisciplineUse::Titanium => {}
        }
        let now = out.now;
        let prepared = (|| -> Result<_, Refused> {
            Refused::unless(
                self.use_disciplines == DisciplineUse::Titanium,
                "Disciplines are unavailable on this server",
            )?;
            let player = world.player.as_ref().ok_or("Not in the zone yet")?;
            let known = player
                .disciplines
                .as_deref()
                .ok_or("The server hasn't listed your disciplines")?;
            Refused::unless(
                spell_id != 0 && known.contains(&spell_id),
                "The discipline is unavailable to your character",
            )?;
            Refused::unless(
                !world.control.stunned(),
                "Cannot use a discipline while stunned",
            )?;
            self.disciplines.check(timer, timed_self, now)?;
            titanium_cast(spell_id, target_id).map_err(Refused::by_rule)
        })();
        match prepared {
            Ok(packet) => {
                out.send(&packet)?;
                self.disciplines.retry_at = Some(now + RETRY_DELAY);
                self.submitted(
                    spell_id,
                    Source::Discipline,
                    super::producer::key(command).map(|key| key.event),
                    world,
                    out,
                )
            }
            Err(reason) => refused(command, &reason, out),
        }
    }

    /// Sends a discipline the server alone judges: the level, the reuse
    /// timer, any active discipline and the player's state. It answers with
    /// its own lines; nothing waits here for a cast.
    fn leave_to_the_server(
        &mut self,
        command: &ClientCommand,
        packet: Result<EncodedCommand, Refused>,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let now = out.now;
        let packet = packet.and_then(|packet| {
            world.player.as_ref().ok_or("Not in the zone yet")?;
            self.disciplines.retry_ready(now)?;
            Ok(packet)
        });
        match packet {
            Ok(packet) => {
                out.send(&packet)?;
                self.disciplines.retry_at = Some(now + RETRY_DELAY);
                super::producer::settle(
                    world.session_id(),
                    super::producer::key(command).map(|key| key.event),
                    eq_network_game::spells::CastProducerOutcome::NoCastWait,
                    out.log,
                )
            }
            Err(reason) => refused(command, &reason, out),
        }
    }

    /// The bare `/disc`: asks the server when a discipline may next be used,
    /// under the same one-second guard.
    pub(super) fn ask_discipline_reuse(
        &mut self,
        command: &ClientCommand,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let now = out.now;
        let question = match self.use_disciplines {
            DisciplineUse::EqMac => Ok(eqmac::encode(eqmac::REUSE_QUESTION)),
            DisciplineUse::TitaniumByName => world
                .player
                .as_ref()
                .map(|player| titanium_reuse_question(player.spawn_id))
                .ok_or_else(|| Refused::because("Not in the zone yet")),
            DisciplineUse::Unoffered | DisciplineUse::Titanium => Err(Refused::because(
                "Disciplines are unavailable on this server",
            )),
        };
        let question = question.and_then(|question| {
            self.disciplines.retry_ready(now)?;
            Ok(question)
        });
        match question {
            Ok(question) => {
                out.send(&question)?;
                self.disciplines.retry_at = Some(now + RETRY_DELAY);
                Ok(())
            }
            Err(refused) => actions::refuse(command, refused.reason(), out.log),
        }
    }
}

/// `EQMac`'s `/disc` with a discipline: its number for the player's class,
/// or a refusal when it has none.
fn eqmac_packet(spell_id: u32, world: &World) -> Result<EncodedCommand, Refused> {
    let player = world.player.as_ref().ok_or("Not in the zone yet")?;
    let number = player
        .class
        .and_then(|class| eqmac::number(spell_id, class))
        .ok_or("The discipline is unavailable to your character")?;
    Ok(eqmac::encode(number))
}

/// Tells the host why a discipline was not sent.
fn refused(command: &ClientCommand, refused: &Refused, out: &mut Out<'_, '_>) -> Result<()> {
    let reason = refused.reason();
    if let Some(event) = rejected(command, reason) {
        out.log.send(ClientEvent::World(event))?;
    }
    super::producer::refused(command, reason, out.log)?;
    out.log.diagnostic(reason.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::session::feature::{testing, Feature};
    use eq_network_game::disciplines::{Discipline, Reuse};
    use eq_network_game::{spells::CastAnswer, stamp::Admitted};
    use eq_network_game::{spells::CastCommand, stamp::Stamp};

    fn use_spell(spell_id: u32, target_id: u16) -> ClientCommand {
        ClientCommand::Casting(
            Stamp {
                session_id: 1,
                created: Instant::now(),
            }
            .on(CastCommand::Discipline {
                request_id: 1,
                spell_id,
                timer: 1,
                target_id,
                timed_self: true,
            }),
        )
    }

    #[test]
    fn any_listed_discipline_casts_at_its_target_and_an_unlisted_one_is_refused() {
        let mut world = World::new(1);
        world.player.admit(testing::player(7));
        let mut casting = Casting::with_titanium_combat(false, Duration::from_mins(72));
        // No list from the server yet: nothing is sent.
        let report = testing::run(|out| casting.handle(&use_spell(4585, 7), &mut world, out));
        report.result.unwrap();
        assert_eq!(report.sent, []);
        assert!(
            report.events.iter().any(|event| matches!(
                event,
                ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                    event: CastAnswer::Rejected { spell_id: 4585, .. },
                    ..
                }))
            )),
            "{:?}",
            report.events
        );
        let mut player = testing::player(7);
        player.disciplines = Some(vec![4585, 0]);
        world.player.admit(player);
        // A spell the list doesn't hold, and the empty slot, are refused.
        for spell in [4586, 0] {
            let report = testing::run(|out| casting.handle(&use_spell(spell, 7), &mut world, out));
            report.result.unwrap();
            assert_eq!(report.sent, [], "{spell}");
        }
        // A listed one casts with the discipline slot at the target given.
        let report = testing::run(|out| casting.handle(&use_spell(4585, 300), &mut world, out));
        report.result.unwrap();
        assert_eq!(report.sent, [titanium_cast(4585, 300).unwrap()]);
    }

    #[test]
    fn a_server_that_takes_them_by_name_gets_any_discipline_and_the_bare_question() {
        let mut world = World::new(1);
        world.player.admit(testing::player(7));
        let by_name = || {
            let casting = Casting::with_titanium_combat(false, Duration::from_mins(72))
                .with_disciplines_by_name(true);
            assert!(casting
                .capabilities()
                .contains(&crate::world::Capability::DisciplineReuse));
            casting
        };
        // The server sent no list, a timer runs here and one is active: it
        // goes all the same, and nothing waits for a cast.
        let mut casting = by_name();
        casting.disciplines.active = Active::Titanium(4585);
        casting.disciplines.reuse.set(
            Reuse {
                timer: 1,
                remaining: Duration::from_secs(20),
            },
            Instant::now(),
        );
        let report = testing::run(|out| casting.handle(&use_spell(4585, 7), &mut world, out));
        report.result.unwrap();
        assert_eq!(report.sent, [titanium_cast(4585, 7).unwrap()]);
        assert!(
            matches!(
                report.events.as_slice(),
                [ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                    event: CastAnswer::ProducerSettled { .. },
                    ..
                }))]
            ),
            "{:?}",
            report.events
        );
        // A second one within the second does not, nor does the question.
        let question = ClientCommand::Casting(
            Stamp {
                session_id: 1,
                created: Instant::now(),
            }
            .on(CastCommand::AskDisciplineReuse),
        );
        for command in [&use_spell(4586, 7), &question] {
            let report = testing::run(|out| casting.handle(command, &mut world, out));
            report.result.unwrap();
            assert_eq!(report.sent, []);
        }
        let report = testing::run(|out| by_name().handle(&question, &mut world, out));
        report.result.unwrap();
        assert_eq!(report.sent, [titanium_reuse_question(7)]);
        let words: Vec<_> = report.sent[0]
            .body
            .chunks(4)
            .map(|word| u32::from_le_bytes(word.try_into().unwrap()))
            .collect();
        assert_eq!(words, [10, 0, u32::MAX, 7, 0]);
    }

    #[test]
    fn no_target_sends_zero_and_only_a_timed_self_discipline_waits_for_the_active_one() {
        let mut world = World::new(1);
        let mut player = testing::player(7);
        player.disciplines = Some(vec![4585, 4586]);
        world.player.admit(player);
        let command = |spell_id, target_id, timed_self| {
            ClientCommand::Casting(
                Stamp {
                    session_id: 1,
                    created: Instant::now(),
                }
                .on(CastCommand::Discipline {
                    request_id: 1,
                    spell_id,
                    timer: 1,
                    target_id,
                    timed_self,
                }),
            )
        };
        let mut casting = Casting::with_titanium_combat(false, Duration::from_mins(72));
        let report = testing::run(|out| casting.handle(&command(4585, 0, true), &mut world, out));
        report.result.unwrap();
        assert_eq!(report.sent, [titanium_cast(4585, 0).unwrap()]);
        // With a discipline active: a timed self one is refused, any other
        // goes to the server.
        for timed_self in [true, false] {
            let mut casting = Casting::with_titanium_combat(false, Duration::from_mins(72));
            casting.disciplines.active = Active::Titanium(4585);
            let report = testing::run(|out| {
                casting.handle(&command(4586, 300, timed_self), &mut world, out)
            });
            report.result.unwrap();
            if timed_self {
                assert_eq!(report.sent, []);
            } else {
                assert_eq!(report.sent, [titanium_cast(4586, 300).unwrap()]);
            }
        }
    }

    #[test]
    fn staged_discipline_reuse_blocks_both_actions_but_same_linked_timer_does_not() {
        let mut world = World::new(1);
        let mut player = testing::player(7);
        player.class = Some(1);
        player.level = 55;
        player.disciplines = Some(vec![4499, 4503]);
        world.player.admit(player);
        let mut casting = Casting::with_titanium_combat(false, Duration::from_mins(72));
        let command = |discipline: Discipline| use_spell(discipline.spell(), 7);
        let timer = |remaining| Reuse {
            timer: 1,
            remaining,
        };
        let running = timer(Duration::from_secs(20));
        casting
            .admit(
                &Message::Event(WorldEvent::DisciplineReuse(running)),
                &mut world,
                Instant::now(),
            )
            .unwrap();
        casting
            .admit(
                &Message::Event(WorldEvent::LinkedReuse(running)),
                &mut world,
                Instant::now(),
            )
            .unwrap();
        for discipline in Discipline::SUPPORTED {
            let report = testing::run(|out| casting.handle(&command(discipline), &mut world, out));
            report.result.unwrap();
            assert_eq!(report.sent, []);
        }
        let admission = testing::run(|out| casting.admitted(&mut world, out));
        admission.result.unwrap();
        assert!(matches!(
            admission.events.as_slice(),
            [
                ClientEvent::World(WorldEvent::DisciplineReuse(_)),
                ClientEvent::World(WorldEvent::LinkedReuse(_))
            ]
        ));
        let reset = Message::Event(WorldEvent::DisciplineReuse(timer(Duration::ZERO)));
        testing::run(|out| casting.observe(&reset, &mut world, out))
            .result
            .unwrap();
        let report =
            testing::run(|out| casting.handle(&command(Discipline::Defensive), &mut world, out));
        report.result.unwrap();
        assert_eq!(report.sent.len(), 1);
        assert!(matches!(
            report.events.as_slice(),
            [ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                event: CastAnswer::Pending {
                    spell_id: Some(4499),
                    ..
                },
                ..
            }))]
        ));
    }
}
