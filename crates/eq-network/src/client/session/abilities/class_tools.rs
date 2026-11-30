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
            out.request(request)?;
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
mod tests {
    use super::super::super::feature::testing;
    use super::*;
    use crate::client::session::{feature::Feature, ClientEvent};
    use eq_network_game::{abilities::AbilityAnswer, stamp::Admitted};
    use eq_network_game::{
        inventory::{Inventory, InventoryUpdate},
        message::Message,
        world::{Position, WorldEvent},
    };

    /// An admitted player (7) with these skills, standing beside an NPC (42)
    /// and a player (46) ten units away, and an NPC (43) twenty units away.
    fn player(skills: &[(usize, u32)]) -> World {
        let mut world = World::new(5);
        let mut player = testing::player(7);
        let mut values = vec![0; 100];
        for &(skill, value) in skills {
            values[skill] = value;
        }
        player.skills = Some(values);
        world.player.admit(player);
        *world.own_spawn = Some(7);
        world.spawns.insert(testing::spawn(7, SpawnKind::Player));
        world.spawns.insert(testing::spawn(42, SpawnKind::Npc));
        for (id, kind, x) in [(43, SpawnKind::Npc, 20.0), (46, SpawnKind::Player, 10.0)] {
            let mut spawn = testing::spawn(id, kind);
            spawn.position = Position {
                x,
                ..Position::default()
            };
            world.spawns.insert(spawn);
        }
        world.posture.observed(PostureState::Standing);
        world
    }

    fn carrying(world: &mut World, items: &[(i32, u8)]) {
        let items = items
            .iter()
            .map(|&(slot, item_type)| {
                let mut item = testing::item(slot);
                item.rules.item_type = item_type;
                if slot == 22 {
                    item.bag_slots = 8;
                }
                item
            })
            .collect();
        let mut inventory = Inventory::default();
        inventory.apply(InventoryUpdate::Snapshot(items));
        *world.inventory = inventory.into();
    }

    fn press(
        abilities: &mut Abilities,
        world: &World,
        (ability, in_liquid): (Ability, bool),
        now: Instant,
    ) -> testing::Outcome<Result<()>> {
        testing::run(|out| abilities.use_class_tool((5, ability), in_liquid, world, out, now))
    }

    /// The program's line for the one refusal, or for the use.
    fn line(outcome: &testing::Outcome<Result<()>>) -> Option<u32> {
        outcome.result.as_ref().unwrap();
        match &outcome.events[..] {
            [ClientEvent::World(WorldEvent::AbilityAnswer(Admitted {
                event: AbilityAnswer::Refused { string_id, .. },
                ..
            })), ..]
            | [ClientEvent::World(WorldEvent::AbilityAnswer(Admitted {
                event: AbilityAnswer::Used { string_id, .. },
                ..
            }))] => *string_id,
            other => panic!("{other:?}"),
        }
    }

    fn opcodes(outcome: &testing::Outcome<Result<()>>) -> Vec<u16> {
        outcome.sent.iter().map(|sent| sent.opcode).collect()
    }

    #[test]
    fn fishing_checks_run_in_the_programs_order_and_a_standing_cast_shows_the_pole() {
        let mut abilities = Abilities::new(&Ability::ALL);
        let mut world = player(&[]);
        let now = Instant::now();
        // Everything wrong at once: each fix shows the next line.
        carrying(&mut world, &[(30, 0), (22, 0), (251, POLE)]);
        *world.attacking = true;
        let fish = |in_liquid| (Ability::Fishing, in_liquid);
        for (in_liquid, expected) in [(true, 0x9d), (false, 0x9e)] {
            let outcome = press(&mut abilities, &world, fish(in_liquid), now);
            assert_eq!(line(&outcome), Some(expected));
            assert_eq!(outcome.sent, []);
        }
        carrying(&mut world, &[(22, 0), (251, POLE)]);
        assert_eq!(
            line(&press(&mut abilities, &world, fish(false), now)),
            Some(0x9f)
        );
        *world.attacking = false;
        // The pole is in a bag, not in hand.
        assert_eq!(
            line(&press(&mut abilities, &world, fish(false), now)),
            Some(0xa1)
        );
        carrying(&mut world, &[(22, 0)]);
        assert_eq!(
            line(&press(&mut abilities, &world, fish(false), now)),
            Some(0xa0)
        );
        carrying(&mut world, &[(14, POLE)]);
        assert_eq!(
            line(&press(&mut abilities, &world, fish(false), now)),
            Some(0xa2)
        );
        carrying(&mut world, &[(14, POLE), (22, 0), (252, BAIT)]);
        let cast = press(&mut abilities, &world, fish(false), now);
        assert_eq!(line(&cast), Some(0xa3));
        assert_eq!(opcodes(&cast), [0x2acf, 0x0b36]);
        assert_eq!(cast.sent[0].body, [7, 0, 5, 5]);
        assert_eq!(cast.sent[1].body, [0_u8; 0]);
        // The wait runs first and says nothing of the program's.
        let again = press(&mut abilities, &world, fish(false), now);
        assert_eq!(line(&again), None);
        assert_eq!(again.sent, []);
        // With the server's word that it is ready again, the program's own
        // two-second flag still holds the next cast.
        abilities
            .admit(&Message::Event(WorldEvent::SkillReady(55)), &mut world)
            .unwrap();
        let soon = now + Duration::from_millis(1500);
        assert_eq!(
            line(&press(&mut abilities, &world, fish(false), soon)),
            Some(0x9c)
        );
        // Sitting, the player fishes without casting the pole.
        world.posture.observed(PostureState::Sitting);
        let later = now + Duration::from_millis(2100);
        let seated = press(&mut abilities, &world, fish(false), later);
        assert_eq!(opcodes(&seated), [0x0b36]);
        assert_eq!(line(&seated), Some(0xa3));
    }

    #[test]
    fn a_frozen_player_uses_none_of_them() {
        let mut abilities = Abilities::new(&Ability::ALL);
        let mut world = player(&[(48, 20), (62, 20)]);
        world.posture.observed(PostureState::Frozen);
        for ability in [Ability::Fishing, Ability::PickPockets, Ability::SenseTraps] {
            let outcome = press(&mut abilities, &world, (ability, false), Instant::now());
            assert_eq!(line(&outcome), Some(0x3050), "{ability:?}");
            assert_eq!(outcome.sent, []);
        }
    }

    #[test]
    fn pick_pockets_asks_of_an_npc_close_by_with_the_players_own_skill() {
        let mut abilities = Abilities::new(&Ability::ALL);
        let mut world = player(&[(48, 37)]);
        let pick = (Ability::PickPockets, false);
        let now = Instant::now();
        assert_eq!(
            line(&press(&mut abilities, &world, pick, now)),
            Some(0x3075)
        );
        *world.target = crate::client::session::targeting::Target::from(43);
        *world.attacking = true;
        assert_eq!(
            line(&press(&mut abilities, &world, pick, now)),
            Some(0x3078)
        );
        *world.attacking = false;
        assert_eq!(
            line(&press(&mut abilities, &world, pick, now)),
            Some(0x307e)
        );
        // A player's pockets: never your own, and only with both open to
        // player combat.
        *world.target = crate::client::session::targeting::Target::from(7);
        assert_eq!(
            line(&press(&mut abilities, &world, pick, now)),
            Some(0x3079)
        );
        *world.target = crate::client::session::targeting::Target::from(46);
        assert_eq!(
            line(&press(&mut abilities, &world, pick, now)),
            Some(0x307a)
        );
        let set = |world: &mut World, id, level: Option<u8>| {
            let mut spawn = world.spawns.visible(id).unwrap().clone();
            spawn.appearance.pvp = true;
            spawn.level = level.unwrap_or(spawn.level);
            world.spawns.insert(spawn);
        };
        let open = |world: &mut World, id| set(world, id, None);
        open(&mut world, 46);
        assert_eq!(
            line(&press(&mut abilities, &world, pick, now)),
            Some(0x307b)
        );
        open(&mut world, 7);
        // Within five levels each way, its line not yet told apart.
        let own_level = world.spawns.visible(7).unwrap().level;
        set(&mut world, 46, Some(own_level + 6));
        assert_eq!(line(&press(&mut abilities, &world, pick, now)), None);
        assert_eq!(press(&mut abilities, &world, pick, now).sent, []);
        set(&mut world, 46, Some(own_level + 5));
        let mut fresh = Abilities::new(&Ability::ALL);
        let player_picked = press(&mut fresh, &world, pick, now);
        assert_eq!(line(&player_picked), None);
        assert_eq!(opcodes(&player_picked), [0x2ad8]);
        *world.target = crate::client::session::targeting::Target::from(42);
        let picked = press(&mut abilities, &world, pick, now);
        assert_eq!(line(&picked), None);
        assert_eq!(
            picked.sent[0].body,
            [42, 0, 0, 0, 7, 0, 0, 0, 37, 0, 0, 0, 0xff, 0, 0, 0, 0, 0]
        );
        assert_eq!(opcodes(&picked), [0x2ad8]);
        // Its own ten-second wait, apart from Begging's: the host hears of
        // it, with no line of the program's (6.447), and nothing is sent.
        let waiting = press(&mut abilities, &world, pick, now);
        assert_eq!(line(&waiting), None);
        assert_eq!(waiting.sent, []);
        let mut beggar = player(&[(48, 37), (67, 5)]);
        *beggar.target = crate::client::session::targeting::Target::from(42);
        assert_eq!(
            opcodes(&press(
                &mut abilities,
                &beggar,
                (Ability::Begging, false),
                now
            )),
            [0x13e7]
        );
        let later = now + Duration::from_secs(10);
        assert_eq!(
            opcodes(&press(&mut abilities, &world, pick, later)),
            [0x2ad8]
        );
    }

    #[test]
    fn under_the_worlds_ruleset_four_a_players_pockets_ask_eligibility_and_levels() {
        let pick = (Ability::PickPockets, false);
        let now = Instant::now();
        let set = |world: &mut World, id, pvp: bool, level: u8| {
            let mut spawn = world.spawns.visible(id).unwrap().clone();
            spawn.appearance.pvp = pvp;
            spawn.level = level;
            world.spawns.insert(spawn);
        };
        let refusal =
            |world: &World| line(&press(&mut Abilities::new(&Ability::ALL), world, pick, now));
        let mut world = player(&[(48, 37)]);
        *world.target = crate::client::session::targeting::Target::from(46);
        *world.ruleset = Some(4);
        // Neither flag is asked of the target; the player's own stands in
        // for the program's eligibility test.
        set(&mut world, 46, false, 20);
        set(&mut world, 7, false, 20);
        assert_eq!(refusal(&world), Some(0x307c));
        set(&mut world, 7, true, 20);
        assert_eq!(refusal(&world), None);
        // Five levels either way pass; six either way, or a target of level
        // 5 or lower, get the one line.
        for (level, expected) in [
            (25, None),
            (15, None),
            (26, Some(0x307d)),
            (14, Some(0x307d)),
        ] {
            set(&mut world, 46, false, level);
            assert_eq!(refusal(&world), expected, "target level {level}");
        }
        set(&mut world, 7, true, 4);
        set(&mut world, 46, false, 5);
        assert_eq!(refusal(&world), Some(0x307d));
        set(&mut world, 46, false, 6);
        assert_eq!(refusal(&world), None);
        // Any other ruleset keeps the flags and asks no levels.
        *world.ruleset = Some(0);
        assert_eq!(refusal(&world), Some(0x307a));
        set(&mut world, 46, true, 60);
        set(&mut world, 7, false, 4);
        assert_eq!(refusal(&world), Some(0x307b));
        set(&mut world, 7, true, 4);
        let picked = press(&mut Abilities::new(&Ability::ALL), &world, pick, now);
        assert_eq!(line(&picked), None);
        assert_eq!(opcodes(&picked), [0x2ad8]);
    }

    #[test]
    fn begging_wants_an_npc_close_by_and_the_player_seen() {
        let mut abilities = Abilities::new(&Ability::ALL);
        let mut world = player(&[(67, 12)]);
        let beg = (Ability::Begging, false);
        let now = Instant::now();
        assert_eq!(line(&press(&mut abilities, &world, beg, now)), Some(0x3071));
        *world.target = crate::client::session::targeting::Target::from(46);
        assert_eq!(line(&press(&mut abilities, &world, beg, now)), Some(0x3071));
        *world.target = crate::client::session::targeting::Target::from(43);
        *world.attacking = true;
        assert_eq!(line(&press(&mut abilities, &world, beg, now)), Some(0x3072));
        *world.attacking = false;
        assert_eq!(line(&press(&mut abilities, &world, beg, now)), Some(0x3073));
        *world.target = crate::client::session::targeting::Target::from(42);
        let mut unseen = world.spawns.get(7).unwrap().clone();
        unseen.invisible = true;
        world.spawns.insert(unseen);
        assert_eq!(line(&press(&mut abilities, &world, beg, now)), Some(0x3074));
        let mut seen = world.spawns.get(7).unwrap().clone();
        seen.invisible = false;
        world.spawns.insert(seen);
        let begged = press(&mut abilities, &world, beg, now);
        assert_eq!(opcodes(&begged), [0x13e7]);
        assert_eq!(begged.sent[0].body[8], 12);
    }

    #[test]
    fn begging_and_pick_pockets_reach_flat_from_origin_to_origin_and_refuse_a_corpse() {
        // Read R49-31 b: the flat (x, y) distance, height ignored, at most 15.
        let mut abilities = Abilities::new(&Ability::ALL);
        let mut world = player(&[(48, 20), (67, 20)]);
        let now = Instant::now();
        let place = |world: &mut World, id, kind, (x, z): (f32, f32)| {
            let mut spawn = testing::spawn(id, kind);
            spawn.position = Position {
                x,
                z,
                ..Position::default()
            };
            world.spawns.insert(spawn);
        };
        // 15 away flat and 40 up: in reach.
        place(&mut world, 44, SpawnKind::Npc, (15.0, 40.0));
        *world.target = crate::client::session::targeting::Target::from(44);
        assert_eq!(
            opcodes(&press(
                &mut abilities,
                &world,
                (Ability::Begging, false),
                now
            )),
            [0x13e7]
        );
        assert_eq!(
            opcodes(&press(
                &mut abilities,
                &world,
                (Ability::PickPockets, false),
                now
            )),
            [0x2ad8]
        );
        // Just past 15 flat: out of reach, whatever the height.
        let mut fresh = Abilities::new(&Ability::ALL);
        place(&mut world, 44, SpawnKind::Npc, (15.1, 0.0));
        assert_eq!(
            line(&press(&mut fresh, &world, (Ability::Begging, false), now)),
            Some(0x3073)
        );
        assert_eq!(
            line(&press(
                &mut fresh,
                &world,
                (Ability::PickPockets, false),
                now
            )),
            Some(0x307e)
        );
        // A corpse of either kind gets the program's line (read R49-31 e).
        for kind in [SpawnKind::NpcCorpse, SpawnKind::PlayerCorpse] {
            place(&mut world, 45, kind, (1.0, 0.0));
            *world.target = crate::client::session::targeting::Target::from(45);
            let picked = press(&mut fresh, &world, (Ability::PickPockets, false), now);
            assert_eq!(line(&picked), Some(0x3076), "{kind:?}");
            assert_eq!(picked.sent, []);
        }
    }

    #[test]
    fn the_trap_skills_send_their_treasure_messages_only_at_a_treasure() {
        let mut abilities = Abilities::new(&Ability::ALL);
        let mut world = player(&[(17, 5), (62, 5)]);
        let now = Instant::now();
        // No target is needed.
        let sensed = press(&mut abilities, &world, (Ability::SenseTraps, false), now);
        assert_eq!(opcodes(&sensed), [0x5666]);
        let mut chest = testing::spawn(50, SpawnKind::Npc);
        chest.class = Some(TREASURE_CLASS);
        world.spawns.insert(chest);
        *world.target = crate::client::session::targeting::Target::from(50);
        let disarmed = press(&mut abilities, &world, (Ability::DisarmTraps, false), now);
        assert_eq!(opcodes(&disarmed), [0x41b9]);
        let later = now + Duration::from_secs(10);
        let sensed = press(&mut abilities, &world, (Ability::SenseTraps, false), later);
        assert_eq!(opcodes(&sensed), [0x07a8]);
        // Without the skill, nothing goes.
        let untrained = player(&[]);
        let outcome = press(
            &mut abilities,
            &untrained,
            (Ability::SenseTraps, false),
            later,
        );
        assert_eq!(outcome.sent, []);
    }

    #[test]
    fn pick_lock_acts_only_on_a_treasure_and_otherwise_says_nothing() {
        let mut abilities = Abilities::new(&Ability::ALL);
        let mut world = player(&[(35, 5)]);
        let pick = (Ability::PickLock, false);
        let now = Instant::now();
        for target in [None, Some(42)] {
            *world.target = target.map_or_else(Default::default, |id| {
                crate::client::session::targeting::Target::from(id)
            });
            let outcome = press(&mut abilities, &world, pick, now);
            outcome.result.as_ref().unwrap();
            assert_eq!((outcome.sent.len(), outcome.events.len()), (0, 0));
        }
        let mut chest = testing::spawn(50, SpawnKind::Npc);
        chest.class = Some(TREASURE_CLASS);
        world.spawns.insert(chest);
        *world.target = crate::client::session::targeting::Target::from(50);
        let picked = press(&mut abilities, &world, pick, now);
        assert_eq!(opcodes(&picked), [0x069d]);
        assert_eq!(picked.sent[0].body, Vec::<u8>::new());
    }

    #[test]
    fn tracking_asks_for_the_list_then_sends_its_second_message() {
        let mut abilities = Abilities::new(&Ability::ALL);
        let world = player(&[(53, 5)]);
        let pressed = press(
            &mut abilities,
            &world,
            (Ability::Tracking, false),
            Instant::now(),
        );
        pressed.result.as_ref().unwrap();
        assert_eq!(opcodes(&pressed), [0x5d11, 0x6177]);
        assert!(pressed.sent.iter().all(|sent| sent.body.is_empty()));
    }
}
