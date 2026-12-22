//! Which datagrams a captured record holds.
use super::tests::{packet, session};

#[test]
fn a_record_is_a_datagram_when_it_ends_in_the_crc_of_the_rest() {
    let (session, _peer) = session();
    let exact = packet(&session, 9, 0, &[4, 16, 1]);
    assert_eq!(session.recorded_datagrams(&exact), Some(vec![&exact[..]]));
    let mut damaged = exact.clone();
    damaged[4] ^= 1;
    for bad in [&damaged[..], &exact[..exact.len() - 1], &exact[..3], &[]] {
        assert_eq!(session.recorded_datagrams(bad), None, "{bad:02x?}");
    }
    // The two kinds that carry no CRC.
    for bare in [&[0, 2, 1, 2, 3][..], &[0, 0x1d, 0, 0, 0, 0]] {
        assert_eq!(session.recorded_datagrams(bare), Some(vec![bare]));
    }
}

#[test]
fn a_joined_record_splits_into_equal_datagrams_and_a_shorter_last() {
    let (session, _peer) = session();
    let equal = [0, 1].map(|sequence| packet(&session, 9, sequence, &[4, 16, 1]));
    let last = packet(&session, 9, 2, &[4, 16]);
    let joined = [&equal[0][..], &equal[1], &last].concat();
    assert_eq!(
        session.recorded_datagrams(&joined),
        Some(vec![&equal[0][..], &equal[1], &last])
    );
    let longer_last = [&last[..], &equal[0]].concat();
    assert_eq!(session.recorded_datagrams(&longer_last), None);
}

#[test]
fn a_session_without_a_crc_takes_every_record_whole() {
    let (mut session, _peer) = session();
    session.crc_bytes = 0;
    let record = [0, 9, 0, 0, 4, 16];
    assert_eq!(session.recorded_datagrams(&record), Some(vec![&record[..]]));
}
