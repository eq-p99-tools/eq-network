//! What the player asks of the journal: to take an offered task, decline
//! an offer, cancel an entry, a finished task's steps, and `/tasktimers`
//! (checklist 6.555). Every stock `EQEmu` session offers them, and each is
//! checked here first.
//!
//! Each guard answers a fault in stock `EQEmu`'s handlers
//! (`zone/client_packet.cpp`, `zone/task_client_state.cpp`):
//!
//! - `ClientTaskState::CanAcceptNewTask` does
//!   `entity_list.GetID(giver)->CastToNPC()` and looks for null only after
//!   it. In a normal build the cast passes null on and the server drops the
//!   acceptance; one built with `_EQDEBUG` reads through it and crashes
//!   (`zone/entity.cpp`, read from source).
//!   The session sends one only for a task in the current offer, heard in
//!   this admission, while the giver is an NPC spawn it still holds, or the
//!   player's own character: `Client::TaskSelector` and a player's or an
//!   item's quest offer tasks in the player's own name. An NPC that leaves
//!   between this check and the server's read can't be guarded here, as it
//!   can't in Titanium.
//! - `ClientTaskState::RemoveTask` doesn't check that the slot holds a task:
//!   for a quest it empties `m_active_quests[slot]` and lowers the count of
//!   active quests, so a slot past 18 writes past the array and a second
//!   cancel lowers the count again. The session checks the slot itself,
//!   needs an entry there, and sends one cancel for a slot until the
//!   server's removal or the zone's end.
//! - The packet names a slot alone, and the server cancels whatever task is
//!   there. The session sends one only while the slot still holds the entry
//!   the host asked about, by its generation, so a request queued before the
//!   slot changed hands can't cost the player another task's progress.
//!
//! A host may take or cancel a task from a click, a social, a hotbutton or
//! a script, since a script may do whatever the player can; the checks
//! above hold whatever sends it.
//! A decline goes out once for the offer it names, as Titanium's does,
//! whether or not the giver is still there: `EQEmu` reads no giver with task
//! zero.
//! A history request and `/tasktimers` are paced by this library's own
//! floor (inferred); `EQEmu` rate-limits `/tasktimers` itself.

use super::super::{
    feature::{Handled, Out, Refused, World},
    ClientCommand,
};
use super::Entry;
use eq_network_game::tasks::TaskCommand;
use eq_network_game::{
    request::Request,
    tasks::{offers::TaskOffers, CompletedList, TaskSlot},
    world::SpawnKind,
};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

/// The least time between two history requests, and between two
/// `/tasktimers`: this library's floor (inferred, 6.555).
pub(super) const PACE: Duration = Duration::from_secs(1);

/// The player's requests and what they wait on.
#[derive(Debug, Default)]
pub(super) struct Requests {
    /// The last offer heard in this admission, until it is answered.
    pub(super) offer: Option<(u64, TaskOffers)>,
    /// The slots a cancel was sent for, until the server's removal.
    pub(super) cancelling: HashSet<TaskSlot>,
    history_sent: Option<Instant>,
    timers_sent: Option<Instant>,
}

/// Whether `sent` was less than [`PACE`] before `now`.
fn too_soon(sent: Option<Instant>, now: Instant) -> bool {
    sent.is_some_and(|sent| now.saturating_duration_since(sent) < PACE)
}

impl Requests {
    pub(super) const fn owns(command: &ClientCommand) -> bool {
        matches!(command, ClientCommand::Task(_))
    }

    pub(super) fn handle(
        &mut self,
        command: &ClientCommand,
        entries: &HashMap<TaskSlot, Entry>,
        completed: Option<&CompletedList>,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        let now = out.now;
        let ClientCommand::Task(stamped) = command else {
            return Ok(());
        };
        match stamped.command {
            TaskCommand::Accept {
                generation,
                task_id,
            } => self.answer(generation, Some(task_id), entries, world, out),
            TaskCommand::DeclineAll { generation } => {
                self.answer(generation, None, entries, world, out)
            }
            TaskCommand::Cancel { generation, at } => {
                if at.slot >= at.kind.slots() {
                    return Err(Refused::because("That journal slot doesn't exist.").into());
                }
                let Some(entry) = entries.get(&at) else {
                    return Err(Refused::because("That journal slot is empty.").into());
                };
                if entry.generation != generation {
                    return Err(
                        Refused::because("That journal slot holds another task now.").into(),
                    );
                }
                if self.cancelling.contains(&at) {
                    return Err(Refused::because("That task is already being cancelled.").into());
                }
                out.request(&Request::CancelTask(at))?;
                self.cancelling.insert(at);
                Ok(())
            }
            TaskCommand::AskHistory { index, .. } => {
                // EQEmu's ClientTaskState::SendTaskHistory indexes the original
                // completion window, even when the list skipped definitions.
                // We cannot tell which row would be returned for this index.
                if completed.is_some_and(|list| list.rows.len() != list.count) {
                    return Err(Refused::because(
                        "This task list is incomplete, so its history indices are unknown.",
                    )
                    .into());
                }
                let listed = completed.map_or(0, |list| list.rows.len());
                if usize::try_from(index).map_or(true, |index| index >= listed) {
                    return Err(Refused::because("No finished task is listed there.").into());
                }
                if too_soon(self.history_sent, now) {
                    return Err(Refused::because("You just asked for a task's history.").into());
                }
                out.request(&Request::TaskHistory(index))?;
                self.history_sent = Some(now);
                Ok(())
            }
            TaskCommand::ListTimers => {
                if too_soon(self.timers_sent, now) {
                    return Err(Refused::because("You just asked for your task timers.").into());
                }
                out.request(&Request::TaskTimers)?;
                self.timers_sent = Some(now);
                Ok(())
            }
        }
    }

    fn answer(
        &mut self,
        generation: u64,
        task_id: Option<u32>,
        entries: &HashMap<TaskSlot, Entry>,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        let Some((current, offer)) = &self.offer else {
            return Err(Refused::because("No task is offered.").into());
        };
        if *current != generation {
            return Err(Refused::because("That offer has been replaced.").into());
        }
        let Some(task_id) = task_id else {
            let packet = out.encode(&Request::DeclineTasks {
                kind: offer.kind,
                giver: offer.giver,
            })?;
            self.offer = None;
            return Ok(out.send(&packet)?);
        };
        if task_id == 0 || !offer.tasks.iter().any(|task| task.task_id == task_id) {
            return Err(Refused::because("That task isn't offered.").into());
        }
        if entries
            .values()
            .any(|entry| entry.description.task_id == task_id)
        {
            return Err(Refused::because("You already have that task.").into());
        }
        let giver = u16::try_from(offer.giver)
            .ok()
            .filter(|giver| *giver != 0)
            .filter(|giver| {
                *world.own_spawn == Some(*giver)
                    || world
                        .spawns
                        .get(*giver)
                        .is_some_and(|spawn| spawn.kind == SpawnKind::Npc)
            });
        let Some(giver) = giver else {
            self.offer = None;
            return Err(
                Refused::because("The one who offered that task is no longer here.").into(),
            );
        };
        let packet = out.encode(&Request::AcceptTask {
            kind: offer.kind,
            task_id,
            giver,
        })?;
        // EQEmu clears its offers on any acceptance, taken or not.
        self.offer = None;
        Ok(out.send(&packet)?)
    }
}

#[cfg(test)]
mod tests;
