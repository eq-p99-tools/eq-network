//! What the player shows of the gear they wear. The Titanium client works it
//! out from the items, redraws its own character and tells the zone, which
//! passes it on: a server names a slot to others only when an item lands in
//! it, and never one an item left, nor a change in the hands (`EQEmu`'s
//! `Client::SwapItem` and `SlotConvert2`). Whether others see the helm is an
//! option of the same client.
//!
//! The program compares what a worn slot showed before and after a click
//! (program read of 0x43dd14), and its word follows the move at once
//! (recordings of it on P99). The session compares once a turn, whatever
//! made the change: a move, its refusal, a destroyed item, a bandolier set.
use super::{
    feature::{Feature, Handled, Out, World},
    ClientCommand, ClientEvent,
};
use anyhow::Result;
use eq_network_game::{
    appearance::{draws_armor, TextureSlot},
    inventory::{Dyes, HandStance, InventorySlot, WornLook},
    message::Message,
    request::Request,
    settings::SettingCommand,
    stamp::Stamped,
    world::{Capability, WorldEvent},
};
use std::{collections::BTreeMap, time::Instant};

/// The slot a helm is worn in.
const HEAD: InventorySlot = InventorySlot(2);

/// The hands, and the slots their items are worn in.
const HANDS: [(TextureSlot, InventorySlot); 2] = [
    (TextureSlot::Primary, InventorySlot(13)),
    (TextureSlot::Secondary, InventorySlot(14)),
];

/// Keeps the player's look and stance in step with what they wear, and tells
/// the zone.
pub(super) struct Gear {
    /// The dyes on the player's armor, from their profile.
    dyes: Dyes,
    /// What each worn slot's item last showed, once known.
    shown: BTreeMap<InventorySlot, WornLook>,
    /// Whether others hear of armor from the neck down.
    tells_armor: bool,
    /// The clips the zone last heard the main hand's weapon asks for; a zone
    /// starts without.
    clips: i32,
}

impl Default for Gear {
    fn default() -> Self {
        Self {
            dyes: Dyes::default(),
            shown: BTreeMap::new(),
            tells_armor: false,
            clips: HandStance::NO_CLIPS,
        }
    }
}

impl Gear {
    /// Tells how the items in the hands have the player stand, each state as
    /// it changes and then the weapon's clips (program read of 0x48083a). An
    /// original client nearby picks the player's clips by them.
    fn tell_stance(&mut self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        let (Some(stance), Some(stood)) = (
            world.inventory.titanium_stance(),
            world.player.as_ref().map(|own| own.appearance.states),
        ) else {
            return Ok(());
        };
        for states in HandStance::STATES {
            let on = stance.states.contains(states);
            if on != stood.contains(states) {
                out.request_or_end(&Request::PlayerState { states, on })?;
                world.player.stands(states, on);
            }
        }
        if stance.clips != self.clips {
            out.request_or_end(&Request::WeaponClips(stance.clips))?;
            self.clips = stance.clips;
        }
        Ok(())
    }

    /// Whether the zone hears of a change in this slot: always of the hands,
    /// of the head while the helm shows, and of the rest as the host says;
    /// but of the hands alone under an illusion that draws no armor.
    fn tells(&self, slot: TextureSlot, world: &World) -> bool {
        let Some(player) = world.player.as_ref() else {
            return false;
        };
        let race = world
            .spawns
            .get(player.spawn_id)
            .map_or(player.race, |own| own.race);
        let armor = draws_armor(race);
        match slot {
            TextureSlot::Primary | TextureSlot::Secondary => true,
            TextureSlot::Head => armor && player.appearance.show_helm,
            TextureSlot::Chest
            | TextureSlot::Arms
            | TextureSlot::Wrist
            | TextureSlot::Hands
            | TextureSlot::Legs
            | TextureSlot::Feet => armor && self.tells_armor,
        }
    }

    /// Tells how the player stands and what both hands show, as the program
    /// does when either changes, the changed ones first (recordings of it on
    /// P99).
    fn tell_hands(
        &mut self,
        changed: &[TextureSlot],
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if changed.is_empty() {
            return Ok(());
        }
        self.tell_stance(world, out)?;
        let mut hands = HANDS;
        hands.sort_by_key(|(slot, _)| !changed.contains(slot));
        for (slot, worn) in hands {
            if let Some(look) = self.shown.get(&worn).copied() {
                out.request_or_end(&Request::Wear { slot, look })?;
            }
        }
        Ok(())
    }

    /// Shows or hides the helm to others, in the program's order: the head
    /// is told while the option is on, so before turning it off and after
    /// turning it on, and only where a helm is worn (program read of
    /// 0x53e405).
    fn show_helm(&self, show: bool, world: &mut World, out: &mut Out<'_, '_>) -> Handled {
        if !show {
            self.tell_helm(WornLook::default(), world, out)?;
        }
        out.request(&Request::ShowHelm(show))?;
        world.player.shows_helm(show);
        if show {
            if let Some((_, helm)) = world.inventory.titanium_worn(HEAD, &self.dyes) {
                self.tell_helm(helm, world, out)?;
            }
        }
        Ok(())
    }

    /// Tells that the head now shows `look`, where a helm is worn.
    fn tell_helm(&self, look: WornLook, world: &World, out: &mut Out<'_, '_>) -> Handled {
        let slot = TextureSlot::Head;
        let bare = world
            .inventory
            .titanium_worn(HEAD, &self.dyes)
            .is_none_or(|(_, helm)| helm == WornLook::default());
        if bare || !self.tells(slot, world) {
            return Ok(());
        }
        out.request(&Request::Wear { slot, look })
    }
}

impl Feature for Gear {
    fn capabilities(&self) -> Vec<Capability> {
        vec![Capability::ShowingHelm, Capability::TellingGear]
    }

    fn hears(&self, message: &Message, _world: &World) -> bool {
        matches!(message, Message::Dyes(_))
    }

    fn admit(&mut self, message: &Message, _world: &mut World, _now: Instant) -> Result<()> {
        if let Message::Dyes(dyes) = message {
            self.dyes = *dyes;
        }
        Ok(())
    }

    fn observe(
        &mut self,
        message: &Message,
        _world: &mut World,
        _out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if let Message::Dyes(dyes) = message {
            self.dyes = *dyes;
        }
        Ok(())
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(
            command,
            ClientCommand::Setting(Stamped {
                command: SettingCommand::ShowHelm { .. } | SettingCommand::TellArmor { .. },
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
        let ClientCommand::Setting(Stamped { command, .. }) = command else {
            return Ok(());
        };
        match *command {
            SettingCommand::ShowHelm { show } => self.show_helm(show, world, out)?,
            SettingCommand::TellArmor { on } => self.tells_armor = on,
            SettingCommand::ServerFilters { .. }
            | SettingCommand::ListPolls { .. }
            | SettingCommand::LookForGroup { .. } => (),
        }
        Ok(())
    }

    fn tick(&mut self, _now: Instant, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        if !world.ready() || world.lifecycle.blocks_motion() {
            return Ok(());
        }
        let Some(player) = world.player.as_ref().map(|player| player.spawn_id) else {
            return Ok(());
        };
        let mut hands = Vec::new();
        let mut armed = false;
        for slot in InventorySlot::SHOWN {
            let Some((shows, look)) = world.inventory.titanium_worn(slot, &self.dyes) else {
                continue;
            };
            let Some(before) = self.shown.insert(slot, look) else {
                // The admission's own look has what the player already wore,
                // but the server starts every zone with their states clear.
                armed |= shows.held() && world.inventory.items().contains_key(&slot);
                continue;
            };
            if before == look {
                continue;
            }
            if shows.held() {
                hands.push(shows);
            } else if self.tells(shows, world) {
                out.request_or_end(&Request::Wear { slot: shows, look })?;
            }
            let change = look.on(player, shows);
            world.player.wears(&change);
            out.log
                .send(ClientEvent::World(WorldEvent::WearChange(change)))?;
        }
        if armed {
            self.tell_stance(world, out)?;
        }
        self.tell_hands(&hands, world, out)
    }
}

#[cfg(test)]
mod tests;
