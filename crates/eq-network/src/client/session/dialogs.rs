//! Admission-scoped Titanium dialogs and player inspection.
use super::{
    actions,
    feature::{Feature, Handled, Out, Refused, World},
    ClientCommand, ClientEvent,
};
use anyhow::Result;
use eq_network_game::confirmations::AnswerCommand;
use eq_network_game::{inspection::InspectCommand, stamp::Stamp, stamp::Stamped};
use eq_network_game::{
    inspection::{self, Inspection, PlayerInspection},
    message::Message,
    popups::{self, PopupOffer},
    world::{Capability, Position, SpawnKind, WorldEvent},
};
use eq_network_game::{popups::PopupAnswer, stamp::Admitted};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Dialogs {
    next_serial: u64,
    popup: Option<PopupOffer>,
    pending: BTreeMap<u16, PendingInspection>,
    /// An unanswered request to a departed incarnation cannot be disambiguated
    /// from a new answer under the same wire spawn ID.
    retired: BTreeSet<u16>,
    latest: Option<u16>,
    note: Option<String>,
    last_reply: Option<Instant>,
}

struct PendingInspection {
    name: String,
    outstanding: u64,
    sent: Instant,
}

/// How long an unanswered request holds the next one to the same player.
/// Inferred, not read from the official program (recording checklist
/// 6.400): it keeps a held key or a script from repeating requests faster
/// than a player clicking.
const ANSWER_WAIT: Duration = Duration::from_secs(5);

fn in_range(own: Position, target: Position, inclusive: bool) -> bool {
    let distance_squared =
        (own.x - target.x).powi(2) + (own.y - target.y).powi(2) + (own.z - target.z).powi(2);
    let limit = inspection::REQUEST_RANGE.powi(2);
    if inclusive {
        distance_squared <= limit
    } else {
        distance_squared < limit
    }
}

fn event(out: &mut Out<'_, '_>, event: WorldEvent) -> Result<()> {
    out.log.send(ClientEvent::World(event))
}

impl Dialogs {
    fn close_popup(&mut self, out: &mut Out<'_, '_>) -> Result<()> {
        if let Some(offer) = self.popup.take() {
            event(
                out,
                WorldEvent::PopupAnswer(Admitted {
                    session_id: offer.session_id,
                    event: PopupAnswer::Closed {
                        serial: offer.serial,
                    },
                }),
            )?;
        }
        Ok(())
    }

    fn inspect(
        &mut self,
        command: &ClientCommand,
        target: eq_network_game::targets::TargetState,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let Some((own, position)) = world.player_at() else {
            return actions::refuse(command, "The player's spawn is unknown.", out.log);
        };
        let Some(id) = target
            .spawn_id
            .filter(|_| target.available && target == world.target.state())
        else {
            return actions::refuse(command, "The selected player has changed.", out.log);
        };
        self.inspect_spawn(command, id, (own, position), world, out)
    }

    /// Sends the inspect request for this spawn: the player's own, or a
    /// visible player in reach.
    fn inspect_spawn(
        &mut self,
        command: &ClientCommand,
        id: u16,
        (own, position): (u16, Position),
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let name = if id == own {
            out.sender.name
        } else {
            let Some(spawn) = world
                .visible_spawn(id)
                .filter(|spawn| spawn.kind == SpawnKind::Player)
            else {
                return actions::refuse(command, "Select a visible player to inspect.", out.log);
            };
            if !in_range(position, spawn.position, false) {
                return actions::refuse(
                    command,
                    "That player is too far away to inspect.",
                    out.log,
                );
            }
            &spawn.name
        };
        if self.retired.contains(&id) {
            return actions::refuse(
                command,
                "An earlier inspection used that player's recycled spawn ID.",
                out.log,
            );
        }
        let ClientCommand::Inspect(Stamped {
            stamp: Stamp { created, .. },
            command: InspectCommand::Player { .. } | InspectCommand::Spawn { .. },
        }) = command
        else {
            unreachable!("only inspection commands inspect");
        };
        if self.pending.get(&id).is_some_and(|pending| {
            pending
                .sent
                .checked_add(ANSWER_WAIT)
                .is_none_or(|ready| *created < ready)
        }) {
            return actions::refuse(
                command,
                "Wait for the earlier inspection of that player.",
                out.log,
            );
        }
        out.send(&inspection::titanium_request(id, own)?)?;
        self.latest = Some(id);
        let pending = self.pending.entry(id).or_insert_with(|| PendingInspection {
            name: name.to_owned(),
            outstanding: 0,
            sent: *created,
        });
        pending.outstanding += 1;
        pending.sent = *created;
        Ok(())
    }

    fn answer(&mut self, report: &Inspection, world: &World, out: &mut Out<'_, '_>) -> Result<()> {
        let Some((own, position)) = world.player_at() else {
            return Ok(());
        };
        let id = report.player_id;
        if report.recipient_id != own {
            return Ok(());
        }
        let Some(pending) = self.pending.get_mut(&id) else {
            return Ok(());
        };
        let name = pending.name.clone();
        pending.outstanding -= 1;
        let settled = pending.outstanding == 0;
        if settled {
            self.pending.remove(&id);
        }
        if self.latest != Some(id) {
            return Ok(());
        }
        if settled {
            self.latest = None;
        }
        let current = if id == own {
            name == out.sender.name
        } else {
            world.visible_spawn(id).is_some_and(|spawn| {
                spawn.kind == SpawnKind::Player
                    && spawn.name == name
                    && in_range(position, spawn.position, true)
            })
        };
        if current {
            event(
                out,
                WorldEvent::PlayerInspection(PlayerInspection {
                    session_id: world.session_id(),
                    name,
                    report: report.clone(),
                }),
            )?;
        }
        Ok(())
    }

    fn retire(&mut self, id: u16) {
        if self.pending.remove(&id).is_some() {
            self.retired.insert(id);
        }
        if self.latest == Some(id) {
            self.latest = None;
        }
    }

    fn reply_to_inspection(
        &mut self,
        target: u16,
        inspector: u16,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let now = out.now;
        let Some(note) = self.note.as_deref() else {
            return Ok(());
        };
        // Titanium uses a single one-second reply timer, regardless of inspector
        // (uncited; recording checklist 6.400).
        if !world.is_player(target)
            || self
                .last_reply
                .is_some_and(|sent| now.duration_since(sent) < Duration::from_secs(1))
            || (!world.is_player(inspector)
                && !world
                    .spawns
                    .all()
                    .any(|spawn| spawn.spawn_id == inspector && spawn.kind == SpawnKind::Player))
        {
            return Ok(());
        }
        let Ok(packet) = inspection::titanium_reply(inspector, target, out.sender.name, note)
        else {
            return out
                .log
                .diagnostic("The inspect reply could not be encoded.".into());
        };
        out.send(&packet)?;
        self.last_reply = Some(now);
        Ok(())
    }
}

impl Feature for Dialogs {
    fn capabilities(&self) -> Vec<Capability> {
        vec![
            Capability::ServerDialogs,
            Capability::PlayerInspection,
            Capability::InspectAnswer,
        ]
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(
            command,
            ClientCommand::Answer(Stamped {
                command: AnswerCommand::Popup { .. },
                ..
            }) | ClientCommand::Inspect(_)
        )
    }

    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        match command {
            ClientCommand::Answer(Stamped {
                stamp: Stamp { session_id, .. },
                command: AnswerCommand::Popup { serial, action, .. },
            }) => {
                self.tick(out.now, world, out)?;
                let Some(offer) = self.popup.as_ref().filter(|offer| {
                    offer.session_id == *session_id
                        && offer.serial == *serial
                        && offer.popup.allows(*action)
                }) else {
                    return Err(
                        Refused::because("That dialog or button is no longer available.").into(),
                    );
                };
                if let Some(packet) = popups::titanium_response(&offer.popup, *action) {
                    out.send(&packet)?;
                }
                Ok(self.close_popup(out)?)
            }
            ClientCommand::Inspect(Stamped {
                command: InspectCommand::Player { target, .. },
                ..
            }) => Ok(self.inspect(command, *target, world, out)?),
            ClientCommand::Inspect(Stamped {
                command: InspectCommand::Spawn { spawn_id, .. },
                ..
            }) => {
                let Some(at) = world.player_at() else {
                    return Err(Refused::because("The player's spawn is unknown.").into());
                };
                Ok(self.inspect_spawn(command, *spawn_id, at, world, out)?)
            }
            ClientCommand::Inspect(Stamped {
                command: InspectCommand::SetNote { note, .. },
                ..
            }) => {
                if note
                    .as_ref()
                    .is_some_and(|note| note.len() >= 256 || note.as_bytes().contains(&0))
                {
                    return Err(Refused::because(
                        "The inspect note must be under 256 bytes with no NUL.",
                    )
                    .into());
                }
                self.note.clone_from(note);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if world.lifecycle.blocks_motion()
            || matches!(message, Message::ZoneOffer(_) | Message::Handoff(_))
        {
            self.retired
                .extend(std::mem::take(&mut self.pending).into_keys());
            self.latest = None;
            return self.close_popup(out);
        }
        let Message::Event(received) = message else {
            return Ok(());
        };
        match received {
            WorldEvent::Popup(popup) => {
                self.next_serial += 1;
                let offer = PopupOffer {
                    session_id: world.session_id(),
                    serial: self.next_serial,
                    expires_at: popup.duration.map(|duration| out.now + duration),
                    popup: popup.clone(),
                };
                self.popup = Some(offer.clone());
                event(out, WorldEvent::PopupOpened(offer))
            }
            WorldEvent::InspectRequest {
                target_id,
                inspector_id,
            } => self.reply_to_inspection(*target_id, *inspector_id, world, out),
            WorldEvent::InspectAnswer(report) => self.answer(report, world, out),
            WorldEvent::Despawn(id) => {
                self.retire(*id);
                Ok(())
            }
            WorldEvent::Spawns(spawns) => {
                for spawn in spawns {
                    self.retire(spawn.spawn_id);
                }
                Ok(())
            }
            WorldEvent::Death(death) => {
                if let Ok(id) = u16::try_from(death.spawn_id) {
                    self.retire(id);
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn tick(&mut self, now: Instant, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        if world.lifecycle.blocks_motion()
            || self
                .popup
                .as_ref()
                .is_some_and(|offer| offer.session_id != world.session_id())
        {
            return self.close_popup(out);
        }
        let Some(offer) = self.popup.as_ref().filter(|offer| {
            // The native frame handler (0x5260fe) uses a strict comparison.
            offer.expires_at.is_some_and(|until| now > until)
        }) else {
            return Ok(());
        };
        if let Some(packet) = popups::titanium_timeout_response(&offer.popup) {
            out.send(&packet)?;
        }
        self.close_popup(out)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{feature::testing, targeting::Targeting};
    use super::*;
    use eq_network_game::inspection::InspectionAnswer;
    use eq_network_game::popups::{Popup, PopupAction};
    use eq_network_game::targets::TargetCommand;

    #[test]
    fn an_old_button_cannot_answer_a_replacement_or_expired_dialog() {
        let mut feature = Dialogs::default();
        let mut world = World::new(5);
        let popup = Message::Event(WorldEvent::Popup(Popup {
            title: "Synthetic".into(),
            text: String::new(),
            buttons: 1,
            duration: Some(Duration::from_secs(10)),
            popup_id: 42,
            negative_id: 0,
            timeout_id: 0,
        }));
        for _ in 0..2 {
            let opened = testing::run(|out| feature.observe(&popup, &mut world, out));
            opened.result.unwrap();
            assert_eq!(opened.sent, []);
        }
        let choose = |session_id, serial| {
            ClientCommand::Answer(
                Stamp {
                    session_id,
                    created: Instant::now(),
                }
                .on(AnswerCommand::Popup {
                    serial,
                    action: PopupAction::Positive,
                }),
            )
        };
        for cmd in [choose(5, 1), choose(4, 2)] {
            let refused = testing::run(|out| feature.handle(&cmd, &mut world, out));
            refused.result.unwrap();
            assert_eq!(refused.sent, []);
            assert_eq!(feature.popup.as_ref().unwrap().serial, 2);
        }
        let sent = testing::run(|out| feature.handle(&choose(5, 2), &mut world, out));
        sent.result.unwrap();
        assert_eq!(sent.sent[0].body, [0, 0, 0, 0, 42, 0, 0, 0]);
        assert!(matches!(
            sent.events.as_slice(),
            [ClientEvent::World(WorldEvent::PopupAnswer(Admitted {
                session_id: 5,
                event: PopupAnswer::Closed { serial: 2 }
            }))]
        ));
        let repeat = testing::run(|out| feature.handle(&choose(5, 2), &mut world, out));
        repeat.result.unwrap();
        assert_eq!(repeat.sent, []);

        testing::run(|out| feature.observe(&popup, &mut world, out))
            .result
            .unwrap();
        feature.popup.as_mut().unwrap().expires_at = Some(Instant::now());
        let expired = testing::run(|out| feature.handle(&choose(5, 3), &mut world, out));
        expired.result.unwrap();
        assert_eq!(expired.sent, []);
        assert!(feature.popup.is_none());
    }

    fn players() -> World {
        let mut world = World::new(5);
        *world.own_spawn = Some(7);
        world.player.admit(testing::player(7));
        world.spawns.insert(testing::spawn(12, SpawnKind::Player));
        world
    }

    #[test]
    fn inspection_correlates_recipient_and_drops_a_recycled_spawn() {
        let mut feature = Dialogs::default();
        let mut world = players();
        testing::run(|out| {
            Targeting.handle(
                &ClientCommand::Target(Stamp::now(5).on(TargetCommand::Select {
                    request_id: 1,
                    spawn_id: Some(12),
                    expected_pet: None,
                })),
                &mut world,
                out,
            )
        })
        .result
        .unwrap();
        let first = Instant::now();
        let target = world.target.state();
        let inspect_at = |created| {
            ClientCommand::Inspect(
                Stamp {
                    session_id: 5,
                    created,
                }
                .on(InspectCommand::Player { target }),
            )
        };
        let inspect = inspect_at(first);
        let request = testing::run(|out| feature.handle(&inspect, &mut world, out));
        request.result.unwrap();
        assert_eq!(request.sent, [inspection::titanium_request(12, 7).unwrap()]);
        // An unanswered request holds the next one to the same player.
        assert_eq!(ANSWER_WAIT, Duration::from_secs(5));
        let early = inspect_at(first + Duration::from_millis(4_999));
        let held = testing::run(|out| feature.handle(&early, &mut world, out));
        held.result.unwrap();
        assert_eq!(held.sent, []);
        let again = inspect_at(first + ANSWER_WAIT);
        let request = testing::run(|out| feature.handle(&again, &mut world, out));
        request.result.unwrap();
        assert_eq!(request.sent, [inspection::titanium_request(12, 7).unwrap()]);
        let reply = |recipient| {
            Message::Event(WorldEvent::InspectAnswer(Inspection {
                recipient_id: recipient,
                player_id: 12,
                equipment: Vec::new(),
                text: "Synthetic".into(),
            }))
        };
        let wrong = testing::run(|out| feature.observe(&reply(8), &mut world, out));
        wrong.result.unwrap();
        assert!(wrong.events.is_empty());
        let right = testing::run(|out| feature.observe(&reply(7), &mut world, out));
        right.result.unwrap();
        assert!(matches!(right.events.as_slice(), [
            ClientEvent::World(WorldEvent::PlayerInspection(PlayerInspection { session_id: 5, name, .. }))
        ] if name == "Spawn 12"));

        let replacement = Message::Event(WorldEvent::Spawns(vec![testing::spawn(
            12,
            SpawnKind::Player,
        )]));
        testing::run(|out| feature.observe(&replacement, &mut world, out))
            .result
            .unwrap();
        let refused = testing::run(|out| feature.handle(&inspect, &mut world, out));
        refused.result.unwrap();
        assert_eq!(refused.sent, []);
        let late = testing::run(|out| feature.observe(&reply(7), &mut world, out));
        late.result.unwrap();
        assert!(late.events.is_empty());
    }

    #[test]
    fn a_spawn_inspection_needs_no_target_and_keeps_the_reach() {
        let mut feature = Dialogs::default();
        let mut world = players();
        let mut far = testing::spawn(13, SpawnKind::Player);
        far.position.x = 20.0;
        world.spawns.insert(far);
        world.spawns.insert(testing::spawn(14, SpawnKind::Npc));
        let inspect = |spawn_id| {
            ClientCommand::Inspect(
                Stamp {
                    session_id: 5,
                    created: Instant::now(),
                }
                .on(InspectCommand::Spawn { spawn_id }),
            )
        };
        // The player themself and another player, with nothing selected:
        // the right-click never targets.
        for id in [7, 12] {
            let sent = testing::run(|out| feature.handle(&inspect(id), &mut world, out));
            sent.result.unwrap();
            assert_eq!(sent.sent, [inspection::titanium_request(id, 7).unwrap()]);
        }
        assert_eq!(world.target.state().spawn_id, None);
        // At 20 or more, and a creature, are refused and send nothing.
        for id in [13, 14] {
            let refused = testing::run(|out| feature.handle(&inspect(id), &mut world, out));
            refused.result.unwrap();
            assert_eq!(refused.sent, [], "{id}");
            assert!(
                matches!(
                    refused.events.first(),
                    Some(ClientEvent::World(WorldEvent::InspectionAnswer(Admitted {
                        session_id: 5,
                        event: InspectionAnswer::Refused { .. }
                    })))
                ),
                "{id}: {:?}",
                refused.events
            );
        }
        // The latest request's answer comes back as a selected player's does.
        let answer = Message::Event(WorldEvent::InspectAnswer(Inspection {
            recipient_id: 7,
            player_id: 12,
            equipment: Vec::new(),
            text: "Synthetic".into(),
        }));
        let shown = testing::run(|out| feature.observe(&answer, &mut world, out));
        shown.result.unwrap();
        assert!(matches!(shown.events.as_slice(), [
            ClientEvent::World(WorldEvent::PlayerInspection(PlayerInspection { session_id: 5, name, .. }))
        ] if name == "Spawn 12"));
    }

    #[test]
    fn replacement_retires_an_outstanding_self_inspection() {
        let mut feature = Dialogs::default();
        let mut world = players();
        testing::run(|out| {
            Targeting.handle(
                &ClientCommand::Target(Stamp::now(5).on(TargetCommand::Select {
                    request_id: 1,
                    spawn_id: Some(7),
                    expected_pet: None,
                })),
                &mut world,
                out,
            )
        })
        .result
        .unwrap();
        let inspect = ClientCommand::Inspect(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(InspectCommand::Player {
                target: world.target.state(),
            }),
        );
        let first = testing::run(|out| feature.handle(&inspect, &mut world, out));
        first.result.unwrap();
        assert_eq!(first.sent, [inspection::titanium_request(7, 7).unwrap()]);
        let replacement = Message::Event(WorldEvent::Spawns(vec![testing::spawn(
            7,
            SpawnKind::Player,
        )]));
        testing::run(|out| feature.observe(&replacement, &mut world, out))
            .result
            .unwrap();
        let refused = testing::run(|out| feature.handle(&inspect, &mut world, out));
        refused.result.unwrap();
        assert_eq!(refused.sent, []);
    }

    #[test]
    fn an_inspection_reply_needs_the_players_known_note_and_own_recipient() {
        let mut feature = Dialogs::default();
        let mut world = players();
        let request = |target_id| {
            Message::Event(WorldEvent::InspectRequest {
                target_id,
                inspector_id: 12,
            })
        };
        let unknown = testing::run(|out| feature.observe(&request(7), &mut world, out));
        unknown.result.unwrap();
        assert_eq!(unknown.sent, []);
        let config = ClientCommand::Inspect(Stamp::now(5).on(InspectCommand::SetNote {
            note: Some("My note".into()),
        }));
        testing::run(|out| feature.handle(&config, &mut world, out))
            .result
            .unwrap();
        let wrong = testing::run(|out| feature.observe(&request(8), &mut world, out));
        wrong.result.unwrap();
        assert_eq!(wrong.sent, []);
        let own = testing::run(|out| feature.observe(&request(7), &mut world, out));
        own.result.unwrap();
        assert_eq!(
            own.sent,
            [inspection::titanium_reply(12, 7, "Tester", "My note").unwrap()]
        );
        world.spawns.insert(testing::spawn(13, SpawnKind::Player));
        let other = Message::Event(WorldEvent::InspectRequest {
            target_id: 7,
            inspector_id: 13,
        });
        let throttled = testing::run(|out| feature.observe(&other, &mut world, out));
        throttled.result.unwrap();
        assert_eq!(throttled.sent, []);
    }
}

#[cfg(test)]
mod popup_tests;
