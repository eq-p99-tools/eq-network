//! Project 1999's spellbook reports. The host owns the button. Only a
//! successful send changes what the session remembers across a zone line.
use super::{
    Admitted, ClientEvent, Handled, Out, PostureState, Refused, Result, SpellbookAnswer, Stamp,
    World, WorldEvent,
};
use std::{cell::Cell, rc::Rc, time::Instant};

pub(super) struct Meditation {
    reported: Rc<Cell<bool>>,
    latest: Option<Instant>,
    seat: u64,
}

impl Meditation {
    pub(super) fn new(reported: Rc<Cell<bool>>) -> Self {
        Self {
            reported,
            latest: None,
            seat: 0,
        }
    }

    fn report(
        &mut self,
        enabled: bool,
        request_id: Option<u64>,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if self.reported.get() == enabled {
            return Ok(());
        }
        out.send(&eq_network_game::spells::titanium_meditation(enabled))?;
        self.reported.set(enabled);
        self.seat = world.posture.changes();
        out.log
            .send(ClientEvent::World(WorldEvent::SpellbookAnswer(Admitted {
                session_id: world.session_id(),
                event: SpellbookAnswer::MeditationReported {
                    request_id,
                    enabled,
                },
            })))
    }

    pub(super) fn button(
        &mut self,
        stamp: Stamp,
        request_id: u64,
        enabled: bool,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        Refused::unless(
            self.latest.is_none_or(|last| stamp.created >= last) && stamp.created <= out.now,
            "This meditation request is out of order",
        )?;
        Refused::unless(
            !enabled || world.posture.current() == Some(PostureState::Sitting),
            "You must be sitting to meditate.",
        )?;
        // The player may already have stood and sat again in this batch.
        // End the earlier seat's report before handling the new press.
        if enabled {
            self.tick(world, out)?;
        }
        self.report(enabled, Some(request_id), world, out)?;
        // Even a repeated press supersedes older input. Equal timestamps
        // follow the command queue's order.
        self.latest = Some(stamp.created);
        Ok(())
    }

    pub(super) fn close(
        &mut self,
        created: Instant,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if self.latest.is_none_or(|last| created >= last) && created <= out.now {
            self.latest = Some(created);
            self.stop(world, out)?;
        }
        Ok(())
    }

    pub(super) fn tick(&mut self, world: &World, out: &mut Out<'_, '_>) -> Result<()> {
        // A stand and sit within one command batch still broke the seat.
        if self.reported.get()
            && (world.lifecycle.is_dead() || world.posture.changes() != self.seat)
        {
            self.stop(world, out)?;
        }
        Ok(())
    }

    /// During a zone change the report belongs to the next admission.
    /// Never send on a lost link, or when a player could not be admitted.
    pub(super) fn stop(&mut self, world: &World, out: &mut Out<'_, '_>) -> Result<()> {
        if world.ready()
            && world.lifecycle.pending().is_none()
            && !world.lifecycle.departing()
            && out.sink.termination().is_none()
        {
            self.report(false, None, world, out)?;
        }
        Ok(())
    }
}
