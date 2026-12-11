//! The server's questions the player answers: whether to give their life to
//! a sacrifice, and whether to go where a translocate takes them.
//!
//! A sacrifice (`OP_Sacrifice`, 12 bytes: the caster's and the player's
//! spawns as 32-bit IDs, then the answer) and a translocate
//! (`OP_Translocate`, 92 bytes: the zone, the spell, a field every server
//! leaves 0, the caster's name, where to, y first, and the answer) come with
//! an answer of 0, and the player's answer repeats the offer with their
//! choice. Every server takes any answer to a sacrifice but 0 as a yes, and
//! only 1 to a translocate (`Client::Handle_OP_Sacrifice`,
//! `Client::Handle_OP_Translocate`). A no to a sacrifice is 0. A no to a
//! translocate is -1 on both generations: the Titanium program sends it
//! (`eqgame.exe` 0x499f08) and TAKP's layout names it. What the official
//! clients answer to a sacrifice is recorded for Titanium: `eqgame.exe`
//! 0x499a49 case 0x65 sets the answer to 1 or 0. Existing record echoing
//! remains unchanged; that is not a claim that every native body word matches.
//!
//! On a yes, `EQEmu` and Quarm take the player's life or move them
//! themselves. TAKP sends a translocate's offer again with the answer 1, and
//! the client moves itself: to another zone through its own transfer
//! request, which TAKP grants with the destination it kept
//! (`Client::SetPendingZoneTransfer`), or within the zone by going there.
//! That second offer reads as the server's offer to move the player.
//!
//! Layout reference: `Sacrifice_Struct` and `Translocate_Struct` (`EQEmu`'s,
//! TAKP's and Quarm's `common/eq_packet_structs.h`).
use crate::read::{between, float, word};
use crate::{command::EncodedCommand, world::Position, zoning::ZoneOffer};
use anyhow::{bail, ensure, Context, Result};
use serde::Serialize;

/// `OP_Sacrifice`: the offer, and the player's answer.
pub const SACRIFICE_OPCODE: u16 = 0x727a;
/// The kind of consent question a zone admission can issue.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum ConsentKind {
    /// Return to the player's corpse.
    Resurrection,
    /// Move the player with a translocate spell.
    Translocate,
    /// Give the player's life to a sacrifice.
    Sacrifice,
    /// Duel the player who challenged them.
    Duel,
}

/// Local identity of one question, independent of the packet's wire fields.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct ConsentId {
    /// The zone admission that received the offer.
    pub session_id: u64,
    /// The feature that owns this offer.
    pub kind: ConsentKind,
    /// A sequence within this admission and kind.
    pub sequence: u64,
}

/// The session's invitation to answer one particular server offer.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ConsentOffer<T> {
    /// Identity to return with the answer.
    pub id: ConsentId,
    /// Decoded offer.
    pub offer: T,
    /// Local monotonic deadline. The server can impose its own deadline.
    #[serde(skip)]
    pub expires_at: std::time::Instant,
}

/// The session disposition of an offer, independent of any server result.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum ConsentClosure {
    /// An answer was submitted to the transport.
    AnswerSent {
        /// Whether the answer accepted the offer.
        accept: bool,
    },
    /// The local deadline elapsed and a decline was submitted.
    Expired,
    /// Death, zoning or logout took the offer out of scope.
    Interrupted,
}

/// `OP_Translocate`: the offer, and the player's answer.
pub const TRANSLOCATE_OPCODE: u16 = 0x8258;
/// `EQMac`'s `OP_Sacrifice`.
pub const EQMAC_SACRIFICE_OPCODE: u16 = 0xea41;
/// `EQMac`'s `OP_Translocate`, and TAKP's word that the player may go.
pub const EQMAC_TRANSLOCATE_OPCODE: u16 = 0x0642;

/// The length of a sacrifice record.
const SACRIFICE: usize = 12;
/// Where a sacrifice record holds the answer.
const CONFIRM: usize = 8;
/// The length of a translocate record.
const TRANSLOCATE: usize = 92;
/// Where each part of a translocate record lies.
const ZONE: usize = 0;
const SPELL: usize = 4;
const CASTER: usize = 12;
const POSITION: usize = 76;
const COMPLETE: usize = 88;
/// The length of the caster's name field.
const NAME: usize = 64;

/// The reason the `EQMac` program gives its transfer request once a
/// translocate to another zone lets it go, when the record names a caster
/// (from the program, TAKP Batch 1 R8; checklist 6.253). The program's
/// other reasons are 0 for a zone line, 2 for a boat, 3, 5 for going to a
/// player, 6 for a gate, 9 for a resurrection and 10 for a death's return,
/// and the server move's own; the session gives those it originates as the
/// server's offer says, until the program's triggers for them are read.
const TRANSLOCATED: u32 = 8;
/// The reason it gives when the record names no caster.
const TRANSLOCATED_UNNAMED: u32 = 4;

/// An offer to sacrifice the player.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SacrificeOffer {
    /// The spawn that cast the sacrifice.
    pub caster_id: u16,
    /// The offer as it came, which the answer repeats.
    #[serde(skip)]
    body: Vec<u8>,
}

/// An offer to translocate the player.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TranslocateOffer {
    /// Who cast the translocate, by name.
    pub caster: String,
    /// The spell cast.
    pub spell_id: u32,
    /// The zone it takes the player to.
    pub zone_id: u16,
    /// Where in that zone; the offer carries no heading.
    pub position: Position,
    /// The offer as it came, which the answer repeats.
    #[serde(skip)]
    body: Vec<u8>,
}

/// What a Titanium translocate record carries.
#[derive(Clone, Debug, PartialEq)]
pub enum TitaniumTranslocate {
    /// A consent prompt.
    Offer(TranslocateOffer),
    /// A received completion. The session must correlate it to an accepted offer.
    Completed(TranslocateOffer),
}

/// Native spells whose confirmation describes the player's bind point.
pub const TITANIUM_TRANSLOCATE_BIND_SPELLS: &[u32] = &[1334, 1422, 3243];

/// What an `EQMac` translocate record is.
#[derive(Clone, Debug, PartialEq)]
pub enum Translocate {
    /// An offer to translocate the player.
    Offer(TranslocateOffer),
    /// TAKP's word, after the player's yes, that the player may go: the
    /// server's offer to move them there.
    Go(ZoneOffer),
}

/// Decodes a sacrifice offer, as both generations lay it out. The player
/// is always the one the server sends it to, so their spawn is not read.
///
/// # Errors
/// Rejects any length other than 12 bytes, a caster that names no spawn,
/// and a record already answered.
pub fn sacrifice(body: &[u8]) -> Result<SacrificeOffer> {
    ensure!(body.len() == SACRIFICE, "invalid sacrifice length");
    let caster_id = u16::try_from(word(body, 0)?)
        .ok()
        .filter(|&id| id != 0)
        .context("sacrifice offer without a caster")?;
    ensure!(
        word(body, CONFIRM)? == 0,
        "sacrifice record is not an offer"
    );
    Ok(SacrificeOffer {
        caster_id,
        body: body.to_vec(),
    })
}

/// Reads a translocate record: the offer, and its answer.
fn translocate(body: &[u8]) -> Result<(TranslocateOffer, u32)> {
    ensure!(body.len() == TRANSLOCATE, "invalid translocate length");
    let caster = String::from_utf8_lossy(crate::world::until_nul(between(
        body,
        CASTER,
        CASTER + NAME,
    )?))
    .into_owned();
    // The record carries y before x.
    let (y, x, z) = (
        float(body, POSITION)?,
        float(body, POSITION + 4)?,
        float(body, POSITION + 8)?,
    );
    ensure!(
        [x, y, z].iter().all(|value| value.is_finite()),
        "translocate offer to no place"
    );
    let offer = TranslocateOffer {
        caster,
        spell_id: word(body, SPELL)?,
        zone_id: u16::try_from(word(body, ZONE)?).context("translocate zone out of range")?,
        position: Position {
            x,
            y,
            z,
            heading: 0.0,
        },
        body: body.to_vec(),
    };
    Ok((offer, word(body, COMPLETE)?))
}

/// Decodes Titanium's translocate offer.
///
/// # Errors
/// Rejects any length other than 92 bytes, an offer without a caster, to a
/// zone beyond 16 bits or to a place that is not finite, and a record
/// already answered.
pub fn titanium_translocate(body: &[u8]) -> Result<TranslocateOffer> {
    let (offer, complete) = translocate(body)?;
    ensure!(complete == 0, "translocate record is not an offer");
    ensure!(
        !offer.caster.is_empty(),
        "translocate offer without a caster"
    );
    Ok(offer)
}

/// Decodes a named Titanium translocate prompt or received completion.
///
/// # Errors
/// Rejects an invalid record, missing caster or unrecognized answer value.
pub fn titanium_translocate_record(body: &[u8]) -> Result<TitaniumTranslocate> {
    let (offer, complete) = translocate(body)?;
    ensure!(
        !offer.caster.is_empty(),
        "translocate record without a caster"
    );
    match complete {
        0 => Ok(TitaniumTranslocate::Offer(offer)),
        1 => Ok(TitaniumTranslocate::Completed(offer)),
        _ => bail!("unrecognized Titanium translocate answer"),
    }
}

impl TranslocateOffer {
    /// Exact received bytes used to withhold an ambiguous replay.
    #[must_use]
    pub fn wire_identity(&self) -> &[u8] {
        &self.body
    }

    /// Whether P99 has a meaningful question to display. A bind spell's
    /// destination is described as the bind point, even when the wire zone is absent.
    #[must_use]
    pub fn valid_p99_question(&self) -> bool {
        !matches!(self.spell_id, 0 | 0xffff | u32::MAX)
            && (self.zone_id != 0 || TITANIUM_TRANSLOCATE_BIND_SPELLS.contains(&self.spell_id))
    }

    /// Converts an exact named completion into a server-directed move.
    /// Native bind variants read the player's bind coordinates separately.
    #[must_use]
    pub fn p99_completion(
        &self,
        completed: &Self,
        current_zone: (u16, u16),
        heading: f32,
    ) -> Option<ZoneOffer> {
        if word(&self.body, COMPLETE).ok()? != 0
            || word(&completed.body, COMPLETE).ok()? != 1
            || self.body.get(..COMPLETE) != completed.body.get(..COMPLETE)
            || self.zone_id == 0
            || current_zone.0 == 0
            || !heading.is_finite()
            || TITANIUM_TRANSLOCATE_BIND_SPELLS.contains(&self.spell_id)
        {
            return None;
        }
        let mut position = completed.position;
        // The completion contains XYZ only. The character keeps their heading.
        position.heading = heading;
        Some(ZoneOffer {
            zone_id: completed.zone_id,
            // The native transfer sender copies the received destination zone
            // dword to the 16-bit zone and instance fields together.
            instance_id: 0,
            position,
            reason: TRANSLOCATED,
            to_bind: false,
            solicited: true,
        })
    }
}

/// Decodes `EQMac`'s translocate record: an offer, or with the answer 1,
/// TAKP's word that the player may go, which reads as the server's offer to
/// move them there. That move carries no heading, so the player faces
/// heading 0 after it (inferred: where the official client faces is
/// unrecorded).
///
/// # Errors
/// As [`titanium_translocate`], but for an answer of 1, whose record may
/// name no caster.
pub fn eqmac_translocate(body: &[u8]) -> Result<Translocate> {
    let (offer, complete) = translocate(body)?;
    Ok(match complete {
        0 => {
            ensure!(
                !offer.caster.is_empty(),
                "translocate offer without a caster"
            );
            Translocate::Offer(offer)
        }
        1 => Translocate::Go(ZoneOffer {
            zone_id: offer.zone_id,
            instance_id: 0,
            position: offer.position,
            reason: if offer.caster.is_empty() {
                TRANSLOCATED_UNNAMED
            } else {
                TRANSLOCATED
            },
            to_bind: false,
            solicited: true,
        }),
        _ => bail!("translocate record is not an offer"),
    })
}

/// Encodes Titanium's answer to a sacrifice: the offer, with 1 for yes and
/// 0 for no.
#[must_use]
pub fn titanium_sacrifice_answer(offer: &SacrificeOffer, accept: bool) -> EncodedCommand {
    answer(SACRIFICE_OPCODE, &offer.body, CONFIRM, u32::from(accept))
}

/// Encodes `EQMac`'s answer to a sacrifice, as Titanium's.
#[must_use]
pub fn eqmac_sacrifice_answer(offer: &SacrificeOffer, accept: bool) -> EncodedCommand {
    answer(
        EQMAC_SACRIFICE_OPCODE,
        &offer.body,
        CONFIRM,
        u32::from(accept),
    )
}

/// Encodes the Titanium translocate answer for `EQEmu`: the offer, with 1
/// for yes and -1 for no, as the Titanium program sends them (`eqgame.exe`
/// 0x499f08). `Client::Handle_OP_Translocate` treats only 1 as acceptance.
#[must_use]
pub fn titanium_translocate_answer(offer: &TranslocateOffer, accept: bool) -> EncodedCommand {
    let value = if accept { 1 } else { -1i32 };
    answer(
        TRANSLOCATE_OPCODE,
        &offer.body,
        COMPLETE,
        value.cast_unsigned(),
    )
}

/// Encodes `EQMac`'s answer to a translocate: the offer, with 1 for yes and
/// -1 for no.
#[must_use]
pub fn eqmac_translocate_answer(offer: &TranslocateOffer, accept: bool) -> EncodedCommand {
    let value = if accept { 1 } else { -1i32 };
    answer(
        EQMAC_TRANSLOCATE_OPCODE,
        &offer.body,
        COMPLETE,
        value.cast_unsigned(),
    )
}

/// The offer as it came, with the answer at `at`.
fn answer(opcode: u16, offer: &[u8], at: usize, value: u32) -> EncodedCommand {
    let mut body = offer.to_vec();
    // A decoded offer always holds the field: its length was checked.
    if let Some(field) = body.get_mut(at..at + 4) {
        field.copy_from_slice(&value.to_le_bytes());
    }
    EncodedCommand { opcode, body }
}

/// What the player does about a duel. Each arrives under one
/// [`Stamp`](crate::stamp::Stamp) in a [`Stamped`](crate::stamp::Stamped)
/// envelope. A challenge and the Mac program's decline grow stale with age;
/// an answer to an identified challenge never does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DuelCommand {
    /// Accept or decline the identified challenge to a duel, on the
    /// player's own choice.
    Answer {
        /// Identity from the offer event.
        offer_id: ConsentId,
        /// True accepts.
        accept: bool,
    },
    /// Titanium's `/duel` at the player's target (R49-6h, 0x472a67): a
    /// challenge, or the acceptance of the target's own. The session tells
    /// what it did as [`crate::socials::DuelNews`], with the program's
    /// refusals for no player target, the player themselves, a duel on and
    /// another challenge waiting.
    Challenge {
        /// The player's target, or 0 for none.
        target: u16,
    },
    /// `EQMac`'s `/decline` (TAKP program read 11h, 0x4fc966): turns the
    /// waiting challenge down and tells the challenger. The session tells
    /// what it did as [`crate::socials::DuelNews`]. The Titanium program
    /// has no such command.
    Decline,
}

impl DuelCommand {
    /// Whether the command grows stale with age. Every command is named, so
    /// a new one must choose.
    #[must_use]
    pub const fn expires(&self) -> bool {
        match self {
            Self::Challenge { .. } | Self::Decline => true,
            Self::Answer { .. } => false,
        }
    }

    /// The command's name, without any payload, for diagnostics.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Answer { .. } => "AnswerDuel",
            Self::Challenge { .. } => "ChallengeDuel",
            Self::Decline => "DeclineDuel",
        }
    }
}

/// What the player answers to an offer that needs their consent. Each
/// arrives under one [`Stamp`](crate::stamp::Stamp) in a
/// [`Stamped`](crate::stamp::Stamped) envelope, and neither grows stale with
/// age.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConsentCommand {
    /// Accept or decline the identified sacrifice offer. A Yes requires
    /// the player's deliberate choice.
    Sacrifice {
        /// Identity from the session's question event.
        offer_id: ConsentId,
        /// True accepts.
        accept: bool,
    },
    /// Accept or decline the identified translocate offer. A Yes requires
    /// the player's own choice.
    Translocate {
        /// Identity from the offer event.
        offer_id: ConsentId,
        /// True accepts.
        accept: bool,
    },
}

impl ConsentCommand {
    /// The command's name, without any payload, for diagnostics.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Sacrifice { .. } => "AnswerSacrifice",
            Self::Translocate { .. } => "AnswerTranslocate",
        }
    }
}

/// What the player answers to a prompt the server showed. Each arrives
/// under one [`Stamp`](crate::stamp::Stamp) in a
/// [`Stamped`](crate::stamp::Stamped) envelope. A popup's answer grows stale
/// with age; a resurrection's never does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AnswerCommand {
    /// Accept or decline the identified resurrection offer.
    Resurrection {
        /// Identity from the offer event.
        offer_id: ConsentId,
        /// True accepts.
        accept: bool,
    },
    /// Choose a button on the exact popup that was displayed.
    Popup {
        /// The worker's local dialog serial.
        serial: u64,
        /// The explicit button action.
        action: crate::popups::PopupAction,
    },
}

impl AnswerCommand {
    /// Whether the command grows stale with age. Every command is named, so
    /// a new one must choose.
    #[must_use]
    pub const fn expires(&self) -> bool {
        match self {
            Self::Popup { .. } => true,
            Self::Resurrection { .. } => false,
        }
    }

    /// The command's name, without any payload, for diagnostics.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Resurrection { .. } => "AnswerResurrection",
            Self::Popup { .. } => "RespondToPopup",
        }
    }
}

/// An answer to an offer that the session refused, for one admission in an
/// [`Admitted`](crate::stamp::Admitted) envelope.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum OfferAnswer {
    /// An answer to a resurrection was not sent, and why.
    ResurrectionRefused {
        /// The offer the command named.
        offer_id: ConsentId,
        /// Why not.
        reason: String,
    },
    /// An answer to a sacrifice was not sent, and why.
    SacrificeRefused {
        /// The offer the command named.
        offer_id: ConsentId,
        /// Why not.
        reason: String,
    },
    /// An answer to a translocate was not sent, and why.
    TranslocateRefused {
        /// The offer the command named.
        offer_id: ConsentId,
        /// Why not.
        reason: String,
    },
    /// An answer to a duel was not sent, and why.
    DuelRefused {
        /// The offer the command named.
        offer_id: ConsentId,
        /// Why not.
        reason: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sacrifice from spawn `caster` to spawn 9, answered `confirm`.
    fn sacrifice_record(caster: u32, confirm: u32) -> Vec<u8> {
        [caster, 9, confirm]
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect()
    }

    #[test]
    fn a_sacrifice_names_its_caster_and_the_answer_repeats_it() {
        let body = sacrifice_record(581, 0);
        let offer = sacrifice(&body).unwrap();
        assert_eq!(offer.caster_id, 581);
        let yes = titanium_sacrifice_answer(&offer, true);
        assert_eq!(yes.opcode, SACRIFICE_OPCODE);
        assert_eq!(yes.body[..CONFIRM], body[..CONFIRM]);
        assert_eq!(yes.body[CONFIRM..], [1, 0, 0, 0]);
        assert_eq!(
            titanium_sacrifice_answer(&offer, false).body[CONFIRM..],
            [0; 4]
        );
        // The Mac answer is the 12-byte offer with only the answer set
        // (`Handle_OP_Sacrifice` at TAKP 44afcbf and Quarm fc75fcf, 6.596).
        let yes = eqmac_sacrifice_answer(&offer, true);
        assert_eq!(
            (yes.opcode, yes.body),
            (EQMAC_SACRIFICE_OPCODE, sacrifice_record(581, 1))
        );
        assert_eq!(
            eqmac_sacrifice_answer(&offer, false).body,
            sacrifice_record(581, 0)
        );
        for length in [11, 13] {
            assert!(sacrifice(&vec![0; length]).is_err());
        }
        // No caster, a caster beyond any spawn's 16 bits, and an answer.
        for (caster, confirm) in [(0, 0), (0x1_0000, 0), (581, 1)] {
            assert!(sacrifice(&sacrifice_record(caster, confirm)).is_err());
        }
    }

    /// A translocate from Tester with spell 2000 to (263, 1748, 27) in zone
    /// 4, answered `complete`.
    fn translocate_record(complete: i32) -> Vec<u8> {
        let mut body = vec![0; TRANSLOCATE];
        body[ZONE..ZONE + 4].copy_from_slice(&4u32.to_le_bytes());
        body[SPELL..SPELL + 4].copy_from_slice(&2000u32.to_le_bytes());
        body[CASTER..CASTER + 6].copy_from_slice(b"Tester");
        for (index, value) in [1748.0f32, 263.0, 27.0].into_iter().enumerate() {
            let at = POSITION + index * 4;
            body[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        body[COMPLETE..].copy_from_slice(&complete.to_le_bytes());
        body
    }

    #[test]
    fn a_translocate_names_its_caster_spell_and_place_and_the_answer_repeats_it() {
        let body = translocate_record(0);
        let offer = titanium_translocate(&body).unwrap();
        assert_eq!(
            (offer.caster.as_str(), offer.spell_id, offer.zone_id),
            ("Tester", 2000, 4)
        );
        assert_eq!(
            offer.position,
            Position {
                x: 263.0,
                y: 1748.0,
                z: 27.0,
                heading: 0.0,
            }
        );
        let yes = titanium_translocate_answer(&offer, true);
        assert_eq!(yes.opcode, TRANSLOCATE_OPCODE);
        assert_eq!(yes.body[..COMPLETE], body[..COMPLETE]);
        assert_eq!(yes.body[COMPLETE..], [1, 0, 0, 0]);
        assert_eq!(
            titanium_translocate_answer(&offer, false).body[COMPLETE..],
            [0xff; 4]
        );
        // EQMac's no is -1 as well.
        assert_eq!(
            eqmac_translocate(&body).unwrap(),
            Translocate::Offer(offer.clone())
        );
        let no = eqmac_translocate_answer(&offer, false);
        assert_eq!(
            (no.opcode, &no.body[COMPLETE..]),
            (EQMAC_TRANSLOCATE_OPCODE, &[0xff; 4][..])
        );
        assert_eq!(
            eqmac_translocate_answer(&offer, true).body[COMPLETE..],
            [1, 0, 0, 0]
        );
        // Quarm's `Handle_OP_Translocate` (fc75fcf) drops an answer of any
        // size but its 92-byte `Translocate_Struct`, and moves on 1.
        assert_eq!(eqmac_translocate_answer(&offer, true).body.len(), 92);
        assert!(titanium_translocate(&body[..91]).is_err());
    }

    #[test]
    fn takps_word_after_a_yes_is_a_move_and_titanium_reads_no_answered_record() {
        let go = translocate_record(1);
        assert_eq!(
            eqmac_translocate(&go).unwrap(),
            Translocate::Go(ZoneOffer {
                zone_id: 4,
                instance_id: 0,
                position: Position {
                    x: 263.0,
                    y: 1748.0,
                    z: 27.0,
                    heading: 0.0,
                },
                reason: TRANSLOCATED,
                to_bind: false,
                solicited: true,
            })
        );
        assert!(titanium_translocate(&go).is_err());
        assert!(eqmac_translocate(&translocate_record(-1)).is_err());
        // A word naming no caster asks with the other reason; an offer
        // naming none is no offer.
        let mut unnamed = go;
        unnamed[CASTER..CASTER + NAME].fill(0);
        assert!(matches!(
            eqmac_translocate(&unnamed).unwrap(),
            Translocate::Go(ZoneOffer {
                reason: TRANSLOCATED_UNNAMED,
                ..
            })
        ));
        let mut offer = translocate_record(0);
        offer[CASTER..CASTER + NAME].fill(0);
        assert!(eqmac_translocate(&offer).is_err());
    }

    #[test]
    fn named_titanium_completion_matches_the_frozen_offer_and_uses_received_coordinates() {
        let offer = titanium_translocate(&translocate_record(0)).unwrap();
        let go = translocate_record(1);
        let TitaniumTranslocate::Completed(completed) = titanium_translocate_record(&go).unwrap()
        else {
            panic!("expected a completion");
        };
        let destination = offer.p99_completion(&completed, (4, 0), 87.0).unwrap();
        assert_eq!(destination.reason, TRANSLOCATED);
        assert_eq!((destination.zone_id, destination.instance_id), (4, 0));
        assert_eq!(
            (
                destination.position.x,
                destination.position.y,
                destination.position.z
            ),
            (263.0, 1748.0, 27.0)
        );
        assert_eq!(destination.local_position((4, 0)).unwrap().heading, 87.0);
        assert!(destination.local_position((8, 0)).is_none());
        assert!(offer.p99_completion(&offer, (4, 0), 87.0).is_none());
        let mut changed = go;
        changed[POSITION..POSITION + 4].copy_from_slice(&1.0f32.to_le_bytes());
        let TitaniumTranslocate::Completed(changed) =
            titanium_translocate_record(&changed).unwrap()
        else {
            panic!("expected a changed completion");
        };
        assert!(offer.p99_completion(&changed, (4, 0), 87.0).is_none());
        let mut bind = translocate_record(0);
        bind[SPELL..SPELL + 4].copy_from_slice(&1334u32.to_le_bytes());
        let bind_offer = titanium_translocate(&bind).unwrap();
        bind[COMPLETE..].copy_from_slice(&1u32.to_le_bytes());
        let TitaniumTranslocate::Completed(bind) = titanium_translocate_record(&bind).unwrap()
        else {
            panic!("expected a bind completion");
        };
        assert!(bind_offer.valid_p99_question());
        assert!(bind_offer.p99_completion(&bind, (4, 0), 87.0).is_none());
    }

    #[test]
    fn a_translocate_without_a_caster_zone_or_place_is_unreadable() {
        let mut body = translocate_record(0);
        body[CASTER] = 0;
        assert!(titanium_translocate(&body).is_err(), "no caster");
        let mut body = translocate_record(0);
        body[ZONE..ZONE + 4].copy_from_slice(&0x1_0000u32.to_le_bytes());
        assert!(titanium_translocate(&body).is_err(), "zone beyond 16 bits");
        let mut body = translocate_record(0);
        body[POSITION..POSITION + 4].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(eqmac_translocate(&body).is_err(), "no place");
    }
}
