//! The Titanium program's own checks for Fishing, Pick Pockets, Begging,
//! Sense Traps, Disarm Traps, Pick Lock and Tracking (read R14, sections 0,
//! 2, 3 and 4; R15c), in its order, each refusal with the program's own
//! line. The shared gates come first: the skill known, a frozen posture, and
//! the ability's wait, which the program passes over without a word. Its
//! mount gate (R16d: actor +0x15c, the ridden mount; only Tracking and
//! Fishing of these are allowed mounted) is not followed, since the host does
//! not tell the session when the player rides: a mounted player's request
//! goes out where the program refuses it (recording checklist 6.443).
use super::{refuse, Abilities, Refusal};
use crate::client::session::feature::{Out, World};
use anyhow::Result;
use eq_network_game::{
    abilities::{Ability, TREASURE_CLASS},
    inventory::InventorySlot,
    request::Request,
    world::{PostureState, SpawnKind, SpawnState},
    GameDialect,
};
use std::time::{Duration, Instant};

/// The program's lines (`eqstr_us.txt` string IDs), read R14.
mod lines {
    /// A frozen player uses no ability (section 0).
    pub(super) const FROZEN: u32 = 0x3050;
    /// Fishing (section 4).
    pub(super) const ALREADY_FISHING: u32 = 0x9c;
    pub(super) const FISHING_IN_WATER: u32 = 0x9d;
    pub(super) const FISHING_HOLDING: u32 = 0x9e;
    pub(super) const FISHING_ATTACKING: u32 = 0x9f;
    pub(super) const NO_POLE: u32 = 0xa0;
    pub(super) const POLE_NOT_HELD: u32 = 0xa1;
    pub(super) const NO_BAIT: u32 = 0xa2;
    pub(super) const FISHING_CAST: u32 = 0xa3;
    /// Begging (section 3).
    pub(super) const BEG_NOT_AN_NPC: u32 = 0x3071;
    pub(super) const BEG_ATTACKING: u32 = 0x3072;
    pub(super) const BEG_TOO_FAR: u32 = 0x3073;
    pub(super) const BEG_UNSEEN: u32 = 0x3074;
    /// Pick Pockets (section 3).
    pub(super) const PICK_NO_TARGET: u32 = 0x3075;
    /// A target that is neither a player nor an NPC (read R49-31 e).
    pub(super) const PICK_NOT_A_BODY: u32 = 0x3076;
    pub(super) const PICK_STUNNED: u32 = 0x3077;
    pub(super) const PICK_ATTACKING: u32 = 0x3078;
    pub(super) const PICK_YOURSELF: u32 = 0x3079;
    pub(super) const PICK_PLAYER: u32 = 0x307a;
    pub(super) const PICK_NOT_PVP: u32 = 0x307b;
    /// Under the world's ruleset 4: you fail the program's `PvP` eligibility
    /// test (read R49-31, follow-up of 6.631).
    pub(super) const PICK_NOT_ELIGIBLE: u32 = 0x307c;
    /// Under the world's ruleset 4: the target's level is outside five of
    /// yours either way, or is 5 or lower (one line for every case).
    pub(super) const PICK_LEVELS: u32 = 0x307d;
    pub(super) const PICK_TOO_FAR: u32 = 0x307e;
}

/// How long the program holds its fishing flag after a cast (actor +0x120,
/// read R14 section 4), apart from Fishing's recovery.
const FISHING_FLAG: Duration = Duration::from_millis(2000);
/// A fishing pole's and bait's item types (read R14 section 4).
const POLE: u8 = 0x24;
const BAIT: u8 = 0x25;
/// The hands a pole is held in: primary and secondary.
const HANDS: [InventorySlot; 2] = [InventorySlot(13), InventorySlot(14)];

/// Whether the program's own checks for it run here.
pub(super) const fn checks(ability: Ability) -> bool {
    matches!(
        ability,
        Ability::Fishing
            | Ability::PickPockets
            | Ability::Begging
            | Ability::SenseTraps
            | Ability::DisarmTraps
            | Ability::PickLock
            | Ability::Tracking
    )
}

/// What the player sends, and the line printed as they do.
struct Use {
    requests: Vec<Request>,
    string_id: Option<u32>,
}

impl Use {
    /// Tracking asks for the list, then sends its empty second message (R14
    /// section 2); the window and following are the tracking feature's.
    fn tracking() -> Self {
        Self {
            requests: vec![Request::TrackingList, Request::TrackingPressed],
            string_id: None,
        }
    }
}

impl Abilities {
    /// Uses one of the abilities whose checks run here ([`checks`]).
    pub(super) fn use_class_tool(
        &mut self,
        (session_id, ability): (u64, Ability),
        in_liquid: bool,
        world: &World,
        out: &mut Out<'_, '_>,
        now: Instant,
    ) -> Result<()> {
        let used = self.class_tool(ability, in_liquid, world, out, now);
        let Use {
            requests,
            string_id,
        } = match used {
            Ok(used) => used,
            Err(refusal) => return refuse(session_id, ability, refusal, out),
        };
        let Some((last, before)) = requests.split_last() else {
            return Ok(());
        };
        for request in before {
            out.request_or_end(request)?;
        }
        if ability == Ability::Fishing {
            self.fishing_until = Some(now + FISHING_FLAG);
        }
        self.send_request((session_id, ability), last, string_id, out, now)
    }

    fn class_tool(
        &self,
        ability: Ability,
        in_liquid: bool,
        world: &World,
        out: &Out<'_, '_>,
        now: Instant,
    ) -> Result<Use, Refusal> {
        let ((own_id, position), player) = self.usable(ability, world, GameDialect::Titanium)?;
        if world.posture.current() == Some(PostureState::Frozen) {
            return Err(Refusal::official(
                "Abilities refused: frozen",
                lines::FROZEN,
                Vec::new(),
            ));
        }
        // The program passes over a press while the wait runs in silence
        // (read R14 section 0). This library tells the host, which says its
        // own line, as for every other ability; nothing is sent. The line is
        // a chat-only departure by Adam's ruling of 11-10 (checklist 6.447).
        if self.waiting(ability, now) {
            return Err("Ability recovery time not yet met.".into());
        }
        let target = world
            .target
            .and_then(|id| world.spawns.visible(id).map(|spawn| (id, spawn)));
        let plain = |ability: Ability| Use {
            requests: vec![Request::Ability {
                ability,
                target: **world.target,
            }],
            string_id: None,
        };
        match ability {
            Ability::Fishing => {
                self.fishing(in_liquid, world, now)?;
                // A standing player casts the pole as they fish (R15c): the
                // character's own posture, 100.
                let standing = world.posture.current() == Some(PostureState::Standing);
                let mut requests = Vec::new();
                if standing {
                    requests.push(Request::FishingCast);
                }
                requests.push(Request::Ability {
                    ability,
                    target: None,
                });
                Ok(Use {
                    requests,
                    string_id: Some(lines::FISHING_CAST),
                })
            }
            Ability::PickPockets | Ability::Begging => {
                let reach = out.wire.reaches().beg_pick;
                let target = if ability == Ability::PickPockets {
                    pick_pockets(target, own_id, world)?
                } else {
                    begging(target, world)?
                };
                // Origin to origin, flat, at most 15 on Titanium (read
                // R49-31 b, checklist 6.631).
                if !reach.admits(position, target.position) {
                    let line = if ability == Ability::PickPockets {
                        lines::PICK_TOO_FAR
                    } else {
                        lines::BEG_TOO_FAR
                    };
                    return Err(Refusal::official(
                        "Refused: target out of reach",
                        line,
                        Vec::new(),
                    ));
                }
                if ability == Ability::Begging && own_unseen(world, own_id) {
                    return Err(Refusal::official(
                        "Begging refused: you are unseen",
                        lines::BEG_UNSEEN,
                        Vec::new(),
                    ));
                }
                let skill = usize::try_from(ability.skill()).unwrap_or(usize::MAX);
                let skill_value = player
                    .skills
                    .as_deref()
                    .and_then(|skills| skills.get(skill).copied())
                    .unwrap_or_default();
                Ok(Use {
                    requests: vec![Request::AskOf {
                        ability,
                        target: target.spawn_id,
                        skill_value,
                    }],
                    string_id: None,
                })
            }
            Ability::Tracking => Ok(Use::tracking()),
            // Pick Lock acts only on a treasure, and otherwise does nothing
            // and says nothing (R14 section 3).
            Ability::PickLock => Ok(Use {
                requests: target
                    .filter(|(_, spawn)| spawn.class == Some(TREASURE_CLASS))
                    .map(|_| Request::AtTreasure(ability))
                    .into_iter()
                    .collect(),
                string_id: None,
            }),
            // No other check; a target of the treasure class takes the
            // program's other message (recording checklist 6.432).
            _ => Ok(
                if target.is_some_and(|(_, spawn)| spawn.class == Some(TREASURE_CLASS)) {
                    Use {
                        requests: vec![Request::AtTreasure(ability)],
                        string_id: None,
                    }
                } else {
                    plain(ability)
                },
            ),
        }
    }

    /// Fishing's own checks after the shared gates, in the program's order
    /// (read R14 section 4). There is no check for water close by; the
    /// server decides that.
    fn fishing(&self, in_liquid: bool, world: &World, now: Instant) -> Result<(), Refusal> {
        if self.fishing_until.is_some_and(|until| now < until) {
            return Err(Refusal::official(
                "Fishing refused: a cast is already out",
                lines::ALREADY_FISHING,
                Vec::new(),
            ));
        }
        if in_liquid {
            return Err(Refusal::official(
                "Fishing refused: in water",
                lines::FISHING_IN_WATER,
                Vec::new(),
            ));
        }
        let inventory = &world.inventory;
        if !inventory.received() || inventory.stale() {
            return Err("Equipment is not known yet".into());
        }
        let items = inventory.items();
        if items.contains_key(&InventorySlot::CURSOR) {
            return Err(Refusal::official(
                "Fishing refused: cursor not empty",
                lines::FISHING_HOLDING,
                Vec::new(),
            ));
        }
        if *world.attacking {
            return Err(Refusal::official(
                "Fishing refused: auto attack is on",
                lines::FISHING_ATTACKING,
                Vec::new(),
            ));
        }
        let carried = |item_type: u8| {
            items.iter().any(|(slot, item)| {
                item.rules.item_type == item_type && (slot.is_equipment() || slot.is_carried())
            })
        };
        if !carried(POLE) {
            return Err(Refusal::official(
                "Fishing refused: no pole carried",
                lines::NO_POLE,
                Vec::new(),
            ));
        }
        if !HANDS.iter().any(|hand| {
            items
                .get(hand)
                .is_some_and(|item| item.rules.item_type == POLE)
        }) {
            return Err(Refusal::official(
                "Fishing refused: pole not in a hand slot",
                lines::POLE_NOT_HELD,
                Vec::new(),
            ));
        }
        if !carried(BAIT) {
            return Err(Refusal::official(
                "Fishing refused: no bait carried",
                lines::NO_BAIT,
                Vec::new(),
            ));
        }
        Ok(())
    }
}

/// Pick Pockets' checks of its target and the player, in the program's
/// order up to its reach (read R14 section 3). A GM target is passed over
/// silently there; the session does not know another player's GM flag.
fn pick_pockets<'w>(
    target: Option<(u16, &'w SpawnState)>,
    own_id: u16,
    world: &World,
) -> Result<&'w SpawnState, Refusal> {
    let Some((target_id, spawn)) = target else {
        return Err(Refusal::official(
            "Pick Pockets refused: no target",
            lines::PICK_NO_TARGET,
            Vec::new(),
        ));
    };
    // The program takes only a player (type 0) or an NPC (type 1); a
    // corpse or any other type gets its line (read R49-31 e). A target
    // with its +0x256 set is passed over silently there: that byte isn't
    // mapped to a spawn field yet (checklist 6.631).
    if !matches!(spawn.kind, SpawnKind::Player | SpawnKind::Npc) {
        return Err(Refusal::official(
            "Pick Pockets refused: not a player or an NPC",
            lines::PICK_NOT_A_BODY,
            Vec::new(),
        ));
    }
    if world.control.stunned() {
        return Err(Refusal::official(
            "Pick Pockets refused: stunned",
            lines::PICK_STUNNED,
            Vec::new(),
        ));
    }
    if *world.attacking {
        return Err(Refusal::official(
            "Pick Pockets refused: auto attack is on",
            lines::PICK_ATTACKING,
            Vec::new(),
        ));
    }
    if spawn.kind == SpawnKind::Player {
        if target_id == own_id {
            return Err(Refusal::official(
                "Pick Pockets refused: the target is you",
                lines::PICK_YOURSELF,
                Vec::new(),
            ));
        }
        // Which lines the program asks depends on the world's ruleset, read
        // from the world's rules packet (OP_LogServer offset 4).
        match *world.ruleset {
            Some(4) => pick_under_ruleset_four(own_id, spawn, world)?,
            Some(_) => pick_by_flags(own_id, spawn, world).map(|_| ())?,
            // A world whose rules weren't read (the Mac-era and RoF2 sessions
            // don't decode that packet yet): the flags, then a level range of
            // five each way in this library's own words, so neither ruleset
            // is passed more freely than the program would pass it.
            None => {
                let own = pick_by_flags(own_id, spawn, world)?;
                if own.level.abs_diff(spawn.level) > 5 {
                    return Err("That player's level is too far from yours".into());
                }
            }
        }
    }
    Ok(spawn)
}

/// Pick Pockets on a player under any ruleset but 4 (read R16d): each
/// spawn's `PvP` flag, from its appearance updates, the target's first.
/// Returns the player's own spawn.
fn pick_by_flags<'w>(
    own_id: u16,
    spawn: &SpawnState,
    world: &'w World,
) -> Result<&'w SpawnState, Refusal> {
    if !spawn.appearance.pvp {
        return Err(Refusal::official(
            "Pick Pockets refused: target not flagged for PvP",
            lines::PICK_PLAYER,
            Vec::new(),
        ));
    }
    world
        .spawns
        .visible(own_id)
        .filter(|own| own.appearance.pvp)
        .ok_or_else(|| {
            Refusal::official(
                "Pick Pockets refused: you are not flagged for PvP",
                lines::PICK_NOT_PVP,
                Vec::new(),
            )
        })
}

/// Pick Pockets on a player under the world's ruleset 4 (read for 6.631):
/// the two flag lines are skipped; then the program's eligibility test of
/// the player, and the level range.
fn pick_under_ruleset_four(own_id: u16, spawn: &SpawnState, world: &World) -> Result<(), Refusal> {
    // The program tests the player's +0x280 team value (0x47994f), which no
    // packet field is mapped to yet: the player's own PvP flag stands in for
    // it (inferred, labelled in the docs).
    let Some(own) = world
        .spawns
        .visible(own_id)
        .filter(|own| own.appearance.pvp)
    else {
        return Err(Refusal::official(
            "Pick Pockets refused: you may not take part in player combat",
            lines::PICK_NOT_ELIGIBLE,
            Vec::new(),
        ));
    };
    let gap = i16::from(spawn.level) - i16::from(own.level);
    if !(-5..=5).contains(&gap) || spawn.level <= 5 {
        return Err(Refusal::official(
            "Pick Pockets refused: the target's level is out of range",
            lines::PICK_LEVELS,
            Vec::new(),
        ));
    }
    Ok(())
}

/// Begging's check of its target and the player before its reach (read R14
/// section 3).
fn begging<'w>(
    target: Option<(u16, &'w SpawnState)>,
    world: &World,
) -> Result<&'w SpawnState, Refusal> {
    let Some((_, spawn)) = target.filter(|(_, spawn)| spawn.kind == SpawnKind::Npc) else {
        return Err(Refusal::official(
            "Begging refused: target is not an NPC",
            lines::BEG_NOT_AN_NPC,
            Vec::new(),
        ));
    };
    if *world.attacking {
        return Err(Refusal::official(
            "Begging refused: auto attack is on",
            lines::BEG_ATTACKING,
            Vec::new(),
        ));
    }
    Ok(spawn)
}

/// Whether the player cannot be seen: the program reads its own spawn's
/// +0x250, its invisibility state from the spawn record's byte +0x54 and
/// the player's buffs (read R49-31 a); the session reads the player's own
/// spawn's invisibility.
fn own_unseen(world: &World, own_id: u16) -> bool {
    world
        .spawns
        .all()
        .any(|spawn| spawn.spawn_id == own_id && spawn.invisible)
}

#[cfg(test)]
mod tests;
