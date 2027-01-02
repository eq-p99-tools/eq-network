//! What the `RoF2` client's zone packets say, as stock `EQEmu` sends them.

use super::{action, unreadable, Message, Part};
use crate::world::WorldEvent;

/// The numbers [`read`] reads, for the session's coverage table.
pub const READS: [u16; 99] = [
    crate::rof2_player::PROFILE_OPCODE,
    crate::rof2_guild::GUILDS_LIST_OPCODE,
    crate::rof2_guild::MEMBER_LIST_OPCODE,
    crate::rof2_guild::MEMBER_UPDATE_OPCODE,
    crate::rof2_guild::MEMBER_ADD_OPCODE,
    crate::rof2_guild::MEMBER_DELETE_OPCODE,
    crate::rof2_guild::MEMBER_LEVEL_OPCODE,
    crate::rof2_guild::MEMBER_NOTE_OPCODE,
    crate::rof2_guild::MEMBER_RENAME_OPCODE,
    crate::rof2_guild::MEMBER_RANK_OPCODE,
    crate::rof2_guild::RENAME_OPCODE,
    crate::rof2_guild::DISBAND_OPCODE,
    crate::rof2_guild::INVITE_OPCODE,
    crate::rof2_raid::UPDATE_OPCODE,
    crate::rof2_group::INVITE_OPCODE,
    crate::rof2_group::JOINED_OPCODE,
    crate::rof2_group::ROSTER_OPCODE,
    crate::rof2_group::DISBAND_YOU_OPCODE,
    crate::rof2_group::DISBAND_OTHER_OPCODE,
    crate::rof2_inventory::MOVE_ITEM_OPCODE,
    crate::rof2_inventory::DELETE_ITEM_OPCODE,
    crate::rof2_inventory::DELETE_CHARGE_OPCODE,
    crate::rof2_inventory::CHAR_INVENTORY_OPCODE,
    crate::rof2_inventory::ITEM_PACKET_OPCODE,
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
    crate::rof2_who::RESPONSE_OPCODE,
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
    crate::rof2_loot::REQUEST_OPCODE,
    crate::rof2_loot::ITEM_OPCODE,
    crate::rof2_merchant::REQUEST_OPCODE,
    crate::rof2_merchant::BUY_OPCODE,
    crate::rof2_merchant::SELL_OPCODE,
    crate::rof2_merchant::END_CONFIRM_OPCODE,
    crate::rof2_merchant::DELETE_OPCODE,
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
/// money and the loot close, the surname answer and titles (6.552), and the spell
/// book the player's profile holds are read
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
        crate::rof2_player::PROFILE_OPCODE => vec![crate::rof2_player::spell_book(body)
            .map_or_else(
                |error| unreadable(Part::Spells, &error),
                |book| Message::Event(WorldEvent::SpellBook(book)),
            )],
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
    inventory(opcode, body)
        .or_else(|| loot(opcode, body))
        .or_else(|| merchant(opcode, body))
        .or_else(|| group(opcode, body))
        .or_else(|| raid(opcode, body))
        .or_else(|| guild(opcode, body))
        .or_else(|| events(crate::rof2_news::read(opcode, body), Part::World))
        .or_else(|| one(crate::rof2_looks::read(opcode, body), Part::World))
        .or_else(|| one(crate::rof2_buffs::read(opcode, body), Part::World))
        .or_else(|| one(crate::rof2_pools::read(opcode, body), Part::World))
        .or_else(|| one(crate::rof2_world::read(opcode, body), Part::World))
        .or_else(|| one(crate::rof2_who::read(opcode, body), Part::World))
        .or_else(|| one(crate::rof2_socials::read(opcode, body), Part::World))
        .or_else(|| one(crate::rof2_answers::read(opcode, body), Part::World))
        .or_else(|| one(crate::rof2_notices::read(opcode, body), Part::World))
        .or_else(|| one(crate::rof2_loot_titles::read(opcode, body), Part::World))
        .or_else(|| spell(crate::rof2_spellbook::read(opcode, body)))
        .or_else(|| casting(opcode, body).map(|message| vec![message]))
}

/// What a corpse's loot message says, in Titanium's event.
fn loot(opcode: u16, body: &[u8]) -> Option<Vec<Message>> {
    match crate::rof2_loot::read(opcode, body) {
        Ok(Some(update)) => Some(vec![Message::Event(WorldEvent::Loot(update))]),
        Ok(None) => None,
        Err(error) => Some(vec![unreadable(Part::World, &error)]),
    }
}

/// What a group packet says: an invitation, the roster, and who joined or
/// left.
fn group(opcode: u16, body: &[u8]) -> Option<Vec<Message>> {
    match crate::rof2_group::read(opcode, body) {
        Ok(Some(update)) => Some(vec![Message::Event(WorldEvent::Group(update))]),
        Ok(None) => None,
        Err(error) => Some(vec![unreadable(Part::World, &error)]),
    }
}

/// What a guild packet says: the guilds' names, the roster, who joined,
/// left or changed, and an invitation.
fn guild(opcode: u16, body: &[u8]) -> Option<Vec<Message>> {
    if opcode == crate::rof2_guild::GUILDS_LIST_OPCODE {
        return Some(vec![match crate::rof2_guild::names(body) {
            Ok(names) => Message::Event(WorldEvent::GuildNames(names)),
            Err(error) => unreadable(Part::World, &error),
        }]);
    }
    match crate::rof2_guild::read(opcode, body) {
        Ok(Some(update)) => Some(vec![Message::Event(WorldEvent::Guild(update))]),
        Ok(None) => None,
        Err(error) => Some(vec![unreadable(Part::World, &error)]),
    }
}

/// What a raid update says: an invitation, the roster, a lock, a leader.
fn raid(opcode: u16, body: &[u8]) -> Option<Vec<Message>> {
    match crate::rof2_raid::read(opcode, body) {
        Ok(Some(update)) => Some(vec![Message::Event(WorldEvent::Raid(update))]),
        Ok(None) => None,
        Err(error) => Some(vec![unreadable(Part::World, &error)]),
    }
}

/// What a merchant's packet says: its window, its stock and what it sold.
/// A stock item has no serial number, so the merchant's feature takes it
/// as the merchant's.
fn merchant(opcode: u16, body: &[u8]) -> Option<Vec<Message>> {
    use crate::rof2_merchant::Read;
    match crate::rof2_inventory::merchant_item(opcode, body) {
        Ok(Some(item)) => {
            return Some(vec![Message::MerchantView {
                serial: None,
                length: body.len(),
                item: Ok(Box::new(item)),
            }])
        }
        Ok(None) => {}
        Err(error) => {
            return Some(vec![Message::MerchantView {
                serial: None,
                length: body.len(),
                item: Err(error.to_string()),
            }])
        }
    }
    match crate::rof2_merchant::read(opcode, body) {
        Ok(Some(Read::Update(update))) => Some(vec![Message::Event(WorldEvent::Merchant(update))]),
        Ok(Some(Read::Scoped(merchant_id, update))) => Some(vec![Message::MerchantScoped {
            merchant_id,
            update,
        }]),
        Ok(None) => None,
        Err(error) => Some(vec![unreadable(Part::World, &error)]),
    }
}

/// What an inventory packet says, and a gap for the items the one
/// vocabulary has no place for. None for another opcode, or an item packet
/// that is not the player's own.
fn inventory(opcode: u16, body: &[u8]) -> Option<Vec<Message>> {
    match crate::rof2_inventory::mutation(opcode, body) {
        Ok(Some(update)) => return Some(vec![Message::Event(WorldEvent::Inventory(update))]),
        Ok(None) => {}
        Err(error) => return Some(vec![unreadable(Part::Inventory, &error)]),
    }
    match crate::rof2_inventory::read(opcode, body) {
        Ok(None) => None,
        Ok(Some(items)) => {
            let mut messages = Vec::new();
            messages.extend(super::unreadable_items(&items.update));
            if items.skipped > 0 {
                messages.push(unreadable(
                    Part::Inventory,
                    &anyhow::anyhow!("{} items have no inventory address", items.skipped),
                ));
            }
            messages.push(Message::Event(WorldEvent::Inventory(items.update)));
            Some(messages)
        }
        Err(error) => Some(vec![unreadable(Part::Inventory, &error)]),
    }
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
