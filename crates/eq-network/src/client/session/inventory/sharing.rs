//! Coins the player hands to the group or to a banker: `/split`,
//! `/autosplit`, and the bank window's Change button.
//!
//! The official client's `/split` (0x46849f, 0x4a1a75; program read R6)
//! takes platinum, gold, silver and copper in that order, refuses outside a
//! group and when nothing or more than the purse holds of a kind is named,
//! each with its own line, says nothing while a banker's change is
//! unanswered, and takes the coins from the purse before it sends them.
//! `EQEmu`'s `Client::Handle_OP_Split` agrees that "the client removes the
//! money on its own". A split that goes through gives the player their own
//! share with a money update (`Group::SplitMoney`, `AddMoneyToPP` with its
//! update); one the server refuses leaves the server's purse untouched and
//! sends none. So a split no money update follows within [`SPLIT_ANSWER`]
//! leaves the purse unknown until one comes, rather than at a count the
//! server may not share.
//!
//! The Change button (0x4dd386) sends its 4 bytes with no check of the
//! coins, and counts the request as unanswered until the reply. A banker's
//! change answers with the purse and the bank as they now stand
//! (`Client::Handle_OP_BankerChange`), and the session holds coin moves
//! until it does. The server says nothing when no banker stands near
//! enough; the session asks only within its own, closer, reach, so a change
//! still unanswered after [`CHANGE_ANSWER`] is taken as refused, the coins
//! as they were.
//!
//! TAKP and Quarm answer a split otherwise (6.585, from both servers'
//! `Handle_OP_Split` at Quarm fc75fcf and TAKP 44afcbf). A refusal sends
//! its line (12328 or 13112, [`Message::SplitRefused`]) and then gives the
//! coins back as four purse additions, platinum to copper, zeros included
//! (`Client::SendClientMoney`); a kind the server holds less of than asked
//! comes back as its whole holding. A split that goes through takes the
//! coins' worth from copper first, making change upward without a word
//! ([`eq_network_game::split::eqmac_take`]), then pays the player's share
//! as the same four additions (`Group::SplitMoney`, `AddMoneyToPP`). So
//! once four additions follow a split:
//! - after a refusal, the purse is known only if each kind came back as
//!   asked;
//! - otherwise it is what the server's take left plus the share.
//!
//! Anything else, or no four additions within [`SPLIT_ANSWER`], leaves the
//! purse unknown. Quarm pays a self-found splitter nothing.
//!
//! Both waits are inferred (recording checklist 6.410).
use super::{actor, purse_uncertain, tell_coins};
use crate::client::session::{
    actions,
    feature::{Handled, Out, Refused, World},
    ClientCommand, ClientEvent,
};
use anyhow::Result;
use eq_network_game::server_rules::CoinSplit;
use eq_network_game::split::eqmac_take;
use eq_network_game::{
    message::Message,
    money::Coin,
    request::Request,
    world::{Coins, WorldEvent},
};
use eq_network_game::{money::CoinAnswer, stamp::Admitted};
use std::time::{Duration, Instant};

/// How long a split waits for the money update that gives the player their
/// share.
pub(super) const SPLIT_ANSWER: Duration = Duration::from_secs(3);
/// How long a banker's change waits for its answer.
pub(super) const CHANGE_ANSWER: Duration = Duration::from_secs(5);

/// The official client's line for a split outside a group (0x3028).
const NO_GROUP: u32 = eq_network_game::split::NO_GROUP;
/// Its line for a split of nothing (0x3029).
const NOTHING: u32 = 0x3029;
/// Its lines for naming more platinum, gold, silver or copper than the
/// purse holds (0x302c-0x302f).
const TOO_MUCH: [u32; 4] = [0x302c, 0x302d, 0x302e, 0x302f];

/// A split in flight: when it went, the purse it was taken from, what it
/// named, and on TAKP and Quarm what has come back so far.
#[derive(Debug)]
struct Split {
    sent: Instant,
    before: Coins,
    asked: Coins,
    refused: bool,
    added: Coins,
    additions: usize,
}

/// The split and the change in flight, and the profile's automatic
/// splitting until the admission reports it.
#[derive(Debug)]
pub(super) struct Sharing {
    /// What the server says after a split.
    answer: CoinSplit,
    split: Option<Split>,
    change: Option<Instant>,
    profile_auto_split: Option<bool>,
}

/// Tells the host a banker's change went unanswered.
fn refused(session_id: u64, reason: &str, out: &mut Out<'_, '_>) -> Result<()> {
    out.log
        .send(ClientEvent::World(WorldEvent::CoinAnswer(Admitted {
            session_id,
            event: CoinAnswer::Refused {
                reason: reason.into(),
                string_id: None,
            },
        })))?;
    out.log
        .diagnostic(format!("Coin request refused: {reason}"))
}

impl Sharing {
    /// Sharing on a server that says this after a split.
    pub(super) const fn new(answer: CoinSplit) -> Self {
        Self {
            answer,
            split: None,
            change: None,
            profile_auto_split: None,
        }
    }

    /// Whether the server's answers to a split are followed
    /// ([`Self::eqmac_answer`]), one split at a time.
    const fn answered(&self) -> bool {
        match self.answer {
            CoinSplit::Answered => true,
            CoinSplit::Silent => false,
        }
    }

    /// How the server answers a split, for the rule table.
    #[cfg(test)]
    pub(super) const fn split_rule(&self) -> CoinSplit {
        self.answer
    }

    /// Whether a banker's change holds the coins.
    pub(super) const fn changing(&self) -> bool {
        self.change.is_some()
    }

    /// Splits coins from the purse with the group.
    pub(super) fn split(
        &mut self,
        command: &ClientCommand,
        coins: Coins,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if !*world.grouped {
            return actions::refuse_officially(
                command,
                ("You are not in a group.", Some(NO_GROUP)),
                out.log,
            );
        }
        if self.changing() {
            // The official client says nothing while a change is unanswered.
            return out
                .log
                .diagnostic("Split withheld while a banker's change is unanswered".into());
        }
        if self.answered() && self.split.is_some() {
            // A second split would muddle the first one's four additions
            // (ours; the program's handling of one is unread, 6.585c).
            return actions::refuse(command, "Wait for the last split's answer.", out.log);
        }
        if coins.is_empty() {
            return actions::refuse_officially(
                command,
                ("Name the coins to split.", Some(NOTHING)),
                out.log,
            );
        }
        let Some(before) = world.coins.purse else {
            return actions::refuse(command, "Your purse is not known yet.", out.log);
        };
        let mut purse = before;
        for (coin, line) in Coin::ALL.into_iter().zip(TOO_MUCH) {
            let held = purse.of_mut(coin);
            let Some(left) = held.checked_sub(coins.of(coin)) else {
                return actions::refuse_officially(
                    command,
                    ("You do not have that many coins.", Some(line)),
                    out.log,
                );
            };
            *held = left;
        }
        let Ok(packet) = out.encode(&Request::SplitCoins(coins)) else {
            return actions::refuse(command, "That split cannot be sent.", out.log);
        };
        out.send(&packet)?;
        world.coins.write(&super::OWNER).wallet.purse = Some(purse);
        self.split = Some(Split {
            sent: out.now,
            before,
            asked: coins,
            refused: false,
            added: Coins::default(),
            additions: 0,
        });
        tell_coins(world, true, out)
    }

    /// Turns sharing of looted coins on or off, and says so, as the server
    /// answers nothing.
    pub(super) fn auto_split(
        command: &ClientCommand,
        on: bool,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let Ok(packet) = out.encode(&Request::AutoSplit(on)) else {
            return actions::refuse(command, "Your character is not ready yet.", out.log);
        };
        out.send(&packet)?;
        out.log
            .send(ClientEvent::World(WorldEvent::CoinAnswer(Admitted {
                session_id: world.session_id(),
                event: CoinAnswer::AutoSplitSet { on },
            })))
    }

    /// Asks the banker nearest the player to change the coins.
    pub(super) fn change(&mut self, world: &World, out: &mut Out<'_, '_>) -> Handled {
        if self.changing() {
            return Err(Refused::because("Wait for the banker's change.").into());
        }
        if !actor(world).is_some_and(|actor| actor.bank_access) {
            return Err(Refused::because("Stand near a banker to use the bank").into());
        }
        let packet = out.encode(&Request::ChangeCoins)?;
        out.send(&packet)?;
        self.change = Some(out.now);
        Ok(())
    }

    /// Follows the news that settles a split or a change: a money update, or
    /// the banker's answer.
    pub(super) fn heard(&mut self, event: &WorldEvent) {
        match event {
            WorldEvent::Coins(_) => self.split = None,
            WorldEvent::CoinsChanged(_) => self.change = None,
            _ => (),
        }
    }

    /// Ends the waits that ran out.
    pub(super) fn tick(
        &mut self,
        now: Instant,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let expired = |since: Option<Instant>, wait| {
            since.is_some_and(|since| now.saturating_duration_since(since) >= wait)
        };
        if expired(self.split.as_ref().map(|split| split.sent), SPLIT_ANSWER) {
            self.split = None;
            purse_uncertain(world, out)?;
        }
        if expired(self.change, CHANGE_ANSWER) {
            self.change = None;
            refused(
                world.session_id(),
                "The banker did not change your coins.",
                out,
            )?;
        }
        Ok(())
    }

    /// Follows what TAKP and Quarm send back after a split, once the
    /// addition is in the purse: a refusal's line, then four additions. Only
    /// a server that answers a split sends them; only the `EQMac`
    /// reader makes [`Message::SplitRefused`] and [`Message::PurseAdded`].
    ///
    /// The purse settles only if nothing else moved it meanwhile: it must
    /// still be what the split left plus the additions counted, or it
    /// becomes unknown.
    pub(super) fn eqmac_answer(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if !self.answered() {
            return Ok(());
        }
        let Some(split) = &mut self.split else {
            return Ok(());
        };
        match message {
            Message::SplitRefused => {
                split.refused = true;
                return Ok(());
            }
            Message::PurseAdded(coins) => {
                for coin in Coin::ALL {
                    let added = split.added.of_mut(coin);
                    *added = added.saturating_add(coins.of(coin));
                }
                split.additions += 1;
            }
            _ => return Ok(()),
        }
        if split.additions < Coin::ALL.len() {
            return Ok(());
        }
        let Some(split) = self.split.take() else {
            return Ok(());
        };
        // What the purse holds if only the split and its additions moved it.
        let untouched = Coin::ALL
            .into_iter()
            .try_fold(split.before, |mut purse, coin| {
                let held = purse.of_mut(coin);
                *held = held
                    .checked_sub(split.asked.of(coin))?
                    .checked_add(split.added.of(coin))?;
                Some(purse)
            });
        if untouched.is_none() || world.coins.purse != untouched {
            return purse_uncertain(world, out);
        }
        let settled = if split.refused {
            // Given back as asked: the purse is as it was.
            (split.added == split.asked).then_some(split.before)
        } else {
            eqmac_take(split.before, split.asked.total_copper()).map(|kept| {
                let mut purse = kept;
                for coin in Coin::ALL {
                    let held = purse.of_mut(coin);
                    *held = held.saturating_add(split.added.of(coin));
                }
                purse
            })
        };
        let Some(purse) = settled else {
            return purse_uncertain(world, out);
        };
        if world.coins.purse != Some(purse) {
            world.coins.write(&super::OWNER).wallet.purse = Some(purse);
            tell_coins(world, true, out)?;
        }
        Ok(())
    }

    /// Keeps the profile's automatic splitting, which arrives before the
    /// admission and so is not yet the host's news.
    pub(super) fn admit(&mut self, message: &Message) {
        if let Message::Event(WorldEvent::AutoSplit(on)) = message {
            self.profile_auto_split = Some(*on);
        }
    }

    /// Starts the waits over, as at a new admission, and tells the host the
    /// profile's automatic splitting.
    pub(super) fn admitted(&mut self, out: &mut Out<'_, '_>) -> Result<()> {
        let profile = self.profile_auto_split.take();
        *self = Self::new(self.answer);
        if let Some(on) = profile {
            out.log
                .send(ClientEvent::World(WorldEvent::AutoSplit(on)))?;
        }
        Ok(())
    }

    /// Lets tests run a wait out.
    #[cfg(test)]
    pub(super) fn backdate(&mut self, by: Duration) {
        for since in [
            self.split.as_mut().map(|split| &mut split.sent),
            self.change.as_mut(),
        ]
        .into_iter()
        .flatten()
        {
            *since -= by;
        }
    }
}
