//! Creating a character at the world server. Every client generation takes
//! the same steps: the world approves the name, then creates the character
//! and sends the new character list. A server type says whether it creates
//! characters, and its client generation builds the packets.
pub(super) mod names;
pub(super) mod start;

use super::{ClientEvent, Events};
use anyhow::{Context, Result};
use eq_network_game::{
    command::EncodedCommand,
    creation::{self, CreationOutcome, NewCharacter},
    world::WorldEvent,
};
use eq_network_transport::Transport;
use std::time::{Duration, Instant};

/// How a client generation asks the world for a new character.
pub(super) trait Creation: Sync {
    /// Choices offered to a frontend before zone admission.
    fn rules(&self) -> creation::Rules;
    /// Asks the world to approve the character's name.
    ///
    /// # Errors
    /// Refuses a character the server would refuse.
    fn approval(&self, character: &NewCharacter) -> Result<EncodedCommand>;

    /// Asks the world to create the character once it approved the name.
    ///
    /// # Errors
    /// Refuses a character the server would refuse.
    fn request(&self, character: &NewCharacter) -> Result<EncodedCommand>;
}

/// Titanium's creation packets, which P99 and `EQEmu` take.
pub(super) struct Titanium;

impl Creation for Titanium {
    fn rules(&self) -> creation::Rules {
        creation::Rules::Titanium
    }
    fn approval(&self, character: &NewCharacter) -> Result<EncodedCommand> {
        creation::titanium_approval(character)
    }

    fn request(&self, character: &NewCharacter) -> Result<EncodedCommand> {
        creation::titanium_request(character)
    }
}

/// P99 uses Titanium packets with classic creation choices.
pub(super) struct Classic;

impl Creation for Classic {
    fn rules(&self) -> creation::Rules {
        creation::Rules::Classic
    }
    fn approval(&self, character: &NewCharacter) -> Result<EncodedCommand> {
        Titanium.approval(character)
    }
    fn request(&self, character: &NewCharacter) -> Result<EncodedCommand> {
        Titanium.request(character)
    }
}

/// `EQMac`'s creation packets, which TAKP takes.
pub(super) struct EqMac;

impl Creation for EqMac {
    fn rules(&self) -> creation::Rules {
        creation::Rules::EqMac
    }
    fn approval(&self, character: &NewCharacter) -> Result<EncodedCommand> {
        creation::eqmac_approval(character)
    }

    fn request(&self, character: &NewCharacter) -> Result<EncodedCommand> {
        creation::eqmac_request(character)
    }
}

/// How a server that creates characters by these rules is asked for one.
pub(super) fn by(rules: creation::Rules) -> &'static dyn Creation {
    match rules {
        creation::Rules::Classic => &Classic,
        creation::Rules::Titanium => &Titanium,
        creation::Rules::EqMac => &EqMac,
    }
}

/// A character the player asked for, as far as the world has taken it.
pub(super) struct Creating {
    creation: &'static dyn Creation,
    character: NewCharacter,
    /// Whether the world approved the name and the creation request went out.
    requested: bool,
    started: Instant,
}

impl Creating {
    /// The character and first-entry preference belonging to this attempt.
    pub(super) fn start_choice(&self) -> (String, bool) {
        (self.character.name.clone(), self.character.tutorial)
    }

    /// Asks the world to approve the name of the character the player chose;
    /// refuses the character at once when the server type creates none, or
    /// the world would refuse it.
    ///
    /// # Errors
    /// Returns an error when the connection or the host's event handler fails.
    pub(super) fn start(
        creation: Option<&'static dyn Creation>,
        character: NewCharacter,
        session: &mut dyn Transport,
        log: &mut Events<'_>,
    ) -> Result<Option<Self>> {
        let approval = creation
            .context("this server does not create characters yet")
            .and_then(|creation| {
                anyhow::ensure!(
                    creation
                        .rules()
                        .classes(character.race, None)
                        .iter()
                        .any(|(class, _)| *class == character.class),
                    "race or class is not offered by this server policy"
                );
                anyhow::ensure!(
                    creation
                        .rules()
                        .appearance(character.race, character.gender)
                        .accepts(&character),
                    "appearance is not offered by this server policy"
                );
                anyhow::ensure!(
                    !character.tutorial || creation.rules().offers_tutorial(),
                    "tutorial is not offered by this server policy"
                );
                Ok((creation, creation.approval(&character)?))
            });
        match approval {
            Ok((creation, packet)) => {
                session.send(packet.opcode, &packet.body)?;
                Ok(Some(Self {
                    creation,
                    character,
                    requested: false,
                    started: Instant::now(),
                }))
            }
            Err(error) => {
                log.diagnostic(format!("Rejected character creation: {error}"))?;
                told(character.name, CreationOutcome::NotSent, log)?;
                Ok(None)
            }
        }
    }

    /// The world's one-byte answer: an approved name sends the creation
    /// request, and a refused name or creation ends the attempt.
    ///
    /// # Errors
    /// Returns an error when the creation request cannot be built, or the
    /// connection or the host's event handler fails.
    pub(super) fn answered(
        mut self,
        answer: &[u8],
        session: &mut dyn Transport,
        log: &mut Events<'_>,
    ) -> Result<Option<Self>> {
        if answer.first() == Some(&1) && !self.requested {
            let packet = self.creation.request(&self.character)?;
            session.send(packet.opcode, &packet.body)?;
            self.requested = true;
            return Ok(Some(self));
        }
        let outcome = if self.requested {
            CreationOutcome::CreationRefused
        } else {
            CreationOutcome::NameRefused
        };
        told(self.character.name, outcome, log)?;
        Ok(None)
    }

    /// Whether the creation request went out, so the next character list
    /// is the one with the new character.
    pub(super) fn requested(&self) -> bool {
        self.requested
    }

    /// A missing reply requires reconnecting, because name approval has no
    /// request identity with which to distinguish a late reply from a retry.
    pub(super) fn expired(&self) -> bool {
        self.started.elapsed() >= Duration::from_secs(60)
    }

    /// Tells the host the world created the character.
    ///
    /// # Errors
    /// Returns an error when the host's event handler fails.
    pub(super) fn created(
        self,
        entries: &[eq_network_game::characters::CharacterChoice],
        log: &mut Events<'_>,
    ) -> Result<()> {
        anyhow::ensure!(entries.iter().any(|entry| entry.name.eq_ignore_ascii_case(&self.character.name)),
            "The refreshed character list did not confirm creation. Reconnect to check whether the character was created.");
        told(self.character.name, CreationOutcome::Created, log)
    }
}

/// Tells the host how the world took the character.
fn told(name: String, outcome: CreationOutcome, log: &mut Events<'_>) -> Result<()> {
    log.send(ClientEvent::World(WorldEvent::CharacterCreation {
        name,
        outcome,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::ClientConfig;
    use eq_network_game::creation::{
        APPROVE_NAME_OPCODE, CREATE_OPCODE, EQMAC_APPROVE_NAME_OPCODE, EQMAC_CREATE_OPCODE,
    };

    /// A connection that keeps what the client sent.
    #[derive(Default)]
    struct Kept(Vec<(u16, Vec<u8>)>);

    impl Transport for Kept {
        fn send(&mut self, opcode: u16, body: &[u8]) -> Result<()> {
            self.0.push((opcode, body.to_vec()));
            Ok(())
        }

        fn receive(&mut self) -> Result<Option<crate::transport::Application>> {
            Ok(None)
        }

        fn close(&mut self) -> Result<()> {
            Ok(())
        }

        fn last_received_seconds(&self) -> u64 {
            0
        }
    }

    /// A human cleric of Rodcet Nife starting in North Qeynos.
    fn cleric() -> NewCharacter {
        NewCharacter::with_points_in("Testcleric", (1, 2, 0), (212, 2), 4).unwrap()
    }

    /// What the host heard about the creation.
    fn outcomes(events: &[ClientEvent]) -> Vec<(String, CreationOutcome)> {
        events
            .iter()
            .filter_map(|event| match event {
                ClientEvent::World(WorldEvent::CharacterCreation { name, outcome }) => {
                    Some((name.clone(), *outcome))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn an_approved_name_sends_the_creation_and_the_new_list_reports_it() {
        let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "");
        let mut events = Vec::new();
        let mut handler = |event| {
            events.push(event);
            Ok(())
        };
        let mut log = Events::new(&config, &mut handler);
        let mut kept = Kept::default();
        let attempt = Creating::start(Some(&EqMac), cleric(), &mut kept, &mut log)
            .unwrap()
            .expect("the name goes to the world");
        assert!(!attempt.requested());
        assert!(!attempt.expired());
        let attempt = attempt
            .answered(&[1], &mut kept, &mut log)
            .unwrap()
            .expect("an approved name sends the creation");
        assert!(attempt.requested());
        attempt
            .created(
                &[eq_network_game::characters::CharacterChoice {
                    slot: 0,
                    name: "Testcleric".into(),
                    level: Some(1),
                    zone_id: Some(2),
                    look: None,
                }],
                &mut log,
            )
            .unwrap();
        drop(log);
        let sent: Vec<(u16, usize)> = kept.0.iter().map(|(op, body)| (*op, body.len())).collect();
        assert_eq!(
            sent,
            [(EQMAC_APPROVE_NAME_OPCODE, 76), (EQMAC_CREATE_OPCODE, 8452)]
        );
        assert_eq!(
            outcomes(&events),
            [("Testcleric".into(), CreationOutcome::Created)]
        );
    }

    #[test]
    fn an_unconfirmed_list_never_reports_success_and_timeout_requires_reconnect() {
        let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "");
        let mut events = Vec::new();
        let mut handler = |event| {
            events.push(event);
            Ok(())
        };
        let mut log = Events::new(&config, &mut handler);
        let mut kept = Kept::default();
        let mut attempt = Creating::start(Some(&EqMac), cleric(), &mut kept, &mut log)
            .unwrap()
            .unwrap();
        attempt.started = Instant::now().checked_sub(Duration::from_secs(61)).unwrap();
        assert!(attempt.expired());
        assert!(attempt.created(&[], &mut log).is_err());
        drop(log);
        assert_eq!(outcomes(&events), [] as [(String, CreationOutcome); 0]);
    }

    #[test]
    fn a_refusal_or_a_server_without_creation_ends_the_attempt() {
        let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Test Server", "");
        let mut events = Vec::new();
        let mut handler = |event| {
            events.push(event);
            Ok(())
        };
        let mut log = Events::new(&config, &mut handler);
        let mut kept = Kept::default();
        // A server type that creates no characters sends nothing.
        assert!(Creating::start(None, cleric(), &mut kept, &mut log)
            .unwrap()
            .is_none());
        assert_eq!(kept.0.len(), 0, "{:?}", kept.0);
        // On both generations, a refused name ends the attempt, and so does
        // a refused creation, which the world reports on the same opcode
        // after the name was approved: TAKP's world sent 1, then 0.
        for creation in [&Titanium as &'static dyn Creation, &EqMac] {
            let attempt = Creating::start(Some(creation), cleric(), &mut kept, &mut log)
                .unwrap()
                .unwrap();
            assert!(attempt
                .answered(&[0], &mut kept, &mut log)
                .unwrap()
                .is_none());
            let attempt = Creating::start(Some(creation), cleric(), &mut kept, &mut log)
                .unwrap()
                .unwrap()
                .answered(&[1], &mut kept, &mut log)
                .unwrap()
                .unwrap();
            assert!(attempt
                .answered(&[0], &mut kept, &mut log)
                .unwrap()
                .is_none());
        }
        drop(log);
        let sent: Vec<u16> = kept.0.iter().map(|(opcode, _)| *opcode).collect();
        assert_eq!(
            sent,
            [
                APPROVE_NAME_OPCODE,
                APPROVE_NAME_OPCODE,
                CREATE_OPCODE,
                EQMAC_APPROVE_NAME_OPCODE,
                EQMAC_APPROVE_NAME_OPCODE,
                EQMAC_CREATE_OPCODE
            ]
        );
        let refused = |outcome| ("Testcleric".to_owned(), outcome);
        assert_eq!(
            outcomes(&events),
            [
                refused(CreationOutcome::NotSent),
                refused(CreationOutcome::NameRefused),
                refused(CreationOutcome::CreationRefused),
                refused(CreationOutcome::NameRefused),
                refused(CreationOutcome::CreationRefused)
            ]
        );
    }
}
