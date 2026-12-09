//! What `/played` reads of the Titanium profile (read R49-8 a): the
//! account's entitled days, the character's creation time and its played
//! minutes. The read's offsets (+0x32ec, +0x32f4, +0x3314) count from
//! after the body's leading 4-byte checksum: a live `EQEmu` profile and
//! `EQEmu`'s `titanium_structs.h` both put the fields 4 bytes later in the
//! `OP_PlayerProfile` body, so the body offsets below add those 4 bytes.
//! The Mac-era program's `/played` is unread, so its profile isn't read
//! here.
use crate::read::word;
use anyhow::Result;

/// The account's entitled time, in days (read +0x3314, copied at
/// 0x4ba16d); `/played` shows it in years.
const ENTITLED_DAYS: usize = 0x3318;
/// The character's creation time, Unix seconds (read +0x32ec, copied at
/// 0x4ba27c; inferred from its `localtime` use).
const CREATED: usize = 0x32f0;
/// The character's played minutes (read +0x32f4, copied at 0x4ba41f).
const PLAYED_MINUTES: usize = 0x32f8;

/// `/played`'s three fields as a profile gives them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct PlayedTime {
    /// The account's entitled time, in days. The program divides it by 365
    /// for its line (0xe24).
    pub entitled_days: u32,
    /// When the character was made, in Unix seconds (line 0x32a8).
    pub created: u32,
    /// Minutes the character has played (line 0x32af). The program adds one
    /// each played minute between profiles itself (0x422526); the host
    /// keeps that count.
    pub played_minutes: u32,
}

/// Reads `/played`'s fields from a Titanium profile.
///
/// # Errors
/// Rejects a profile too short to hold them.
pub fn titanium_profile(profile: &[u8]) -> Result<PlayedTime> {
    let word = |at: usize| {
        word(profile, at).map_err(|_| anyhow::anyhow!("profile too short for its played time"))
    };
    Ok(PlayedTime {
        entitled_days: word(ENTITLED_DAYS)?,
        created: word(CREATED)?,
        played_minutes: word(PLAYED_MINUTES)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_profile_gives_played_times_three_words_at_their_body_offsets() {
        let mut profile = vec![0_u8; 19_592];
        profile[ENTITLED_DAYS..ENTITLED_DAYS + 4].copy_from_slice(&730_u32.to_le_bytes());
        profile[CREATED..CREATED + 4].copy_from_slice(&1_100_000_000_u32.to_le_bytes());
        profile[PLAYED_MINUTES..PLAYED_MINUTES + 4].copy_from_slice(&3_001_u32.to_le_bytes());
        assert_eq!(
            titanium_profile(&profile).unwrap(),
            PlayedTime {
                entitled_days: 730,
                created: 1_100_000_000,
                played_minutes: 3_001,
            }
        );
        assert!(titanium_profile(&profile[..PLAYED_MINUTES + 3]).is_err());
    }

    #[test]
    fn a_profile_laid_out_like_eqemu_reads_birthday_not_the_checksum_and_minutes_not_the_last_login(
    ) {
        // Body offsets as EQEmu's Titanium profile lays them out, with the
        // leading checksum: guild id 13036, birthday 13040, last login
        // 13044, played minutes 13048, entitled days 13080.
        let mut profile = vec![0_u8; 19_592];
        let put = |profile: &mut Vec<u8>, at: usize, value: u32| {
            profile[at..at + 4].copy_from_slice(&value.to_le_bytes());
        };
        put(&mut profile, 13_036, 1);
        put(&mut profile, 13_040, 1_795_493_315);
        put(&mut profile, 13_044, 1_796_806_297);
        put(&mut profile, 13_048, 21_459);
        put(&mut profile, 13_080, 14);
        assert_eq!(
            titanium_profile(&profile).unwrap(),
            PlayedTime {
                entitled_days: 14,
                created: 1_795_493_315,
                played_minutes: 21_459,
            }
        );
    }
}
