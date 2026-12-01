//! The Titanium program's event saves: `OP_Save` (0x736b), which 0x4a1350
//! sends on certain events with the event's reason at +4 (reads R49-22g and
//! R49-22h, checklist 6.615). The program has no timed save: its 300-tick
//! test compares a byte with 300, so it never passes (R49-22g), and the
//! recordings show none.
//!
//! Every event save writes the player's place first (`write_position` 1),
//! so it carries where the player is at that moment (R49-22h §4), not the
//! last place reported. It goes from the same encoder as the zone save
//! ([`zoning::titanium_event_save`]).
//!
//! The events this session saves on (slice 1): `/roleplay` (0xa) and
//! `/anonymous` (0xb), after their appearance update; the player closing a
//! merchant's window (0x14, which window the program's site is, is
//! inferred); and the server's `OP_LootComplete` or `OP_EndLootRequest`
//! (0x15). Slice 2 adds a bind spell landing on the player (0x0e,
//! [`bind_landing`]). The program's other sites wait on their reads (the
//! plan's table).
//!
//! 0x4a1350 sends nothing when ([`withheld`]):
//! - there is no own spawn, or it is not a player's (type 0): the player is
//!   dead, and their spawn a corpse;
//! - a merchant or trade is pending ([0x9248d4] or [0x9248d0]): the save is
//!   deferred to a timer that never fires, so it is dropped.
//!
//! Its other gates are unread here and not modelled: [0x905ca4] being 1,
//! [0x923798] or [0x923884] set, character +0x104 at 4 or more, profile
//! +0x11b0 under 1, the game state not 5, or [0x923788], [0x923d24],
//! [0x9917e4] or `0x4f288c()` being 0.
//!
//! Which server types take it is [`Gates::taken`]: stock `EQEmu` saves the
//! character on any `OP_Save` and reads nothing in the body.
use super::{
    feature::{Out, World},
    ClientEvent,
};
use anyhow::Result;
use eq_network_game::{binding::BindAnswer, stamp::Admitted};
use eq_network_game::{
    binding::{self, Landing},
    buffs::SpellEffect,
    request::Request,
    world::WorldEvent,
    zoning,
};

/// What the event saves read beyond the world.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Gates {
    /// Whether the server type takes the program's event saves.
    pub(super) taken: bool,
    /// Whether a merchant's window is open, which only the inventory
    /// feature changes: the program defers an event save then (0x4a1350,
    /// [0x9248d4]; which window the flag is, is inferred).
    pub(super) merchant_open: bool,
}

/// Why an event save was not sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Withheld {
    /// The server type doesn't take event saves here.
    NotTaken,
    /// The player has no own spawn or place yet.
    NoSpawn,
    /// The player is dead: their spawn is a corpse.
    Dead,
    /// A merchant's window or a trade is open.
    Pending,
}

/// Why the program would send no event save now, if it wouldn't.
pub(super) fn withheld(world: &World) -> Option<Withheld> {
    if !world.saves.taken {
        Some(Withheld::NotTaken)
    } else if world.own_spawn.is_none() || world.body.position().is_none() {
        Some(Withheld::NoSpawn)
    } else if world.lifecycle.is_dead() {
        Some(Withheld::Dead)
    } else if world.saves.merchant_open || world.exchange.is_some() {
        Some(Withheld::Pending)
    } else {
        None
    }
}

/// Sends the event save for `reason` ([`zoning::save_reason`]) where the
/// program would, from where the player is now.
pub(super) fn event(world: &World, reason: u8, out: &mut Out<'_, '_>) -> Result<()> {
    if let Some(why) = withheld(world) {
        if why == Withheld::NotTaken {
            return Ok(());
        }
        return out
            .log
            .diagnostic(format!("Event save 0x{reason:02x} not sent: {why:?}"));
    }
    let save = zoning::Save {
        position: world.body.position(),
        // The profile's boat name, as every save carries it. Aboard, which
        // frame the program's spawn place is in is unread.
        vehicle: world.vehicle.clone(),
    };
    out.request_or_end(&Request::EventSave { save, reason })
}

/// What the Titanium program does as a spell takes hold on the player, when
/// the host's catalog says the spell binds (SPA 25; reads R49-22i, R49-22j):
/// [`binding::titanium_landing`] decides, then the save goes out where it
/// says so and the server type takes it, or the host hears the refusal line.
/// A landing on another spawn does nothing: the program writes only its own
/// character's bind (read R49-22i).
///
/// The bind table the program writes changes nothing on the wire; the
/// server keeps the bind and sends it (6.615 B3). The server's
/// `OP_LogServer` words, which the "zone permits" term reads, reach the
/// world session but not the zone's; they are taken as 0, stock `EQEmu`'s
/// value (`enable_FV` and `enable_pvp` both 0), until they are carried
/// here. The program's "local character" test (`local_378`) is unread and
/// taken as true.
pub(super) fn bind_landing(
    world: &World,
    effect: &SpellEffect,
    out: &mut Out<'_, '_>,
) -> Result<()> {
    if world.own_spawn != Some(effect.target_id)
        || !effect.took_hold()
        || !world.sight.binds(effect.spell_id)
    {
        return Ok(());
    }
    let Some(position) = world.body.position() else {
        return Ok(());
    };
    let caster_gm = world
        .spawns
        .get(effect.caster_id)
        .is_some_and(|caster| caster.appearance.titanium_gm.is_some_and(|flag| flag != 0));
    let bind = binding::Bind {
        zone: world.zone.0,
        position,
        self_cast: effect.caster_id == effect.target_id,
        caster_gm,
        time_type: *world.time_type,
        server_permits: false,
    };
    match binding::titanium_landing(&bind) {
        Landing::Saves => event(world, zoning::save_reason::BIND_LANDED, out),
        Landing::Binds => Ok(()),
        Landing::Refused(string_id) => {
            out.log
                .send(ClientEvent::World(WorldEvent::BindAnswer(Admitted {
                    session_id: world.session_id(),
                    event: BindAnswer::Refused { string_id },
                })))
        }
    }
}

#[cfg(test)]
mod tests;
