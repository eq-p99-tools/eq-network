//! The player's own stance. Titanium servers never echo it (`EQEmu`'s
//! `Mob::SetAppearance` skips the sender), so the session keeps the stance it
//! last sent or was told, reports it to the client, and stands the character up
//! before it moves, as the official client does; a server leaves a seated
//! character seated while it walks.
use std::time::Instant;
mod health;
use super::{
    feature::{Feature, Handled, Out, Owned, World},
    ClientCommand, ClientEvent, Events,
};
use anyhow::Result;
use eq_network_game::control::VitalsCommand;
use eq_network_game::{alternate_advancement::AdvancementAnswer, stamp::Admitted};
use eq_network_game::{
    combat::{Damage, DamageOutcome},
    command::Posture,
    message::Message,
    request::Request,
    world::{PostureState, WorldEvent},
};
use eq_network_game::{command::PostureCommand, stamp::Stamped};
pub(super) use health::local_damage;

/// What lets this feature, and no other, write its part of the shared world.
pub(super) struct Owner(());

/// This feature's token for [`super::feature::Owned::write`].
const OWNER: Owner = Owner(());

/// What other features ask of the player's posture. Outside this feature
/// the posture changes only through these.
impl Owned<OwnPosture, Owner> {
    /// Sits, stands or crouches the player; see [`OwnPosture::set`].
    ///
    /// # Errors
    /// Returns an error when the connection or the host's event handler fails.
    pub(super) fn set(
        &mut self,
        spawn_id: u16,
        posture: Posture,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        self.write(&OWNER).set(spawn_id, posture, out)
    }

    /// Kneel only when a standing player starts a Titanium bandage.
    pub(super) fn kneel_for_bandage(&mut self, spawn_id: u16, out: &mut Out<'_, '_>) -> Result<()> {
        out.request_or_end(&Request::BandagePosture)?;
        self.write(&OWNER)
            .sent(spawn_id, PostureState::Bandaging, out.log)
    }

    /// Notes a posture the zone's spawn records gave the player; see
    /// [`OwnPosture::observed`].
    pub(super) fn observed(&mut self, posture: PostureState) -> bool {
        self.write(&OWNER).observed(posture)
    }

    /// The player holds a Feign Death standing; see [`OwnPosture::hold_feign`].
    ///
    /// # Errors
    /// Returns an error when the host's event handler fails.
    pub(super) fn hold_feign(&mut self, log: &mut Events<'_>) -> Result<()> {
        self.write(&OWNER).hold_feign(log)
    }

    /// Lies the player down for a feign; see [`OwnPosture::lie_for_feign`].
    ///
    /// # Errors
    /// Returns an error when the connection or the host's event handler fails.
    pub(super) fn lie_for_feign(&mut self, spawn_id: u16, out: &mut Out<'_, '_>) -> Result<()> {
        self.write(&OWNER).lie_for_feign(spawn_id, out)
    }

    /// Notes that the next stand must reach the server; see
    /// [`OwnPosture::owe_stand`].
    pub(super) fn owe_stand(&mut self) {
        self.write(&OWNER).owe_stand();
    }

    /// Stands a seated or prone character up before it moves; see
    /// [`OwnPosture::stand_to_move`].
    ///
    /// # Errors
    /// Returns an error when the connection or the host's event handler fails.
    pub(super) fn stand_to_move(&mut self, spawn_id: u16, out: &mut Out<'_, '_>) -> Result<()> {
        self.write(&OWNER).stand_to_move(spawn_id, out)
    }

    /// Starts the posture over, as a zone's spawn list does on entry.
    pub(super) fn start_over(&mut self) {
        *self.write(&OWNER) = OwnPosture::default();
    }
}

/// Explicit stance commands, independent of locomotion. Camping clients can
/// sit and stand without being granted walking, falling or jumping.
pub(super) struct Stances;

impl Feature for Stances {
    fn capabilities(&self) -> Vec<crate::world::Capability> {
        vec![crate::world::Capability::Posture]
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(
            command,
            ClientCommand::Posture(Stamped {
                command: PostureCommand::Set { .. } | PostureCommand::FeignLanded { .. },
                ..
            }) | ClientCommand::Vitals(Stamped {
                command: VitalsCommand::HitPoints { .. },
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
        match *command {
            ClientCommand::Posture(Stamped {
                command:
                    PostureCommand::Set {
                        spawn_id, posture, ..
                    },
                ..
            }) => {
                if !world.is_player(spawn_id) {
                    return Ok(out
                        .log
                        .diagnostic("Rejected a posture for another spawn".into())?);
                }
                Ok(world.posture.write(&OWNER).set(spawn_id, posture, out)?)
            }
            ClientCommand::Posture(Stamped {
                command: PostureCommand::FeignLanded { spawn_id, .. },
                ..
            }) => Ok(feign_landed(spawn_id, world, out)?),
            ClientCommand::Vitals(Stamped {
                command: VitalsCommand::HitPoints { basis, .. },
                ..
            }) => Ok(health::count(basis, world, out)?),
            _ => Ok(()),
        }
    }

    fn hears(&self, message: &Message, world: &World) -> bool {
        matches!(message, Message::Event(WorldEvent::HitPoints { spawn_id, .. }) if world.is_player(*spawn_id))
    }

    fn admit(&mut self, message: &Message, world: &mut World, _now: Instant) -> Result<()> {
        health::note(message, world);
        Ok(())
    }

    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        health::note(message, world);
        match message {
            Message::Event(
                WorldEvent::Buff(_)
                | WorldEvent::SpellEffect(_)
                | WorldEvent::AdvancementAnswer(Admitted {
                    event: AdvancementAnswer::Updated { .. },
                    ..
                })
                | WorldEvent::BuffSnapshot(_)
                | WorldEvent::Inventory(_)
                | WorldEvent::Level { .. },
            ) => health::invalidate_effect_floor(message, world, out),
            Message::Event(WorldEvent::Posture { spawn_id, posture })
                if world.is_player(*spawn_id) =>
            {
                if world.posture.write(&OWNER).observed(*posture) {
                    feign_released(out.log)?;
                }
                // The program applies a server's posture for the player as
                // its own (read R19 f), so a lying report holds them still
                // as the press does.
                if *posture == PostureState::Lying && out.wire.dialect().lying().holds_still {
                    world.body.stop_voluntary();
                }
                Ok(())
            }
            Message::Event(WorldEvent::Damage(damage)) => stand_when_hit(damage, world, out),
            // Death ends any feign the server held.
            Message::Event(WorldEvent::Death(death))
                if world.own_spawn.map(u32::from) == Some(death.spawn_id) =>
            {
                if world.posture.write(&OWNER).forget_owed_stand() {
                    feign_released(out.log)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

/// A feign spell landed on the player, by the host's word: the Titanium
/// program lies them down through its posture routine, as the press does,
/// but with no feign request and no auto attack change (read R21). A
/// player who moves while feigned (6.454) stays standing and owes the
/// stand, as for the press. The Mac-era client's landing is unread, so it
/// changes nothing there (6.455).
fn feign_landed(spawn_id: u16, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
    if !world.is_player(spawn_id) {
        return out
            .log
            .diagnostic("Rejected a feign landing for another spawn".into());
    }
    if !out.wire.dialect().spell_feign_lies() {
        return Ok(());
    }
    let standing = world
        .body
        .options()
        .is_some_and(|options| options.posture.feign_standing);
    if standing {
        return world.posture.write(&OWNER).hold_feign(out.log);
    }
    world.posture.write(&OWNER).lie_for_feign(spawn_id, out)?;
    if out.wire.dialect().lying().holds_still {
        world.body.stop_voluntary();
    }
    Ok(())
}

/// Stands the player up when a hit lands while they sit or kneel to loot,
/// as the Titanium program's `OP_Damage` handler does (read R19 b, 0x4a56e3,
/// rechecked 11-10): any record of more than 0 to the player, whatever its
/// type, and never a miss. Lying and ducking stay as they are. A player who
/// chose to stay seated when hit (6.453) is left as they are. The handler's
/// early return for a source it does not know is kept; the one for a spell
/// it does not know is not, since the session has no spell table (6.455).
fn stand_when_hit(damage: &Damage, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
    let (Some(spawn_id), DamageOutcome::Hit(amount)) = (*world.own_spawn, damage.outcome) else {
        return Ok(());
    };
    let known = |id: u16| id == 0 || world.is_player(id) || world.spawns.get(id).is_some();
    if damage.target_id != spawn_id || !known(damage.source_id) {
        return Ok(());
    }
    stand_for_own_damage(amount, world, out)
}

/// Applies the shared positive-own-damage posture policy, without inventing
/// a received damage event or changing hit points. Titanium's local reporter
/// (0x41c905) calls the same handler as received damage (read R31 / 6.475).
/// The unidentified spawn+0x244 guard and mounted case remain unmodelled.
pub(super) fn stand_for_own_damage(
    amount: u32,
    world: &mut World,
    out: &mut Out<'_, '_>,
) -> Result<()> {
    let Some(spawn_id) = world.own_spawn.filter(|_| amount > 0) else {
        return Ok(());
    };
    let stays = world
        .body
        .options()
        .is_some_and(|options| options.posture.stay_seated_when_hit);
    let posture = world.posture.current();
    let keeps_camp_seat =
        posture == Some(PostureState::Sitting) && *world.camp_seat == super::camp::Seat::KeepOnHit;
    let stands = matches!(posture, Some(PostureState::Sitting | PostureState::Looting))
        && out.wire.dialect().lying().hit_stands
        && !keeps_camp_seat
        && !stays;
    if stands {
        world
            .posture
            .write(&OWNER)
            .set(spawn_id, Posture::Standing, out)?;
        if posture == Some(PostureState::Sitting)
            && world.posture.current() == Some(PostureState::Standing)
        {
            world.camp_seat.stood_on_hit();
        }
    }
    Ok(())
}

/// The player's stance in this zone admission; unknown counts as standing.
#[derive(Debug, Default)]
pub(super) struct OwnPosture {
    /// The HP-derived control hold; this owner alone changes its posture.
    health: health::Health,
    /// The last requested or server-reported stance.
    posture: Option<PostureState>,
    /// A Standing report the server still needs although the player already
    /// stands, which goes out once with the next stand: a Feign Death the
    /// player pressed standing (6.454), whose feign only a posture report
    /// ends, or a camp, whose timer only a Standing report stops.
    stand_owed: bool,
    /// The owed stand is a feign's: the player holds a Feign Death standing
    /// (6.454), reported to the host as [`WorldEvent::FeignHeld`].
    feign_held: bool,
    /// How many times the stance changed this admission, so that a wait
    /// the program cancels on any posture change can tell a stand and
    /// re-sit between two ticks from an unbroken seat.
    changes: u64,
}

/// Tells the host the feign the player held standing has ended.
fn feign_released(log: &mut Events<'_>) -> Result<()> {
    log.send(ClientEvent::World(WorldEvent::FeignHeld(false)))
}

impl OwnPosture {
    /// Reports the requested lying posture, without asserting feign success.
    /// The servers accept the stance but exclude the sender from their
    /// broadcast. Both programs' posture setters (Titanium 0x483556 from
    /// read R19 a, `EQMac` 0x50be3c from the feign-death case of its skill
    /// dispatcher 0x4bdf2f) return at once when the player already lies, so
    /// nothing is sent then.
    pub(super) fn lie_for_feign(&mut self, spawn_id: u16, out: &mut Out<'_, '_>) -> Result<()> {
        if self.posture == Some(PostureState::Lying) {
            return Ok(());
        }
        out.request_or_end(&Request::FeignDeathPosture)?;
        self.posture = Some(PostureState::Lying);
        self.changes += 1;
        self.stand_owed = false;
        if std::mem::take(&mut self.feign_held) {
            feign_released(out.log)?;
        }
        out.log.send(ClientEvent::World(WorldEvent::Posture {
            spawn_id,
            posture: PostureState::Lying,
        }))
    }

    /// The last requested or server-reported stance.
    pub(super) fn current(&self) -> Option<PostureState> {
        self.posture
    }

    /// How many times the stance changed this admission: each one this
    /// session sent, and each server report naming another stance than the
    /// one noted. A report repeating the noted stance is not counted.
    pub(super) const fn changes(&self) -> u64 {
        self.changes
    }
    /// Notes a stance the server reported for the player, which ends a feign
    /// pressed standing as any posture report does. True when that ended a
    /// feign held standing, which the caller reports.
    pub(super) fn observed(&mut self, posture: PostureState) -> bool {
        let posture = posture.reported_over(self.posture);
        if self.posture != Some(posture) {
            self.changes += 1;
        }
        self.posture = Some(posture);
        self.stand_owed = false;
        std::mem::take(&mut self.feign_held)
    }

    /// Notes that the next stand must reach the server even if the player
    /// already stands: a Feign Death pressed standing (6.454) or a camp to
    /// cancel.
    pub(super) fn owe_stand(&mut self) {
        self.stand_owed = true;
    }

    /// The player holds a Feign Death standing (6.454): the next stand is
    /// owed, and the host hears the feign is held, once.
    pub(super) fn hold_feign(&mut self, log: &mut Events<'_>) -> Result<()> {
        self.stand_owed = true;
        if std::mem::replace(&mut self.feign_held, true) {
            return Ok(());
        }
        log.send(ClientEvent::World(WorldEvent::FeignHeld(true)))
    }

    /// Whether the player holds a Feign Death standing.
    #[cfg(test)]
    pub(super) const fn feign_held(&self) -> bool {
        self.feign_held
    }

    /// Whether the next stand still goes out though the player stands.
    #[cfg(test)]
    pub(super) const fn stand_owed(&self) -> bool {
        self.stand_owed
    }

    /// Forgets an owed stand without a posture report, as death does. True
    /// when that ended a feign held standing, which the caller reports.
    pub(super) fn forget_owed_stand(&mut self) -> bool {
        self.stand_owed = false;
        std::mem::take(&mut self.feign_held)
    }

    /// Sits, stands or crouches the player: sends the stance, notes it and
    /// reports it, since the server will not. Every feature that changes the
    /// player's stance does it here.
    ///
    /// # Errors
    /// Returns an error when the connection or the host's event handler fails.
    pub(super) fn set(
        &mut self,
        spawn_id: u16,
        posture: Posture,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if self.unconscious() {
            return out
                .log
                .diagnostic("Posture is held while the player is unconscious".into());
        }
        // Titanium's posture routine changes nothing for the posture the
        // player already has (read R19), but an owed stand still goes.
        let unchanged = self.posture == Some(state(posture))
            && !(posture == Posture::Standing && self.stand_owed);
        if unchanged && out.wire.dialect().skips_unchanged_posture() {
            return Ok(());
        }
        out.request_or_end(&Request::Posture(posture))?;
        self.sent(spawn_id, state(posture), out.log)
    }

    /// Notes a stance this session sent, and reports it since the server will not.
    fn sent(&mut self, spawn_id: u16, posture: PostureState, log: &mut Events<'_>) -> Result<()> {
        self.posture = Some(posture);
        self.changes += 1;
        self.stand_owed = false;
        if std::mem::take(&mut self.feign_held) {
            feign_released(log)?;
        }
        log.send(ClientEvent::World(WorldEvent::Posture {
            spawn_id,
            posture,
        }))
    }

    /// Whether the character must stand up before it can move. Where the
    /// program holds a lying player still, nothing stands them to move
    /// (read R19 c); where it moves a ducking player ducked, nothing stands
    /// them either (read R23).
    fn grounded(&self, dialect: eq_network_game::GameDialect) -> bool {
        match self.posture {
            Some(PostureState::Sitting) => true,
            Some(PostureState::Ducking) => !dialect.ducking().moves_ducked,
            Some(PostureState::Lying) => !dialect.lying().holds_still,
            _ => false,
        }
    }

    /// Stands a seated or prone character up before it moves,
    /// where the generation's program does.
    pub(super) fn stand_to_move(&mut self, spawn_id: u16, out: &mut Out<'_, '_>) -> Result<()> {
        if !self.grounded(out.wire.dialect()) {
            return Ok(());
        }
        self.set(spawn_id, Posture::Standing, out)
    }
}

/// The stance a posture request leaves the player in.
const fn state(posture: Posture) -> PostureState {
    match posture {
        Posture::Standing => PostureState::Standing,
        Posture::Sitting => PostureState::Sitting,
        Posture::Ducking => PostureState::Ducking,
    }
}

#[cfg(test)]
mod tests;
