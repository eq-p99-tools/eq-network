//! Training skills at an in-reach guildmaster of the player's class.
//! `EQEmu` retains its existing skill and balance projection. P99 follows
//! Titanium local press-time point/coin spending (read 6.683). Received
//! skill values replace local projections without another spend.
//! TAKP and Quarm follow `EQEmu`'s projection with the guildmaster's price
//! scale, and train languages as the `EQMac` program does (6.597): its own
//! gate in its order, then the practice resolved at once, as neither server
//! says anything back.
use super::{
    actions,
    feature::{Feature, Handled, Out, Refused, World},
    waiting::{Late, Waiting},
    ClientCommand, ClientEvent,
};
use anyhow::Result;
use eq_network_game::{abilities::SkillCommand, stamp::Stamped};
use eq_network_game::{
    message::Message,
    request::Request,
    training::{
        self, TrainingOffer, TrainingReply, TrainingRequest, TrainingSubject, TrainingUpdate,
    },
    world::{SpawnKind, WorldEvent},
};
use eq_network_game::{stamp::Admitted, training::TrainingAnswer, waits::WaitedRequest};
use std::time::Instant;

/// Why a guildmaster's answer is dropped.
const UNASKED_TRAINING: &str = "a guildmaster's answer to no current request";

/// Practice points each level brings.
const POINTS_PER_LEVEL: u32 = 5;

/// Mac 0x4e06ef adds five once on an accepted rise whose received prior
/// high-water level is lower. Missing balance authority stays missing.
pub(super) fn eqmac_level_points(points: Option<u32>, current: u8, previous: u8) -> Option<u32> {
    points.map(|points| {
        points.saturating_add(if previous < current {
            POINTS_PER_LEVEL
        } else {
            0
        })
    })
}

/// Trains the player's skills at a guildmaster.
pub(super) struct Training {
    /// The guildmaster asked to train, or training, if any.
    trainer: Option<Trainer>,
    /// The guildmasters asked to train, by spawn ID. The answer names the
    /// guildmaster and says only what the player can train there.
    openings: Waiting<u16>,
    /// Practices the server may yet carry out: each keeps its point and its
    /// cost from being spent again. The server refuses one silently, for
    /// instance a skill the player's level cannot train yet, and says a
    /// skill's new value for every one it carried out, so one given up
    /// without an answer spent nothing.
    practices: Waiting<Practice>,
    /// Unspent practice points, once the zone has admitted the player.
    points: Option<u32>,
    /// The highest level the player reached in this zone.
    highest_level: u8,
    /// P99 follows native admission and press-time practice spending.
    p99: bool,
    /// TAKP and Quarm: `EQEmu`'s projection, priced by the guildmaster's
    /// scale, with languages under the `EQMac` program's gate (6.597).
    eqmac: bool,
}

impl Default for Training {
    fn default() -> Self {
        Self {
            trainer: None,
            openings: Waiting::new(WaitedRequest::TrainingOpening),
            practices: Waiting::new(WaitedRequest::Practice),
            points: None,
            highest_level: 0,
            p99: false,
            eqmac: false,
        }
    }
}

/// A guildmaster the player asked to train with.
struct Trainer {
    /// Their spawn.
    spawn_id: u16,
    /// Their answer, once it came.
    offer: Option<TrainingOffer>,
}

/// A practice sent to the server.
#[derive(Debug)]
struct Practice {
    /// The skill.
    skill: u32,
    /// Its value when the practice was sent.
    from: u32,
    /// What the practice costs, in copper.
    cost: u64,
}

/// The value TAKP and Quarm keep for a skill the player has not trained
/// (254) or cannot have (255): `Client::OPGMTrainSkill` takes 254 as a new
/// skill once its level is reached, and prices a new skill at nothing.
const EQMAC_UNTRAINED: u32 = 254;

/// The `EQMac` program's training lines (read 6.597): a language the player
/// can't learn yet (0x327c), no practice points (0x327d), a language at 100
/// (0x327e, naming it), one at the guildmaster's limit (0x327f), and coins
/// short of the cost (0x2f21, naming the guildmaster).
const EQMAC_LANGUAGE_TOO_YOUNG: u32 = 0x327c;
const EQMAC_NO_PRACTICES: u32 = 0x327d;
const EQMAC_LANGUAGE_MASTERED: u32 = 0x327e;
const EQMAC_TRAINER_LIMIT: u32 = 0x327f;
const EQMAC_CANNOT_AFFORD: u32 = 0x2f21;

impl Training {
    /// P99 uses native admission fields and keeps skill and point authority separate.
    pub(super) fn project1999() -> Self {
        Self {
            p99: true,
            ..Self::default()
        }
    }

    /// TAKP and Quarm (6.597).
    pub(super) fn eqmac() -> Self {
        Self {
            eqmac: true,
            ..Self::default()
        }
    }

    /// Whether a received value raised a skill from `from`: on TAKP and
    /// Quarm an untrained skill's 254 falls to its first trained value.
    fn raised(&self, from: u32, value: u32) -> bool {
        if self.eqmac && from >= EQMAC_UNTRAINED {
            value < EQMAC_UNTRAINED
        } else {
            value > from
        }
    }

    /// Checks the current trainer spawn and reach before interacting.
    fn eligible(trainer: u16, world: &World) -> Result<(), &'static str> {
        let Some(((_, position), player)) = world.player_at().zip(world.player.as_ref()) else {
            return Err("Not in the zone yet");
        };
        let Some(spawn) = world.spawns.visible(trainer) else {
            return Err("You must first target your guildmaster.");
        };
        let teaches = spawn.kind == SpawnKind::Npc
            && spawn
                .class
                .zip(player.class)
                .is_some_and(|(trainer, player)| training::trains(trainer, player));
        if !teaches {
            return Err("That is not your guildmaster.");
        }
        let (dx, dy, dz) = (
            spawn.position.x - position.x,
            spawn.position.y - position.y,
            spawn.position.z - position.z,
        );
        let distance = dx * dx + dy * dy + dz * dz;
        if !distance.is_finite() || distance > training::RANGE * training::RANGE {
            return Err("You are too far away from your guildmaster.");
        }
        Ok(())
    }

    /// Opens training with a guildmaster, leaving any other first on `EQEmu`.
    fn open(&mut self, trainer: u16, world: &World, out: &mut Out<'_, '_>) -> Handled {
        if let Err(reason) = Self::eligible(trainer, world) {
            return Err(Refused::because(reason).into());
        }
        if self
            .trainer
            .as_ref()
            .is_some_and(|open| open.spawn_id == trainer)
        {
            return Ok(());
        }
        if self.p99 && self.trainer.is_some() {
            return Err(
                Refused::because("Finish training with the current guildmaster first.").into(),
            );
        }
        self.forget_openings(out.now);
        if let Some(open) = self.trainer.take() {
            out.request_or_end(&Request::EndTraining(open.spawn_id))?;
        }
        self.openings.ask(
            trainer,
            &Request::OpenTraining(trainer),
            world.session_id(),
            out,
        )?;
        self.trainer = Some(Trainer {
            spawn_id: trainer,
            offer: None,
        });
        Ok(())
    }

    /// The player asked elsewhere, or left: no window opens for what was
    /// asked before.
    fn forget_openings(&mut self, now: Instant) {
        self.openings.release(now, Late::Dropped, |_| true);
    }

    /// The practice points and the copper that practices may still take.
    fn owed(&self) -> (u32, u64) {
        self.practices
            .open()
            .fold((0, 0), |(points, cost), practice| {
                (points + 1, cost.saturating_add(practice.cost))
            })
    }

    /// Why the player cannot practice a skill now, if they cannot, and what
    /// the practice costs if they can.
    fn practice(
        &self,
        subject: TrainingSubject,
        world: &World,
    ) -> Result<(u16, u32, u64), Refused> {
        let refuse = |reason: &'static str| Err(Refused::because(reason));
        let Some((trainer, offer)) = self.trainer.as_ref().and_then(|trainer| {
            trainer
                .offer
                .as_ref()
                .map(|offer| (trainer.spawn_id, offer))
        }) else {
            return refuse("You are not training with a guildmaster.");
        };
        if self.p99 {
            Self::eligible(trainer, world).map_err(Refused::because)?;
            if self.points.is_none() {
                return refuse("The practice point balance is unknown.");
            }
        }
        // Recheck the live trainer for the new bank as well as the received offer.
        if matches!(subject, TrainingSubject::Language(_)) {
            Self::eligible(trainer, world).map_err(Refused::because)?;
        }
        let cap = offer.subject_cap(subject);
        if let TrainingSubject::Language(language) = subject {
            self.practices
                .check(|practice| practice.skill == subject.update_id())?;
            if !world.player.as_ref().is_some_and(|player| {
                training::titanium_language_trainable(
                    language,
                    player.race,
                    player.class,
                    player.level,
                )
            }) {
                return refuse("Your guildmaster cannot train you in that language yet.");
            }
        }
        if cap == 0 {
            return refuse("Your guildmaster cannot train you in that skill.");
        }
        let (unanswered, owed) = self.owed();
        if self.points.unwrap_or(0) <= unanswered {
            return refuse("You do not have any practice points left.");
        }
        let value = world
            .player
            .as_ref()
            .and_then(|player| subject.value(player));
        let value = match value {
            Some(value) => value,
            None if self.p99 || matches!(subject, TrainingSubject::Language(_)) => {
                return refuse("Your current skill value is unknown.")
            }
            None => 0,
        };
        // TAKP's and Quarm's untrained skill is a new one, priced at nothing.
        let priced = if self.eqmac && value >= EQMAC_UNTRAINED {
            0
        } else {
            value
        };
        if self.p99
            && matches!(subject, TrainingSubject::Language(_))
            && priced >= training::LANGUAGE_CAP
        {
            return refuse("You have mastered that language.");
        }
        if priced >= cap {
            return refuse("You cannot be trained any further in that skill.");
        }
        let cost = match offer.price_scale {
            Some(scale) if self.eqmac => training::eqmac_practice_cost(priced, scale),
            _ => training::practice_cost(priced),
        };
        if self.p99 && cost > 0 && world.coins.purse.is_none() {
            return refuse("Your purse balance is unknown.");
        }
        let purse = world.coins.purse.map_or(0, |coins| coins.total_copper());
        if purse < owed.saturating_add(cost) {
            return refuse("You cannot afford to train that skill.");
        }
        Ok((trainer, value, cost))
    }

    /// Practices a skill once.
    fn train(
        &mut self,
        command: &ClientCommand,
        subject: TrainingSubject,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        if let (true, TrainingSubject::Language(language)) = (self.eqmac, subject) {
            return self.train_eqmac_language(command, language, world, out);
        }
        let (trainer, from, cost) = match self.practice(subject, world) {
            Ok(practice) => practice,
            Err(reason) if self.p99 => {
                let language = matches!(subject, TrainingSubject::Language(_));
                let string_id = match reason.reason() {
                    "You do not have any practice points left." => Some(0x327d),
                    "You cannot afford to train that skill." => Some(0x2f21),
                    "Your guildmaster cannot train you in that language yet." => Some(0x327c),
                    "You have mastered that language." => Some(0x327e),
                    "You cannot be trained any further in that skill." => {
                        Some(if language { 0x327f } else { 0x3283 })
                    }
                    _ => None,
                };
                let arguments = if string_id == Some(0x2f21) {
                    self.trainer
                        .as_ref()
                        .and_then(|trainer| world.spawns.visible(trainer.spawn_id))
                        .map(|trainer| vec![trainer.name.clone()])
                        .unwrap_or_default()
                } else if let (TrainingSubject::Language(id), Some(0x327e | 0x327f)) =
                    (subject, string_id)
                {
                    vec![id.to_string()]
                } else {
                    Vec::new()
                };
                return Ok(out.log.send(ClientEvent::World(WorldEvent::TrainingAnswer(
                    Admitted {
                        session_id: world.session_id(),
                        event: TrainingAnswer::Refused {
                            reason: reason.reason().into(),
                            string_id,
                            arguments,
                        },
                    },
                )))?);
            }
            Err(refused) => return Err(refused.into()),
        };
        let request = match subject {
            TrainingSubject::Skill(skill) => Request::Train { trainer, skill },
            TrainingSubject::Language(_) => Request::Practice { trainer, subject },
        };
        if self.p99 {
            out.request(&request)?;
            // Native 0x56b48e spends at the press, never on skill-up.
            // Commit only after the transport accepts the request.
            self.points = self.points.map(|points| points.saturating_sub(1));
            world.happened(Message::Event(WorldEvent::Training(
                TrainingUpdate::Practiced {
                    subject,
                    from,
                    cost,
                },
            )));
            if let Some(points) = self.points {
                world.happened(Message::Event(WorldEvent::PracticePoints(points)));
            }
        } else {
            let practice = Practice {
                skill: subject.update_id(),
                from,
                cost,
            };
            self.practices
                .ask(practice, &request, world.session_id(), out)?;
        }
        Ok(())
    }

    /// Leaves training; with none open there is nothing to leave.
    fn end(&mut self, out: &mut Out<'_, '_>) -> Handled {
        let Some(trainer) = self.trainer.take() else {
            return Ok(());
        };
        if !self.p99 || trainer.offer.is_some() {
            if let Err(error) = out.request(&Request::EndTraining(trainer.spawn_id)) {
                self.trainer = Some(trainer);
                return Err(error);
            }
        }
        self.forget_openings(out.now);
        Ok(out.log.send(ClientEvent::World(WorldEvent::Training(
            TrainingUpdate::Ended,
        )))?)
    }

    /// Drops an offer when its trainer or zone is no longer current.
    fn invalidate_trainer(&mut self, out: &mut Out<'_, '_>) -> Result<()> {
        self.forget_openings(out.now);
        if self.trainer.take().is_some() {
            out.log.send(ClientEvent::World(WorldEvent::Training(
                TrainingUpdate::Ended,
            )))?;
        }
        Ok(())
    }

    /// Whether a guildmaster's reply is for the player where they now are.
    fn reply_current(&self, reply: &TrainingReply, world: &World) -> bool {
        world.own_spawn.map(u32::from) == Some(reply.trainee)
            && Self::eligible(reply.offer.trainer, world).is_ok()
            && (!self.p99 || world.ready() && !world.lifecycle.blocks_motion())
    }

    /// Tracks P99 trainer lifecycle; received skills never spend again.
    fn observe_p99(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let trainer = self.trainer.as_ref().map(|trainer| trainer.spawn_id);
        match message {
            Message::TrainingReply(reply)
                if !reply.accepted
                    && self.reply_current(reply, world)
                    && self
                        .openings
                        .answered(|trainer| *trainer == reply.offer.trainer)
                        .is_some_and(|answered| answered.in_time) =>
            {
                self.trainer = None;
                out.log
                    .send(ClientEvent::World(WorldEvent::TrainingAnswer(Admitted {
                        session_id: world.session_id(),
                        event: TrainingAnswer::Refused {
                            reason: "The guildmaster declined to open training.".into(),
                            string_id: None,
                            arguments: Vec::new(),
                        },
                    })))?;
            }
            Message::TrainingReply(_) => out.log.dropped(UNASKED_TRAINING)?,
            Message::Event(WorldEvent::Level {
                current, previous, ..
            }) if current != previous && self.points.take().is_some() => {
                out.log.send(ClientEvent::World(WorldEvent::Training(
                    TrainingUpdate::PointsUncertain,
                )))?;
            }
            Message::Event(WorldEvent::Despawn(id)) if trainer == Some(*id) => {
                self.invalidate_trainer(out)?;
            }
            Message::Event(WorldEvent::Spawns(spawns))
                if spawns.iter().any(|spawn| trainer == Some(spawn.spawn_id)) =>
            {
                self.invalidate_trainer(out)?;
            }
            Message::Event(event) if world.owns_death(event) => {
                self.invalidate_trainer(out)?;
            }
            Message::ZoneOffer(_)
            | Message::ZoneAnswer(_)
            | Message::Handoff(_)
            | Message::LoggedOut => {
                self.invalidate_trainer(out)?;
            }
            _ => (),
        }
        Ok(())
    }

    /// Practices a language on TAKP or Quarm as the `EQMac` program does
    /// (0x47ea1f, 0x4efc95, 0x4ef6c7; reads 6.597a and its follow-up): its
    /// gate's checks in its order, each refusing with the program's line
    /// and sending nothing, then the coins, then the send. Neither server
    /// answers a language practice (TAKP 44afcbf and Quarm fc75fcf,
    /// `Client::OPGMTrainSkill` and `IncreaseLanguageSkill`: only string
    /// 449), so the practice is resolved at once, as the program resolves
    /// it: a point spent, the cost paid, the language one higher. The next
    /// profile the server sends overwrites that prediction either way.
    fn train_eqmac_language(
        &mut self,
        command: &ClientCommand,
        language: u8,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        let (trainer, from, cost) = match self.eqmac_language(language, world) {
            Ok(practice) => practice,
            Err((reason, line, arguments)) => {
                return Ok(actions::refuse_naming(
                    command,
                    (reason, line),
                    &arguments,
                    out.log,
                )?)
            }
        };
        let subject = TrainingSubject::Language(language);
        out.request(&Request::Practice { trainer, subject })?;
        world.happened(Message::Event(WorldEvent::Training(
            TrainingUpdate::Trained {
                skill: subject.update_id(),
                value: from.saturating_add(1),
                cost,
            },
        )));
        Ok(())
    }

    /// The `EQMac` program's checks before a language practice, in its
    /// order, with each refusal's words, the program's line and what that
    /// line names; or the guildmaster, the language's value and the cost the
    /// server will take.
    #[allow(clippy::type_complexity)]
    fn eqmac_language(
        &self,
        language: u8,
        world: &World,
    ) -> Result<(u16, u32, u64), (&'static str, Option<u32>, Vec<String>)> {
        let ours = |reason: &'static str| (reason, None, Vec::new());
        let Some((trainer, offer)) = self.trainer.as_ref().and_then(|trainer| {
            trainer
                .offer
                .as_ref()
                .map(|offer| (trainer.spawn_id, offer))
        }) else {
            return Err(ours("You are not training with a guildmaster."));
        };
        Self::eligible(trainer, world).map_err(ours)?;
        let Some(levels) = world.language_levels() else {
            return Err(ours(
                "Language training needs the installed program's language table.",
            ));
        };
        let Some(player) = world.player.as_ref() else {
            return Err(ours("Not in the zone yet"));
        };
        let subject = TrainingSubject::Language(language);
        let Some(value) = subject.value(player) else {
            return Err(ours("Your current skill value is unknown."));
        };
        // The window lists only the languages the player already speaks.
        let cap = offer.subject_cap(subject);
        if value == 0 || cap == 0 {
            return Err(ours("Your guildmaster cannot train you in that language."));
        }
        if !training::eqmac_language_trainable(
            levels,
            language,
            player.race,
            player.class,
            player.level,
        ) {
            return Err((
                "Your guildmaster cannot train you in that language yet.",
                Some(EQMAC_LANGUAGE_TOO_YOUNG),
                Vec::new(),
            ));
        }
        let (unanswered, owed) = self.owed();
        if self.points.unwrap_or(0) <= unanswered {
            return Err((
                "You do not have any practice points left.",
                Some(EQMAC_NO_PRACTICES),
                Vec::new(),
            ));
        }
        if value >= training::LANGUAGE_CAP {
            return Err((
                "You have mastered that language.",
                Some(EQMAC_LANGUAGE_MASTERED),
                vec![language.to_string()],
            ));
        }
        if value >= cap {
            return Err((
                "Your guildmaster cannot train you any further in that language.",
                Some(EQMAC_TRAINER_LIMIT),
                Vec::new(),
            ));
        }
        // The program checks the purse against its own figure; the server
        // then takes its own (TAKP 44afcbf and Quarm fc75fcf,
        // `TakeMoneyFromPP`) without saying so, which is what is paid here.
        let scale = offer.price_scale.map_or(1.0, training::PriceScale::get);
        let purse = world.coins.purse.map_or(0, |coins| coins.total_copper());
        if purse < owed.saturating_add(training::eqmac_program_cost(value, scale)) {
            let name = world
                .spawns
                .visible(trainer)
                .map(|spawn| spawn.name.clone())
                .unwrap_or_default();
            return Err((
                "You cannot afford to train that language.",
                Some(EQMAC_CANNOT_AFFORD),
                vec![name],
            ));
        }
        let cost = offer
            .price_scale
            .map_or(0, |scale| training::eqmac_practice_cost(value, scale));
        Ok((trainer, value, cost))
    }

    /// Tells the host how many practice points are left.
    fn tell_points(&self, out: &mut Out<'_, '_>) -> Result<()> {
        match self.points {
            Some(points) => out
                .log
                .send(ClientEvent::World(WorldEvent::PracticePoints(points))),
            None => Ok(()),
        }
    }
}

impl Feature for Training {
    #[cfg(test)]
    fn kept_rules(&self) -> Vec<(&'static str, String)> {
        vec![(
            "skill_training",
            if self.p99 {
                "AtPress"
            } else if self.eqmac {
                "OnSkillUpMac"
            } else {
                "OnSkillUp"
            }
            .into(),
        )]
    }

    fn capabilities(&self) -> Vec<crate::world::Capability> {
        vec![crate::world::Capability::Training]
    }

    fn admitted(&mut self, world: &mut World, _out: &mut Out<'_, '_>) -> Result<()> {
        if let Some(player) = world.player.as_ref() {
            self.points = player.practice_points;
            self.highest_level = player.level;
        }
        Ok(())
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(
            command,
            ClientCommand::Skill(Stamped {
                command: SkillCommand::Train { .. },
                ..
            })
        )
    }

    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        let ClientCommand::Skill(Stamped {
            command: SkillCommand::Train { request, .. },
            ..
        }) = command
        else {
            return Ok(());
        };
        match *request {
            TrainingRequest::Open { trainer } => Ok(self.open(trainer, world, out)?),
            TrainingRequest::Train { skill } => {
                Ok(self.train(command, TrainingSubject::Skill(skill), world, out)?)
            }
            TrainingRequest::TrainAt { trainer, skill } => {
                if self.trainer.as_ref().map(|offer| offer.spawn_id) != Some(trainer) {
                    return Err(
                        Refused::because("That training window is no longer current.").into(),
                    );
                }
                Ok(self.train(command, TrainingSubject::Skill(skill), world, out)?)
            }
            TrainingRequest::PracticeAt { trainer, subject } => {
                if self.trainer.as_ref().map(|offer| offer.spawn_id) != Some(trainer) {
                    return Err(
                        Refused::because("That training window is no longer current.").into(),
                    );
                }
                Ok(self.train(command, subject, world, out)?)
            }
            TrainingRequest::End => Ok(self.end(out)?),
        }
    }

    fn tick(&mut self, now: Instant, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        if self.openings.tick(now, world.session_id(), out)? {
            // The window never opened. A late answer still opens it, unless
            // the player has asked elsewhere by then.
            self.trainer = None;
            out.log
                .send(ClientEvent::World(WorldEvent::TrainingAnswer(Admitted {
                    session_id: world.session_id(),
                    event: TrainingAnswer::Refused {
                        reason: "The guildmaster has not answered. You can ask again.".into(),
                        string_id: None,
                        arguments: Vec::new(),
                    },
                })))?;
        }
        self.practices.tick(now, world.session_id(), out)?;
        let left = self.p99
            && self.trainer.as_ref().is_some_and(|trainer| {
                world.lifecycle.blocks_motion() || Self::eligible(trainer.spawn_id, world).is_err()
            });
        if left {
            self.invalidate_trainer(out)?;
        }
        Ok(())
    }

    /// Scopes opening replies and preserves `EQEmu`'s existing skill projection.
    fn explain(&mut self, message: &mut Message, world: &World, _now: Instant) {
        if let Message::TrainingReply(reply) = message {
            let current = (reply.accepted || !self.p99)
                && self.reply_current(reply, world)
                && self
                    .openings
                    .answered(|trainer| *trainer == reply.offer.trainer)
                    .is_some();
            if current {
                let mut offer = if self.p99 {
                    training::p99_offer(reply.offer.clone())
                } else {
                    reply.offer.clone()
                };
                // The `EQMac` program lists the languages the player already
                // speaks, each to the guildmaster's byte for it (TAKP and
                // Quarm send 201 for every one), and gates the practice
                // itself (6.597); without the installed table, none.
                let eqmac_caps = self.eqmac.then(|| {
                    (0..training::LANGUAGES)
                        .map(|language| {
                            let speaks = world.player.as_ref().is_some_and(|player| {
                                TrainingSubject::Language(language)
                                    .value(player)
                                    .is_some_and(|value| value > 0)
                            });
                            if speaks && world.language_levels().is_some() {
                                u32::from(reply.language_flags[usize::from(language)])
                            } else {
                                0
                            }
                        })
                        .collect()
                });
                offer.language_caps = (0..training::LANGUAGES)
                    .map(|language| {
                        if !self.eqmac
                            && reply.language_flags[usize::from(language)] != 0
                            && world.player.as_ref().is_some_and(|player| {
                                training::titanium_language_trainable(
                                    language,
                                    player.race,
                                    player.class,
                                    player.level,
                                )
                            })
                        {
                            training::LANGUAGE_CAP
                        } else {
                            0
                        }
                    })
                    .collect();
                if let Some(caps) = eqmac_caps {
                    offer.language_caps = caps;
                }
                *message = Message::Event(WorldEvent::Training(TrainingUpdate::Offered(offer)));
            }
            return;
        }
        if self.p99 {
            return;
        }
        let Message::Event(WorldEvent::Skill { skill_id, value }) = message else {
            return;
        };
        let Some(practice) = self.practices.answered(|practice| {
            practice.skill == *skill_id
                && (practice.skill < training::SKILLS || *value == practice.from.saturating_add(1))
        }) else {
            return;
        };
        let practice = practice.asked;
        if self.raised(practice.from, *value) {
            *message = Message::Event(WorldEvent::Training(TrainingUpdate::Trained {
                skill: practice.skill,
                value: *value,
                cost: practice.cost,
            }));
        }
    }

    fn hears(&self, message: &Message, world: &World) -> bool {
        world.ready() && matches!(message, Message::TrainingReply(_))
    }

    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if self.p99 {
            self.observe_p99(message, world, out)?;
        } else {
            let trainer = self.trainer.as_ref().map(|trainer| trainer.spawn_id);
            let invalidated = match message {
                Message::Event(WorldEvent::Despawn(id)) => trainer == Some(*id),
                Message::Event(WorldEvent::Spawns(spawns)) => {
                    spawns.iter().any(|spawn| trainer == Some(spawn.spawn_id))
                }
                Message::Event(event) => world.owns_death(event),
                Message::ZoneOffer(_)
                | Message::ZoneAnswer(_)
                | Message::Handoff(_)
                | Message::LoggedOut => true,
                _ => false,
            };
            if invalidated {
                self.invalidate_trainer(out)?;
            }
            // `explain` made an offer of a current one.
            if matches!(message, Message::TrainingReply(_)) {
                out.log.dropped(UNASKED_TRAINING)?;
            }
        }
        let Message::Event(event) = message else {
            return Ok(());
        };
        match event {
            WorldEvent::PracticePoints(points) => {
                self.points = Some(*points);
                Ok(())
            }
            WorldEvent::Training(TrainingUpdate::Offered(offer)) => {
                self.trainer = Some(Trainer {
                    spawn_id: offer.trainer,
                    offer: Some(offer.clone()),
                });
                Ok(())
            }
            WorldEvent::Training(TrainingUpdate::Trained { .. }) => {
                self.points = self.points.map(|points| points.saturating_sub(1));
                self.tell_points(out)
            }
            WorldEvent::Level {
                current, previous, ..
            } if !self.p99 && *current > self.highest_level => {
                let gained = u32::from(*current - self.highest_level);
                self.highest_level = *current;
                self.points = if self.eqmac {
                    eqmac_level_points(self.points, *current, *previous)
                } else {
                    self.points
                        .map(|points| points.saturating_add(gained * POINTS_PER_LEVEL))
                };
                self.tell_points(out)
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests;
