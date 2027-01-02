//! Made-up requests; the numbers are the two patch files'.
use super::*;
use crate::abilities::Ability;

const PLAYER: Sender<'static> = Sender {
    name: "Tester",
    spawn_id: Some(7),
};

fn sent(request: &Request) -> EncodedCommand {
    encode(request, PLAYER).unwrap()
}

#[test]
fn each_request_goes_out_in_titaniums_body_under_rof2s_opcode() {
    for (request, opcode, length) in [
        (Request::Jump, 0x31f4, 0),
        (Request::SafeFall, 0x2219, 0),
        (Request::Assist(5), 0x4478, 4),
        (Request::Surname("Abc".into()), 0x0423, 100),
        (Request::RequestTitles, 0x6344, 0),
        (Request::YellForHelp, 0x4e56, 0),
        (Request::Unhide, 0x0971, 8),
        (Request::SetAway(true), 0x0971, 8),
        (Request::SetLooking(true), 0x6060, 80),
        (Request::TrackingList, 0x17e5, 0),
        (Request::TrackingPressed, 0x4577, 0),
        (Request::TrackSpawn(5), 0x695e, 4),
        (Request::Random { low: 1, high: 100 }, 0x7b10, 8),
        (Request::DropCorpse { corpse: None }, 0x7037, 1),
        (Request::DragCorpse("Abc".into()), 0x0904, 152),
        (Request::SummonCorpse("Abc".into()), 0x486f, 152),
        (
            Request::Consent {
                name: "Abc".into(),
                given: true,
            },
            0x1fd1,
            4,
        ),
        (
            Request::Consent {
                name: "Abc".into(),
                given: false,
            },
            0x7a45,
            4,
        ),
        (Request::Depart, 0x7280, 4),
        (Request::Rewind, 0x1745, 0),
        (Request::Trade(9), 0x77b5, 8),
        (
            Request::AnswerTrade {
                asker: 9,
                refusal: None,
            },
            0x14bf,
            8,
        ),
        (Request::AcceptTrade { with: 9 }, 0x69e2, 8),
        (Request::CancelTrade { with: 9 }, 0x354c, 8),
        (
            Request::Ability {
                ability: Ability::FeignDeath,
                target: None,
            },
            0x52fa,
            12,
        ),
    ] {
        let sent = sent(&request);
        assert_eq!(
            (sent.opcode, sent.body.len()),
            (opcode, length),
            "{request:?}"
        );
        assert_eq!(
            sent.body,
            request::titanium(&request, PLAYER).unwrap().body,
            "{request:?}"
        );
    }
}

#[test]
fn each_ability_goes_out_on_its_own_rof2_opcode() {
    for (ability, opcode) in [
        (Ability::Taunt, 0x2703),
        (Ability::Kick, 0x3eba),
        (Ability::Hide, 0x67fe),
        (Ability::Sneak, 0x5d55),
        (Ability::Forage, 0x5306),
        (Ability::Mend, 0x0ecf),
        (Ability::SenseHeading, 0x260a),
        (Ability::SenseTraps, 0x02af),
        (Ability::DisarmTraps, 0x78bf),
        (Ability::BindWound, 0x0386),
    ] {
        let request = Request::Ability {
            ability,
            target: Some(9),
        };
        assert_eq!(sent(&request).opcode, opcode, "{ability:?}");
    }
}

#[test]
fn a_message_rof2_decodes_differently_or_numbers_not_at_all_is_refused() {
    // OP_Animation has a RoF2 decoder, OP_MoveLogRequest no RoF2 number, and
    // OP_Emote a decoder; each stays refused rather than sent in the wrong body.
    for request in [
        Request::FishingCast,
        Request::EmoteAnimation(3),
        Request::MoveLog,
        Request::Emote("hi".into()),
    ] {
        let error = encode(&request, PLAYER).unwrap_err().to_string();
        assert!(error.contains("cannot send"), "{request:?}: {error}");
    }
}

#[test]
fn the_table_has_no_opcode_twice_and_every_row_is_a_real_number() {
    let mut from: Vec<_> = SAME_BODY.iter().map(|row| row.0).collect();
    let mut to: Vec<_> = SAME_BODY.iter().map(|row| row.1).collect();
    from.sort_unstable();
    to.sort_unstable();
    from.dedup();
    to.dedup();
    assert_eq!(from.len(), SAME_BODY.len());
    assert_eq!(to.len(), SAME_BODY.len());
    assert!(!to.contains(&0));
}
