//! What the server puts on the player's screen outside the chat window: a
//! popup window, and large text across the screen that fades in and out (a
//! marquee). Titanium's servers send both; `EQMac`'s send neither.
//!
//! `EQEmu` opens a popup (`OP_OnLevelMessage`, whatever its name) for
//! quests and for game masters' commands such as `#show version`. It shows
//! a marquee (`OP_Marquee`) for quests, bots, a spell effect and the
//! world's broadcasts, and, under its rule `Character:MarqueeHPUpdates`,
//! off by default, for the player's own health.
//!
//! Layout reference: `EQEmu`'s Titanium `OnLevelMessage_Struct`
//! (`common/patches/titanium_structs.h`), which `ENCODE(OP_OnLevelMessage)`
//! fills (`common/patches/titanium.cpp`), and `ClientMarqueeMessage_Struct`
//! (`common/eq_packet_structs.h`), which Titanium's wire carries as built.
//! The senders are `Client::SendPopupToClient`, `Client::SendFullPopup`,
//! `Client::SendWindow` and `Client::SendMarqueeMessage`
//! (`zone/client.cpp`).
use crate::read::{between, rest, signed_word, word};
use crate::{
    command::EncodedCommand,
    world::{until_nul, WorldEvent},
};
use anyhow::{ensure, Result};
use serde::Serialize;
use std::time::Duration;

/// `OP_OnLevelMessage`: a popup window (Titanium).
pub const POPUP_OPCODE: u16 = 0x1dde;
/// `OP_PopupResponse`: the explicitly chosen button's response (Titanium).
pub const POPUP_RESPONSE_OPCODE: u16 = 0x3816;
/// `OP_Marquee`: large text across the screen (Titanium).
pub const MARQUEE_OPCODE: u16 = 0x1d4d;

/// Titanium's popup record.
const POPUP_LENGTH: usize = 4244;
/// The popup's title field.
const TITLE: usize = 128;
/// The popup's text field.
const TEXT: usize = 4096;
/// The marquee's words before its text.
const MARQUEE_HEADER: usize = 24;

/// A popup window the server opens on the player's screen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Popup {
    /// Its title.
    pub title: String,
    /// Its text, in the client's own HTML-like markup, as sent.
    pub text: String,
    /// The sender's full word. Titanium reads its first two bytes independently
    /// for [answers](Self::asks_question) and [sound](Self::shows_sound_controls).
    pub buttons: u32,
    /// How long it stays open; None until the player closes it.
    pub duration: Option<Duration>,
    /// Its number, which the player's answer names.
    pub popup_id: u32,
    /// The No button's response ID. `EQEmu`'s Titanium encoder sets it to zero.
    pub negative_id: u32,
    /// The response ID used when the native dialog's timer expires. Zero
    /// suppresses the response, independently of the Yes/OK and No IDs.
    pub timeout_id: u32,
}

/// The locally offered dialog, scoped to one admission and one receipt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PopupOffer {
    /// Current zone admission.
    pub session_id: u64,
    /// Increases even when a replacement has the same server ID and text.
    pub serial: u64,
    /// When the server's dialog stops accepting a response.
    #[serde(skip)]
    pub expires_at: Option<std::time::Instant>,
    /// What the server sent.
    pub popup: Popup,
}

/// One explicit action on a displayed dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopupAction {
    /// OK on a notice or Yes on a question.
    Positive,
    /// No on a Yes/No question.
    Negative,
    /// Close the dialog locally.
    Dismiss,
}

impl Popup {
    /// Whether to offer Yes and No instead of OK. Titanium reads two bytes
    /// separately at 0x5537e6. Only the first chooses answers at 0x525ffc.
    #[must_use]
    pub const fn asks_question(&self) -> bool {
        self.buttons.to_le_bytes()[0] != 0
    }

    /// Whether the popup requests mute, replay and volume controls. Titanium
    /// shows these together from the second byte at 0x526043.
    #[must_use]
    pub const fn shows_sound_controls(&self) -> bool {
        self.buttons.to_le_bytes()[1] != 0
    }

    /// Whether a particular action belongs to this dialog's button layout.
    #[must_use]
    pub const fn allows(&self, action: PopupAction) -> bool {
        match action {
            PopupAction::Positive | PopupAction::Dismiss => true,
            PopupAction::Negative => self.asks_question(),
        }
    }
}

/// Encodes the response only if the chosen button has a nonzero response ID.
/// Native callbacks 0x553909 (OK/Yes) and 0x5538fb (No) supply indices
/// zero and one to 0x553886. Local dismissal is kept distinct from the
/// timer callback; it does not choose either button.
#[must_use]
pub fn titanium_response(popup: &Popup, action: PopupAction) -> Option<EncodedCommand> {
    if !popup.allows(action) {
        return None;
    }
    let (button, id) = match action {
        PopupAction::Positive => (0u32, popup.popup_id),
        PopupAction::Negative => (1u32, popup.negative_id),
        PopupAction::Dismiss => return None,
    };
    response(button, id)
}

/// Encodes only the native timer response: callback 0x553917 supplies index
/// two and the received final ID. The frame handler 0x5260fe invokes it
/// after the nonzero deadline, then hides the dialog. This is neither a
/// Yes/No choice nor a response to replacement or local dismissal.
#[must_use]
pub fn titanium_timeout_response(popup: &Popup) -> Option<EncodedCommand> {
    response(2, popup.timeout_id)
}

fn response(button: u32, id: u32) -> Option<EncodedCommand> {
    (id != 0).then(|| EncodedCommand {
        opcode: POPUP_RESPONSE_OPCODE,
        body: [button.to_le_bytes(), id.to_le_bytes()].concat(),
    })
}

/// Large text the server shows across the player's screen, fading in and
/// out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Marquee {
    /// The message type that colours it, as the chat's message types
    /// number them ([`crate::chat::ChatEvent::message_type`]).
    pub message_type: u32,
    /// How opaque it is and how many times it blinks as it fades, by
    /// `EQEmu`'s notes; `EQEmu` sends 510 unless a quest gives another.
    pub priority: u32,
    /// How long it takes to fade in.
    pub fade_in: Duration,
    /// How long it takes to fade out.
    pub fade_out: Duration,
    /// How long it shows.
    pub duration: Duration,
    /// Its text.
    pub text: String,
}

/// What Titanium's popup and marquee messages say; None for other
/// messages.
///
/// # Errors
/// Rejects malformed records of those messages.
pub(crate) fn titanium(opcode: u16, body: &[u8]) -> Result<Option<WorldEvent>> {
    Ok(Some(match opcode {
        POPUP_OPCODE => WorldEvent::Popup(titanium_popup(body)?),
        MARQUEE_OPCODE => WorldEvent::Marquee(titanium_marquee(body)?),
        _ => return Ok(None),
    }))
}

/// A text field's text, which a NUL ends within the field.
fn field(bytes: &[u8], what: &str) -> Result<String> {
    ensure!(bytes.contains(&0), "{what} without its end");
    Ok(String::from_utf8_lossy(until_nul(bytes)).into_owned())
}

/// Decodes Titanium's `OP_OnLevelMessage` (4,244 bytes): the title in 128
/// bytes and the text in 4,096, each ended by a NUL within its field; the
/// buttons, how long it stays open in milliseconds (0xffffffff until the
/// player closes it) and the popup's number, each 32 bits; then the No
/// response ID and the timeout response ID. Native receive 0x55377e copies
/// all three IDs. It clamps negative durations to zero, and 0x525fbc sets
/// no deadline for zero.
///
/// # Errors
/// Rejects a wrong length, and a title or text that fills its field.
fn titanium_popup(body: &[u8]) -> Result<Popup> {
    ensure!(body.len() == POPUP_LENGTH, "invalid popup length");
    let words = TITLE + TEXT;
    let duration = signed_word(body, words + 4)?;
    Ok(Popup {
        title: field(between(body, 0, TITLE)?, "popup title")?,
        text: field(between(body, TITLE, words)?, "popup text")?,
        buttons: word(body, words)?,
        duration: u64::try_from(duration)
            .ok()
            .filter(|duration| *duration != 0)
            .map(Duration::from_millis),
        popup_id: word(body, words + 8)?,
        negative_id: word(body, words + 12)?,
        timeout_id: word(body, words + 16)?,
    })
}

/// Decodes `OP_Marquee`: the message type, a word `EQEmu` always sets to
/// 10, the priority, and how long the text takes to fade in and out and
/// how long it shows, in milliseconds, each 32 bits; then the text and its
/// NUL, which `EQEmu` sizes the record to fit.
///
/// # Errors
/// Rejects a record too short for its words and one that does not end its
/// text.
fn titanium_marquee(body: &[u8]) -> Result<Marquee> {
    ensure!(body.len() > MARQUEE_HEADER, "truncated marquee");
    ensure!(body.last() == Some(&0), "marquee text without its end");
    let millis =
        |at: usize| -> Result<Duration> { Ok(Duration::from_millis(word(body, at)?.into())) };
    Ok(Marquee {
        message_type: word(body, 0)?,
        priority: word(body, 8)?,
        fade_in: millis(12)?,
        fade_out: millis(16)?,
        duration: millis(20)?,
        text: String::from_utf8_lossy(until_nul(rest(body, MARQUEE_HEADER)?)).into_owned(),
    })
}

/// What became of a popup the player answered, for one admission in an
/// [`Admitted`](crate::stamp::Admitted) envelope.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum PopupAnswer {
    /// The identified dialog was closed by the worker.
    Closed {
        /// The dialog that closed.
        serial: u64,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::titanium_update;

    /// A popup's record as `EQEmu`'s Titanium encoder writes it.
    fn popup(title: &[u8], text: &[u8], words: [u32; 3]) -> Vec<u8> {
        let mut body = vec![0; POPUP_LENGTH];
        body[..title.len()].copy_from_slice(title);
        body[TITLE..TITLE + text.len()].copy_from_slice(text);
        for (index, value) in words.into_iter().chain([0, u32::MAX]).enumerate() {
            let at = TITLE + TEXT + index * 4;
            body[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        body
    }

    #[test]
    fn popups_keep_their_title_text_buttons_and_time() {
        // A game master's command: one button, open until closed.
        let body = popup(
            b"Synthetic window",
            b"Line <c \"#00FF00\">one</c>",
            [0, u32::MAX, 0],
        );
        assert_eq!(
            titanium_update(POPUP_OPCODE, &body).unwrap(),
            Some(WorldEvent::Popup(Popup {
                title: "Synthetic window".into(),
                text: "Line <c \"#00FF00\">one</c>".into(),
                buttons: 0,
                duration: None,
                popup_id: 0,
                negative_id: 0,
                timeout_id: u32::MAX,
            }))
        );
        // A quest's question with two buttons, open for ten seconds.
        let body = popup(b"A question", b"Will you help?", [1, 10_000, 42]);
        assert_eq!(
            titanium(POPUP_OPCODE, &body).unwrap(),
            Some(WorldEvent::Popup(Popup {
                title: "A question".into(),
                text: "Will you help?".into(),
                buttons: 1,
                duration: Some(Duration::from_secs(10)),
                popup_id: 42,
                negative_id: 0,
                timeout_id: u32::MAX,
            }))
        );
        // The longest title and text fit with their NULs; one more byte
        // does not.
        let longest = popup(&[b'a'; TITLE - 1], &[b'b'; TEXT - 1], [0; 3]);
        assert!(titanium(POPUP_OPCODE, &longest).is_ok());
        for at in [TITLE - 1, TITLE + TEXT - 1] {
            let mut full = longest.clone();
            full[at] = b'c';
            assert!(titanium(POPUP_OPCODE, &full).is_err(), "{at}");
        }
        assert!(titanium(POPUP_OPCODE, &body[..POPUP_LENGTH - 1]).is_err());
        assert!(titanium(POPUP_OPCODE, &[body, vec![0]].concat()).is_err());
    }

    #[test]
    fn an_explicit_button_uses_only_its_own_nonzero_response_id() {
        let mut body = popup(b"Question", b"Choose", [1, 0, 42]);
        let at = TITLE + TEXT + 12;
        body[at..at + 4].copy_from_slice(&65u32.to_le_bytes());
        let offer = titanium_popup(&body).unwrap();
        assert_eq!(offer.duration, None);
        let yes = titanium_response(&offer, PopupAction::Positive).unwrap();
        let no = titanium_response(&offer, PopupAction::Negative).unwrap();
        assert_eq!(yes.opcode, POPUP_RESPONSE_OPCODE);
        assert_eq!(yes.body, [0, 0, 0, 0, 42, 0, 0, 0]);
        assert_eq!(no.body, [1, 0, 0, 0, 65, 0, 0, 0]);
        assert!(titanium_response(&offer, PopupAction::Dismiss).is_none());
        let zero_yes = Popup {
            popup_id: 0,
            ..offer.clone()
        };
        assert!(titanium_response(&zero_yes, PopupAction::Positive).is_none());
        assert_eq!(
            titanium_response(&zero_yes, PopupAction::Negative)
                .unwrap()
                .body,
            no.body
        );
        let zero_no = Popup {
            negative_id: 0,
            ..offer
        };
        assert!(titanium_response(&zero_no, PopupAction::Negative).is_none());
        assert_eq!(
            titanium_response(&zero_no, PopupAction::Positive)
                .unwrap()
                .body,
            yes.body
        );
    }

    #[test]
    fn a_zero_first_byte_keeps_ok_even_with_sound_controls() {
        for buttons in [0, 256, 0xffff_ff00] {
            let mut body = popup(b"Notice", b"Read", [buttons, 0, 42]);
            body[TITLE + TEXT + 12..TITLE + TEXT + 16].copy_from_slice(&65_u32.to_le_bytes());
            let offer = titanium_popup(&body).unwrap();
            assert_eq!(offer.buttons, buttons);
            assert!(!offer.asks_question());
            assert_eq!(
                titanium_response(&offer, PopupAction::Positive)
                    .unwrap()
                    .body,
                [0, 0, 0, 0, 42, 0, 0, 0]
            );
            assert!(!offer.allows(PopupAction::Negative));
            assert!(titanium_response(&offer, PopupAction::Negative).is_none());
        }
    }

    #[test]
    fn any_nonzero_first_byte_offers_both_answers() {
        for buttons in [1, 2, 3, 100, 257, u32::MAX] {
            let body = popup(b"Question", b"Choose", [buttons, 0, 42]);
            let offer = titanium_popup(&body).unwrap();
            assert_eq!(offer.buttons, buttons);
            assert!(offer.asks_question(), "{buttons}");
            assert!(offer.allows(PopupAction::Positive));
            assert!(offer.allows(PopupAction::Negative));
            assert!(titanium_response(&offer, PopupAction::Negative).is_none());
            assert!(titanium_response(&offer, PopupAction::Dismiss).is_none());
        }
    }

    #[test]
    fn only_the_second_byte_requests_sound_controls() {
        for (buttons, sound) in [
            (100, false),
            (256, true),
            (257, true),
            (0x0200, true),
            (0xffff_0001, false),
        ] {
            let body = popup(b"Notice", b"Read", [buttons, 0, 0]);
            assert_eq!(
                titanium_popup(&body).unwrap().shows_sound_controls(),
                sound,
                "{buttons}"
            );
        }
    }

    #[test]
    fn the_timer_keeps_its_own_response_id_and_never_chooses_a_button() {
        let mut body = popup(b"Question", b"Choose", [1, 10_000, 42]);
        body[TITLE + TEXT + 12..TITLE + TEXT + 16].copy_from_slice(&65_u32.to_le_bytes());
        for id in [0_u32, 77, u32::MAX] {
            body[TITLE + TEXT + 16..].copy_from_slice(&id.to_le_bytes());
            let offer = titanium_popup(&body).unwrap();
            assert_eq!(offer.timeout_id, id);
            assert_eq!(
                titanium_response(&offer, PopupAction::Positive)
                    .unwrap()
                    .body,
                [0_u32.to_le_bytes(), 42_u32.to_le_bytes()].concat()
            );
            assert_eq!(
                titanium_response(&offer, PopupAction::Negative)
                    .unwrap()
                    .body,
                [1_u32.to_le_bytes(), 65_u32.to_le_bytes()].concat()
            );
            assert!(titanium_response(&offer, PopupAction::Dismiss).is_none());
            let timeout = titanium_timeout_response(&offer);
            if id == 0 {
                assert!(timeout.is_none());
            } else {
                let timeout = timeout.unwrap();
                assert_eq!(timeout.opcode, POPUP_RESPONSE_OPCODE);
                assert_eq!(
                    timeout.body,
                    [2_u32.to_le_bytes(), id.to_le_bytes()].concat()
                );
            }
        }
        for duration in [0_u32, u32::MAX, 0x8000_0000] {
            body[TITLE + TEXT + 4..TITLE + TEXT + 8].copy_from_slice(&duration.to_le_bytes());
            assert_eq!(titanium_popup(&body).unwrap().duration, None);
        }
    }

    #[test]
    fn marquees_keep_their_look_times_and_text() {
        let mut body: Vec<u8> = [15_u32, 10, 510, 0, 3000, 5000]
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        body.extend_from_slice(b"A synthetic announcement\0");
        assert_eq!(
            titanium_update(MARQUEE_OPCODE, &body).unwrap(),
            Some(WorldEvent::Marquee(Marquee {
                message_type: 15,
                priority: 510,
                fade_in: Duration::ZERO,
                fade_out: Duration::from_secs(3),
                duration: Duration::from_secs(5),
                text: "A synthetic announcement".into(),
            }))
        );
        assert!(titanium(MARQUEE_OPCODE, &body[..body.len() - 1]).is_err());
        assert!(titanium(MARQUEE_OPCODE, &body[..MARQUEE_HEADER]).is_err());
        assert!(titanium(MARQUEE_OPCODE, &[]).is_err());
        assert_eq!(titanium(0x1234, &body).unwrap(), None);
    }
}
