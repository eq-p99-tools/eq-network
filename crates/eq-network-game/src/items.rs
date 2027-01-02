//! Item-link inspection and chat composition for Titanium and `EQMac`.
use crate::read::{between, half, rest, word};
use anyhow::{ensure, Context, Result};
use serde::Serialize;
use std::num::NonZeroU16;

pub(crate) mod owned;

/// Displayable numeric property from the server's item definition.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ItemStat {
    /// Stable property label.
    pub label: String,
    /// Signed value, preserving penalties.
    pub value: i32,
}
/// Raw attribute and resource modifiers from a static item definition.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct ItemBonuses {
    /// Raw strength modifier, before level restrictions and scaling.
    pub strength: i32,
    /// Raw stamina attribute modifier, not endurance.
    pub stamina: i32,
    /// Fire resistance from field 20 of the Titanium item string record.
    pub fire_resistance: Option<i32>,
    /// Cold resistance from field 16 of the Titanium item string record.
    pub cold_resistance: Option<i32>,
    /// Disease resistance from field 17 of the Titanium item string record.
    pub disease_resistance: Option<i32>,
    /// Poison resistance from field 18 of the Titanium item string record.
    pub poison_resistance: Option<i32>,
    /// Magic resistance from field 19 of the Titanium item string record.
    pub magic_resistance: Option<i32>,
    /// Armor class from field 30 of the Titanium item string record.
    pub armor_class: Option<i32>,
    /// Avoidance, an uncommon combat modifier apart from armor class, from
    /// field 70 of the Titanium item string record.
    pub avoidance: Option<i32>,
    /// Attack from field 113 of the Titanium item string record.
    pub attack: Option<i32>,
    /// What the item adds to one skill, None also when it adds nothing.
    pub skill_modifier: Option<SkillModifier>,
    /// Raw agility modifier.
    pub agility: i32,
    /// Raw dexterity modifier.
    pub dexterity: i32,
    /// Raw charisma modifier.
    pub charisma: i32,
    /// Raw intelligence modifier.
    pub intelligence: i32,
    /// Raw wisdom modifier.
    pub wisdom: i32,
    /// Raw HP capacity modifier.
    pub hit_points: i32,
    /// Raw mana capacity modifier.
    pub mana: i32,
    /// Raw endurance capacity modifier.
    pub endurance: i32,
}

/// An item's share of one skill, from the Titanium item string record. The
/// program adds the best worn one to a skill it works with (0x41ace9,
/// 0x5e3210).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct SkillModifier {
    /// The skill, field 34.
    pub skill: i32,
    /// Percent of the skill's value that it adds, field 32.
    pub percent: i32,
    /// The most it adds, field 33; zero or less is no limit.
    pub limit: i32,
}

impl ItemBonuses {
    /// Whether any decoded modifier is nonzero.
    #[must_use]
    pub fn has_modifiers(self) -> bool {
        let known = [
            self.fire_resistance,
            self.cold_resistance,
            self.disease_resistance,
            self.poison_resistance,
            self.magic_resistance,
            self.armor_class,
            self.avoidance,
            self.attack,
        ];
        known.into_iter().flatten().any(|value| value != 0)
            || self.skill_modifier.is_some()
            || Self {
                fire_resistance: None,
                cold_resistance: None,
                disease_resistance: None,
                poison_resistance: None,
                magic_resistance: None,
                armor_class: None,
                avoidance: None,
                attack: None,
                skill_modifier: None,
                ..self
            } != Self::default()
    }
}

/// Static restrictions and passive spell metadata needed when applying equipment bonuses.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct EquipmentRules {
    /// Minimum character level for this item's benefits.
    pub required_level: u32,
    /// Level below which a server may scale raw bonuses; zero means unspecified.
    pub recommended_level: u32,
    /// Passive effect metadata, absent when the definition has no worn spell.
    pub worn: Option<WornEffect>,
}

/// Server-supplied worn spell, retaining its type and both level fields.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct WornEffect {
    /// Spell ID resolved against the user's spell file.
    pub spell_id: u32,
    /// Raw item effect type; unknown types must not silently become passive effects.
    pub effect_type: u32,
    /// Worn effect's Level field, kept distinct from Level2.
    pub level: u32,
    /// Worn effect's Level2 field; interpretation depends on server rules.
    pub level2: u32,
}

/// An inspected item; augment/evolution fields are deliberately not surfaced.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ItemDetails {
    /// Base held model from a checked Titanium item `IDFile`. Received wear
    /// appearance can override this model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_held_model: Option<NonZeroU16>,
    /// None means equipment restrictions/passive effects were not decoded.
    pub equipment: Option<EquipmentRules>,
    /// Raw numeric modifiers; None means the definition has not supplied them.
    /// Effective equipment bonuses also depend on level and worn spell effects.
    pub bonuses: Option<ItemBonuses>,
    /// Server item ID.
    pub id: u32,
    /// Display name.
    pub name: String,
    /// Lore description.
    pub lore: String,
    /// Weight in tenths, without floating-point conversion.
    pub weight_tenths: u32,
    /// Equipment slot mask.
    pub slots: u32,
    /// Allowed class mask.
    pub classes: u32,
    /// Allowed race mask.
    pub races: u32,
    /// Applicable flags such as MAGIC and NO DROP.
    pub flags: Vec<String>,
    /// Nonzero supported statistics and effect IDs.
    pub stats: Vec<ItemStat>,
    /// The item's base value in copper, from which merchants price it; None
    /// where a generation's record is not checked.
    pub price: Option<u32>,
    /// The item's picture in the installed UI's item sheets; None where a
    /// generation's record is not checked.
    pub icon: Option<u32>,
}

impl ItemDetails {
    /// Whether the item changes whoever wears, eats or uses it: an
    /// attribute, resistance, capacity, armor class, regeneration, haste or
    /// spell effect. Level requirements and weapon properties change nothing.
    #[must_use]
    pub fn has_modifiers(&self) -> bool {
        const PROPERTIES: [&str; 5] = [
            "Required level",
            "Recommended level",
            "Delay",
            "Range",
            "Damage",
        ];
        self.bonuses.is_some_and(ItemBonuses::has_modifiers)
            || self
                .stats
                .iter()
                .any(|stat| !PROPERTIES.contains(&stat.label.as_str()))
    }
}

/// Build a 44-byte inspection request from the preserved 45-hex-digit link body.
///
/// # Errors
/// Rejects malformed links and the reserved quest say-link ID, which can send chat.
#[expect(
    clippy::indexing_slicing,
    reason = "seven words at constant offsets inside the 44 bytes this function sized"
)]
pub fn request(link: &str) -> Result<[u8; 44]> {
    ensure!(
        link.len() == 45 && link.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid Titanium item link"
    );
    let number = |start, end| u32::from_str_radix(&link[start..end], 16);
    let id = number(1, 6)?;
    ensure!(id != 0 && id != 0xfffff, "not an inspectable item link");
    let mut body = [0; 44];
    body[..4].copy_from_slice(&id.to_le_bytes());
    for i in 0..5 {
        body[4 + i * 4..8 + i * 4].copy_from_slice(&number(6 + i * 5, 11 + i * 5)?.to_le_bytes());
    }
    body[24..28].copy_from_slice(&number(37, 45)?.to_le_bytes());
    Ok(body)
}

/// `OP_ItemLinkResponse` on the `EQMac` wire: the client asking about a
/// linked item, and the server's answer (TAKP `patch_Mac.conf` 0x4264, its
/// bytes swapped).
pub const EQMAC_LINK_OPCODE: u16 = 0x6442;

/// Build `EQMac`'s 66-byte inspection request (`ItemViewRequest_Struct`)
/// from the preserved 7-character link body: an action digit, then the item
/// ID as six decimal digits (TAKP `common/say_link.cpp`). The request names
/// the item as 16 bits, then 64 bytes for its name, which TAKP does not read
/// and which stay zero (inferred: the official client's are unrecorded).
///
/// # Errors
/// Rejects malformed links and quest say-link IDs (above 0x8000), for which
/// TAKP has the player say the link's phrase.
pub fn eqmac_request(link: &str) -> Result<[u8; 66]> {
    ensure!(
        link.len() == 7
            && link
                .bytes()
                .next()
                .is_some_and(|byte| byte.is_ascii_hexdigit())
            && link.bytes().skip(1).all(|byte| byte.is_ascii_digit()),
        "invalid EQMac item link"
    );
    let id: u16 = link[1..].parse().context("invalid EQMac item link")?;
    ensure!(id != 0 && id < 0x8000, "not an inspectable item link");
    let mut body = [0; 66];
    body[..2].copy_from_slice(&id.to_le_bytes());
    Ok(body)
}

/// Wrap a received item's link body and label for an ordinary outbound chat message.
///
/// The body is retained verbatim. The label is the decoded display text, escaped
/// for chat markup. This function creates no link metadata from an item ID.
///
/// # Errors
/// Rejects mismatched dialects, non-item links, invalid labels and ID mismatches.
pub fn chat_link(dialect: crate::GameDialect, link: &crate::chat::ItemLink) -> Result<String> {
    let item_id = match dialect {
        crate::GameDialect::Titanium => {
            let inspected = request(&link.body)?;
            word(&inspected, 0)?
        }
        crate::GameDialect::EqMac => {
            let inspected = eqmac_request(&link.body)?;
            u32::from(half(&inspected, 0)?)
        }
        crate::GameDialect::Rof2 => anyhow::bail!("not built for RoF2 yet"),
    };
    ensure!(link.item_id == item_id, "item link ID mismatch");
    ensure!(
        !link.text.trim().is_empty()
            && !link.text.chars().any(|c| c.is_control() || c == '\u{fffd}'),
        "invalid item link label"
    );

    let mut encoded = String::with_capacity(link.body.len() + link.text.len() + 2);
    encoded.push('\x12');
    encoded.push_str(&link.body);
    for character in link.text.chars() {
        match character {
            '&' => encoded.push_str("&AMP;"),
            '<' => encoded.push_str("&LT;"),
            '>' => encoded.push_str("&GT;"),
            '"' => encoded.push_str("&QUOT;"),
            _ => encoded.push(character),
        }
    }
    encoded.push('\x12');
    Ok(encoded)
}

/// Decode `EQMac`'s answer to an inspection: the linked item's 360-byte
/// record.
///
/// # Errors
/// Rejects a record of another length and invalid item fields.
pub fn eqmac_response(body: &[u8]) -> Result<ItemDetails> {
    crate::inventory::eqmac_details(body)
}

/// Decode the root item in an `ItemPacketViewLink` response, using Titanium field order.
///
/// # Errors
/// Rejects other packet types, oversized/truncated definitions and invalid required fields.
pub fn response(body: &[u8]) -> Result<ItemDetails> {
    ensure!(
        body.len() >= 5 && body.len() <= 64 * 1024,
        "invalid item response length"
    );
    ensure!(
        between(body, 0, 4)? == [0; 4],
        "not an item-link view response"
    );
    let text = std::str::from_utf8(rest(body, 4)?).context("item definition is not UTF-8")?;
    let (instance, tail) = text.split_once('"').context("missing item definition")?;
    ensure!(
        instance.bytes().filter(|b| *b == b'|').count() == 11,
        "invalid item instance header"
    );
    let end = tail
        .find("\"|")
        .or_else(|| tail.find("\"\0"))
        .context("unterminated item definition")?;
    let fields: Vec<_> = tail[..end].split('|').collect();
    ensure!(fields.len() >= 159, "truncated Titanium item fields");
    definition(&fields)
}

/// Field `index` of an item's split text.
///
/// # Errors
/// Rejects a list that ends before the field.
pub(crate) fn field<'a>(fields: &[&'a str], index: usize) -> Result<&'a str> {
    fields
        .get(index)
        .copied()
        .context("truncated Titanium item fields")
}

/// Projects shared Titanium static fields for both link views and inventory instances.
pub(crate) fn definition(fields: &[&str]) -> Result<ItemDetails> {
    ensure!(fields.len() >= 159, "truncated Titanium item fields");
    let uint = |index: usize| -> Result<u32> {
        field(fields, index)?.parse().context("invalid item number")
    };
    let (name, lore) = (field(fields, 1)?, field(fields, 2)?);
    let mut flags = Vec::new();
    for (index, zero, name) in [
        (6, true, "NO RENT"),
        (7, true, "NO DROP"),
        (38, false, "MAGIC"),
    ] {
        if (uint(index)? == 0) == zero {
            flags.push(name.into());
        }
    }
    if lore.starts_with('*') {
        flags.push("LORE".into());
    }
    let mut stats = Vec::new();
    for (index, label) in [
        (16, "Cold"),
        (17, "Disease"),
        (18, "Poison"),
        (19, "Magic resist"),
        (20, "Fire"),
        (21, "STR"),
        (22, "STA"),
        (23, "AGI"),
        (24, "DEX"),
        (25, "CHA"),
        (26, "INT"),
        (27, "WIS"),
        (28, "HP"),
        (29, "Mana"),
        (30, "AC"),
        (40, "Required level"),
        (44, "Delay"),
        (45, "Recommended level"),
        (49, "Range"),
        (50, "Damage"),
        (114, "HP regen"),
        (115, "Mana regen"),
        (117, "Haste"),
        (134, "Click spell"),
        (139, "Proc spell"),
        (144, "Worn spell"),
        (149, "Focus spell"),
        (154, "Scroll spell"),
    ] {
        let value: i32 = field(fields, index)?.parse().context("invalid item stat")?;
        if value != 0 && !(index >= 134 && value == -1) {
            stats.push(ItemStat {
                label: label.into(),
                value,
            });
        }
    }
    let id = uint(4)?;
    ensure!(id != 0 && !name.is_empty(), "missing item identity");
    Ok(ItemDetails {
        base_held_model: base_held_model(field(fields, 3)?),
        equipment: Some(equipment_rules(fields)?),
        bonuses: Some(bonuses(fields)?),
        id,
        name: name.into(),
        lore: lore.into(),
        weight_tenths: uint(5)?,
        slots: uint(9)?,
        classes: uint(52)?,
        races: uint(53)?,
        flags,
        stats,
        price: Some(uint(10)?),
        icon: Some(uint(11)?),
    })
}

/// Reads a positive classic IT model number without making it an item requirement.
pub(crate) fn base_held_model(value: &str) -> Option<NonZeroU16> {
    let (prefix, number) = value.split_at_checked(2)?;
    if !prefix.eq_ignore_ascii_case("IT") || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    number.parse().ok()
}

/// Reads passive-effect metadata without interpreting its server-specific activation rules.
fn equipment_rules(fields: &[&str]) -> Result<EquipmentRules> {
    let value = |index: usize| {
        field(fields, index)?
            .parse::<u32>()
            .context("invalid equipment rule")
    };
    let spell = field(fields, 144)?
        .parse::<i32>()
        .context("invalid worn spell")?;
    ensure!(spell >= -1, "invalid worn spell sentinel");
    // Validate all supplied numeric fields even when the spell sentinel denotes no effect.
    let effect_type = value(145)?;
    let level2 = value(146)?;
    let level = value(147)?;
    Ok(EquipmentRules {
        required_level: value(40)?,
        recommended_level: value(45)?,
        worn: if spell > 0 {
            Some(WornEffect {
                spell_id: u32::try_from(spell)?,
                effect_type,
                level,
                level2,
            })
        } else {
            None
        },
    })
}

/// Decodes modifiers independently of display labels, preserving zero and penalties.
fn bonuses(fields: &[&str]) -> Result<ItemBonuses> {
    let value = |index: usize| {
        field(fields, index)?
            .parse::<i32>()
            .context("invalid item bonus")
    };
    Ok(ItemBonuses {
        strength: value(21)?,
        stamina: value(22)?,
        fire_resistance: Some(value(20)?),
        cold_resistance: Some(value(16)?),
        disease_resistance: Some(value(17)?),
        poison_resistance: Some(value(18)?),
        magic_resistance: Some(value(19)?),
        armor_class: Some(value(30)?),
        avoidance: Some(value(70)?),
        attack: Some(value(113)?),
        skill_modifier: Some(SkillModifier {
            skill: value(34)?,
            percent: value(32)?,
            limit: value(33)?,
        })
        .filter(|modifier| modifier.percent != 0),
        agility: value(23)?,
        dexterity: value(24)?,
        charisma: value(25)?,
        intelligence: value(26)?,
        wisdom: value(27)?,
        hit_points: value(28)?,
        mana: value(29)?,
        endurance: value(111)?,
    })
}

/// What the player does with an item outside their inventory's moves.
/// Each arrives under one [`Stamp`](crate::stamp::Stamp) in a
/// [`Stamped`](crate::stamp::Stamped) envelope. Reading and picking up grow
/// stale with age; inspecting a link never does.
#[derive(Clone, Debug, PartialEq)]
pub enum ItemCommand {
    /// Inspect a preserved item link in the active zone session.
    InspectLink {
        /// Exact hexadecimal link header received in chat.
        link_body: String,
    },
    /// Read the book or note in an inventory slot.
    Read {
        /// Worker revision at selection, for an intervening pending move.
        revision: u64,
        /// Exact readable item and container observed at selection.
        selection: Box<crate::books::ReadSelection>,
    },
    /// Pick up a nearby item lying on the ground; it arrives on the cursor.
    PickUp {
        /// Object from this zone's server-provided table.
        drop_id: u32,
    },
}

impl ItemCommand {
    /// Whether the command grows stale with age. Every command is named, so
    /// a new one must choose.
    #[must_use]
    pub const fn expires(&self) -> bool {
        match self {
            Self::Read { .. } | Self::PickUp { .. } => true,
            Self::InspectLink { .. } => false,
        }
    }

    /// The command's name, without any payload, for diagnostics.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::InspectLink { .. } => "InspectItem",
            Self::Read { .. } => "ReadItem",
            Self::PickUp { .. } => "PickUp",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        chat::{encode_outbound_for, parse_for, ItemLink, OutboundChat},
        GameDialect,
    };

    fn received_link(body: &str, item_id: u32, label: &str) -> ItemLink {
        ItemLink {
            body: body.into(),
            text: label.into(),
            item_id,
            start: 0,
            end: 0,
            text_start: 0,
            text_end: label.len(),
        }
    }

    #[test]
    fn received_link_bodies_round_trip_through_each_outbound_channel_layout() {
        let titanium_body = format!("00002a{:031X}aBcD0123", 0);
        for (dialect, body, opcode) in [
            (GameDialect::Titanium, titanium_body.as_str(), 0x1004),
            (GameDialect::EqMac, "1000042", 0x0741),
        ] {
            let received = received_link(body, 42, "<Épée &PCT; 95%>");
            let formatted = chat_link(dialect, &received).unwrap();
            assert_eq!(&formatted[1..=body.len()], body);
            let message = OutboundChat::Tell {
                recipient: "Recipient".into(),
                message: format!("See {formatted} please"),
            };
            let bytes = encode_outbound_for(dialect, &message, "Example").unwrap();
            let event = parse_for(dialect, opcode, &bytes, false).unwrap().unwrap();
            assert_eq!(event.target.as_deref(), Some("Recipient"));
            let message = event.message.unwrap();
            assert_eq!(message.text, "See <Épée &PCT; 95%> please");
            assert_eq!(message.item_links.len(), 1);
            assert_eq!(message.item_links[0].item_id, 42);
            assert_eq!(message.item_links[0].body, body);
        }
    }

    #[test]
    fn composing_rejects_cross_dialect_links_quest_links_and_unsafe_labels() {
        let mut link = received_link("1000042", 42, "Example");
        assert!(chat_link(GameDialect::Titanium, &link).is_err());
        link.item_id = 41;
        assert!(chat_link(GameDialect::EqMac, &link).is_err());
        link.item_id = 42;
        link.text = "Bad\x12Label".into();
        assert!(chat_link(GameDialect::EqMac, &link).is_err());
        let quest = received_link("1032769", 32769, "Quest");
        assert!(chat_link(GameDialect::EqMac, &quest).is_err());
        let quest = received_link(&format!("0FFFFF{:039X}", 0), 0xfffff, "Quest");
        assert!(chat_link(GameDialect::Titanium, &quest).is_err());
    }
    #[test]
    fn modifiers_are_what_an_item_changes_not_what_it_requires() {
        let mut fields = vec!["0"; 159];
        fields[1] = "Synthetic ration";
        fields[4] = "42";
        fields[40] = "5";
        fields[134] = "-1";
        let plain = definition(&fields).unwrap();
        assert!(!plain.has_modifiers(), "{:?}", plain.stats);
        for (index, value) in [
            (25, "1"),
            (16, "-2"),
            (20, "-2"),
            (111, "5"),
            (134, "7"),
            (117, "3"),
        ] {
            let mut fields = fields.clone();
            fields[index] = value;
            assert!(
                definition(&fields).unwrap().has_modifiers(),
                "field {index}"
            );
        }
    }

    #[test]
    fn equipment_metadata_distinguishes_levels_and_validates_effect_sentinels() {
        let mut fields = vec!["0"; 159];
        fields[1] = "Synthetic equipment";
        fields[4] = "42";
        fields[40] = "20";
        fields[45] = "35";
        fields[144] = "123";
        fields[145] = "2";
        fields[146] = "25";
        fields[147] = "30";
        assert_eq!(
            definition(&fields).unwrap().equipment,
            Some(EquipmentRules {
                required_level: 20,
                recommended_level: 35,
                worn: Some(WornEffect {
                    spell_id: 123,
                    effect_type: 2,
                    level: 30,
                    level2: 25
                }),
            })
        );
        for sentinel in ["0", "-1"] {
            fields[144] = sentinel;
            assert!(definition(&fields)
                .unwrap()
                .equipment
                .unwrap()
                .worn
                .is_none());
        }
        fields[144] = "-2";
        assert!(definition(&fields).is_err());
        fields[144] = "0";
        for index in [40, 45, 145, 146, 147] {
            let old = fields[index];
            fields[index] = "bad";
            assert!(definition(&fields).is_err());
            fields[index] = old;
        }
    }
    #[test]
    fn typed_bonuses_preserve_zero_penalties_and_distinct_resource_fields() {
        let mut fields = vec!["0"; 160];
        fields[1] = "Synthetic equipment";
        fields[4] = "123";
        for (index, value) in [
            (16, "12"),
            (17, "13"),
            (18, "14"),
            (19, "-15"),
            (30, "16"),
            (70, "17"),
            (113, "18"),
            (32, "10"),
            (33, "25"),
            (34, "36"),
            (20, "-2"),
            (21, "-3"),
            (22, "4"),
            (23, "5"),
            (24, "6"),
            (25, "7"),
            (26, "8"),
            (27, "9"),
            (28, "10"),
            (29, "0"),
            (111, "-11"),
        ] {
            fields[index] = value;
        }
        assert_eq!(
            definition(&fields).unwrap().bonuses,
            Some(ItemBonuses {
                strength: -3,
                stamina: 4,
                fire_resistance: Some(-2),
                cold_resistance: Some(12),
                disease_resistance: Some(13),
                poison_resistance: Some(14),
                magic_resistance: Some(-15),
                armor_class: Some(16),
                avoidance: Some(17),
                attack: Some(18),
                skill_modifier: Some(SkillModifier {
                    skill: 36,
                    percent: 10,
                    limit: 25,
                }),
                agility: 5,
                dexterity: 6,
                charisma: 7,
                intelligence: 8,
                wisdom: 9,
                hit_points: 10,
                mana: 0,
                endurance: -11,
            })
        );
        fields[111] = "invalid";
        assert!(definition(&fields).is_err());
        fields[111] = "2147483648";
        assert!(definition(&fields).is_err());
        assert!(definition(&fields[..111]).is_err());
    }
    #[test]
    fn eqmac_inspection_names_the_item_and_never_a_say_link() {
        let body = eqmac_request("0001234").unwrap();
        assert_eq!(&body[..2], &1234u16.to_le_bytes());
        assert_eq!(body[2..], [0; 64]);
        assert_eq!(&eqmac_request("0032767").unwrap()[..2], &[0xff, 0x7f]);
        // Say links, no item, IDs beyond 16 bits and malformed bodies.
        for link in [
            "0032768", "0032769", "0049153", "0000000", "0999999", "000123", "00012a4", "x001234",
        ] {
            assert!(eqmac_request(link).is_err(), "{link}");
        }
        // The answer is the item's own record.
        assert!(eqmac_response(&[0; 12]).is_err());
    }

    #[test]
    fn inspection_preserves_hash_and_rejects_quest_actions() {
        let link = format!("0{:05X}{}1234ABCD", 42, "0".repeat(31));
        let body = request(&link).unwrap();
        assert_eq!(&body[..4], &42u32.to_le_bytes());
        assert_eq!(&body[24..28], &0x1234_abcd_u32.to_le_bytes());
        assert!(request(&format!("0FFFFF{}", "0".repeat(39))).is_err());
        assert!(request("broken").is_err());
    }
    #[test]
    fn item_stats_preserve_negative_values_and_reject_truncation() {
        let mut fields = vec!["0".to_owned(); 160];
        fields[1] = "Synthetic blade".into();
        fields[4] = "42".into();
        fields[5] = "25".into();
        fields[10] = "1250".into();
        fields[11] = "640".into();
        fields[21] = "-3".into();
        fields[50] = "9".into();
        let mut body = vec![0; 4];
        body.extend(format!("{}\"{}\"||||||||||\0", "0|".repeat(11), fields.join("|")).bytes());
        let item = response(&body).unwrap();
        assert_eq!(item.id, 42);
        assert!(item.stats.iter().any(|s| s.label == "STR" && s.value == -3));
        // A linked item carries its price and its picture too.
        assert_eq!((item.price, item.icon), (Some(1250), Some(640)));
        assert!(response(&body[..40]).is_err());
        body[0] = 0x69;
        assert!(response(&body).is_err());
    }
}
