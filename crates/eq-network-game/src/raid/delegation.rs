//! Titanium Raid delegation, separate from ordinary assist and target marking.
use crate::{command::EncodedCommand, read};
use anyhow::{ensure, Result};
use serde::Serialize;

/// `OP_RaidDelegateAbility`.
pub const OPCODE: u16 = 0x56eb;
/// Complete native message length.
pub const LENGTH: usize = 92;
/// Entries per native role cache; not a server allocation rule.
pub const SLOTS: usize = 3;

/// The two verified Raid delegation buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Role {
    /// Raid Main Assist.
    MainAssist,
    /// Raid Mark NPC delegate.
    MarkNpc,
}
impl Role {
    /// Wire ability, distinct from the leadership table ID.
    #[must_use]
    pub const fn ability(self) -> u32 {
        match self {
            Self::MainAssist => 3,
            Self::MarkNpc => 4,
        }
    }
    /// Role cache, without interpreting a received slot.
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::MainAssist => 0,
            Self::MarkNpc => 1,
        }
    }
}

/// Effective current-raid ranks, distinct from purchased ranks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Ranks {
    /// Native effective-bank table ID 19.
    pub main_assist: u32,
    /// Native effective-bank table ID 20.
    pub mark_npc: u32,
}
impl Ranks {
    /// Unknown table values do not grant a button.
    #[must_use]
    pub const fn permits(self, role: Role) -> Option<bool> {
        let rank = match role {
            Role::MainAssist => self.main_assist,
            Role::MarkNpc => self.mark_npc,
        };
        match rank {
            0 => Some(false),
            1..=3 => Some(true),
            _ => None,
        }
    }
}

/// Received fields, preserving unknown ability/action/slot values.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Update {
    /// Wire ability; only 3 and 4 have verified role semantics.
    pub ability: u32,
    /// Exact received cache index, never reduced by one.
    pub slot: u32,
    /// Native set is 0, clear is 1; other actions remain unknown.
    pub action: u32,
    /// Received entity identity; zero establishes no live delegate.
    pub entity_id: u32,
    /// Received member name, independent of a selected target.
    pub name: String,
    /// Uninterpreted words at offsets 12, 16 and 24.
    pub unknown: [u32; 3],
}
impl Update {
    /// Only the two verified abilities name a known role.
    #[must_use]
    pub const fn role(&self) -> Option<Role> {
        match self.ability {
            3 => Some(Role::MainAssist),
            4 => Some(Role::MarkNpc),
            _ => None,
        }
    }
    /// Bounded native cache position; preserves raw `slot` independently.
    #[must_use]
    pub fn cache_slot(&self) -> Option<usize> {
        usize::try_from(self.slot).ok().filter(|slot| *slot < SLOTS)
    }
}

/// Encode the deliberate selected canonical raid member. Unused request
/// fields are initialized locally; not all native unknown bytes are proved zero.
///
/// # Errors
/// Rejects names that cannot occupy the native terminated field.
pub fn request(role: Role, member: &str) -> Result<EncodedCommand> {
    ensure!(
        !member.is_empty() && member.len() < 64 && !member.contains('\0'),
        "raid delegation requires a terminated member name"
    );
    let mut body = Vec::with_capacity(LENGTH);
    body.extend(role.ability().to_le_bytes());
    body.resize(28, 0);
    body.extend(member.as_bytes());
    body.resize(LENGTH, 0);
    Ok(EncodedCommand {
        opcode: OPCODE,
        body,
    })
}

/// Read exact layout, retaining unrecognized fields without granting roles.
///
/// # Errors
/// Rejects wrong lengths and unterminated names.
pub fn decode(body: &[u8]) -> Result<Update> {
    ensure!(body.len() == LENGTH, "invalid raid delegation length");
    let field = read::span(body, 28, 64)?;
    let end = field
        .iter()
        .position(|byte| *byte == 0)
        .ok_or_else(|| anyhow::anyhow!("unterminated raid delegate name"))?;
    Ok(Update {
        ability: read::word(body, 0)?,
        slot: read::word(body, 4)?,
        action: read::word(body, 8)?,
        entity_id: read::word(body, 20)?,
        name: String::from_utf8_lossy(read::span(field, 0, end)?).into_owned(),
        unknown: [
            read::word(body, 12)?,
            read::word(body, 16)?,
            read::word(body, 24)?,
        ],
    })
}

/// Effective bank in actions 14/30: native copies 256 bytes from offset132
/// and indexes by table ID. Do not shift indices using server field names.
/// Malformed replacement withdraws both ranks.
#[must_use]
pub fn ranks(body: &[u8]) -> Option<Ranks> {
    Some(Ranks {
        main_assist: effective_rank(body, 19)?,
        mark_npc: effective_rank(body, 20)?,
    })
}

/// Shared received bank layout; projections do not substitute purchased ranks.
pub(crate) fn effective_rank(body: &[u8], id: usize) -> Option<u32> {
    if body.len() != 388 || id >= 64 {
        return None;
    }
    read::word(body, 132 + id * 4).ok()
}

/// Unique nonempty canonical member names used by native Raid population gates.
pub(crate) fn member_count<'a>(members: impl IntoIterator<Item = &'a str>) -> usize {
    members
        .into_iter()
        .filter(|name| !name.is_empty())
        .map(str::to_ascii_lowercase)
        .collect::<std::collections::BTreeSet<_>>()
        .len()
}

/// Canonical admission profile expansion bit used by the native gate.
/// Malformed replacement withdraws the fact.
#[must_use]
pub fn expansion(body: &[u8]) -> Option<bool> {
    if body.len() != 19_592 {
        return None;
    }
    Some(read::word(body, 13_240).ok()? & 0x40 != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raid_delegation_preserves_wire_fields_without_normalizing_or_granting_unknowns() {
        let packet = request(Role::MainAssist, "Member").unwrap();
        assert_eq!((packet.opcode, packet.body.len()), (OPCODE, LENGTH));
        let mut bytes = packet.body;
        bytes[4..8].copy_from_slice(&3u32.to_le_bytes());
        bytes[8..12].copy_from_slice(&9u32.to_le_bytes());
        bytes[12..16].copy_from_slice(&123u32.to_le_bytes());
        bytes[20..24].copy_from_slice(&88u32.to_le_bytes());
        let update = decode(&bytes).unwrap();
        assert_eq!(update.role(), Some(Role::MainAssist));
        assert_eq!((update.slot, update.action, update.entity_id), (3, 9, 88));
        assert_eq!(update.cache_slot(), None);
        assert_eq!(update.unknown, [123, 0, 0]);
        bytes[..4].copy_from_slice(&5u32.to_le_bytes());
        assert_eq!(decode(&bytes).unwrap().role(), None);
        assert_eq!(
            decode(&request(Role::MarkNpc, "Member").unwrap().body)
                .unwrap()
                .ability,
            4
        );
        assert!(decode(&bytes[..91]).is_err());
        bytes.push(0);
        assert!(decode(&bytes).is_err());
        assert!(decode(&[255; 92]).is_err());
        for bad in [String::new(), "a".repeat(64), "a\0b".into()] {
            assert!(request(Role::MainAssist, &bad).is_err());
        }
    }

    #[test]
    fn raid_delegation_bank_uses_native_indices_and_malformed_replacement_withdraws_authority() {
        let mut body = vec![0; 388];
        body[204..208].copy_from_slice(&99u32.to_le_bytes());
        body[208..212].copy_from_slice(&2u32.to_le_bytes());
        body[212..216].copy_from_slice(&1u32.to_le_bytes());
        let known = ranks(&body).unwrap();
        assert_eq!(
            known,
            Ranks {
                main_assist: 2,
                mark_npc: 1
            }
        );
        assert_eq!(known.permits(Role::MainAssist), Some(true));
        assert_eq!(
            Ranks {
                main_assist: 0,
                mark_npc: 4
            }
            .permits(Role::MainAssist),
            Some(false)
        );
        assert_eq!(
            Ranks {
                main_assist: 0,
                mark_npc: 4
            }
            .permits(Role::MarkNpc),
            None
        );
        assert_eq!(ranks(&body[..387]), None);
        body.push(0);
        assert_eq!(ranks(&body), None);
        let mut profile = vec![0; 19_592];
        assert_eq!(expansion(&profile), Some(false));
        profile[13_240] = 0x40;
        assert_eq!(expansion(&profile), Some(true));
        assert_eq!(expansion(&profile[..19_591]), None);
    }

    #[test]
    fn raid_delegation_host_delivery_orders_leader_then_bank_and_preserves_unknown_role() {
        use crate::{
            message::{self, Message},
            raid::RaidUpdate,
            world::WorldEvent,
        };
        let mut body = vec![0; 388];
        body[..4].copy_from_slice(&30u32.to_le_bytes());
        body[4..10].copy_from_slice(b"Leader");
        body[208..212].copy_from_slice(&1u32.to_le_bytes());
        let messages = message::titanium(super::super::UPDATE_OPCODE, &body);
        assert!(matches!(messages.as_slice(), [
            Message::Event(WorldEvent::Raid(RaidUpdate::Leader { name })),
            Message::Event(WorldEvent::Raid(RaidUpdate::Leadership { ranks: Some(Ranks {main_assist: 1, mark_npc: 0}) })),
            Message::Event(WorldEvent::Raid(RaidUpdate::FindPcRank { rank: Some(0) })),
            Message::Event(WorldEvent::Raid(RaidUpdate::TargetsTargetRank { rank: Some(0) }))
        ] if name == "Leader"));
        body[..4].copy_from_slice(&14u32.to_le_bytes());
        assert!(matches!(
            message::titanium(super::super::UPDATE_OPCODE, &body[..387]).as_slice(),
            [
                Message::Event(WorldEvent::Raid(RaidUpdate::Leadership { ranks: None })),
                Message::Event(WorldEvent::Raid(RaidUpdate::FindPcRank { rank: None })),
                Message::Event(WorldEvent::Raid(RaidUpdate::TargetsTargetRank {
                    rank: None
                }))
            ]
        ));
        let mut unknown = request(Role::MainAssist, "Member").unwrap().body;
        unknown[..4].copy_from_slice(&5u32.to_le_bytes());
        assert!(matches!(
            message::titanium(OPCODE, &unknown).as_slice(),
            [Message::Event(WorldEvent::Raid(RaidUpdate::Delegation(
                Update { ability: 5, .. }
            )))]
        ));
        for (profile, expected) in [(vec![0; 19_592], Some(false)), (vec![0; 19_591], None)] {
            assert!(message::titanium(0x75df, &profile).iter().any(|message| matches!(message,
                Message::Event(WorldEvent::Raid(RaidUpdate::DelegationExpansion { enabled })) if *enabled == expected)));
        }
    }
}

#[cfg(test)]
mod malformed_delivery_tests {
    #[test]
    fn targets_target_rank_uses_raid_slot_twenty_nine_only_in_supported_banks() {
        use crate::{
            message::{self, Message},
            raid::{RaidUpdate, UPDATE_OPCODE},
            world::WorldEvent,
        };
        for action in [14u32, 30] {
            for (size, expected) in [(387, None), (388, Some(1)), (389, None)] {
                let mut body = vec![0; size];
                body[..4].copy_from_slice(&action.to_le_bytes());
                body[4..10].copy_from_slice(b"Leader");
                body[244] = 2;
                body[248] = 1;
                body[252] = 3;
                let messages = message::titanium(UPDATE_OPCODE, &body);
                assert!(matches!(
                    messages.last(),
                    Some(Message::Event(WorldEvent::Raid(RaidUpdate::TargetsTargetRank { rank })))
                        if *rank == expected
                ));
            }
        }
        for (opcode, kind, size) in [(UPDATE_OPCODE, 15u32, 472), (0x0844, 0, 320)] {
            let mut body = vec![0; size];
            body[..4].copy_from_slice(&kind.to_le_bytes());
            body[248] = 1;
            assert!(matches!(
                message::titanium(opcode, &body).as_slice(),
                [Message::Event(WorldEvent::Raid(RaidUpdate::Leadership {
                    ranks: None
                }))]
            ));
        }
    }

    #[test]
    fn raid_delegation_malformed_role_news_withdraws_authority_after_diagnostic() {
        use crate::{
            message::{self, Message},
            raid::{delegation, RaidUpdate},
            world::WorldEvent,
        };
        assert!(matches!(
            message::titanium(delegation::OPCODE, &[0; 91]).as_slice(),
            [
                Message::Unreadable { .. },
                Message::Event(WorldEvent::Raid(RaidUpdate::Leadership { ranks: None }))
            ]
        ));
    }
}

/// A pure eligibility refusal shared by rendering and session admission.
/// Freshness, selected-member identity and transport are separate checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Unavailable {
    /// This roster has not established its leader.
    UnknownLeader,
    /// The player is not the reported raid leader.
    NotLeader,
    /// The unique received roster falls outside native population bounds.
    Population,
    /// Admission expansion eligibility has not been received.
    UnknownExpansion,
    /// The known admission mask lacks the native required expansion.
    ExpansionDisabled,
    /// The effective bank or its native rank is unknown.
    UnknownRank,
    /// The known effective bank does not grant this delegation ability.
    RankMissing,
}
impl Unavailable {
    /// Shared local wording; this does not invent an original string ID.
    #[must_use]
    pub const fn reason(self) -> &'static str {
        match self {
            Self::UnknownLeader => "The current raid leader has not been reported.",
            Self::NotLeader => "Only the raid leader can delegate this raid role.",
            Self::Population => "Raid delegation requires 18 to 72 unique received raid members.",
            Self::UnknownExpansion => {
                "Raid delegation expansion eligibility has not been reported."
            }
            Self::ExpansionDisabled => "This admission does not enable raid leadership delegation.",
            Self::UnknownRank => "Effective raid delegation leadership has not been reported.",
            Self::RankMissing => "The effective raid leader lacks this delegation rank.",
        }
    }
}

/// Shared native Raid Assist/Mark button prerequisites. Empty names do not
/// contribute to population; ASCII case variants count as one received member.
/// This pure helper neither admits a command nor changes received role state.
///
/// # Errors
/// Returns the first missing or unknown native prerequisite.
pub fn eligibility<'a>(
    role: Role,
    player: &str,
    leader: Option<&str>,
    members: impl IntoIterator<Item = &'a str>,
    expansion: Option<bool>,
    ranks: Option<Ranks>,
) -> std::result::Result<(), Unavailable> {
    let leader = leader
        .filter(|name| !name.is_empty())
        .ok_or(Unavailable::UnknownLeader)?;
    if player.is_empty() || !leader.eq_ignore_ascii_case(player) {
        return Err(Unavailable::NotLeader);
    }
    if !(18..=72).contains(&member_count(members)) {
        return Err(Unavailable::Population);
    }
    match expansion {
        None => return Err(Unavailable::UnknownExpansion),
        Some(false) => return Err(Unavailable::ExpansionDisabled),
        Some(true) => {}
    }
    match ranks.and_then(|ranks| ranks.permits(role)) {
        None => Err(Unavailable::UnknownRank),
        Some(false) => Err(Unavailable::RankMissing),
        Some(true) => Ok(()),
    }
}

#[cfg(test)]
mod eligibility_tests {
    use super::*;
    #[test]
    fn raid_delegation_shared_eligibility_covers_both_roles_unique_names_and_native_bounds() {
        let roster: Vec<_> = (0..73).map(|index| format!("Member{index}")).collect();
        let names = |count: usize| roster.iter().take(count).map(String::as_str);
        let ranks = Some(Ranks {
            main_assist: 1,
            mark_npc: 3,
        });
        for role in [Role::MainAssist, Role::MarkNpc] {
            assert_eq!(
                eligibility(role, "Tester", Some("tEsTeR"), names(18), Some(true), ranks),
                Ok(())
            );
            assert_eq!(
                eligibility(role, "Tester", Some("Tester"), names(72), Some(true), ranks),
                Ok(())
            );
            for count in [0, 17, 73] {
                assert_eq!(
                    eligibility(
                        role,
                        "Tester",
                        Some("Tester"),
                        names(count),
                        Some(true),
                        ranks
                    ),
                    Err(Unavailable::Population)
                );
            }
            assert_eq!(
                eligibility(role, "Tester", None, names(18), Some(true), ranks),
                Err(Unavailable::UnknownLeader)
            );
            assert_eq!(
                eligibility(role, "Tester", Some("Other"), names(18), Some(true), ranks),
                Err(Unavailable::NotLeader)
            );
            assert_eq!(
                eligibility(role, "Tester", Some("Tester"), names(18), None, ranks),
                Err(Unavailable::UnknownExpansion)
            );
            assert_eq!(
                eligibility(
                    role,
                    "Tester",
                    Some("Tester"),
                    names(18),
                    Some(false),
                    ranks
                ),
                Err(Unavailable::ExpansionDisabled)
            );
            assert_eq!(
                eligibility(role, "Tester", Some("Tester"), names(18), Some(true), None),
                Err(Unavailable::UnknownRank)
            );
            assert_eq!(
                eligibility(
                    role,
                    "Tester",
                    Some("Tester"),
                    names(18),
                    Some(true),
                    Some(Ranks {
                        main_assist: 0,
                        mark_npc: 0
                    })
                ),
                Err(Unavailable::RankMissing)
            );
            assert_eq!(
                eligibility(
                    role,
                    "Tester",
                    Some("Tester"),
                    names(18),
                    Some(true),
                    Some(Ranks {
                        main_assist: 4,
                        mark_npc: 4
                    })
                ),
                Err(Unavailable::UnknownRank)
            );
        }
        let duplicate = names(17).chain(["MEMBER0", "member1", ""]);
        assert_eq!(
            eligibility(
                Role::MainAssist,
                "Tester",
                Some("Tester"),
                duplicate,
                Some(true),
                ranks
            ),
            Err(Unavailable::Population)
        );
    }
}

/// Bounded retained received assignments, shared by the SDK and host views.
/// Missing entries are not proof that the server has no delegate. Requests
/// never enter this reducer; only received updates and explicit lifecycle
/// invalidation may change it. Raw updates remain available independently.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Roles {
    entries: [[Option<Update>; SLOTS]; 2],
}
impl Roles {
    /// Reduce a received update using direct native indices. Unknown roles
    /// and out-of-range slots leave the bounded cache untouched. Unknown
    /// actions or zero entities never create a known assignment.
    pub fn receive(&mut self, update: &Update) {
        let (Some(role), Some(slot)) = (update.role(), update.cache_slot()) else {
            return;
        };
        let Some(cache) = self.entries.get_mut(role.index()) else {
            return;
        };
        for known in cache.iter_mut() {
            if known
                .as_ref()
                .is_some_and(|known| known.name.eq_ignore_ascii_case(&update.name))
            {
                *known = None;
            }
        }
        if let Some(known) = cache.get_mut(slot) {
            *known = (update.action == 0 && update.entity_id != 0 && !update.name.is_empty())
                .then(|| update.clone());
        }
    }

    /// Invalidate a removed member's retained assignments in both roles.
    pub fn remove_member(&mut self, member: &str) {
        for known in self.entries.iter_mut().flatten() {
            if known
                .as_ref()
                .is_some_and(|known| known.name.eq_ignore_ascii_case(member))
            {
                *known = None;
            }
        }
    }

    /// Withdraw all retained assignments; this does not assert a server clear.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// A retained received assignment at its exact raw native cache index.
    #[must_use]
    pub fn lookup(&self, role: Role, slot: u32) -> Option<&Update> {
        self.entries
            .get(role.index())?
            .get(usize::try_from(slot).ok()?)?
            .as_ref()
    }

    /// A retained received assignment for this canonical current roster name.
    /// Callers still own current roster and spawn-incarnation membership.
    #[must_use]
    pub fn for_member(&self, role: Role, member: &str) -> Option<&Update> {
        self.entries
            .get(role.index())?
            .iter()
            .flatten()
            .find(|update| update.name.eq_ignore_ascii_case(member))
    }

    /// All bounded known assignments; no unknown raw slot is normalized into it.
    pub fn assignments(&self) -> impl Iterator<Item = &Update> {
        self.entries.iter().flatten().filter_map(Option::as_ref)
    }
}

#[cfg(test)]
mod roles_tests {
    use super::*;
    #[test]
    fn raid_delegation_shared_roles_preserve_unknowns_raw_slots_and_received_lifetime() {
        let mut roles = Roles::default();
        let mut update = Update {
            ability: 3,
            slot: 0,
            action: 0,
            entity_id: 88,
            name: "Member".into(),
            unknown: [12, 16, 24],
        };
        roles.receive(&update);
        assert_eq!(roles.lookup(Role::MainAssist, 0), Some(&update));
        assert_eq!(roles.for_member(Role::MainAssist, "MEMBER"), Some(&update));
        update.slot = 1;
        roles.receive(&update);
        assert!(roles.lookup(Role::MainAssist, 0).is_none());
        assert_eq!(roles.lookup(Role::MainAssist, 1), Some(&update));
        let received = roles.clone();
        for slot in [3, u32::MAX] {
            update.slot = slot;
            roles.receive(&update);
            assert_eq!(roles, received);
        }
        update.slot = 0;
        update.ability = 5;
        roles.receive(&update);
        assert_eq!(roles, received);
        update.ability = 4;
        update.name = "Other".into();
        roles.receive(&update);
        assert!(roles.lookup(Role::MarkNpc, 0).is_some());
        update.ability = 3;
        update.slot = 1;
        update.name = "Member".into();
        update.action = 9;
        roles.receive(&update);
        assert!(roles.for_member(Role::MainAssist, "Member").is_none());
        assert!(roles.lookup(Role::MarkNpc, 0).is_some());
        update.action = 0;
        update.entity_id = 0;
        roles.receive(&update);
        assert!(roles.lookup(Role::MainAssist, 1).is_none());
        update.entity_id = 89;
        roles.receive(&update);
        update.action = 1;
        roles.receive(&update);
        assert!(roles.for_member(Role::MainAssist, "Member").is_none());
        roles.remove_member("oThEr");
        assert!(roles.assignments().next().is_none());
        update.action = 0;
        roles.receive(&update);
        roles.clear();
        assert!(roles.assignments().next().is_none());
    }
}
