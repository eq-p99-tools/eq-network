//! Synthetic packet bodies shared by codec tests.

/// Little-endian words, joined.
pub(crate) fn words(values: &[u32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

#[cfg(feature = "rof2")]
pub(crate) fn check_rof2_opcodes(
    messages: impl IntoIterator<Item = (u16, u16, Vec<u8>)>,
    read: fn(u16, &[u8]) -> anyhow::Result<Option<crate::world::WorldEvent>>,
) {
    for (opcode, titanium_opcode, body) in messages {
        assert!(
            crate::message::titanium(opcode, &body).is_empty(),
            "{opcode:#06x}"
        );
        assert!(
            crate::message::eqmac(opcode, &body).is_empty(),
            "{opcode:#06x}"
        );
        assert_eq!(read(titanium_opcode, &body).unwrap(), None);
    }
}

#[cfg(feature = "rof2")]
pub(crate) fn check_rof2_world_events(messages: impl IntoIterator<Item = (u16, u16, Vec<u8>)>) {
    use crate::message::{rof2, Message, Part};

    for (opcode, _, body) in messages {
        assert!(
            matches!(rof2(opcode, &body)[..], [Message::Event(_)]),
            "{opcode:#06x}"
        );
        assert!(
            matches!(
                rof2(opcode, &[1])[..],
                [Message::Unreadable {
                    part: Part::World,
                    ..
                }]
            ),
            "{opcode:#06x}"
        );
    }
}
