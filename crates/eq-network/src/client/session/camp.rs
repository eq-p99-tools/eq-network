//! Camping: the official client's 30-second timer between `OP_Camp` and `OP_Logout`.
//!
//! The server only starts its own camp timer when it receives `OP_Camp`; the client
//! decides when to log out, and standing or moving abandons the attempt. The
//! Titanium program counts the 30 seconds from its `OP_Camp`, says how long
//! is left at 25, 20, 15, 10 and 5, sends `OP_Logout` at 30 and closes the
//! zone connection 3 seconds after that (sitting 9, T18 part one). The
//! `EQMac` program's countdown and close are unread: the session counts the
//! same marks there (the client words them as the generation does) and keeps
//! waiting 10 seconds for the reply.
//!
//! Recording checklist 6.380: a camp requested just after walking waits for
//! the existing paced stop to be submitted before the camp packet. Official
//! stop/camp ordering is unverified; no rate, wire field or ACK is invented.
use super::{
    feature::{Feature, Handled, NotDone, Out, Owned, World},
    ClientCommand, ClientEvent, ZoneExit,
};
use anyhow::Result;
use eq_network_game::doors::DoorCommand;
use eq_network_game::items::ItemCommand;
use eq_network_game::movement::{StepCommand, Support};
use eq_network_game::zoning::ZoningCommand;
use eq_network_game::{
    command::Posture,
    message::Message,
    request::Request,
    world::{CampEnd, CampStatus, WorldEvent},
};
use eq_network_game::{command::PostureCommand, stamp::Stamped};
use eq_network_game::{stamp::Stamp, zoning::LeaveCommand};
use std::time::{Duration, Instant};

const CAMP_DURATION: Duration = Duration::from_secs(30);
/// How long the session waits for the logout's reply where the client
/// generation's own wait is unread.
const REPLY_TIMEOUT: Duration = Duration::from_secs(10);
/// The seconds left at which the program says how long the camp has to go.
const COUNTDOWN: [u8; 5] = [25, 20, 15, 10, 5];

pub(super) struct Owner(());
const OWNER: Owner = Owner(());

/// The seated player's policy during a submitted camp countdown.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Seat {
    Inactive,
    StandOnHit,
    KeepOnHit,
    StoodOnHit,
}

impl Owned<Seat, Owner> {
    /// The posture owner calls this only after its normal hit handling
    /// actually stood the seated player. A repeated hit cannot re-arm it.
    pub(super) fn stood_on_hit(&mut self) {
        if **self == Seat::StandOnHit {
            *self.write(&OWNER) = Seat::StoodOnHit;
        }
    }
}

#[derive(Debug, Default)]
enum Phase {
    #[default]
    Idle,
    WaitingForStop {
        session_id: u64,
        admitted: Option<Instant>,
        motion_context: (u64, Instant),
        stop: Option<Instant>,
    },
    Preparing(Instant),
    LoggingOut(Instant),
}

/// Local camp progress for one zone admission.
#[derive(Debug, Default)]
pub(super) struct Camp {
    phase: Phase,
    /// The policy selected by this request, including while a stop is pending.
    keep_seat: bool,
    /// The last of [`COUNTDOWN`] already said for this camp.
    said: Option<u8>,
}

/// A released Forward key can still be settling before camp is sent.
/// Once seated, only an idle report can leave the ground seat unchanged.
#[allow(
    clippy::float_cmp,
    reason = "An unchanged sampled heading compares exactly"
)]
fn settling_ground(command: &ClientCommand, world: &World, waiting: bool) -> bool {
    let ClientCommand::Step(Stamped {
        command: StepCommand::Ground { request, state },
        ..
    }) = command
    else {
        return false;
    };
    let Some(at) = world.body.position() else {
        return false;
    };
    if state.forward() || at.heading != request.position.heading {
        return false;
    }
    waiting
        || !matches!(request.support, Some(Support::Spawn(_)))
            && state.velocity() == [0.; 2]
            && at == request.position
        || super::motion::idle_floor_roundoff(at, request, *state)
}

/// A turn in place, or the still update that ends one: the step keeps the
/// player's point and asks nothing of the legs. Titanium's turn keys only
/// rotate a seated player (0x4a2019, 0x4a2347; no posture call), and its
/// camp ends only when the player stops sitting (0x423003) or changes
/// posture (0x483556), so neither a turn nor letting the turn key go
/// stands the player or ends the camp. Once the camp is sent the heading
/// is free (`after_camp`): the update sent as the key is let go keeps the
/// heading the turn reached. Before then, a camp waiting for the stop of a
/// walk takes only a real turn as in place.
#[allow(
    clippy::float_cmp,
    reason = "a still ground state has exact zero velocity"
)]
fn turning_in_place(command: &ClientCommand, world: &World, after_camp: bool) -> bool {
    let ClientCommand::Step(Stamped { command: step, .. }) = command else {
        return false;
    };
    let (request, ground) = match step {
        StepCommand::Move(request) => (request, None),
        StepCommand::Ground { request, state } => (request, Some(*state)),
        StepCommand::Swim { .. } => return false,
    };
    let Some(at) = world.body.position() else {
        return false;
    };
    let to = request.position;
    request.mode == eq_network_game::movement::MovementMode::Forward
        && request.support.is_none()
        && request.vertical_speed.is_none()
        && request.history.is_none()
        && to.x.to_bits() == at.x.to_bits()
        && to.y.to_bits() == at.y.to_bits()
        && to.z.to_bits() == at.z.to_bits()
        && (after_camp || to.heading.to_bits() != at.heading.to_bits())
        && ground.is_none_or(|state| !state.forward() && state.velocity() == [0.; 2])
}

impl Camp {
    fn begin_seat(&self, world: &mut World) {
        *world.camp_seat.write(&OWNER) = if self.keep_seat {
            Seat::KeepOnHit
        } else {
            Seat::StandOnHit
        };
    }

    /// Whether a camp or logout is in progress.
    fn active(&self) -> bool {
        !matches!(self.phase, Phase::Idle)
    }

    /// Keep the intent local until this admission's existing stop has gone.
    fn request(&mut self, now: Instant, world: &World, out: &mut Out<'_, '_>) -> Handled {
        if self.active() {
            return Ok(());
        }
        if world.body.travel_pending() == Some(true) {
            let Some(motion_context) = world.body.stop_context() else {
                return Ok(out.log.send(ClientEvent::World(WorldEvent::Camp(
                    CampStatus::Rejected("Movement must settle before camping".into()),
                )))?);
            };
            self.phase = Phase::WaitingForStop {
                session_id: world.session_id(),
                admitted: *world.admitted,
                motion_context,
                stop: None,
            };
            return Ok(());
        }
        self.submit(now, out)
    }

    /// Only successful local camp submission starts the countdown. An error
    /// leaves no deferred intent that a caller could accidentally replay.
    fn submit(&mut self, now: Instant, out: &mut Out<'_, '_>) -> Handled {
        self.phase = Phase::Idle;
        out.request(&Request::Camp)?;
        self.start(now);
        Ok(out
            .log
            .send(ClientEvent::World(WorldEvent::Camp(CampStatus::Preparing)))?)
    }

    /// A lost waiting context ends this local request, even before a camp
    /// packet was sent. Clear it first so overlapping events or a failing
    /// notification cannot report or replay it again.
    fn abandon_wait(&mut self, out: &mut Out<'_, '_>) -> Result<()> {
        if matches!(self.phase, Phase::WaitingForStop { .. }) && self.cancel() {
            out.log.send(ClientEvent::World(WorldEvent::Camp(
                CampStatus::Abandoned { by: CampEnd::Other },
            )))?;
        }
        Ok(())
    }

    /// Starts the timer after `OP_Camp` was handed to transport.
    fn start(&mut self, now: Instant) {
        if matches!(self.phase, Phase::Idle) {
            self.phase = Phase::Preparing(now);
            self.said = None;
        }
    }

    /// The countdown mark this tick passes, if one is due and not yet said:
    /// the latest whose time has come, so a late tick skips none it should
    /// not and says each at most once.
    fn countdown_due(&mut self, now: Instant) -> Option<u8> {
        let Phase::Preparing(started) = self.phase else {
            return None;
        };
        let elapsed = now.saturating_duration_since(started);
        let due = COUNTDOWN.into_iter().rev().find(|left| {
            CAMP_DURATION.saturating_sub(Duration::from_secs(u64::from(*left))) <= elapsed
        })?;
        if self.said.is_some_and(|said| said <= due) {
            return None;
        }
        self.said = Some(due);
        Some(due)
    }

    /// Abandons preparation; returns false when nothing was being prepared.
    /// A logout already sent cannot be taken back.
    fn cancel(&mut self) -> bool {
        if matches!(
            self.phase,
            Phase::WaitingForStop { .. } | Phase::Preparing(_)
        ) {
            self.phase = Phase::Idle;
            true
        } else {
            false
        }
    }

    /// Titanium's play loop abandons preparation while its own stun holds
    /// control (0x422198, string 12683). It does not undo a submitted logout
    /// or manufacture a Standing appearance for this cause.
    fn interrupted(&mut self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        let by = if world.control.stunned() {
            CampEnd::Stunned
        } else if *world.camp_seat == Seat::StoodOnHit {
            CampEnd::Other
        } else {
            return Ok(());
        };
        if self.cancel() {
            *world.camp_seat.write(&OWNER) = Seat::Inactive;
            out.log.send(ClientEvent::World(WorldEvent::Camp(
                CampStatus::Abandoned { by },
            )))?;
        }
        Ok(())
    }

    /// Whether the preparation time has elapsed and `OP_Logout` should be sent.
    fn logout_due(&self, now: Instant) -> bool {
        matches!(self.phase, Phase::Preparing(started)
            if now.saturating_duration_since(started) >= CAMP_DURATION)
    }

    /// Records that `OP_Logout` was sent.
    fn logout_sent(&mut self, now: Instant) {
        self.phase = Phase::LoggingOut(now);
    }

    /// Whether a logout was sent, so the camp can no longer be abandoned.
    #[cfg(test)]
    fn logging_out(&self) -> bool {
        matches!(self.phase, Phase::LoggingOut(_))
    }

    /// Whether a sent logout has waited `wait` for its reply.
    fn reply_overdue(&self, now: Instant, wait: Duration) -> bool {
        matches!(self.phase, Phase::LoggingOut(sent)
            if now.saturating_duration_since(sent) >= wait)
    }
}

#[cfg(test)]
#[path = "camp_stop_tests.rs"]
mod stop_tests;

#[cfg(test)]
#[path = "camp_hit_tests.rs"]
mod hit_tests;

#[cfg(test)]
#[path = "camp_stun_tests.rs"]
mod stun_tests;

#[cfg(test)]
#[path = "camp_transport_tests.rs"]
pub(super) mod transport_tests;

impl Feature for Camp {
    fn capabilities(&self) -> Vec<crate::world::Capability> {
        use crate::world::Capability;
        vec![Capability::Camping]
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(command, ClientCommand::Leave(_))
    }

    /// Starts camping.
    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        match command {
            ClientCommand::Leave(Stamped {
                stamp: Stamp { session_id, .. },
                command: choice @ (LeaveCommand::Camp | LeaveCommand::CampKeepingSeat),
            }) if *session_id == world.session_id() && !self.active() => {
                self.keep_seat = *choice == LeaveCommand::CampKeepingSeat;
                self.request(out.now, world, out)?;
                if matches!(self.phase, Phase::Preparing(_)) {
                    self.begin_seat(world);
                }
                Ok(())
            }
            ClientCommand::Leave(Stamped {
                stamp: Stamp { session_id, .. },
                command: LeaveCommand::AtOnce,
            }) if *session_id == world.session_id() => {
                if !matches!(self.phase, Phase::LoggingOut(_)) {
                    // An explicit departure: no automatic sitting, Camp packet
                    // or countdown, but the same Logout and reply owner.
                    out.request(&Request::Logout)?;
                    self.logout_sent(out.now);
                    *world.camp_seat.write(&OWNER) = Seat::Inactive;
                    out.log
                        .send(ClientEvent::World(WorldEvent::Camp(CampStatus::LoggingOut)))?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Standing up, ducking or moving abandons a camp still being prepared.
    fn notice(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let waiting = matches!(self.phase, Phase::WaitingForStop { .. });
        if self.active()
            && matches!(command, ClientCommand::Step(step) if world.body.stationary_rider(step, &world.carriers))
        {
            return Ok(());
        }
        if settling_ground(command, world, waiting) {
            return Ok(());
        }
        if let (
            Phase::WaitingForStop {
                session_id,
                admitted,
                motion_context,
                ..
            },
            ClientCommand::Step(Stamped {
                stamp,
                command: StepCommand::Move(request),
            }),
        ) = (&self.phase, command)
        {
            if *session_id == world.session_id()
                && *admitted == *world.admitted
                && Some(*motion_context) == world.body.stop_context()
                && world.body.is_trailing_stop(stamp.on(request))
            {
                if let Phase::WaitingForStop { stop, .. } = &mut self.phase {
                    *stop = Some(stamp.created);
                }
                // Its normal owner must still validate/encode/submit it.
                return Ok(());
            }
        }
        if turning_in_place(command, world, !waiting) {
            return Ok(());
        }
        let by = match command {
            ClientCommand::Posture(Stamped {
                command:
                    PostureCommand::Set {
                        posture: Posture::Standing,
                        ..
                    },
                ..
            }) => CampEnd::Standing,
            ClientCommand::Step(_)
            | ClientCommand::Zoning(Stamped {
                command: ZoningCommand::CrossLine { .. },
                ..
            }) => CampEnd::Moving,
            ClientCommand::Posture(Stamped {
                command: PostureCommand::Jump { .. },
                ..
            }) if waiting => CampEnd::Moving,
            ClientCommand::Posture(Stamped {
                command:
                    PostureCommand::Set {
                        posture: Posture::Ducking,
                        ..
                    },
                ..
            })
            | ClientCommand::Door(Stamped {
                command: DoorCommand::Click { .. },
                ..
            })
            | ClientCommand::Item(Stamped {
                command: ItemCommand::PickUp { .. },
                ..
            }) => CampEnd::Other,
            _ => return Ok(()),
        };
        if self.cancel() {
            *world.camp_seat.write(&OWNER) = Seat::Inactive;
            // Only a Standing appearance stops the server's own camp timer (EQEmu
            // client_packet.cpp, OP_SpawnAppearance); without it the server logs the
            // character out of its group and guild 29 seconds after /camp. Moving,
            // ducking, opening a door or picking something up stands the camping
            // character up first.
            // The stand is for the server's timer, so it goes even when the
            // player already stands (Titanium skips an unchanged posture,
            // read R19); a player's own stand, which its owner sends next,
            // goes the same way.
            let own_spawn = world.player.as_ref().map(|player| player.spawn_id);
            if !waiting {
                world.posture.owe_stand();
            }
            if let (false, Some(spawn_id)) = (waiting || by == CampEnd::Standing, own_spawn) {
                world.posture.set(spawn_id, Posture::Standing, out)?;
            }
            out.log.send(ClientEvent::World(WorldEvent::Camp(
                CampStatus::Abandoned { by },
            )))?;
        }
        Ok(())
    }

    /// Sends the logout once the camp timer completes, and gives up on a
    /// reply that never came.
    fn tick(&mut self, now: Instant, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        self.interrupted(world, out)?;
        if let Phase::WaitingForStop {
            session_id,
            admitted,
            motion_context,
            stop,
        } = self.phase
        {
            if session_id != world.session_id()
                || admitted != *world.admitted
                || !world.ready()
                || world.lifecycle.blocks_motion()
                || world.body.stop_context() != Some(motion_context)
                || stop.is_some_and(|created| !world.body.accepted_stop(created))
            {
                return self.abandon_wait(out);
            }
            if world.body.travel_pending() == Some(true) {
                return Ok(());
            }
            // Motion's timer runs before Camp's. A failed stop propagates
            // before this point and cannot advance the countdown.
            self.submit(now, out).map_err(NotDone::ends_session)?;
            self.begin_seat(world);
        }
        if !self.logout_due(now) {
            if let Some(seconds_left) = self.countdown_due(now) {
                out.log.send(ClientEvent::World(WorldEvent::Camp(
                    CampStatus::Countdown { seconds_left },
                )))?;
            }
        }
        if self.logout_due(now) {
            out.request_or_end(&Request::Logout)?;
            self.logout_sent(now);
            *world.camp_seat.write(&OWNER) = Seat::Inactive;
            out.log
                .send(ClientEvent::World(WorldEvent::Camp(CampStatus::LoggingOut)))?;
        }
        if self.reply_overdue(now, out.wire.logout_close().unwrap_or(REPLY_TIMEOUT)) {
            out.log.send(ClientEvent::World(WorldEvent::Camp(
                CampStatus::ClosedWithoutReply,
            )))?;
            world.end(ZoneExit::CharacterSelect);
        }
        Ok(())
    }

    fn peer_closed(&mut self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        // Only successful Logout submission commits the local departure.
        // A close while idle, waiting for a stop or counting down is a failure.
        if matches!(self.phase, Phase::LoggingOut(_)) {
            out.log.send(ClientEvent::World(WorldEvent::Camp(
                CampStatus::ServerClosedWithoutReply,
            )))?;
            self.phase = Phase::Idle;
            world.end(ZoneExit::CharacterSelect);
        }
        Ok(())
    }

    /// Dying abandons a camp still being prepared, and the logout's reply
    /// ends the zone connection. A server may log a camping character out
    /// before the timer ends: `EQEmu` camps a GM at once.
    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        self.interrupted(world, out)?;
        match message {
            Message::Event(WorldEvent::ZoneTransfer(_))
                if matches!(self.phase, Phase::WaitingForStop { .. }) =>
            {
                self.abandon_wait(out)?;
            }
            Message::Event(event) if world.owns_death(event) && self.cancel() => {
                *world.camp_seat.write(&OWNER) = Seat::Inactive;
                out.log.send(ClientEvent::World(WorldEvent::Camp(
                    CampStatus::Abandoned { by: CampEnd::Other },
                )))?;
            }
            Message::LoggedOut if self.active() => {
                *world.camp_seat.write(&OWNER) = Seat::Inactive;
                out.log
                    .send(ClientEvent::World(WorldEvent::Camp(CampStatus::Camped)))?;
                world.end(ZoneExit::CharacterSelect);
            }
            _ => (),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::feature::testing;
    use super::*;
    use eq_network_game::command;
    use eq_network_game::stamp::Stamp;

    #[test]
    fn camping_sends_the_request_then_the_logout_and_the_reply_ends_the_session() {
        let mut camp = Camp::default();
        let mut world = World::new(5);
        let request = ClientCommand::Leave(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(LeaveCommand::Camp),
        );
        let outcome = testing::run(|out| camp.handle(&request, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent, [command::titanium_camp()]);
        assert!(matches!(
            outcome.events[..],
            [ClientEvent::World(WorldEvent::Camp(CampStatus::Preparing))]
        ));
        let done = Instant::now() + CAMP_DURATION;
        let outcome = testing::run(|out| camp.tick(done, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(outcome.sent, [command::titanium_logout()]);
        let outcome = testing::run(|out| camp.observe(&Message::LoggedOut, &mut world, out));
        outcome.result.unwrap();
        assert!(matches!(world.exit(), Some(ZoneExit::CharacterSelect)));
    }

    #[test]
    fn immediate_exit_sends_only_logout_once_then_uses_the_existing_reply_owner() {
        let mut camp = Camp::default();
        let mut world = World::new(5);
        let command = ClientCommand::Leave(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(LeaveCommand::AtOnce),
        );
        let output = testing::run(|out| {
            camp.handle(&command, &mut world, out)?;
            camp.handle(&command, &mut world, out)
        });
        output.result.unwrap();
        assert_eq!(output.sent, [command::titanium_logout()]);
        assert!(camp.logging_out());
        assert!(matches!(
            output.events[..],
            [ClientEvent::World(WorldEvent::Camp(CampStatus::LoggingOut))]
        ));
        assert!(world.exit().is_none(), "submission is not a server reply");
        let output = testing::run(|out| camp.observe(&Message::LoggedOut, &mut world, out));
        output.result.unwrap();
        assert!(matches!(world.exit(), Some(ZoneExit::CharacterSelect)));
    }

    #[test]
    fn a_logout_before_the_timer_ends_the_camp_at_once() {
        let mut camp = Camp::default();
        let mut world = World::new(5);
        // Not camping, a logout is no camp of the player's.
        let outcome = testing::run(|out| camp.observe(&Message::LoggedOut, &mut world, out));
        outcome.result.unwrap();
        assert!(world.exit().is_none() && outcome.events.is_empty());
        // EQEmu camps a GM at once, without waiting for the logout.
        camp.start(Instant::now());
        let outcome = testing::run(|out| camp.observe(&Message::LoggedOut, &mut world, out));
        outcome.result.unwrap();
        assert!(matches!(
            outcome.events[..],
            [ClientEvent::World(WorldEvent::Camp(CampStatus::Camped))]
        ));
        assert!(matches!(world.exit(), Some(ZoneExit::CharacterSelect)));
    }

    #[test]
    fn using_a_door_abandons_the_camp_and_stands_the_player_up_first() {
        let mut camp = Camp::default();
        let mut world = World::new(5);
        world.player.admit(testing::player(7));
        camp.start(Instant::now());
        let click = ClientCommand::Door(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(DoorCommand::Click {
                door_id: 1,
                point: None,
            }),
        );
        let outcome = testing::run(|out| camp.notice(&click, &mut world, out));
        outcome.result.unwrap();
        assert_eq!(
            outcome.sent,
            [command::titanium_posture(7, Posture::Standing).unwrap()]
        );
        assert!(matches!(
            outcome.events[..],
            [
                ClientEvent::World(WorldEvent::Posture { spawn_id: 7, .. }),
                ClientEvent::World(WorldEvent::Camp(CampStatus::Abandoned {
                    by: CampEnd::Other
                })),
            ]
        ));
        assert!(!camp.active());
    }

    /// The camp's stand is for the server's timer, so it goes on Titanium
    /// even when the player already stands, as the player's own stand does.
    #[test]
    fn a_camp_ended_while_standing_still_sends_one_stand() {
        let click = ClientCommand::Door(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(DoorCommand::Click {
                door_id: 1,
                point: None,
            }),
        );
        let stand = ClientCommand::Posture(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(PostureCommand::Set {
                spawn_id: 7,
                posture: Posture::Standing,
            }),
        );
        for ending in [click, stand] {
            let mut camp = Camp::default();
            let mut world = World::new(5);
            *world.own_spawn = Some(7);
            world.player.admit(testing::player(7));
            world
                .posture
                .observed(eq_network_game::world::PostureState::Standing);
            camp.start(Instant::now());
            let outcome = testing::run(|out| {
                camp.notice(&ending, &mut world, out)?;
                let mut stances = super::super::posture::Stances;
                if stances.owns(&ending) {
                    stances.handle(&ending, &mut world, out)?;
                }
                anyhow::Ok(())
            });
            outcome.result.unwrap();
            assert_eq!(
                outcome.sent,
                [command::titanium_posture(7, Posture::Standing).unwrap()],
                "{ending:?}"
            );
            assert!(!world.posture.stand_owed());
        }
    }

    #[test]
    fn an_abandoned_camp_says_whether_standing_or_moving_ended_it() {
        let ended_by = |command: ClientCommand| {
            let mut camp = Camp::default();
            let mut world = World::new(5);
            world.player.admit(testing::player(7));
            camp.start(Instant::now());
            let outcome = testing::run(|out| camp.notice(&command, &mut world, out));
            outcome.result.unwrap();
            outcome.events.into_iter().find_map(|event| match event {
                ClientEvent::World(WorldEvent::Camp(CampStatus::Abandoned { by })) => Some(by),
                _ => None,
            })
        };
        let stand = ClientCommand::Posture(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(PostureCommand::Set {
                spawn_id: 7,
                posture: Posture::Standing,
            }),
        );
        let duck = ClientCommand::Posture(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(PostureCommand::Set {
                spawn_id: 7,
                posture: Posture::Ducking,
            }),
        );
        let step = ClientCommand::Step(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(StepCommand::Move(
                eq_network_game::movement::MovementRequest {
                    mode: eq_network_game::movement::MovementMode::Forward,
                    heading: eq_network_game::movement::HeadingUpdate::Rate,
                    position: eq_network_game::world::Position::default(),
                    support: None,
                    vertical_speed: None,
                    history: None,
                },
            )),
        );
        let sit = ClientCommand::Posture(
            Stamp {
                session_id: 5,
                created: Instant::now(),
            }
            .on(PostureCommand::Set {
                spawn_id: 7,
                posture: Posture::Sitting,
            }),
        );
        assert_eq!(ended_by(stand), Some(CampEnd::Standing));
        assert_eq!(ended_by(step), Some(CampEnd::Moving));
        assert_eq!(ended_by(duck), Some(CampEnd::Other));
        assert_eq!(ended_by(sit), None);
    }

    #[test]
    fn camp_waits_thirty_seconds_and_standing_cancels_only_before_logout() {
        let now = Instant::now();
        let mut camp = Camp::default();
        assert!(!camp.active() && !camp.cancel());
        camp.start(now);
        assert!(camp.active());
        assert!(!camp.logout_due(now + Duration::from_secs(29)));
        assert!(camp.cancel());
        assert!(!camp.active());
        camp.start(now);
        camp.start(now + Duration::from_secs(20));
        assert!(camp.logout_due(now + CAMP_DURATION));
        camp.logout_sent(now + CAMP_DURATION);
        assert!(camp.logging_out() && !camp.logout_due(now + CAMP_DURATION));
        assert!(!camp.cancel());
        let three = Duration::from_secs(3);
        assert!(!camp.reply_overdue(now + CAMP_DURATION + Duration::from_secs(2), three));
        assert!(camp.reply_overdue(now + CAMP_DURATION + three, three));
        assert!(!camp.reply_overdue(now + CAMP_DURATION + Duration::from_secs(9), REPLY_TIMEOUT));
        assert!(camp.reply_overdue(now + CAMP_DURATION + REPLY_TIMEOUT, REPLY_TIMEOUT));
    }

    #[test]
    fn the_countdown_says_each_five_seconds_left_once() {
        let now = Instant::now();
        let mut camp = Camp::default();
        assert_eq!(camp.countdown_due(now), None);
        camp.start(now);
        let at = |seconds| now + Duration::from_secs(seconds);
        assert_eq!(camp.countdown_due(at(4)), None);
        assert_eq!(camp.countdown_due(at(5)), Some(25));
        assert_eq!(camp.countdown_due(at(6)), None);
        // A late tick says the latest mark only.
        assert_eq!(camp.countdown_due(at(16)), Some(15));
        assert_eq!(camp.countdown_due(at(19)), None);
        assert_eq!(camp.countdown_due(at(20)), Some(10));
        assert_eq!(camp.countdown_due(at(25)), Some(5));
        assert_eq!(camp.countdown_due(at(29)), None);
        // A new camp counts again.
        assert!(camp.cancel());
        camp.start(at(40));
        assert_eq!(camp.countdown_due(at(45)), Some(25));
    }
}
