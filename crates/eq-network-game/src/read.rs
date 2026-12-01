//! One bounds-checked reader for every decoder.
//!
//! A server's record is read at fixed offsets. Each function here reads one
//! field and gives [`Short`](crate::read::Short) when the record ends before
//! the field does, so a short or odd packet becomes an unreadable-message
//! report and never a panic on the session's thread. Numbers are little-endian, as every
//! client generation's application records are.

use std::fmt;

/// A field that lies outside its record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Short {
    /// Where the field starts.
    pub at: usize,
    /// How many bytes the field takes.
    pub width: usize,
    /// How long the record is.
    pub length: usize,
}

impl fmt::Display for Short {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "a {}-byte field at offset {} lies outside a {}-byte record",
            self.width, self.at, self.length
        )
    }
}

impl std::error::Error for Short {}

/// The `width` bytes at `at`.
///
/// # Errors
/// Returns [`Short`] when the record ends before the field does.
pub fn span(body: &[u8], at: usize, width: usize) -> Result<&[u8], Short> {
    at.checked_add(width)
        .and_then(|end| body.get(at..end))
        .ok_or(Short {
            at,
            width,
            length: body.len(),
        })
}

/// The bytes from `start` up to, and not including, `end`.
///
/// # Errors
/// Returns [`Short`] when the record ends before `end`, or `end` comes
/// before `start`.
pub fn between(body: &[u8], start: usize, end: usize) -> Result<&[u8], Short> {
    body.get(start..end).ok_or(Short {
        at: start,
        width: end.saturating_sub(start),
        length: body.len(),
    })
}

/// Everything from `at` to the record's end, which may be nothing.
///
/// # Errors
/// Returns [`Short`] when the record ends before `at`.
pub fn rest(body: &[u8], at: usize) -> Result<&[u8], Short> {
    body.get(at..).ok_or(Short {
        at,
        width: 0,
        length: body.len(),
    })
}

/// The `N` bytes at `at`, by value.
///
/// # Errors
/// Returns [`Short`] when the record ends before the field does.
pub fn array<const N: usize>(body: &[u8], at: usize) -> Result<[u8; N], Short> {
    let mut bytes = [0; N];
    bytes.copy_from_slice(span(body, at, N)?);
    Ok(bytes)
}

/// The byte at `at`.
///
/// # Errors
/// Returns [`Short`] when the record ends before the field does.
pub fn byte(body: &[u8], at: usize) -> Result<u8, Short> {
    array(body, at).map(|[byte]| byte)
}

/// The 16-bit number at `at`.
///
/// # Errors
/// Returns [`Short`] when the record ends before the field does.
pub fn half(body: &[u8], at: usize) -> Result<u16, Short> {
    array(body, at).map(u16::from_le_bytes)
}

/// The signed 16-bit number at `at`.
///
/// # Errors
/// Returns [`Short`] when the record ends before the field does.
pub fn signed_half(body: &[u8], at: usize) -> Result<i16, Short> {
    array(body, at).map(i16::from_le_bytes)
}

/// The 32-bit number at `at`.
///
/// # Errors
/// Returns [`Short`] when the record ends before the field does.
pub fn word(body: &[u8], at: usize) -> Result<u32, Short> {
    array(body, at).map(u32::from_le_bytes)
}

/// One value for each index below `N`, in order, or the first [`Short`] that
/// reading one gives; nothing is read after it.
///
/// # Errors
/// Returns the first error `read` returns.
pub fn each<T: Default, const N: usize>(
    mut read: impl FnMut(usize) -> Result<T, Short>,
) -> Result<[T; N], Short> {
    let mut short = None;
    let values = std::array::from_fn(|index| {
        if short.is_some() {
            return T::default();
        }
        read(index).unwrap_or_else(|error| {
            short = Some(error);
            T::default()
        })
    });
    short.map_or(Ok(values), Err)
}

/// The 32-bit numbers at each of `offsets`, in that order.
///
/// # Errors
/// Returns [`Short`] when the record ends before one of the fields does.
pub fn words<const N: usize>(body: &[u8], offsets: [usize; N]) -> Result<[u32; N], Short> {
    let mut words = [0; N];
    for (word, at) in words.iter_mut().zip(offsets) {
        *word = self::word(body, at)?;
    }
    Ok(words)
}

/// The signed 32-bit number at `at`.
///
/// # Errors
/// Returns [`Short`] when the record ends before the field does.
pub fn signed_word(body: &[u8], at: usize) -> Result<i32, Short> {
    array(body, at).map(i32::from_le_bytes)
}

/// The 64-bit number at `at`.
///
/// # Errors
/// Returns [`Short`] when the record ends before the field does.
pub fn long(body: &[u8], at: usize) -> Result<u64, Short> {
    array(body, at).map(u64::from_le_bytes)
}

/// The 32-bit float at `at`, whatever its bits say: a caller that needs a
/// finite number checks for one.
///
/// # Errors
/// Returns [`Short`] when the record ends before the field does.
pub fn float(body: &[u8], at: usize) -> Result<f32, Short> {
    array(body, at).map(f32::from_le_bytes)
}

/// The bytes of `bytes` before its first NUL, or all of them without one.
#[must_use]
pub fn until_nul(bytes: &[u8]) -> &[u8] {
    bytes
        .iter()
        .position(|&byte| byte == 0)
        .and_then(|end| bytes.get(..end))
        .unwrap_or(bytes)
}

/// The text in the `width`-byte field at `at`: what precedes its first NUL,
/// with bytes that are not UTF-8 replaced.
///
/// # Errors
/// Returns [`Short`] when the record ends before the field does.
pub fn text(body: &[u8], at: usize, width: usize) -> Result<String, Short> {
    span(body, at, width).map(|field| String::from_utf8_lossy(until_nul(field)).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: [u8; 8] = [0x01, 0x02, 0x03, 0x84, 0x00, 0x00, 0x80, 0x3f];

    #[test]
    fn numbers_are_little_endian() {
        assert_eq!(byte(&BODY, 3), Ok(0x84));
        assert_eq!(half(&BODY, 0), Ok(0x0201));
        assert_eq!(signed_half(&BODY, 2), Ok(i16::from_le_bytes([0x03, 0x84])));
        assert_eq!(word(&BODY, 0), Ok(0x8403_0201));
        assert_eq!(signed_word(&BODY, 0), Ok(0x8403_0201_u32.cast_signed()));
        assert_eq!(long(&BODY, 0), Ok(0x3f80_0000_8403_0201));
        assert_eq!(float(&BODY, 4), Ok(1.0));
        assert_eq!(array(&BODY, 6), Ok([0x80, 0x3f]));
        assert_eq!(words(&BODY, [4, 0]), Ok([0x3f80_0000, 0x8403_0201]));
        assert!(words(&BODY, [0, 5]).is_err());
    }

    #[test]
    fn a_field_may_end_exactly_at_the_records_end() {
        assert_eq!(word(&BODY, 4), Ok(0x3f80_0000));
        assert_eq!(span(&BODY, 8, 0), Ok(&[][..]));
        assert_eq!(rest(&BODY, 8), Ok(&[][..]));
        assert_eq!(rest(&BODY, 6), Ok(&[0x80, 0x3f][..]));
        assert_eq!(between(&BODY, 6, 8), Ok(&[0x80, 0x3f][..]));
        assert_eq!(between(&BODY, 8, 8), Ok(&[][..]));
    }

    #[test]
    fn each_gives_every_value_in_order_or_the_first_short_and_reads_no_further() {
        assert_eq!(each(|index| half(&BODY, index * 2)), Ok([0x0201, 0x8403]));
        let mut asked = Vec::new();
        let short: Result<[u16; 4], Short> = each(|index| {
            asked.push(index);
            half(&BODY, 5 + index * 2)
        });
        assert_eq!(
            short,
            Err(Short {
                at: 7,
                width: 2,
                length: 8
            })
        );
        assert_eq!(asked, [0, 1]);
    }

    #[test]
    fn bytes_between_two_offsets_must_lie_in_the_record_and_in_order() {
        assert_eq!(between(&BODY, 0, 2), Ok(&[0x01, 0x02][..]));
        assert!(between(&BODY, 6, 9).is_err());
        assert!(between(&BODY, 9, 9).is_err());
        // A slice would panic on an end before its start.
        assert!(between(&BODY, 4, 2).is_err());
    }

    #[test]
    fn a_field_past_the_end_is_short_and_says_where() {
        let short = Short {
            at: 5,
            width: 4,
            length: 8,
        };
        assert_eq!(word(&BODY, 5), Err(short));
        assert_eq!(
            short.to_string(),
            "a 4-byte field at offset 5 lies outside a 8-byte record"
        );
        assert!(byte(&BODY, 8).is_err());
        assert!(half(&[], 0).is_err());
        assert!(rest(&BODY, 9).is_err());
    }

    #[test]
    fn an_offset_too_large_to_add_to_is_short_and_not_a_panic() {
        assert!(span(&BODY, usize::MAX, 2).is_err());
        assert!(word(&BODY, usize::MAX - 1).is_err());
        assert!(text(&BODY, usize::MAX, usize::MAX).is_err());
    }

    #[test]
    fn text_stops_at_the_first_nul_and_replaces_what_is_not_utf8() {
        assert_eq!(text(b"ab\0cd", 0, 5).as_deref(), Ok("ab"));
        assert_eq!(text(b"abcd", 1, 3).as_deref(), Ok("bcd"));
        assert_eq!(text(b"a\xffb\0", 0, 4).as_deref(), Ok("a\u{fffd}b"));
        assert_eq!(text(b"\0", 0, 1).as_deref(), Ok(""));
        assert!(text(b"ab", 0, 3).is_err());
        assert_eq!(until_nul(b"no nul"), b"no nul");
    }
}
