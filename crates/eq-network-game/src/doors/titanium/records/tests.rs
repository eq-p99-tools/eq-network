use super::*;
use crate::doors::{decode as legacy, DoorUpdate};

fn record(id: u8, tail: [u8; 12]) -> [u8; 80] {
    let mut body = [0; 80];
    body[..4].copy_from_slice(b"TEST");
    body[52..54].copy_from_slice(&100_u16.to_le_bytes());
    body[60] = id;
    body[64..68].copy_from_slice(&0x0102_0304_u32.to_le_bytes());
    body[68..].copy_from_slice(&tail);
    body
}

#[test]
fn exact_tail_and_parameter_are_independent_observations() {
    let tail = [0x80, 1, 2, 3, 4, 0xff, 6, 7, 8, 9, 0, 11];
    let records = decode(&record(7, tail)).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].tail(), &tail);
    assert_eq!(records[0].door().parameter, 0x0102_0304);
    assert_eq!(records[0].door().state_at_spawn, 0);
    assert_eq!(records[0].door().action, None);
    let projected = records
        .into_iter()
        .map(|record| record.into_parts().0)
        .collect();
    assert_eq!(
        legacy(0x4c24, &record(7, tail)).unwrap(),
        Some(DoorUpdate::Spawn(projected))
    );
}

#[test]
fn zero_is_received_and_tail_changes_do_not_change_the_legacy_projection() {
    let zero = record(7, [0; 12]);
    let other = record(7, [0x7f; 12]);
    assert_eq!(decode(&zero).unwrap()[0].tail(), &[0; 12]);
    assert_eq!(
        legacy(0x4c24, &zero).unwrap(),
        legacy(0x4c24, &other).unwrap()
    );
    assert_ne!(
        decode(&zero).unwrap()[0].tail(),
        decode(&other).unwrap()[0].tail()
    );
}

#[test]
fn atomic_validation_keeps_all_existing_table_limits() {
    let one = record(7, [0; 12]);
    for length in [1, 68, 79, 81] {
        assert!(decode(&vec![0; length]).is_err());
    }
    assert!(decode(&[one, one].concat()).is_err());
    let mut bad = record(8, [1; 12]);
    bad[40..44].copy_from_slice(&f32::NAN.to_le_bytes());
    assert!(decode(&[one, bad].concat()).is_err());
    assert!(decode(&record(255, [0; 12]).repeat(500)).is_ok());
    assert!(decode(&record(255, [0; 12]).repeat(501)).is_err());
    assert!(decode(&[]).unwrap().is_empty());
}

#[test]
fn repeated_static_records_preserve_order_and_exact_tails() {
    let records = decode(&[record(255, [1; 12]), record(255, [2; 12])].concat()).unwrap();
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].tail(), &[1; 12]);
    assert_eq!(records[1].tail(), &[2; 12]);
}
