//! Own-player received slots and explicit beneficial-buff cancellation.
use super::{
    feature::{Feature, Handled, Out, Refused, World},
    ClientCommand, ClientEvent,
};
use anyhow::Result;
use eq_network_game::{
    buffs::{
        cancel::{self, Progress, Request},
        Applies, Buff, BuffCommand, BuffUpdate,
    },
    command::EncodedCommand,
    message::Message,
    stamp::Stamped,
    world::WorldEvent,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

/// A local observation interval, never a resend or a server acknowledgement.
const WAIT: Duration = Duration::from_secs(5);

type FadeEvidence = (Option<(u32, u32)>, Option<u32>);

#[derive(Default)]
pub(super) struct Buffs {
    slots: Option<BTreeMap<u32, Buff>>,
    /// Conflicting fade-slot evidence must not authorize a cancellation of
    /// an unrelated local occupant. A later explicit record resolves it.
    uncertain: BTreeSet<u32>,
    revision: u64,
    /// The cancellation waited on, with its admission and when it was sent.
    pending: Option<(u64, Request, Instant)>,
    p99: bool,
    /// TAKP's and Quarm's 20-byte `OP_Buff` (6.604 E3).
    eqmac: bool,
}

impl Buffs {
    /// Uses the two Titanium packets for one ordinary P99 cancel action.
    pub(super) fn project1999() -> Self {
        Self {
            p99: true,
            ..Self::default()
        }
    }

    /// TAKP and Quarm, from their own `Handle_OP_Buff` (6.604 E3,
    /// source-derived, not yet live). The same beneficial-only check holds
    /// there: TAKP would fade any spell named.
    pub(super) fn eqmac() -> Self {
        Self {
            eqmac: true,
            ..Self::default()
        }
    }

    /// Revalidates the exact received slot and encodes the entire transaction
    /// before submitting either packet.
    fn cancellation_packets(
        &self,
        request: &Request,
        world: &World,
    ) -> Result<(EncodedCommand, Option<EncodedCommand>), Refused> {
        Refused::unless(
            self.pending.is_none(),
            "Wait for the buff cancellation observation",
        )?;
        Refused::unless(
            !self.uncertain.contains(&request.slot),
            "The selected buff slot is uncertain",
        )?;
        request
            .check(self.revision, self.slots.as_ref())
            .map_err(Refused::by_rule)?;
        let own = world
            .player
            .as_ref()
            .map(|player| player.spawn_id)
            .ok_or("The player is unavailable")?;
        if self.p99 {
            let [fade, clear] = cancel::project1999_packets(own, request.slot, request.spell_id)
                .map_err(Refused::by_rule)?;
            Ok((fade, Some(clear)))
        } else {
            let buff = request
                .record(self.slots.as_ref())
                .ok_or("The selected buff slot is unavailable")?;
            let packet = if self.eqmac {
                // The Titanium program's slot model is not the Mac one's.
                Refused::unless(
                    matches!(request.placement, cancel::Placement::Received),
                    "The selected buff slot is unavailable",
                )?;
                cancel::eqmac_packet(own, request.slot, buff).map_err(Refused::by_rule)?
            } else {
                cancel::titanium_packet(own, request.slot, buff).map_err(Refused::by_rule)?
            };
            Ok((packet, None))
        }
    }

    fn snapshot(&mut self, buffs: &[Option<Buff>]) {
        self.uncertain.clear();
        self.slots = Some(
            buffs
                .iter()
                .enumerate()
                .filter_map(|(slot, buff)| Some((u32::try_from(slot).ok()?, buff.clone()?)))
                .collect(),
        );
    }

    /// Applies received slots with the server-order correction policy for real
    /// Titanium slots, retaining native matching for unknown slots. Says which fade evidence it
    /// gives: a received slot's fade, or a fade of a spell no received slot
    /// held, which is a modelled slot's evidence.
    fn received_update(&mut self, update: &BuffUpdate) -> FadeEvidence {
        if let Some(evidence) = self.server_order_update(update) {
            return evidence;
        }
        let mut faded = None;
        let mut modelled_fade = None;
        let pending = self.pending.as_ref().map(|(_, request, _)| request.slot);
        if let Some(slots) = &mut self.slots {
            match (update.applies, &update.buff) {
                // A Titanium update by spell changes the record
                // where a received slot holds it, and adds none
                // (R20 (e)).
                (Applies::BySpell, buff) => {
                    if let Some(buff) = buff {
                        for held in slots.values_mut().filter(|held| {
                            held.spell_id == buff.spell_id && held.effect_type == update.record_type
                        }) {
                            *held = buff.clone();
                        }
                    }
                }
                // A Titanium fade removes the spell from every slot
                // of its type byte, whatever slot it names. A type-4
                // record (target types 13 and 20 on oneself) outlives a
                // type-2 fade, as in the program: a known parity item
                // (recording checklist 6.459).
                (Applies::FadeBySpell, _) => {
                    let removed: Vec<u32> = slots
                        .iter()
                        .filter(|(_, held)| {
                            held.spell_id == update.spell_id
                                && held.effect_type == update.record_type
                        })
                        .map(|(slot, _)| *slot)
                        .collect();
                    for slot in &removed {
                        slots.remove(slot);
                    }
                    if let Some(slot) = removed
                        .iter()
                        .find(|slot| Some(**slot) == pending)
                        .or(removed.first())
                    {
                        faded = Some((*slot, update.spell_id));
                    } else {
                        // No received slot held it: evidence for a
                        // modelled one.
                        modelled_fade = Some(update.spell_id);
                    }
                }
                (_, Some(buff)) => {
                    slots.insert(update.slot, buff.clone());
                    self.uncertain.remove(&update.slot);
                }
                (_, None) if update.replaces_slot() => {
                    slots.remove(&update.slot);
                    self.uncertain.remove(&update.slot);
                }
                (_, None) => {
                    if slots
                        .get(&update.slot)
                        .is_some_and(|buff| buff.spell_id == update.spell_id)
                    {
                        // Only an ordinary named fade supplies fade
                        // evidence.
                        slots.remove(&update.slot);
                        faded = Some((update.slot, update.spell_id));
                    } else {
                        modelled_fade = Some(update.spell_id);
                    }
                }
            }
        }
        (faded, modelled_fade)
    }

    fn server_order_update(&mut self, update: &BuffUpdate) -> Option<FadeEvidence> {
        if update.slot >= eq_network_game::buffs::placement::TITANIUM_PLAYER_SLOTS {
            return None;
        }
        let slots = self.slots.as_mut()?;
        match (update.applies, &update.buff) {
            (Applies::BySpell, Some(buff)) => {
                slots.retain(|_, old| old.spell_id != buff.spell_id);
                self.uncertain.retain(|slot| slots.contains_key(slot));
                slots.insert(update.slot, buff.clone());
                self.uncertain.remove(&update.slot);
                Some((None, None))
            }
            (Applies::FadeBySpell, _) if !matches!(update.spell_id, 0 | 0xffff | u32::MAX) => {
                let named = slots
                    .get(&update.slot)
                    .is_some_and(|held| held.spell_id == update.spell_id);
                slots.retain(|_, held| held.spell_id != update.spell_id);
                if slots.contains_key(&update.slot) {
                    self.uncertain.insert(update.slot);
                } else {
                    self.uncertain.remove(&update.slot);
                }
                // A mismatch is a change, not a fade of the guessed slot.
                let modelled = self
                    .pending
                    .as_ref()
                    .is_some_and(|(_, request, _)| request.slot == update.slot);
                Some((
                    named.then_some((update.slot, update.spell_id)),
                    (!named && modelled).then_some(update.spell_id),
                ))
            }
            _ => None,
        }
    }

    fn report(
        session_id: u64,
        request: &Request,
        progress: Progress,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        out.log
            .send(ClientEvent::World(WorldEvent::BuffCancellation(
                request.update(session_id, progress),
            )))
    }
}

impl Feature for Buffs {
    #[cfg(test)]
    fn kept_rules(&self) -> Vec<(&'static str, String)> {
        vec![(
            "buff_cancel",
            if self.p99 {
                "FadeThenClear"
            } else if self.eqmac {
                "MacRecord"
            } else {
                "OneRecord"
            }
            .into(),
        )]
    }

    fn capabilities(&self) -> Vec<crate::world::Capability> {
        vec![crate::world::Capability::CancellingBuffs]
    }

    fn hears(&self, message: &Message, _world: &World) -> bool {
        matches!(message, Message::Event(WorldEvent::BuffSnapshot(_)))
    }

    fn admit(&mut self, message: &Message, _world: &mut World, _now: Instant) -> Result<()> {
        if let Message::Event(WorldEvent::BuffSnapshot(buffs)) = message {
            self.snapshot(buffs);
        }
        Ok(())
    }

    fn admitted(&mut self, _world: &mut World, _out: &mut Out<'_, '_>) -> Result<()> {
        self.revision = u64::from(self.slots.is_some());
        Ok(())
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(
            command,
            ClientCommand::Buff(Stamped {
                command: BuffCommand::Cancel(_),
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
        let ClientCommand::Buff(Stamped {
            stamp,
            command: BuffCommand::Cancel(request),
        }) = command
        else {
            return Ok(());
        };
        let session_id = stamp.session_id;
        let (first, second) = self.cancellation_packets(request, world)?;
        out.send(&first)?;
        self.pending = Some((session_id, request.clone(), out.now));
        if let Err(error) = second.map_or(Ok(()), |packet| out.send(&packet)) {
            Self::report(session_id, request, Progress::PartiallySubmitted, out)?;
            return Err(error.into());
        }
        Ok(Self::report(session_id, request, Progress::Submitted, out)?)
    }

    fn tick(&mut self, now: Instant, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        // Lifecycle owners can mark death/transfer after this feature observes
        // the same event. End the wait before any later timeout report.
        if world.lifecycle.is_dead() || world.lifecycle.blocks_motion() {
            self.pending = None;
            return Ok(());
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|(_, _, since)| now.saturating_duration_since(*since) >= WAIT)
        {
            let (session_id, request, _) = self.pending.take().expect("pending request");
            Self::report(session_id, &request, Progress::Unresolved, out)?;
        }
        Ok(())
    }

    fn connection_ended(&mut self, _world: &mut World) {
        *self = Self {
            p99: self.p99,
            eqmac: self.eqmac,
            ..Self::default()
        };
    }

    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if world.lifecycle.blocks_motion()
            || matches!(
                message,
                Message::ZoneOffer(_)
                    | Message::ZoneAnswer(_)
                    | Message::Handoff(_)
                    | Message::LoggedOut
            )
            || matches!(message, Message::Event(event) if world.owns_death(event))
        {
            self.pending = None;
        }
        let Message::Event(event) = message else {
            return Ok(());
        };
        // Keep reducing received slots even during a transfer: a refused
        // transfer resumes this admission without another profile snapshot.
        let (mut faded, mut modelled_fade) = (None, None);
        match event {
            WorldEvent::BuffSnapshot(buffs) => {
                self.snapshot(buffs);
                self.revision = self.revision.wrapping_add(1);
            }
            WorldEvent::Buff(update) if world.is_player(update.entity_id) => {
                self.revision = self.revision.wrapping_add(1);
                (faded, modelled_fade) = self.received_update(update);
            }
            WorldEvent::SpellEffect(effect)
                if world.is_player(effect.target_id) && effect.took_hold() =>
            {
                // A landing carries no slot. It invalidates the old assignment,
                // even when the host cannot yet classify the spell's duration.
                if let Some(slots) = &mut self.slots {
                    slots.retain(|_, buff| buff.spell_id != u32::from(effect.spell_id));
                }
            }
            _ => (),
        }
        if let Some((_, request, _)) = &self.pending {
            let modelled = matches!(request.placement, cancel::Placement::Modelled(_));
            let progress = if faded == Some((request.slot, request.spell_id))
                || (modelled && modelled_fade == Some(request.spell_id))
            {
                Some(Progress::FadeObserved)
            } else if modelled {
                // A modelled slot has no received record to change.
                None
            } else if self
                .slots
                .as_ref()
                .and_then(|slots| slots.get(&request.slot))
                .is_none_or(|buff| buff.spell_id != request.spell_id)
            {
                Some(Progress::Changed)
            } else {
                None
            };
            if let Some(progress) = progress {
                let (session_id, request, _) = self.pending.take().expect("pending request");
                Self::report(session_id, &request, progress, out)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
