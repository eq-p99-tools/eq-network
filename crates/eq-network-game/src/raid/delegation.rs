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
    if body.len() != 388 {
        return None;
    }
    Some(Ranks {
        main_assist: read::word(body, 132 + 19 * 4).ok()?,
        mark_npc: read::word(body, 132 + 20 * 4).ok()?,
    })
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
            Message::Event(WorldEvent::Raid(RaidUpdate::Leadership { ranks: Some(Ranks {main_assist: 1, mark_npc: 0}) }))
        ] if name == "Leader"));
        body[..4].copy_from_slice(&14u32.to_le_bytes());
        assert!(matches!(
            message::titanium(super::super::UPDATE_OPCODE, &body[..387]).as_slice(),
            [Message::Event(WorldEvent::Raid(RaidUpdate::Leadership {
                ranks: None
            }))]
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

/// Known server rejection strings only; parsing a line never confirms a role.
/// The retained EQEmu helpers use 8782/8783 for full delegate caches and
/// 5082 with the selected name when that member is not in this raid.
#[must_use]
pub fn refusal(opcode: u16, body: &[u8]) -> Option<(Option<Role>, Option<String>)> {
    let id = match opcode {
        0x673c if body.len() == 12 => read::word(body, 0).ok()?,
        crate::spells::TITANIUM_FORMATTED_OPCODE if body.len() >= 12 => read::word(body, 4).ok()?,
        _ => return None,
    };
    match id {
        8782 => Some((Some(Role::MainAssist), None)),
        8783 => Some((Some(Role::MarkNpc), None)),
        5082 if opcode == crate::spells::TITANIUM_FORMATTED_OPCODE && body.last() == Some(&0) => {
            let line = crate::chat::parse_for(crate::GameDialect::Titanium, opcode, body, false)
                .ok()??;
            let mut args = line.arguments?.into_iter();
            let member = args.next()?.text;
            (!member.is_empty()).then_some((None, Some(member)))
        }
        _ => None,
    }
}

#[cfg(test)]
mod refusal_tests {
    use super::*;
    #[test]
    fn raid_delegation_rejection_identity_does_not_use_unrelated_or_unterminated_chat() {
        use crate::message::{self, Message};
        for (id, role) in [(8782u32, Role::MainAssist), (8783, Role::MarkNpc)] {
            let mut body = vec![0; 12];
            body[..4].copy_from_slice(&id.to_le_bytes());
            assert_eq!(refusal(0x673c, &body), Some((Some(role), None)));
            assert!(matches!(message::titanium(0x673c, &body).as_slice(),
                [Message::RaidDelegationRefused { role: Some(received), member: None }] if *received == role));
            assert_eq!(refusal(0x673c, &body[..11]), None);
        }
        let mut formatted = vec![0; 12];
        formatted[4..8].copy_from_slice(&5082u32.to_le_bytes());
        formatted.extend(b"Member\0");
        assert_eq!(
            refusal(crate::spells::TITANIUM_FORMATTED_OPCODE, &formatted),
            Some((None, Some("Member".into())))
        );
        formatted.pop();
        assert_eq!(
            refusal(crate::spells::TITANIUM_FORMATTED_OPCODE, &formatted),
            None
        );
        assert_eq!(refusal(0x673c, &[0; 12]), None);
    }
}
