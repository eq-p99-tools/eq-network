//! Project 1999 item lists. Each admission gets fresh prompts and odds.
//! A numbered check always waits for the player's own answer.
use super::{
    feature::{Feature, Handled, Out, Refused, World},
    ClientCommand, ClientEvent,
};
use anyhow::{Context, Result};
use eq_network_game::{
    item_list::{self, ItemListCommand as Command, ItemListEvent as Event, Poll},
    message::Message,
    settings::SettingCommand,
    stamp::Admitted,
    world::{Capability, WorldEvent},
};
use rand::Rng;
use std::{cell::Cell, rc::Rc};

#[derive(Default)]
pub(super) struct ItemLists {
    // Only the preference survives a zone crossing.
    preference: Option<Rc<Cell<bool>>>,
    serial: u64,
    offer: Option<u64>,
    check: Option<Check>,
    threshold: u32,
}

struct Check {
    id: u64,
    // A repeat retires the pending value, but the player can still
    // acknowledge the dialog until the next check replaces it.
    pending: Pending,
}

#[derive(Clone, Copy)]
enum Pending {
    Number(u32),
    Plain,
    Answered,
    Missed,
}

fn tell(event: Event, world: &World, out: &mut Out<'_, '_>) -> Result<()> {
    out.log
        .send(ClientEvent::World(WorldEvent::ItemList(Admitted {
            session_id: world.session_id(),
            event,
        })))
}

pub(super) fn preference(command: &ClientCommand) -> Option<bool> {
    match command {
        ClientCommand::Setting(eq_network_game::stamp::Stamped {
            command: SettingCommand::ListPolls { enabled },
            ..
        }) => Some(*enabled),
        _ => None,
    }
}

impl ItemLists {
    pub(super) fn new(preference: Option<Rc<Cell<bool>>>) -> Self {
        Self {
            preference,
            ..Self::default()
        }
    }

    // A numbered prompt is eligible only after the player has typed a match.
    // Both paths use confirm so they advance the same odds exactly once.
    fn confirm_if_ready(&mut self, world: &World, out: &mut Out<'_, '_>) -> Result<bool> {
        if !self
            .preference
            .as_ref()
            .is_some_and(|setting| setting.get())
        {
            return Ok(false);
        }
        let Some(Check {
            id,
            pending: Pending::Plain | Pending::Answered,
        }) = self.check.as_ref()
        else {
            return Ok(false);
        };
        let prompt_id = *id;
        self.confirm(prompt_id).map_err(|error| error.to_error())?;
        tell(Event::Confirmed { prompt_id }, world, out)?;
        Ok(true)
    }

    fn needs_number(&self, draw: u32) -> bool {
        draw < self.threshold
    }

    fn next_id(&mut self) -> Result<u64> {
        self.serial = self
            .serial
            .checked_add(1)
            .context("No more item list prompt IDs")?;
        Ok(self.serial)
    }

    fn presence(
        &mut self,
        draw: impl FnOnce() -> u32,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if let Some(check) = &mut self.check {
            if !matches!(check.pending, Pending::Missed) {
                // Identical even after a correct answer if the player has
                // yet to acknowledge it. No new dialog on this branch.
                out.send(&item_list::repeat())?;
                check.pending = Pending::Missed;
                return Ok(());
            }
        }
        let mut rng = rand::thread_rng();
        let prompt_id = self.next_id()?;
        let number = self
            .needs_number(draw())
            .then(|| rng.gen_range(1000..=9999));
        self.check = Some(Check {
            id: prompt_id,
            pending: number.map_or(Pending::Plain, Pending::Number),
        });
        if self.confirm_if_ready(world, out)? {
            return Ok(());
        }
        tell(Event::Check { prompt_id, number }, world, out)
    }

    fn current(&mut self, id: u64) -> Result<&mut Check, Refused> {
        self.check
            .as_mut()
            .filter(|c| c.id == id)
            .ok_or_else(|| Refused::because("This item list check has expired"))
    }

    fn answer(&mut self, id: u64, number: u32) -> Result<(), Refused> {
        let check = self.current(id)?;
        // A match resets the odds. It never completes the dialog.
        let matches = match check.pending {
            Pending::Number(code) => code == number,
            Pending::Plain | Pending::Answered => number == 1,
            Pending::Missed => false,
        };
        if matches {
            if matches!(check.pending, Pending::Number(_)) {
                check.pending = Pending::Answered;
            }
            self.threshold = 0;
        }
        Ok(())
    }

    fn confirm(&mut self, prompt_id: u64) -> Result<Event, Refused> {
        let event = match self.current(prompt_id)?.pending {
            Pending::Number(code) => {
                return Ok(Event::Check {
                    prompt_id,
                    number: Some(code),
                })
            }
            Pending::Plain | Pending::Answered => Event::Resolved { prompt_id },
            Pending::Missed => Event::Removed { prompt_id },
        };
        self.threshold = self.threshold.saturating_add(5);
        self.check = None;
        Ok(event)
    }
}

impl Feature for ItemLists {
    fn capabilities(&self) -> Vec<Capability> {
        let mut offered = vec![Capability::ItemLists];
        if self.preference.is_some() {
            offered.push(Capability::AnsweringListPolls);
        }
        offered
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(command, ClientCommand::ItemList(_))
            || (self.preference.is_some() && preference(command).is_some())
    }

    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        if let Some(enabled) = preference(command) {
            let choice = self
                .preference
                .as_ref()
                .ok_or_else(|| Refused::because("List confirmation is unavailable"))?;
            choice.set(enabled);
            if enabled {
                self.confirm_if_ready(world, out)?;
            }
            return Ok(());
        }
        let ClientCommand::ItemList(request) = command else {
            return Ok(());
        };
        match request.command {
            Command::Status => out.send(&item_list::status())?,
            Command::Join { prompt_id, accept } => {
                Refused::unless(
                    self.offer == Some(prompt_id),
                    "This item list offer has expired",
                )?;
                if accept {
                    out.send(&item_list::join())?;
                }
                self.offer = None;
                tell(Event::Resolved { prompt_id }, world, out)?;
            }
            Command::Answer { prompt_id, number } => {
                self.answer(prompt_id, number)?;
                self.confirm_if_ready(world, out)?;
            }
            Command::Confirm { prompt_id } => tell(self.confirm(prompt_id)?, world, out)?,
        }
        Ok(())
    }

    fn hears(&self, message: &Message, world: &World) -> bool {
        world.ready() && matches!(message, Message::ItemList(_))
    }

    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let Message::ItemList(notice) = message else {
            return Ok(());
        };
        if world.lifecycle.blocks_motion() || out.sink.termination().is_some() {
            return out.log.dropped("the item list notice arrived outside play");
        }
        match *notice {
            Poll::Population { players } => {
                let prompt_id = self.next_id()?;
                self.offer = Some(prompt_id);
                tell(Event::Population { prompt_id, players }, world, out)
            }
            Poll::Presence => self.presence(|| rand::thread_rng().gen_range(0..=100), world, out),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_matched_input_resets_the_threshold_and_only_a_finished_callback_increases_it() {
        let mut list = ItemLists::default();
        assert!(!list.needs_number(0));
        list.check = Some(Check {
            id: 1,
            pending: Pending::Plain,
        });
        assert_eq!(list.confirm(1).unwrap(), Event::Resolved { prompt_id: 1 });
        assert!(list.needs_number(4));
        assert!(!list.needs_number(5));
        list.check = Some(Check {
            id: 2,
            pending: Pending::Number(1234),
        });
        list.answer(2, 4321).unwrap();
        assert_eq!(
            list.confirm(2).unwrap(),
            Event::Check {
                prompt_id: 2,
                number: Some(1234)
            }
        );
        assert_eq!(list.threshold, 5);
        list.answer(2, 1234).unwrap();
        assert_eq!(list.threshold, 0);
        assert_eq!(list.confirm(2).unwrap(), Event::Resolved { prompt_id: 2 });
        assert_eq!(list.threshold, 5);
        list.check = Some(Check {
            id: 3,
            pending: Pending::Missed,
        });
        list.answer(3, 0).unwrap();
        assert_eq!(list.confirm(3).unwrap(), Event::Removed { prompt_id: 3 });
        assert_eq!(list.threshold, 10);
        list.check = Some(Check {
            id: 4,
            pending: Pending::Plain,
        });
        list.answer(4, 1).unwrap();
        assert_eq!(list.threshold, 0);
        assert_eq!(list.confirm(4).unwrap(), Event::Resolved { prompt_id: 4 });
        assert_eq!(list.threshold, 5);
    }
    fn check_at_draw(list: &mut ItemLists, draw: u32) -> Event {
        use crate::client::session::feature::testing;
        let world = World::new(7);
        let result = testing::run(|out| list.presence(|| draw, &world, out).unwrap());
        assert_eq!(result.sent, []);
        let [ClientEvent::World(WorldEvent::ItemList(Admitted {
            session_id: 7,
            event,
        }))] = result.events.as_slice()
        else {
            panic!("expected one dialog event, got {:?}", result.events)
        };
        event.clone()
    }

    #[test]
    fn two_plain_checks_on_the_option_use_the_callback_and_a_number_still_needs_the_player() {
        let mut list = ItemLists::new(Some(Rc::new(Cell::new(true))));
        assert_eq!(
            check_at_draw(&mut list, 0),
            Event::Confirmed { prompt_id: 1 }
        );
        assert_eq!(list.threshold, 5);
        assert_eq!(
            check_at_draw(&mut list, 5),
            Event::Confirmed { prompt_id: 2 }
        );
        assert_eq!(list.threshold, 10);
        let Event::Check {
            prompt_id,
            number: Some(number),
        } = check_at_draw(&mut list, 9)
        else {
            panic!("number expected")
        };
        assert_eq!(prompt_id, 3);
        list.answer(prompt_id, number).unwrap();
        assert_eq!(list.threshold, 0);
        assert_eq!(
            list.confirm(prompt_id).unwrap(),
            Event::Resolved { prompt_id }
        );
        assert_eq!(
            check_at_draw(&mut list, 100),
            Event::Confirmed { prompt_id: 4 }
        );
    }

    #[test]
    fn only_a_repeat_sends_the_fixed_action_even_with_the_option() {
        use crate::client::session::feature::testing;
        let mut list = ItemLists::new(Some(Rc::new(Cell::new(true))));
        assert_eq!(
            check_at_draw(&mut list, 0),
            Event::Confirmed { prompt_id: 1 }
        );
        assert!(matches!(
            check_at_draw(&mut list, 0),
            Event::Check {
                prompt_id: 2,
                number: Some(_)
            }
        ));
        let world = World::new(7);
        let repeat = testing::run(|out| {
            list.presence(|| panic!("a repeat needs no draw"), &world, out)
                .unwrap();
        });
        assert_eq!(repeat.events.len(), 0);
        assert_eq!(repeat.sent, [item_list::repeat()]);
        assert_eq!(
            check_at_draw(&mut list, 100),
            Event::Confirmed { prompt_id: 3 }
        );
        assert!(list.confirm(2).is_err());
        assert_eq!(list.threshold, 10);
    }
}
