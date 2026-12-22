//! The player's choices before a zone: the world from the login server's
//! list, then the character from the world's. Each choice is validated
//! against the one list it was made from.
use super::{ClientCommand, ClientEvent, Events};
use anyhow::{ensure, Context, Result};
use eq_network_game::{
    characters::CharacterChoice,
    servers::{ServerChoice, ServerRefusal},
    world::WorldEvent,
};
use std::sync::mpsc::Receiver;

/// The configured world's place in the login server's list. It must be
/// listed, and take players.
///
/// # Errors
/// Returns an error when the world is not listed, or is down or locked.
pub(super) fn configured_world(servers: &[ServerChoice], name: &str) -> Result<usize> {
    let index = servers
        .iter()
        .position(|server| server.name.eq_ignore_ascii_case(name))
        .context("configured server name was not found in the server list")?;
    ensure!(
        servers[index].status.open(),
        "configured server is unavailable or locked"
    );
    Ok(index)
}

/// The login server's list, published for the player to choose a world
/// from when none is configured.
pub(super) struct Worlds {
    id: u64,
    servers: Vec<ServerChoice>,
}

impl Worlds {
    /// Publishes the list.
    ///
    /// # Errors
    /// Returns an error when the host's event handler fails.
    pub fn publish(servers: Vec<ServerChoice>, log: &mut Events<'_>) -> Result<Self> {
        let worlds = Self {
            id: rand::random(),
            servers,
        };
        log.send(ClientEvent::World(WorldEvent::ServerSelection {
            selection_id: worlds.id,
            servers: worlds.servers.clone(),
        }))?;
        Ok(worlds)
    }

    /// The player's choice, from the host's queue: a world of this list
    /// that takes players. Any other command is dropped, and told.
    pub fn poll(
        &self,
        commands: Option<&Receiver<ClientCommand>>,
        log: &mut Events<'_>,
    ) -> Result<Option<usize>> {
        for command in commands.into_iter().flat_map(Receiver::try_iter).take(64) {
            if let Some(choice) = self.choose(&command) {
                return Ok(Some(choice));
            }
            log.drop_command(&command, "The player is at server selection")?;
        }
        Ok(None)
    }

    fn choose(&self, command: &ClientCommand) -> Option<usize> {
        match command {
            ClientCommand::SelectServer {
                selection_id,
                index,
            } if *selection_id == self.id => self
                .servers
                .get(*index)
                .filter(|server| server.status.open())
                .map(|_| *index),
            _ => None,
        }
    }

    /// The name of the world at this place in the list.
    pub fn name(&self, index: usize) -> &str {
        &self.servers[index].name
    }

    /// Tells the player the login server refused their choice; the list
    /// stays up for another.
    ///
    /// # Errors
    /// Returns an error when the host's event handler fails.
    pub fn refused(&self, refusal: ServerRefusal, log: &mut Events<'_>) -> Result<()> {
        log.send(ClientEvent::World(WorldEvent::ServerRefused {
            selection_id: self.id,
            refusal,
        }))
    }
}

/// What the player chose on the selection screen.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Choice {
    /// Enter the world as this listed character.
    Enter(String, eq_network_game::exchange::PlayerTrade),
    /// Create a new character first.
    Create(eq_network_game::creation::NewCharacter),
    /// List-scoped name request, carrying frontend identity, race and gender.
    GenerateName(u64, u64, u32, u32),
    /// An explicitly confirmed identity, validated by the deletion owner.
    Delete(eq_network_game::deletion::Request),
}

impl Choice {
    /// Tells the host that the world stage can't take this choice now, as
    /// any other dropped command is told.
    ///
    /// # Errors
    /// Returns an error when the host's event handler fails.
    pub fn dropped(&self, reason: &str, log: &mut Events<'_>) -> Result<()> {
        log.send(ClientEvent::CommandDropped {
            command: match self {
                Self::Enter(..) => "SelectCharacter",
                Self::Create(_) => "CreateCharacter",
                Self::GenerateName(..) => "GenerateName",
                Self::Delete(_) => "DeleteCharacter",
            },
            reason: reason.to_owned(),
        })
    }
}

#[cfg(test)]
impl Choice {
    /// The character to enter, ignoring creation requests.
    fn entered(self) -> Option<String> {
        match self {
            Self::Enter(name, _) => Some(name),
            Self::Create(_) | Self::GenerateName(..) | Self::Delete(_) => None,
        }
    }
}

pub(super) struct Selection {
    id: u64,
    connection_id: u64,
    deletion: Option<eq_network_game::deletion::Rules>,
    characters: Vec<CharacterChoice>,
}

impl Selection {
    /// Publishes a new list; configured names retain automatic-entry behavior.
    pub fn new(
        characters: Vec<CharacterChoice>,
        configured: &str,
        creation: Option<eq_network_game::creation::Rules>,
        connection_id: u64,
        deletion: Option<eq_network_game::deletion::Rules>,
        log: &mut Events<'_>,
    ) -> Result<(Self, Option<String>)> {
        let selected = if configured.is_empty() {
            None
        } else {
            Some(
                characters
                    .iter()
                    .find(|entry| entry.name.eq_ignore_ascii_case(configured))
                    .context("configured character is absent from character selection")?
                    .name
                    .clone(),
            )
        };
        let selection = Self {
            id: next_identity()?,
            connection_id,
            deletion,
            characters,
        };
        selection.publish(creation, log)?;
        Ok((selection, selected))
    }

    /// Restore this connection's existing list after a rejected entry. A new
    /// choice identity prevents queued commands for the old attempt from running.
    pub fn reopen(
        &mut self,
        creation: Option<eq_network_game::creation::Rules>,
        log: &mut Events<'_>,
    ) -> Result<()> {
        self.id = next_identity()?;
        log.character.clear();
        log.send(ClientEvent::Progress(
            super::ConnectionStage::SelectingCharacter,
        ))?;
        self.publish(creation, log)
    }

    fn publish(
        &self,
        creation: Option<eq_network_game::creation::Rules>,
        log: &mut Events<'_>,
    ) -> Result<()> {
        log.send(ClientEvent::World(WorldEvent::CharacterSelection {
            selection_id: self.id,
            connection_id: self.connection_id,
            characters: self.characters.clone(),
            creation,
            deletion: self.deletion,
        }))
    }

    pub fn entry_for(&self, name: &str) -> Option<&CharacterChoice> {
        self.characters
            .iter()
            .find(|row| row.name.eq_ignore_ascii_case(name))
    }

    pub fn scope(&self) -> eq_network_game::deletion::Scope {
        eq_network_game::deletion::Scope {
            connection_id: self.connection_id,
            selection_id: self.id,
        }
    }

    pub fn deletion(&self) -> Option<eq_network_game::deletion::Rules> {
        self.deletion
    }

    pub fn contains(&self, name: &str) -> bool {
        self.characters
            .iter()
            .filter(|entry| entry.name == name)
            .count()
            == 1
    }

    /// Drops stale choices and zone actions, telling of each, and sends no
    /// packets. Server filters chosen
    /// for the character entered next are kept in `filters`, checked against
    /// the generation's packet.
    pub fn poll(
        &self,
        commands: Option<&Receiver<ClientCommand>>,
        filters: Option<(
            &std::cell::RefCell<eq_network_game::filters::ServerFilters>,
            eq_network_game::GameDialect,
        )>,
        log: &mut Events<'_>,
    ) -> Result<Option<Choice>> {
        for command in commands.into_iter().flat_map(Receiver::try_iter).take(64) {
            if let Some((kept, dialect)) = filters {
                if super::session::server_filters::choose(&command, self.id, dialect, kept, log)? {
                    continue;
                }
            }
            match self.choose(command) {
                Ok(choice) => return Ok(Some(choice)),
                Err(command) => {
                    log.drop_command(&command, "The player is at character selection")?;
                }
            }
        }
        Ok(None)
    }

    /// The choice this command makes from this list, or the command back.
    fn choose(&self, command: ClientCommand) -> std::result::Result<Choice, Box<ClientCommand>> {
        match command {
            // Even stale requests receive a typed local refusal from the owner.
            ClientCommand::DeleteCharacter(request) => Ok(Choice::Delete(request)),
            ClientCommand::SelectCharacter {
                selection_id,
                slot,
                player_trade,
            } if selection_id == self.id => self
                .characters
                .iter()
                .find(|entry| entry.slot == slot)
                .map(|entry| Choice::Enter(entry.name.clone(), player_trade))
                .ok_or_else(|| Box::new(command)),
            ClientCommand::GenerateName {
                selection_id,
                request_id,
                race,
                gender,
            } if selection_id == self.id => {
                Ok(Choice::GenerateName(selection_id, request_id, race, gender))
            }
            ClientCommand::CreateCharacter {
                selection_id,
                character,
            } if selection_id == self.id => Ok(Choice::Create(character)),
            command => Err(Box::new(command)),
        }
    }
}

/// Never reuse a list identity within this process, including on reconnect.
fn next_identity() -> Result<u64> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
        value.checked_add(1)
    })
    .map_err(|_| anyhow::anyhow!("character-list identity exhausted"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::ClientConfig;
    use eq_network_game::{movement::MotionAnswer, stamp::Admitted};
    use eq_network_game::{
        movement::{MovementMode, MovementRequest, StepCommand},
        servers::ServerStatus,
        stamp::Stamp,
        world::Position,
    };
    use std::time::Instant;

    fn move_at(created: Instant) -> ClientCommand {
        ClientCommand::Step(
            Stamp {
                session_id: 3,
                created,
            }
            .on(StepCommand::Move(MovementRequest::new(
                MovementMode::Forward,
                Position::default(),
            ))),
        )
    }

    fn world(name: &str, status: ServerStatus) -> ServerChoice {
        ServerChoice {
            name: name.into(),
            status,
            players: None,
            preferred: false,
        }
    }

    #[test]
    fn a_configured_world_must_be_listed_and_up() {
        let servers = [
            world("Example Down", ServerStatus::Down),
            world("Example Locked", ServerStatus::Locked),
            world("Example Up", ServerStatus::Up),
        ];
        assert_eq!(configured_world(&servers, "example up").unwrap(), 2);
        for name in ["Example Down", "Example Locked"] {
            let error = configured_world(&servers, name).unwrap_err().to_string();
            assert!(error.contains("unavailable or locked"), "{error}");
        }
        let missing = configured_world(&servers, "Elsewhere").unwrap_err();
        assert!(missing.to_string().contains("not found"));
    }

    /// Checks that a poll told of these commands, in order, as dropped, and
    /// gave the move made at `created` its own refusal just before.
    fn only_dropped(events: &[ClientEvent], created: Instant, commands: &[&str]) {
        let mut told = Vec::new();
        let mut refused = Vec::new();
        for event in events {
            match event {
                ClientEvent::CommandDropped { command, reason } => {
                    assert!(reason.starts_with("The player is at"), "{reason}");
                    told.push(*command);
                }
                ClientEvent::World(WorldEvent::MotionAnswer(Admitted {
                    session_id: 3,
                    event: MotionAnswer::Refused { created: stamp, .. },
                })) => {
                    assert_eq!(*stamp, created);
                    refused.push(told.len());
                }
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(told, commands);
        let step = commands.iter().position(|command| *command == "Move");
        assert_eq!(refused, Vec::from_iter(step));
    }

    #[test]
    fn only_a_current_open_world_can_be_chosen() {
        let worlds = Worlds {
            id: 9,
            servers: vec![
                world("Example Up", ServerStatus::Up),
                world("Example Down", ServerStatus::Down),
            ],
        };
        let choice = |selection_id, index| ClientCommand::SelectServer {
            selection_id,
            index,
        };
        assert_eq!(worlds.choose(&choice(9, 0)), Some(0));
        // A stale list, a world that is down, and a place past the list.
        assert_eq!(worlds.choose(&choice(8, 0)), None);
        assert_eq!(worlds.choose(&choice(9, 1)), None);
        assert_eq!(worlds.choose(&choice(9, 2)), None);
        let (sender, receiver) = std::sync::mpsc::channel();
        sender.send(choice(8, 0)).unwrap();
        let created = Instant::now();
        sender.send(move_at(created)).unwrap();
        sender
            .send(ClientCommand::SelectCharacter {
                selection_id: 9,
                slot: 0,
                player_trade: eq_network_game::exchange::PlayerTrade::Everyone,
            })
            .unwrap();
        sender.send(choice(9, 0)).unwrap();
        let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Example Up", "");
        let mut events = Vec::new();
        let mut handler = |event| {
            events.push(event);
            Ok(())
        };
        let mut log = Events::new(&config, &mut handler);
        assert_eq!(worlds.poll(Some(&receiver), &mut log).unwrap(), Some(0));
        assert_eq!(worlds.poll(Some(&receiver), &mut log).unwrap(), None);
        assert_eq!(worlds.poll(None, &mut log).unwrap(), None);
        drop(log);
        // The stale list's choice, the move and the character choice.
        only_dropped(
            &events,
            created,
            &["SelectServer", "Move", "SelectCharacter"],
        );
        assert_eq!(worlds.name(0), "Example Up");
    }

    #[test]
    fn a_dropped_choice_is_told_by_its_command_s_own_name_alone() {
        use eq_network_game::{creation::NewCharacter, deletion};
        let selection = Selection {
            id: 9,
            connection_id: 1,
            deletion: None,
            characters: vec![CharacterChoice {
                slot: 3,
                name: "Example".into(),
                level: None,
                zone_id: None,
                look: None,
            }],
        };
        for command in [
            ClientCommand::SelectCharacter {
                selection_id: 9,
                slot: 3,
                player_trade: eq_network_game::exchange::PlayerTrade::Everyone,
            },
            ClientCommand::CreateCharacter {
                selection_id: 9,
                character: NewCharacter::with_points_in("Example", (1, 2, 0), (212, 2), 4).unwrap(),
            },
            ClientCommand::GenerateName {
                selection_id: 9,
                request_id: 1,
                race: 1,
                gender: 0,
            },
            ClientCommand::DeleteCharacter(
                deletion::Request::new(selection.scope(), 1, "Example", "Example").unwrap(),
            ),
        ] {
            let name = command.name();
            let choice = selection.choose(command).unwrap();
            let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Example Up", "");
            let mut events = Vec::new();
            let mut handler = |event| {
                events.push(event);
                Ok(())
            };
            let mut log = Events::new(&config, &mut handler);
            choice.dropped("Not now", &mut log).unwrap();
            drop(log);
            assert!(
                matches!(
                    events.as_slice(),
                    [ClientEvent::CommandDropped { command, reason }]
                        if *command == name && reason == "Not now"
                ),
                "{name}: {events:?}"
            );
        }
    }

    #[test]
    fn only_current_occupied_slots_can_enter_world() {
        let selection = Selection {
            id: 9,
            connection_id: 1,
            deletion: None,
            characters: vec![CharacterChoice {
                slot: 3,
                name: "Example".into(),
                level: None,
                zone_id: None,
                look: None,
            }],
        };
        for (id, slot, expected) in [(9, 3, Some("Example")), (8, 3, None), (9, 2, None)] {
            assert_eq!(
                selection
                    .choose(ClientCommand::SelectCharacter {
                        selection_id: id,
                        slot,
                        player_trade: eq_network_game::exchange::PlayerTrade::Everyone,
                    })
                    .ok()
                    .and_then(Choice::entered)
                    .as_deref(),
                expected
            );
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        let created = Instant::now();
        sender.send(move_at(created)).unwrap();
        sender
            .send(ClientCommand::SelectCharacter {
                selection_id: 8,
                slot: 3,
                player_trade: eq_network_game::exchange::PlayerTrade::Everyone,
            })
            .unwrap();
        sender
            .send(ClientCommand::SelectCharacter {
                selection_id: 9,
                slot: 3,
                player_trade: eq_network_game::exchange::PlayerTrade::Everyone,
            })
            .unwrap();
        let config = ClientConfig::new("ACCOUNT", "PASSWORD", "Example Up", "");
        let mut events = Vec::new();
        let mut handler = |event| {
            events.push(event);
            Ok(())
        };
        let mut log = Events::new(&config, &mut handler);
        assert_eq!(
            selection
                .poll(Some(&receiver), None, &mut log)
                .unwrap()
                .and_then(Choice::entered)
                .as_deref(),
            Some("Example")
        );
        assert!(selection
            .poll(Some(&receiver), None, &mut log)
            .unwrap()
            .is_none());
        drop(log);
        // The move, then the stale list's choice.
        only_dropped(&events, created, &["Move", "SelectCharacter"]);
    }
}
