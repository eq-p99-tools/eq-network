//! Class ability validation and received ability-slot recovery.
use super::{rejected, Casting, Source};
use crate::client::session::{
    feature::{Out, Refused, World},
    ClientCommand, ClientEvent,
};
use anyhow::Result;
use eq_network_game::knights::KnightAnswer;
use eq_network_game::{
    knights::{titanium_cast, KnightAbility, ReuseSource},
    targets::TargetState,
    world::{SpawnKind, WorldEvent},
};
use eq_network_game::{spells::CastAnswer, stamp::Admitted};
use std::time::{Duration, Instant};

/// Titanium `eqgame.exe` 0x411f3d writes the local clock plus 10,000 ms to
/// the slot-9 button timer before the send.
const RETRY_DELAY: Duration = Duration::from_secs(10);

/// This library's words for the slot-9 wait, beside the program's line.
const GEM_WAITING: &str = "Wait before trying the knight ability again";

/// The program's refusal while the slot-9 timer runs (R49-29 b, colour
/// 0x10e).
const GEM_WAIT_LINE: u32 = 0x2efd;

/// The program's refusal of a special during a cast (0x4126c5, colour 0x121).
const ALREADY_CASTING_LINE: u32 = 0x309a;

/// Tells the host a special was refused, with this library's words and the
/// program's line for it, and settles the press.
fn refuse_with_line(
    command: &ClientCommand,
    (reason, line): (&str, u32),
    diagnostic: &str,
    out: &mut Out<'_, '_>,
) -> Result<()> {
    if let Some(WorldEvent::CastAnswer(Admitted {
        session_id,
        event: CastAnswer::Rejected {
            spell_id, reason, ..
        },
    })) = rejected(command, reason)
    {
        out.log
            .send(ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                session_id,
                event: CastAnswer::Rejected {
                    spell_id,
                    reason,
                    string_id: Some(line),
                },
            })))?;
    }
    super::producer::refused(command, reason, out.log)?;
    out.log.diagnostic(diagnostic.to_owned())
}

/// A knight special's two waits (read R49-29 b).
pub(super) struct Reuse {
    estimate: Duration,
    /// The server's long reuse, as the profile last gave it or as estimated
    /// at a send. Shown to the host; a gate only where the host's installed
    /// data has no recast for the special (today's hold, labelled).
    ready: Option<(Instant, ReuseSource)>,
    /// The program's slot-9 timer (actor +0x10c): 10 s from a send, and the
    /// spell's recast from the server's refresh of gem 9. Actor memory, so a
    /// new zone session starts without it.
    gem: Option<Instant>,
    /// The special last sent, for a refresh whose spell the host's data
    /// doesn't know.
    sent: Option<KnightAbility>,
}

impl Reuse {
    pub(super) const fn new(estimate: Duration) -> Self {
        Self {
            estimate,
            ready: None,
            gem: None,
            sent: None,
        }
    }

    /// The estimate, for the rule table.
    #[cfg(test)]
    pub(super) const fn estimate(&self) -> Duration {
        self.estimate
    }

    /// Record remaining server reuse at receipt so admission delay cannot
    /// extend the timer.
    pub(super) fn received(&mut self, remaining: Duration, now: Instant) {
        if let Some(ready) = now.checked_add(remaining) {
            self.ready = Some((ready, ReuseSource::Profile));
        }
    }

    /// The server's `OP_MemorizeSpell` kind 3 for gem 9 (0x458ed8): the
    /// timer runs the spell's recast from now. The program takes 1 s off
    /// for each point of the player's effect 0x127, which isn't totalled
    /// here, so the wait is never shorter than the program's (inferred,
    /// 6.626). A spell the host's data doesn't know takes the sent
    /// special's recast; with neither, the timer stays as it was.
    pub(super) fn refreshed(
        &mut self,
        spell_id: u32,
        recast: impl Fn(u32) -> Option<Duration>,
        now: Instant,
    ) {
        let recast = recast(spell_id).or_else(|| recast(self.sent?.spell()));
        if let Some(until) = recast.and_then(|recast| now.checked_add(recast)) {
            self.gem = Some(until);
        }
    }

    fn spend(&mut self, ability: KnightAbility, now: Instant) {
        if let (Some(gem), Some(ready)) =
            (now.checked_add(RETRY_DELAY), now.checked_add(self.estimate))
        {
            self.gem = Some(gem);
            self.ready = Some((ready, ReuseSource::LocalEstimate));
        }
        self.sent = Some(ability);
    }

    /// Whether the program's slot-9 timer still runs.
    fn waiting(&self, now: Instant) -> bool {
        self.gem.is_some_and(|gem| now < gem)
    }

    /// The long hold, kept only where the host's data has no recast for
    /// the special: the press waits out the server's reuse in this
    /// library's words, as before (6.626).
    fn check(&self, now: Instant, recast_known: bool) -> Result<(), Refused> {
        Refused::unless(
            recast_known || self.ready.is_none_or(|(ready, _)| now >= ready),
            "Ability recovery time not yet met",
        )?;
        Ok(())
    }
}

/// Validate the settled target revision and current incarnation immediately
/// before sending. A Paladin may select themself. A Shadow Knight cannot use
/// Harm Touch on themself.
fn aim(ability: KnightAbility, target: TargetState, world: &World) -> Result<u16, Refused> {
    let player = world.player.as_ref().ok_or("Not in the zone yet")?;
    Refused::unless(
        KnightAbility::for_player(player.class, player.level) == Some(ability),
        "Your class does not have that ability",
    )?;
    Refused::unless(
        !world.control.stunned(),
        "Cannot use that ability while stunned",
    )?;
    Refused::unless(
        target.available && target == world.target.state(),
        "Target changed or is not ready",
    )?;
    let id = target.spawn_id.ok_or("Select a target for that first")?;
    if id == player.spawn_id {
        Refused::unless(
            ability == KnightAbility::LayOnHands,
            "Harm Touch requires another target",
        )?;
    } else if !world
        .spawns
        .visible(id)
        .is_some_and(|spawn| matches!(spawn.kind, SpawnKind::Player | SpawnKind::Npc))
    {
        return Err(Refused::because(
            "That target is no longer available for the ability",
        ));
    }
    Ok(id)
}

impl Casting {
    /// Publish the current estimate or observation with its provenance.
    pub(super) fn report_knight_reuse(
        &self,
        now: Instant,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let Some((ready, source)) = self.knights.as_ref().and_then(|reuse| reuse.ready) else {
            return Ok(());
        };
        out.log
            .send(ClientEvent::World(WorldEvent::KnightAnswer(Admitted {
                session_id: world.session_id(),
                event: KnightAnswer::Reuse {
                    remaining: ready.saturating_duration_since(now),
                    source,
                },
            })))
    }

    /// Send a guarded ability and use the normal cast stream for its result.
    pub(super) fn knight(
        &mut self,
        command: &ClientCommand,
        ability: KnightAbility,
        target: TargetState,
        now: Instant,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if let Some(string_id) = super::lying_refusal(world, out) {
            return refuse_with_line(
                command,
                (super::LYING, string_id),
                "Refused a knight's special: the player lies",
                out,
            );
        }
        // The program's slot-9 timer: while it runs, its line and nothing
        // sent (R49-29 b). The server still refuses a press its own long
        // reuse holds.
        if self
            .knights
            .as_ref()
            .is_some_and(|reuse| reuse.waiting(now))
        {
            return refuse_with_line(command, (GEM_WAITING, GEM_WAIT_LINE), GEM_WAITING, out);
        }
        // Then a cast in flight, which the program's cast start refuses with
        // a line of its own.
        if let Some((_, reason)) = self.guard.hold() {
            return refuse_with_line(command, (reason, ALREADY_CASTING_LINE), reason, out);
        }
        let recast_known = world.sight.recast(ability.spell()).is_some();
        let checked = self
            .knights
            .as_ref()
            .ok_or_else(|| Refused::because("Knight abilities are unavailable on this server"))
            .and_then(|reuse| reuse.check(now, recast_known))
            .and_then(|()| aim(ability, target, world))
            .and_then(|id| titanium_cast(ability, id).map_err(Refused::by_rule));
        match checked {
            Ok(packet) => {
                out.send(&packet)?;
                if let Some(reuse) = &mut self.knights {
                    reuse.spend(ability, now);
                }
                self.report_knight_reuse(now, world, out)?;
                self.submitted(
                    ability.spell(),
                    Source::Knight(ability),
                    super::producer::key(command).map(|key| key.event),
                    world,
                    out,
                )
            }
            Err(refused) => {
                let reason = refused.reason();
                if let Some(event) = rejected(command, reason) {
                    out.log.send(ClientEvent::World(event))?;
                }
                super::producer::refused(command, reason, out.log)?;
                out.log.diagnostic(reason.to_owned())
            }
        }
    }
}

#[cfg(test)]
mod tests;
