//! What a `RoF2` session sends in the zone, one request at a time.
//!
//! Each request here has the opcode of `RoF2`'s own message
//! (`utils/patches/patch_RoF2.conf`) and the body stock `EQEmu` reads for it.
//! A request with no arm is refused by name, so nothing goes out for it.
//! The opcodes are the ones a `RoF2` session of another client was seen to
//! use against a `RoF2` `EQEmu` world; the bodies are inferred from the
//! server's source until a line below says it was watched.
use crate::{command::EncodedCommand, movement::PositionPacket, request::Request, request::Sender};
use anyhow::{ensure, Result};

/// `OP_Camp`: starts the server's camp timer. The server reads no body.
pub const CAMP_OPCODE: u16 = 0x28ec;
/// `OP_Logout`: sent once the camp timer completes. No body.
pub const LOGOUT_OPCODE: u16 = 0x4ac6;
/// `OP_SpawnAppearance`: `SpawnAppearance_Struct`, the spawn, the kind of
/// change and its value, the layout Titanium also uses.
pub const SPAWN_APPEARANCE_OPCODE: u16 = 0x0971;
/// `OP_ClientUpdate`: `PlayerPositionUpdateClient_Struct`, 46 bytes.
pub const POSITION_OPCODE: u16 = 0x7dfc;
/// The length of the player's own position update.
const POSITION_LENGTH: usize = 46;
/// The appearance kind that sets the posture (`AT_Anim`).
const POSTURE_KIND: u16 = 14;

/// The player's own position update, in the order `RoF2`'s
/// `PlayerPositionUpdateClient_Struct` holds it: the sequence and spawn,
/// the vehicle and an unread word (both 0), then the x delta, the heading
/// (12 bits of a word, four to the unit), x, the z delta, z, y, the
/// animation (10 bits of a word), the y delta and the turn rate (10 bits of
/// a word, signed). The values are the ones Titanium's update carries, and
/// z is the height the caller gives, as it is there (layout inferred from
/// `EQEmu`'s source).
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // Masked to their fields.
fn position(sample: PositionPacket) -> Result<EncodedCommand> {
    sample.check()?;
    let mut body = Vec::with_capacity(POSITION_LENGTH);
    body.extend_from_slice(&sample.sequence.to_le_bytes());
    body.extend_from_slice(&sample.spawn_id.to_le_bytes());
    body.extend_from_slice(&[0; 6]);
    body.extend_from_slice(&sample.delta[0].to_le_bytes());
    let heading = (sample.position.heading.rem_euclid(512.0) * 4.0) as u32 & 0x0fff;
    body.extend_from_slice(&heading.to_le_bytes());
    body.extend_from_slice(&sample.position.x.to_le_bytes());
    body.extend_from_slice(&sample.delta[2].to_le_bytes());
    body.extend_from_slice(&sample.position.z.to_le_bytes());
    body.extend_from_slice(&sample.position.y.to_le_bytes());
    body.extend_from_slice(&(i32::from(sample.animation) as u32 & 0x3ff).to_le_bytes());
    body.extend_from_slice(&sample.delta[1].to_le_bytes());
    body.extend_from_slice(&(i32::from(sample.delta_heading) as u32 & 0x3ff).to_le_bytes());
    debug_assert_eq!(body.len(), POSITION_LENGTH);
    Ok(EncodedCommand {
        opcode: POSITION_OPCODE,
        body,
    })
}

/// `OP_TargetMouse`: the player's target. The server reads one 32-bit spawn
/// ID, and a zero clears the target.
pub const TARGET_OPCODE: u16 = 0x075d;
/// `OP_Consider`: `Consider_Struct`, 20 bytes, of which the server reads the
/// player's and the target's spawn.
pub const CONSIDER_OPCODE: u16 = 0x742b;
/// `OP_AutoAttack`: one 32-bit word, 1 to start and 0 to stop.
pub const AUTO_ATTACK_OPCODE: u16 = 0x109d;
/// The length of `RoF2`'s consider request, which the server reads exactly
/// (`DECODE_LENGTH_EXACT`).
const CONSIDER_LENGTH: usize = 20;

/// `OP_CastSpell`, `RoF2`'s 0x1287 (inferred from `EQEmu`'s source).
pub const CAST_OPCODE: u16 = 0x1287;

/// A cast is 44 bytes, which the server reads by exact length: the gem, the
/// spell, a 12-byte item slot, the target, two unused words and the
/// position of a ground-targeted spell.
const CAST_LENGTH: usize = 44;
/// `OP_ClickDoor` (`utils/patches/patch_RoF2.conf`; inferred).
pub const CLICK_DOOR_OPCODE: u16 = 0x3a8f;

/// The player's target, or none (inferred from `EQEmu`'s source).
///
/// # Errors
/// Refuses the reserved ID zero, which clears.
pub fn target(spawn_id: Option<u16>) -> Result<EncodedCommand> {
    ensure!(
        spawn_id != Some(0),
        "zero is reserved for clearing a target"
    );
    Ok(EncodedCommand {
        opcode: TARGET_OPCODE,
        body: u32::from(spawn_id.unwrap_or(0)).to_le_bytes().to_vec(),
    })
}

/// A consider request: the player's spawn, the target's, and zeros where the
/// answer goes (inferred from `EQEmu`'s source).
///
/// # Errors
/// Refuses a request without both spawns.
pub fn consider(own_id: u16, target_id: u16) -> Result<EncodedCommand> {
    ensure!(
        own_id != 0 && target_id != 0,
        "consider requires two entities"
    );
    let mut body = Vec::with_capacity(CONSIDER_LENGTH);
    body.extend_from_slice(&u32::from(own_id).to_le_bytes());
    body.extend_from_slice(&u32::from(target_id).to_le_bytes());
    body.resize(CONSIDER_LENGTH, 0);
    Ok(EncodedCommand {
        opcode: CONSIDER_OPCODE,
        body,
    })
}

/// Starts or stops melee auto-attack (inferred from `EQEmu`'s source).
///
/// # Errors
/// None for this generation; the result is the shape every encoder has.
pub fn auto_attack(enabled: bool) -> Result<EncodedCommand> {
    Ok(EncodedCommand {
        opcode: AUTO_ATTACK_OPCODE,
        body: u32::from(enabled).to_le_bytes().to_vec(),
    })
}

/// A memorized gem's spell at a target, or at nothing with a zero target
/// (inferred from `EQEmu`'s source). The item slot is every bit set, which the
/// server reads as no item; the ground position stays zero, as a spell
/// aimed at a creature needs none.
///
/// # Errors
/// Refuses a zero spell or the "no spell" word.
pub fn cast(gem: u8, spell_id: u32, target_id: u16) -> Result<EncodedCommand> {
    anyhow::ensure!(spell_id != 0 && spell_id != u32::MAX, "invalid spell cast");
    let mut body = Vec::with_capacity(CAST_LENGTH);
    body.extend_from_slice(&u32::from(gem).to_le_bytes());
    body.extend_from_slice(&spell_id.to_le_bytes());
    body.extend_from_slice(&[0xff; 12]);
    body.extend_from_slice(&u32::from(target_id).to_le_bytes());
    body.resize(CAST_LENGTH, 0);
    Ok(EncodedCommand {
        opcode: CAST_OPCODE,
        body,
    })
}

/// The rank an invitation offers: an officer's, or a plain member's.
const fn offered_rank(officer: bool) -> crate::listing::GuildRank {
    if officer {
        crate::listing::GuildRank::Officer
    } else {
        crate::listing::GuildRank::Member
    }
}

/// The packet for one request, or a refusal naming the request.
///
/// # Errors
/// Refuses a request the `RoF2` generation has no arm for, and one whose
/// values the packet cannot carry, such as a posture before the zone gave
/// the player a spawn.
pub fn encode(request: &Request, sender: Sender<'_>) -> Result<EncodedCommand> {
    match request {
        Request::Camp => Ok(EncodedCommand {
            opcode: CAMP_OPCODE,
            body: Vec::new(),
        }),
        Request::Logout => Ok(EncodedCommand {
            opcode: LOGOUT_OPCODE,
            body: Vec::new(),
        }),
        Request::Posture(posture) => {
            let spawn = sender.spawn_id.unwrap_or(0);
            ensure!(spawn != 0, "posture requires an own-spawn ID");
            let mut body = spawn.to_le_bytes().to_vec();
            body.extend_from_slice(&POSTURE_KIND.to_le_bytes());
            body.extend_from_slice(&posture.appearance().to_le_bytes());
            Ok(EncodedCommand {
                opcode: SPAWN_APPEARANCE_OPCODE,
                body,
            })
        }
        Request::Position(sample) => position(*sample),
        Request::Who(filter) => crate::rof2_who::request(filter),
        Request::ClickDoor { door_id, held } => {
            let spawn = sender.spawn_id.unwrap_or(0);
            ensure!(spawn != 0, "a door click requires an own-spawn ID");
            // `ClickDoor_Struct` is the same 16 bytes under `RoF2`
            // (`rof2_structs.h`; inferred), so Titanium's body goes out under
            // `RoF2`'s opcode.
            Ok(EncodedCommand {
                opcode: CLICK_DOOR_OPCODE,
                ..crate::doors::titanium_click(*door_id, spawn, *held)
            })
        }
        Request::MoveItem { from, to, quantity } => {
            crate::rof2_inventory::move_item(*from, *to, *quantity)
        }
        Request::MoveCoins(transfer) => transfer.encode_rof2(),
        Request::InviteToGroup { name, .. } => crate::rof2_group::invite(name, sender.name),
        Request::FollowGroup(inviter) => crate::rof2_group::follow(inviter, sender.name),
        Request::Memorize { gem, spell_id } => Ok(crate::rof2_spellbook::memorize(*gem, *spell_id)),
        Request::Forget { gem, spell_id } => Ok(crate::rof2_spellbook::forget(*gem, *spell_id)),
        Request::Scribe { slot, spell_id } => Ok(crate::rof2_spellbook::scribe(*slot, *spell_id)),
        Request::SwapSpells { from, to } => Ok(crate::rof2_spellbook::swap(*from, *to)),
        Request::GuildMotd(guild_id) => crate::rof2_guild::get_motd(*guild_id, sender.name),
        Request::AnswerGuildInvite {
            inviter,
            guild_id,
            rank,
            answer,
        } => crate::rof2_guild::answer_invite(inviter, sender.name, *guild_id, *rank, *answer),
        Request::GuildInvite {
            name,
            guild_id,
            officer,
        } => crate::rof2_guild::invite(name, sender.name, *guild_id, offered_rank(*officer)),
        Request::GuildRemove { name, guild_id } => {
            crate::rof2_guild::remove(name, sender.name, *guild_id)
        }
        Request::SetGuildMotd(motd) => crate::rof2_guild::set_motd(sender.name, motd),
        Request::GuildMakeLeader(member) => crate::rof2_guild::make_leader(sender.name, member),
        Request::GuildPublicNote {
            guild_id,
            name,
            note,
        } => crate::rof2_guild::public_note(*guild_id, sender.name, name, note),
        Request::GuildDemote(member) => crate::rof2_guild::demote(sender.name, member),
        Request::GuildDelete { guild_id } => crate::rof2_guild::delete(*guild_id, sender.name),
        Request::RaidInvite(name) => {
            crate::raid::invite(name, sender.name).map(crate::rof2_raid::widen)
        }
        Request::RaidAccept(inviter) => {
            crate::raid::accept(inviter, sender.name).map(crate::rof2_raid::widen)
        }
        Request::RaidLeave => {
            crate::raid::remove(sender.name, sender.name).map(crate::rof2_raid::widen)
        }
        Request::RaidRemove(member) => {
            crate::raid::remove(sender.name, member).map(crate::rof2_raid::widen)
        }
        Request::RaidLock(locked) => {
            crate::raid::lock(sender.name, *locked).map(crate::rof2_raid::widen)
        }
        Request::RaidMove { member, group } => {
            crate::raid::move_member(sender.name, member, *group).map(crate::rof2_raid::widen)
        }
        Request::RaidMakeLeader(member) => {
            crate::raid::make_leader(sender.name, member).map(crate::rof2_raid::widen)
        }
        Request::RaidMotd(text) => {
            crate::raid::motd(sender.name, text).map(crate::rof2_raid::widen)
        }
        Request::RaidNote { member, text } => {
            crate::raid::note(sender.name, member, text).map(crate::rof2_raid::widen)
        }
        Request::Pet { command, target } => Ok(crate::rof2_pets::command(*command, *target)),
        Request::Disband => crate::rof2_group::disband(sender.name),
        // Each command family has its own `RoF2` arm in the encoder, and
        // refuses by name where it has none.
        Request::Command(command) => {
            crate::command::encode(crate::GameDialect::Rof2, command, sender.name)
        }
        other => crate::rof2_same_body::encode(other, sender),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::Posture;
    use crate::{movement::PositionPacket, world::Position};

    const PLAYER: Sender<'static> = Sender {
        name: "Tester",
        spawn_id: Some(0x1234),
    };

    #[test]
    fn a_target_is_one_word_and_zero_clears_it() {
        let set = target(Some(0x1234)).unwrap();
        assert_eq!((set.opcode, set.body), (0x075d, vec![0x34, 0x12, 0, 0]));
        let clear = target(None).unwrap();
        assert_eq!((clear.opcode, clear.body), (0x075d, vec![0; 4]));
        assert!(target(Some(0)).is_err());
    }

    #[test]
    fn a_consider_is_twenty_bytes_naming_both_spawns() {
        let sent = consider(7, 0x0102).unwrap();
        assert_eq!(sent.opcode, 0x742b);
        assert_eq!(sent.body.len(), 20);
        assert_eq!(sent.body[..8], [7, 0, 0, 0, 2, 1, 0, 0]);
        assert!(sent.body[8..].iter().all(|byte| *byte == 0));
        assert!(consider(0, 5).is_err() && consider(5, 0).is_err());
    }

    #[test]
    fn auto_attack_is_one_word_that_is_one_or_zero() {
        let on = auto_attack(true).unwrap();
        assert_eq!((on.opcode, on.body), (0x109d, vec![1, 0, 0, 0]));
        assert_eq!(auto_attack(false).unwrap().body, [0; 4]);
    }

    #[test]
    fn a_coin_move_goes_out_on_rofs_opcode_and_a_destruction_is_refused() {
        use crate::money::{Coin, CoinDestroy, CoinPlace, CoinTransfer};
        let transfer = CoinTransfer {
            from: CoinPlace::Purse,
            to: CoinPlace::Bank,
            coin: Coin::Gold,
            into: Coin::Gold,
            amount: 3,
        };
        let sent = encode(&Request::MoveCoins(transfer), PLAYER).unwrap();
        assert_eq!((sent.opcode, sent.body.len()), (0x0bcf, 20));
        // Coin destruction is not sent: its way of going out is evidenced
        // only for Titanium.
        let destroy = CoinDestroy {
            coin: Coin::Gold,
            amount: 1,
        };
        assert!(encode(&Request::DestroyCoins(destroy), PLAYER).is_err());
    }

    #[test]
    fn group_requests_go_out_on_rofs_opcodes_and_a_decline_is_refused() {
        let invite = encode(
            &Request::InviteToGroup {
                name: "Friend".into(),
                leading: false,
            },
            PLAYER,
        )
        .unwrap();
        assert_eq!((invite.opcode, invite.body.len()), (0x6110, 148));
        let follow = encode(&Request::FollowGroup("Leader".into()), PLAYER).unwrap();
        assert_eq!((follow.opcode, &follow.body[..6]), (0x1649, &b"Leader"[..]));
        let leave = encode(&Request::Disband, PLAYER).unwrap();
        assert_eq!((leave.opcode, leave.body.len()), (0x4c10, 148));
        // The patch gives the decline no number, so none is sent.
        assert!(encode(&Request::DeclineGroup("Leader".into()), PLAYER).is_err());
    }

    #[test]
    fn camp_and_logout_send_their_opcodes_with_no_body() {
        let camp = encode(&Request::Camp, PLAYER).unwrap();
        assert_eq!((camp.opcode, camp.body.len()), (0x28ec, 0));
        let logout = encode(&Request::Logout, PLAYER).unwrap();
        assert_eq!((logout.opcode, logout.body.len()), (0x4ac6, 0));
    }

    #[test]
    fn a_posture_names_the_spawn_the_kind_and_the_value() {
        for (posture, value) in [
            (Posture::Standing, Posture::Standing.appearance()),
            (Posture::Sitting, Posture::Sitting.appearance()),
            (Posture::Ducking, Posture::Ducking.appearance()),
        ] {
            let sent = encode(&Request::Posture(posture), PLAYER).unwrap();
            assert_eq!(sent.opcode, 0x0971);
            assert_eq!(sent.body.len(), 8);
            assert_eq!(&sent.body[..2], &0x1234u16.to_le_bytes());
            assert_eq!(&sent.body[2..4], &14u16.to_le_bytes());
            assert_eq!(&sent.body[4..], &value.to_le_bytes());
        }
        // The three postures must differ, or the packet says nothing.
        let values: std::collections::BTreeSet<u32> =
            [Posture::Standing, Posture::Sitting, Posture::Ducking]
                .iter()
                .map(|posture| posture.appearance())
                .collect();
        assert_eq!(values.len(), 3);
    }

    #[test]
    fn a_posture_without_a_spawn_is_refused_rather_than_sent_for_spawn_zero() {
        for spawn_id in [None, Some(0)] {
            let sender = Sender {
                name: "Tester",
                spawn_id,
            };
            assert!(encode(&Request::Posture(Posture::Sitting), sender).is_err());
        }
    }

    fn sample() -> PositionPacket {
        PositionPacket {
            spawn_id: 0x1234,
            sequence: 0x0506,
            position: Position {
                x: 11.5,
                y: -22.25,
                z: 33.125,
                heading: 100.5,
            },
            delta: [1.5, -2.5, 3.5],
            animation: 46,
            delta_heading: -3,
        }
    }

    fn float(body: &[u8], at: usize) -> f32 {
        f32::from_le_bytes(body[at..at + 4].try_into().unwrap())
    }

    fn word(body: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(body[at..at + 4].try_into().unwrap())
    }

    #[test]
    fn a_position_update_puts_each_value_where_the_server_reads_it() {
        let sent = encode(&Request::Position(sample()), PLAYER).unwrap();
        assert_eq!(sent.opcode, 0x7dfc);
        let body = &sent.body;
        assert_eq!(body.len(), 46);
        assert_eq!(&body[0..2], &0x0506u16.to_le_bytes(), "sequence");
        assert_eq!(&body[2..4], &0x1234u16.to_le_bytes(), "spawn");
        assert_eq!(&body[4..10], &[0; 6], "vehicle and the unread word");
        assert_eq!(float(body, 10), 1.5, "delta x");
        assert_eq!(word(body, 14), 402, "heading, 4 to the unit");
        assert_eq!(float(body, 18), 11.5, "x");
        assert_eq!(float(body, 22), 3.5, "delta z");
        assert_eq!(float(body, 26), 33.125, "z");
        assert_eq!(float(body, 30), -22.25, "y");
        assert_eq!(word(body, 34), 46, "animation");
        assert_eq!(float(body, 38), -2.5, "delta y");
        assert_eq!(word(body, 42), 0x3fd, "turn rate, ten bits");
    }

    #[test]
    fn a_heading_wraps_into_its_revolution_and_a_gait_keeps_its_sign_in_ten_bits() {
        for (heading, wire) in [
            (0.0, 0),
            (511.75, 2047),
            (512.0, 0),
            (-1.0, 2044),
            (640.0, 512),
        ] {
            let mut moved = sample();
            moved.position.heading = heading;
            let sent = encode(&Request::Position(moved), PLAYER).unwrap();
            assert_eq!(word(&sent.body, 14), wire, "heading {heading}");
        }
        for (animation, wire) in [(0, 0), (511, 511), (-1, 0x3ff), (-512, 0x200)] {
            let mut moved = sample();
            moved.animation = animation;
            let sent = encode(&Request::Position(moved), PLAYER).unwrap();
            assert_eq!(word(&sent.body, 34), wire, "animation {animation}");
        }
    }

    #[test]
    fn a_position_the_packet_cannot_carry_is_refused_rather_than_cut() {
        let mut bad = [sample(); 5];
        bad[0].spawn_id = 0;
        bad[1].position.x = f32::NAN;
        bad[2].delta[1] = f32::INFINITY;
        bad[3].animation = 512;
        bad[4].delta_heading = -513;
        for moved in bad {
            assert!(
                encode(&Request::Position(moved), PLAYER).is_err(),
                "{moved:?}"
            );
        }
    }

    #[test]
    fn a_request_with_no_arm_is_refused_by_name() {
        let error = encode(&Request::MoveLog, PLAYER).unwrap_err();
        assert!(error.to_string().contains("MoveLog"), "{error}");
    }

    #[test]
    fn a_cast_is_forty_four_bytes_with_no_item_and_the_target_after_it() {
        let packet = cast(3, 0x0102_0304, 0x0506).unwrap();
        assert_eq!(packet.opcode, 0x1287);
        assert_eq!(packet.body.len(), 44);
        assert_eq!(packet.body[0..4], [3, 0, 0, 0]);
        assert_eq!(packet.body[4..8], [4, 3, 2, 1]);
        assert_eq!(packet.body[8..20], [0xff; 12]);
        assert_eq!(packet.body[20..24], [6, 5, 0, 0]);
        assert_eq!(packet.body[24..], [0; 20]);
        assert!(cast(0, 0, 1).is_err());
        assert!(cast(0, u32::MAX, 1).is_err());
    }

    #[test]
    fn a_door_click_is_sixteen_bytes_under_its_own_opcode_with_the_clicker_last() {
        let click = |held| Request::ClickDoor { door_id: 9, held };
        let sent = encode(&click(None), PLAYER).unwrap();
        assert_eq!(sent.opcode, 0x3a8f);
        assert_eq!(sent.body.len(), 16);
        assert_eq!(sent.body[0], 9);
        assert_eq!(word(&sent.body, 4), 0, "no pick lock skill");
        assert_eq!(word(&sent.body, 8), u32::MAX, "an empty cursor");
        assert_eq!(&sent.body[12..14], &PLAYER.spawn_id.unwrap().to_le_bytes());
        let held = Some(crate::doors::HeldItem { id: 77, skill: 300 });
        let sent = encode(&click(held), PLAYER).unwrap();
        assert_eq!((word(&sent.body, 4), word(&sent.body, 8)), (254, 77));
        let nobody = Sender {
            spawn_id: None,
            ..PLAYER
        };
        assert!(encode(&click(None), nobody).is_err());
    }
}
