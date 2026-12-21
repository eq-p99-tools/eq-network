//! Rolling dice, emoting, assisting and yelling for help. The server rolls a die for every
//! player within 400 units, the one who asked among them, and answers an
//! assist with the target to take. It passes an emote on to everyone near
//! but the one who made it (`EQEmu`'s `Client::Handle_OP_Emote`), so the
//! session records the player's own emote as the others hear it, as the
//! official client shows it (inferred). The official client refuses to
//! assist the player themself (inferred from its string for it); `EQEmu`
//! answers with the player's own target. Titanium's `/yell` (0x46791a,
//! read R45) sends an empty `OP_YellForHelp` with no target or posture
//! test, and the server passes it on to the players near.
use super::{
    feature::{Feature, Handled, Out, Refused, World},
    waiting::Waiting,
    ClientCommand,
};
use crate::client::RecordEvent;
use anyhow::Result;
use eq_network_game::socials::SocialCommand;
use eq_network_game::{
    appearance::{AppearanceChange, SpawnStates, Stance},
    message::Message,
    request::Request,
    socials,
    waits::WaitedRequest,
    world::{PostureState, WorldEvent},
};
use eq_network_game::{names::NameCommand, stamp::Stamped};
use std::time::{Duration, Instant};

/// The official client's string for assisting oneself (`eqstr_us.txt`).
const ASSIST_SELF: u32 = 1403;
/// Why an assist's answer is dropped.
const STALE_ASSIST: &str = "an assist answer to nothing current";
/// The Titanium random command's inclusive upper endpoint (0x4669ab).
const P99_ROLL_MAX: u32 = 32_000;

/// An assist the server has not answered. P99's also ends as soon as what it
/// was asked about changes.
#[derive(Debug)]
struct Assist {
    assistee: u16,
    target_revision: u64,
    superseded: bool,
}

impl Assist {
    /// Whether this news leaves nobody to take a target from: the player
    /// died or is leaving, or the one assisted is gone or another now.
    fn ended_by(&self, message: &Message, world: &World) -> bool {
        match message {
            Message::ZoneOffer(_) | Message::ZoneAnswer(_) | Message::Handoff(_) => true,
            Message::Event(event) if world.owns_death(event) => true,
            Message::Event(WorldEvent::Despawn(id)) => *id == self.assistee,
            Message::Event(WorldEvent::Death(death)) => death.spawn_id == u32::from(self.assistee),
            Message::Event(WorldEvent::Spawns(spawns)) => {
                spawns.iter().any(|spawn| spawn.spawn_id == self.assistee)
            }
            _ => false,
        }
    }
}

/// Rolls, emotes, assists and yells.
pub(super) struct Socials {
    project1999: bool,
    /// On P99, TAKP and Quarm: one assist at a time, whose answer names only
    /// the target to take (6.404, 6.585; ours: the `EQMac` program's own
    /// pace is unread, 6.585c).
    assists: Waiting<Assist>,
    /// TAKP and Quarm: rolls, assists, emotes and yells.
    eqmac: bool,
    /// Titanium: the player's own state word as `/sheathe` and
    /// `/aggressive` last set it. The server passes the change to the others
    /// and not back (`EQEmu`'s `Handle_OP_PlayerStateAdd`), so the session
    /// keeps it, as the program keeps its own (R49-6n); a new zone, or the
    /// server's word on the player's states, sends it back to the spawn's.
    stances: Option<SpawnStates>,
}

impl Default for Socials {
    fn default() -> Self {
        Self {
            project1999: false,
            assists: Waiting::new(WaitedRequest::Assist),
            eqmac: false,
            stances: None,
        }
    }
}

impl Socials {
    pub(super) fn project1999() -> Self {
        Self {
            project1999: true,
            ..Self::default()
        }
    }

    /// TAKP and Quarm, each from its own `Handle_OP_RandomReq` and
    /// `Handle_OP_Assist` (Quarm fc75fcf, TAKP 44afcbf; 6.585): rolls, with
    /// P99's ends of 0 to 32000 in order (ours: the `EQMac` program's limit
    /// is unread, 6.585b), and one assist at a time; emotes and yells from
    /// their own `Handle_OP_Emote` and `Handle_OP_YellForHelp` (6.604 E1,
    /// E2). Emote animations stay Titanium's.
    pub(super) fn eqmac() -> Self {
        Self {
            eqmac: true,
            ..Self::default()
        }
    }

    /// Whether `/sheathe` and `/aggressive` are offered: the Titanium
    /// program's (R49-6n), on both Titanium policies. P99's first use is
    /// attended (R3), and the `EQMac` program's forms are unread.
    const fn weapon_stances(&self) -> bool {
        !self.eqmac
    }

    /// Whether `/rewind` is offered: the Titanium program's (0x469609), on
    /// `EQEmu`, where `Client::Handle_OP_Rewind` moves the player back, and
    /// on P99, whose Titanium program sends it as well (Adam 12-08: rewind
    /// should work there too). The `EQMac` program's is unread.
    const fn rewinds(&self) -> bool {
        !self.eqmac
    }

    /// Whether `/movelog` and `/webupdate` are offered: the Titanium
    /// program's (0x46a18a, 0x465a7e), on both Titanium policies. Stock
    /// `EQEmu` logs them as unhandled. P99's first use is attended, and the `EQMac`
    /// program's forms are unread.
    const fn server_reports(&self) -> bool {
        !self.eqmac
    }

    /// `/sheathe` or `/aggressive`: the program flips the stance's bit in the
    /// player's state word and sends `OP_PlayerStateAdd` or
    /// `OP_PlayerStateRemove` with it, and shows no line (R49-6n).
    fn toggle_stance(&mut self, stance: Stance, world: &World, out: &mut Out<'_, '_>) -> Handled {
        let states = self
            .stances
            .or_else(|| {
                let own = (*world.own_spawn)?;
                world.spawns.get(own).map(|spawn| spawn.appearance.states)
            })
            .unwrap_or_default();
        let on = !states.contains(stance.states());
        out.request(&Request::PlayerState { stance, on })?;
        self.stances = Some(if on {
            states.with(stance.states())
        } else {
            states.without(stance.states())
        });
        Ok(())
    }

    /// Whether one assist goes at a time and its answer is matched to it.
    /// Stock `EQEmu` takes any number, and each answer is taken as it comes.
    const fn waits_for_assists(&self) -> bool {
        self.project1999 || self.eqmac
    }

    /// Whether rolls take P99's ends, in order.
    const fn bounded_rolls(&self) -> bool {
        self.project1999 || self.eqmac
    }
}

impl Feature for Socials {
    #[cfg(test)]
    fn kept_rules(&self) -> Vec<(&'static str, String)> {
        vec![
            (
                "assist_answer",
                if self.project1999 {
                    "Guarded"
                } else if self.eqmac {
                    "OneAtATime"
                } else {
                    "Applied"
                }
                .into(),
            ),
            (
                "roll_ends",
                if self.bounded_rolls() {
                    "UpTo32000"
                } else {
                    "Open"
                }
                .into(),
            ),
            (
                "emote_text",
                if self.project1999 {
                    "Escaped"
                } else {
                    "AsTyped"
                }
                .into(),
            ),
        ]
    }

    fn capabilities(&self) -> Vec<crate::world::Capability> {
        use crate::world::Capability;
        if self.eqmac {
            return vec![
                Capability::Rolling,
                Capability::Emoting,
                Capability::Assisting,
                Capability::Yelling,
            ];
        }
        let mut offered = vec![
            Capability::Rolling,
            Capability::Emoting,
            Capability::Assisting,
            Capability::Yelling,
        ];
        if self.weapon_stances() {
            offered.push(Capability::WeaponStances);
        }
        if self.rewinds() {
            offered.push(Capability::Rewinding);
        }
        if self.server_reports() {
            offered.push(Capability::ServerReports);
        }
        if !self.eqmac {
            offered.push(Capability::SpellScribeUtility);
        }
        offered
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        let ClientCommand::Social(stamped) = command else {
            return false;
        };
        match stamped.command {
            SocialCommand::Random { .. }
            | SocialCommand::Emote { .. }
            | SocialCommand::SocialEmote { .. }
            | SocialCommand::Assist { .. }
            | SocialCommand::YellForHelp => true,
            SocialCommand::Animate { .. } | SocialCommand::SpellScribe => !self.eqmac,
            SocialCommand::ToggleStance { .. } => !self.eqmac && self.weapon_stances(),
            SocialCommand::Rewind => self.rewinds(),
            SocialCommand::MoveLog | SocialCommand::WebUpdate => self.server_reports(),
        }
    }

    fn explain(&mut self, message: &mut Message, world: &World, _now: Instant) {
        let told = match message {
            Message::ZoneOffer(_) | Message::ZoneAnswer(_) | Message::Handoff(_) => true,
            Message::Event(WorldEvent::Appearance { spawn_id, change }) => {
                world.own_spawn == Some(*spawn_id)
                    && matches!(
                        change,
                        AppearanceChange::StatesAdded(_) | AppearanceChange::StatesRemoved(_)
                    )
            }
            _ => false,
        };
        if told {
            self.stances = None;
        }
        if self.eqmac {
            if matches!(message, Message::Event(WorldEvent::Assisted(_)))
                && self.assists.answered(|_| true).is_none()
            {
                *message = Message::Dropped(STALE_ASSIST);
            }
            return;
        }
        if !self.project1999 {
            return;
        }
        if let Message::Event(WorldEvent::Assisted(answer)) = message {
            let current = self.assists.answered(|_| true).is_some_and(|answered| {
                let assist = answered.asked;
                !assist.superseded
                    && assist.target_revision == world.target.state().revision
                    && world.visible(assist.assistee)
                    && !world.lifecycle.blocks_motion()
            });
            *message = answer
                .target
                .filter(|id| current && world.visible(*id))
                .map_or(Message::Dropped(STALE_ASSIST), Message::AssistSelection);
            return;
        }
        for assist in self.assists.remembered_mut() {
            assist.superseded |= assist.ended_by(message, world);
        }
    }

    fn tick(&mut self, now: Instant, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        self.assists.tick(now, world.session_id(), out)?;
        Ok(())
    }

    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        let ClientCommand::Social(stamped) = command else {
            return Ok(());
        };
        match &stamped.command {
            SocialCommand::Random { low, high, .. } => {
                let (mut low, mut high) = (*low, *high);
                if self.bounded_rolls() {
                    if low.max(high) > P99_ROLL_MAX {
                        return Err(Refused::because("Use dice endpoints from 0 to 32000.").into());
                    }
                    if low > high {
                        std::mem::swap(&mut low, &mut high);
                    }
                }
                Ok(out.request(&Request::Random { low, high })?)
            }
            SocialCommand::YellForHelp => Ok(out.request(&Request::YellForHelp)?),
            // No line: stock `EQEmu` answers with its own, and moves the
            // player as a summons does.
            SocialCommand::Rewind => Ok(out.request(&Request::Rewind)?),
            SocialCommand::MoveLog => Ok(out.request(&Request::MoveLog)?),
            SocialCommand::WebUpdate => Ok(out.request(&Request::WebUpdate)?),
            SocialCommand::SpellScribe => spell_scribe(world, out),
            SocialCommand::ToggleStance { stance, .. } => {
                Ok(self.toggle_stance(*stance, world, out)?)
            }
            // The program sends the animation only while the player stands
            // still (0x49e0c1, read R47); the host checks the stillness, and
            // the session sends nothing for a player it knows isn't standing.
            SocialCommand::Animate { animation, .. } => Ok(animate(*animation, world, out)?),
            SocialCommand::Emote { text, .. } => Ok(self.emote(text, out)?),
            SocialCommand::SocialEmote { text, .. } => Ok(self.social_emote(text, out)?),
            SocialCommand::Assist { spawn_id, .. } => {
                if world.own_spawn == Some(*spawn_id) {
                    return Err(Refused::because("You cannot take your own target.")
                        .officially(ASSIST_SELF)
                        .into());
                }
                let request = Request::Assist(*spawn_id);
                if !self.waits_for_assists() {
                    return out.request(&request);
                }
                self.assists.check(|_| true)?;
                if self.project1999
                    && world.visible_spawn(*spawn_id).is_none_or(|spawn| {
                        !matches!(
                            spawn.kind,
                            crate::world::SpawnKind::Player | crate::world::SpawnKind::Npc
                        )
                    })
                {
                    return Err(
                        Refused::because("Choose a nearby player or creature to assist.").into(),
                    );
                }
                let assist = Assist {
                    assistee: *spawn_id,
                    target_revision: world.target.state().revision,
                    superseded: false,
                };
                self.assists.ask(assist, &request, world.session_id(), out)
            }
        }
    }
}

/// The native utility has no inventory action or local success response.
fn spell_scribe(world: &World, out: &mut Out<'_, '_>) -> Handled {
    let rules = eq_network_game::rules::WorldRules {
        spell_scribe_selector: *world.spell_scribe_selector,
        ..eq_network_game::rules::WorldRules::default()
    };
    let profile = world
        .player
        .as_ref()
        .and_then(|player| player.titanium_profile_type);
    match eq_network_game::spell_scribe::eligibility(out.wire.dialect(), Some(&rules), profile) {
        Some(false) => Ok(()),
        Some(true) => Ok(out.request(&Request::SpellScribe)?),
        None => Err(Refused::because(
            "The world or active profile has not supplied the spellscribe setting.",
        )
        .into()),
    }
}

/// Sends an emote's animation, unless the player has no spawn or is known
/// not to stand.
fn animate(animation: u8, world: &World, out: &mut Out<'_, '_>) -> Handled {
    if world.own_spawn.is_none()
        || world
            .posture
            .current()
            .is_some_and(|posture| posture != PostureState::Standing)
    {
        return Ok(out
            .log
            .diagnostic("An emote's animation needs the player standing".into())?);
    }
    out.request(&Request::EmoteAnimation(animation))
}

impl Socials {
    /// An ordinary `/emote`, which the player hears as the others do.
    fn emote(&self, text: &str, out: &mut Out<'_, '_>) -> Handled {
        let text = text.trim();
        if text.is_empty() {
            return Err(Refused::because("Say what you do.").into());
        }
        if text.len() >= socials::EMOTE_LONGEST {
            return Err(Refused::because("That emote is too long.").into());
        }
        if self.project1999 {
            let Ok(packet) = socials::project1999_emote(text) else {
                return Err(
                    Refused::because("That emote is too long or contains invalid text.").into(),
                );
            };
            out.send(&packet)?;
            let event = socials::local_emote(out.sender.name, text);
            let zone = out.log.zone.clone();
            return Ok(out.log.record(&zone, RecordEvent::Chat(event))?);
        }
        out.request(&Request::Emote(text.to_owned()))?;
        // The player hears their emote as the others do: the
        // servers pass it to everyone near but its maker.
        let (opcode, body) = if self.eqmac {
            (
                socials::EQMAC_EMOTE_OPCODE,
                socials::eqmac_heard_emote(out.sender.name, text),
            )
        } else {
            (
                socials::EMOTE_OPCODE,
                socials::heard_emote(out.sender.name, text),
            )
        };
        if let Some(event) = out.wire.chat(opcode, &body, false)? {
            let zone = out.log.zone.clone();
            out.log.record(&zone, RecordEvent::Chat(event))?;
        }
        Ok(())
    }

    /// A social emote's own line is the client's to print, so nothing is
    /// echoed; its text goes as the program built it.
    fn social_emote(&self, text: &str, out: &mut Out<'_, '_>) -> Handled {
        if text.trim().is_empty() {
            return Err(Refused::because("Say what you do.").into());
        }
        if text.len() >= socials::EMOTE_LONGEST {
            return Err(Refused::because("That emote is too long.").into());
        }
        if self.project1999 {
            // Its sender puts the space after the name back itself.
            let words = text.strip_prefix(' ').unwrap_or(text);
            let Ok(packet) = socials::project1999_emote(words) else {
                return Err(
                    Refused::because("That emote is too long or contains invalid text.").into(),
                );
            };
            return Ok(out.send(&packet)?);
        }
        out.request(&Request::SocialEmote(text.to_owned()))
    }
}

/// Asking for a last name: `/surname`, sent as given. The server answers
/// with the request's record ([`WorldEvent::SurnameAnswer`]) or a line of
/// its own for each refusal (`EQEmu`'s `Client::Handle_OP_Surname`: its
/// timer, level 12940, length 12942 and filter 1374), so the session adds
/// no line; a surname it takes reaches the zone's spawns as their last
/// name. Every answer reaches the host, asked or not, and nothing holds a
/// second request: the Titanium program shows each answer and paces a
/// request only by its own question (read R49-10). Stock `EQEmu` lists it
/// from source (checklist 6.507), and TAKP and Quarm from theirs
/// ([`Surnames::eqmac`], 6.604 E5); none is checked live.
#[derive(Default)]
pub(super) struct Surnames {
    eqmac: bool,
}

/// The level TAKP's and Quarm's `Handle_OP_Surname` say the client
/// requires before it asks (`SURNAME_LEVEL`).
const EQMAC_SURNAME_LEVEL: u8 = 20;
/// The longest surname they say the client sends: it cuts it to 19.
const EQMAC_SURNAME_LONGEST: usize = 19;

impl Surnames {
    /// TAKP and Quarm, from their own `Handle_OP_Surname` (Quarm fc75fcf,
    /// TAKP 44afcbf; 6.604 E5). Their comments say the client itself
    /// refuses under level 20 and cuts a surname to 19 characters, so the
    /// session refuses those first: inferred from those comments, and never
    /// more permissive than the servers, which refuse both too. Every other
    /// case (a surname already, the name filter, the content flag) is the
    /// server's line.
    pub(super) fn eqmac() -> Self {
        Self { eqmac: true }
    }
}

impl Feature for Surnames {
    #[cfg(test)]
    fn kept_rules(&self) -> Vec<(&'static str, String)> {
        vec![(
            "surname_limits",
            if self.eqmac {
                format!("SurnameLimits {{ level: {EQMAC_SURNAME_LEVEL}, longest: {EQMAC_SURNAME_LONGEST} }}")
            } else {
                "None".into()
            },
        )]
    }

    fn capabilities(&self) -> Vec<crate::world::Capability> {
        vec![crate::world::Capability::Surnaming]
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(
            command,
            ClientCommand::Name(Stamped {
                command: NameCommand::SetSurname { .. },
                ..
            })
        )
    }

    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        let ClientCommand::Name(Stamped {
            command: NameCommand::SetSurname { surname, .. },
            ..
        }) = command
        else {
            return Ok(());
        };
        // A quoted word's spaces go as given (read R49-10).
        if surname.is_empty()
            || !surname
                .bytes()
                .all(|byte| byte.is_ascii_graphic() || byte == b' ')
        {
            return Err(Refused::because("A surname is plain text.").into());
        }
        if surname.len() >= eq_network_game::names::SURNAME_FIELD
            || (self.eqmac && surname.len() > EQMAC_SURNAME_LONGEST)
        {
            return Err(Refused::because("That surname is too long.").into());
        }
        if self.eqmac
            && world
                .player
                .as_ref()
                .is_none_or(|player| player.level < EQMAC_SURNAME_LEVEL)
        {
            return Err(Refused::because("You must be level 20 to take a surname.").into());
        }
        out.request(&Request::Surname(surname.clone()))?;
        Ok(())
    }
}

/// How long a request for the title list waits for its answer before
/// another may go (inferred: `EQEmu` always answers, so this only frees a
/// request whose answer was lost).
const TITLES_WAIT: Duration = Duration::from_secs(10);
/// The least time between an answered request for the list, which draws an
/// answer of any size, and the next: the session's usual settling.
const TITLES_SETTLING: Duration = super::listing::SETTLING;

/// Choosing a title or suffix: asking for the list the player may choose
/// from, and choosing from it. `EQEmu` answers the request with the list
/// (`Client::Handle_OP_RequestTitles`) and ignores, with no line, a choice
/// of a title the character may not have (`Client::Handle_OP_SetTitle`), so
/// the session sends only a title this admission's latest list named, of a
/// kind it has text for, or 0 to clear either kind. A list nobody asked for
/// is withheld and told as a gap. Only stock `EQEmu` lists it, from source,
/// not yet checked live; nothing in a front end calls it until the program's
/// title window is read (R49-14).
#[derive(Default)]
pub(super) struct Titles {
    asked: Option<Instant>,
    answered: Option<Instant>,
    chosen: Option<Instant>,
    listed: Option<Vec<eq_network_game::names::TitleChoice>>,
    unasked: Option<usize>,
}

impl Titles {
    fn waiting(&self, now: Instant) -> bool {
        self.asked
            .is_some_and(|asked| now.saturating_duration_since(asked) < TITLES_WAIT)
    }

    fn settling(&self, now: Instant) -> bool {
        self.answered
            .is_some_and(|answered| now.saturating_duration_since(answered) < TITLES_SETTLING)
    }
}

impl Feature for Titles {
    fn capabilities(&self) -> Vec<crate::world::Capability> {
        vec![crate::world::Capability::Titling]
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(
            command,
            ClientCommand::Name(Stamped {
                command: NameCommand::RequestTitles | NameCommand::SetTitle { .. },
                ..
            })
        )
    }

    /// A new admission forgets the list and any request in flight.
    fn admitted(&mut self, _world: &mut World, _out: &mut Out<'_, '_>) -> Result<()> {
        *self = Self::default();
        Ok(())
    }

    fn explain(&mut self, message: &mut Message, _world: &World, now: Instant) {
        match message {
            Message::ZoneOffer(_) | Message::ZoneAnswer(_) | Message::Handoff(_) => {
                self.asked = None;
            }
            Message::Event(WorldEvent::TitleList(titles)) => {
                if self.waiting(now) {
                    self.listed = Some(titles.clone());
                    self.answered = Some(now);
                } else {
                    self.unasked = Some(eq_network_game::names::title_list_length(titles));
                    *message = Message::Withheld;
                }
                self.asked = None;
            }
            _ => {}
        }
    }

    fn tick(&mut self, _now: Instant, _world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        if let Some(length) = self.unasked.take() {
            out.log.gap_unsampled(
                eq_network_game::names::TITLE_LIST_OPCODE,
                Some("OP_SendTitleList"),
                length,
                crate::client::GapKind::Unread {
                    reason: "a title list no request asked for".to_owned(),
                },
            )?;
        }
        Ok(())
    }

    fn carry_out(
        &mut self,
        command: &ClientCommand,
        _world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        match command {
            ClientCommand::Name(Stamped {
                command: NameCommand::RequestTitles,
                ..
            }) => {
                if self.waiting(out.now) || self.settling(out.now) {
                    return Err(Refused::because("Wait for the list of titles.").into());
                }
                out.request(&Request::RequestTitles)?;
                self.asked = Some(out.now);
                Ok(())
            }
            ClientCommand::Name(Stamped {
                command:
                    NameCommand::SetTitle {
                        title_id, suffix, ..
                    },
                ..
            }) => {
                let has_text = |title: &eq_network_game::names::TitleChoice| {
                    title.id == *title_id
                        && !if *suffix {
                            &title.suffix
                        } else {
                            &title.prefix
                        }
                        .is_empty()
                };
                let listed = self
                    .listed
                    .as_ref()
                    .is_some_and(|listed| listed.iter().any(has_text));
                // Each choice the server takes it tells the whole zone.
                if self.chosen.is_some_and(|chosen| {
                    out.now.saturating_duration_since(chosen) < TITLES_SETTLING
                }) {
                    return Err(Refused::because("Wait a moment before choosing again.").into());
                }
                if *title_id != 0 && !listed {
                    return Err(Refused::because(
                        "Choose a title from the latest list, of a kind it has.",
                    )
                    .into());
                }
                out.request(&Request::SetTitle {
                    title_id: *title_id,
                    suffix: *suffix,
                })?;
                self.chosen = Some(out.now);
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests;
