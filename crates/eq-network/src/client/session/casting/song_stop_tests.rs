use super::super::feature::{testing, Sink};
use super::*;
use eq_network_game::command::EncodedCommand;
use eq_network_game::{spells::CastAnswer, stamp::Admitted};
use eq_network_game::{spells::CastCommand, stamp::Stamp};
use eq_network_transport::PingTimes;

/// A connection whose round trips are these.
struct Measured<'a>(&'a mut dyn Sink, Option<PingTimes>);

impl Sink for Measured<'_> {
    fn send(&mut self, packet: &EncodedCommand) -> Result<()> {
        self.0.send(packet)
    }
    fn send_unreliable(&mut self, packet: &EncodedCommand) -> Result<()> {
        self.0.send_unreliable(packet)
    }
    fn last_received_seconds(&self) -> u64 {
        self.0.last_received_seconds()
    }
    fn ping_times(&self) -> Option<PingTimes> {
        self.1
    }
}

struct Bard {
    last_press: u64,
    ping: Option<PingTimes>,
    now: Instant,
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
            ping: None,
            now: Instant::now(),
            casting: Casting::with_song_stop(),
            world,
        }
    }

    fn command(&mut self, command: &ClientCommand) -> testing::Outcome<Result<()>> {
        testing::run(|out| {
            self.casting.handle(
                command,
                &mut self.world,
                &mut Out {
                    now: self.now,
                    sink: &mut Measured(&mut *out.sink, self.ping),
                    log: &mut *out.log,
                    wire: out.wire,
                    sender: out.sender,
                },
            )
        })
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

    /// Stops the song and checks that this alone lets go of the cast held,
    /// its press settled if the server had not answered it.
    fn stop(&mut self) {
        let answer = |event| {
            ClientEvent::World(WorldEvent::CastAnswer(Admitted {
                session_id: 5,
                event,
            }))
        };
        let mut expected = vec![answer(CastAnswer::SongStopUnconfirmed {
            spell_id: self.casting.guard.held_spell(),
        })];
        if self.casting.guard.pending().is_some() {
            expected.push(answer(CastAnswer::ProducerSettled {
                producer: CastProducerKey::Gem {
                    request_id: self.last_press,
                },
                outcome: CastProducerOutcome::Unconfirmed,
            }));
        }
        let output = self.command(&self.stop_command());
        output.result.unwrap();
        assert_eq!(output.sent, [eq_network_game::spells::titanium_stop_song()]);
        assert_eq!(output.sent[0].opcode, 0x4839);
        assert_eq!(output.sent[0].body, [] as [u8; 0]);
        assert_eq!(format!("{:?}", output.events), format!("{expected:?}"));
        assert!(!self.casting.guard.active());
        assert!(self.wait(0).is_empty());
    }

    /// Lets this many milliseconds pass, and the session hear what that makes
    /// happen.
    fn wait(&mut self, ms: u64) -> Vec<ClientEvent> {
        self.now += Duration::from_millis(ms);
        let output = testing::run(|out| self.casting.tick(self.now, &mut self.world, out));
        output.result.unwrap();
        assert_eq!(output.sent, []);
        let mut events = output.events;
        let spells = |news: &Message| matches!(news, Message::Event(WorldEvent::Spell(_)));
        for news in self.world.take_news().into_iter().filter(spells) {
            let (heard, more) = self.hear(news);
            assert!(!matches!(heard, Message::Dropped(_)), "{heard:?}");
            events.push(ClientEvent::Diagnostic(format!("{heard:?}")));
            events.extend(more);
        }
        events
    }

    /// Hears an answer that every reader must take as it came.
    fn hears(&mut self, message: Message) {
        let (heard, _) = self.hear(message);
        assert!(!matches!(heard, Message::Dropped(_)), "{heard:?}");
    }

    /// Hears an answer to a stopped cast, which changes nothing.
    fn ignores(&mut self, message: Message) {
        let before = (
            self.casting.guard.held_spell(),
            self.casting.guard.pending(),
            self.casting.song,
        );
        let (heard, events) = self.hear(message);
        assert!(matches!(heard, Message::Dropped(_)), "{heard:?}");
        assert!(events.is_empty(), "{events:?}");
        assert_eq!(
            before,
            (
                self.casting.guard.held_spell(),
                self.casting.guard.pending(),
                self.casting.song,
            )
        );
    }

    /// The new cast begins, ends and leaves its own song playing.
    fn plays_through(&mut self, gem: u8, spell: u16) {
        self.hears(began(7, spell));
        assert_eq!(self.casting.guard.pending(), None);
        assert_eq!(self.casting.guard.held_spell(), Some(u32::from(spell)));
        self.hears(refreshed(u32::from(gem), u32::from(spell)));
        assert!(!self.casting.guard.active());
        assert_eq!(
            self.casting.song.map(|song| song.spell),
            Some(u32::from(spell))
        );
    }

    fn hear(&mut self, mut message: Message) -> (Message, Vec<ClientEvent>) {
        self.casting.explain(&mut message, &self.world, self.now);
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

fn interrupted() -> Message {
    Message::Event(WorldEvent::Spell(SpellUpdate::Interrupted {
        caster_id: 7,
        message_id: 1,
        caster_name: None,
    }))
}

fn died() -> Message {
    Message::Event(WorldEvent::Death(eq_network_game::zoning::Death {
        spawn_id: 7,
        killer_id: 9,
        corpse_id: 7,
        bind_zone_id: 2,
        killing_blow: None,
        corpse_name: None,
    }))
}

/// How a server can answer a song stop, all before its answer to the next
/// cast. `EQEmu` says nothing; `EQEmu`'s interrupt of a cast that is no song
/// and the older servers' stop name the spell, and P99's answer is unread.
fn stop_answers(spell: u32) -> [Vec<Message>; 6] {
    [
        vec![],
        vec![mana_ended(spell)],
        vec![interrupted()],
        vec![interrupted(), mana_ended(spell)],
        vec![mana_ended(u32::MAX)],
        // The song's cast ended just before the stop came.
        vec![refreshed(0, spell), mana_ended(spell)],
    ]
}

#[test]
fn a_stop_lets_go_of_the_cast_at_once_and_only_once() {
    for begun in [false, true] {
        let mut bard = Bard::new();
        bard.cast(0, 202);
        if begun {
            bard.hears(began(7, 202));
        }
        bard.stop();
        nothing_sent(&mut bard, "No song is playing");
        assert!(bard.wait(5000).is_empty());
        bard.cast(1, 203);
        bard.plays_through(1, 203);
    }
}

#[test]
fn another_song_after_a_stop_takes_no_answer_to_the_stopped_one() {
    // The stop is sent before the start is heard, after it, or while the
    // song plays on with no cast held.
    for (begun, ended) in [(false, false), (true, false), (true, true)] {
        for answers in stop_answers(202) {
            let mut bard = Bard::new();
            bard.cast(0, 202);
            if begun {
                bard.hears(began(7, 202));
            }
            if ended {
                bard.hears(refreshed(0, 202));
            }
            bard.stop();
            bard.cast(1, 203);
            if !begun {
                bard.ignores(began(7, 202));
            }
            for answer in answers {
                // The stopped song's own gem still hears of its refresh.
                if matches!(
                    answer,
                    Message::Event(WorldEvent::Spell(SpellUpdate::BarRefresh { .. }))
                ) {
                    bard.hears(answer);
                } else {
                    bard.ignores(answer);
                }
                assert_eq!(bard.casting.guard.pending(), Some(203));
            }
            bard.plays_through(1, 203);
        }
    }
}

#[test]
fn the_same_song_after_a_stop_takes_no_answer_to_the_stopped_one() {
    for (begun, ended) in [(false, false), (true, false), (true, true)] {
        for answers in stop_answers(202) {
            let mut bard = Bard::new();
            bard.cast(0, 202);
            if begun {
                bard.hears(began(7, 202));
            }
            if ended {
                bard.hears(refreshed(0, 202));
            }
            bard.stop();
            bard.cast(0, 202);
            if !begun {
                bard.ignores(began(7, 202));
            }
            for answer in answers {
                bard.ignores(answer);
                assert_eq!(bard.casting.guard.pending(), Some(202));
            }
            bard.plays_through(0, 202);
        }
    }
}

#[test]
fn a_stopped_cast_the_server_refused_owes_no_start() {
    // The first press missed its note, so the only start is the second's.
    for next in [(0, 202), (1, 203)] {
        let mut bard = Bard::new();
        bard.cast(0, 202);
        bard.stop();
        bard.cast(next.0, next.1);
        bard.ignores(mana_ended(202));
        bard.plays_through(next.0, u16::try_from(next.1).unwrap());
    }
}

#[test]
fn a_refusal_of_the_next_cast_lets_go_of_it() {
    // Another spell's refusal names it, with an interrupt before it or not.
    for unnamed_first in [false, true] {
        let mut bard = Bard::new();
        bard.cast(0, 202);
        bard.hears(began(7, 202));
        bard.stop();
        bard.cast(1, 203);
        if unnamed_first {
            bard.ignores(interrupted());
        }
        bard.hears(mana_ended(203));
        assert!(!bard.casting.guard.active());
        nothing_sent(&mut bard, "No song is playing");
    }
}

/// The updates among what a wait made happen, as the session heard them.
fn heard(events: &[ClientEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::Diagnostic(said) => Some(said.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_missed_note_right_after_a_stop_of_the_same_song_is_heard_as_the_refusal() {
    // The server says nothing of the stop, and its answer to the new press
    // looks like one to the stopped cast. With no other answer in the time the
    // two presses lay apart, it was the new cast's, and everyone hears it.
    for begun in [false, true] {
        for answers in [
            [mana_ended(202)].as_slice(),
            &[interrupted(), mana_ended(202)],
            &[refreshed(0, 202)],
        ] {
            let mut bard = Bard::new();
            bard.cast(0, 202);
            if begun {
                bard.hears(began(7, 202));
            }
            bard.stop();
            bard.wait(100);
            bard.cast(0, 202);
            if !begun {
                bard.ignores(began(7, 202));
            }
            bard.wait(40);
            for answer in answers {
                bard.ignores(again(answer));
            }
            assert!(bard.wait(349).is_empty());
            assert_eq!(bard.casting.guard.pending(), Some(202));
            assert_eq!(
                heard(&bard.wait(1)),
                answers
                    .iter()
                    .map(|answer| format!("{answer:?}"))
                    .collect::<Vec<_>>()
            );
            assert!(!bard.casting.guard.active());
            assert!(bard.casting.guard.unconfirmed.is_none());
            assert!(bard.wait(5000).is_empty());
            // The same song goes again, and its answers are its own.
            bard.cast(0, 202);
            bard.plays_through(0, 202);
        }
    }
}

/// The same news once more.
fn again(message: &Message) -> Message {
    let Message::Event(WorldEvent::Spell(update)) = message else {
        panic!("not a spell update: {message:?}");
    };
    Message::Event(WorldEvent::Spell(update.clone()))
}

#[test]
fn a_missed_note_ends_the_song_that_missed_it() {
    let mut bard = Bard::new();
    bard.cast(0, 202);
    bard.hears(began(7, 202));
    bard.stop();
    bard.cast(0, 202);
    bard.ignores(mana_ended(202));
    assert!(bard.casting.song.is_some());
    bard.wait(250);
    assert_eq!(bard.casting.song, None);
    nothing_sent(&mut bard, "No song is playing");
}

#[test]
fn a_start_in_time_leaves_the_answer_before_it_to_the_stopped_cast() {
    let mut bard = Bard::new();
    bard.cast(0, 202);
    bard.hears(began(7, 202));
    bard.stop();
    bard.wait(100);
    bard.cast(0, 202);
    bard.ignores(interrupted());
    bard.ignores(mana_ended(202));
    assert!(bard.wait(349).is_empty());
    bard.hears(began(7, 202));
    assert!(bard.wait(1000).is_empty());
    assert_eq!(bard.casting.guard.held_spell(), Some(202));
    bard.hears(refreshed(0, 202));
    assert_eq!(bard.casting.song.map(|song| song.spell), Some(202));
}

#[test]
fn an_answer_is_shared_for_a_second_at_most() {
    // The first cast's start is owed, so its request is three seconds older.
    let mut bard = Bard::new();
    bard.cast(0, 202);
    bard.wait(3000);
    bard.stop();
    bard.cast(0, 202);
    bard.ignores(mana_ended(202));
    assert!(bard.wait(999).is_empty());
    assert_eq!(heard(&bard.wait(1)), [format!("{:?}", mana_ended(202))]);
}

#[test]
fn a_new_casts_start_is_waited_for_a_round_trip_after_its_press() {
    // The song ends by itself just before the stop reaches the server, so its
    // end comes long before the new cast's start can.
    let ping = |last, reliable_average| PingTimes {
        last,
        reliable_average,
        ..PingTimes::default()
    };
    for (measured, until) in [
        (None, 300),
        (Some(ping(400, 30)), 650),
        // Before the connection's first statistics.
        (Some(ping(0, 400)), 650),
        // A second after the answer is the most here too.
        (Some(ping(5000, 30)), 1050),
    ] {
        for starts in [false, true] {
            let mut bard = Bard::new();
            bard.ping = measured;
            bard.cast(0, 202);
            bard.hears(began(7, 202));
            bard.stop();
            bard.cast(0, 202);
            bard.wait(50);
            bard.ignores(mana_ended(202));
            assert!(bard.wait(until - 51).is_empty());
            assert_eq!(bard.casting.guard.pending(), Some(202));
            if starts {
                bard.plays_through(0, 202);
            } else {
                assert_eq!(heard(&bard.wait(1)), [format!("{:?}", mana_ended(202))]);
            }
        }
    }
}

#[test]
fn an_end_that_names_the_stopped_song_settles_the_interrupt_before_it() {
    let mut bard = Bard::new();
    bard.cast(0, 202);
    bard.hears(began(7, 202));
    bard.stop();
    bard.cast(1, 203);
    bard.ignores(interrupted());
    bard.ignores(mana_ended(202));
    assert!(bard.wait(4999).is_empty());
    assert_eq!(bard.casting.guard.pending(), Some(203));
    bard.plays_through(1, 203);

    // An interrupt alone is the new cast's, once no other answer comes.
    bard.stop();
    bard.cast(0, 202);
    bard.ignores(interrupted());
    assert_eq!(heard(&bard.wait(250)), [format!("{:?}", interrupted())]);
    assert!(!bard.casting.guard.active());
}

#[test]
fn a_cast_sent_a_second_after_the_stop_takes_its_answers_at_once() {
    for answer in [mana_ended(202), interrupted(), refreshed(0, 202)] {
        let mut bard = Bard::new();
        bard.cast(0, 202);
        bard.hears(began(7, 202));
        bard.stop();
        bard.wait(1000);
        bard.cast(0, 202);
        bard.hears(answer);
        assert!(!bard.casting.guard.active());
    }
}

#[test]
fn stopping_and_singing_the_same_song_over_and_over_never_blocks_it() {
    // Each time the first press misses its note and the second one starts.
    let mut bard = Bard::new();
    bard.cast(0, 202);
    bard.hears(began(7, 202));
    for _ in 0..12 {
        bard.stop();
        bard.cast(0, 202);
        bard.ignores(mana_ended(202));
        bard.wait(250);
        assert!(!bard.casting.guard.active());
        bard.cast(0, 202);
        bard.wait(250);
        bard.hears(began(7, 202));
    }
    bard.hears(refreshed(0, 202));
    assert!(!bard.casting.guard.active());
}

#[test]
fn without_a_stopped_cast_an_answer_is_taken_as_before() {
    let mut bard = Bard::new();
    bard.cast(1, 203);
    bard.hears(interrupted());
    assert!(!bard.casting.guard.active());
    bard.cast(1, 203);
    bard.hears(mana_ended(203));
    assert!(!bard.casting.guard.active());
    // Nor once the new cast has begun: the server is past the stop.
    bard.cast(0, 202);
    bard.stop();
    bard.cast(1, 203);
    bard.ignores(began(7, 202));
    bard.hears(began(7, 203));
    bard.hears(interrupted());
    assert!(!bard.casting.guard.active());
}

#[test]
fn a_stopped_songs_answers_change_nothing_after_the_next_start_either() {
    // The server answers in order, so these come only if one ever doesn't.
    let mut bard = Bard::new();
    bard.cast(0, 202);
    bard.stop();
    bard.cast(1, 203);
    bard.hears(began(7, 203));
    bard.ignores(began(7, 202));
    bard.ignores(mana_ended(202));
    assert!(bard.casting.guard.answers(203));
    bard.hears(refreshed(1, 203));
    // Sung again, the first song's answers are its own.
    bard.stop();
    bard.cast(0, 202);
    bard.plays_through(0, 202);
    bard.hears(mana_ended(202));
    assert_eq!(bard.casting.song, None);
}

#[test]
fn every_stopped_cast_keeps_its_own_answers() {
    // Pressed and stopped twice before the server's first answer.
    for (second, third) in [
        ((0, 202), (0, 202)),
        ((1, 203), (0, 202)),
        ((0, 202), (1, 203)),
    ] {
        for named in [false, true] {
            let mut bard = Bard::new();
            bard.cast(0, 202);
            bard.stop();
            bard.cast(second.0, second.1);
            bard.stop();
            bard.cast(third.0, third.1);
            for stopped in [202, second.1] {
                bard.ignores(began(7, u16::try_from(stopped).unwrap()));
                if named {
                    bard.ignores(mana_ended(stopped));
                }
            }
            bard.plays_through(third.0, u16::try_from(third.1).unwrap());
        }
    }
}

#[test]
fn an_item_used_after_a_stop_takes_no_answer_to_the_song() {
    use eq_network_game::inventory::{ClickEffect, ClickKind, Inventory, InventoryUpdate};
    for begun in [false, true] {
        // The item casts another spell, or the song itself.
        for spell in [999, 202] {
            for answers in stop_answers(202) {
                let mut bard = Bard::new();
                let slot = InventorySlot(22);
                let mut item = testing::item(slot.0);
                item.activation.effect = Some(ClickEffect {
                    spell_id: spell,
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
                bard.cast(0, 202);
                if begun {
                    bard.hears(began(7, 202));
                }
                bard.stop();
                let command =
                    ClientCommand::Inventory(Stamp::now(5).on(InventoryCommand::Use(ItemUse {
                        installed_class_spell: None,
                        request_id: 1,
                        revision: bard.world.inventory.revision(),
                        slot,
                        target_id: 7,
                    })));
                assert!(!bard.casting.guard.blocks(&command));
                bard.command(&command).result.unwrap();
                if !begun {
                    bard.ignores(began(7, 202));
                }
                for answer in answers {
                    bard.hear(answer);
                    assert_eq!(bard.casting.guard.pending(), Some(spell));
                }
                bard.hears(began(7, u16::try_from(spell).unwrap()));
                bard.hears(refreshed(u32::from(ITEM_CAST_SLOT), spell));
                assert!(!bard.casting.guard.active());
            }
        }
    }
}

#[test]
fn another_casters_news_is_never_a_stopped_casts() {
    let mut bard = Bard::new();
    bard.cast(0, 202);
    bard.stop();
    bard.cast(0, 202);
    bard.hears(began(8, 202));
    bard.hears(Message::Event(WorldEvent::Spell(
        SpellUpdate::Interrupted {
            caster_id: 8,
            message_id: 1,
            caster_name: None,
        },
    )));
    bard.ignores(began(7, 202));
    bard.plays_through(0, 202);
}

#[test]
fn a_stopped_cast_is_forgotten_in_time_while_the_next_one_waits() {
    let mut bard = Bard::new();
    bard.cast(0, 202);
    bard.hears(began(7, 202));
    bard.stop();
    bard.wait(900);
    bard.cast(0, 202);
    bard.wait(4100);
    assert_eq!(bard.casting.guard.pending(), Some(202));
    bard.hears(mana_ended(202));
    assert!(!bard.casting.guard.active());
}

#[test]
fn a_stopped_cast_is_forgotten_in_time_and_at_death() {
    let mut bard = Bard::new();
    bard.cast(0, 202);
    bard.stop();
    assert!(!bard.casting.guard.stopped.is_empty());
    bard.wait(5000);
    assert!(bard.casting.guard.stopped.is_empty());

    bard.cast(0, 202);
    bard.stop();
    bard.cast(1, 203);
    bard.hear(died());
    assert!(bard.casting.guard.stopped.is_empty());
    assert!(!bard.casting.guard.active());
    assert!(bard.wait(5000).is_empty());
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
    assert!(bard.wait(5000).is_empty());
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
    assert!(bard.wait(5000).is_empty());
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
            asked: true,
            deflected: false,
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
