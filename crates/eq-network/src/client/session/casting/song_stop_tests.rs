use super::super::feature::{testing, Sink};
use super::*;
use eq_network_game::command::EncodedCommand;
use eq_network_game::{spells::CastAnswer, stamp::Admitted};
use eq_network_game::{spells::CastCommand, stamp::Stamp};

struct Bard {
    last_press: u64,
    casting: Casting,
    world: World,
}

impl Bard {
    fn new() -> Self {
        let mut world = World::new(5);
        *world.own_spawn = Some(7);
        let mut player = testing::player(7);
        player.class = Some(BARD_CLASS);
        player.memorized_spells[0] = Some(202);
        player.memorized_spells[1] = Some(203);
        world.player.admit(player);
        Self {
            last_press: 0,
            casting: Casting::with_song_stop(),
            world,
        }
    }

    fn command(&mut self, command: &ClientCommand) -> testing::Outcome<Result<()>> {
        testing::run(|out| self.casting.handle(command, &mut self.world, out))
    }

    fn cast(&mut self, gem: u8, spell_id: u32) {
        self.last_press += 1;
        let command = ClientCommand::Casting(
            Stamp {
                session_id: self.world.session_id(),
                created: Instant::now(),
            }
            .on(CastCommand::Spell {
                request_id: self.last_press,
                gem,
                spell_id,
                target_id: 7,
            }),
        );
        assert!(!self.casting.guard.blocks(&command));
        let output = self.command(&command);
        output.result.unwrap();
        assert_eq!(output.sent.len(), 1);
    }

    fn stop_command(&self) -> ClientCommand {
        ClientCommand::Casting(
            Stamp {
                session_id: self.world.session_id(),
                created: Instant::now(),
            }
            .on(CastCommand::StopSong),
        )
    }

    fn stop(&mut self) -> Instant {
        let stop = self.stop_command();
        let output = self.command(&stop);
        output.result.unwrap();
        assert_eq!(output.sent.len(), 1);
        assert_eq!(output.sent[0].opcode, 0x4839);
        assert_eq!(output.sent[0].body, [] as [u8; 0]);
        assert!(output.events.is_empty());
        self.casting.guard.stop_deadline.unwrap()
    }

    fn tick(&mut self, now: Instant) -> Vec<ClientEvent> {
        let output = testing::run(|out| self.casting.tick(now, &mut self.world, out));
        output.result.unwrap();
        assert_eq!(output.sent, []);
        output.events
    }

    fn expect_unconfirmed_press(&mut self, deadline: Instant) {
        let answer = |event| {
            WorldEvent::CastAnswer(Admitted {
                session_id: 5,
                event,
            })
        };
        let expected = [
            answer(CastAnswer::SongStopUnconfirmed {
                spell_id: Some(202),
            }),
            answer(CastAnswer::ProducerSettled {
                producer: CastProducerKey::Gem {
                    request_id: self.last_press,
                },
                outcome: CastProducerOutcome::Unconfirmed,
            }),
        ];
        let events = self.tick(deadline);
        assert!(
            matches!(events.as_slice(),
            [ClientEvent::World(stop), ClientEvent::World(receipt)]
            if stop == &expected[0] && receipt == &expected[1]),
            "{events:?}"
        );
        assert!(self.tick(deadline).is_empty());
    }

    fn hear(&mut self, mut message: Message) -> (Message, Vec<ClientEvent>) {
        self.casting
            .explain(&mut message, &self.world, Instant::now());
        let output = testing::run(|out| self.casting.observe(&message, &mut self.world, out));
        output.result.unwrap();
        (message, output.events)
    }
}

fn began(caster_id: u16, spell_id: u16) -> Message {
    Message::Event(WorldEvent::Spell(SpellUpdate::Began {
        caster_id,
        spell_id,
        duration_ms: 3000,
    }))
}

fn mana_ended(spell_id: u32) -> Message {
    Message::Event(WorldEvent::Spell(SpellUpdate::Mana {
        spell_id,
        keep_casting: false,
    }))
}

#[test]
fn a_silent_stop_of_a_begun_song_releases_casting_once_for_a_manual_recast() {
    let mut bard = Bard::new();
    bard.cast(0, 202);
    bard.hear(began(7, 202));
    let deadline = bard.stop();
    let stop = bard.stop_command();
    let duplicate = bard.command(&stop);
    duplicate.result.unwrap();
    assert_eq!(duplicate.sent, []);
    assert_eq!(bard.casting.guard.stop_deadline, Some(deadline));

    let before_deadline = deadline.checked_sub(Duration::from_millis(1)).unwrap();
    assert!(bard.tick(before_deadline).is_empty());
    assert!(bard.casting.guard.active());
    assert!(matches!(
        bard.tick(deadline).as_slice(),
        [ClientEvent::World(WorldEvent::CastAnswer(Admitted {
            session_id: 5,
            event: CastAnswer::SongStopUnconfirmed {
                spell_id: Some(202)
            }
        }))]
    ));
    assert!(bard.tick(deadline).is_empty());
    bard.cast(1, 203);
    bard.hear(began(7, 203));
    bard.hear(Message::Event(WorldEvent::Spell(SpellUpdate::BarRefresh {
        slot: 1,
        spell_id: 203,
        reduction_ms: 0,
    })));
    assert!(!bard.casting.guard.active());
}

#[test]
fn stop_before_begin_preserves_order_and_withholds_an_abandoned_late_start() {
    let mut bard = Bard::new();
    bard.cast(0, 202);
    let deadline = bard.stop();
    bard.hear(began(7, 202));
    assert_eq!(bard.casting.guard.stop_deadline, Some(deadline));
    bard.hear(mana_ended(202));
    assert!(!bard.casting.guard.active());
    assert!(bard.tick(deadline).is_empty());

    bard.cast(0, 202);
    let deadline = bard.stop();
    bard.expect_unconfirmed_press(deadline);
    assert!(matches!(bard.hear(began(8, 202)).0, Message::Event(_)));
    assert!(matches!(bard.hear(began(7, 202)).0, Message::Dropped(_)));
    assert!(!bard.casting.guard.active());
    bard.cast(0, 202);
    assert!(matches!(bard.hear(began(7, 202)).0, Message::Event(_)));
    assert!(bard.casting.guard.active());
}

#[test]
fn a_late_stopped_start_cannot_take_over_a_different_spell_retry() {
    for new_start_first in [false, true] {
        let mut bard = Bard::new();
        bard.cast(0, 202);
        let deadline = bard.stop();
        bard.expect_unconfirmed_press(deadline);
        bard.cast(1, 203);

        if new_start_first {
            assert!(matches!(bard.hear(began(7, 203)).0, Message::Event(_)));
        }
        let (old_start, events) = bard.hear(began(7, 202));
        assert!(matches!(old_start, Message::Dropped(_)));
        assert!(events.is_empty());
        assert_eq!(
            bard.casting.guard.pending(),
            if new_start_first { None } else { Some(203) },
        );
        bard.hear(mana_ended(202));
        assert!(bard.casting.guard.answers(203));
        assert!(!bard.casting.guard.answers(202));

        if !new_start_first {
            assert!(matches!(bard.hear(began(7, 203)).0, Message::Event(_)));
        }
        bard.hear(mana_ended(203));
        assert!(!bard.casting.guard.active());
    }
}

#[test]
fn a_same_spell_retry_accepts_the_next_matching_start() {
    let mut bard = Bard::new();
    bard.cast(0, 202);
    let deadline = bard.stop();
    bard.expect_unconfirmed_press(deadline);

    bard.cast(0, 202);
    assert!(matches!(bard.hear(began(7, 202)).0, Message::Event(_)));
    assert!(bard.casting.guard.active());
    assert_eq!(bard.casting.guard.pending(), None);
}

#[test]
fn a_different_start_discards_the_stopped_hold_before_forwarding_the_start() {
    for old_began in [false, true] {
        let mut bard = Bard::new();
        bard.cast(0, 202);
        if old_began {
            bard.hear(began(7, 202));
        }
        let deadline = bard.stop();

        let (new_start, events) = bard.hear(began(7, 203));
        assert!(matches!(new_start, Message::Event(_)));
        assert!(matches!(
            events.as_slice(),
            [ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                session_id: 5,
                event: CastAnswer::Superseded { spell_id: 202 }
            }))]
        ));
        assert_eq!(bard.casting.guard.pending(), None);
        assert!(bard.tick(deadline).is_empty());
        if !old_began {
            assert!(matches!(bard.hear(began(7, 202)).0, Message::Dropped(_)));
        }

        bard.hear(mana_ended(202));
        assert!(bard.casting.guard.answers(203));
        assert!(!bard.casting.guard.answers(202));
        bard.hear(mana_ended(203));
        assert!(!bard.casting.guard.active());
    }
}

#[test]
fn a_different_own_start_or_death_invalidates_the_old_stop() {
    let mut bard = Bard::new();
    bard.cast(0, 202);
    bard.hear(began(7, 202));
    let deadline = bard.stop();
    bard.hear(began(7, 203));
    assert!(bard.tick(deadline).is_empty());
    let stop = bard.stop_command();
    let refused = bard.command(&stop);
    refused.result.unwrap();
    assert_eq!(refused.sent, []);
    assert!(bard.casting.guard.active());

    let mut bard = Bard::new();
    bard.cast(0, 202);
    let deadline = bard.stop();
    bard.hear(Message::Event(WorldEvent::Death(
        eq_network_game::zoning::Death {
            spawn_id: 7,
            killer_id: 9,
            corpse_id: 7,
            bind_zone_id: 2,
            corpse_name: None,
        },
    )));
    assert!(bard.tick(deadline).is_empty());
    assert!(!bard.casting.guard.active());
    assert_eq!(bard.casting.guard.late_begin, None);
}

#[test]
fn a_refused_or_failed_song_stop_leaves_the_existing_hold() {
    struct Fails;
    impl Sink for Fails {
        fn send(&mut self, _: &EncodedCommand) -> Result<()> {
            anyhow::bail!("synthetic stop transport failure")
        }
        fn send_unreliable(&mut self, packet: &EncodedCommand) -> Result<()> {
            self.send(packet)
        }
        fn last_received_seconds(&self) -> u64 {
            0
        }
    }

    let mut bard = Bard::new();
    bard.cast(0, 202);
    bard.hear(began(7, 202));
    let stop = bard.stop_command();

    bard.casting.song_stop = false;
    let refused = bard.command(&stop);
    refused.result.unwrap();
    assert_eq!(refused.sent, []);
    assert!(matches!(
        refused.events.as_slice(),
        [ClientEvent::Diagnostic(_)]
    ));
    assert!(bard.tick(Instant::now() + SONG_STOP_WAIT).is_empty());
    assert!(bard.casting.guard.active());
    bard.casting.song_stop = true;

    let failed = testing::run(|out| {
        bard.casting.handle(
            &stop,
            &mut bard.world,
            &mut Out {
                now: out.now,
                sink: &mut Fails,
                log: &mut *out.log,
                wire: out.wire,
                sender: out.sender,
            },
        )
    });
    assert!(failed.result.is_err());
    assert!(failed.events.is_empty());
    assert!(bard.tick(Instant::now() + SONG_STOP_WAIT).is_empty());
    assert!(bard.casting.guard.active());
}

fn refreshed(gem: u32, spell_id: u32) -> Message {
    Message::Event(WorldEvent::Spell(SpellUpdate::BarRefresh {
        slot: gem,
        spell_id,
        reduction_ms: 0,
    }))
}

/// Sings a gem's song through its cast, so that it plays on with no cast held.
fn sung(bard: &mut Bard, gem: u8, spell_id: u32) {
    bard.cast(gem, spell_id);
    bard.hear(began(7, u16::try_from(spell_id).unwrap()));
    bard.hear(refreshed(u32::from(gem), spell_id));
    assert!(!bard.casting.guard.active());
}

fn nothing_sent(bard: &mut Bard, reason: &str) {
    let stop = bard.stop_command();
    let output = bard.command(&stop);
    output.result.unwrap();
    assert_eq!(output.sent, []);
    assert!(matches!(
        output.events.as_slice(),
        [ClientEvent::Diagnostic(said)] if said == reason
    ));
}

fn stopped_with_no_cast_held(bard: &mut Bard) {
    let stop = bard.stop_command();
    let output = bard.command(&stop);
    output.result.unwrap();
    assert_eq!(output.sent, [eq_network_game::spells::titanium_stop_song()]);
    assert!(matches!(
        output.events.as_slice(),
        [ClientEvent::World(WorldEvent::CastAnswer(Admitted {
            event: CastAnswer::SongStopUnconfirmed { spell_id: None, .. },
            ..
        }))]
    ));
}

#[test]
fn a_song_from_a_gem_plays_on_after_its_cast_and_stops_once() {
    let mut bard = Bard::new();
    nothing_sent(&mut bard, "No song is playing");
    sung(&mut bard, 0, 202);
    stopped_with_no_cast_held(&mut bard);
    nothing_sent(&mut bard, "No song is playing");
}

#[test]
fn a_twisted_next_song_is_the_one_playing() {
    let mut bard = Bard::new();
    sung(&mut bard, 0, 202);
    sung(&mut bard, 1, 203);
    assert_eq!(
        bard.casting.song,
        Some(Song {
            spell: 203,
            item: false,
            awaiting_start: false,
            installed_class_spell: None,
        })
    );
    stopped_with_no_cast_held(&mut bard);
}

#[test]
fn a_fizzled_next_cast_ends_the_song_as_the_program_does() {
    // The next cast's start takes the song's place, and the server's update
    // for that spell clears it (read R16b), so the old song does not survive.
    let mut bard = Bard::new();
    sung(&mut bard, 0, 202);
    bard.cast(1, 203);
    bard.hear(mana_ended(203));
    assert!(!bard.casting.guard.active());
    nothing_sent(&mut bard, "No song is playing");
}

#[test]
fn the_servers_update_ends_a_song_as_the_program_reads_it() {
    let mut bard = Bard::new();
    // Keep-casting set changes nothing.
    sung(&mut bard, 0, 202);
    bard.hear(Message::Event(WorldEvent::Spell(SpellUpdate::Mana {
        spell_id: 202,
        keep_casting: true,
    })));
    assert!(bard.casting.song.is_some());
    // Spell -1 ends the current song; so does any spell of the class.
    bard.hear(mana_ended(u32::MAX));
    assert_eq!(bard.casting.song, None);
    sung(&mut bard, 0, 202);
    bard.hear(mana_ended(203));
    assert_eq!(bard.casting.song, None);
    // Another class's spell ends a Bard's gem song only when it is the one
    // playing.
    sung(&mut bard, 0, 202);
    bard.hear(mana_ended(999));
    assert!(bard.casting.song.is_some());
}

#[test]
fn an_items_song_not_of_the_class_stops_here_only() {
    use eq_network_game::inventory::{
        ClickEffect, ClickKind, Inventory, InventorySlot, InventoryUpdate, ItemUse,
    };
    let mut bard = Bard::new();
    let slot = InventorySlot(22);
    let mut inventory = Inventory::default();
    let mut items = Vec::new();
    for (slot, cast_time_ms) in [(slot, 1000), (InventorySlot(23), 100)] {
        let mut item = testing::item(slot.0);
        item.activation.effect = Some(ClickEffect {
            spell_id: 999,
            kind: ClickKind::Expendable,
            required_level: 0,
            effect_level: 1,
            cast_time_ms,
            recast_delay_seconds: 0,
            recast_type: 0,
        });
        item.charges = 1;
        items.push(item);
    }
    inventory.apply(InventoryUpdate::Snapshot(items));
    *bard.world.inventory = inventory.into();
    let used = |bard: &mut Bard, slot| {
        let command = ClientCommand::Inventory(Stamp::now(5).on(InventoryCommand::Use(ItemUse {
            installed_class_spell: None,
            request_id: 1,
            revision: bard.world.inventory.revision(),
            slot,
            target_id: 7,
        })));
        let output = bard.command(&command);
        output.result.unwrap();
        bard.hear(refreshed(10, 999));
    };
    // A cast of 100 ms or less is no song (read R16).
    used(&mut bard, InventorySlot(23));
    assert_eq!(bard.casting.song, None);
    used(&mut bard, slot);
    assert_eq!(
        bard.casting.song,
        Some(Song {
            spell: 999,
            item: true,
            awaiting_start: false,
            installed_class_spell: None,
        })
    );
    nothing_sent(
        &mut bard,
        "A song not of the class stops here only; nothing is sent",
    );
    nothing_sent(&mut bard, "No song is playing");
}

#[test]
fn only_a_bard_stops_a_song() {
    let mut bard = Bard::new();
    sung(&mut bard, 0, 202);
    let mut player = testing::player(7);
    player.class = Some(1);
    player.memorized_spells[0] = Some(202);
    bard.world.player.admit(player);
    nothing_sent(&mut bard, "Only Bards can stop a song");
}

fn began_in(caster_id: u16, spell_id: u16, duration_ms: u32) -> Message {
    Message::Event(WorldEvent::Spell(SpellUpdate::Began {
        caster_id,
        spell_id,
        duration_ms,
    }))
}

#[test]
fn a_gem_cast_of_100_ms_or_less_is_no_song_once_its_own_start_says_so() {
    // 0x411f3d keeps a cast as the song only over 100 ms (read R16); the
    // player's own start carries the time (6.442).
    assert_eq!(SONG_CAST_MS, 100);
    for duration_ms in [0, 100] {
        let mut bard = Bard::new();
        bard.cast(0, 202);
        assert!(bard.casting.song.is_some());
        bard.hear(began_in(7, 202, duration_ms));
        assert_eq!(bard.casting.song, None);
        bard.hear(refreshed(0, 202));
        nothing_sent(&mut bard, "No song is playing");
    }
    // Over 100 ms it is the song, and the stop goes out.
    for duration_ms in [101, 3000] {
        let mut bard = Bard::new();
        bard.cast(0, 202);
        bard.hear(began_in(7, 202, duration_ms));
        bard.hear(refreshed(0, 202));
        stopped_with_no_cast_held(&mut bard);
    }
}

#[test]
fn another_casters_start_or_another_spells_keeps_the_song() {
    let mut bard = Bard::new();
    sung(&mut bard, 0, 202);
    bard.hear(began_in(8, 202, 0));
    assert_eq!(
        bard.casting.song,
        Some(Song {
            spell: 202,
            item: false,
            awaiting_start: false,
            installed_class_spell: None,
        })
    );
    stopped_with_no_cast_held(&mut bard);
    // The player's own start of another spell leaves the song to that
    // spell's cast, as the program's start does.
    sung(&mut bard, 0, 202);
    bard.hear(began_in(7, 203, 0));
    assert_eq!(
        bard.casting.song,
        Some(Song {
            spell: 202,
            item: false,
            awaiting_start: false,
            installed_class_spell: None,
        })
    );
}

#[test]
fn a_start_from_an_earlier_zone_visits_spawn_changes_nothing() {
    // The player was spawn 7; on this visit they are 9, and 7 is someone
    // else.
    let mut bard = Bard::new();
    *bard.world.own_spawn = Some(9);
    let mut player = testing::player(9);
    player.class = Some(BARD_CLASS);
    player.memorized_spells[0] = Some(202);
    bard.world.player.admit(player);
    let command = ClientCommand::Casting(
        Stamp {
            session_id: bard.world.session_id(),
            created: Instant::now(),
        }
        .on(CastCommand::Spell {
            request_id: 1,
            gem: 0,
            spell_id: 202,
            target_id: 9,
        }),
    );
    bard.command(&command).result.unwrap();
    bard.hear(began_in(7, 202, 0));
    assert!(bard.casting.song.is_some());
    bard.hear(began_in(9, 202, 0));
    assert_eq!(bard.casting.song, None);
}

#[test]
fn with_no_own_start_a_gem_cast_stays_a_song() {
    // A server that does not echo the start to the caster: as before.
    let mut bard = Bard::new();
    bard.cast(0, 202);
    bard.hear(refreshed(0, 202));
    stopped_with_no_cast_held(&mut bard);
}

#[test]
fn a_singing_bards_movement_is_untouched() {
    // The song state decides only what a stop sends; singing never holds
    // or changes movement.
    use eq_network_game::movement::{HeadingUpdate, MovementMode, MovementRequest, StepCommand};
    let mut bard = Bard::new();
    sung(&mut bard, 0, 202);
    bard.cast(1, 203);
    let step = ClientCommand::Step(
        Stamp {
            session_id: 5,
            created: Instant::now(),
        }
        .on(StepCommand::Move(MovementRequest {
            mode: MovementMode::Forward,
            heading: HeadingUpdate::Rate,
            position: eq_network_game::world::Position::default(),
            support: None,
            vertical_speed: None,
            history: None,
        })),
    );
    assert_eq!(
        super::super::actions::needs(&step),
        &[] as &[super::super::actions::Resource]
    );
    assert!(!bard.casting.guard.blocks(&step));
    let output = bard.command(&step);
    output.result.unwrap();
    assert_eq!(output.sent, []);
    assert!(output.events.is_empty());
}

#[test]
fn an_items_song_is_left_to_its_records_cast_time() {
    use eq_network_game::inventory::{
        ClickEffect, ClickKind, Inventory, InventorySlot, InventoryUpdate, ItemUse,
    };
    let mut bard = Bard::new();
    let slot = InventorySlot(22);
    let mut item = testing::item(slot.0);
    item.activation.effect = Some(ClickEffect {
        spell_id: 202,
        kind: ClickKind::Expendable,
        required_level: 0,
        effect_level: 1,
        cast_time_ms: 1000,
        recast_delay_seconds: 0,
        recast_type: 0,
    });
    item.charges = 1;
    let mut inventory = Inventory::default();
    inventory.apply(InventoryUpdate::Snapshot(vec![item]));
    *bard.world.inventory = inventory.into();
    let command = ClientCommand::Inventory(Stamp::now(5).on(InventoryCommand::Use(ItemUse {
        installed_class_spell: None,
        request_id: 1,
        revision: bard.world.inventory.revision(),
        slot,
        target_id: 7,
    })));
    bard.command(&command).result.unwrap();
    bard.hear(began_in(7, 202, 0));
    assert_eq!(
        bard.casting.song,
        Some(Song {
            spell: 202,
            item: true,
            awaiting_start: false,
            installed_class_spell: None,
        })
    );
}

#[test]
fn only_the_gem_casts_own_start_decides_its_song() {
    // A gem song kept at 3,000 ms, then a later own start of the same
    // spell at 0 ms (an item's click of it, say) leaves the song, and the
    // stop still goes out (reviewer F1).
    let mut bard = Bard::new();
    sung(&mut bard, 0, 202);
    bard.hear(began_in(7, 202, 0));
    bard.hear(refreshed(0, 202));
    assert_eq!(
        bard.casting.song,
        Some(Song {
            spell: 202,
            item: false,
            awaiting_start: false,
            installed_class_spell: None,
        })
    );
    stopped_with_no_cast_held(&mut bard);
}

/// A Bard with one item that sings spell 999, not memorized, cast 1,000 ms,
/// clicked with the host's word on its class.
fn item_song(word: Option<bool>) -> Bard {
    use eq_network_game::inventory::{
        ClickEffect, ClickKind, Inventory, InventorySlot, InventoryUpdate, ItemUse,
    };
    let mut bard = Bard::new();
    let slot = InventorySlot(22);
    let mut item = testing::item(slot.0);
    item.activation.effect = Some(ClickEffect {
        spell_id: 999,
        kind: ClickKind::Expendable,
        required_level: 0,
        effect_level: 1,
        cast_time_ms: 1000,
        recast_delay_seconds: 0,
        recast_type: 0,
    });
    item.charges = 1;
    let mut inventory = Inventory::default();
    inventory.apply(InventoryUpdate::Snapshot(vec![item]));
    *bard.world.inventory = inventory.into();
    let command = ClientCommand::Inventory(Stamp::now(5).on(InventoryCommand::Use(ItemUse {
        installed_class_spell: word,
        request_id: 1,
        revision: bard.world.inventory.revision(),
        slot,
        target_id: 7,
    })));
    bard.command(&command).result.unwrap();
    bard.hear(refreshed(10, 999));
    bard
}

#[test]
fn the_hosts_installed_word_decides_an_item_songs_class() {
    // Some(true): a class spell not memorized still sends the stop, as the
    // program does (0x40db0b, 6.542).
    let mut bard = item_song(Some(true));
    stopped_with_no_cast_held(&mut bard);
    nothing_sent(&mut bard, "No song is playing");
    // Some(false): another class's spell ends here only.
    let mut bard = item_song(Some(false));
    nothing_sent(
        &mut bard,
        "A song not of the class stops here only; nothing is sent",
    );
    // None: the memorized test, as before.
    let mut bard = item_song(None);
    nothing_sent(
        &mut bard,
        "A song not of the class stops here only; nothing is sent",
    );
}

#[test]
fn the_hosts_word_never_starts_a_song_or_sends_a_stop_alone() {
    // A click of 100 ms or less is no song, whatever the host says, and a
    // stop then sends nothing (6.542, B4).
    use eq_network_game::inventory::{
        ClickEffect, ClickKind, Inventory, InventorySlot, InventoryUpdate, ItemUse,
    };
    let mut bard = Bard::new();
    let slot = InventorySlot(23);
    let mut item = testing::item(slot.0);
    item.activation.effect = Some(ClickEffect {
        spell_id: 999,
        kind: ClickKind::Expendable,
        required_level: 0,
        effect_level: 1,
        cast_time_ms: 100,
        recast_delay_seconds: 0,
        recast_type: 0,
    });
    item.charges = 1;
    let mut inventory = Inventory::default();
    inventory.apply(InventoryUpdate::Snapshot(vec![item]));
    *bard.world.inventory = inventory.into();
    let command = ClientCommand::Inventory(Stamp::now(5).on(InventoryCommand::Use(ItemUse {
        installed_class_spell: Some(true),
        request_id: 1,
        revision: bard.world.inventory.revision(),
        slot,
        target_id: 7,
    })));
    bard.command(&command).result.unwrap();
    bard.hear(refreshed(10, 999));
    assert_eq!(bard.casting.song, None);
    nothing_sent(&mut bard, "No song is playing");
}

#[test]
fn under_the_titanium_rules_only_a_class_song_says_the_stop_line() {
    // Another class's song is no song by 0x40db0b, so the program's stop
    // takes its non-song path: no send and no line (read R49-21e).
    let mut bard = item_song(Some(false));
    bard.casting.song_rules = SongRules::Titanium;
    nothing_sent(
        &mut bard,
        "A song not of the class stops here only; nothing is sent",
    );
    // The class's song sends the stop and says 0x318f.
    let mut bard = item_song(Some(true));
    bard.casting.song_rules = SongRules::Titanium;
    let stop = bard.stop_command();
    let output = bard.command(&stop);
    output.result.unwrap();
    assert_eq!(output.sent, [eq_network_game::spells::titanium_stop_song()]);
    assert!(output.events.iter().any(|event| matches!(
        event,
        ClientEvent::World(WorldEvent::CastAnswer(Admitted {
            event: CastAnswer::SongStopped {
                spell_id: 999,
                string_id: 0x318f,
                ..
            },
            ..
        }))
    )));
}
