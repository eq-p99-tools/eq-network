//! World, zone, validation, and chat codecs for EverQuest-compatible servers.
//!
//! Nothing here but its tests may index or slice by position: a record is
//! read through [`read`], a table through `get`, and an encoder that writes
//! into a buffer it sized says so with an `#[expect]` on the function and
//! the reason the positions hold.
#![cfg_attr(not(test), deny(clippy::indexing_slicing))]

/// Abilities: kick, bash, taunt, hide, sneak, forage and the like.
pub mod abilities;
/// Read-only Titanium alternate advancement inputs for environmental calculations.
pub mod alternate_advancement;
/// How spawns look: worn gear, features, lights and the like, and the
/// updates, states and illusions that change them.
pub mod appearance;
/// The player's bandolier sets and potion belt, from the Titanium profile.
pub mod bandolier;
/// A banker's change of the purse's and the bank's coins into the fewest
/// coins of the largest kinds.
pub mod banker;
/// The Bazaar's search on stock `EQEmu`, read only.
pub mod bazaar;
/// Binding wounds with bandages.
pub mod bind_wound;
/// What the Titanium program does when a bind spell lands on the player.
pub mod binding;
/// Received Titanium boat-control packets and conservative echo correlation.
pub mod boats;
/// Reading books and notes.
pub mod books;
/// Admission buffs and server-driven buff changes.
pub mod buffs;
/// The chat server a world offers for channels and mail.
pub mod channels;
/// World-server character selection lists.
pub mod characters;
/// Communication packet codecs and structured item-link extraction.
pub mod chat;
pub mod chat_server;
/// The time of day in Norrath, and how a zone's sky and fog look.
pub mod clock;
/// Consider, auto-attack and combat-damage records.
pub mod combat;
/// Typed client actions and dialect-specific application packet encoding.
pub mod command;
/// The server's questions the player answers: a sacrifice and a translocate.
pub mod confirmations;
/// The server's hold on the player: stuns, charms, its own control of the
/// player, and a warrior's berserk.
pub mod control;
/// Players' corpses: consent, summoning and dragging.
pub mod corpses;
/// Titanium character creation requests and stat rules.
pub mod creation;
/// List-scoped character deletion intents, native requests and observed outcomes.
pub mod deletion;
/// The player's disciplines and their reuse timers, and the reuse timers
/// groups of spells share.
pub mod disciplines;
/// Server-defined interactive doors and their movement notifications.
pub mod doors;
/// Effects the servers play on a spawn, on the player's screen, as a sound
/// or as a projectile's flight.
pub mod effects;
/// Handing items to another character: the give and trade windows.
pub mod exchange;
/// Feign Death and the lying posture, by client generation.
pub mod feign;
/// The server filters: which kinds of message the player asks the server
/// not to send.
pub mod filters;
/// Food and drink: hunger, thirst, and eating and drinking.
pub mod food;
/// Asking which of the player's friends are online.
pub mod friends;
/// What game masters and the world tell the zone of a player: kicks,
/// kills, and a player made to look like an NPC; and, to game masters, the
/// petition queue.
pub mod gm;
/// Groups: invitations, joining, leaving and disbanding, and who is in the
/// player's group.
pub mod group;
/// The player's guild: its member list, its members' changes and
/// invitations.
pub mod guild;
/// The guild bank as the server tells of it, read only.
pub mod guild_bank;
/// Damage the world does to the player, which the client reports: falls,
/// drowning, lava and freezing.
pub mod hazards;
/// Inspecting another player's equipment.
pub mod inspection;
/// Read-only inventory packets, slots, instances, and state.
pub mod inventory;
pub mod item_list;
/// Read-only item inspection requests and definitions.
pub mod items;
/// Titanium Paladin and Shadow Knight class abilities.
pub mod knights;
/// How `/who` lists a player: guild and rank, anonymity and flags, and guild
/// names.
pub mod listing;
/// Corpse looting requests, listings and acknowledgements.
pub mod loot;
/// Merchant windows, stock, purchases and sales.
pub mod merchant;
/// Coins on the cursor and in the bank, and moving coins between places.
pub mod money;
/// Movement wire layout and session-scoped motion validation.
pub mod movement;
/// Titles, last names and suffixes: the parts of a name around the first;
/// and renames.
pub mod names;
/// Items on the ground and world containers.
pub mod objects;
/// Titanium/P99-V62 world and zone validation codec.
pub mod p99;
/// Pets: commands, owners and buffs.
pub mod pets;
pub mod played;
/// A Rogue's poison put on the weapon: the request and the server's answer.
pub mod poisons;
/// What the server puts on the player's screen outside the chat window:
/// popups and marquees.
pub mod popups;
/// Received adventure and leadership offers and point-purchase requests.
pub mod purchases;
/// TAKP/`EQMac` player and entity presentation codecs.
pub mod quarm;
/// Raids: invitations, joining, leaving, and the server's word on the raid.
pub mod raid;
/// How far each client generation lets the player reach doors, objects,
/// merchants and the one they bandage.
pub mod reach;
/// One bounds-checked reader of a record's fields, for every decoder.
pub mod read;
/// A command that may not be carried out, and why: what a rule answers
/// instead of an error.
pub mod refusal;
/// Reports to the server's staff: petitions, bug reports and feedback.
pub mod reports;
/// Being resurrected: the offer and the player's answer.
pub mod resurrection;
/// What a quest or a task gives the player.
pub mod rewards;
#[cfg(feature = "rof2")]
pub mod rof2_answers;
#[cfg(feature = "rof2")]
pub mod rof2_buffs;
#[cfg(feature = "rof2")]
pub mod rof2_casting;
#[cfg(feature = "rof2")]
pub mod rof2_group;
#[cfg(feature = "rof2")]
pub mod rof2_guild;
#[cfg(feature = "rof2")]
pub mod rof2_inventory;
#[cfg(feature = "rof2")]
pub mod rof2_looks;
#[cfg(feature = "rof2")]
pub mod rof2_loot;
#[cfg(feature = "rof2")]
pub mod rof2_loot_titles;
#[cfg(feature = "rof2")]
pub mod rof2_merchant;
#[cfg(feature = "rof2")]
pub mod rof2_news;
#[cfg(feature = "rof2")]
pub mod rof2_notices;
#[cfg(not(feature = "rof2"))]
mod rof2_off;
#[cfg(feature = "rof2")]
pub mod rof2_pets;
#[cfg(feature = "rof2")]
pub mod rof2_player;
#[cfg(feature = "rof2")]
pub mod rof2_pools;
#[cfg(feature = "rof2")]
pub mod rof2_raid;
#[cfg(feature = "rof2")]
pub mod rof2_requests;
#[cfg(feature = "rof2")]
pub mod rof2_same_body;
#[cfg(feature = "rof2")]
pub mod rof2_socials;
#[cfg(feature = "rof2")]
pub mod rof2_spellbook;
#[cfg(feature = "rof2")]
pub mod rof2_who;
#[cfg(feature = "rof2")]
pub mod rof2_world;
/// A world's rules, and the expansions it lets the account play.
pub mod rules;
pub mod server_rules;
/// The worlds a login server lists, and the player's choice among them.
pub mod servers;
/// The choices a player makes for their character on the server.
pub mod settings;
/// A Warrior's `/shield` of another player.
pub mod shielding;
/// Rolling dice, emoting and assisting; and other players' yells for help,
/// voice macros, requests to inspect the player and duels.
pub mod socials;
/// The guarded Titanium `/spellscribe` request, separate from item scribing.
pub mod spell_scribe;
/// P99 spell-ID registration and cached-definition replay records and events.
pub mod spell_tables;
/// Server-driven spellbook and casting notifications.
pub mod spells;
/// Splitting coins with the player's group, at once or as they are looted.
pub mod split;
/// The stamp a host's commands carry, and the envelopes that carry it once.
pub mod stamp;
/// A quest's word on the player's base stats.
pub mod stats;
/// What machine the player enters the world on, as the world is told it.
pub mod sysinfo;
/// The player's target as the server sets it, and whom that target targets.
pub mod targets;
/// The task journal stock `EQEmu` keeps for a Titanium player.
pub mod tasks;
#[cfg(test)]
mod testing;
/// The server's regeneration tick and how often it comes.
pub mod ticks;
/// Tracking: the server's list and following a spawn.
pub mod tracking;
/// Tradeskill combines in the player's own containers.
pub mod tradeskills;
/// Training skills at a guildmaster.
pub mod training;
/// Received invisibility codes and observer eligibility.
pub mod vision;
/// How the requests that wait for a server's answer stand.
pub mod waits;
/// Who is online: `/who all` and the world's answer.
pub mod who;
/// Renderer-independent world-state packet decoding.
pub mod world;
/// The login info a client generation opens the world with.
#[cfg(feature = "rof2")]
pub mod world_login;
/// Zone numbers and short names.
pub mod zones;
/// Death and server-directed zone transfer codecs.
pub mod zoning;

/// What one zone packet says, read once for the whole session.
pub mod message;
/// What the zone session asks of the server, and the Titanium packet for it.
pub mod request;

use serde::{Deserialize, Serialize};

/// Why a configuration for the `RoF2` client is refused.
#[cfg(feature = "rof2")]
pub const ROF2_REFUSAL: &str = "the RoF2 client generation cannot log in yet";
#[cfg(not(feature = "rof2"))]
pub use rof2_off::ROF2_REFUSAL;

/// Game packet layout used by a client generation.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GameDialect {
    /// Titanium, as stock `EQEmu` servers speak it and Project 1999 does
    /// under its V62 protection.
    #[default]
    // Settings saved before the rename named it after Project 1999.
    #[serde(alias = "titanium_p99")]
    Titanium,
    /// The Windows TAKP/`EQMac` client used by Project Quarm.
    EqMac,
    /// The Rain of Fear 2 client, as stock `EQEmu` serves it. A placeholder:
    /// its wire refuses every stage, and each of its rules that has no read
    /// of its program is absent or copied from Titanium, inferred (recording
    /// checklist 6.489).
    Rof2,
}

impl GameDialect {
    /// Whether the session accepts a completed absolute facing with no
    /// continuing turn hint in its movement requests.
    #[must_use]
    pub const fn supports_heading_snapshots(self) -> bool {
        match self {
            Self::Titanium => true,
            // Titanium's, inferred for RoF2 (6.489).
            Self::Rof2 => Self::Titanium.supports_heading_snapshots(),
            Self::EqMac => false,
        }
    }

    /// Whether a position update carries the player's own vertical speed
    /// in the air on land: Titanium's update reads its actor's velocity
    /// fields (0x465244, read R49-27 (c)), and its kept recordings show
    /// the speed at the moment of each update, and 0 on the ground and on
    /// landing (checklist 6.617, capture-derived). `RoF2` takes Titanium's,
    /// inferred (6.489). The Mac-era program's is unread, so it keeps
    /// sending 0 there (6.617).
    #[must_use]
    pub const fn sends_airborne_speed(self) -> bool {
        match self {
            Self::Titanium => true,
            Self::Rof2 => Self::Titanium.sends_airborne_speed(),
            Self::EqMac => false,
        }
    }

    /// Whether carrying capacity depends on the current fatigue and stamina.
    #[must_use]
    pub const fn uses_fatigue_for_carry_capacity(self) -> bool {
        match self {
            Self::EqMac => true,
            Self::Titanium => false,
            // Titanium's, inferred for RoF2 (6.489).
            Self::Rof2 => Self::Titanium.uses_fatigue_for_carry_capacity(),
        }
    }

    /// Whether an ordinary door click requires a current inventory and an
    /// empty cursor.
    #[must_use]
    pub const fn requires_clear_cursor_for_doors(self) -> bool {
        match self {
            Self::EqMac => true,
            Self::Titanium => false,
            // Titanium's, inferred for RoF2 (6.489).
            Self::Rof2 => Self::Titanium.requires_clear_cursor_for_doors(),
        }
    }

    /// How this generation's program treats Feign Death and a lying player
    /// ([`feign::LyingRules`]).
    #[must_use]
    pub const fn lying(self) -> feign::LyingRules {
        match self {
            Self::Titanium => feign::TITANIUM,
            // Titanium's, inferred for RoF2 (6.489).
            Self::Rof2 => Self::Titanium.lying(),
            Self::EqMac => feign::EQMAC,
        }
    }

    /// How this generation's program moves a body in water and where its
    /// air can't be breathed ([`movement::water::WaterRules`]); None where
    /// its program is unread, as for `EQMac` and `RoF2`.
    #[must_use]
    pub const fn water(self) -> Option<movement::water::WaterRules> {
        match self {
            Self::Titanium => Some(movement::water::TITANIUM_WATER),
            Self::EqMac | Self::Rof2 => None,
        }
    }

    /// How this generation's program treats input while the player is
    /// rooted ([`movement::RootRules`]).
    #[must_use]
    pub const fn root(self) -> movement::RootRules {
        match self {
            Self::Titanium => movement::TITANIUM_ROOT,
            // Titanium's, inferred for RoF2 (6.489).
            Self::Rof2 => Self::Titanium.root(),
            Self::EqMac => movement::EQMAC_ROOT,
        }
    }

    /// Whether a change of the player's posture from standing turns auto
    /// attack off. Titanium's posture routine does not, for any posture
    /// (program read R19cd 3): auto attack stays on through a sit, a duck
    /// or a lie, the attack key alone refusing to turn it on (line 0x3051),
    /// and the server decides the swings; its Feign Death press turns it
    /// off ([`feign::LyingRules::press_ends_attack`]). The Mac-era client's
    /// program is unread, so it keeps this library's earlier rule that any
    /// posture but standing ends auto attack (recording checklist 6.455).
    #[must_use]
    pub const fn posture_ends_attack(self) -> bool {
        match self {
            Self::EqMac => true,
            Self::Titanium => false,
            // Titanium's, inferred for RoF2 (6.489).
            Self::Rof2 => Self::Titanium.posture_ends_attack(),
        }
    }

    /// The slot finder this generation's program runs for a buff landing on
    /// the player ([`buffs::placement`]): Titanium's (program reads R3, R20
    /// and R49-22e); none for the Mac-era generation and `RoF2`, whose programs are
    /// unread, so their landings stay unslotted.
    #[must_use]
    pub fn buff_placement(self) -> Option<buffs::placement::Finder> {
        match self {
            Self::Titanium => Some(buffs::placement::titanium_player),
            Self::EqMac | Self::Rof2 => None,
        }
    }

    /// What this generation's program does with the player's own posture
    /// at zone entry ([`feign::EntryStand`]).
    #[must_use]
    pub const fn entry_stand(self) -> feign::EntryStand {
        match self {
            Self::Titanium => feign::TITANIUM_ENTRY,
            // Titanium's, inferred for RoF2 (6.489).
            Self::Rof2 => Self::Titanium.entry_stand(),
            Self::EqMac => feign::EQMAC_ENTRY,
        }
    }

    /// How this generation's program treats a ducking player who moves or
    /// jumps ([`feign::DuckRules`]).
    #[must_use]
    pub const fn ducking(self) -> feign::DuckRules {
        match self {
            Self::Titanium => feign::TITANIUM_DUCK,
            // Titanium's, inferred for RoF2 (6.489).
            Self::Rof2 => Self::Titanium.ducking(),
            Self::EqMac => feign::EQMAC_DUCK,
        }
    }

    /// Which postures this generation's program lets the player jump from
    /// ([`feign::JumpGate`]).
    #[must_use]
    pub const fn jump_gate(self) -> feign::JumpGate {
        match self {
            Self::Titanium => feign::TITANIUM_JUMP,
            // Titanium's, inferred for RoF2 (6.489); its spacing is unread.
            Self::Rof2 => feign::JumpGate {
                spacing: None,
                ..feign::TITANIUM_JUMP
            },
            Self::EqMac => feign::EQMAC_JUMP,
        }
    }

    /// How this generation's sit/stand toggle chooses
    /// ([`feign::SitToggle`]).
    #[must_use]
    pub const fn sit_toggle(self) -> feign::SitToggle {
        match self {
            Self::Titanium => feign::TITANIUM_SIT_TOGGLE,
            // Titanium's, inferred for RoF2 (6.489).
            Self::Rof2 => Self::Titanium.sit_toggle(),
            Self::EqMac => feign::EQMAC_SIT_TOGGLE,
        }
    }

    /// Whether asking for the posture the player already has sends nothing.
    /// Titanium's posture routine makes no change then (program read R19,
    /// 0x483556). The Mac-era client's is read only for lying, so it keeps
    /// this library's earlier rule of sending every request but a second lie
    /// (recording checklist 6.455).
    #[must_use]
    pub const fn skips_unchanged_posture(self) -> bool {
        match self {
            Self::Titanium => true,
            // Titanium's, inferred for RoF2 (6.489).
            Self::Rof2 => Self::Titanium.skips_unchanged_posture(),
            Self::EqMac => false,
        }
    }

    /// Whether a spell with the feign effect (74) that took hold on the
    /// player ([`buffs::SpellEffect::took_hold`]) lies them down.
    /// Titanium's landing sends effect 74 to 0x40db88, which is the
    /// posture routine with 115 for the player's own spawn, with no
    /// feign request, no auto attack change and no success test (program
    /// read R21). The Mac-era client's is unread, so it keeps this library's
    /// earlier rule of leaving the posture alone (recording checklist 6.455).
    #[must_use]
    pub const fn spell_feign_lies(self) -> bool {
        match self {
            Self::Titanium => true,
            // Titanium's, inferred for RoF2 (6.489).
            Self::Rof2 => Self::Titanium.spell_feign_lies(),
            Self::EqMac => false,
        }
    }

    /// What this generation's program refuses or hides by a spawn's body
    /// type ([`targets::TargetRules`]): Titanium's (program read R44) and,
    /// from what its servers do, the targets the Mac-era client refuses; none
    /// for `RoF2`, whose program is unread, so its spawns are targeted, used
    /// and drawn as before.
    #[must_use]
    pub const fn targeting(self) -> Option<targets::TargetRules> {
        match self {
            Self::Titanium => Some(targets::TITANIUM_TARGETING),
            Self::EqMac => Some(targets::EQMAC_TARGETING),
            Self::Rof2 => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::GameDialect;
    use crate::targets::TargetCommand;
    use crate::{combat::CombatCommand, stamp::Stamp};

    #[test]
    fn titanium_reads_its_old_name_and_writes_its_new_one() {
        let old: GameDialect = serde_json::from_str("\"titanium_p99\"").unwrap();
        assert_eq!(old, GameDialect::Titanium);
        assert_eq!(
            serde_json::to_string(&GameDialect::Titanium).unwrap(),
            "\"titanium\""
        );
    }

    #[test]
    fn the_rof2_placeholder_refuses_every_packet_it_would_send() {
        use crate::chat;
        use crate::command::{self, GameCommand};
        let rof2 = GameDialect::Rof2;
        let refused = |result: anyhow::Result<()>| {
            assert_eq!(result.unwrap_err().to_string(), "not built for RoF2 yet");
        };
        // Its chat is read (6.521), and the other generations' numbers say
        // nothing to it.
        let mut channel_message = vec![0; 148];
        channel_message.extend(b"Hail\0");
        for opcode in [0x1004, 0x0741, 0x5a48, 0x024d] {
            assert!(chat::parse_for(rof2, opcode, &channel_message, false)
                .unwrap()
                .is_none());
        }
        let now = std::time::Instant::now();
        let combat = |command| {
            GameCommand::Combat(
                Stamp {
                    session_id: 1,
                    created: now,
                }
                .on(command),
            )
        };
        // An item inspected from a link is not built for it, in either build.
        refused(
            command::encode(
                rof2,
                &GameCommand::Item(Stamp::now(1).on(crate::items::ItemCommand::InspectLink {
                    link_body: "abc".into(),
                })),
                "Tester",
            )
            .map(drop),
        );
        // A target, a consider and auto-attack are built behind the feature;
        // without it the build's own refusal answers.
        for request in [
            GameCommand::Target(Stamp::now(1).on(TargetCommand::Select {
                request_id: 1,
                spawn_id: Some(7),
                expected_pet: None,
            })),
            combat(CombatCommand::AutoAttack { enabled: true }),
            combat(CombatCommand::Consider {
                own_id: 7,
                target_id: 8,
            }),
        ] {
            let sent = command::encode(rof2, &request, "Tester");
            if cfg!(feature = "rof2") {
                assert!(sent.is_ok(), "{sent:?}");
            } else {
                assert_eq!(
                    sent.unwrap_err().to_string(),
                    "this build leaves out the RoF2 client; build eq-network with its `rof2` feature"
                );
            }
        }
    }

    #[test]
    fn rof2_copies_titanium_only_where_labelled_and_reads_nothing_unread() {
        let rof2 = GameDialect::Rof2;
        assert!(rof2.water().is_none());
        assert!(rof2.buff_placement().is_none());
        assert!(rof2.targeting().is_none());
        assert_eq!(rof2.lying(), GameDialect::Titanium.lying());
        assert_eq!(rof2.root(), GameDialect::Titanium.root());
        assert_eq!(serde_json::to_string(&rof2).unwrap(), "\"rof2\"");
        assert_eq!(
            serde_json::from_str::<GameDialect>("\"rof2\"").unwrap(),
            rof2
        );
    }

    #[test]
    fn only_the_unread_mac_client_ends_auto_attack_on_a_posture() {
        assert!(!GameDialect::Titanium.posture_ends_attack());
        assert!(GameDialect::EqMac.posture_ends_attack());
    }

    #[test]
    fn only_titanium_places_a_landing_buff() {
        use crate::buffs::placement::{Band, Effect, Landing, Spell};
        let held = std::collections::BTreeMap::new();
        let spell = Spell {
            id: 278,
            band: Some(Band::default()),
            bard: Some(false),
            effects: Some([Effect::default(); 12]),
            level: None,
        };
        let finder = GameDialect::Titanium.buff_placement().unwrap();
        let landing = Landing {
            held: &held,
            spell,
            blocker: false,
            others_add_no_slots: false,
        };
        assert_eq!(finder(&landing).map(|placed| placed.slot), Ok(0));
        assert!(GameDialect::EqMac.buff_placement().is_none());
    }

    #[test]
    fn only_titaniums_sit_toggle_is_read() {
        let titanium = GameDialect::Titanium.sit_toggle();
        assert!(titanium.stands_lying_and_looting);
        assert_eq!(titanium.mesmerize_refusal, Some(0x3050));
        let eqmac = GameDialect::EqMac.sit_toggle();
        assert!(!eqmac.stands_lying_and_looting);
        assert_eq!(eqmac.mesmerize_refusal, None);
    }

    #[test]
    fn only_titaniums_spell_feign_is_read() {
        assert!(GameDialect::Titanium.spell_feign_lies());
        assert!(!GameDialect::EqMac.spell_feign_lies());
    }

    #[test]
    fn only_titanium_is_read_to_skip_an_unchanged_posture() {
        assert!(GameDialect::Titanium.skips_unchanged_posture());
        assert!(!GameDialect::EqMac.skips_unchanged_posture());
    }

    #[test]
    fn only_titanium_stands_the_player_at_entry() {
        let titanium = GameDialect::Titanium.entry_stand();
        assert!(titanium.stands && titanium.sends_when_changed);
        let eqmac = GameDialect::EqMac.entry_stand();
        assert!(!eqmac.stands && !eqmac.sends_when_changed);
    }

    #[test]
    fn both_generations_move_ducked_and_try_to_stand_for_a_jump() {
        let titanium = GameDialect::Titanium.ducking();
        assert!(titanium.moves_ducked && titanium.jump_attempts_stand);
        let eqmac = GameDialect::EqMac.ducking();
        assert!(eqmac.moves_ducked && eqmac.jump_attempts_stand);
    }
}
