//! Eating and drinking: on the session's own when the player turns hungry or
//! thirsty, as the official client does, and by hand. Servers report no item
//! eaten, so the bite comes out of the inventory here.
//!
//! `EQEmu` answers every bite with one stamina report
//! (`Client::Handle_OP_Consume`), besides the report every 46 seconds. A
//! report sent before the server took every bite in flight counts too
//! little; eating on it would eat twice, so the session waits for the
//! report after the answers.
use super::{change, Out, World};
use anyhow::Result;
use eq_network_game::{
    food::{self, AutoEat, Meal, Nourishment, Shortage},
    inventory::{Inventory, InventorySlot, InventoryUpdate},
    request::Request,
    world::WorldEvent,
};

/// How fed and watered the player is, as the server last said, and what the
/// session may eat and drink for them.
pub(super) struct Meals {
    last: Option<Nourishment>,
    auto_eat: AutoEat,
    /// Bites sent whose answers have not come.
    bites: u32,
    /// The most food or water at which the server's own client eats or
    /// drinks by itself.
    hungry: u32,
}

/// The first food or drink the player carries that the choice takes, as the
/// official client looks for it: each general slot in turn, then what the
/// bag in it holds. Automatic meals search only the bag's real cells,
/// even when inventory moves can reach extra cells beyond its size.
fn first(inventory: &Inventory, meal: Meal, auto_eat: AutoEat) -> Option<InventorySlot> {
    let items = inventory.items();
    let is_meal = |slot: &InventorySlot| {
        items.get(slot).is_some_and(|item| {
            Meal::of_item_type(item.rules.item_type) == Some(meal) && auto_eat.takes(&item.details)
        })
    };
    (22..=29).map(InventorySlot).find_map(|slot| {
        if is_meal(&slot) {
            return Some(slot);
        }
        let bag = items.get(&slot)?.bag_slots;
        (0..bag)
            .filter_map(|index| slot.child(index))
            .find(|child| is_meal(child))
    })
}

/// Automatic meals and timed poison still wait for the item and its bag.
pub(super) fn known_slot(inventory: &Inventory, slot: InventorySlot) -> bool {
    !inventory.prediction_origins().any(|(changed, _)| {
        changed == slot || slot.parent().is_some_and(|(parent, _)| parent == changed)
    })
}

impl Meals {
    /// Meals for a player whose server's own client eats or drinks at
    /// `hungry` or less.
    pub(super) const fn new(auto_eat: AutoEat, hungry: u32) -> Self {
        Self {
            last: None,
            auto_eat,
            bites: 0,
            hungry,
        }
    }

    /// What the session may eat and drink on its own from now on.
    pub(super) const fn choose(&mut self, auto_eat: AutoEat) {
        self.auto_eat = auto_eat;
    }

    /// Latest authoritative nourishment, including admission fatigue.
    pub(super) const fn snapshot(&self) -> Option<Nourishment> {
        self.last
    }

    /// Notes how fed and watered the profile says the player is.
    pub(super) fn admit(&mut self, nourishment: Nourishment) {
        self.last = Some(nourishment);
    }

    /// Follows the server's word, eating and drinking for a hungry or thirsty
    /// player from what they carry, and telling the host when there is
    /// nothing the session may eat or drink.
    pub(super) fn nourished(
        &mut self,
        nourishment: Nourishment,
        can_consume: bool,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        self.last = Some(nourishment);
        if self.bites > 0 {
            self.bites -= 1;
            return Ok(());
        }
        if !can_consume || !world.inventory.received() || world.inventory.stale() {
            return Ok(());
        }
        let (mut food, mut water) = (None, None);
        for meal in [Meal::Food, Meal::Drink] {
            if nourishment.of(meal) > self.hungry {
                continue;
            }
            if let Some(slot) = first(&world.inventory, meal, self.auto_eat) {
                if known_slot(&world.inventory, slot) {
                    self.eat(slot, meal, false, world, out)?;
                }
                continue;
            }
            let shortage = if first(&world.inventory, meal, AutoEat::Anything).is_some() {
                Shortage::OnlyModified
            } else {
                Shortage::Nothing
            };
            match meal {
                Meal::Food => food = Some(shortage),
                Meal::Drink => water = Some(shortage),
            }
        }
        if food.is_some() || water.is_some() {
            out.log
                .send(super::ClientEvent::World(WorldEvent::NothingToEat {
                    food,
                    water,
                }))?;
        }
        Ok(())
    }

    /// Eats or drinks the item in a slot by hand, or says why not.
    pub(super) fn by_hand(
        &mut self,
        slot: InventorySlot,
        rules: super::MoveRules,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<Option<(&'static str, Option<u32>)>> {
        if !world.inventory.received() || world.inventory.stale() {
            return Ok(Some(("Wait for a current inventory snapshot", None)));
        }
        if !matches!(slot.0, 0..=31) {
            return Ok(Some(("You cannot eat or drink that", None)));
        }
        // On ordered moves that settle by silence, the player can use the
        // projected slot immediately. This leaves inventory custody unchanged.
        if !rules.settles_by_silence() && !known_slot(&world.inventory, slot) {
            return Ok(Some(("Wait for that item's moves to be confirmed", None)));
        }
        let Some((meal, name)) = world.inventory.items().get(&slot).and_then(|item| {
            Meal::of_item_type(item.rules.item_type).map(|meal| (meal, item.details.name.clone()))
        }) else {
            return Ok(Some(("You cannot eat or drink that", None)));
        };
        // Servers turn down a bite past full; the official client says so
        // first, in its own words (eqstr 12074 and 12077).
        if self.last.is_some_and(|last| last.of(meal) >= food::FULL) {
            return Ok(Some(match meal {
                Meal::Food => ("You are too full to eat more", Some(12074)),
                Meal::Drink => ("You are too full to drink more", Some(12077)),
            }));
        }
        self.eat(slot, meal, true, world, out)?;
        out.log
            .send(super::ClientEvent::World(WorldEvent::FoodAnswer(
                eq_network_game::stamp::Admitted {
                    session_id: world.session_id(),
                    event: food::FoodAnswer::ManualSubmitted { meal, name },
                },
            )))?;
        Ok(None)
    }

    /// Sends the bite and takes it from the inventory, as the server does
    /// without saying so.
    fn eat(
        &mut self,
        slot: InventorySlot,
        meal: Meal,
        by_hand: bool,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        out.request_or_end(&Request::Consume {
            slot,
            meal,
            by_hand,
        })?;
        self.bites += 1;
        change(InventoryUpdate::Deduct { slot, quantity: 1 }, world, out)
    }
}
