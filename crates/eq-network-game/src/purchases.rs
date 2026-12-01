//! Stock Titanium `EQEmu` point-purchase messages. A catalog and a balance
//! update carry no transaction identifier, so neither is a purchase receipt.
use crate::read::{between, rest};
use std::collections::BTreeSet;

use anyhow::{ensure, Context, Result};
use serde::Serialize;

use crate::command::EncodedCommand;

/// Opens the stock adventure merchant catalog.
pub const ADVENTURE_REQUEST: u16 = 0x0950;
/// An unkeyed stock adventure merchant catalog.
pub const ADVENTURE_CATALOG: u16 = 0x4416;
/// Submits an adventure purchase.
pub const ADVENTURE_BUY: u16 = 0x413d;
/// Replaces observed adventure balances.
pub const ADVENTURE_POINTS: u16 = 0x420a;
/// Submits a leadership ability purchase.
pub const LEADERSHIP_BUY: u16 = 0x17bf;
/// Updates one ability and its pool after purchase.
pub const LEADERSHIP_RANK: u16 = 0x07f1;
/// Reports both leadership point pools.
pub const LEADERSHIP_POINTS: u16 = 0x596e;
/// Clears owned ranks.
pub const LEADERSHIP_CLEAR: u16 = 0x7416;

/// Spawn class reserved for `LDoN` point merchants.
pub const ADVENTURE_MERCHANT_CLASS: u8 = 61;

/// One server-listed adventure purchase.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AdventureOffer {
    /// Server item definition ID.
    pub item: u32,
    /// Name supplied in this offer.
    pub name: String,
    /// Price in adventure points.
    pub cost: u32,
    /// Zero denotes no individual theme requirement.
    pub theme: u8,
}

/// A catalog correlated to the worker's single outstanding request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AdventureCatalog {
    /// Source merchant spawn.
    pub merchant: u16,
    /// Admission-local catalog generation.
    pub revision: u64,
    /// Buyable entries in server order.
    pub offers: Vec<AdventureOffer>,
}

/// The total followed by the five theme amounts, Guk through Takish.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct AdventurePoints(pub [u32; 6]);

impl AdventurePoints {
    /// Checks both the total and, when required, the offer's theme balance.
    #[must_use]
    pub fn covers(self, offer: &AdventureOffer) -> bool {
        self.0[0] >= offer.cost
            && (offer.theme == 0
                || self
                    .0
                    .get(usize::from(offer.theme))
                    .is_some_and(|total| *total >= offer.cost))
    }
}

/// Received 32-entry rank table or its incremental updates.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Update {
    /// The latest adventure balance, or a withdrawn observation.
    AdventurePoints(Option<AdventurePoints>),
    /// Group and raid unspent points, in that order.
    LeadershipPoints(Option<[u32; 2]>),
    /// All owned ability ranks, keyed by ability ID.
    LeadershipRanks(Option<[u8; 32]>),
    /// One new owned rank and the balance reported with it.
    LeadershipRank {
        /// Ability ID.
        ability: u8,
        /// New acquired rank.
        rank: u8,
        /// Unspent points in that ability's pool.
        remaining: u32,
    },
    /// Opens or clears the current adventure offers.
    AdventureCatalog(Option<AdventureCatalog>),
    /// Received the selected item and the matching new point balance.
    AdventureReceived(u32),
    /// The named request produced no trustworthy completion facts.
    NoAnswer(Action),
    /// The worker refused a request before putting it on the wire.
    Refused(Action, String),
}

/// Parsed wire facts awaiting admission or correlation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Message {
    /// Direct received replacement or update.
    Update(Update),
    /// The reply names no merchant. The worker owns request correlation.
    Catalog(Option<Vec<AdventureOffer>>),
}

/// One admission-scoped point-purchase command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Action {
    /// Request a server catalog for this spawn.
    OpenAdventure {
        /// Visible NPC spawn ID.
        merchant: u16,
    },
    /// Buy one unit from the exact received current offer.
    BuyAdventure {
        /// Visible NPC spawn ID.
        merchant: u16,
        /// Received catalog generation.
        revision: u64,
        /// Selected item ID.
        item: u32,
        /// Offered point price.
        cost: u32,
    },
    /// Buy the next rank of this precise ability.
    TrainLeadership {
        /// Selected ability ID.
        ability: u8,
        /// Current owned rank at confirmation.
        rank: u8,
        /// Price of the next rank.
        cost: u8,
    },
}

/// The next-rank cost of each ability the Titanium Leadership window lists,
/// keyed by the Titanium table ids it sends (eqgame.exe 0x4b5085: current
/// rank times step plus base). Ids without a row are excluded: 2 and 18 are
/// hidden table entries, and Delegate Main Assist is 3 (group) and 19
/// (raid). `EQEmu` takes these ids as sent and charges from its own table.
#[must_use]
pub fn leadership_cost(ability: u8, rank: u8) -> Option<u8> {
    let costs: &[u8] = match ability {
        0 => &[1, 2, 3],
        1 => &[2],
        3 | 4 | 13 | 17 => &[4],
        6 => &[4, 6],
        8 => &[6],
        9 => &[4, 5, 6, 7, 8],
        10..=12 => &[4, 6, 8],
        14 => &[7],
        16 => &[5, 6, 7],
        19 => &[6, 7, 8],
        20 => &[6, 6, 6],
        23 => &[8],
        24 => &[6, 7, 8, 9, 10],
        25..=27 => &[6, 8, 10],
        28 => &[5],
        29 => &[9],
        _ => return None,
    };
    costs.get(usize::from(rank)).copied()
}

/// The Titanium window requires Mark NPC before Delegate Mark NPC.
#[must_use]
pub fn leadership_prerequisite(ability: u8, ranks: &[u8; 32]) -> bool {
    match ability {
        4 => ranks[0] >= 1,
        20 => ranks[16] >= 1,
        _ => true,
    }
}

fn word(body: &[u8], at: usize) -> Option<u32> {
    crate::read::word(body, at).ok()
}

fn nonnegative(value: u32) -> Option<u32> {
    (value <= 2_147_483_647).then_some(value)
}

/// Read only full, canonical Titanium profiles. The three independent
/// facts are replaced together even if a profile cannot be read.
#[must_use]
pub fn titanium_profile(body: &[u8]) -> [Update; 3] {
    let data = (body.len() == 19_592).then_some(body);
    let adventure = data.and_then(|body| {
        let words = [14_416, 14_396, 14_400, 14_404, 14_408, 14_412];
        let mut points = [0; 6];
        for (value, at) in points.iter_mut().zip(words) {
            *value = nonnegative(word(body, at)?)?;
        }
        Some(AdventurePoints(points))
    });
    let points = data.and_then(|body| Some([word(body, 14_636)?, word(body, 14_640)?]));
    let ranks = data.and_then(|body| {
        let mut ranks = [0; 32];
        for (index, rank) in ranks.iter_mut().enumerate() {
            *rank = u8::try_from(word(body, 14_644 + 4 * index)?).ok()?;
            if *rank > 5 {
                return None;
            }
        }
        Some(ranks)
    });
    [
        Update::AdventurePoints(adventure),
        Update::LeadershipPoints(points),
        Update::LeadershipRanks(ranks),
    ]
}

/// The retained stock `EQEmu` writer NUL-terminates after the last emitted
/// byte and may truncate the final classes field. Classes and races are
/// display metadata, not purchase authority; the server checks eligibility.
fn catalog(body: &[u8]) -> Option<Vec<AdventureOffer>> {
    let (&count, data) = body.split_first()?;
    let end = data.iter().position(|&b| b == 0)?;
    if rest(data, end).ok()?.iter().any(|&b| b != 0) {
        return None;
    }
    if count == 0 {
        return (end == 0).then(Vec::new);
    }
    let data = std::str::from_utf8(between(data, 0, end).ok()?)
        .ok()?
        .strip_prefix('^')?;
    let mut ids = BTreeSet::new();
    let offers = data
        .split('^')
        .map(|row| {
            let [name, item, cost, theme, stack, lore, races, classes] =
                row.split('|').collect::<Vec<_>>().try_into().ok()?;
            let item = item.parse().ok().filter(|id| *id != 0 && ids.insert(*id))?;
            let cost: i32 = cost.parse().ok()?;
            let theme = theme.parse().ok().filter(|&theme| theme <= 5)?;
            if name.is_empty()
                || name.len() > 127
                || name.chars().any(char::is_control)
                || !matches!(stack, "0" | "1")
                || !matches!(lore, "0" | "1")
                || races.parse::<u32>().is_err()
                || !classes.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            Some(u32::try_from(cost).ok().map(|cost| AdventureOffer {
                item,
                name: name.to_owned(),
                cost,
                theme,
            }))
        })
        .collect::<Option<Vec<_>>>()?;
    (offers.len() == usize::from(count)).then(|| offers.into_iter().flatten().collect())
}

/// Recognized packets. A malformed replacement withdraws its older facts.
#[must_use]
pub fn titanium(opcode: u16, body: &[u8]) -> Option<Message> {
    let update = match opcode {
        ADVENTURE_CATALOG => return Some(Message::Catalog(catalog(body))),
        ADVENTURE_POINTS => {
            let points = (body.len() == 140).then(|| {
                AdventurePoints(std::array::from_fn(|index| {
                    word(body, [0, 56, 76, 96, 116, 136][index]).unwrap_or_default()
                }))
            });
            Update::AdventurePoints(points)
        }
        LEADERSHIP_POINTS => Update::LeadershipPoints((body.len() == 28).then(|| {
            [
                word(body, 8).unwrap_or_default(),
                word(body, 24).unwrap_or_default(),
            ]
        })),
        LEADERSHIP_CLEAR => Update::LeadershipRanks(body.is_empty().then_some([0; 32])),
        LEADERSHIP_RANK => {
            if let Some((ability, rank)) = (body.len() == 12)
                .then(|| word(body, 0).zip(word(body, 4)))
                .flatten()
                .filter(|&(ability, rank)| ability < 32 && rank <= 5)
            {
                Update::LeadershipRank {
                    ability: u8::try_from(ability).ok()?,
                    rank: u8::try_from(rank).ok()?,
                    remaining: word(body, 8)?,
                }
            } else {
                Update::LeadershipRanks(None)
            }
        }
        _ => return None,
    };
    Some(Message::Update(update))
}

/// Encode one vetted Titanium point-purchase command.
///
/// # Errors
/// Refuses invalid IDs. The worker checks admission, offer and affordability.
pub fn titanium_request(action: Action) -> Result<EncodedCommand> {
    let (opcode, body) = match action {
        Action::OpenAdventure { merchant } => {
            ensure!(merchant != 0, "missing adventure merchant");
            (ADVENTURE_REQUEST, words([1, u32::from(merchant)]))
        }
        Action::BuyAdventure {
            merchant,
            item,
            cost,
            ..
        } => {
            ensure!(
                merchant != 0 && item != 0,
                "missing adventure merchant or item"
            );
            (ADVENTURE_BUY, words([1, u32::from(merchant), item, cost]))
        }
        Action::TrainLeadership {
            ability,
            rank,
            cost,
        } => {
            ensure!(
                leadership_cost(ability, rank).context("unknown leadership rank")? == cost,
                "leadership price changed"
            );
            (LEADERSHIP_BUY, words([u32::from(ability)]))
        }
    };
    Ok(EncodedCommand { opcode, body })
}

fn words<const N: usize>(words: [u32; N]) -> Vec<u8> {
    words.into_iter().flat_map(u32::to_le_bytes).collect()
}

/// What the player asks of an adventure merchant's point catalog. It
/// arrives under one [`Stamp`](crate::stamp::Stamp) in a
/// [`Stamped`](crate::stamp::Stamped) envelope, and never grows stale with
/// age.
#[derive(Clone, Debug, PartialEq)]
pub enum PurchaseCommand {
    /// An adventure catalog or rank/item purchase request.
    Points {
        /// The specific offer or catalog to request.
        action: Action,
    },
}

impl PurchaseCommand {
    /// The command's name, without any payload, for diagnostics.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Points { .. } => "PointPurchase",
        }
    }
}

/// What became of a point purchase, for one admission in an
/// [`Admitted`](crate::stamp::Admitted) envelope.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum PurchaseAnswer {
    /// An admission-scoped point-purchase update from the worker.
    Points {
        /// The observed state or request outcome.
        update: Update,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stock_adventure_catalog_accepts_the_wire_writer_and_refuses_duplicates() {
        let mut body = b"\x01^Traveler's Hat|25|17|2|0|0|65535|\0\0".to_vec();
        let Some(Message::Catalog(Some(offers))) = titanium(ADVENTURE_CATALOG, &body) else {
            panic!("valid stock catalog did not decode");
        };
        assert_eq!(
            offers,
            [AdventureOffer {
                item: 25,
                name: "Traveler's Hat".to_owned(),
                cost: 17,
                theme: 2
            }]
        );
        body[0] = 2;
        assert_eq!(
            titanium(ADVENTURE_CATALOG, &body),
            Some(Message::Catalog(None))
        );
        assert_eq!(
            titanium(
                ADVENTURE_CATALOG,
                b"\x02^Hat|25|17|2|0|0|1|1^Cap|25|20|0|0|0|1|1\0"
            ),
            Some(Message::Catalog(None))
        );
    }

    #[test]
    fn purchase_bodies_distinguish_ldon_and_exact_leadership_ids() {
        let buy = titanium_request(Action::BuyAdventure {
            merchant: 74,
            revision: 20,
            item: 111,
            cost: 1,
        })
        .unwrap();
        assert_eq!(
            (buy.opcode, buy.body),
            (ADVENTURE_BUY, words([1, 74, 111, 1]))
        );
        let train = titanium_request(Action::TrainLeadership {
            ability: 16,
            rank: 0,
            cost: 5,
        })
        .unwrap();
        assert_eq!((train.opcode, train.body), (LEADERSHIP_BUY, words([16])));
        assert!(titanium_request(Action::TrainLeadership {
            ability: 16,
            rank: 0,
            cost: 1
        })
        .is_err());
    }

    /// Delegate Main Assist is Titanium id 3 (group) and 19 (raid); 2 and 18
    /// are hidden table entries the window never lists or sends.
    #[test]
    fn delegate_main_assist_uses_the_titanium_ids() {
        assert_eq!(leadership_cost(3, 0), Some(4));
        assert_eq!(leadership_cost(3, 1), None);
        assert_eq!(
            [0, 1, 2, 3].map(|rank| leadership_cost(19, rank)),
            [Some(6), Some(7), Some(8), None]
        );
        assert_eq!(leadership_cost(2, 0), None);
        assert_eq!(leadership_cost(18, 0), None);
        let train = titanium_request(Action::TrainLeadership {
            ability: 3,
            rank: 0,
            cost: 4,
        })
        .unwrap();
        assert_eq!((train.opcode, train.body), (LEADERSHIP_BUY, words([3])));
        assert!(titanium_request(Action::TrainLeadership {
            ability: 2,
            rank: 0,
            cost: 4
        })
        .is_err());
    }
}
