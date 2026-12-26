//! What a feature has asked the server and not heard back about.
//!
//! A reply can be late, and some requests a server refuses without a word.
//! Every feature that waits for an answer keeps its requests here, so that
//! none of them can wait for the rest of the zone stay. A request goes
//! through at most three stages:
//!
//! 1. *Waiting*: the feature holds whatever it holds for a request in
//!    flight.
//! 2. *Late*: [`Rules::limit`] passed without an answer. The hold ends, a
//!    [`GapKind::Unanswered`] record says so once, and the feature looks at
//!    the real state. Until [`Rules::repeat`] says otherwise, the same
//!    request may not go again, since the first may yet be carried out.
//! 3. *Given up*: the same request may go again.
//!
//! What an answer that comes after the limit is worth is [`Rules::late`].
//!
//! The server's stream is reliable and ordered, both ways. Once the server
//! has acknowledged a request it has it, and an answer it sent is not lost,
//! only on its way. So a long enough silence about one request means that the
//! server dealt with it and said nothing, but only on a working link, and the
//! two steps ask for different proof of one:
//!
//! - A limit passes unless the server leaves what we sent unacknowledged. A
//!   quiet server does not stop it: a Project 1999 zone was seen to say
//!   nothing for up to 145 s and then go on.
//! - A request is given up only once the server was heard from again after
//!   the limit. A link that broke after the acknowledgment would look just as
//!   quiet, with the answer still to come, and what is given up may be done
//!   twice. One datagram is proof enough, however quiet the server is before
//!   and after it.
//!
//! Either way [`SETTLED`] must pass first. Nothing here ever sends a request
//! again.
//!
//! [`rules`] is the one table of how long each kind of request waits.
use super::feature::{Handled, Out, Refused};
use crate::client::{ClientEvent, GapKind};
use anyhow::Result;
use eq_network_game::{
    command::EncodedCommand,
    request::Request,
    stamp::Admitted,
    waits::{RequestWait, WaitState, WaitedRequest},
    world::WorldEvent,
};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// Whole seconds without an acknowledgment after which the link is in doubt.
/// Shorter than the shortest limit, so that a request the server never got is
/// always in doubt by then.
const DOUBT_SECONDS: u64 = 2;

/// How long after the server acknowledged everything again, or was heard from
/// again, that counts: time for what it sent meanwhile to come once more.
const SETTLED: Duration = Duration::from_secs(2);

/// The most requests remembered past their limit; the oldest go first.
const MOST_KEPT: usize = 16;

/// Whether the same request may go again once its limit has passed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Repeat {
    /// At once: done twice, it comes to the same as done once.
    AtOnce,
    /// Only this long after the limit: done twice, it could spend coins, use
    /// an item up or act twice.
    After(Duration),
}

/// What an answer is worth that comes after the limit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Late {
    /// As much as one in time, whenever it comes: it says itself which
    /// request it is about.
    Applies,
    /// As much as one in time until the request is given up, which then
    /// forgets it: later, it could not be told from other news.
    AppliesUntilGivenUp,
    /// Nothing: what it is about has moved on. It settles the request, and
    /// its feature drops it as it drops one nobody asked for.
    Dropped,
}

/// How a feature's requests wait.
#[derive(Clone, Copy, Debug)]
struct Rules {
    /// Whose answer is awaited, as the player reads it: "the merchant".
    whom: &'static str,
    /// How long an answer may take before the feature stops waiting.
    limit: Duration,
    /// Whether the same request may go again after that.
    repeat: Repeat,
    /// What an answer after that is worth.
    late: Late,
}

/// How long an answer to such a request may take.
pub(super) const fn limit(request: WaitedRequest) -> Duration {
    rules(request).limit
}

/// How long each kind of request waits, and why.
///
/// An answer that `EQEmu`, TAKP or Quarm gives comes within the server's next
/// turn or two, so a limit has to cover the connection's lag and one lost
/// packet, which is sent again a second later; the rest is margin. Of the ten
/// answers to such requests in the recordings made so far, on Project 1999 and
/// a local `EQEmu`, the slowest took 225 ms. A limit that is too short costs
/// little, since a late answer is still taken.
const fn rules(request: WaitedRequest) -> Rules {
    const fn seconds(count: u64) -> Duration {
        Duration::from_secs(count)
    }
    /// How much longer a request the server may yet carry out keeps the
    /// same one from going again: more than ten times the longest answer
    /// time on a working connection.
    const UNTIL_GIVEN_UP: Repeat = Repeat::After(Duration::from_secs(10));
    match request {
        // `Client::OPGMTraining` answers at once or, out of reach or to
        // another class, not at all. Asking changes nothing at the server
        // and the reply names the guildmaster.
        WaitedRequest::TrainingOpening => Rules {
            whom: "the guildmaster",
            limit: seconds(5),
            repeat: Repeat::AtOnce,
            late: Late::Applies,
        },
        // `Client::OPGMTrainSkill` sends the skill's new value when it
        // trained it, and nothing when it refused. A skill also rises by
        // use, so the value is taken for the practice only for a while.
        WaitedRequest::Practice => Rules {
            whom: "the guildmaster",
            limit: seconds(5),
            repeat: UNTIL_GIVEN_UP,
            late: Late::AppliesUntilGivenUp,
        },
        // `Client::Handle_OP_AdventureMerchantRequest` sends the list at once.
        // From a merchant who is closed, gone or out of reach it sends none.
        // The list does not name its merchant, so another is asked only once
        // this one's can no longer come.
        WaitedRequest::AdventureOpening => Rules {
            whom: "the adventure merchant",
            limit: seconds(5),
            repeat: UNTIL_GIVEN_UP,
            late: Late::Dropped,
        },
        // The server answers when it changed the book, and refuses most
        // edits without a word. While it may still take a scribed scroll,
        // the inventory waits too: moving items then desynchronized P99's
        // inventory and logged the character out. That makes this limit the
        // longest. Two swaps would undo each other.
        WaitedRequest::SpellbookEdit => Rules {
            whom: "the server about that spell",
            limit: seconds(30),
            repeat: UNTIL_GIVEN_UP,
            late: Late::AppliesUntilGivenUp,
        },
        // `Client::Handle_OP_ShopPlayerBuy` and `OP_ShopPlayerSell` echo a
        // trade they made at once, and return without a word from most that
        // they refuse. The echo names the merchant, the slot and the count,
        // and never comes unasked.
        WaitedRequest::MerchantTrade => Rules {
            whom: "the merchant",
            limit: seconds(3),
            repeat: UNTIL_GIVEN_UP,
            late: Late::Applies,
        },
        // The server answers with whether the station opened, or not at all
        // when it is gone or out of reach. The answer names it, and the
        // station feature itself remembers whom it was for.
        //
        // To a close, `EQEmu` empties the station's places, and TAKP and
        // Quarm echo it. No P99 answer is on record yet. What the station
        // holds is sent without its name, so another opens only once this
        // one's news can no longer come.
        WaitedRequest::StationOpening | WaitedRequest::StationClosing => Rules {
            whom: "the station",
            limit: seconds(8),
            repeat: Repeat::AtOnce,
            late: Late::AppliesUntilGivenUp,
        },
        // The servers end nearly every combine with an empty answer. TAKP and
        // Quarm refuse some with a line and no answer (6.598 C3). A second
        // one could use up more components.
        WaitedRequest::Combine => Rules {
            whom: "the server about that combine",
            limit: seconds(10),
            repeat: UNTIL_GIVEN_UP,
            late: Late::AppliesUntilGivenUp,
        },
        // The server answers each one, and the answer names only the target
        // to take, not the assist it belongs to: another waits until this
        // one's can no longer come. The player may have chosen a target
        // since, which an old answer must not take from them.
        WaitedRequest::Assist => Rules {
            whom: "the server about that player's target",
            limit: seconds(5),
            repeat: UNTIL_GIVEN_UP,
            late: Late::Dropped,
        },
        // The answer that matters says how the bandage ended, ten seconds
        // after it began (`Client::BindWound`).
        WaitedRequest::Bandage => Rules {
            whom: "the server about that bandage",
            limit: seconds(12),
            repeat: UNTIL_GIVEN_UP,
            late: Late::AppliesUntilGivenUp,
        },
        // The servers answer every one, naming its slot, and take the poison
        // out of the inventory with a record of its own.
        WaitedRequest::Poison => Rules {
            whom: "the server about that poison",
            limit: seconds(10),
            repeat: UNTIL_GIVEN_UP,
            late: Late::AppliesUntilGivenUp,
        },
        // The Titanium program holds spells, items and more until the answer
        // comes, however long that takes. The limit is a deliberate
        // departure from it. As there, the next attempt waits only for the
        // skill's own timer, so `repeat` says how long an answer is still
        // taken for the attempt.
        WaitedRequest::Ask => Rules {
            whom: "the server about that skill",
            limit: seconds(10),
            repeat: UNTIL_GIVEN_UP,
            late: Late::AppliesUntilGivenUp,
        },
        // A player who got into the group is told its members. Nothing comes
        // when it has filled up meanwhile (`EQEmu`'s `Client::GroupFollow`,
        // TAKP's `Client::Handle_OP_GroupFollow`), nor on `EQEmu` when the
        // inviter has logged out (`Client::Handle_OP_GroupFollow2`).
        //
        // The Titanium program seems to stay stuck then. It notes the
        // inviter's name when the player accepts (0x49d816), and refuses
        // others as already grouped while it has one (0x49d6c6). Group
        // updates 5 and 6 (0x4587e2), the player's own leaving (0x458913) and
        // some new profiles (0x4b9463) clear the name. No time limit was
        // found, in a limited search. This one is a deliberate departure from
        // it, and the 10 seconds are our choice.
        WaitedRequest::GroupJoin => Rules {
            whom: "the server about that group",
            limit: seconds(10),
            repeat: Repeat::AtOnce,
            late: Late::AppliesUntilGivenUp,
        },
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Stage {
    Waiting,
    Late,
    GivenUp,
}

#[derive(Debug)]
struct Entry<T> {
    asked: T,
    sent: Instant,
    /// When its wait ended without an answer.
    ended: Option<Instant>,
    /// When the server was first heard from after that.
    heard: Option<Instant>,
    stage: Stage,
    late: Late,
    /// None for news waited for without a request.
    packet: Option<Packet>,
}

/// A request's opcode and length, for its records.
#[derive(Clone, Copy, Debug)]
struct Packet {
    opcode: u16,
    length: usize,
}

/// An answered request, and whether its feature still waited for it.
#[derive(Debug, Eq, PartialEq)]
pub(super) struct Answered<T> {
    /// What was asked.
    pub(super) asked: T,
    /// Whether the answer came within the limit.
    pub(super) in_time: bool,
}

/// One feature's requests of one kind, in the order they went.
#[derive(Debug)]
pub(super) struct Waiting<T> {
    request: WaitedRequest,
    rules: Rules,
    entries: VecDeque<Entry<T>>,
    /// Until when no limit passes, since the server left what we sent
    /// unacknowledged.
    undelivered: Option<Instant>,
    /// How the requests stood when the host was last told.
    told: WaitState,
}

impl<T> Waiting<T> {
    /// No request yet.
    pub(super) const fn new(request: WaitedRequest) -> Self {
        Self::under(request, rules(request))
    }

    const fn under(request: WaitedRequest, rules: Rules) -> Self {
        Self {
            request,
            rules,
            entries: VecDeque::new(),
            undelivered: None,
            told: WaitState::Settled,
        }
    }

    /// Sends `request` and waits for its answer. What was asked is
    /// remembered as `asked`.
    ///
    /// # Errors
    /// Refuses a request the generation cannot carry; the session ends
    /// when the connection fails. Nothing is waited for then.
    pub(super) fn ask(
        &mut self,
        asked: T,
        request: &Request,
        session_id: u64,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        let packet = out.encode(request)?;
        out.send(&packet)?;
        Ok(self.sent(asked, &packet, session_id, out)?)
    }

    /// Waits for the answer to a request that was just sent as `packet`.
    ///
    /// # Errors
    /// Returns an error when the host's event handler fails.
    pub(super) fn sent(
        &mut self,
        asked: T,
        packet: &EncodedCommand,
        session_id: u64,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let packet = Packet {
            opcode: packet.opcode,
            length: packet.body.len(),
        };
        self.push(asked, Some(packet), session_id, out)
    }

    /// Waits as for an answer where no request went, for what the server
    /// sends of itself. No record tells of its limit passing.
    ///
    /// # Errors
    /// Returns an error when the host's event handler fails.
    pub(super) fn expect(
        &mut self,
        asked: T,
        session_id: u64,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        self.push(asked, None, session_id, out)
    }

    fn push(
        &mut self,
        asked: T,
        packet: Option<Packet>,
        session_id: u64,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        self.entries.push_back(Entry {
            asked,
            sent: out.now,
            ended: None,
            heard: None,
            stage: Stage::Waiting,
            late: self.rules.late,
            packet,
        });
        self.tell(session_id, out)
    }

    /// The requests the feature still waits for, oldest first.
    pub(super) fn active(&self) -> impl Iterator<Item = &T> {
        self.at(Stage::Waiting)
    }

    /// The requests whose limit passed and which may yet be carried out,
    /// oldest first.
    pub(super) fn late(&self) -> impl Iterator<Item = &T> {
        self.at(Stage::Late)
    }

    fn at(&self, stage: Stage) -> impl Iterator<Item = &T> {
        self.entries
            .iter()
            .filter(move |entry| entry.stage == stage)
            .map(|entry| &entry.asked)
    }

    /// Whether the feature waits for any answer.
    pub(super) fn is_active(&self) -> bool {
        self.active().next().is_some()
    }

    /// Every request that the server may have carried out or yet carry out:
    /// those waited for, then the late ones.
    pub(super) fn open(&self) -> impl Iterator<Item = &T> {
        self.active().chain(self.late())
    }

    /// What was asked, in every request remembered, to follow what other
    /// answers changed.
    pub(super) fn remembered_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.entries.iter_mut().map(|entry| &mut entry.asked)
    }

    /// Refuses a request while the same one, as `same` tells, is waited for
    /// or may yet be carried out.
    pub(super) fn check(&self, same: impl Fn(&T) -> bool) -> Result<(), Refused> {
        let Rules { whom, repeat, .. } = self.rules;
        for entry in self.entries.iter().filter(|entry| same(&entry.asked)) {
            match (entry.stage, repeat) {
                (Stage::Waiting, _) => {
                    return Err(Refused::because(format!("Wait for an answer from {whom}")));
                }
                (Stage::Late, Repeat::After(_)) => {
                    return Err(Refused::because(format!(
                        "No answer from {whom} yet. Try again in a moment"
                    )));
                }
                (Stage::Late, Repeat::AtOnce) | (Stage::GivenUp, _) => (),
            }
        }
        Ok(())
    }

    /// Takes the request an answer settles, as `settles` tells: one still
    /// waited for before a late one, and that before one given up, the
    /// oldest first. None when it answers nothing that was asked, or came
    /// too late to be worth anything.
    pub(super) fn answered(&mut self, settles: impl Fn(&T) -> bool) -> Option<Answered<T>> {
        let index = self.settled_by(settles)?;
        let entry = self.entries.remove(index)?;
        let in_time = entry.stage == Stage::Waiting;
        if !in_time && entry.late == Late::Dropped {
            return None;
        }
        Some(Answered {
            asked: entry.asked,
            in_time,
        })
    }

    /// The request that [`Self::answered`] would take.
    pub(super) fn answering(&self, settles: impl Fn(&T) -> bool) -> Option<&T> {
        let index = self.settled_by(settles)?;
        self.entries.get(index).map(|entry| &entry.asked)
    }

    fn settled_by(&self, settles: impl Fn(&T) -> bool) -> Option<usize> {
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| settles(&entry.asked))
            .min_by_key(|(_, entry)| entry.stage)
            .map(|(index, _)| index)
    }

    /// Stops waiting for the requests `ended` tells before their limit, as
    /// when the window they were made in closes. Their answers may still
    /// come, and are then worth what `late` says. True when one was waited
    /// for.
    pub(super) fn release(&mut self, now: Instant, late: Late, ended: impl Fn(&T) -> bool) -> bool {
        self.end(now, late, None, ended)
    }

    /// Stops waiting for the requests that `answered` tells the server has
    /// just answered, but for news that may follow. That news is worth taking
    /// until they are given up, and the answer proves the link for that. True
    /// when one was waited for.
    pub(super) fn answered_but_for_more(
        &mut self,
        now: Instant,
        answered: impl Fn(&T) -> bool,
    ) -> bool {
        self.end(now, Late::AppliesUntilGivenUp, Some(now), answered)
    }

    fn end(
        &mut self,
        now: Instant,
        late: Late,
        heard: Option<Instant>,
        ended: impl Fn(&T) -> bool,
    ) -> bool {
        let mut any = false;
        for entry in &mut self.entries {
            if ended(&entry.asked) {
                entry.late = late;
                if entry.stage == Stage::Waiting {
                    entry.stage = Stage::Late;
                    entry.ended = Some(now);
                    any = true;
                }
                if entry.heard.is_none() {
                    entry.heard = heard;
                }
            }
        }
        self.trim();
        any
    }

    /// Forgets every request, as when no answer can come any more.
    pub(super) fn clear(&mut self) {
        self.entries.clear();
    }

    /// Follows the time, once a turn of the session's loop. True when a
    /// request just ran out of time: the host has its record, and the
    /// feature now looks at the real state.
    ///
    /// # Errors
    /// Returns an error when the host's event handler fails.
    pub(super) fn tick(
        &mut self,
        now: Instant,
        session_id: u64,
        out: &mut Out<'_, '_>,
    ) -> Result<bool> {
        let expired = self.expire(now, out)?;
        self.tell(session_id, out)?;
        Ok(expired)
    }

    fn expire(&mut self, now: Instant, out: &mut Out<'_, '_>) -> Result<bool> {
        if self.entries.is_empty() {
            self.undelivered = None;
            return Ok(false);
        }
        if out.sink.unacknowledged_seconds() >= DOUBT_SECONDS {
            self.undelivered = Some(now + SETTLED);
        }
        if self.undelivered.is_some_and(|until| now < until) {
            return Ok(false);
        }
        // Whole seconds say only that the last datagram came up to a second
        // before this.
        let last = out.sink.last_received_at().or_else(|| {
            let silence = Duration::from_secs(out.sink.last_received_seconds());
            now.checked_sub(silence + Duration::from_secs(1))
        });
        let since = |then: Instant| now.saturating_duration_since(then);
        let mut expired = false;
        let mut unanswered = Vec::new();
        let wait = match self.rules.repeat {
            Repeat::AtOnce => Duration::ZERO,
            Repeat::After(wait) => wait,
        };
        for entry in &mut self.entries {
            let waited = since(entry.sent);
            if entry.stage == Stage::Waiting && waited >= self.rules.limit {
                entry.stage = Stage::Late;
                entry.ended = Some(now);
                expired = true;
                unanswered.extend(entry.packet.map(|packet| (packet, waited)));
            }
            let Some(ended) = entry.ended.filter(|_| entry.stage == Stage::Late) else {
                continue;
            };
            if entry.heard.is_none() {
                entry.heard = last.filter(|last| *last > ended);
            }
            if since(ended) >= wait && entry.heard.is_some_and(|heard| since(heard) >= SETTLED) {
                entry.stage = Stage::GivenUp;
            }
        }
        self.trim();
        for (packet, waited) in &unanswered {
            out.log.diagnostic(format!(
                "Request 0x{:04x} ({}) unanswered: stopped waiting after {} ms",
                packet.opcode,
                self.request.name(),
                waited.as_millis()
            ))?;
            out.log.gap_unsampled(
                packet.opcode,
                Some(self.request.name()),
                packet.length,
                GapKind::Unanswered,
            )?;
        }
        Ok(expired)
    }

    /// Tells the host how the requests stand, when that changed.
    fn tell(&mut self, session_id: u64, out: &mut Out<'_, '_>) -> Result<()> {
        let state = if self.is_active() {
            WaitState::Waiting
        } else if self.late().next().is_some() {
            WaitState::Late
        } else {
            WaitState::Settled
        };
        if self.told == state {
            return Ok(());
        }
        self.told = state;
        out.log
            .send(ClientEvent::World(WorldEvent::RequestWait(Admitted {
                session_id,
                event: RequestWait {
                    request: self.request,
                    state,
                },
            })))
    }

    /// Forgets the requests given up whose answers would no longer be taken,
    /// and all but the last [`MOST_KEPT`] past their limit.
    fn trim(&mut self) {
        self.entries
            .retain(|entry| entry.stage != Stage::GivenUp || entry.late == Late::Applies);
        let mut over = self
            .entries
            .iter()
            .filter(|entry| entry.stage != Stage::Waiting)
            .count()
            .saturating_sub(MOST_KEPT);
        self.entries.retain(|entry| {
            let drop = over > 0 && entry.stage != Stage::Waiting;
            over -= usize::from(drop);
            !drop
        });
    }
}

#[cfg(test)]
mod tests;
