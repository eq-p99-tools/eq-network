//! Titanium Find Person transport for the explicitly selected Raid member.
//! Geometry contains no request token or member identity and is never an ACK.
use crate::{command::EncodedCommand, read, world::Position};
use anyhow::{ensure, Result};
use serde::Serialize;

/// Titanium `OP_FindPersonRequest`; not the numerically equal Mac feedback opcode.
pub const REQUEST_OPCODE: u16 = 0x3c41;
/// Titanium `OP_FindPersonReply`.
pub const REPLY_OPCODE: u16 = 0x5711;
/// Local raw-row resource bound, not a native or server path-length guarantee.
pub const MAX_ROWS: usize = 4096;

/// One raw Find Person coordinate triple, in its native y/x/z order.
/// These are EQ protocol coordinates, not renderer axes.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Point {
    /// EQ Y coordinate, first on wire.
    pub y: f32,
    /// EQ X coordinate, second on wire.
    pub x: f32,
    /// EQ height, third on wire.
    pub z: f32,
}
impl Point {
    /// Explicit conversion from the SDK's received EQ coordinates. A renderer
    /// must separately convert its own axes instead of copying world X/Y here.
    #[must_use]
    pub const fn from_eq_position(position: Position) -> Self {
        Self {
            y: position.y,
            x: position.x,
            z: position.z,
        }
    }

    /// Whether all three raw EQ coordinates are finite.
    #[must_use]
    pub fn is_finite(self) -> bool {
        self.y.is_finite() && self.x.is_finite() && self.z.is_finite()
    }

    fn read(body: &[u8]) -> Result<Self> {
        let point = Self {
            y: read::float(body, 0)?,
            x: read::float(body, 4)?,
            z: read::float(body, 8)?,
        };
        ensure!(point.is_finite(), "nonfinite Find Person coordinate");
        Ok(point)
    }
}

/// Unattributed incoming geometry. No variant carries a selected member,
/// request ID, transmitted target, success verdict or route-following command.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum Geometry {
    /// Usable destination followed by the remaining rows in exact wire order.
    Path {
        /// First raw triple; never reinterpret it as the player's start.
        destination: Point,
        /// All remaining triples, retaining duplicates and their raw order.
        points: Vec<Point>,
    },
    /// A structurally valid reply with fewer than two triples, as the native
    /// receiver clears its display. This does not identify a failed request.
    NoPath,
    /// Local invalidation of malformed/unreadable received geometry; not a
    /// server no-path verdict. The transport adapter owns its diagnostic.
    Unknown,
}

/// Encode the selected same-zone entity after the session has established
/// Raid eligibility and current member/incarnation. This codec grants none.
/// Bytes2..3 are deterministically zeroed for `EQEmu`'s uint32 ID reader; only
/// the native low16 store is proved, so zero upper bits are compatibility policy.
///
/// This is not guaranteed to be a visual-only server operation: `EQEmu` can
/// warp to a trader/buyer when Find pathing is disabled and its Bazaar warp
/// rule is enabled. Callers must retain that deployment-specific boundary.
///
/// # Errors
/// Rejects an absent entity and nonfinite local coordinates.
pub fn request(spawn_id: u16, from: Point) -> Result<EncodedCommand> {
    ensure!(spawn_id != 0, "Find PC requires a current selected entity");
    ensure!(
        from.is_finite(),
        "Find PC requires finite local coordinates"
    );
    let mut body = Vec::with_capacity(16);
    body.extend(u32::from(spawn_id).to_le_bytes());
    for value in [from.y, from.x, from.z] {
        body.extend(value.to_le_bytes());
    }
    Ok(EncodedCommand {
        opcode: REQUEST_OPCODE,
        body,
    })
}

/// Decode raw ordered geometry without correlating it to a local request.
///
/// # Errors
/// Rejects partial triples, nonfinite values and the local resource bound.
pub fn decode(body: &[u8]) -> Result<Geometry> {
    ensure!(body.len().is_multiple_of(12), "partial Find Person triple");
    ensure!(
        body.len() / 12 <= MAX_ROWS,
        "Find Person geometry exceeds local row bound"
    );
    let mut rows = body.as_chunks::<12>().0.iter().map(|row| Point::read(row));
    let Some(destination) = rows.next().transpose()? else {
        return Ok(Geometry::NoPath);
    };
    let points: Vec<_> = rows.collect::<Result<_>>()?;
    if points.is_empty() {
        Ok(Geometry::NoPath)
    } else {
        Ok(Geometry::Path {
            destination,
            points,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(y: f32, x: f32, z: f32) -> Vec<u8> {
        [y, x, z].into_iter().flat_map(f32::to_le_bytes).collect()
    }
    #[test]
    fn raid_find_pc_request_uses_explicit_eq_axes_and_deterministic_upper_id_policy() {
        let from = Point::from_eq_position(Position {
            x: 12.5,
            y: -7.25,
            z: 99.0,
            heading: 0.0,
        });
        let packet = request(0x1234, from).unwrap();
        assert_eq!(packet.opcode, REQUEST_OPCODE);
        let mut expected = vec![0x34, 0x12, 0, 0];
        expected.extend(row(-7.25, 12.5, 99.0));
        assert_eq!(packet.body, expected);
        assert!(request(0, from).is_err());
        assert!(request(
            1,
            Point {
                x: f32::NAN,
                ..from
            }
        )
        .is_err());
    }
    #[test]
    fn raid_find_pc_geometry_keeps_destination_duplicates_and_raw_order_without_identity() {
        let mut bytes = row(1.0, -2.0, 3.0);
        bytes.extend(row(7.0, 8.0, -9.0));
        bytes.extend(row(1.0, -2.0, 3.0));
        bytes.extend(row(1.0, -2.0, 3.0));
        assert_eq!(
            decode(&bytes).unwrap(),
            Geometry::Path {
                destination: Point {
                    y: 1.0,
                    x: -2.0,
                    z: 3.0
                },
                points: vec![
                    Point {
                        y: 7.0,
                        x: 8.0,
                        z: -9.0
                    },
                    Point {
                        y: 1.0,
                        x: -2.0,
                        z: 3.0
                    },
                    Point {
                        y: 1.0,
                        x: -2.0,
                        z: 3.0
                    }
                ],
            }
        );
        assert_eq!(decode(&[]).unwrap(), Geometry::NoPath);
        assert_eq!(decode(&row(1.0, 2.0, 3.0)).unwrap(), Geometry::NoPath);
    }
    #[test]
    fn raid_find_pc_geometry_rejects_malformed_nonfinite_and_unbounded_rows() {
        assert!(decode(&[0; 13]).is_err());
        assert!(decode(&row(f32::INFINITY, 0.0, 0.0)).is_err());
        assert!(decode(&vec![0; (MAX_ROWS + 1) * 12]).is_err());
        assert!(decode(&vec![0; MAX_ROWS * 12]).is_ok());
    }
}

/// Effective native Raid Find PC rank from the same bank as delegation.
/// The caller must first dispatch a supported Raid action14/30 packet.
#[must_use]
pub fn rank(body: &[u8]) -> Option<u32> {
    super::delegation::effective_rank(body, 28)
}

/// Known or missing native Raid Find PC eligibility, separate from the
/// leader-only Assist/Mark delegation predicate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Unavailable {
    /// Unique received roster falls outside native Raid population bounds.
    Population,
    /// Admission expansion eligibility has not been received.
    UnknownExpansion,
    /// This admission does not enable the native required expansion.
    ExpansionDisabled,
    /// No supported effective Find PC rank is established.
    UnknownRank,
    /// The known effective bank reports no Find PC rank.
    RankMissing,
}
impl Unavailable {
    /// Local shared wording, not a copied original-client string.
    #[must_use]
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Population => "Raid Find PC requires 18 to 72 unique received raid members.",
            Self::UnknownExpansion => "Find PC expansion eligibility has not been reported.",
            Self::ExpansionDisabled => "This admission does not enable Raid Find PC.",
            Self::UnknownRank => "Effective Raid Find PC leadership has not been reported.",
            Self::RankMissing => "The effective raid bank does not grant Find PC.",
        }
    }
}

/// Pure native Raid Find PC button predicate. Rank28 reaches the population
/// gate directly and does not require the caller to lead the raid. The selected
/// current living same-zone player and receive-turn guards belong to session.
///
/// # Errors
/// Returns the first unsupported or unavailable received prerequisite.
pub fn eligibility<'a>(
    members: impl IntoIterator<Item = &'a str>,
    expansion: Option<bool>,
    rank: Option<u32>,
) -> std::result::Result<(), Unavailable> {
    if !(18..=72).contains(&super::delegation::member_count(members)) {
        return Err(Unavailable::Population);
    }
    match expansion {
        None => return Err(Unavailable::UnknownExpansion),
        Some(false) => return Err(Unavailable::ExpansionDisabled),
        Some(true) => {}
    }
    match rank {
        Some(0) => Err(Unavailable::RankMissing),
        Some(1) => Ok(()),
        _ => Err(Unavailable::UnknownRank),
    }
}

#[cfg(test)]
mod eligibility_tests {
    use super::*;
    #[test]
    fn raid_find_pc_effective_rank28_uses_shared_bank_and_no_leader_predicate() {
        let mut packet = vec![0; 388];
        packet[244..248].copy_from_slice(&1u32.to_le_bytes());
        packet[208..212].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(rank(&packet), Some(1));
        assert_eq!(rank(&packet[..387]), None);
        let names: Vec<_> = (0..73).map(|index| format!("Member{index}")).collect();
        let members = |count| names.iter().take(count).map(String::as_str);
        assert_eq!(eligibility(members(18), Some(true), rank(&packet)), Ok(()));
        assert_eq!(eligibility(members(72), Some(true), Some(1)), Ok(()));
        for count in [0, 17, 73] {
            assert_eq!(
                eligibility(members(count), Some(true), Some(1)),
                Err(Unavailable::Population)
            );
        }
        assert_eq!(
            eligibility(members(18), None, Some(1)),
            Err(Unavailable::UnknownExpansion)
        );
        assert_eq!(
            eligibility(members(18), Some(false), Some(1)),
            Err(Unavailable::ExpansionDisabled)
        );
        assert_eq!(
            eligibility(members(18), Some(true), None),
            Err(Unavailable::UnknownRank)
        );
        assert_eq!(
            eligibility(members(18), Some(true), Some(9)),
            Err(Unavailable::UnknownRank)
        );
        assert_eq!(
            eligibility(members(18), Some(true), Some(0)),
            Err(Unavailable::RankMissing)
        );
        assert_eq!(
            eligibility(members(17).chain(["MEMBER0", ""]), Some(true), Some(1)),
            Err(Unavailable::Population)
        );
    }
}
