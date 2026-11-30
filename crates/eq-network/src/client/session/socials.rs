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
    actions,
    feature::{Feature, Out, World},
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
    world::{PostureState, WorldEvent},
};
use eq_network_game::{names::NameCommand, stamp::Stamped};
use std::time::{Duration, Instant};

/// The official client's string for assisting oneself (`eqstr_us.txt`).
const ASSIST_SELF: u32 = 1403;
/// The Titanium random command's inclusive upper endpoint (0x4669ab).
const P99_ROLL_MAX: u32 = 32_000;
/// Inferred local lifetime of an assist selection (6.404). The request still
/// owns the untagged reply after this time, but can no longer change target.
const ASSIST_SELECTION: Duration = Duration::from_secs(5);

struct PendingAssist {
    assistee: u16,
    target_revision: u64,
    sent: Instant,
    superseded: bool,
}

/// How long an assist on TAKP or Quarm waits for its answer before another
/// may go. Both servers always answer, untagged (6.585, ours: the `EQMac`
/// program's own pace is unread, 6.585c).
const EQMAC_ASSIST_WAIT: Duration = Duration::from_secs(5);

/// Rolls, emotes, assists and yells.
#[derive(Default)]
pub(super) struct Socials {
    project1999: bool,
    assist: Option<PendingAssist>,
    /// TAKP and Quarm: rolls, assists, emotes and yells.
    eqmac: bool,
    /// There, when the last assist went, while it is unanswered.
    eqmac_assist: Option<Instant>,
    /// Titanium: the player's own state word as `/sheathe` and
    /// `/aggressive` last set it. The server passes the change to the others
    /// and not back (`EQEmu`'s `Handle_OP_PlayerStateAdd`), so the session
    /// keeps it, as the program keeps its own (R49-6n); a new zone, or the
    /// server's word on the player's states, sends it back to the spawn's.
    stances: Option<SpawnStates>,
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
    /// program's (R49-6n), on stock `EQEmu` only. P99's first use is
    /// attended (R3), and the `EQMac` program's forms are unread.
    const fn weapon_stances(&self) -> bool {
        !self.project1999 && !self.eqmac
    }

    /// `/sheathe` or `/aggressive`: the program flips the stance's bit in the
    /// player's state word and sends `OP_PlayerStateAdd` or
    /// `OP_PlayerStateRemove` with it, and shows no line (R49-6n).
    fn toggle_stance(
        &mut self,
        stance: Stance,
        world: &World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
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

    /// Whether rolls take P99's ends, in order.
    const fn bounded_rolls(&self) -> bool {
        self.project1999 || self.eqmac
    }
}

impl Feature for Socials {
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
            SocialCommand::Animate { .. } => !self.eqmac,
            SocialCommand::ToggleStance { .. } => !self.eqmac && self.weapon_stances(),
        }
    }

    fn explain(&mut self, message: &mut Message, world: &World) {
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
            if matches!(message, Message::Event(WorldEvent::Assisted(_))) {
                self.eqmac_assist = None;
            }
            return;
        }
        if !self.project1999 {
            return;
        }
        if let Some(pending) = &mut self.assist {
            pending.superseded |= matches!(
                message,
                Message::ZoneOffer(_) | Message::ZoneAnswer(_) | Message::Handoff(_)
            );
        }
        let Message::Event(event) = message else {
            return;
        };
        if let WorldEvent::Assisted(answer) = event {
            let current = self.assist.take().is_some_and(|pending| {
                !pending.superseded
                    && pending.sent.elapsed() < ASSIST_SELECTION
                    && pending.target_revision == world.target.state().revision
                    && world.visible(pending.assistee)
                    && !world.lifecycle.blocks_motion()
            });
            *message = answer
                .target
                .filter(|id| current && world.visible(*id))
                .map_or(Message::Withheld, Message::AssistSelection);
        } else if let Some(pending) = &mut self.assist {
            pending.superseded |= world.owns_death(event)
                || matches!(event, WorldEvent::Despawn(id) if *id == pending.assistee)
                || matches!(event, WorldEvent::Death(death) if death.spawn_id == u32::from(pending.assistee))
                || matches!(event, WorldEvent::Spawns(spawns) if spawns.iter().any(|spawn| spawn.spawn_id == pending.assistee));
        }
    }

    fn handle(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let ClientCommand::Social(stamped) = command else {
            return Ok(());
        };
        match &stamped.command {
            SocialCommand::Random { low, high, .. } => {
                let (mut low, mut high) = (*low, *high);
                if self.bounded_rolls() {
                    if low.max(high) > P99_ROLL_MAX {
                        return actions::refuse(
                            command,
                            "Use dice endpoints from 0 to 32000.",
                            out.log,
                        );
                    }
                    if low > high {
                        std::mem::swap(&mut low, &mut high);
                    }
                }
                out.request(&Request::Random { low, high })
            }
            SocialCommand::YellForHelp => out.request(&Request::YellForHelp),
            SocialCommand::ToggleStance { stance, .. } => self.toggle_stance(*stance, world, out),
            // The program sends the animation only while the player stands
            // still (0x49e0c1, read R47); the host checks the stillness, and
            // the session sends nothing for a player it knows isn't standing.
            SocialCommand::Animate { animation, .. } => animate(*animation, world, out),
            SocialCommand::Emote { text, .. } => self.emote(command, text, out),
            SocialCommand::SocialEmote { text, .. } => self.social_emote(command, text, out),
            SocialCommand::Assist { spawn_id, .. } => {
                if world.own_spawn == Some(*spawn_id) {
                    return actions::refuse_officially(
                        command,
                        ("You cannot take your own target.", Some(ASSIST_SELF)),
                        out.log,
                    );
                }
                if self.eqmac {
                    return self.eqmac_assist(command, *spawn_id, out);
                }
                if !self.project1999 {
                    return out.request(&Request::Assist(*spawn_id));
                }
                if let Some(pending) = &self.assist {
                    let reason = if pending.sent.elapsed() < ASSIST_SELECTION {
                        "Wait for the previous assist reply."
                    } else {
                        "The previous assist is unanswered. Wait for its reply or re-enter the zone."
                    };
                    return actions::refuse(command, reason, out.log);
                }
                if world.visible_spawn(*spawn_id).is_none_or(|spawn| {
                    !matches!(
                        spawn.kind,
                        crate::world::SpawnKind::Player | crate::world::SpawnKind::Npc
                    )
                }) {
                    return actions::refuse(
                        command,
                        "Choose a nearby player or creature to assist.",
                        out.log,
                    );
                }
                out.request(&Request::Assist(*spawn_id))?;
                self.assist = Some(PendingAssist {
                    assistee: *spawn_id,
                    target_revision: world.target.state().revision,
                    sent: Instant::now(),
                    superseded: false,
                });
                Ok(())
            }
        }
    }
}

/// Sends an emote's animation, unless the player has no spawn or is known
/// not to stand.
fn animate(animation: u8, world: &World, out: &mut Out<'_, '_>) -> Result<()> {
    if world.own_spawn.is_none()
        || world
            .posture
            .current()
            .is_some_and(|posture| posture != PostureState::Standing)
    {
        return out
            .log
            .diagnostic("An emote's animation needs the player standing".into());
    }
    out.request(&Request::EmoteAnimation(animation))
}

impl Socials {
    /// An ordinary `/emote`, which the player hears as the others do.
    fn emote(&self, command: &ClientCommand, text: &str, out: &mut Out<'_, '_>) -> Result<()> {
        let text = text.trim();
        if text.is_empty() {
            return actions::refuse(command, "Say what you do.", out.log);
        }
        if text.len() >= socials::EMOTE_LONGEST {
            return actions::refuse(command, "That emote is too long.", out.log);
        }
        if self.project1999 {
            let Ok(packet) = socials::project1999_emote(text) else {
                return actions::refuse(
                    command,
                    "That emote is too long or contains invalid text.",
                    out.log,
                );
            };
            out.send(&packet)?;
            let event = socials::local_emote(out.sender.name, text);
            let zone = out.log.zone.clone();
            return out.log.record(&zone, RecordEvent::Chat(event));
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

    /// Asks TAKP or Quarm to assist, one assist at a time until its answer
    /// or [`EQMAC_ASSIST_WAIT`].
    fn eqmac_assist(
        &mut self,
        command: &ClientCommand,
        spawn_id: u16,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if self
            .eqmac_assist
            .is_some_and(|sent| sent.elapsed() < EQMAC_ASSIST_WAIT)
        {
            return actions::refuse(command, "Wait for the previous assist reply.", out.log);
        }
        out.request(&Request::Assist(spawn_id))?;
        self.eqmac_assist = Some(Instant::now());
        Ok(())
    }

    /// A social emote's own line is the client's to print, so nothing is
    /// echoed; its text goes as the program built it.
    fn social_emote(
        &self,
        command: &ClientCommand,
        text: &str,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if text.trim().is_empty() {
            return actions::refuse(command, "Say what you do.", out.log);
        }
        if text.len() >= socials::EMOTE_LONGEST {
            return actions::refuse(command, "That emote is too long.", out.log);
        }
        if self.project1999 {
            // Its sender puts the space after the name back itself.
            let words = text.strip_prefix(' ').unwrap_or(text);
            let Ok(packet) = socials::project1999_emote(words) else {
                return actions::refuse(
                    command,
                    "That emote is too long or contains invalid text.",
                    out.log,
                );
            };
            return out.send(&packet);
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

    fn handle(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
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
            return actions::refuse(command, "A surname is plain text.", out.log);
        }
        if surname.len() >= eq_network_game::names::SURNAME_FIELD
            || (self.eqmac && surname.len() > EQMAC_SURNAME_LONGEST)
        {
            return actions::refuse(command, "That surname is too long.", out.log);
        }
        if self.eqmac
            && world
                .player
                .as_ref()
                .is_none_or(|player| player.level < EQMAC_SURNAME_LEVEL)
        {
            return actions::refuse(command, "You must be level 20 to take a surname.", out.log);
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
    fn waiting(&self) -> bool {
        self.asked
            .is_some_and(|asked| asked.elapsed() < TITLES_WAIT)
    }

    fn settling(&self) -> bool {
        self.answered
            .is_some_and(|answered| answered.elapsed() < TITLES_SETTLING)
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

    fn explain(&mut self, message: &mut Message, _world: &World) {
        match message {
            Message::ZoneOffer(_) | Message::ZoneAnswer(_) | Message::Handoff(_) => {
                self.asked = None;
            }
            Message::Event(WorldEvent::TitleList(titles)) => {
                if self.waiting() {
                    self.listed = Some(titles.clone());
                    self.answered = Some(Instant::now());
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

    fn handle(
        &mut self,
        command: &ClientCommand,
        _world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        match command {
            ClientCommand::Name(Stamped {
                command: NameCommand::RequestTitles,
                ..
            }) => {
                if self.waiting() || self.settling() {
                    return actions::refuse(command, "Wait for the list of titles.", out.log);
                }
                out.request(&Request::RequestTitles)?;
                self.asked = Some(Instant::now());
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
                if self
                    .chosen
                    .is_some_and(|chosen| chosen.elapsed() < TITLES_SETTLING)
                {
                    return actions::refuse(
                        command,
                        "Wait a moment before choosing again.",
                        out.log,
                    );
                }
                if *title_id != 0 && !listed {
                    return actions::refuse(
                        command,
                        "Choose a title from the latest list, of a kind it has.",
                        out.log,
                    );
                }
                out.request(&Request::SetTitle {
                    title_id: *title_id,
                    suffix: *suffix,
                })?;
                self.chosen = Some(Instant::now());
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests;
