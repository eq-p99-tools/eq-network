//! The machine a player enters the world on, told to the world as the
//! official client tells it: one UDP message, opcode `0x1C4C`, a 344-byte
//! record, sent on the world connection just before the client enters the
//! world with its chosen character, and then not again until a week has
//! passed.
//!
//! Why this library bothers: the official client sends it every week on
//! every login, and a client that never sends it looks different on the
//! wire. The world's own answer to it has never been seen (AkkStack's
//! login server and world discard the opcode unread, `loginserver/client.cpp`
//! and `world/client.cpp`), so this is identity traffic, not conversation;
//! it is listed per server type, not for every world.
//!
//! The record's fields were read off the wire twice: on 2026-10-30 under
//! wine, and on 2026-10-31 from the official client on Windows entering P99
//! in XP SP2 compatibility mode. The two captures alone do not establish
//! how a current Windows installation presents the display to Titanium.
use crate::command::EncodedCommand;

/// `OP_SystemInfo` (`0x1C4C`), the client's one-way report. The servers
/// this project has watched answer it with nothing at all.
pub const OPCODE: u16 = 0x1c4c;

/// How long a report stays current: the official client compares its age
/// as strictly greater than 604,799 seconds — a week less a second
/// (`0x93a7f` in the gathering code) — against its own saved send time.
/// Do not round this to 604,800: the comparison is `>`, not `>=`, and the
/// odd second is what the program actually does.
pub const REPORT_SECONDS: u64 = 604_799;

/// The exact size of the record, as sent.
pub const RECORD_BYTES: usize = 344;

/// The first five dwords: the graphics engine's own version and build,
/// `1.06.0007` plus a 10,000 tag, as the shipped `EQGraphicsDX9.dll`
/// reports them. Both captures carry the same words; that every install of
/// the current patch does is inferred (recording checklist item 6.290).
const ENGINE_VERSION: [u32; 5] = [1, 6, 7, 1, 10_000];

/// Five bytes after it: the engine's own feature flags, the same in both
/// captures and labelled with the version (6.290).
const ENGINE_FLAGS: [u8; 5] = [1, 1, 1, 0, 0];

/// The two dwords at offsets 188 and 192: zero in both captures, under wine
/// and on Windows. Nothing here computes them; they go out as observed.
const OBSERVED_188: [u32; 2] = [0, 0];

/// The Windows a host says it runs on, which fills the OS block at offsets
/// 196..212 (platform id, major, minor and service-pack major) and the
/// service-pack string at 216. The record has no room for a build number.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum WindowsVersion {
    /// Windows XP Service Pack 2 (5.1): what the official client answered in
    /// the Windows capture, which ran it under that compatibility layer.
    /// The default, for hosts with no Windows of their own to name.
    #[default]
    XpServicePack2,
    /// Windows XP Service Pack 3 (5.1), as reported in that compatibility mode.
    XpServicePack3,
    /// The graphical client's Windows 10/11 profile. A 32-bit program with
    /// Titanium's manifest settings saw 6.2 without a service pack through
    /// the same version query on two Windows 11 machines.
    Windows11,
}

impl WindowsVersion {
    /// Virtual address space of the original 32-bit program in MiB.
    /// All three modes gave the same value on Windows 11.
    pub const VIRTUAL_MB: u32 = 2048;

    /// Physical memory visible to the original program, in MiB. The XP
    /// compatibility modes limited the same machine to half as much RAM.
    #[must_use]
    pub fn physical_mb(self, installed_mb: u32) -> u32 {
        let limit = match self {
            Self::XpServicePack2 | Self::XpServicePack3 => 1024,
            Self::Windows11 => 2048,
        };
        installed_mb.min(limit)
    }

    /// The four dwords at 196: platform id (2, the NT family), major, minor
    /// and service-pack major.
    const fn words(self) -> [u32; 4] {
        match self {
            Self::XpServicePack2 => [2, 5, 1, 2],
            Self::XpServicePack3 => [2, 5, 1, 3],
            Self::Windows11 => [2, 6, 2, 0],
        }
    }

    /// The service-pack string at 216, empty where there is none.
    const fn service_pack(self) -> &'static str {
        match self {
            Self::XpServicePack2 => "Service Pack 2",
            Self::XpServicePack3 => "Service Pack 3",
            Self::Windows11 => "",
        }
    }
}

/// The host's side of the report: the saved time of the last one, and the
/// machine as the host measures it when a report is due. The library owns
/// when and whether the report goes out; the host owns measuring the
/// machine and keeping the stamp.
pub trait Machine: Send + Sync + std::fmt::Debug {
    /// This host's IPv4 addresses for P99 world login, including loopback.
    /// Called independently of the weekly report, only when the world
    /// requests the login record. An empty list keeps the original SDK
    /// fallback to loopback followed by the connection's local IPv4 address.
    fn login_ipv4(&self) -> Vec<std::net::Ipv4Addr> {
        Vec::new()
    }

    /// When the last report went out, as the host saved it, in whole
    /// seconds since the epoch; zero when none ever did.
    fn last_reported(&self) -> u64;

    /// The machine as it stands now, measured just before the report goes
    /// out, as the official client gathers its record just before sending.
    fn measure(&self) -> SysInfo;
}

/// Whether the world is due this machine's account of itself: the official
/// comparison, `REPORT_SECONDS < now - last`, where `last` is the newer of
/// the host's saved stamp and `session`, the time this session itself sent
/// one, which the session keeps so a zone crossing back through the world
/// inside the week stays quiet even before the first report's stamp is
/// saved. A report dated in the future is never due.
#[must_use]
pub const fn is_due(saved: u64, session: u64, now: u64) -> bool {
    let last = if saved > session { saved } else { session };
    now.saturating_sub(last) > REPORT_SECONDS
}

/// What the machine is, as the session reports it to the world: the
/// fields the host measures. A field the host cannot measure stays zero or
/// empty.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SysInfo {
    /// The Windows the host reports; Windows XP Service Pack 2 by default.
    pub windows: WindowsVersion,
    /// The processor's brand string, as the CPU reports it. Longer than
    /// 50 characters is cut, as the fixed field forces.
    pub cpu: String,
    /// Physical memory in MiB. Encoding applies [the profile's limit](WindowsVersion::physical_mb).
    pub physical_mb: u32,
    /// Retained for existing host literals. Encoding always writes
    /// [the program's address space](WindowsVersion::VIRTUAL_MB) regardless of this value.
    pub virtual_mb: u32,
    /// Colour depth, in bits: the record carries it for the desktop and
    /// again for the game screen.
    pub color_depth: u32,
    /// The desktop's width.
    pub desktop_width: u32,
    /// The desktop's height.
    pub desktop_height: u32,
    /// The width of the game window in physical pixels.
    pub screen_width: u32,
    /// The height of the game window in physical pixels.
    pub screen_height: u32,
    /// The screen's refresh rate, in hertz.
    pub refresh_hz: u32,
    /// The display adapter's available texture memory, in bytes, at
    /// offset 116 (Direct3D 9's `GetAvailableTextureMem`).
    pub texture_memory: u32,
    /// The three device format checks at offset 120, one byte each, 1 where
    /// the adapter takes the format (A4R4G4B4, DXT1, DXT3).
    pub formats: [u8; 3],
    /// The display adapter's description. The graphical profile has room
    /// for 64 bytes followed by a NUL. The XP profile keeps the first 32.
    pub adapter: String,
    /// The display device name used only for the XP profile.
    pub device: String,
}

impl SysInfo {
    /// The report as the world receives it: [`OPCODE`] and exactly
    /// [`RECORD_BYTES`] bytes, laid out as the captures show. Everything
    /// not written below goes out zero, as in both captures.
    #[must_use]
    #[expect(
        clippy::indexing_slicing,
        reason = "every offset is a constant inside the buffer this function sized"
    )]
    pub fn encode(&self) -> EncodedCommand {
        let mut body = vec![0; RECORD_BYTES];
        body[..20].clone_from_slice(&by_words(&ENGINE_VERSION));
        body[20..25].clone_from_slice(&ENGINE_FLAGS);
        // The CPU's brand, in its 51-byte field: 50 at most, NUL-padded.
        put_cuts(&mut body, 25, 51, &self.cpu);
        let physical = self.windows.physical_mb(self.physical_mb);
        body[76..80].clone_from_slice(&physical.to_le_bytes());
        body[80..84].clone_from_slice(&WindowsVersion::VIRTUAL_MB.to_le_bytes());
        match self.windows {
            WindowsVersion::XpServicePack2 | WindowsVersion::XpServicePack3 => {
                put_cut(&mut body, 123, 32, &self.adapter);
                put_cuts(&mut body, 155, 33, &self.device);
            }
            WindowsVersion::Windows11 => {
                // Titanium copies the engine description up to the first
                // NUL. Why the XP capture also shows a device at byte 155
                // is unknown. Leave space for the terminator before 188.
                let adapter = self
                    .adapter
                    .split_once('\0')
                    .map_or(self.adapter.as_str(), |(name, _)| name);
                put_cuts(&mut body, 123, 65, adapter);
            }
        }
        // In every mode the engine reads the game size first, then the
        // adapter mode. The XP capture had equal sizes and cannot tell them apart.
        for (at, value) in [
            (84, self.color_depth),
            (88, self.screen_width),
            (92, self.screen_height),
            (96, 0),
            (100, self.color_depth),
            (104, self.desktop_width),
            (108, self.desktop_height),
            (112, self.refresh_hz),
            (116, self.texture_memory),
        ] {
            body[at..at + 4].clone_from_slice(&value.to_le_bytes());
        }
        body[120..123].clone_from_slice(&self.formats);
        body[188..196].clone_from_slice(&by_words(&OBSERVED_188));
        body[196..212].clone_from_slice(&by_words(&self.windows.words()));
        // The service-pack string, in its 128-byte field: 127 at most and
        // a NUL.
        put_cuts(&mut body, 216, 128, self.windows.service_pack());
        EncodedCommand {
            opcode: OPCODE,
            body,
        }
    }
}

impl Default for SysInfo {
    /// A report with nothing measured, from Windows XP Service Pack 2.
    fn default() -> Self {
        Self {
            windows: WindowsVersion::default(),
            cpu: String::new(),
            physical_mb: 0,
            virtual_mb: WindowsVersion::VIRTUAL_MB,
            color_depth: 0,
            desktop_width: 0,
            desktop_height: 0,
            screen_width: 0,
            screen_height: 0,
            refresh_hz: 0,
            texture_memory: 0,
            formats: [0; 3],
            adapter: String::new(),
            device: String::new(),
        }
    }
}

fn by_words<const N: usize>(words: &[u32; N]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(words.len() * 4);
    for word in words {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    bytes
}

/// Writes a string into a fixed, zero-filled field, cutting it to the
/// field's length less its terminator and never inside a character, as
/// the official fixed buffers force.
fn put_cuts(body: &mut [u8], at: usize, field: usize, text: &str) {
    put_cut(body, at, field - 1, text);
}

/// Writes a string into a fixed, zero-filled field of `room` bytes, cut to
/// fill it with no terminator where it is that long, never inside a
/// character.
#[expect(
    clippy::indexing_slicing,
    reason = "the text is cut to `room`, which each caller places inside the record"
)]
fn put_cut(body: &mut [u8], at: usize, room: usize, text: &str) {
    let mut take = text.len().min(room);
    while take > 0 && !text.is_char_boundary(take) {
        take -= 1;
    }
    body[at..at + take].clone_from_slice(&text.as_bytes()[..take]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report() -> SysInfo {
        SysInfo {
            windows: WindowsVersion::default(),
            cpu: "Test CPU Brand".into(),
            physical_mb: 1024,
            virtual_mb: 2048,
            color_depth: 32,
            desktop_width: 1920,
            desktop_height: 1080,
            screen_width: 1280,
            screen_height: 720,
            refresh_hz: 60,
            texture_memory: 0x3f60_0000,
            formats: [1, 0, 1],
            adapter: "Test Display Adapter".into(),
            device: "\\\\.\\DISPLAY1".into(),
        }
    }

    #[test]
    fn xp_writes_the_game_window_before_a_larger_desktop() {
        for windows in [
            WindowsVersion::XpServicePack2,
            WindowsVersion::XpServicePack3,
        ] {
            let packet = SysInfo {
                windows,
                ..report()
            }
            .encode();
            let word = |at: usize| u32::from_le_bytes(packet.body[at..at + 4].try_into().unwrap());
            assert_eq!((word(88), word(92)), (1280, 720));
            assert_eq!((word(104), word(108), word(112)), (1920, 1080, 60));
        }
    }

    #[test]
    fn the_default_logger_layout_keeps_both_sizes_at_800_by_600() {
        let packet = SysInfo {
            desktop_width: 800,
            desktop_height: 600,
            screen_width: 800,
            screen_height: 600,
            ..report()
        }
        .encode();
        assert_eq!(packet.opcode, 0x1c4c);
        assert_eq!(packet.body.len(), RECORD_BYTES);
        let word = |at: usize| u32::from_le_bytes(packet.body[at..at + 4].try_into().unwrap());
        assert_eq!(
            &packet.body[..20],
            &[1, 0, 0, 0, 6, 0, 0, 0, 7, 0, 0, 0, 1, 0, 0, 0, 0x10, 0x27, 0, 0]
        );
        assert_eq!(&packet.body[20..25], &[1, 1, 1, 0, 0]);
        assert!(packet.body[25..].starts_with(b"Test CPU Brand\0"));
        assert!(packet.body[39..76].iter().all(|&byte| byte == 0));
        assert_eq!(word(76), 1024);
        assert_eq!(word(80), 2048);
        assert_eq!(word(84), 32);
        assert_eq!(word(88), 800);
        assert_eq!(word(92), 600);
        assert_eq!(word(96), 0);
        assert_eq!(word(100), 32);
        assert_eq!(word(104), 800);
        assert_eq!(word(108), 600);
        assert_eq!(word(112), 60);
        assert_eq!(word(116), 0x3f60_0000);
        assert_eq!(&packet.body[120..123], &[1, 0, 1]);
        assert!(packet.body[123..].starts_with(b"Test Display Adapter\0"));
        assert!(packet.body[155..].starts_with(b"\\\\.\\DISPLAY1\0"));
        assert!(packet.body[143..155].iter().all(|&byte| byte == 0));
        assert!(packet.body[167..188].iter().all(|&byte| byte == 0));
        assert_eq!(word(188), 0);
        assert_eq!(word(192), 0);
        assert_eq!(
            &packet.body[196..212],
            &[2, 0, 0, 0, 5, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0]
        );
        assert_eq!(word(212), 0);
        assert!(packet.body[216..].starts_with(b"Service Pack 2\0"));
        assert!(packet.body[230..].iter().all(|&byte| byte == 0));
    }

    #[test]
    fn a_host_cannot_mix_the_windows_memory_limits() {
        for (windows, cap) in [
            (WindowsVersion::XpServicePack2, 1024),
            (WindowsVersion::XpServicePack3, 1024),
            (WindowsVersion::Windows11, 2048),
        ] {
            for ram in [0, 768, 1024, 1500, 2048, u32::MAX] {
                let body = SysInfo {
                    windows,
                    physical_mb: ram,
                    virtual_mb: 4096,
                    ..report()
                }
                .encode()
                .body;
                let word = |at: usize| u32::from_le_bytes(body[at..at + 4].try_into().unwrap());
                assert_eq!(word(76), ram.min(cap));
                assert_eq!(word(80), 2048);
            }
        }
    }

    #[test]
    fn xp_service_pack_three_changes_only_the_pack_number_and_text() {
        let mut expected = report().encode().body;
        expected[208] = 3;
        expected[216..230].copy_from_slice(b"Service Pack 3");
        let third = SysInfo {
            windows: WindowsVersion::XpServicePack3,
            ..report()
        };
        assert_eq!(third.encode().body, expected);
    }

    #[test]
    fn a_windows_11_report_uses_the_version_seen_by_the_original_program() {
        let xp = report().encode().body;
        let eleven = SysInfo {
            windows: WindowsVersion::Windows11,
            ..report()
        }
        .encode()
        .body;
        assert_eq!(
            &eleven[196..212],
            &[2, 0, 0, 0, 6, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0]
        );
        assert!(eleven[212..].iter().all(|&byte| byte == 0));
        assert_eq!(eleven[..88], xp[..88]);
        assert_eq!(eleven[96..104], xp[96..104]);
        assert_eq!(eleven[112..123], xp[112..123]);
        assert_eq!(eleven[188..196], xp[188..196]);
    }

    #[test]
    fn the_game_window_precedes_the_desktop_in_the_graphical_report() {
        let packet = SysInfo {
            windows: WindowsVersion::Windows11,
            cpu: "  Sample  CPU   ".into(),
            ..report()
        }
        .encode();
        let word = |at: usize| u32::from_le_bytes(packet.body[at..at + 4].try_into().unwrap());
        assert_eq!(packet.body.len(), RECORD_BYTES);
        assert!(packet.body[25..].starts_with(b"  Sample  CPU   \0"));
        assert_eq!((word(88), word(92)), (1280, 720));
        assert_eq!(word(96), 0);
        assert_eq!((word(104), word(108), word(112)), (1920, 1080, 60));
    }

    #[test]
    fn the_graphical_report_keeps_one_terminated_adapter_description() {
        for (name, want) in [
            ("Small".into(), "Small".into()),
            ("x".repeat(48), "x".repeat(48)),
            ("a".repeat(65), "a".repeat(64)),
            (format!("{}é", "b".repeat(63)), "b".repeat(63)),
            ("Card\0suffix".into(), "Card".into()),
        ] {
            let packet = SysInfo {
                windows: WindowsVersion::Windows11,
                adapter: name,
                ..report()
            }
            .encode();
            assert_eq!(&packet.body[123..123 + want.len()], want.as_bytes());
            assert!(packet.body[123 + want.len()..188].iter().all(|&b| b == 0));
        }
    }

    #[test]
    fn long_strings_are_cut_to_their_fields_as_the_capture_shows() {
        let long = "x".repeat(200);
        let packet = SysInfo {
            cpu: long.clone(),
            adapter: long.clone(),
            device: long,
            ..report()
        }
        .encode();
        assert_eq!(packet.body[25..75], [b'x'; 50]);
        assert_eq!(packet.body[75], 0, "the CPU field holds 50 and a NUL");
        assert_eq!(
            packet.body[123..155],
            [b'x'; 32],
            "the adapter's description fills its 32 bytes with no NUL"
        );
        assert_eq!(packet.body[155..187], [b'x'; 32]);
        assert_eq!(packet.body[187], 0, "the device name holds 32 and a NUL");
        assert_eq!(packet.body[188], 0);
    }

    #[test]
    fn the_report_is_due_a_week_less_a_second_after_the_last_one() {
        let now = 1_800_000_000;
        let saved = |ago: u64| is_due(now - ago, 0, now);
        assert!(is_due(0, 0, now), "one never sent is due");
        assert!(
            !saved(REPORT_SECONDS),
            "exactly a week less one keeps quiet"
        );
        assert!(saved(REPORT_SECONDS + 1), "a second past it speaks");
        assert!(
            !is_due(now + 60, 0, now),
            "a report from the future is not overdue"
        );
        // The session's own last send counts too, before the host's stamp
        // has caught up: a zone crossing back through the world inside the
        // week must not report twice…
        assert!(
            !is_due(0, now - 5, now),
            "a report this session just sent is not due again"
        );
        // …and the saved stamp holds just as firmly the other way round.
        assert!(!saved(60), "a fresh stamp keeps a new session quiet");
    }
}
