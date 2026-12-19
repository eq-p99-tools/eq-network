//! How far each client generation's program lets the player reach what
//! they use: doors, ground items, world containers, merchants and the one
//! they bandage. A reach the program's read leaves unknown keeps today's.
//!
//! Sources: Titanium sitting 8a (T6 doors, T8 Bind Wound) and the TAKP read
//! of 10-30 (T6 targeting and reach, T8 Bind Wound). Neither generation's
//! door reach counts its two size terms here (checklist 6.311), so a door
//! is reached no farther than the program's own reach.
use crate::world::Position;
use std::time::Duration;

/// A reach: how far, whether height counts, and whether the distance
/// itself is still within.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reach {
    /// The distance, in world units.
    pub distance: f32,
    /// Whether height is left out (a 2-D distance).
    pub flat: bool,
    /// Whether exactly `distance` is still within.
    pub inclusive: bool,
}

impl Reach {
    /// Whether `to` is within reach of `from`.
    #[must_use]
    pub fn admits(self, from: Position, to: Position) -> bool {
        let flat = (to.x - from.x).hypot(to.y - from.y);
        let distance = if self.flat {
            flat
        } else {
            flat.hypot(to.z - from.z)
        };
        distance.is_finite()
            && if self.inclusive {
                distance <= self.distance
            } else {
                distance < self.distance
            }
    }
}

/// A generation's reaches.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reaches {
    /// Clicking a door.
    pub doors: Reach,
    /// Picking an item up or opening a world container.
    pub objects: Reach,
    /// Opening a merchant's window, where it is read.
    pub merchants: Option<Reach>,
    /// How far an open world container stays open, checked every
    /// [`CONTAINER_CHECK`], where it is read.
    pub containers: Option<Reach>,
    /// Bandaging another player.
    pub bandage: Reach,
    /// The program's string for a player too far to bandage.
    pub too_far_to_bandage: u32,
    /// Begging and Pick Pockets, from the player's origin to the target's.
    pub beg_pick: Reach,
}

/// How often the TAKP program checks that an open world container is still
/// within reach: more than 500 ms apart (0x41647a; TAKP read T6).
pub const CONTAINER_CHECK: Duration = Duration::from_millis(500);

/// The Titanium program's reaches.
pub const TITANIUM: Reaches = Reaches {
    // The use key and a left click (0x4906c5, 0x435b55) measure in 3-D from
    // the point the click ray hit on the door as drawn to the player, within
    // the player's size and 20 (0x644368; read R16b, R16e); only walking
    // into a door of types 50, 57, 35 or 115 and up measures in 2-D. A click
    // that names its point takes that rule
    // ([`crate::doors::Doors::check_click_at`], 6.530). This reach is for a
    // click with none (a key, a script): 3-D to the door's origin where it
    // stands now, within 20, stricter than the program (6.436).
    doors: Reach {
        distance: 20.0,
        flat: false,
        inclusive: true,
    },
    // Unread: today's.
    objects: Reach {
        distance: 20.0,
        flat: false,
        inclusive: true,
    },
    // Unread (checklist 6.312): no reach of the client's own.
    merchants: None,
    containers: None,
    // The session currently counts height and includes the boundary.
    bandage: Reach {
        distance: 15.0,
        flat: false,
        inclusive: true,
    },
    too_far_to_bandage: crate::bind_wound::strings::TOO_FAR,
    // Begging and Pick Pockets take 0x439d16(you, target, 0), which calls
    // 0x439c41 with 0 for its last argument: the flat (x, y) distance of
    // the two origins, height ignored, at most 15 ([0x640e28]; read R49-31
    // b). It isn't the bandage's rule (checklist 6.631).
    beg_pick: Reach {
        distance: 15.0,
        flat: true,
        inclusive: true,
    },
};

/// The TAKP program's reaches (TAKP read T6 and T8).
pub const EQMAC: Reaches = Reaches {
    // A 2-D distance of at most 20 (0x5e3840) plus two size terms.
    doors: Reach {
        distance: 20.0,
        flat: true,
        inclusive: true,
    },
    // A 3-D distance under 20, for ground items and world containers alike.
    objects: Reach {
        distance: 20.0,
        flat: false,
        inclusive: false,
    },
    // A 3-D distance of at most 20, for merchants, bankers, guildmasters
    // and trader shops alike.
    merchants: Some(Reach {
        distance: 20.0,
        flat: false,
        inclusive: true,
    }),
    // Closed when beyond 20, in 3-D.
    containers: Some(Reach {
        distance: 20.0,
        flat: false,
        inclusive: true,
    }),
    // A 2-D distance under 15 (0x5e44d4).
    bandage: Reach {
        distance: 15.0,
        flat: true,
        inclusive: false,
    },
    too_far_to_bandage: crate::bind_wound::strings::TOO_FAR,
    // Unread for the Mac-era program: the bandage's reach, as before
    // (checklist 6.631).
    beg_pick: Reach {
        distance: 15.0,
        flat: true,
        inclusive: false,
    },
};

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32, z: f32) -> Position {
        Position {
            x,
            z,
            ..Position::default()
        }
    }

    #[test]
    fn a_reach_measures_as_its_program_does() {
        let here = Position::default();
        // Height counts on Titanium's doors, not on TAKP's.
        assert!(!TITANIUM.doors.admits(here, at(15.0, 15.0)));
        assert!(EQMAC.doors.admits(here, at(15.0, 15.0)));
        assert!(EQMAC.doors.admits(here, at(20.0, 0.0)));
        // TAKP's ground items are reached under 20, not at it.
        assert!(!EQMAC.objects.admits(here, at(20.0, 0.0)));
        assert!(TITANIUM.objects.admits(here, at(20.0, 0.0)));
        // Bandaging uses horizontal distance strictly under 15.
        assert!(TITANIUM.bandage.admits(here, at(14.9, -100.0)));
        assert!(!TITANIUM.bandage.admits(here, at(15.0, 0.0)));
        assert!(!EQMAC.bandage.admits(here, at(15.0, 0.0)));
        assert!(!TITANIUM.bandage.admits(here, at(15.1, 0.0)));
        assert!(!EQMAC.objects.admits(here, at(f32::NAN, 0.0)));
    }
}
