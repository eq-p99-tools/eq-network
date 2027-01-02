//! `RoF2`'s `/who all`: the request the world reads and the answer it
//! writes, inferred from `EQEmu`'s source and eqoxide's notes of a `RoF2`
//! server's answer; the answer's header offsets were read against a live
//! `RoF2` world.
//!
//! The request is the Titanium request with 64 bytes of padding before its
//! filter words and a closing word naming the scope (`Who_All_Struct` in
//! `common/patches/rof2_structs.h`). The answer is the Titanium answer's
//! records with one more word after each line's string number.
use crate::command::EncodedCommand;
use crate::read::{between, rest, until_nul, word};
use crate::who::{Reader, WhoFilter, WhoList, ANY, HEADING_LENGTH, MAX_TEXT};
use anyhow::{ensure, Result};

/// `OP_WhoAllRequest` (`utils/patches/patch_RoF2.conf`; inferred).
pub const REQUEST_OPCODE: u16 = 0x674b;
/// `OP_WhoAllResponse` (`utils/patches/patch_RoF2.conf`; inferred).
pub const RESPONSE_OPCODE: u16 = 0x578c;
/// The request's length.
const REQUEST_LENGTH: usize = 156;
/// The request's scope word for everyone in the world (`/who all`).
const WORLD: u32 = 3;
/// Where the answer gives the number of players.
const COUNT_OFFSET: usize = 44;

/// Asks the world who is online.
///
/// # Errors
/// Rejects text longer than [`MAX_TEXT`] bytes or holding a NUL.
pub fn request(filter: &WhoFilter) -> Result<EncodedCommand> {
    let text = filter.text.as_bytes();
    ensure!(
        text.len() <= MAX_TEXT && !text.contains(&0),
        "who text must be at most {MAX_TEXT} bytes without NUL"
    );
    let (low, high) = filter
        .levels
        .map_or((ANY, ANY), |(low, high)| (u32::from(low), u32::from(high)));
    let words = [
        filter.race.unwrap_or(ANY),
        filter.class.map_or(ANY, u32::from),
        low,
        high,
        // Anything but "any" asks for game masters only.
        if filter.game_masters { 1 } else { ANY },
        filter.guild.unwrap_or(ANY),
        WORLD,
    ];
    let mut body = Vec::with_capacity(REQUEST_LENGTH);
    body.extend_from_slice(text);
    body.resize(128, 0);
    for value in words {
        body.extend_from_slice(&value.to_le_bytes());
    }
    Ok(EncodedCommand {
        opcode: REQUEST_OPCODE,
        body,
    })
}

/// Decodes the world's answer. The list ends at the first zeroed player, as
/// the other generations' does.
///
/// # Errors
/// Rejects an answer too short for its heading, or one that ends inside a
/// player.
pub fn decode(body: &[u8]) -> Result<WhoList> {
    ensure!(body.len() >= HEADING_LENGTH, "who answer too short");
    let rule = between(body, 8, 35)?;
    let count = word(body, COUNT_OFFSET)?;
    let mut reader = Reader(rest(body, HEADING_LENGTH)?);
    let mut players = Vec::new();
    while players.len() < usize::try_from(count).unwrap_or(usize::MAX)
        && reader.0.iter().any(|byte| *byte != 0)
    {
        players.push(reader.player(true)?);
    }
    Ok(WhoList {
        heading: word(body, 4)?,
        rule: String::from_utf8_lossy(until_nul(rule)).into_owned(),
        closing: word(body, 40)?,
        count,
        players,
    })
}

/// What one of this module's messages says; None for another opcode.
///
/// # Errors
/// Refuses an answer [`decode`] refuses.
pub fn read(opcode: u16, body: &[u8]) -> Result<Option<crate::world::WorldEvent>> {
    if opcode != RESPONSE_OPCODE {
        return Ok(None);
    }
    Ok(Some(crate::world::WorldEvent::WhoList(decode(body)?)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push(body: &mut Vec<u8>, value: u32) {
        body.extend_from_slice(&value.to_le_bytes());
    }

    fn text(body: &mut Vec<u8>, value: &str) {
        body.extend_from_slice(value.as_bytes());
        body.push(0);
    }

    /// An answer with a heading, `names` as players and the given count word.
    fn answer(names: &[&str]) -> Vec<u8> {
        let mut body = vec![0; HEADING_LENGTH];
        body[4..8].copy_from_slice(&5001_u32.to_le_bytes());
        body[8..13].copy_from_slice(b"-----");
        body[40..44].copy_from_slice(&5036_u32.to_le_bytes());
        let count = u32::try_from(names.len()).unwrap();
        body[COUNT_OFFSET..COUNT_OFFSET + 4].copy_from_slice(&count.to_le_bytes());
        for name in names {
            push(&mut body, 5025); // line
            push(&mut body, 0); // the word `RoF2` adds
            push(&mut body, ANY); // pid string
            text(&mut body, name);
            push(&mut body, ANY); // rank
            text(&mut body, "<Guild>");
            push(&mut body, ANY); // status
            push(&mut body, ANY); // tag
            push(&mut body, 5006); // zone line
            push(&mut body, 202); // zone
            push(&mut body, 3); // class
            push(&mut body, 17); // level
            push(&mut body, 1); // race
            text(&mut body, ""); // account
            push(&mut body, 0);
        }
        body
    }

    #[test]
    fn a_request_is_156_bytes_with_the_filter_after_the_padding_and_the_scope_last() {
        let sent = request(&WhoFilter {
            text: "Abc".into(),
            race: Some(2),
            class: Some(3),
            levels: Some((4, 5)),
            game_masters: true,
            guild: Some(9),
        })
        .unwrap();
        assert_eq!(sent.opcode, 0x674b);
        assert_eq!(sent.body.len(), 156);
        assert_eq!(&sent.body[..4], b"Abc\0");
        assert!(sent.body[4..128].iter().all(|byte| *byte == 0));
        let words: Vec<u32> = sent.body[128..]
            .chunks(4)
            .map(|word| u32::from_le_bytes(word.try_into().unwrap()))
            .collect();
        assert_eq!(words, [2, 3, 4, 5, 1, 9, 3]);
        let anyone = request(&WhoFilter::default()).unwrap();
        assert!(anyone.body[128..152].iter().all(|byte| *byte == 0xff));
        assert!(request(&WhoFilter {
            text: "x".repeat(MAX_TEXT + 1),
            ..WhoFilter::default()
        })
        .is_err());
    }

    #[test]
    fn an_answer_lists_its_players_through_the_widened_records() {
        let list = decode(&answer(&["Alpha", "Beta"])).unwrap();
        assert_eq!((list.heading, list.closing, list.count), (5001, 5036, 2));
        let names: Vec<&str> = list
            .players
            .iter()
            .map(|player| player.name.as_str())
            .collect();
        assert_eq!(names, ["Alpha", "Beta"]);
        let player = &list.players[0];
        assert_eq!(
            (player.line, player.class, player.level, player.race),
            (5025, 3, 17, 1)
        );
        assert_eq!(player.zone, Some((5006, 202)));
        assert_eq!(player.guild, "<Guild>");
    }

    #[test]
    fn a_short_or_cut_answer_is_refused_and_another_opcode_is_not_taken() {
        assert!(decode(&[0; 10]).is_err());
        let mut cut = answer(&["Alpha"]);
        cut.truncate(cut.len() - 12);
        assert!(decode(&cut).is_err());
        assert!(read(0x1234, &[]).unwrap().is_none());
        assert!(read(RESPONSE_OPCODE, &answer(&["Alpha"]))
            .unwrap()
            .is_some());
    }
}
