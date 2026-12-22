//! What the `RoF2` client's zone packets say, as stock `EQEmu` sends them.

use super::{action, unreadable, Message, Part};
use crate::world::WorldEvent;

/// The numbers [`read`] reads, for the session's coverage table.
pub const READS: [u16; 67] = [
    crate::rof2_player::SPAWN_OPCODE,
    crate::rof2_player::POSITION_OPCODE,
    crate::rof2_player::DESPAWN_OPCODE,
    crate::rof2_looks::APPEARANCE_OPCODE,
    crate::rof2_looks::SIZE_OPCODE,
    crate::rof2_looks::HIT_POINTS_OPCODE,
    crate::rof2_looks::HEALTH_OPCODE,
    crate::rof2_looks::WEAR_CHANGE_OPCODE,
    crate::rof2_looks::ANIMATION_OPCODE,
    crate::rof2_looks::STATES_ADDED_OPCODE,
    crate::rof2_looks::STATES_REMOVED_OPCODE,
    crate::rof2_news::DEATH_OPCODE,
    crate::rof2_news::LEVEL_OPCODE,
    crate::rof2_news::EXPERIENCE_OPCODE,
    crate::rof2_news::STAMINA_OPCODE,
    crate::rof2_news::MONEY_OPCODE,
    crate::rof2_news::TIME_OPCODE,
    crate::rof2_news::MANA_OPCODE,
    crate::rof2_news::DAMAGE_OPCODE,
    crate::rof2_news::CONSIDER_OPCODE,
    crate::rof2_news::SKILL_OPCODE,
    crate::rof2_casting::BEGIN_CAST_OPCODE,
    crate::rof2_casting::ACTION_OPCODE,
    crate::rof2_casting::INTERRUPT_OPCODE,
    crate::rof2_casting::STUN_OPCODE,
    crate::rof2_casting::ILLUSION_OPCODE,
    crate::rof2_casting::FACE_OPCODE,
    crate::rof2_buffs::UPDATE_OPCODE,
    crate::rof2_buffs::ICONS_OPCODE,
    crate::rof2_buffs::TARGET_ICONS_OPCODE,
    crate::rof2_buffs::PET_OPCODE,
    crate::rof2_spellbook::MEMORIZE_OPCODE,
    crate::rof2_spellbook::SWAP_OPCODE,
    crate::rof2_spellbook::DELETE_OPCODE,
    crate::rof2_pools::MANA_OPCODE,
    crate::rof2_pools::ENDURANCE_OPCODE,
    crate::rof2_pools::MANA_PERCENT_OPCODE,
    crate::rof2_pools::ENDURANCE_PERCENT_OPCODE,
    crate::rof2_world::SPAWN_DOOR_OPCODE,
    crate::rof2_world::MOVE_DOOR_OPCODE,
    crate::rof2_world::GROUND_SPAWN_OPCODE,
    crate::rof2_world::CLICK_OBJECT_OPCODE,
    crate::rof2_world::WEATHER_OPCODE,
    crate::rof2_socials::ROLL_OPCODE,
    crate::rof2_socials::ASSIST_OPCODE,
    crate::rof2_socials::YELL_OPCODE,
    crate::rof2_socials::LEVEL_APPEARANCE_OPCODE,
    crate::rof2_socials::CAMERA_EFFECT_OPCODE,
    crate::rof2_socials::PLAY_MP3_OPCODE,
    crate::rof2_socials::SPELL_EFFECT_OPCODE,
    crate::rof2_answers::TARGET_OPCODE,
    crate::rof2_answers::TARGET_OF_TARGET_OPCODE,
    crate::rof2_answers::CHARM_OPCODE,
    crate::rof2_answers::CASH_REWARD_OPCODE,
    crate::rof2_answers::LINKED_REUSE_OPCODE,
    crate::rof2_answers::BEGGING_OPCODE,
    crate::rof2_answers::PICK_POCKET_OPCODE,
    crate::rof2_answers::BIND_WOUND_OPCODE,
    crate::rof2_notices::SOUND_OPCODE,
    crate::rof2_notices::RENAME_OPCODE,
    crate::rof2_notices::NEW_TITLES_OPCODE,
    crate::rof2_notices::BANKER_CHANGE_OPCODE,
    crate::rof2_loot_titles::MONEY_OPCODE,
    crate::rof2_loot_titles::LOOT_COMPLETE_OPCODE,
    crate::rof2_loot_titles::SURNAME_OPCODE,
    crate::rof2_loot_titles::TITLE_LIST_OPCODE,
    crate::rof2_loot_titles::TITLE_OPCODE,
];

/// What one `RoF2` zone packet says. Only its spawn records (6.510), its
/// spawns' movement and removal (6.514), how they look and how hurt they
/// are (6.518), the player's own news and the combat records (6.519), and
/// casting, stuns and illusions (6.522), buffs (6.527), the spell book and
/// gems (6.532), the mana and endurance pools (6.538), doors, ground objects
/// and the weather (6.539), rolls, assists, yells and effects (6.541), and
/// targets, charms, rewards, reuse and skill answers (6.544), and quest
/// rewards, renames, new titles and the banker's change (6.549), and corpse
/// money and the loot close, the surname answer and titles (6.552) are read
/// yet; a body a reader refuses is unreadable, told by its opcode and length
/// only.
#[must_use]
pub fn read(opcode: u16, body: &[u8]) -> Vec<Message> {
    match opcode {
        crate::rof2_player::SPAWN_OPCODE => vec![crate::rof2_player::spawn(body).map_or_else(
            |error| unreadable(Part::World, &error),
            |spawn| Message::Event(WorldEvent::Spawns(vec![spawn])),
        )],
        crate::rof2_player::POSITION_OPCODE => vec![crate::rof2_player::position(body)
            .map_or_else(|error| unreadable(Part::World, &error), Message::Event)],
        crate::rof2_player::DESPAWN_OPCODE => vec![crate::rof2_player::despawn(body)
            .map_or_else(|error| unreadable(Part::World, &error), Message::Event)],
        _ => readers(opcode, body).unwrap_or_default(),
    }
}

/// What `RoF2`'s readers past the spawn records say of a packet, each with
/// Titanium's part for its message; None when no reader takes its opcode.
fn readers(opcode: u16, body: &[u8]) -> Option<Vec<Message>> {
    let events = |read: anyhow::Result<Option<Vec<WorldEvent>>>, part| match read {
        Ok(Some(events)) => Some(events.into_iter().map(Message::Event).collect()),
        Ok(None) => None,
        Err(error) => Some(vec![unreadable(part, &error)]),
    };
    let one = |read: anyhow::Result<Option<WorldEvent>>, part| {
        events(read.map(|event| event.map(|event| vec![event])), part)
    };
    let spell = |read: anyhow::Result<Option<crate::spells::SpellUpdate>>| {
        one(
            read.map(|update| update.map(WorldEvent::Spell)),
            Part::Spells,
        )
    };
    events(crate::rof2_news::read(opcode, body), Part::World)
        .or_else(|| one(crate::rof2_looks::read(opcode, body), Part::World))
        .or_else(|| one(crate::rof2_buffs::read(opcode, body), Part::World))
        .or_else(|| one(crate::rof2_pools::read(opcode, body), Part::World))
        .or_else(|| one(crate::rof2_world::read(opcode, body), Part::World))
        .or_else(|| one(crate::rof2_socials::read(opcode, body), Part::World))
        .or_else(|| one(crate::rof2_answers::read(opcode, body), Part::World))
        .or_else(|| one(crate::rof2_notices::read(opcode, body), Part::World))
        .or_else(|| one(crate::rof2_loot_titles::read(opcode, body), Part::World))
        .or_else(|| spell(crate::rof2_spellbook::read(opcode, body)))
        .or_else(|| casting(opcode, body).map(|message| vec![message]))
}

/// What one of `RoF2`'s casting messages says, with Titanium's parts: a
/// spell's beginning or interruption is the spells part's, the rest the
/// world's. None for another opcode.
fn casting(opcode: u16, body: &[u8]) -> Option<Message> {
    let part = match opcode {
        crate::rof2_casting::BEGIN_CAST_OPCODE | crate::rof2_casting::INTERRUPT_OPCODE => {
            Part::Spells
        }
        _ => Part::World,
    };
    match crate::rof2_casting::read(opcode, body) {
        Ok(None) => None,
        Ok(Some(crate::rof2_casting::Casting::Event(event))) => Some(Message::Event(*event)),
        Ok(Some(crate::rof2_casting::Casting::Action(read))) => Some(action(Ok(read))),
        Err(error) => Some(unreadable(part, &error)),
    }
}
