//! The player's character: what the zone says about them before it admits
//! them, and their level, skills, languages, disciplines and what they wear
//! as these change.
use super::{
    feature::{Feature, Out, World},
    ClientEvent,
};
use anyhow::Result;
use eq_network_game::GameDialect;
use eq_network_game::{
    appearance::{AppearanceChange, SpawnStates, WearChange},
    buffs::Buff,
    message::Message,
    training::TrainingUpdate,
    world::{PlayerState, WorldEvent},
};
use std::collections::BTreeMap;
use std::time::Instant;

/// What lets this module, and no other, write the player's record.
pub(super) struct Owner(());

/// This module's token for [`super::feature::Owned::write`].
const OWNER: Owner = Owner(());

impl super::feature::Owned<PlayerRecord, Owner> {
    /// The player the zone admitted, as the features shaped them; the zone
    /// loop's admission calls this once.
    pub(super) fn admit(&mut self, player: PlayerState) {
        self.write(&OWNER).admit(player);
    }

    /// The player now shows this on one texture slot.
    pub(super) fn wears(&mut self, change: &WearChange) {
        if let Some(player) = self.write(&OWNER).0.as_mut() {
            player.appearance.apply(change);
        }
    }

    /// The player took on (`on`) or left these states by what they did: the
    /// server tells the others and not them (`EQEmu`'s
    /// `Handle_OP_PlayerStateAdd`).
    pub(super) fn stands(&mut self, states: SpawnStates, on: bool) {
        if let Some(player) = self.write(&OWNER).0.as_mut() {
            player.appearance.apply_update(&if on {
                AppearanceChange::StatesAdded(states)
            } else {
                AppearanceChange::StatesRemoved(states)
            });
        }
    }

    /// The player shows their helm to others, or hides it.
    pub(super) fn shows_helm(&mut self, show: bool) {
        if let Some(player) = self.write(&OWNER).0.as_mut() {
            player.appearance.show_helm = show;
        }
    }
}

/// The admitted player as the session knows them. Every feature reads it;
/// the admission writes it whole, a correction moves it, and only this
/// module applies the server's news to it, so a second writer of the news
/// does not compile.
#[derive(Default)]
pub(super) struct PlayerRecord(Option<PlayerState>);

impl std::ops::Deref for PlayerRecord {
    type Target = Option<PlayerState>;

    fn deref(&self) -> &Option<PlayerState> {
        &self.0
    }
}

impl PlayerRecord {
    /// The player the zone admitted, as the features shaped them.
    pub(super) fn admit(&mut self, player: PlayerState) {
        self.0 = Some(player);
    }

    /// The player, for a correction of where they stand.
    pub(super) fn corrected(&mut self) -> Option<&mut PlayerState> {
        self.0.as_mut()
    }
}

/// Whether an update is the server's word on a spawn's states, which the
/// player's record keeps for what the session tells of them.
const fn changes_states(change: &AppearanceChange) -> bool {
    matches!(
        change,
        AppearanceChange::StatesAdded(_) | AppearanceChange::StatesRemoved(_)
    )
}

/// Keeps the admitted player's level, skills, languages, disciplines, gems
/// and appearance current, and holds what arrives about them before the
/// admission until it can be told.
pub(super) struct Character {
    /// The client generation, which says how the server tells a new level.
    program: GameDialect,
    staged: Staged,
}

impl Character {
    pub(super) fn new(program: GameDialect) -> Self {
        Self {
            program,
            staged: Staged::default(),
        }
    }

    const fn eqmac(&self) -> bool {
        match self.program {
            GameDialect::EqMac => true,
            // RoF2's level updates are not read.
            GameDialect::Titanium | GameDialect::Rof2 => false,
        }
    }
}

/// What the zone said about the player before admitting them.
#[derive(Default)]
struct Staged {
    level: Option<u8>,
    /// Preserve ordering until the profile supplies the character level.
    eqmac_news: Vec<WorldEvent>,
    highest_eqmac_update: u8,
    experience: Option<u32>,
    skills: BTreeMap<u32, u32>,
    disciplines: Option<Vec<u32>>,
    /// The player's own wear changes, which arrive before their state exists.
    wear: Vec<WearChange>,
    /// The player's own states, taken on or left before their state exists.
    states: Vec<AppearanceChange>,
    buffs: Option<Vec<Option<Buff>>>,
    /// The primary bind point's zone, from the profile (6.524).
    bound_in: Option<u16>,
    /// `/played`'s fields, the corpse auto-consent flags and the banker
    /// flag, from the profile: news no other feature stages, which the host
    /// would otherwise never hear before the next profile.
    profile_news: Vec<WorldEvent>,
}

impl Staged {
    fn eqmac(&mut self, event: &WorldEvent) {
        match event {
            WorldEvent::Level { current, .. } if *current > self.highest_eqmac_update => {
                self.highest_eqmac_update = *current;
                self.eqmac_news.push(event.clone());
            }
            WorldEvent::Experience(value) => {
                if let Some(WorldEvent::Experience(held)) = self.eqmac_news.last_mut() {
                    *held = *value;
                } else {
                    self.eqmac_news.push(event.clone());
                }
            }
            _ => (),
        }
        // Only increasing byte levels survive, with at most one experience
        // between them: at most 511 entries before the profile arrives.
    }
}

impl Feature for Character {
    fn explain(&mut self, message: &mut Message, world: &World, _now: Instant) {
        let Message::TitaniumProfileTransition(spawn_id) = message else {
            return;
        };
        let own = world.ready()
            && !self.eqmac()
            && world.own_spawn.is_some_and(|id| u32::from(id) == *spawn_id)
            && world
                .player
                .as_ref()
                .is_some_and(|player| u32::from(player.spawn_id) == *spawn_id);
        *message = if own {
            Message::Event(WorldEvent::ProfileTypeInvalidated(
                eq_network_game::stamp::Admitted {
                    session_id: world.session_id(),
                    event: *spawn_id,
                },
            ))
        } else {
            Message::Dropped("a profile transition of another spawn")
        };
    }

    fn hears(&self, message: &Message, world: &World) -> bool {
        match message {
            Message::Event(
                WorldEvent::Skill { .. }
                | WorldEvent::Level { .. }
                | WorldEvent::Experience(_)
                | WorldEvent::Disciplines(_)
                | WorldEvent::BuffSnapshot(_)
                | WorldEvent::BoundIn { .. }
                | WorldEvent::PlayedTime(_)
                | WorldEvent::CorpseAutoConsent(_)
                | WorldEvent::GuildBank(eq_network_game::guild_bank::GuildBankUpdate::Banker(_)),
            ) => true,
            Message::Event(WorldEvent::WearChange(change)) => world.is_player(change.spawn_id),
            Message::Event(WorldEvent::Appearance { spawn_id, change }) => {
                changes_states(change) && world.is_player(*spawn_id)
            }
            _ => false,
        }
    }

    fn admit(&mut self, message: &Message, world: &mut World, _now: Instant) -> Result<()> {
        let Message::Event(event) = message else {
            return Ok(());
        };
        let eqmac = self.eqmac();
        let staged = &mut self.staged;
        match event {
            WorldEvent::Skill { skill_id, value } if *skill_id < 100 => {
                staged.skills.insert(*skill_id, *value);
            }
            WorldEvent::Level {
                current,
                experience,
                ..
            } => {
                if eqmac {
                    staged.eqmac(event);
                } else {
                    staged.level = Some(*current);
                    staged.experience = Some(*experience);
                }
            }
            WorldEvent::Experience(value) => {
                if eqmac {
                    staged.eqmac(event);
                } else {
                    staged.experience = Some(*value);
                }
            }
            WorldEvent::Disciplines(list) => staged.disciplines = Some(list.clone()),
            WorldEvent::WearChange(change) if world.is_player(change.spawn_id) => {
                staged.wear.push(*change);
            }
            WorldEvent::Appearance { spawn_id, change }
                if changes_states(change) && world.is_player(*spawn_id) =>
            {
                staged.states.push(*change);
            }
            WorldEvent::BuffSnapshot(buffs) => staged.buffs = Some(buffs.clone()),
            WorldEvent::BoundIn { zone_id } => staged.bound_in = Some(*zone_id),
            WorldEvent::PlayedTime(_)
            | WorldEvent::CorpseAutoConsent(_)
            | WorldEvent::GuildBank(eq_network_game::guild_bank::GuildBankUpdate::Banker(_)) => {
                // A later profile's news replaces an earlier one's.
                staged
                    .profile_news
                    .retain(|held| std::mem::discriminant(held) != std::mem::discriminant(event));
                staged.profile_news.push(event.clone());
            }
            _ => (),
        }
        Ok(())
    }

    fn shape(&mut self, player: &mut PlayerState) {
        let staged = &mut self.staged;
        if let Some(level) = staged.level.take() {
            player.level = level;
        }
        for event in staged.eqmac_news.drain(..) {
            match event {
                WorldEvent::Level {
                    current,
                    previous,
                    experience,
                } if current > player.level => {
                    player.level = current;
                    player.practice_points = super::training::eqmac_level_points(
                        player.practice_points,
                        current,
                        previous,
                    );
                    staged.experience = Some(experience);
                }
                WorldEvent::Experience(value) => staged.experience = Some(value),
                _ => (),
            }
        }
        for change in std::mem::take(&mut staged.wear) {
            player.appearance.apply(&change);
        }
        for change in std::mem::take(&mut staged.states) {
            player.appearance.apply_update(&change);
        }
        for (skill, value) in std::mem::take(&mut staged.skills) {
            player.apply_skill(skill, value);
        }
        if let Some(list) = staged.disciplines.take() {
            player.disciplines = Some(list);
        }
    }

    fn admitted(&mut self, _world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        let staged = std::mem::take(&mut self.staged);
        let news = [
            staged.buffs.map(WorldEvent::BuffSnapshot),
            staged.experience.map(WorldEvent::Experience),
            // Once per profile, after the buffs and experience (6.524).
            staged
                .bound_in
                .map(|zone_id| WorldEvent::BoundIn { zone_id }),
        ];
        for event in news.into_iter().flatten().chain(staged.profile_news) {
            out.log.send(ClientEvent::World(event))?;
        }
        Ok(())
    }

    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        _out: &mut Out<'_, '_>,
    ) -> Result<()> {
        let session_id = world.session_id();
        let (Message::Event(event), Some(player)) =
            (message, world.player.write(&OWNER).0.as_mut())
        else {
            return Ok(());
        };
        match event {
            WorldEvent::WearChange(change) if change.spawn_id == player.spawn_id => {
                player.appearance.apply(change);
            }
            WorldEvent::Appearance { spawn_id, change }
                if changes_states(change) && *spawn_id == player.spawn_id =>
            {
                player.appearance.apply_update(change);
            }
            WorldEvent::Listing { spawn_id, change } if *spawn_id == player.spawn_id => {
                // Guild requests read this record, independently of the spawn table.
                player.apply_own_listing(*change);
            }
            WorldEvent::Level { current, .. } if !self.eqmac() || *current > player.level => {
                player.level = *current;
            }
            WorldEvent::Skill { skill_id, value } => player.apply_skill(*skill_id, *value),
            WorldEvent::PracticePoints(points) => player.practice_points = Some(*points),
            WorldEvent::Training(TrainingUpdate::Practiced {
                subject: eq_network_game::training::TrainingSubject::Skill(skill),
                from,
                ..
            }) if *from > 0 => player.apply_skill(*skill, from.saturating_add(1)),
            WorldEvent::Disciplines(list) => player.disciplines = Some(list.clone()),
            WorldEvent::ProfileTypeInvalidated(answer)
                if answer.session_id == session_id
                    && answer.event == u32::from(player.spawn_id) =>
            {
                player.titanium_profile_type = None;
            }
            // A practice at a guildmaster is a skill's new value too.
            WorldEvent::Training(TrainingUpdate::Trained { skill, value, .. }) => {
                player.apply_skill(*skill, *value);
            }
            WorldEvent::Spell(update) => update.apply_gems(&mut player.memorized_spells),
            _ => (),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::feature::testing;
    use super::*;
    use std::time::Instant;

    #[test]
    fn eqmac_level_staging_coalesces_repeats_and_keeps_unknown_points_unknown() {
        let mut character = Character::new(GameDialect::EqMac);
        let mut world = World::new(5);
        for experience in 0..1_000 {
            for event in [
                WorldEvent::Level {
                    current: 55,
                    previous: 1,
                    experience,
                },
                WorldEvent::Experience(experience),
            ] {
                character
                    .admit(&Message::Event(event), &mut world, Instant::now())
                    .unwrap();
            }
        }
        assert_eq!(character.staged.eqmac_news.len(), 2);
        let mut player = testing::player(7);
        player.level = 1;
        player.practice_points = None;
        character.shape(&mut player);
        assert_eq!(player.level, 55);
        assert_eq!(player.practice_points, None);
        let outcome = testing::run(|out| character.admitted(&mut world, out));
        outcome.result.unwrap();
        assert!(matches!(
            outcome.events.as_slice(),
            [ClientEvent::World(WorldEvent::Experience(999))]
        ));
    }

    #[test]
    fn eqmac_wear_changes_stage_for_the_player_then_replace_and_clear_held_models() {
        use eq_network_game::appearance::{Appearance, TextureSlot, EQMAC_WEAR_CHANGE_OPCODE};
        let mut character = Character::new(GameDialect::Titanium);
        let mut world = World::new(5);
        *world.own_spawn = Some(7);
        let packet = |spawn_id: u16, slot: u8, material: u16| {
            let mut body = [0; 12];
            body[..2].copy_from_slice(&spawn_id.to_le_bytes());
            body[2] = slot;
            body[4..6].copy_from_slice(&material.to_le_bytes());
            eq_network_game::message::eqmac(EQMAC_WEAR_CHANGE_OPCODE, &body)
        };
        for (spawn_id, slot, model) in [(7, 7, 31), (8, 7, 55), (7, 8, 205)] {
            for message in packet(spawn_id, slot, model) {
                character
                    .admit(&message, &mut world, Instant::now())
                    .unwrap();
            }
        }
        let mut player = testing::player(7);
        player.appearance = Appearance::default();
        player.appearance.materials[TextureSlot::Chest.index()] = 3;
        character.shape(&mut player);
        assert_eq!(player.appearance.material(TextureSlot::Primary), 31);
        assert_eq!(player.appearance.material(TextureSlot::Secondary), 205);
        assert_eq!(player.appearance.material(TextureSlot::Chest), 3);
        world.player.admit(player);
        for (spawn_id, slot, model) in [(8, 8, 88), (7, 7, 0), (7, 8, 42)] {
            for message in packet(spawn_id, slot, model) {
                let outcome = testing::run_on(&super::super::wire::EqMac, |out| {
                    character.observe(&message, &mut world, out)
                });
                outcome.result.unwrap();
                assert_eq!(
                    outcome.sent,
                    [] as [eq_network_game::command::EncodedCommand; 0]
                );
                assert!(outcome.events.is_empty());
            }
        }
        let look = &world.player.as_ref().unwrap().appearance;
        assert_eq!(look.material(TextureSlot::Primary), 0);
        assert_eq!(look.material(TextureSlot::Secondary), 42);
        assert_eq!(look.material(TextureSlot::Chest), 3);
        // Staging is consumed, not carried to another admitted record.
        let mut next = testing::player(7);
        next.appearance = Appearance::default();
        character.shape(&mut next);
        assert_eq!(next.appearance, Appearance::default());
    }

    #[test]
    fn the_server_fills_and_clears_the_players_gems() {
        use eq_network_game::spells::SpellUpdate;
        let mut character = Character::new(GameDialect::Titanium);
        let mut world = World::new(5);
        world.player.admit(testing::player(7));
        let slot = |spell_id, mode| {
            Message::Event(WorldEvent::Spell(SpellUpdate::Slot {
                slot: 2,
                spell_id,
                mode,
            }))
        };
        let mut gem = |message| {
            testing::run(|out| character.observe(&message, &mut world, out))
                .result
                .unwrap();
            world.player.as_ref().unwrap().memorized_spells[2]
        };
        assert_eq!(gem(slot(73, 1)), Some(73));
        assert_eq!(gem(slot(0, 2)), None);
    }

    /// The server's word on the player's states, before the admission and
    /// after it, joins what the player's own acts made of them.
    #[test]
    fn the_players_states_are_kept_from_every_side() {
        let (stunned, sheathed) = (SpawnStates::STUNNED, SpawnStates::WEAPON_SHEATHED);
        let news = |spawn_id, change| Message::Event(WorldEvent::Appearance { spawn_id, change });
        let mut character = Character::new(GameDialect::Titanium);
        let mut world = World::new(5);
        *world.own_spawn = Some(7);
        for spawn_id in [7, 8] {
            let states = SpawnStates::from_bits(u32::from(spawn_id));
            let added = news(spawn_id, AppearanceChange::StatesAdded(states));
            assert_eq!(character.hears(&added, &world), spawn_id == 7);
            character.admit(&added, &mut world, Instant::now()).unwrap();
        }
        let mut player = testing::player(7);
        character.shape(&mut player);
        assert_eq!(player.appearance.states.bits(), 7);
        player.appearance.states = SpawnStates::default();
        world.player.admit(player);
        world.player.stands(sheathed, true);
        let states = |world: &World| world.player.as_ref().unwrap().appearance.states;
        for (change, expected) in [
            (
                AppearanceChange::StatesAdded(stunned),
                sheathed.with(stunned),
            ),
            (AppearanceChange::StatesRemoved(stunned), sheathed),
        ] {
            for (spawn_id, change) in [(7, change), (8, AppearanceChange::StatesAdded(stunned))] {
                testing::run(|out| character.observe(&news(spawn_id, change), &mut world, out))
                    .result
                    .unwrap();
            }
            assert_eq!(states(&world), expected);
        }
        world.player.stands(sheathed, false);
        assert_eq!(states(&world), SpawnStates::default());
    }

    #[test]
    fn the_player_levels_and_learns() {
        let mut character = Character::new(GameDialect::Titanium);
        let mut world = World::new(5);
        world.player.admit(testing::player(7));
        for event in [
            WorldEvent::Level {
                current: 12,
                previous: 11,
                experience: 0,
            },
            WorldEvent::Skill {
                skill_id: 22,
                value: 40,
            },
        ] {
            testing::run(|out| character.observe(&Message::Event(event.clone()), &mut world, out))
                .result
                .unwrap();
        }
        let player = world.player.as_ref().unwrap();
        assert_eq!(player.level, 12);
        assert_eq!(
            player
                .skills
                .as_ref()
                .and_then(|skills| skills.get(22))
                .copied(),
            Some(40)
        );
    }

    #[test]
    fn the_player_learns_disciplines_and_languages() {
        let mut character = Character::new(GameDialect::Titanium);
        let mut world = World::new(5);
        // A list that arrives before the admission shapes the player.
        let mut list = vec![0; 100];
        list[0] = 4585;
        character
            .admit(
                &Message::Event(WorldEvent::Disciplines(list.clone())),
                &mut world,
                Instant::now(),
            )
            .unwrap();
        let mut player = testing::player(7);
        character.shape(&mut player);
        assert_eq!(player.disciplines.as_ref(), Some(&list));
        world.player.admit(player);
        // A list after it replaces the player's; a language's skill update
        // names skill 100 plus its number.
        list[1] = 4587;
        for event in [
            WorldEvent::Disciplines(list.clone()),
            WorldEvent::Skill {
                skill_id: eq_network_game::world::LANGUAGE_SKILLS + 3,
                value: 40,
            },
        ] {
            testing::run(|out| character.observe(&Message::Event(event), &mut world, out))
                .result
                .unwrap();
        }
        let player = world.player.as_ref().unwrap();
        assert_eq!(player.disciplines.as_ref(), Some(&list));
        assert_eq!(
            player
                .languages
                .as_ref()
                .and_then(|languages| languages.get(3))
                .copied(),
            Some(40)
        );
    }

    #[test]
    fn what_arrives_before_the_admission_shapes_the_player_then_is_told() {
        let mut character = Character::new(GameDialect::Titanium);
        let mut world = World::new(5);
        for event in [
            WorldEvent::Level {
                current: 12,
                previous: 11,
                experience: 120,
            },
            WorldEvent::Skill {
                skill_id: 22,
                value: 40,
            },
            WorldEvent::BuffSnapshot(Vec::new()),
        ] {
            character
                .admit(&Message::Event(event), &mut world, Instant::now())
                .unwrap();
        }
        let mut player = testing::player(7);
        character.shape(&mut player);
        assert_eq!(player.level, 12);
        assert_eq!(
            player
                .skills
                .as_ref()
                .and_then(|skills| skills.get(22))
                .copied(),
            Some(40)
        );
        world.player.admit(player);
        let outcome = testing::run(|out| character.admitted(&mut world, out));
        outcome.result.unwrap();
        assert!(matches!(
            outcome.events[..],
            [
                ClientEvent::World(WorldEvent::BuffSnapshot(_)),
                ClientEvent::World(WorldEvent::Experience(120))
            ]
        ));
        // Told once, the staging is empty.
        let again = testing::run(|out| character.admitted(&mut world, out));
        assert!(again.events.is_empty());
    }
}

#[cfg(test)]
mod profile_tests {
    use super::super::feature::testing;
    use super::*;
    use std::time::Instant;

    #[test]
    fn the_profile_read_before_admission_is_told_after_it() {
        let mut character = Character::new(GameDialect::Titanium);
        let mut world = World::new(5);
        let profile = vec![0; 19592];
        for message in eq_network_game::message::titanium(0x75df, &profile) {
            character
                .admit(&message, &mut world, Instant::now())
                .unwrap();
        }
        world.player.admit(testing::player(7));
        let outcome = testing::run(|out| character.admitted(&mut world, out));
        outcome.result.unwrap();
        assert!(outcome
            .events
            .iter()
            .any(|event| matches!(event, ClientEvent::World(WorldEvent::BuffSnapshot(_)))));
    }

    /// The bind zone a profile says is told once, after the buffs and
    /// experience, and sends nothing (6.524).
    #[test]
    fn the_profiles_bind_zone_is_told_once_after_admission() {
        let mut character = Character::new(GameDialect::Titanium);
        let mut world = World::new(5);
        let mut profile = vec![0; 19592];
        profile[24..28].copy_from_slice(&2u32.to_le_bytes());
        for message in eq_network_game::message::titanium(0x75df, &profile) {
            character
                .admit(&message, &mut world, Instant::now())
                .unwrap();
        }
        world.player.admit(testing::player(7));
        let outcome = testing::run(|out| character.admitted(&mut world, out));
        outcome.result.unwrap();
        assert_eq!(
            outcome.sent,
            [] as [eq_network_game::command::EncodedCommand; 0]
        );
        assert!(matches!(
            outcome.events[..],
            [
                ClientEvent::World(WorldEvent::BuffSnapshot(_)),
                ClientEvent::World(WorldEvent::BoundIn { zone_id: 2 }),
                ..
            ]
        ));
        let again = testing::run(|out| character.admitted(&mut world, out));
        assert!(again.events.is_empty());
    }

    /// `/played`'s fields, the auto-consent flags and the banker flag a
    /// profile says before admission reach the host after it, once each,
    /// the latest profile's.
    #[test]
    fn the_profiles_played_time_consent_and_banker_are_told_after_admission() {
        let mut character = Character::new(GameDialect::Titanium);
        let mut world = World::new(5);
        let mut profile = vec![0; 19592];
        for minutes in [10_u32, 42] {
            profile[0x32f8..0x32fc].copy_from_slice(&minutes.to_le_bytes());
            for message in eq_network_game::message::titanium(0x75df, &profile) {
                character
                    .admit(&message, &mut world, Instant::now())
                    .unwrap();
            }
        }
        world.player.admit(testing::player(7));
        let outcome = testing::run(|out| character.admitted(&mut world, out));
        outcome.result.unwrap();
        let played: Vec<_> = outcome
            .events
            .iter()
            .filter_map(|event| match event {
                ClientEvent::World(WorldEvent::PlayedTime(played)) => Some(played.played_minutes),
                _ => None,
            })
            .collect();
        assert_eq!(played, [42]);
        let count = |wanted: fn(&WorldEvent) -> bool| {
            outcome
                .events
                .iter()
                .filter(|event| matches!(event, ClientEvent::World(event) if wanted(event)))
                .count()
        };
        assert_eq!(
            count(|event| matches!(event, WorldEvent::CorpseAutoConsent(_))),
            1
        );
        assert_eq!(
            count(|event| matches!(
                event,
                WorldEvent::GuildBank(eq_network_game::guild_bank::GuildBankUpdate::Banker(false))
            )),
            1
        );
    }

    /// A bind zone past 16 bits gives no bind zone, and the rest of the
    /// profile is still told (6.524).
    #[test]
    fn an_unreadable_bind_zone_tells_none_and_keeps_the_rest() {
        let mut character = Character::new(GameDialect::Titanium);
        let mut world = World::new(5);
        let mut profile = vec![0; 19592];
        profile[24..28].copy_from_slice(&70_000u32.to_le_bytes());
        let messages = eq_network_game::message::titanium(0x75df, &profile);
        assert!(!messages
            .iter()
            .any(|message| matches!(message, Message::Event(WorldEvent::BoundIn { .. }))));
        for message in messages {
            character
                .admit(&message, &mut world, Instant::now())
                .unwrap();
        }
        world.player.admit(testing::player(7));
        let outcome = testing::run(|out| character.admitted(&mut world, out));
        outcome.result.unwrap();
        assert!(matches!(
            outcome.events[..],
            [ClientEvent::World(WorldEvent::BuffSnapshot(_)), ..]
        ));
        assert!(!outcome
            .events
            .iter()
            .any(|event| matches!(event, ClientEvent::World(WorldEvent::BoundIn { .. }))));
    }
}
