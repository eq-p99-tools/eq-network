//! How `/who` lists the player: away from the keyboard, anonymous or
//! roleplaying. The player sends an appearance update. `EQEmu`'s
//! `Client::Handle_OP_SpawnAppearance` relays it to other players and can
//! drop repeated updates within 250 ms of each other. Its local display
//! follows the last submitted value. Project 1999 uses the Titanium slash
//! toggle rules and reports submission separately from received appearance.
//!
//! On a client generation whose away update is unread (the `EQMac` client),
//! the session lists anonymity and roleplaying only.
use super::{
    feature::{Feature, Handled, Out, Refused, World},
    ClientCommand, ClientEvent,
};
use anyhow::Result;
use eq_network_game::server_rules::{AnonymityChange, ServerRules};
use eq_network_game::settings::SettingCommand;
use eq_network_game::{listing::ListingAnswer, stamp::Admitted};
use eq_network_game::{listing::ListingCommand, stamp::Stamped};
use eq_network_game::{
    listing::{Anonymity, ListingChange},
    message::Message,
    request::Request,
    world::WorldEvent,
    zoning,
};
use std::time::{Duration, Instant};

/// Time between sends of the same kind. Twice `EQEmu`'s 250 ms receiver
/// interval and an inferred local pacing limit on P99 (6.404).
pub(super) const SETTLING: Duration = Duration::from_millis(500);

/// Away, anonymous and roleplaying, as the player turns them.
pub(super) struct Listing {
    /// Whether the generation's away update is known, so `/afk` is sent.
    away_known: bool,
    /// When a change counts, and so which of the program's own rules hold.
    counts: AnonymityChange,
    /// Whether the player is away, once a change says; until then, as the
    /// admission listed them.
    away: Option<bool>,
    /// How the player hides from `/who`, kept the same way.
    anonymity: Option<Anonymity>,
    /// When the session last sent a change of each kind.
    away_sent: Option<Instant>,
    anonymity_sent: Option<Instant>,
}

impl Listing {
    /// The listing under the server's rules, with or without the away update.
    pub(super) const fn new(rules: &ServerRules, away_known: bool) -> Self {
        Self {
            away_known,
            counts: rules.anonymity_change.value,
            away: None,
            anonymity: None,
            away_sent: None,
            anonymity_sent: None,
        }
    }

    /// Whether what was sent stays apart from what the server reported, with
    /// the Titanium program's own refusals.
    const fn waits_for_report(&self) -> bool {
        match self.counts {
            AnonymityChange::WhenReported => true,
            AnonymityChange::AtOnce => false,
        }
    }
}

/// Whether a change sent then is too recent for the server to take another.
fn settling(sent: Option<Instant>, now: Instant) -> bool {
    sent.is_some_and(|sent| now.saturating_duration_since(sent) < SETTLING)
}

impl Listing {
    /// The change a command asks for, from the listing now; or why not, in
    /// this library's words and the official client's string where it has
    /// one.
    fn change(
        &self,
        command: &ClientCommand,
        world: &World,
        now: Instant,
    ) -> Result<ListingChange, (&'static str, Option<u32>)> {
        let player = world.player.as_ref();
        if self.waits_for_report() && player.is_none_or(|player| player.spawn_id == 0) {
            return Err(("Your listing is not ready yet.", None));
        }
        let listed = player.map(|player| player.listing).unwrap_or_default();
        let anonymity = self.anonymity.unwrap_or(listed.anonymity);
        let wait = ("Wait a moment before changing that again.", None);
        match command {
            ClientCommand::Listing(Stamped {
                command: ListingCommand::ToggleAway,
                ..
            }) => {
                if !self.away_known {
                    return Err(("Not available on this server", None));
                }
                if settling(self.away_sent, now) {
                    return Err(wait);
                }
                Ok(ListingChange::Away(!self.away.unwrap_or(listed.away)))
            }
            ClientCommand::Listing(Stamped {
                command: ListingCommand::ToggleAnonymous | ListingCommand::ToggleRoleplay,
                ..
            }) => {
                if settling(self.anonymity_sent, now) {
                    return Err(wait);
                }
                Ok(ListingChange::Anonymity(
                    if matches!(
                        command,
                        ClientCommand::Listing(Stamped {
                            command: ListingCommand::ToggleAnonymous,
                            ..
                        })
                    ) {
                        // Titanium refuses /anonymous during roleplay with 13235
                        // at 0x472546..0x472573, before the toggle at 0x472578.
                        if self.waits_for_report()
                            && matches!(
                                anonymity,
                                Anonymity::Roleplaying | Anonymity::AnonymousRoleplaying
                            )
                        {
                            return Err((
                                "Turn off roleplay before enabling anonymity.",
                                Some(13235),
                            ));
                        }
                        anonymity.anonymous_toggled()
                    } else if self.waits_for_report() && anonymity == Anonymity::Anonymous {
                        // The Titanium slash command refuses enabling roleplay
                        // from anonymous (0x46a302).
                        return Err(("Turn off anonymity before enabling roleplay.", Some(8873)));
                    } else {
                        anonymity.roleplay_toggled()
                    },
                ))
            }
            _ => Err(("Not a listing command.", None)),
        }
    }

    /// Notes a change to the player's listing.
    fn note(&mut self, change: ListingChange, sent: Option<Instant>) {
        match change {
            ListingChange::Away(away) => {
                self.away = Some(away);
                self.away_sent = sent.or(self.away_sent);
            }
            ListingChange::Anonymity(anonymity) => {
                // P99 submission starts the pacing interval. Only the player's
                // received listing can change the basis for the next toggle.
                if !self.waits_for_report() || sent.is_none() {
                    self.anonymity = Some(anonymity);
                }
                self.anonymity_sent = sent.or(self.anonymity_sent);
            }
            _ => {}
        }
    }
}

impl Feature for Listing {
    #[cfg(test)]
    fn kept_rules(&self) -> Vec<(&'static str, String)> {
        vec![("anonymity_change", format!("{:?}", self.counts))]
    }

    fn capabilities(&self) -> Vec<crate::world::Capability> {
        vec![crate::world::Capability::Listing]
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(command, ClientCommand::Listing(_))
    }

    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        if !self.owns(command) {
            return Ok(());
        }
        let now = out.now;
        let change = match self.change(command, world, now) {
            Ok(change) => change,
            Err((reason, string_id)) => {
                return Err(Refused::because(reason).officially(string_id).into());
            }
        };
        out.request(&match change {
            ListingChange::Away(away) => Request::SetAway(away),
            ListingChange::Anonymity(anonymity) => Request::SetAnonymity(anonymity),
            _ => return Ok(()),
        })?;
        self.note(change, Some(now));
        out.log
            .send(ClientEvent::World(if self.waits_for_report() {
                WorldEvent::ListingAnswer(Admitted {
                    session_id: world.session_id(),
                    event: ListingAnswer::Requested { change },
                })
            } else {
                WorldEvent::ListingAnswer(Admitted {
                    session_id: world.session_id(),
                    event: ListingAnswer::Set { change },
                })
            }))?;
        // The Titanium program's `/roleplay` and `/anonymous` handlers save
        // (0x46a3fa, 0x4726f1; read R49-22g, 6.615). That the save follows
        // the appearance update is inferred.
        let reason = match command {
            ClientCommand::Listing(Stamped {
                command: ListingCommand::ToggleRoleplay,
                ..
            }) => zoning::save_reason::ROLEPLAY,
            ClientCommand::Listing(Stamped {
                command: ListingCommand::ToggleAnonymous,
                ..
            }) => zoning::save_reason::ANONYMOUS,
            _ => return Ok(()),
        };
        Ok(super::saves::event(world, reason, out)?)
    }

    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        _out: &mut Out<'_, '_>,
    ) -> Result<()> {
        // The server's own changes, such as its away timer's.
        if let Message::Event(WorldEvent::Listing { spawn_id, change }) = message {
            if world.own_spawn == Some(*spawn_id) {
                self.note(*change, None);
            }
        }
        Ok(())
    }
}

/// The Titanium client's show-helm option: sent on every change of it, as
/// the program sends it (sitting 8f). Nothing comes back; the server shows
/// the helm, or not, to everyone else.
pub(super) struct Helm;

impl Feature for Helm {
    fn capabilities(&self) -> Vec<crate::world::Capability> {
        vec![crate::world::Capability::ShowingHelm]
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(
            command,
            ClientCommand::Setting(Stamped {
                command: SettingCommand::ShowHelm { .. },
                ..
            })
        )
    }

    fn carry_out(
        &mut self,
        command: &ClientCommand,
        _world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        let ClientCommand::Setting(Stamped {
            command: SettingCommand::ShowHelm { show, .. },
            ..
        }) = *command
        else {
            return Ok(());
        };
        out.request(&Request::ShowHelm(show))
    }
}

/// Saying the player looks for a group, `/lfg` (checklist 6.515). `EQEmu`
/// tells every client but the sender (`Client::Handle_OP_LFGCommand`), so
/// the state is kept here: from the player's spawn record at admission,
/// then each change actually sent, or the server's word for the player's
/// own spawn. A zone session builds its features anew, so each zone starts
/// from its own admission's record.
#[derive(Default)]
pub(super) struct Looking {
    /// Whether the player looks for a group, once a change says.
    looking: Option<bool>,
    /// When the session last sent a change.
    sent: Option<Instant>,
}

impl Feature for Looking {
    fn capabilities(&self) -> Vec<crate::world::Capability> {
        vec![crate::world::Capability::LookingForGroup]
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(
            command,
            ClientCommand::Setting(Stamped {
                command: SettingCommand::LookForGroup { .. },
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
        let ClientCommand::Setting(Stamped {
            command: SettingCommand::LookForGroup { on, .. },
            ..
        }) = *command
        else {
            return Ok(());
        };
        let now = out.now;
        let Some(player) = world.player.as_ref().filter(|player| player.spawn_id != 0) else {
            return Err(Refused::because("Your listing is not ready yet.").into());
        };
        if settling(self.sent, now) {
            return Err(Refused::because("Wait a moment before changing that again.").into());
        }
        let current = self.looking.unwrap_or(player.listing.looking);
        let looking = on.unwrap_or(!current);
        // Asking for the state the player is in still sends, as the server
        // stores the record again, but tells no second change.
        out.request(&Request::SetLooking(looking))?;
        self.looking = Some(looking);
        self.sent = Some(now);
        if looking == current {
            return Ok(());
        }
        Ok(out
            .log
            .send(ClientEvent::World(WorldEvent::ListingAnswer(Admitted {
                session_id: world.session_id(),
                event: ListingAnswer::Set {
                    change: ListingChange::Looking(looking),
                },
            })))?)
    }

    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        _out: &mut Out<'_, '_>,
    ) -> Result<()> {
        // Any word of the player's own flag from the server stands.
        if let Message::Event(WorldEvent::Listing {
            spawn_id,
            change: ListingChange::Looking(looking),
        }) = message
        {
            if world.own_spawn == Some(*spawn_id) {
                self.looking = Some(*looking);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
impl Listing {
    /// Lets the server take another change of each kind.
    pub(super) fn settled_for_tests(&mut self) {
        let before = Instant::now().checked_sub(SETTLING * 2);
        self.away_sent = before;
        self.anonymity_sent = before;
    }
}

#[cfg(test)]
mod tests {
    use super::super::{feature::testing, ClientEvent};
    use super::*;
    use eq_network_game::listing;
    use eq_network_game::server_rules::Server;
    use eq_network_game::stamp::Stamp;

    /// What a command sent or, refused, the official string it named.
    #[derive(Debug, PartialEq)]
    enum Outcome {
        Sent(Vec<eq_network_game::command::EncodedCommand>),
        Refused(Option<u32>),
    }

    fn run(feature: &mut Listing, world: &mut World, command: &ClientCommand) -> Outcome {
        let outcome = testing::run(|out| feature.handle(command, world, out));
        outcome
            .events
            .iter()
            .find_map(|event| match event {
                ClientEvent::World(WorldEvent::ListingAnswer(Admitted {
                    event: ListingAnswer::Refused { string_id, .. },
                    ..
                })) => Some(Outcome::Refused(*string_id)),
                _ => None,
            })
            .unwrap_or(Outcome::Sent(outcome.sent))
    }

    /// Lets the server take another change of each kind.
    fn settle(feature: &mut Listing) {
        feature.settled_for_tests();
    }

    /// What one `/lfg` sent and the changes it told.
    fn look(
        feature: &mut Looking,
        world: &mut World,
        on: Option<bool>,
    ) -> (
        Vec<eq_network_game::command::EncodedCommand>,
        Vec<ListingChange>,
        bool,
    ) {
        let command = ClientCommand::Setting(Stamp::now(5).on(SettingCommand::LookForGroup { on }));
        let outcome = testing::run(|out| feature.handle(&command, world, out));
        outcome.result.unwrap();
        let mut refused = false;
        let told = outcome
            .events
            .iter()
            .filter_map(|event| match event {
                ClientEvent::World(WorldEvent::ListingAnswer(Admitted {
                    event: ListingAnswer::Set { change, .. },
                    ..
                })) => Some(*change),
                ClientEvent::World(WorldEvent::ListingAnswer(Admitted {
                    event: ListingAnswer::Refused { .. },
                    ..
                })) => {
                    refused = true;
                    None
                }
                _ => None,
            })
            .collect();
        (outcome.sent, told, refused)
    }

    /// A world admitted with the player listed as looking for a group, or not.
    fn listed(looking: bool) -> World {
        let mut world = World::new(5);
        let mut player = testing::player(7);
        player.listing.looking = looking;
        world.player.admit(player);
        world
    }

    #[test]
    fn lfg_turns_over_from_the_admitted_record_and_is_paced() {
        let mut feature = Looking::default();
        let mut world = listed(true);
        // Listed as looking at admission: a bare /lfg turns it off.
        let (sent, told, refused) = look(&mut feature, &mut world, None);
        assert!(!refused);
        assert_eq!(sent, [listing::titanium_looking(false)]);
        assert_eq!(told, [ListingChange::Looking(false)]);
        // Too soon for another: refused, nothing sent, the flag kept.
        let (sent, told, refused) = look(&mut feature, &mut world, Some(true));
        assert!(refused);
        assert!(sent.is_empty() && told.is_empty());
        assert_eq!(feature.looking, Some(false));
        feature.sent = Instant::now().checked_sub(SETTLING * 2);
        let (sent, told, _) = look(&mut feature, &mut world, None);
        assert_eq!(sent, [listing::titanium_looking(true)]);
        assert_eq!(told, [ListingChange::Looking(true)]);
    }

    #[test]
    fn lfg_on_when_already_on_sends_again_but_tells_no_change() {
        let mut feature = Looking::default();
        let mut world = listed(true);
        let (sent, told, refused) = look(&mut feature, &mut world, Some(true));
        assert!(!refused);
        assert_eq!(sent, [listing::titanium_looking(true)]);
        assert!(told.is_empty(), "told {told:?}");
        feature.sent = None;
        let (sent, told, _) = look(&mut feature, &mut world, Some(false));
        assert_eq!(sent, [listing::titanium_looking(false)]);
        assert_eq!(told, [ListingChange::Looking(false)]);
    }

    #[test]
    fn lfg_waits_for_the_players_spawn() {
        let mut feature = Looking::default();
        let mut world = World::new(5);
        let (sent, _, refused) = look(&mut feature, &mut world, None);
        assert!(refused);
        assert_eq!(sent, []);
        assert_eq!(feature.looking, None);
    }

    #[test]
    fn the_servers_word_on_our_own_flag_stands_and_anothers_leaves_it() {
        let mut feature = Looking::default();
        let mut world = listed(false);
        *world.own_spawn = Some(7);
        let heard = |feature: &mut Looking, world: &mut World, spawn_id| {
            let message = Message::Event(WorldEvent::Listing {
                spawn_id,
                change: ListingChange::Looking(true),
            });
            testing::run(|out| feature.observe(&message, world, out))
                .result
                .unwrap();
        };
        heard(&mut feature, &mut world, 12);
        assert_eq!(feature.looking, None);
        heard(&mut feature, &mut world, 7);
        assert_eq!(feature.looking, Some(true));
        // A bare /lfg now turns it off.
        let (sent, _, _) = look(&mut feature, &mut world, None);
        assert_eq!(sent, [listing::titanium_looking(false)]);
    }

    #[test]
    fn away_turns_on_and_off_and_waits_for_the_server_between() {
        let mut feature = Listing::new(Server::EqEmu.rules(), true);
        let mut world = World::new(5);
        let away = ClientCommand::Listing(Stamp::now(5).on(ListingCommand::ToggleAway));
        let outcome = testing::run(|out| feature.handle(&away, &mut world, out));
        assert_eq!(outcome.sent, [listing::titanium_away(7, true).unwrap()]);
        assert!(outcome.events.iter().any(|event| matches!(
            event,
            ClientEvent::World(WorldEvent::ListingAnswer(Admitted {
                event: ListingAnswer::Set {
                    change: ListingChange::Away(true),
                    ..
                },
                ..
            }))
        )));
        // Too soon for the server to take another.
        assert_eq!(run(&mut feature, &mut world, &away), Outcome::Refused(None));
        settle(&mut feature);
        assert_eq!(
            run(&mut feature, &mut world, &away),
            Outcome::Sent(vec![listing::titanium_away(7, false).unwrap()])
        );
    }

    #[test]
    fn p99_listing_repeats_the_same_request_until_the_players_own_update() {
        for (command, mode) in [
            (ListingCommand::ToggleAnonymous, Anonymity::Anonymous),
            (ListingCommand::ToggleRoleplay, Anonymity::Roleplaying),
        ] {
            let mut feature = Listing::new(Server::Project1999.rules(), true);
            let mut world = World::new(5);
            world.player.admit(testing::player(7));
            *world.own_spawn = Some(7);
            let toggle = ClientCommand::Listing(Stamp::now(5).on(command));
            let sent = |value| Outcome::Sent(vec![listing::titanium_anonymity(7, value).unwrap()]);
            assert_eq!(run(&mut feature, &mut world, &toggle), sent(mode));
            assert_eq!(
                run(&mut feature, &mut world, &toggle),
                Outcome::Refused(None)
            );
            for spawn_id in [8, 7] {
                let received = Message::Event(WorldEvent::Listing {
                    spawn_id,
                    change: ListingChange::Anonymity(mode),
                });
                testing::run(|out| feature.observe(&received, &mut world, out))
                    .result
                    .unwrap();
                settle(&mut feature);
                let next = if spawn_id == 7 { Anonymity::Open } else { mode };
                assert_eq!(run(&mut feature, &mut world, &toggle), sent(next));
            }
            settle(&mut feature);
            assert_eq!(
                run(&mut feature, &mut world, &toggle),
                sent(Anonymity::Open)
            );
        }
    }

    #[test]
    fn p99_an_unconfirmed_anonymous_request_cannot_veto_roleplay() {
        let mut feature = Listing::new(Server::Project1999.rules(), true);
        let mut world = World::new(5);
        world.player.admit(testing::player(7));
        let anonymous = ClientCommand::Listing(Stamp::now(5).on(ListingCommand::ToggleAnonymous));
        let roleplay = ClientCommand::Listing(Stamp::now(5).on(ListingCommand::ToggleRoleplay));
        assert_eq!(
            run(&mut feature, &mut world, &anonymous),
            Outcome::Sent(vec![
                listing::titanium_anonymity(7, Anonymity::Anonymous).unwrap()
            ])
        );
        settle(&mut feature);
        assert_eq!(
            run(&mut feature, &mut world, &roleplay),
            Outcome::Sent(vec![
                listing::titanium_anonymity(7, Anonymity::Roleplaying).unwrap()
            ])
        );
    }

    #[test]
    fn p99_slash_toggles_follow_the_native_anonymity_transitions() {
        let mut feature = Listing::new(Server::Project1999.rules(), true);
        let mut world = World::new(5);
        world.player.admit(testing::player(7));
        let anonymous = ClientCommand::Listing(Stamp::now(5).on(ListingCommand::ToggleAnonymous));
        let roleplay = ClientCommand::Listing(Stamp::now(5).on(ListingCommand::ToggleRoleplay));
        feature.anonymity = Some(Anonymity::Anonymous);
        assert_eq!(
            run(&mut feature, &mut world, &roleplay),
            Outcome::Refused(Some(8873))
        );
        for mode in [Anonymity::Roleplaying, Anonymity::AnonymousRoleplaying] {
            feature.anonymity = Some(mode);
            assert_eq!(
                run(&mut feature, &mut world, &anonymous),
                Outcome::Refused(Some(13235))
            );
        }
    }

    #[test]
    fn roleplay_flips_its_bit_and_anonymous_sets_or_clears_both() {
        let mut feature = Listing::new(Server::EqEmu.rules(), true);
        let mut world = World::new(5);
        let anonymous = ClientCommand::Listing(Stamp::now(5).on(ListingCommand::ToggleAnonymous));
        let roleplay = ClientCommand::Listing(Stamp::now(5).on(ListingCommand::ToggleRoleplay));
        let sent =
            |anonymity| Outcome::Sent(vec![listing::titanium_anonymity(7, anonymity).unwrap()]);
        // 0 → 1, then /roleplay 1 → 3, 3 → 1.
        assert_eq!(
            run(&mut feature, &mut world, &anonymous),
            sent(Anonymity::Anonymous)
        );
        settle(&mut feature);
        assert_eq!(
            run(&mut feature, &mut world, &roleplay),
            sent(Anonymity::AnonymousRoleplaying)
        );
        settle(&mut feature);
        assert_eq!(
            run(&mut feature, &mut world, &roleplay),
            sent(Anonymity::Anonymous)
        );
        settle(&mut feature);
        // /roleplay 1 → 3, then /anonymous from 3 writes 0.
        assert_eq!(
            run(&mut feature, &mut world, &roleplay),
            sent(Anonymity::AnonymousRoleplaying)
        );
        settle(&mut feature);
        assert_eq!(
            run(&mut feature, &mut world, &anonymous),
            sent(Anonymity::Open)
        );
        settle(&mut feature);
        // 0 → 2, and /anonymous from 2 writes 1.
        assert_eq!(
            run(&mut feature, &mut world, &roleplay),
            sent(Anonymity::Roleplaying)
        );
        settle(&mut feature);
        assert_eq!(
            run(&mut feature, &mut world, &anonymous),
            sent(Anonymity::Anonymous)
        );
        // The server's word on the player counts too.
        settle(&mut feature);
        *world.own_spawn = Some(7);
        testing::run(|out| {
            feature.observe(
                &Message::Event(WorldEvent::Listing {
                    spawn_id: 7,
                    change: ListingChange::Anonymity(Anonymity::Open),
                }),
                &mut world,
                out,
            )
        })
        .result
        .unwrap();
        assert_eq!(
            run(&mut feature, &mut world, &roleplay),
            sent(Anonymity::Roleplaying)
        );
    }

    #[test]
    fn the_helm_option_sends_type_43_on_each_change() {
        let mut world = World::new(5);
        for show in [false, true] {
            let outcome = testing::run(|out| {
                Helm.handle(
                    &ClientCommand::Setting(Stamp::now(5).on(SettingCommand::ShowHelm { show })),
                    &mut world,
                    out,
                )
            });
            assert_eq!(
                outcome.sent,
                [listing::titanium_show_helm(7, show).unwrap()]
            );
            assert_eq!(&outcome.sent[0].body[2..4], &43u16.to_le_bytes());
        }
    }

    #[test]
    fn a_generation_without_the_away_update_refuses_afk_and_lists_the_rest() {
        let mut feature = Listing::new(Server::EqEmu.rules(), false);
        let mut world = World::new(5);
        assert_eq!(
            run(
                &mut feature,
                &mut world,
                &ClientCommand::Listing(Stamp::now(5).on(ListingCommand::ToggleAway))
            ),
            Outcome::Refused(None)
        );
        assert!(matches!(
            run(
                &mut feature,
                &mut world,
                &ClientCommand::Listing(Stamp::now(5).on(ListingCommand::ToggleRoleplay))
            ),
            Outcome::Sent(_)
        ));
    }
}
