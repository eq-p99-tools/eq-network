//! Exact Titanium spawn observations, separate from the legacy door projection.
use crate::doors::{door_records, Door, TITANIUM_RECORD};
use crate::read::{between, half};
use anyhow::Result;

/// One validated Titanium spawn record and its uninterpreted trailing bytes.
/// This observation confers no permission to use the door.
#[derive(Clone, PartialEq)]
pub struct Record {
    door: Door,
    tail: [u8; 12],
}

impl Record {
    /// The existing definition, with no invented tail field or changed action.
    #[must_use]
    pub const fn door(&self) -> &Door {
        &self.door
    }

    /// The exact received bytes at offsets 68 through 79, including zero bytes.
    #[must_use]
    pub const fn tail(&self) -> &[u8; 12] {
        &self.tail
    }

    /// Separates this observation's legacy definition and exact tail.
    #[must_use]
    pub fn into_parts(self) -> (Door, [u8; 12]) {
        (self.door, self.tail)
    }
}

/// Reads a Titanium spawn table with the same atomic validation as the legacy decoder.
/// Empty tables are valid. No other generation's record is accepted here implicitly.
///
/// # Errors
/// Rejects partial records, more than 500 records, repeated nonstatic IDs,
/// and nonfinite placement coordinates, exactly as the legacy decoder does.
pub fn decode(body: &[u8]) -> Result<Vec<Record>> {
    door_records(
        body,
        TITANIUM_RECORD,
        |record| Ok(half(record, 52)?),
        |door, record| {
            Ok(Record {
                door,
                tail: between(record, 68, 80)?.try_into()?,
            })
        },
    )
}

#[cfg(test)]
mod tests;
