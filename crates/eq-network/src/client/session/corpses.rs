//! Players' corpses: `/consent` and `/deny`, `/corpse`, `/corpsedrag` and
//! `/corpsedrop`. The host picks a corpse by its spawn; the session names it
//! as the server knows it (`Name's corpse12`) and refuses what the server
//! would drop without a word. The server says the rest in its own string
//! table messages, and a dragged corpse moves as any spawn does.
//!
//! TAKP and Quarm (6.591, from their own handlers at TAKP 44afcbf and
//! Quarm fc75fcf) take the same requests on their own opcodes, with these
//! differences:
//! - A consent toggles: one given again takes it back, and neither server
//!   has a deny. So `/deny` is refused (row 6.591a for the program's).
//! - Only Quarm takes `/corpsedrop`, on an opcode of its own.
//! - `/corpse` goes at most every 250 ms; the session withholds one sooner
//!   without a word (ours, row 6.591c).
//! - The local refusals cite no string numbers there, which are
//!   Titanium's.
use super::{
    feature::{Feature, Handled, NotDone, Out, Refused, World},
    ClientCommand, ClientEvent,
};
use anyhow::Result;
use eq_network_game::server_rules::{CorpseConsent, ServerRules};
use eq_network_game::GameDialect;
use eq_network_game::{corpses::CorpseAnswer, stamp::Admitted};
use eq_network_game::{corpses::CorpseCommand, stamp::Stamped};
use eq_network_game::{
    request::Request,
    world::{SpawnKind, WorldEvent},
};
use std::time::{Duration, Instant};

/// Consents, summons and drags the player's and others' corpses.
pub(super) struct Corpses {
    consent: CorpseConsent,
    /// Whether the server takes `/corpsedrop`.
    drop: bool,
    /// The least time between two `/corpse`, and when the last went.
    summon_pace: Option<Duration>,
    last_summon: Option<Instant>,
    /// Whether the words and targets are the Titanium program's.
    official: bool,
    /// The automatic consents sent, where the program has them; sent only by
    /// an explicit command.
    auto_consent: Option<[Option<bool>; 3]>,
}

impl Corpses {
    /// Corpses under the server's rules, as its client program asks.
    pub(super) const fn new(rules: &ServerRules) -> Self {
        let official = match rules.server.dialect() {
            GameDialect::Titanium => true,
            // RoF2's requests are not read.
            GameDialect::EqMac | GameDialect::Rof2 => false,
        };
        Self {
            consent: rules.corpse_consent.value,
            drop: rules.corpse_drop.value,
            summon_pace: rules.corpse_summon_pace.value,
            last_summon: None,
            official,
            auto_consent: if official { Some([None; 3]) } else { None },
        }
    }

    /// Why the server can't do what the command asks for.
    const fn missing(&self, command: &CorpseCommand) -> Option<&'static str> {
        match (command, self.consent) {
            (CorpseCommand::Consent { given: false, .. }, CorpseConsent::Toggles) => Some(
                "This server takes a consent back when you give it again; consent the name again.",
            ),
            (CorpseCommand::Drop { .. }, _) if !self.drop => {
                Some("This server has no corpse drop.")
            }
            _ => None,
        }
    }
}

/// The official client's string (`eqstr_us.txt`) refusing a consent to no
/// name.
const INVALID_NAME: u32 = 397;
/// Its string refusing a consent to the player themselves.
const YOURSELF: u32 = 399;

/// The request a command makes, or why it is not sent; `official` cites the
/// official client's strings, which are Titanium's.
fn request(command: &CorpseCommand, world: &World, official: bool) -> Result<Request, Refused> {
    let cite = |string_id| official.then_some(string_id);
    let player = world.player.as_ref().ok_or("Not in the zone yet")?;
    // Titanium sends the selected corpse regardless of which corpse kind the
    // record names. Permission to move it remains the server's decision.
    let corpse = |spawn_id: u16| -> Result<String, Refused> {
        let spawn = world
            .spawns
            .all()
            .find(|spawn| spawn.spawn_id == spawn_id)
            .ok_or("That corpse is not here")?;
        if spawn.kind == SpawnKind::PlayerCorpse || (official && spawn.kind == SpawnKind::NpcCorpse)
        {
            Ok(spawn.name.clone())
        } else {
            Err("That is not a player's corpse".into())
        }
    };
    Ok(match command {
        // Names the official client will not send, which it refuses in its
        // own words (eqstr 397 and 399).
        CorpseCommand::Consent { name, .. } if name.trim().is_empty() => {
            return Err(Refused::because("That is not a name you can consent")
                .officially(cite(INVALID_NAME)));
        }
        CorpseCommand::Consent { name, .. } if name.eq_ignore_ascii_case(&player.name) => {
            return Err(
                Refused::because("You do not need to consent yourself").officially(cite(YOURSELF))
            );
        }
        CorpseCommand::Consent { name, given, .. } => Request::Consent {
            name: name.trim().into(),
            given: *given,
        },
        CorpseCommand::Summon { spawn_id, .. } => Request::SummonCorpse(corpse(*spawn_id)?),
        CorpseCommand::Drag { spawn_id, .. } => Request::DragCorpse(corpse(*spawn_id)?),
        CorpseCommand::Drop { spawn_id, .. } => Request::DropCorpse {
            corpse: spawn_id.map(corpse).transpose()?,
        },
        CorpseCommand::SetAutoConsent { .. } => return Err("Not a corpse command".into()),
    })
}

impl Feature for Corpses {
    #[cfg(test)]
    fn kept_rules(&self) -> Vec<(&'static str, String)> {
        vec![
            ("corpse_consent", format!("{:?}", self.consent)),
            ("corpse_drop", self.drop.to_string()),
            ("corpse_summon_pace", format!("{:?}", self.summon_pace)),
        ]
    }

    fn capabilities(&self) -> Vec<crate::world::Capability> {
        let mut caps = vec![crate::world::Capability::Corpses];
        if self.auto_consent.is_some() {
            caps.push(crate::world::Capability::CorpseAutoConsent);
        }
        caps
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        (self.auto_consent.is_some()
            && matches!(
                command,
                ClientCommand::Corpse(Stamped {
                    command: CorpseCommand::SetAutoConsent { .. },
                    ..
                })
            ))
            || matches!(
                command,
                ClientCommand::Corpse(Stamped {
                    command: CorpseCommand::Consent { .. }
                        | CorpseCommand::Summon { .. }
                        | CorpseCommand::Drag { .. }
                        | CorpseCommand::Drop { .. },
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
        let ClientCommand::Corpse(stamped) = command else {
            return Ok(());
        };
        if let CorpseCommand::SetAutoConsent { audience, enabled } = stamped.command {
            let session_id = stamped.stamp.session_id;
            let sent = self
                .auto_consent
                .as_mut()
                .filter(|_| session_id == world.session_id() && world.player.as_ref().is_some());
            let Some(sent) = sent else {
                return Err(
                    Refused::because("Auto consent is unavailable on this zone visit").into(),
                );
            };
            if sent[audience.index()] == Some(enabled) {
                return Ok(());
            }
            out.request(&Request::CorpseAutoConsent { audience, enabled })?;
            sent[audience.index()] = Some(enabled);
            return Ok(out
                .log
                .send(ClientEvent::World(WorldEvent::CorpseAnswer(Admitted {
                    session_id,
                    event: CorpseAnswer::AutoConsentSent { audience, enabled },
                })))?);
        }
        if let Some(reason) = self.missing(&stamped.command) {
            return Err(Refused::because(reason).into());
        }
        let summons = matches!(stamped.command, CorpseCommand::Summon { .. });
        if let (true, Some(pace), Some(last)) = (summons, self.summon_pace, self.last_summon) {
            if out.now.saturating_duration_since(last) < pace {
                return Ok(out.log.diagnostic(format!(
                    "Corpse summon withheld: the last went under {} ms ago",
                    pace.as_millis()
                ))?);
            }
        }
        if send(command, world, self.official, out)? && summons {
            self.last_summon = Some(out.now);
        }
        Ok(())
    }
}

/// Sends the command's request; true when sent, and false for a command
/// that is not a corpse's.
fn send(
    command: &ClientCommand,
    world: &World,
    official: bool,
    out: &mut Out<'_, '_>,
) -> Result<bool, NotDone> {
    let ClientCommand::Corpse(stamped) = command else {
        return Ok(false);
    };
    let request = request(&stamped.command, world, official)?;
    // A name the packet cannot carry is refused as the feature's own
    // reasons are.
    let packet = out.encode(&request)?;
    out.send(&packet)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::super::feature::testing;
    use super::*;
    use eq_network_game::corpses;
    use eq_network_game::server_rules::Server;
    use eq_network_game::stamp::Stamp;
    use eq_network_game::world::WorldEvent;

    #[test]
    fn corpse_auto_consent_sends_each_scope_and_never_acknowledges_it() {
        use corpses::ConsentAudience::{Group, Guild, Raid};
        let mut world = World::new(5);
        world.player.admit(testing::player(7));
        *world.own_spawn = Some(7);
        let mut corpse = Corpses::new(Server::EqEmu.rules());
        for (audience, kind) in [(Group, 40), (Raid, 41), (Guild, 42)] {
            for enabled in [true, false] {
                let command = ClientCommand::Corpse(
                    Stamp::now(5).on(CorpseCommand::SetAutoConsent { audience, enabled }),
                );
                let outcome = testing::run(|out| corpse.handle(&command, &mut world, out));
                outcome.result.unwrap();
                assert_eq!(outcome.sent[0].opcode, 0x7c32);
                assert_eq!(
                    outcome.sent[0].body,
                    [7, 0, kind, 0, u8::from(enabled), 0, 0, 0]
                );
                let repeated = testing::run(|out| corpse.handle(&command, &mut world, out));
                repeated.result.unwrap();
                assert_eq!(repeated.sent, []);
                assert!(matches!(&outcome.events[..],
                    [ClientEvent::World(WorldEvent::CorpseAnswer(Admitted { session_id: 5, event: CorpseAnswer::AutoConsentSent { audience: scope, enabled: on } }))] if *scope == audience && *on == enabled
                ));
            }
        }
        let stale = ClientCommand::Corpse(Stamp::now(4).on(CorpseCommand::SetAutoConsent {
            audience: Group,
            enabled: true,
        }));
        let outcome = testing::run(|out| corpse.handle(&stale, &mut world, out));
        assert_eq!(outcome.sent, []);
        assert_eq!(
            refusals(&outcome.events),
            ["Auto consent is unavailable on this zone visit"]
        );
        assert!(!Corpses::new(Server::Takp.rules()).owns(&stale));
    }

    fn refusals(events: &[super::super::ClientEvent]) -> Vec<String> {
        events
            .iter()
            .filter_map(|event| match event {
                super::super::ClientEvent::World(WorldEvent::CorpseAnswer(Admitted {
                    event: CorpseAnswer::Refused { reason, .. },
                    ..
                })) => Some(reason.clone()),
                _ => None,
            })
            .collect()
    }

    fn official(events: &[super::super::ClientEvent]) -> Vec<Option<u32>> {
        events
            .iter()
            .filter_map(|event| match event {
                super::super::ClientEvent::World(WorldEvent::CorpseAnswer(Admitted {
                    event: CorpseAnswer::Refused { string_id, .. },
                    ..
                })) => Some(*string_id),
                _ => None,
            })
            .collect()
    }

    /// Player 7, "Tester", with their corpse (4) and an NPC's (5) nearby.
    fn world() -> World {
        let mut world = World::new(5);
        *world.own_spawn = Some(7);
        let mut player = testing::player(7);
        player.name = "Tester".into();
        world.player.admit(player);
        let mut corpse = testing::spawn(4, SpawnKind::PlayerCorpse);
        corpse.name = "Tester's corpse4".into();
        world.spawns.insert(corpse);
        world.spawns.insert(testing::spawn(5, SpawnKind::NpcCorpse));
        world
    }

    #[test]
    fn consents_name_another_player() {
        let mut world = world();
        let consent = |name: &str, given| {
            ClientCommand::Corpse(Stamp::now(5).on(CorpseCommand::Consent {
                name: name.into(),
                given,
            }))
        };
        let outcome = testing::run(|out| {
            Corpses::new(Server::EqEmu.rules()).handle(&consent("Helper", true), &mut world, out)
        });
        outcome.result.unwrap();
        assert_eq!(outcome.sent, [corpses::consent("Helper", true).unwrap()]);
        let outcome = testing::run(|out| {
            Corpses::new(Server::EqEmu.rules()).handle(&consent("Helper", false), &mut world, out)
        });
        assert_eq!(outcome.sent, [corpses::consent("Helper", false).unwrap()]);
        for (name, reason, string_id) in [
            ("  ", "That is not a name you can consent", INVALID_NAME),
            ("tester", "You do not need to consent yourself", YOURSELF),
        ] {
            let outcome = testing::run(|out| {
                Corpses::new(Server::EqEmu.rules()).handle(&consent(name, true), &mut world, out)
            });
            outcome.result.unwrap();
            assert!(outcome.sent.is_empty(), "sent {:?}", outcome.sent);
            assert_eq!(refusals(&outcome.events), [reason]);
            assert_eq!(official(&outcome.events), [Some(string_id)]);
        }
    }

    #[test]
    fn eqmac_corpses_use_the_mac_packets_and_refuse_what_the_server_lacks() {
        let wire = &super::super::wire::EqMac;
        let mut world = world();
        let run = |feature: &mut Corpses, command: &ClientCommand, world: &mut World| {
            let outcome = testing::run_on(wire, |out| feature.handle(command, world, out));
            assert!(outcome.result.is_ok());
            outcome
        };
        let consent = |name: &str, given| {
            ClientCommand::Corpse(Stamp::now(5).on(CorpseCommand::Consent {
                name: name.into(),
                given,
            }))
        };
        let mut takp = Corpses::new(Server::Takp.rules());
        assert_eq!(
            run(&mut takp, &consent("Helper", true), &mut world).sent,
            [corpses::eqmac_consent("Helper").unwrap()]
        );
        // A consent toggles there, so a deny would grant one: refused.
        let denied = run(&mut takp, &consent("Helper", false), &mut world);
        assert_eq!(denied.sent, []);
        assert_eq!(refusals(&denied.events).len(), 1);
        // Local refusals cite no Titanium string numbers there.
        let own = run(&mut takp, &consent("tester", true), &mut world);
        assert_eq!(own.sent, []);
        assert_eq!(official(&own.events), [None]);
        let drag = ClientCommand::Corpse(Stamp::now(5).on(CorpseCommand::Drag { spawn_id: 4 }));
        assert_eq!(
            run(&mut takp, &drag, &mut world).sent,
            [corpses::eqmac_drag("Tester's corpse4", "Tester").unwrap()]
        );
        let drop =
            |spawn_id| ClientCommand::Corpse(Stamp::now(5).on(CorpseCommand::Drop { spawn_id }));
        assert_eq!(run(&mut takp, &drop(None), &mut world).sent, []);
        let mut quarm = Corpses::new(Server::Quarm.rules());
        assert_eq!(
            run(&mut quarm, &drop(Some(4)), &mut world).sent,
            [corpses::quarm_drop(Some("Tester's corpse4"), "Tester").unwrap()]
        );
        assert_eq!(
            run(&mut quarm, &drop(None), &mut world).sent,
            [corpses::quarm_drop(None, "Tester").unwrap()]
        );
    }

    #[test]
    fn an_eqmac_corpse_summon_names_only_a_player_corpse_at_most_every_250_ms() {
        let wire = &super::super::wire::EqMac;
        let mut world = world();
        let mut feature = Corpses::new(Server::Takp.rules());
        let summon =
            |spawn_id| ClientCommand::Corpse(Stamp::now(5).on(CorpseCommand::Summon { spawn_id }));
        let mut run = |command: &ClientCommand, world: &mut World| {
            let outcome = testing::run_on(wire, |out| feature.handle(command, world, out));
            assert!(outcome.result.is_ok());
            outcome
        };
        // Never an NPC's corpse or a spawn not here, which would name
        // something other than a player's corpse; those refusals start no
        // wait.
        for spawn_id in [5, 6] {
            let refused = run(&summon(spawn_id), &mut world);
            assert_eq!(refused.sent, []);
            assert_eq!(refusals(&refused.events).len(), 1);
        }
        assert_eq!(
            run(&summon(4), &mut world).sent,
            [corpses::eqmac_summon("Tester's corpse4", "Tester").unwrap()]
        );
        // Sooner than 250 ms: withheld without a refusal.
        let held = run(&summon(4), &mut world);
        assert_eq!(held.sent, []);
        assert_eq!(refusals(&held.events), Vec::<String>::new());
        drop(run);
        feature.last_summon = Instant::now().checked_sub(Duration::from_millis(250));
        let outcome = testing::run_on(wire, |out| feature.handle(&summon(4), &mut world, out));
        assert_eq!(outcome.sent.len(), 1);
    }

    #[test]
    fn summons_and_drags_name_a_player_corpse() {
        let mut world = world();
        world.spawns.insert(testing::spawn(8, SpawnKind::Npc));
        let summon = ClientCommand::Corpse(Stamp::now(5).on(CorpseCommand::Summon { spawn_id: 4 }));
        let outcome = testing::run(|out| {
            Corpses::new(Server::EqEmu.rules()).handle(&summon, &mut world, out)
        });
        outcome.result.unwrap();
        assert_eq!(
            outcome.sent,
            [corpses::summon("Tester's corpse4", "Tester").unwrap()]
        );
        let drag =
            |spawn_id| ClientCommand::Corpse(Stamp::now(5).on(CorpseCommand::Drag { spawn_id }));
        let outcome = testing::run(|out| {
            Corpses::new(Server::EqEmu.rules()).handle(&drag(4), &mut world, out)
        });
        assert_eq!(
            outcome.sent,
            [corpses::drag("Tester's corpse4", "Tester").unwrap()]
        );
        for (spawn_id, reason) in [
            (8, "That is not a player's corpse"),
            (6, "That corpse is not here"),
        ] {
            let outcome = testing::run(|out| {
                Corpses::new(Server::EqEmu.rules()).handle(&drag(spawn_id), &mut world, out)
            });
            outcome.result.unwrap();
            assert!(outcome.sent.is_empty(), "sent {:?}", outcome.sent);
            assert_eq!(refusals(&outcome.events), [reason]);
        }
        let drop =
            |spawn_id| ClientCommand::Corpse(Stamp::now(5).on(CorpseCommand::Drop { spawn_id }));
        let outcome = testing::run(|out| {
            Corpses::new(Server::EqEmu.rules()).handle(&drop(Some(4)), &mut world, out)
        });
        assert_eq!(
            outcome.sent,
            [corpses::release(Some("Tester's corpse4")).unwrap()]
        );
        let outcome = testing::run(|out| {
            Corpses::new(Server::EqEmu.rules()).handle(&drop(None), &mut world, out)
        });
        assert_eq!(outcome.sent, [corpses::release(None).unwrap()]);
    }

    #[test]
    fn titanium_corpse_requests_do_not_require_the_player_corpse_kind() {
        let mut world = world();
        let mut corpse = testing::spawn(4, SpawnKind::NpcCorpse);
        corpse.name = "Tester's corpse4".into();
        world.spawns.insert(corpse);
        for command in [
            ClientCommand::Corpse(Stamp::now(5).on(CorpseCommand::Summon { spawn_id: 4 })),
            ClientCommand::Corpse(Stamp::now(5).on(CorpseCommand::Drag { spawn_id: 4 })),
        ] {
            let outcome = testing::run(|out| {
                Corpses::new(Server::EqEmu.rules()).handle(&command, &mut world, out)
            });
            outcome.result.unwrap();
            assert_eq!(refusals(&outcome.events), [] as [String; 0]);
            assert_eq!(outcome.sent.len(), 1);
            let expected = if matches!(
                command,
                ClientCommand::Corpse(Stamped {
                    command: CorpseCommand::Summon { .. },
                    ..
                })
            ) {
                corpses::summon("Tester's corpse4", "Tester").unwrap()
            } else {
                corpses::drag("Tester's corpse4", "Tester").unwrap()
            };
            assert_eq!(outcome.sent, [expected]);
        }
    }
}
