//! Typed, credential-free world state decoded from Titanium zone packets.

use crate::read::{between, byte, half, rest, signed_word, word, words};
use anyhow::{ensure, Context, Result};
use serde::Serialize;

/// Server appearance stance, distinct from one-shot animation IDs.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum PostureState {
    /// Normal upright stance.
    Standing,
    /// Animation frozen by the server.
    Frozen,
    /// A received kneel, also used for looting. The wire gives no reason.
    Looting,
    /// The local player's kneel after submitting Bind Wound. This has the
    /// same appearance as looting, but only this stance stands on a result.
    Bandaging,
    /// Seated stance.
    Sitting,
    /// Crouched stance.
    Ducking,
    /// Prone stance, which does not by itself establish death.
    Lying,
    /// Unsupported server posture, preserving its wire value.
    Unknown(u32),
}

impl PostureState {
    /// Why the stance prevents voluntary movement. The session and the
    /// host use this same decision. Passive travel remains available.
    #[must_use]
    pub const fn movement_refusal(self, holds_lying_still: bool) -> Option<&'static str> {
        match self {
            Self::Lying if holds_lying_still => Some("The player lies on the ground"),
            Self::Bandaging => Some("The player kneels to bind wounds"),
            _ => None,
        }
    }

    /// A repeated report of the same kneel cannot identify its cause.
    /// Keep a known local bandage until the posture actually changes.
    #[must_use]
    pub const fn reported_over(self, previous: Option<Self>) -> Self {
        match (self, previous) {
            (Self::Looting, Some(Self::Bandaging)) => Self::Bandaging,
            _ => self,
        }
    }
}

impl From<u32> for PostureState {
    fn from(value: u32) -> Self {
        match value {
            100 => Self::Standing,
            102 => Self::Frozen,
            105 => Self::Looting,
            110 => Self::Sitting,
            111 => Self::Ducking,
            115 => Self::Lying,
            value => Self::Unknown(value),
        }
    }
}

/// Coordinates use the server's X/Y axes and its 0..512 heading convention.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Position {
    /// North/south coordinate.
    pub x: f32,
    /// East/west coordinate.
    pub y: f32,
    /// Server reference height (not necessarily foot height).
    pub z: f32,
    /// Direction in one 512-unit revolution.
    pub heading: f32,
}

/// Base profile attributes; bonuses and dialect-specific caps are applied separately.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct BaseAttributes {
    /// Profile strength before equipment and spell bonuses.
    pub strength: i32,
    /// Profile stamina attribute, distinct from current endurance or fatigue.
    pub stamina: i32,
    /// Profile charisma before bonuses.
    pub charisma: i32,
    /// Profile dexterity before bonuses.
    pub dexterity: i32,
    /// Profile intelligence before bonuses.
    pub intelligence: i32,
    /// Profile agility before bonuses.
    pub agility: i32,
    /// Profile wisdom before bonuses.
    pub wisdom: i32,
}

/// Character identity and saved state needed by a graphical consumer.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PlayerState {
    /// Character name as the profile spells it.
    pub name: String,
    /// Base profile attributes, not effective stats or resource capacities.
    pub base_attributes: Option<BaseAttributes>,
    /// The admission's Titanium environmental profile fields, when decoded.
    pub titanium_environment: Option<crate::hazards::TitaniumEnvironment>,
    /// Raw active Titanium profile type, when received. No account role or
    /// server privilege is inferred from it; other generations stay absent.
    pub titanium_profile_type: Option<u32>,
    /// Expansion mask in the admitted Titanium character profile. Zero is
    /// a received mask. Other generations leave this absent. Keep it separate
    /// from the world login mask and transaction capabilities.
    pub titanium_profile_expansions: Option<crate::rules::Expansions>,
    /// Titanium's GM flag for showing the alternate advancement window.
    /// Starts with the character profile and follows the player's own GM
    /// updates. This display flag grants no permissions.
    pub titanium_aa_game_master: Option<bool>,
    /// The active spawn, scoped to this zone connection.
    pub spawn_id: u16,
    /// Numeric race identifier.
    pub race: u32,
    /// Class decoded from the profile, when supported.
    pub class: Option<u32>,
    /// Profile deity identifier, when decoded; zero/unavailable values are None.
    pub deity: Option<u32>,
    /// Indexed profile skill values, when decoded; IDs retain the protocol's numbering.
    pub skills: Option<Vec<u32>>,
    /// Unspent practice points, which training at a guildmaster spends, when
    /// decoded.
    pub practice_points: Option<u32>,
    /// The player's skill in each language, 0 to 100, by the language's
    /// number (0 is the Common Tongue), when decoded: the 28 Titanium's
    /// profile lists, and the 26 TAKP and Quarm fill of the `EQMac` profile's
    /// room for 32 (`common/patches/mac.cpp`). Skill updates for skill
    /// [`LANGUAGE_SKILLS`] and up change it ([`PlayerState::apply_skill`]).
    pub languages: Option<Vec<u8>>,
    /// How drunk the player is, by the profile's `intoxication`
    /// (`common/patches/titanium_structs.h`'s u32 at 128; the `EQMac`
    /// profile's byte at 4968, TAKP 44afcbf and Quarm fc75fcf), when
    /// decoded. Read R49-4 takes the value the program shifts right by two
    /// and takes off a spoken tongue's skill as this one (inferred: the
    /// program reads it from its own copy of the profile). The servers raise
    /// it on a drink without telling the client, so it holds until the next
    /// zone-in; a drink after zoning leaves it low (known shortfall).
    pub intoxication: Option<u32>,
    /// The disciplines the player knows, by spell ID, in the list's slots
    /// (100, and `RoF2`'s 300), 0 for an empty one, when decoded: Titanium's
    /// profile, which
    /// `EQEmu` leaves empty until its list follows for a player who knows
    /// any ([`WorldEvent::Disciplines`]). The `EQMac` profile lists none.
    pub disciplines: Option<Vec<u32>>,
    /// Numeric gender identifier.
    pub gender: u32,
    /// Character level. On `EQMac`, the profile sets this and level news
    /// only raises it; an own-spawn level appearance is a separate value.
    pub level: u8,
    /// Saved server position.
    pub position: Position,
    /// Current mana; maximum is unknown until separately established.
    pub mana: u32,
    /// Current endurance, or None when the protocol does not provide it.
    pub endurance: Option<u32>,
    /// Eight memorized spell IDs; empty slots are None.
    pub memorized_spells: [Option<u32>; 8],
    /// Remaining per-gem reuse milliseconds from the admission profile, when decoded.
    /// None means the dialect has not supplied this information, not that all gems are ready.
    pub spell_refresh_ms: Option<[u32; 8]>,
    /// Model size announced in the player's spawn; zero means the racial default.
    pub size: f32,
    /// Server protocol walk-speed value; not world units per second.
    pub walk_speed: f32,
    /// Server protocol run-speed value; not world units per second.
    pub run_speed: f32,
    /// HP percentage, if valid in the spawn record.
    pub hp_percent: Option<u8>,
    /// The posture the own spawn record gives, from the byte the Titanium
    /// program reads as the spawn's posture (record +0x57, program read
    /// R24); None where the dialect does not report it. The program stands
    /// the player as the zone is set up whatever it says
    /// ([`crate::GameDialect::entry_stand`]).
    pub posture: Option<PostureState>,
    /// Worn gear and features from the own spawn record; default where the
    /// dialect does not report them.
    pub appearance: crate::appearance::Appearance,
    /// How `/who` lists the player, from the own spawn record; default where
    /// the dialect does not report it.
    pub listing: crate::listing::Listing,
    /// The player's title, last name and suffix, from the own spawn record;
    /// empty where the dialect does not report them.
    pub name_parts: crate::names::NameParts,
}

/// Where languages begin among skill numbers: every server tells of a
/// language's skill as skill 100 plus the language's number
/// (`Client::SetLanguageSkill`).
pub const LANGUAGE_SKILLS: u32 = 100;

impl PlayerState {
    /// Applies a listing change for this character. Level handling stays
    /// with the caller because a spawn level can differ from a profile level.
    pub fn apply_own_listing(&mut self, change: crate::listing::ListingChange) {
        if let (Some(flag), crate::listing::ListingChange::GameMaster(on)) =
            (&mut self.titanium_aa_game_master, change)
        {
            *flag = on;
        }
        self.listing.apply(change);
    }

    /// Updates only an existing skill or language slot, a language's
    /// numbered from [`LANGUAGE_SKILLS`]; unknown IDs never grow profile
    /// storage, and a language's value beyond a byte changes nothing.
    pub fn apply_skill(&mut self, skill_id: u32, value: u32) {
        if let Some(language) = skill_id.checked_sub(LANGUAGE_SKILLS) {
            if let (Some(slot), Ok(value)) = (
                usize::try_from(language).ok().and_then(|index| {
                    self.languages
                        .as_mut()
                        .and_then(|languages| languages.get_mut(index))
                }),
                u8::try_from(value),
            ) {
                *slot = value;
            }
        } else if let Some(slot) = usize::try_from(skill_id).ok().and_then(|index| {
            self.skills
                .as_mut()
                .and_then(|skills| skills.get_mut(index))
        }) {
            *slot = value;
        }
    }
}

/// Server classification, retaining values not understood by this client.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum SpawnKind {
    /// Another player.
    Player,
    /// Non-player creature or character.
    Npc,
    /// A player's corpse.
    PlayerCorpse,
    /// A non-player corpse.
    NpcCorpse,
    /// A future or server-specific classification.
    Unknown(u8),
}

impl SpawnKind {
    /// What an entity becomes when it dies; Titanium corpses keep the spawn ID.
    #[must_use]
    pub const fn corpse(self) -> Self {
        match self {
            Self::Player => Self::PlayerCorpse,
            Self::Npc => Self::NpcCorpse,
            other => other,
        }
    }
}

/// The name a server gives the corpse of a spawn that dies in view, by the
/// client generation's rule: the living name without its digits, then
/// `'s corpse` for a player's or `` `s_corpse `` for anything else's, then the
/// spawn ID, within 63 characters. `EQEmu`, TAKP and Quarm share it
/// (`Corpse::CalcCorpseName` in `zone/corpse.cpp`, which says that the client
/// does this too). That the official client shows the same name is inferred.
/// None for `RoF2`, whose rule is not checked.
#[must_use]
pub fn corpse_name(
    dialect: crate::GameDialect,
    living: &str,
    kind: SpawnKind,
    spawn_id: u16,
) -> Option<String> {
    match dialect {
        crate::GameDialect::Titanium | crate::GameDialect::EqMac => {
            let suffix = if matches!(kind, SpawnKind::Player | SpawnKind::PlayerCorpse) {
                format!("'s corpse{spawn_id}")
            } else {
                format!("`s_corpse{spawn_id}")
            };
            let base: String = living
                .chars()
                .filter(|c| !c.is_ascii_digit())
                .take(63usize.saturating_sub(suffix.len()))
                .collect();
            Some(base + &suffix)
        }
        crate::GameDialect::Rof2 => None,
    }
}

/// A zone entity. Asset selection stays outside the protocol layer.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SpawnState {
    /// Server class/service identifier; absent when the dialect decoder has no verified field.
    pub class: Option<u8>,
    /// Zone-local identifier, reused only after removal.
    pub spawn_id: u16,
    /// Server-supplied display name.
    pub name: String,
    /// Player, creature, or corpse classification.
    pub kind: SpawnKind,
    /// Race/model identifier.
    pub race: u32,
    /// Model gender identifier.
    pub gender: u32,
    /// Authoritative location and direction.
    pub position: Position,
    /// Motion at the last report, in EQ units per second along X, Y and Z; zero
    /// when standing still or not reported.
    pub velocity: [f32; 3],
    /// The spawn's forward input in the record, as
    /// [`WorldEvent::Position`]'s `forward`; zero where the dialect's record
    /// doesn't report it.
    pub forward: f32,
    /// The record's walk speed, a server protocol value (`EQEmu` sends its walk
    /// speed value over 40), not world units per second; zero where the record
    /// holds none that is valid or the dialect does not report it.
    pub walk_speed: f32,
    /// The record's run speed, as `walk_speed`.
    pub run_speed: f32,
    /// Requested model size; zero selects the racial default.
    pub size: f32,
    /// Whether the received spawn or appearance carries a nonzero invisibility value.
    pub invisible: bool,
    /// Worn gear and features; default where the dialect does not report them.
    pub appearance: crate::appearance::Appearance,
    /// The level `/who` shows; zero where the dialect does not report it.
    pub level: u8,
    /// How `/who` lists a player; default for others and where the dialect
    /// does not report it.
    pub listing: crate::listing::Listing,
    /// Whose pet the spawn is; None for no one's, or where the dialect does
    /// not report it.
    pub pet_owner: Option<u16>,
    /// Health in percent when the record was sent; None where the record's
    /// value is out of range or the dialect does not report it.
    pub hp_percent: Option<u8>,
    /// The posture the record gives, from the byte the Titanium program
    /// reads as the spawn's posture (record +0x57, program read R24); None
    /// where the dialect does not report it. A later posture report
    /// replaces it.
    pub posture: Option<PostureState>,
    /// The spawn's title, last name and suffix; empty where the dialect does
    /// not report them.
    pub name_parts: crate::names::NameParts,
    /// The record's body type, the dword the Titanium program copies from
    /// record +0x14f into the spawn (0x4816d7 at 0x48175d, program read
    /// R44), which no appearance or illusion changes afterwards; None where
    /// the dialect's record is unread, as `EQMac`'s. What the program
    /// refuses or hides by it is [`crate::GameDialect::targeting`].
    pub body_type: Option<u32>,
}

impl SpawnState {
    /// Keeps what an appearance update changes: the size here, and an
    /// illusion's race, gender and size, the rest in
    /// [`SpawnState::appearance`].
    pub fn apply_appearance(&mut self, change: &crate::appearance::AppearanceChange) {
        match *change {
            crate::appearance::AppearanceChange::Size(size) => self.size = size,
            crate::appearance::AppearanceChange::Illusion(illusion) => {
                self.race = illusion.race;
                self.gender = u32::from(illusion.gender);
                self.size = illusion.size;
            }
            _ => (),
        }
        self.appearance.apply_update(change);
    }

    /// Keeps a change in how `/who` lists the spawn: the level here, the
    /// rest in [`SpawnState::listing`].
    pub fn apply_listing(&mut self, change: crate::listing::ListingChange) {
        if let crate::listing::ListingChange::Level(level) = change {
            self.level = level;
        } else {
            self.listing.apply(change);
        }
    }
}

/// The byte of a Titanium spawn record the program copies into the spawn's
/// posture as it builds the spawn (0x4816d7 at 0x481865, program read R24):
/// 100 standing, 110 sitting, 120 dead and so on.
const POSTURE_BYTE: usize = 0x57;
/// Where a Titanium spawn record holds the body type, a dword the program
/// copies into the spawn as it builds it (0x4816d7 at 0x48175d, program
/// read R44); `EQEmu` writes it as `bodytype` (`Spawn_Struct` offset 335).
const BODY_TYPE: usize = 0x14f;

/// The spawns of one packet, and what of it did not read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpawnBatch {
    /// Every spawn whose record read.
    pub spawns: Vec<SpawnState>,
    /// Which records did not, each with its place in the packet, its spawn
    /// ID and why. The zone holds these spawns although none is told of.
    pub unreadable: Vec<String>,
}

impl SpawnBatch {
    /// Reads records of one fixed size, so that one that does not read costs
    /// its own spawn and no other. `id` is where a record keeps its spawn ID,
    /// for the reason alone.
    pub(crate) fn read<const SIZE: usize>(
        records: &[[u8; SIZE]],
        id: impl Fn(&[u8; SIZE]) -> Option<u32>,
        read: impl Fn(&[u8; SIZE]) -> Result<SpawnState>,
    ) -> Self {
        let mut batch = Self::default();
        for (place, record) in records.iter().enumerate() {
            match read(record) {
                Ok(spawn) => batch.spawns.push(spawn),
                Err(error) => batch.unreadable.push(format!(
                    "record {} (spawn {}): {error}",
                    place + 1,
                    id(record).unwrap_or_default()
                )),
            }
        }
        batch
    }
}

/// A new spawn, and the zone's spawns as it admits the player.
pub(crate) const TITANIUM_SPAWN_OPCODES: [u16; 2] = [0x1860, 0x2e78];

/// Decode a decrypted Titanium spawn batch. A record that does not read is
/// left out and told of in the batch.
///
/// # Errors
/// Rejects malformed lengths.
pub fn titanium_spawns(body: &[u8]) -> Result<SpawnBatch> {
    let (records, rest) = body.as_chunks::<385>();
    ensure!(
        rest.is_empty() && records.len() <= 4096,
        "invalid Titanium spawn batch length"
    );
    Ok(SpawnBatch::read(
        records,
        |record| word(record, 340).ok(),
        titanium_spawn,
    ))
}

/// One spawn's record.
///
/// # Errors
/// Rejects invalid identifiers and non-finite sizes.
fn titanium_spawn(record: &[u8; 385]) -> Result<SpawnState> {
    let spawn_id = u16::try_from(word(record, 340)?)?;
    ensure!(spawn_id != 0, "invalid spawn ID");
    let size = float(record, 75)?;
    ensure!(size >= 0.0, "negative spawn size");
    let name = &record[7..71];
    let end = name.iter().position(|b| *b == 0).unwrap_or(name.len());
    // Inferred: that the program takes a spawn record's motion
    // block, its forward input among it, as it does an update's
    // (checklist 6.327, which Decompile read R4 of spawn-record
    // motion answers).
    // [I] A spawn record's heading rate is not taken: only an
    // update's is read (eqgame.exe 0x451c23).
    let (position, velocity, forward, _) =
        titanium_motion(words(record, [94, 98, 102, 106, 110])?)?;
    Ok(SpawnState {
        class: Some(record[331]),
        spawn_id,
        name: String::from_utf8_lossy(between(name, 0, end)?).into_owned(),
        kind: match record[83] {
            0 => SpawnKind::Player,
            1 => SpawnKind::Npc,
            2 => SpawnKind::PlayerCorpse,
            3 => SpawnKind::NpcCorpse,
            other => SpawnKind::Unknown(other),
        },
        race: word(record, 284)?,
        gender: u32::from(record[334]),
        size,
        invisible: record[84] != 0,
        position,
        velocity,
        forward,
        // The same fields the own spawn record's are read from.
        walk_speed: speed(record, 324),
        run_speed: speed(record, 233),
        appearance: crate::appearance::titanium_spawn(record)?,
        level: record[151],
        listing: crate::listing::titanium_spawn(record)?,
        pet_owner: crate::pets::titanium_owner(record),
        hp_percent: (record[86] <= 100).then_some(record[86]),
        posture: Some(PostureState::from(u32::from(record[POSTURE_BYTE]))),
        name_parts: crate::names::titanium_spawn(record)?,
        body_type: Some(word(record, BODY_TYPE)?),
    })
}

/// Coins in each denomination.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct Coins {
    /// Platinum pieces.
    pub platinum: u32,
    /// Gold pieces.
    pub gold: u32,
    /// Silver pieces.
    pub silver: u32,
    /// Copper pieces.
    pub copper: u32,
}

impl Coins {
    /// Total value in copper pieces.
    #[must_use]
    pub fn total_copper(&self) -> u64 {
        u64::from(self.platinum) * 1000
            + u64::from(self.gold) * 100
            + u64::from(self.silver) * 10
            + u64::from(self.copper)
    }
}

/// Carried coins from the Titanium player profile.
///
/// # Errors
/// Rejects profiles with an unexpected length.
pub fn titanium_coins(profile: &[u8]) -> Result<Coins> {
    ensure!(profile.len() == 19592, "unexpected Titanium profile layout");
    Ok(Coins {
        platinum: word(profile, 4428)?,
        gold: word(profile, 4432)?,
        silver: word(profile, 4436)?,
        copper: word(profile, 4440)?,
    })
}

/// The zone of the primary bind point from the Titanium player profile:
/// the first of `binds[5]`, 20-byte records at byte 24, zone first
/// (`EQEmu`'s `titanium_structs.h` `PlayerProfile_Struct`, which its
/// Titanium translator copies unchanged).
///
/// # Errors
/// Rejects profiles with an unexpected length, and a zone past 16 bits.
pub fn titanium_bind_zone(profile: &[u8]) -> Result<u16> {
    ensure!(profile.len() == 19592, "unexpected Titanium profile layout");
    u16::try_from(word(profile, 24)?).context("Titanium bind zone out of range")
}

/// What abandoned a camp. The Titanium program says one line when standing
/// (or a stun) ends a camp and another when moving does (sitting 9p, read).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum CampEnd {
    /// The player stood up.
    Standing,
    /// The admitted player's stun interrupted preparation.
    Stunned,
    /// The player moved, or crossed a zone line.
    Moving,
    /// Ducking, a door, a pick-up or death: the program's line for these
    /// is unread (6.309). Also local loss of a waiting request's admission
    /// or movement context, with no verified client wording.
    Other,
}

/// Camp progress, distinguishing a received logout reply from local closing.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub enum CampStatus {
    /// `OP_Camp` was sent; logout follows after the preparation time.
    Preparing,
    /// The camp goes on, with this many whole seconds left before the
    /// logout: the program says so at 25, 20, 15, 10 and 5 (Titanium T18).
    Countdown {
        /// Seconds left: 25, 20, 15, 10 or 5.
        seconds_left: u8,
    },
    /// A player action, death or lost admission/movement context abandoned
    /// the attempt before logout, possibly before `OP_Camp` was submitted.
    Abandoned {
        /// What ended it.
        by: CampEnd,
    },
    /// Preparation finished and `OP_Logout` was sent.
    LoggingOut,
    /// The server's logout reply was received; character selection follows.
    Camped,
    /// The documented local logout-close deadline elapsed without a reply.
    /// Selection follows locally; server logout/cleanup is unconfirmed.
    ClosedWithoutReply,
    /// After Logout was submitted, the P99 peer explicitly closed its session
    /// without a preceding logout reply. Local selection follows; application
    /// acknowledgement and server cleanup remain unconfirmed.
    ServerClosedWithoutReply,
    /// Local validation rejected the request before transmission.
    Rejected(String),
}

/// Something a zone session lets the player do. Which ones a session offers
/// depends on the server type and on what its client generation has been
/// built for; a front end greys out or hides the rest. A server type may
/// instead leave one to the player, where its own client keeps it off: the
/// session lists it among the player's choices, and a front end offers it
/// only once the player turns it on.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
pub enum Capability {
    /// Casting memorized spells.
    Casting,
    /// Memorizing, scribing and forgetting spells.
    Spellbook,
    /// Moving and using items in the inventory and the bank.
    Inventory,
    /// Buying from and selling to merchants.
    Trading,
    /// Handing items to NPCs and trading with other players.
    Giving,
    /// Walking and running.
    Moving,
    /// Falling, which the server takes from the client.
    Falling,
    /// Choosing a target.
    Targeting,
    /// Considering and attacking.
    Combat,
    /// Looting corpses.
    Looting,
    /// Talking on chat channels and inspecting linked items.
    Talking,
    /// Camping to the character list.
    Camping,
    /// Opening doors.
    Doors,
    /// Picking up items from the ground.
    GroundItems,
    /// Crossing zone lines and being moved between zones.
    Zoning,
    /// Using abilities: kick, bash, taunt, hide, sneak, forage and the like.
    Abilities,
    /// Asking who is online.
    Who,
    /// Consenting others to players' corpses, and summoning and dragging
    /// them.
    Corpses,
    /// Commanding a pet.
    Pets,
    /// Training skills at a guildmaster.
    Training,
    /// Accepting or declining a resurrection.
    Resurrection,
    /// Reading books and notes.
    Reading,
    /// Combining in the player's own tradeskill containers.
    Tradeskills,
    /// Opening the in-game map, which a front end draws from the
    /// installation's map files.
    Map,
    /// Deleting a spell from the spellbook.
    DeletingSpells,
    /// Moving a spell to another place in the spellbook, swapping it with
    /// any spell there.
    MovingSpells,
    /// Showing what a merchant pays for an item sold to them, worked out
    /// from the item's price and the rate the merchant opened with, by the
    /// server type's rule.
    MerchantOffers,
    /// Inviting players into a group, joining or declining an invitation,
    /// leaving and disbanding.
    Grouping,
    /// Turning away from the keyboard, anonymous or roleplaying: how `/who`
    /// lists the player.
    Listing,
    /// Rolling dice: `/random`.
    Rolling,
    /// Emoting: `/emote`.
    Emoting,
    /// Taking another's target: `/assist`.
    Assisting,
    /// Inviting players into a raid, accepting or declining an invitation,
    /// and leaving; and as the raid's leader, locking it, moving members
    /// between raid groups, handing on the lead and removing members.
    Raiding,
    /// Taking the mark of a raid group's leader from a member, as a button of
    /// the Raid window does. No server type offers it yet: `EQEmu` has no
    /// handler for it.
    RaidGroupLeaders,
    /// Reporting the damage the world does to the player, which the client
    /// works out and the server takes from it: falls, and drowning, lava
    /// and freezing where the server type takes those too.
    EnvironmentalDamage,
    /// Telling the server the player bled out
    /// ([`crate::control::VitalsCommand::BledOut`]): the client's own report of
    /// a death the server leaves to it, at the HP it takes as death
    /// ([`WorldEvent::DeathThreshold`], named once the session can count
    /// what the player's items add).
    BleedingOut,
    /// Accepting or declining a sacrifice, which takes the player's life.
    Sacrifice,
    /// Accepting or declining a translocate, which moves the player.
    Translocate,
    /// Showing when the server's regeneration tick lands, learned from the
    /// packets the server sends at it ([`WorldEvent::ServerTick`]). The
    /// session sends nothing for it.
    ServerTicks,
    /// Jumping, where the client generation's notice of a jump is known and
    /// the server takes falls.
    Jumping,
    /// Showing or hiding the player's helm to others, where the client
    /// generation has the option (Titanium; the `EQMac` client has none).
    ShowingHelm,
    /// Sitting, standing and ducking, independently of locomotion.
    Posture,
    /// Consuming food and drink, including the automatic meal preference.
    Meals,
    /// Opening, closing and combining in a world container, independently
    /// of carried manual combines ([`Capability::Tradeskills`]).
    WorldContainers,
    /// Optional confirmation of Project 1999 item list checks after any required input.
    AnsweringListPolls,
    /// Explicit cancellation of an ordinary beneficial buff.
    CancellingBuffs,
    /// Opt-in gameplay departures from the official client (movement and
    /// memorization and casting options), offered only where the server type permits
    /// them; a public server lists it only while the owner tests them.
    GameplayDepartures,
    /// Firing a bow or throwing a weapon once at the current target.
    RangedCombat,
    /// Explicitly stop a Bard song on this server.
    StoppingSongs,
    /// Bounded swimming with local water collision on a supported admission.
    Swimming,
    /// The Titanium client can report drowning through environmental damage.
    Drowning,
    /// The Titanium client can report lava heat through environmental damage.
    LavaHeat,
    /// Put one verified ordinary Titanium cursor item on the ground.
    GroundDropping,
    /// Titanium's Lay on Hands and Harm Touch.
    KnightAbilities,
    /// Use disciplines: those a Titanium server lists, or on TAKP and
    /// Quarm those the class has a number for.
    UsingDisciplines,
    /// Respond to the current server dialog.
    ServerDialogs,
    /// Request and display player inspection reports.
    PlayerInspection,
    /// Asking which of the player's friends are online: `/who all friends`.
    FriendsWho,
    /// The member's side of a guild: asking for its message of the day and
    /// answering an invitation into it.
    GuildRoster,
    /// An officer's and a leader's side of a guild: inviting and removing
    /// members, setting the message of the day, handing on the lead and
    /// demoting.
    GuildManagement,
    /// Asking a banker to change the purse's and the bank's coins into the
    /// fewest coins of the largest kinds.
    BankerChange,
    /// Sharing coins with the player's group, at once (`/split`) or as they
    /// are looted (`/autosplit`).
    Splitting,
    /// Tracking's window: its list, following a spawn and stopping.
    Tracking,
    /// `EQEmu` acquire/release of a floor-supported Titanium boat; no steering.
    BoatControl,
    /// Titanium's riding wire: naming the boat underfoot, zoning with a boat
    /// the server carries on, and arriving aboard it.
    BoatRiding,
    /// Titanium's `/yell`: a call for help to the players nearby.
    Yelling,
    /// Titanium's `/stopcast`: ending one's own cast without moving. The
    /// host must refuse it for a mounted player, as the program does.
    StoppingCasts,
    /// A Rogue's poison put on the weapon from the slot it sits in
    /// ([`crate::poisons`]).
    ApplyingPoison,
    /// Keeping the character's server filters for every zone-in
    /// ([`crate::settings::SettingCommand::ServerFilters`]); every server
    /// type takes the set.
    ServerFilters,
    /// Sending a change of the server filters at once, mid-zone, where the
    /// generation's official client sends one on every change (Titanium,
    /// read in the program). Elsewhere a change waits for the next zone-in
    /// (recording checklist 6.494e).
    ServerFiltersAtOnce,
    /// Accepting or declining a challenge to a duel.
    Dueling,
    /// Asking for a last name: `/surname`
    /// ([`crate::names::NameCommand::SetSurname`]).
    Surnaming,
    /// Sending a petition to the server's staff ([`crate::reports`]).
    Petitioning,
    /// Sending a bug report ([`crate::reports`]).
    ReportingBugs,
    /// Sending feedback, where a server reads it ([`crate::reports`]).
    SendingFeedback,
    /// The chat server's channels ([`crate::chat_server`]): offered where
    /// the server type opens a chat link; whether one is up is told by
    /// [`WorldEvent::ChannelLink`].
    ChatChannels,
    /// Destroying coins from the cursor
    /// ([`crate::money::CoinCommand::Destroy`]).
    DestroyingCoins,
    /// Saying the player looks for a group, `/lfg` ([`crate::listing`]).
    LookingForGroup,
    /// A Warrior's `/shield` of another player
    /// ([`crate::combat::CombatCommand::Shield`]).
    Shielding,
    /// Asking which titles the player may choose, and choosing one or a
    /// suffix ([`crate::names::NameCommand::RequestTitles`],
    /// [`crate::names::NameCommand::SetTitle`]).
    Titling,
    /// Searching the Bazaar for traders' items, and asking how many traders
    /// and items there are ([`crate::bazaar::BazaarCommand::Search`],
    /// [`crate::bazaar::BazaarCommand::Welcome`]). No money moves.
    BazaarSearching,
    /// Browsing a trader's wares in the Bazaar, read only
    /// ([`crate::bazaar::BazaarCommand::Browse`],
    /// [`crate::bazaar::BazaarCommand::EndBrowse`]). No money moves.
    BazaarBrowsing,
    /// Saving and clearing bandolier sets
    /// ([`crate::bandolier::BandolierCommand::Save`],
    /// [`crate::bandolier::BandolierCommand::Clear`]). No swap.
    Bandoliers,
    /// Swapping to a bandolier set
    /// ([`crate::bandolier::BandolierCommand::Swap`]), on the player's own
    /// click or key only.
    BandolierSwap,
    /// Using the item a potion belt slot names
    /// ([`crate::inventory::InventoryCommand::UseBelt`]).
    UsingPotionBelt,
    /// Setting and clearing the potion belt's slots
    /// ([`crate::bandolier::BandolierCommand::SetPotion`],
    /// [`crate::bandolier::BandolierCommand::ClearPotion`]). No use from it.
    PotionBelt,
    /// Taking offered tasks, cancelling journal entries, a finished task's
    /// steps and `/tasktimers` ([`crate::tasks::offers`]).
    Tasks,
    /// Training, activating and setting the experience split of the
    /// player's AAs ([`crate::alternate_advancement::AdvancementCommand::Train`],
    /// [`crate::alternate_advancement::AdvancementCommand::Activate`],
    /// [`crate::alternate_advancement::AdvancementCommand::SetSplit`]).
    AlternateAdvancement,
    /// Asking when a discipline may next be used
    /// ([`crate::spells::CastCommand::AskDisciplineReuse`]): the bare
    /// `/disc` of `EQMac` and of a server that takes disciplines by name.
    DisciplineReuse,
    /// Titanium's `/sheathe` and `/aggressive`
    /// ([`crate::socials::SocialCommand::ToggleStance`]).
    WeaponStances,
    /// A Bard's `/melody` (read R49-33 c). The host keeps the list and
    /// presses the gems, as the program does; the session only says where
    /// the server type takes it. It sends nothing the session doesn't
    /// already take: `StopSong`, then a gem's `CastSpell`.
    Melody,
    /// The Titanium client can report Velious water's cold through
    /// environmental damage ([`crate::hazards::LiquidHazard::Cold`]).
    ColdWater,
    /// Answering another player's inspection of the player: on Titanium
    /// with the player's inspect message (the server fills the equipment),
    /// and on TAKP and Quarm with the worn items as well, which the `EQMac`
    /// program sends itself.
    InspectAnswer,
    /// `EQMac`'s `/decline` of a waiting duel challenge
    /// ([`crate::confirmations::DuelCommand::Decline`]).
    DecliningDuels,
    /// The Titanium program's gem timers for a Bard (read R49-21 c): a
    /// refresh of the Bard's own gem (`OP_MemorizeSpell` kind 3) starts no
    /// wait before the next spell, where anyone else's starts the spell's
    /// recovery. Offered with the Titanium song rules (P99 and stock
    /// `EQEmu`); the Mac-era program is unread. The host keeps the timers;
    /// the session sends nothing for it.
    BardRefreshTimers,
    /// Change the server's group, raid and guild corpse auto-consent preferences.
    CorpseAutoConsent,
    /// Stock Titanium `EQEmu` adventure and leadership purchases.
    PointPurchases,
    /// Titanium's `/rewind` ([`crate::socials::SocialCommand::Rewind`]).
    Rewinding,
    /// Titanium's `/guildwar` and `/guildpeace`
    /// ([`crate::guild::GuildCommand::DeclareWar`],
    /// [`crate::guild::GuildCommand::MakePeace`]).
    GuildWars,
    /// Titanium's `/viewpetition` and `/deletepetition` for a player who is
    /// not a GM ([`crate::reports::ReportCommand::ViewPetition`],
    /// [`crate::reports::ReportCommand::DeletePetition`]).
    PetitionQueue,
    /// Titanium's `/movelog` and `/webupdate`
    /// ([`crate::socials::SocialCommand::MoveLog`],
    /// [`crate::socials::SocialCommand::WebUpdate`]).
    ServerReports,
    /// Handling Titanium's guarded `/spellscribe` utility. This describes
    /// local guard/encoding support, not server acceptance of the request.
    SpellScribeUtility,
    /// Telling other players what the player puts on and takes off, where
    /// the client generation does (Titanium). The player's own look follows
    /// every such change too ([`WorldEvent::WearChange`]).
    TellingGear,
    /// Reporting meditation from the open spellbook.
    Meditation,
    /// Project 1999 item list status requests and manual responses.
    ItemLists,
}

impl Capability {
    /// Every capability, in order: what a session offers when its server and
    /// client generation support everything.
    pub const ALL: [Self; 105] = [
        Self::Casting,
        Self::Spellbook,
        Self::Inventory,
        Self::Trading,
        Self::Giving,
        Self::Moving,
        Self::Falling,
        Self::Targeting,
        Self::Combat,
        Self::Looting,
        Self::Talking,
        Self::Camping,
        Self::Doors,
        Self::GroundItems,
        Self::Zoning,
        Self::Abilities,
        Self::Who,
        Self::Corpses,
        Self::Pets,
        Self::Training,
        Self::Resurrection,
        Self::Reading,
        Self::Tradeskills,
        Self::Map,
        Self::DeletingSpells,
        Self::MovingSpells,
        Self::MerchantOffers,
        Self::Grouping,
        Self::Listing,
        Self::Rolling,
        Self::Emoting,
        Self::Assisting,
        Self::Raiding,
        Self::RaidGroupLeaders,
        Self::EnvironmentalDamage,
        Self::BleedingOut,
        Self::Sacrifice,
        Self::Translocate,
        Self::ServerTicks,
        Self::Jumping,
        Self::ShowingHelm,
        Self::Posture,
        Self::Meals,
        Self::WorldContainers,
        Self::AnsweringListPolls,
        Self::CancellingBuffs,
        Self::GameplayDepartures,
        Self::RangedCombat,
        Self::StoppingSongs,
        Self::Swimming,
        Self::Drowning,
        Self::LavaHeat,
        Self::GroundDropping,
        Self::KnightAbilities,
        Self::UsingDisciplines,
        Self::ServerDialogs,
        Self::PlayerInspection,
        Self::FriendsWho,
        Self::GuildRoster,
        Self::GuildManagement,
        Self::BankerChange,
        Self::Splitting,
        Self::Tracking,
        Self::BoatControl,
        Self::BoatRiding,
        Self::Yelling,
        Self::StoppingCasts,
        Self::ApplyingPoison,
        Self::ServerFilters,
        Self::ServerFiltersAtOnce,
        Self::Dueling,
        Self::Surnaming,
        Self::Petitioning,
        Self::ReportingBugs,
        Self::SendingFeedback,
        Self::ChatChannels,
        Self::DestroyingCoins,
        Self::LookingForGroup,
        Self::Shielding,
        Self::Titling,
        Self::BazaarSearching,
        Self::Tasks,
        Self::AlternateAdvancement,
        Self::BazaarBrowsing,
        Self::Bandoliers,
        Self::PotionBelt,
        Self::BandolierSwap,
        Self::UsingPotionBelt,
        Self::DisciplineReuse,
        Self::WeaponStances,
        Self::Melody,
        Self::ColdWater,
        Self::InspectAnswer,
        Self::DecliningDuels,
        Self::BardRefreshTimers,
        Self::CorpseAutoConsent,
        Self::PointPurchases,
        Self::Rewinding,
        Self::GuildWars,
        Self::PetitionQueue,
        Self::ServerReports,
        Self::SpellScribeUtility,
        Self::TellingGear,
        Self::Meditation,
        Self::ItemLists,
    ];
}

/// Which values of a hit-point report leave out the HP equipped items add,
/// which the client adds back itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum ItemHitPoints {
    /// Both leave them out: Titanium's own update, where `EQEmu` subtracts
    /// `itembonuses.HP` from each (zone/mob.cpp `Mob::SendHPUpdate`).
    LeftOut,
    /// The current leaves them out and the maximum counts them: `EQMac`'s
    /// own update, where TAKP subtracts `itembonuses.HP` from the current
    /// alone and sends the full maximum, which the official client ignores
    /// for its own HP (zone/mob.cpp `Mob::SendHPUpdate`).
    LeftOutOfCurrent,
}

/// Which of a spawn's pools a message gives.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum Pool {
    /// Mana.
    Mana,
    /// Endurance.
    Endurance,
}

/// Changes delivered to a graphical consumer, independent of its rendering engine.
///
/// Exhaustive on purpose: a front end should handle every kind of news, so a
/// new variant names itself in the consumer's build instead of falling into a
/// wildcard arm.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum WorldEvent {
    /// One received Titanium boat-control echo, without request correlation
    /// or permission to move a vessel.
    BoatControl(crate::boats::ControlBoat),
    /// A vessel's arrival and the state of its helm, as a rider is told: each for
    /// one admission.
    BoatAnswer(crate::stamp::Admitted<crate::boats::BoatAnswer>),
    /// Alternate advancement facts the session read, and a refused request: each
    /// for one admission.
    AdvancementAnswer(crate::stamp::Admitted<crate::alternate_advancement::AdvancementAnswer>),
    /// The zone's liquid hazards as revised, and a hazard the session reported:
    /// each for one admission.
    HazardAnswer(crate::stamp::Admitted<crate::hazards::HazardAnswer>),
    /// P99 spell-table facts, delivered in world/zone receive order even
    /// before profile admission. Installed definitions and provider epochs
    /// remain host-owned; unavailable updates must not fall back silently.
    SpellTable(crate::spell_tables::Event),
    /// A server spell action; icon flags do not establish an authoritative buff slot.
    SpellEffect(crate::buffs::SpellEffect),
    /// Admission buff slots; holes retain their original indexes.
    BuffSnapshot(Vec<Option<crate::buffs::Buff>>),
    /// What the player's own eyes see, for one admission.
    SightAnswer(crate::stamp::Admitted<crate::vision::SightAnswer>),
    /// A server-owned slot replacement or fade for an entity.
    Buff(crate::buffs::BuffUpdate),
    /// A spawn's buff icons, as `RoF2`'s icon messages give them (6.527).
    BuffIcons(crate::buffs::BuffIcons),
    /// Progress of an exact, admission-scoped buff cancellation selection.
    BuffCancellation(crate::buffs::cancel::Update),
    /// A name suggestion, or no suggestion when refused, malformed or timed out.
    NameSuggestion {
        /// Character list the request belongs to.
        selection_id: u64,
        /// Frontend request identity.
        request_id: u64,
        /// Suggested name; never evidence of approval or reservation.
        name: Option<String>,
    },
    /// The server's answer to a character creation request.
    CharacterCreation {
        /// Requested name.
        name: String,
        /// How the world took it; a new list follows a created character.
        outcome: crate::creation::CreationOutcome,
    },
    /// The world's short name from its log-server settings. The official client
    /// names per-character files after it, such as `UI_<character>_<short name>.ini`.
    WorldName {
        /// For example `P1999Green`.
        short_name: String,
    },
    /// The world's rules, as it lets the player log in, and on Quarm again as
    /// each zone admits them, saying whether that zone allows
    /// player-versus-player combat.
    Rules(crate::rules::WorldRules),
    /// The expansions the world lets the account play.
    Expansions(crate::rules::Expansions),
    /// The zone the player was entering is down; the attempt ends.
    ZoneUnavailable {
        /// Its short name, when the world names it.
        zone: Option<String>,
        /// Fresh interactive list identity and refused character slot, when the
        /// session restored the list on the existing world connection.
        restored_selection: Option<(u64, u8)>,
    },
    /// The world's chat server, for channels or mail, which the session
    /// does not connect to.
    ChatServer(crate::channels::ChatServer),
    /// The session told the world what machine the player entered it on,
    /// the official client's weekly [`crate::sysinfo`] report. The host
    /// keeps the time it says as the stamp the next week's gate compares
    /// against (the official client's `[Defaults] LastSysInfoDate`).
    ///
    /// [`crate::sysinfo`]: crate::sysinfo::SysInfo
    SystemInfoReported {
        /// Whole seconds since the epoch, when the report went out; what
        /// to save as the new stamp.
        at: u64,
    },
    /// The login server's worlds, for the player to choose one to play on;
    /// none has been entered yet. Only a login with no world configured
    /// lists them.
    ServerSelection {
        /// Fresh identity invalidates choices queued for an older list.
        selection_id: u64,
        /// The worlds in the login server's order.
        servers: Vec<crate::servers::ServerChoice>,
    },
    /// The login server refused the world the player chose from the list;
    /// the list stays up for another choice.
    ServerRefused {
        /// The list the refused choice was made from.
        selection_id: u64,
        /// Why, in the login server's terms.
        refusal: crate::servers::ServerRefusal,
    },
    /// Local character-deletion lifecycle and received-list observations, not an ACK.
    CharacterDeletion(crate::deletion::Update),
    /// Available characters for this world connection; no zone has been entered.
    CharacterSelection {
        /// Process-monotonic world connection generation, distinct from list identity.
        connection_id: u64,
        /// Fresh identity invalidates choices queued for an older connection.
        selection_id: u64,
        /// Occupied server slots, possibly empty on a new account.
        characters: Vec<crate::characters::CharacterChoice>,
        /// Creation offered by this server policy, scoped to this list.
        creation: Option<crate::creation::Rules>,
        /// Deletion offered by this server policy, scoped to this exact list.
        deletion: Option<crate::deletion::Rules>,
    },
    /// What became of an item use or an inventory action, for one admission.
    InventoryAnswer(crate::stamp::Admitted<crate::inventory::InventoryAnswer>),
    /// Server-defined doors and their latest action instructions.
    Doors(crate::doors::DoorUpdate),
    /// What the session tells of leaving this zone: the zone lines' destinations,
    /// a death's bind offer and the refusals, each for one admission.
    ZoningAnswer(crate::stamp::Admitted<crate::zoning::ZoningAnswer>),
    /// What became of a door request, for one admission.
    DoorAnswer(crate::stamp::Admitted<crate::doors::DoorAnswer>),
    /// Items on the ground and world containers.
    Objects(crate::objects::ObjectUpdate),
    /// What became of a request about a ground object, for one admission.
    ObjectAnswer(crate::stamp::Admitted<crate::objects::ObjectAnswer>),
    /// Received movement within this exact zone admission.
    SameZoneRelocated(crate::zoning::SameZoneRelocation),
    /// A local WLD pad snap, independent of any received move.
    LocalPadCrossed(crate::zoning::LocalPadCrossing),
    /// The pending local pad's first physics step was accepted by this
    /// movement owner, independently of any packet or server acknowledgment.
    LocalPadCompleted(crate::zoning::LocalPadCompletion),
    /// Complete indexed spellbook for the current admission.
    SpellBook(crate::spells::SpellBook),
    /// Local progress of a spellbook request, separate from server confirmation.
    BookAction(crate::spells::BookActionStatus),
    /// The player's own casting, songs and memorization as the session follows
    /// them, each for one admission.
    CastAnswer(crate::stamp::Admitted<crate::spells::CastAnswer>),
    /// Manual item list prompts and their local outcomes.
    ItemList(crate::stamp::Admitted<crate::item_list::ItemListEvent>),
    /// Local spellbook options and meditation reports for one admission.
    SpellbookAnswer(crate::stamp::Admitted<crate::spells::SpellbookAnswer>),
    /// Server-driven spell and casting state.
    Spell(crate::spells::SpellUpdate),
    /// Whether the player holds a Feign Death standing, by Move While
    /// Feigned (6.454): true once the press or a feign spell's landing
    /// leaves them standing with the feign owed a stand, false once any
    /// posture is sent or reported, or the player dies. A new zone admission
    /// starts with none held, unreported. A jump then goes without its
    /// crouch's posture reports, which would end the feign (6.599). True
    /// means the feign was pressed or landed and is held standing, not that
    /// the server's roll succeeded: the servers send nothing on success, so
    /// after a failed feign it stays true until the next posture, and a
    /// standing-still jump in that window skips its crouch's reports too
    /// (recording checklist 6.599a).
    FeignHeld(bool),
    /// Server-reported appearance posture.
    Posture {
        /// Entity whose stance changed.
        spawn_id: u16,
        /// Authoritative stance, independent of local requests.
        posture: PostureState,
    },
    /// Server inventory snapshot or incremental update.
    Inventory(crate::inventory::InventoryUpdate),
    /// The player's own movement as the session grants, sends and refuses it:
    /// each for one admission.
    MotionAnswer(crate::stamp::Admitted<crate::movement::MotionAnswer>),
    /// The local session accepted exact ready inputs and evaluated their grant,
    /// including when numeric speeds did not change. This never grants movement
    /// by itself; consumers still honor `MotionAnswer::State` and lifecycle withdrawals.
    SpeedInputsAccepted(crate::movement::SpeedInputAcceptance),
    /// Server-provided item definition for a clicked chat link.
    ItemDetails(Box<crate::items::ItemDetails>),
    /// Server death notification; consumers compare its ID with their own spawn.
    Death(crate::zoning::Death),
    /// A corpse moved, on `EQMac`: summoned, returned, a game master's
    /// `#summon`, and on Quarm all the while it is dragged.
    CorpseMoved {
        /// The corpse.
        spawn_id: u16,
        /// Where it lies now: x, y and z; the record carries no heading.
        position: [f32; 3],
    },
    /// A player became a corpse where they lie: the player, just before
    /// word of their death, and another player who leaves a corpse, which
    /// keeps their spawn ID.
    BecameCorpse {
        /// The player's spawn, now their corpse.
        spawn_id: u16,
        /// Where it lies: x, y and z; the record carries no heading.
        position: [f32; 3],
    },
    /// A transfer request is in progress; stop all old-zone input until its reply.
    ZoneTransfer(crate::zoning::ZoneOffer),
    /// What became of a target request, for one admission.
    TargetAnswer(crate::stamp::Admitted<crate::targets::TargetAnswer>),
    /// The player's target as the server set it, or none: `EQEmu` as a sense
    /// spell or a corpse locator picks a spawn, TAKP and Quarm as they refuse
    /// a mouse target, putting back the last one, and as they echo the
    /// player's clearing of it ([`crate::targets`]).
    /// This raw decoder fact has no admission identity; hosts consume the
    /// session's [`crate::targets::TargetAnswer::Changed`] projection instead.
    Target(Option<u16>),
    /// Whom the player's target targets, or no one (`EQEmu`).
    TargetOfTarget(Option<u16>),
    /// A spawn's current health percentage.
    HealthPercent {
        /// Zone-local entity identifier.
        spawn_id: u16,
        /// Validated 0..100 percentage.
        percent: u8,
    },
    /// Initial or incremental spawn batch; IDs replace existing entries.
    Spawns(Vec<SpawnState>),
    /// One texture slot of a spawn's worn gear changed, the player's own included.
    WearChange(crate::appearance::WearChange),
    /// Server invisibility appearance changed. The actor's code is separate from observer sight.
    Visibility {
        /// Zone-local entity identifier.
        spawn_id: u16,
        /// The raw value in its own dialect.
        state: crate::vision::Invisibility,
    },
    /// A change in how a spawn shows that lasts, such as its size or light,
    /// or that the host hears once, such as an area's regeneration.
    Appearance {
        /// Zone-local entity identifier.
        spawn_id: u16,
        /// What changed.
        change: crate::appearance::AppearanceChange,
    },
    /// A spawn's face or hair changed: on Titanium, named, as `EQEmu` sends
    /// a face change as an illusion of race -1; on `EQMac`, unnamed, as TAKP
    /// and Quarm relay a player's own change to the whole zone.
    FaceChanged {
        /// Whose face it is, where the record names them.
        spawn_id: Option<u16>,
        /// The face and hair.
        features: crate::appearance::Features,
        /// Both eyes' colors, where the record has them (`EQMac`).
        eye_colors: Option<[u8; 2]>,
    },
    /// An effect the server plays: on a spawn, on the player's screen, as a
    /// sound or as a projectile's flight. The session's spawn table keeps
    /// none.
    Effect(crate::effects::Effect),
    /// A decoded popup window the server opens on the player's screen.
    Popup(crate::popups::Popup),
    /// The active, admission-scoped dialog the host may present.
    PopupOpened(crate::popups::PopupOffer),
    /// A popup the player's answer closed, for one admission.
    PopupAnswer(crate::stamp::Admitted<crate::popups::PopupAnswer>),
    /// Large text the server shows across the player's screen, for quests,
    /// bots and the world's broadcasts ([`crate::popups`]).
    Marquee(crate::popups::Marquee),
    /// A change in how `/who` lists a player.
    Listing {
        /// Zone-local entity identifier.
        spawn_id: u16,
        /// What changed.
        change: crate::listing::ListingChange,
    },
    /// Guild names by number, from the world or a guild member's zone.
    GuildNames(Vec<(u32, String)>),
    /// A spawn's new name: on Titanium, an NPC's corpse taking the server's
    /// name and the temporary names and renames of game masters, quests and
    /// pets' owners; on `EQMac`, a game master's renaming of a player, which
    /// after TAKP's and Quarm's `#set name` gives the new name as both.
    Renamed {
        /// Whose name it was. The record names no spawn: the session names
        /// it before anyone hears it, from the spawn with the old name, or
        /// the NPC corpse whose name the server's rule makes the new one
        /// ([`corpse_name`]); None where neither is in the zone.
        spawn_id: Option<u16>,
        /// The name before.
        old_name: String,
        /// The new name.
        new_name: String,
    },
    /// A character's last name changed; the session's spawn table keeps it
    /// for the spawn of that name.
    LastName {
        /// The character, by the name they spawned with.
        name: String,
        /// The new last name; empty when it was taken away.
        last_name: String,
    },
    /// The titles the player may choose, as the server listed them in
    /// answer to [`crate::names::NameCommand::RequestTitles`]
    /// (`names::title_list`).
    TitleList(Vec<crate::names::TitleChoice>),
    /// What the server says of the player's Bazaar search
    /// ([`crate::bazaar::BazaarCommand::Search`],
    /// [`crate::bazaar::BazaarCommand::Welcome`]), of a browse of a
    /// trader ([`crate::bazaar::BazaarCommand::Browse`]), and of
    /// other players' trader signs.
    Bazaar(crate::bazaar::BazaarEvent),
    /// The player's four bandolier sets, as the profile at admission keeps
    /// them; each `None` where it is empty
    /// ([`crate::bandolier::titanium_profile`]).
    Bandoliers(Box<[Option<crate::bandolier::BandolierSet>; crate::bandolier::SETS]>),
    /// The player's four potion belt slots, as the profile at admission
    /// keeps them; each `None` where it is empty.
    PotionBelt(Box<[Option<crate::bandolier::BeltItem>; crate::bandolier::BELT_SLOTS]>),
    /// The profile's sets and belt could not be read at this admission:
    /// they are unknown until the next, and the session changes neither.
    BandoliersUnknown,
    /// A bandolier or potion belt request the session refused, for one admission.
    BandolierAnswer(crate::stamp::Admitted<crate::bandolier::BandolierAnswer>),
    /// A bazaar request the session refused, for one admission.
    BazaarAnswer(crate::stamp::Admitted<crate::bazaar::BazaarAnswer>),
    /// The server's answer to the player's `/surname`
    /// (`OP_Surname`'s reply): whether it took the surname, and
    /// the surname as it took it or refused it. Where taken, the zone's
    /// [`WorldEvent::LastName`] changes the name the spawns carry.
    SurnameAnswer {
        /// Whether the server took it.
        accepted: bool,
        /// The surname the answer names.
        last_name: String,
    },
    /// The player has newly earned titles to choose from
    /// ([`crate::names`]).
    NewTitles,
    /// A character's title or suffix changed ([`crate::names`]); the
    /// session's spawn table keeps it.
    TitleChanged {
        /// Whose, by spawn ID.
        spawn_id: u16,
        /// What changed.
        change: crate::names::TitleChange,
    },
    /// Current mana on protocols without a combined endurance update.
    Mana(u32),
    /// An entity left the zone or was removed.
    Despawn(u16),
    /// A fully admitted zone session and its initial player state.
    Entered {
        /// What this session lets the player do; front ends grey out or hide
        /// the rest.
        capabilities: Vec<Capability>,
        /// What this session leaves to the player, none of it among
        /// `capabilities`: the server's own client keeps it off, so a front
        /// end offers it only once the player turns it on.
        choices: Vec<Capability>,
        /// Unique connection identifier, never reused after reconnect.
        session_id: u64,
        /// Zone asset short name.
        zone: String,
        /// The zone's number, from the player's profile: some of the
        /// program's rules, such as which doors a player stands on, name
        /// zones by it. 0 where the stream predates it.
        #[serde(default)]
        zone_id: u16,
        /// Initial character state.
        player: Box<PlayerState>,
        /// The zone's far clip distance. The official client draws and targets
        /// nothing past it, and servers log targets beyond it as possible cheats.
        /// None when the dialect has not reported it.
        far_clip: Option<f32>,
        /// The server, whose rules ([`Server::rules`](crate::server_rules::Server::rules))
        /// hold until the next admission. It is the one the host's
        /// configuration chose.
        server: crate::server_rules::Server,
    },
    /// Canonical session receipt-time carrier state, generated from the
    /// ordinary spawn events; no opcode of its own.
    Carriers(Vec<crate::movement::CarrierUpdate>),
    /// Server-reported position, including corrections for the local player.
    Position {
        /// Spawn identifier.
        spawn_id: u16,
        /// Authoritative position.
        position: Position,
        /// Motion at this report, in EQ units per second along X, Y and Z; zero
        /// when standing still or not reported. Clients carry it forward until
        /// the next report, as the official client does.
        velocity: [f32; 3],
        /// The spawn's forward input at this report, as the generation's
        /// program adds it along the heading each tick (see
        /// [`carry`](crate::movement::carry)); `EQMac` sends it in tenths, and
        /// Titanium as its animation value, in fortieths.
        forward: f32,
        /// How fast the heading was changing at this report, in heading
        /// units per second, signed; zero where the generation's report
        /// carries none. Clients turn the spawn by it until the next report.
        turn: f32,
    },
    /// Current/max HP received from the server.
    HitPoints {
        /// Spawn identifier.
        spawn_id: u16,
        /// Current HP; negative while dying, or below what equipped items add
        /// when those are left out.
        current: i32,
        /// Maximum HP, never negative.
        maximum: i32,
        /// Which values leave out the HP equipped items add.
        items: ItemHitPoints,
    },
    /// Current mana and endurance; maxima remain unknown.
    Resources {
        /// Current mana.
        mana: u32,
        /// Current endurance.
        endurance: u32,
    },
    /// A spawn's mana or endurance with its maximum, as `RoF2`'s pool
    /// updates give it (6.538).
    ResourcePool {
        /// Zone-local entity identifier: the player, or another player the
        /// player holds on an extended target, whose exact values the
        /// server sends then.
        spawn_id: u16,
        /// Which pool.
        pool: Pool,
        /// The current value, as sent. It can stand above the maximum in
        /// the instant a maximum drops, and a host must not assume
        /// otherwise; the reader does not clamp it.
        current: u32,
        /// The maximum, as sent.
        maximum: u32,
    },
    /// A spawn's mana or endurance as a percent, as `RoF2`'s group and raid
    /// updates give it (6.538).
    ResourcePercent {
        /// Zone-local entity identifier.
        spawn_id: u16,
        /// Which pool.
        pool: Pool,
        /// The server's own rounded 0..100 percentage, validated.
        percent: u8,
    },
    /// Experience progress within this level, on the Titanium 0..330 scale.
    Experience(u32),
    /// Own-character level record, including experience within the new level.
    /// The `EQMac` session applies only rises, as its program does.
    Level {
        /// New server level.
        current: u8,
        /// Previous server level; `EQMac` sends the prior high-water level,
        /// which need not be the immediately preceding character level.
        previous: u8,
        /// Experience within the level, normally on the 0..330 scale.
        /// `EQMac` retains the dword as sent, without clamping it.
        experience: u32,
    },
    /// The server's assessment of a considered entity.
    Consideration(crate::combat::Consideration),
    /// What became of a combat request, for one admission.
    CombatAnswer(crate::stamp::Admitted<crate::combat::CombatAnswer>),
    /// Camp progress for the current admission.
    Camp(CampStatus),
    /// Carried coins, from admission or a server money update.
    Coins(Coins),
    /// The purse when it is in doubt, auto-split as set, and a refused coin
    /// request: each for one admission.
    CoinAnswer(crate::stamp::Admitted<crate::money::CoinAnswer>),
    /// The coins outside the purse: from the profile at admission, and after
    /// every change the session makes or hears of (the purse's own changes
    /// come as [`WorldEvent::Coins`]).
    CoinsElsewhere {
        /// On the cursor.
        cursor: Coins,
        /// In the bank.
        bank: Coins,
        /// In the open give or trade window, put there by the player.
        given: Coins,
        /// In the trade, put there by the other player.
        offered: Coins,
    },
    /// A banker changed the purse's and the bank's coins into the fewest
    /// coins of the largest kinds, and says how both now stand. The session
    /// follows it with [`WorldEvent::Coins`] and
    /// [`WorldEvent::CoinsElsewhere`] as it keeps them.
    CoinsChanged(crate::banker::Changed),
    /// The server's answer to the player's Begging or Pick Pockets
    /// (Titanium). The host prints its line
    /// ([`AskAnswer::line`](crate::abilities::AskAnswer::line)); the
    /// session adds its coins to the purse, as the program does, and follows
    /// with [`WorldEvent::Coins`].
    AskAnswered(crate::abilities::AskAnswer),
    /// Tracking's list, following and its lines (Titanium).
    Tracking(crate::tracking::TrackingUpdate),
    /// Whether looted coins are shared with the group, as the profile says
    /// at admission.
    AutoSplit(bool),
    /// The three corpse auto-consent flags in the received Titanium profile.
    CorpseAutoConsent([Option<bool>; 3]),
    /// What became of a point purchase, for one admission.
    PurchaseAnswer(crate::stamp::Admitted<crate::purchases::PurchaseAnswer>),
    /// A corpse consent the session sent, or a corpse request it refused, for one
    /// admission.
    CorpseAnswer(crate::stamp::Admitted<crate::corpses::CorpseAnswer>),
    /// `/played`'s fields as each Titanium profile gives them (read R49-8 a,
    /// checklist 6.490b).
    PlayedTime(crate::played::PlayedTime),
    /// The zone of the player's primary bind point, as each zone-in's
    /// profile says it (checklist 6.524). The server sends no change when a
    /// bind lands mid-session, so it is believed current only from one
    /// profile to the next (inferred, pending R49-6m).
    BoundIn {
        /// The bind point's zone number; 0 where the profile says 0.
        zone_id: u16,
    },
    /// A guild request the session refused, for one admission.
    GuildAnswer(crate::stamp::Admitted<crate::guild::GuildAnswer>),
    /// What a quest or a task gives the player: coins the server added to
    /// the purse with no money update, and the experience and items it gave,
    /// which come with messages of their own.
    Reward(crate::rewards::Reward),
    /// The sound the official client plays for a quest's `ding`
    /// ([`Sound::Ding`](crate::rewards::Sound::Ding)).
    Ding,
    /// What became of a loot request, for one admission.
    LootAnswer(crate::stamp::Admitted<crate::loot::LootAnswer>),
    /// Corpse loot session changes.
    Loot(crate::loot::LootUpdate),
    /// Merchant window changes.
    Merchant(crate::merchant::MerchantUpdate),
    /// A merchant request that was refused or went unanswered, for one admission.
    MerchantAnswer(crate::stamp::Admitted<crate::merchant::MerchantAnswer>),
    /// Give and trade window changes.
    Exchange(crate::exchange::ExchangeUpdate),
    /// A trade request the session refused, for one admission.
    TradeAnswer(crate::stamp::Admitted<crate::exchange::TradeAnswer>),
    /// How fed and watered the player is, from the profile and the
    /// server's updates.
    Nourishment(crate::food::Nourishment),
    /// The player turned hungry or thirsty with nothing in the inventory
    /// the session eats or drinks on its own.
    NothingToEat {
        /// Why a hungry player went without food.
        food: Option<crate::food::Shortage>,
        /// Why a thirsty player went without drink.
        water: Option<crate::food::Shortage>,
    },
    /// A request to eat or drink the session refused, for one admission.
    FoodAnswer(crate::stamp::Admitted<crate::food::FoodAnswer>),
    /// The server's answer to a poison put on ([`crate::poisons`]): where it
    /// sat and whether it took. The server's own inventory record removes
    /// it. The program says 0x3269 when it took, else 0x326a, in colour
    /// 0x10e (read R49-1 d).
    PoisonAnswered(crate::poisons::PoisonAnswer),
    /// How applying a poison began, was interrupted or was refused, for one
    /// admission.
    PoisoningAnswer(crate::stamp::Admitted<crate::poisons::PoisoningAnswer>),
    /// A bind the program refuses, for one admission.
    BindAnswer(crate::stamp::Admitted<crate::binding::BindAnswer>),
    /// What the chat server told about its channels
    /// ([`crate::chat_server`]).
    Channel(crate::chat_server::ChannelEvent),
    /// The chat server link came up or ended.
    ChannelLink(crate::chat_server::ChannelLink),
    /// The task journal, offers and history as the server tells them, and a
    /// refused task request: each for one admission.
    TaskAnswer(crate::stamp::Admitted<crate::tasks::TaskAnswer>),
    /// A chat line or channel request the session did not send, for one admission.
    ChatAnswer(crate::stamp::Admitted<crate::chat::ChatAnswer>),
    /// An ability the player used, or one the session refused, for one admission.
    AbilityAnswer(crate::stamp::Admitted<crate::abilities::AbilityAnswer>),
    /// The abilities this server type offers, as the zone admits the player;
    /// a host greys the rest, which the session refuses.
    AbilitiesOffered(Vec<crate::abilities::Ability>),
    /// The HP at or below which this server type leaves the player's death
    /// to the client, as the zone admits the player; named only where the
    /// session takes that report: it offers [`Capability::BleedingOut`] and
    /// counts what the player's items add on this server type. A host whose
    /// own HP, with what equipped items add, reaches it on the server's
    /// report, with no death named for the player, reports the death
    /// ([`crate::control::VitalsCommand::BledOut`]); with no threshold named,
    /// a host asks for none.
    DeathThreshold(i32),
    /// A bandaging started or ended.
    BindWound(crate::bind_wound::BindWoundUpdate),
    /// The world's answer to `/who all`.
    WhoList(crate::who::WhoList),
    /// The time of day, as a zone admits the player and whenever it is
    /// changed; between those it runs on its own.
    TimeOfDay(crate::clock::GameTime),
    /// How the zone's sky and fog look: right after the admission, and again
    /// whenever the server sends the zone's header anew, as GM commands and
    /// quests that change the zone do.
    Sky(crate::clock::ZoneSky),
    /// What the zone's header says of it beyond its name and sky, at the same
    /// times as [`WorldEvent::Sky`].
    ZoneDescription(crate::zones::ZoneDescription),
    /// The zone's weather, once the player is in the zone and whenever it
    /// changes.
    Weather(crate::clock::Weather),
    /// The server's regeneration tick landed just now, as the packets it
    /// sends at the tick show; the next lands one period after it, and up
    /// to the slip later. Nothing is known of the tick in a new zone until
    /// the first, as the server starts it again there.
    ServerTick(crate::ticks::Cadence),
    /// A consent to drag a player's corpses given or taken back, told to
    /// the owner and to the one consented.
    Consent(crate::corpses::Consent),
    /// A spawn became someone's pet, as a charm takes hold, or no one's, as
    /// it breaks.
    PetOwner {
        /// The spawn.
        spawn_id: u16,
        /// Its new owner's spawn, if any.
        owner: Option<u16>,
    },
    /// The player's own pet as the session knows it, and a refused pet order:
    /// each for one admission.
    PetAnswer(crate::stamp::Admitted<crate::pets::PetAnswer>),
    /// The player's pet's buffs.
    PetBuffs(crate::pets::PetBuffs),
    /// Training at a guildmaster opened, took a practice or ended.
    Training(crate::training::TrainingUpdate),
    /// A training request the session refused, for one admission.
    TrainingAnswer(crate::stamp::Admitted<crate::training::TrainingAnswer>),
    /// How many practice points the player has left.
    PracticePoints(u32),
    /// A resurrection was cast on the player's corpse; the player may accept
    /// or decline it.
    Resurrection(crate::confirmations::ConsentOffer<crate::resurrection::ResurrectionOffer>),
    /// An answer to a resurrection, sacrifice, translocation or duel offer that
    /// the session refused, for one admission.
    OfferAnswer(crate::stamp::Admitted<crate::confirmations::OfferAnswer>),
    /// A raw decoded sacrifice observation. The session must register it
    /// before the player can answer its admission-scoped question.
    SacrificeOffer(crate::confirmations::SacrificeOffer),
    /// The session's admission-scoped invitation to answer this sacrifice.
    /// A raw decoded offer alone is not an answerable question.
    SacrificeQuestion(crate::confirmations::ConsentOffer<crate::confirmations::SacrificeOffer>),
    /// A translocate was cast on the player; the player may accept, going
    /// where it takes them, or decline it.
    TranslocateOffer(crate::confirmations::ConsentOffer<crate::confirmations::TranslocateOffer>),
    /// This offer is no longer answerable in the session.
    ConsentClosed {
        /// The exact offer that closed.
        id: crate::confirmations::ConsentId,
        /// Why the session closed it.
        closure: crate::confirmations::ConsentClosure,
    },
    /// News of groups: the server's word (an invitation, an answer to the
    /// player's, who joined or left, the group's members and leader, or its
    /// end) and the requests the session sent for the player.
    Group(crate::group::GroupUpdate),
    /// A group request the session refused, for one admission.
    GroupAnswer(crate::stamp::Admitted<crate::group::GroupAnswer>),
    /// The player's listing as asked and as set, or a refused change, for one
    /// admission.
    ListingAnswer(crate::stamp::Admitted<crate::listing::ListingAnswer>),
    /// The character's server filters were kept: every later zone-in sends
    /// them. `sent` says whether they also went to the zone at once; when
    /// not, they wait for the next zone-in.
    ServerFiltersKept {
        /// Admission from the request; none at the character list.
        session_id: Option<u64>,
        /// Whether the zone was sent them now.
        sent: bool,
    },
    /// A server filter change was not kept, and why; the prior set stands.
    ServerFiltersRefused {
        /// Admission from the request; none at the character list.
        session_id: Option<u64>,
        /// Why not.
        reason: String,
    },
    /// A die the server rolled for a player near the player, the player
    /// among them.
    Roll(crate::socials::Roll),
    /// The server's answer to the player's assist: the target to take.
    Assisted(crate::socials::Assisted),
    /// A player near the player yelled for help ([`crate::socials`]).
    YellForHelp {
        /// Who yelled.
        spawn_id: u16,
    },
    /// A voice macro another player spoke to the player, their group or
    /// their raid ([`crate::socials`]).
    VoiceMacro(crate::socials::VoiceMacro),
    /// Another player asks to inspect the player: the server passes the
    /// request on for the player's client to answer.
    InspectRequest {
        /// The player who was inspected.
        target_id: u16,
        /// Who asks, as their client names them.
        inspector_id: u16,
    },
    /// Who inspected the player, and a refused inspection: each for one admission.
    InspectionAnswer(crate::stamp::Admitted<crate::inspection::InspectionAnswer>),
    /// A decoded Titanium inspection response.
    InspectAnswer(crate::inspection::Inspection),
    /// A received response matched to the host's current inspection request.
    PlayerInspection(crate::inspection::PlayerInspection),
    /// News of a duel: a challenge or its acceptance, its start, or a
    /// client turning it down ([`crate::socials`]). Where the server type
    /// answers duels, a challenge also comes as a [`WorldEvent::DuelOffer`].
    Duel(crate::socials::DuelUpdate),
    /// A challenge to a duel the player may accept or decline, once.
    DuelOffer(crate::socials::DuelQuestion),
    /// What a Titanium duel means to the player, as the official program
    /// words it (R49-6 a, e, h); the session tells it.
    DuelNews(crate::socials::DuelNews),
    /// News of the player's guild ([`crate::guild`]). The session keeps no
    /// roster.
    Guild(crate::guild::GuildUpdate),
    /// News of the guild bank ([`crate::guild_bank`]): a slot seen or
    /// emptied, an answer to a request, or the player's banker flag. A
    /// host's view is the slots seen since it entered the guild hall, never
    /// complete. Nothing in the session acts on it.
    GuildBank(crate::guild_bank::GuildBankUpdate),
    /// What a game master or the world tells the zone of a player: a kick,
    /// a kill, or the player made to look like an NPC; or, to a game
    /// master, a petition in the queue ([`crate::gm`]). Nothing acts on
    /// one yet.
    Gm(crate::gm::GmNotice),
    /// News of raids: the server's word (an invitation, the raid's leader
    /// and members, who left, the player's end in it) and the requests the
    /// session sent or answered for the player.
    Raid(crate::raid::RaidUpdate),
    /// Unattributed server geometry received in this admission only. No target,
    /// request identity, ACK or movement authority is carried by this event.
    FindGeometry(crate::stamp::Admitted<crate::raid::find_pc::Geometry>),
    /// A raid request was not sent, and why.
    RaidRefused(crate::stamp::Admitted<crate::raid::RaidRefusal>),
    /// A report that was sent or refused, for one admission.
    ReportAnswer(crate::stamp::Admitted<crate::reports::ReportAnswer>),
    /// A social request the session refused, for one admission.
    SocialAnswer(crate::stamp::Admitted<crate::socials::SocialAnswer>),
    /// A book's or note's text, to read.
    BookText(crate::books::BookText),
    /// A request to read the session refused, for one admission.
    ReadAnswer(crate::stamp::Admitted<crate::books::ReadAnswer>),
    /// A tradeskill combine started, or the server judged it.
    Combine(crate::tradeskills::CombineUpdate),
    /// A combine the session refused, for one admission.
    CombineAnswer(crate::stamp::Admitted<crate::tradeskills::CombineAnswer>),
    /// A melee, skill or spell damage record for any nearby entities.
    Damage(crate::combat::Damage),
    /// A one-shot motion for a nearby spawn, the player's own included, such
    /// as a swing as an attack goes out.
    Animation(crate::combat::Animation),
    /// A raw own-player stun duration, or received zero (`None`). Zero is
    /// not a portable release rule; see [`crate::control::stun`].
    Stun(Option<std::time::Duration>),
    /// The player's own stun and consciousness as the session follows them, each
    /// for one admission.
    ControlAnswer(crate::stamp::Admitted<crate::control::ControlAnswer>),
    /// A player's charm takes hold or ends, or the server gives a player
    /// back the control it took for a charm or a fear.
    Charm(crate::control::Charm),
    /// `EQMac`'s servers took the player's control (true), for a charm, a
    /// fear or link death, or gave it back (false). `EQEmu` says the same
    /// to Titanium with the player's own posture: [`PostureState::Frozen`],
    /// then the posture they had.
    Controlled(bool),
    /// The player, a warrior, went berserk (true) or calmed down (false).
    /// `EQMac`'s servers say so; stock `EQEmu` never does to Titanium, whose
    /// program knows the pair.
    Berserk(bool),
    /// The server spun the player around: `Mob::Spin`'s record, which
    /// `EQEmu` and TAKP send only from quests
    /// ([`Action::Spin`](crate::buffs::Action::Spin)).
    Spun,
    /// The server ended the player's hiding and sneaking. `EQEmu` sends it
    /// only to a hidden player and ends the hiding once the client answers
    /// ([`crate::abilities::titanium_unhide`]); TAKP and Quarm end both
    /// before they send it.
    HideAndSneakEnded,
    /// The active Titanium profile's utility guard became unknown after a
    /// recognized own-player aggregate. This does not confirm replacement
    /// spawn/profile creation; only a new decoded snapshot restores it.
    ProfileTypeInvalidated(crate::stamp::Admitted<u32>),
    /// Own-character skill update; unknown skill IDs remain available to consumers.
    Skill {
        /// Protocol skill index (22 is dual wield); from
        /// [`LANGUAGE_SKILLS`] on, a language's.
        skill_id: u32,
        /// New server skill value.
        value: u32,
    },
    /// A word on a spawn's base stat, as the Titanium program reads it
    /// ([`crate::stats`], read R49-6f). `EQEmu`'s own 141-byte form is
    /// unreadable here, as it is to the program, and counted as a gap.
    StatsChanged(crate::stats::StatIncrease),
    /// A skill's button is ready again, by the servers' number for the
    /// skill: `EQMac`'s servers' word, before the official client's own
    /// wait ends ([`crate::abilities::eqmac_reset_skill`]).
    SkillReady(u32),
    /// The complete `EQMac` skill reset, including unknown timer values.
    /// A zero timer is also emitted as `SkillReady`; nonzero timers do not
    /// release recovery because their units and meaning are not established.
    SkillReset(crate::abilities::eqmac::SkillReset),
    /// The disciplines the player knows, by spell ID, in the list's 100
    /// slots, 0 for an empty one: `EQEmu`'s list once the zone has admitted
    /// a player who knows any, and as it changes ([`crate::disciplines`]).
    Disciplines(Vec<u32>),
    /// A discipline reuse timer as the server set it. `EQEmu`'s copies at
    /// zone-in of timers 11 to 19 carry its other reuse timers
    /// ([`crate::disciplines`]).
    DisciplineReuse(crate::disciplines::Reuse),
    /// When a knight's ability can be used again, for one admission.
    KnightAnswer(crate::stamp::Admitted<crate::knights::KnightAnswer>),
    /// A reuse timer a group of spells shares, as the server set it.
    LinkedReuse(crate::disciplines::Reuse),
    /// `EQMac`'s servers: the discipline the player began, by the servers'
    /// number for it, or none as it ends.
    Discipline(Option<u8>),
    /// The player's running discipline as admitted, for one admission.
    DisciplineAnswer(crate::stamp::Admitted<crate::disciplines::DisciplineAnswer>),
    /// How the requests of one kind that wait for the server's answer stand,
    /// for one admission: told when it changes.
    RequestWait(crate::stamp::Admitted<crate::waits::RequestWait>),
}

/// A profile heading on the 0..512 scale live movement uses. Project 1999 saves
/// headings on a 256-unit revolution (verified against the matching official
/// client profile and position sample); stock `EQEmu` saves the 512-unit heading
/// itself (`m_pp.heading = m_Position.w`).
#[must_use]
pub fn profile_heading(raw: f32, revolution: f32) -> f32 {
    (raw * 512.0 / revolution).rem_euclid(512.0)
}

/// Where the Titanium profile lists the player's languages
/// (`MAX_PP_LANGUAGE`, 28).
const TITANIUM_LANGUAGES: std::ops::Range<usize> = 13084..13112;
/// Where the Titanium profile lists the disciplines the player knows.
const TITANIUM_DISCIPLINES: std::ops::Range<usize> = 5508..5908;

/// Decode the profile and validated, decrypted own-spawn record. `revolution`
/// is the profile's heading scale, see [`profile_heading`].
///
/// # Errors
/// Rejects wrong layouts and non-finite coordinates or speeds.
pub fn titanium_player(profile: &[u8], spawn: &[u8], revolution: f32) -> Result<PlayerState> {
    ensure!(
        profile.len() == 19592 && spawn.len() == 385,
        "unexpected Titanium player layout"
    );
    let position = Position {
        x: float(profile, 13116)?,
        y: float(profile, 13120)?,
        z: float(profile, 13124)?,
        heading: profile_heading(float(profile, 13128)?, revolution),
    };
    let spawn_id = u16::try_from(word(spawn, 340)?)?;
    ensure!(spawn_id != 0, "invalid own-spawn ID");
    let size = float(spawn, 75)?;
    let walk_speed = float(spawn, 324)?;
    let run_speed = float(spawn, 233)?;
    ensure!(
        size >= 0.0 && walk_speed >= 0.0 && run_speed >= 0.0,
        "invalid spawn dimensions or speeds"
    );
    Ok(PlayerState {
        name: String::from_utf8_lossy(until_nul(between(profile, 12940, 13004)?)).into_owned(),
        titanium_environment: Some(crate::hazards::titanium_environment(profile)?),
        titanium_profile_type: Some(word(profile, 12852)?),
        // These offsets include the profile's four-byte checksum.
        titanium_profile_expansions: Some(crate::rules::Expansions(word(profile, 13240)?)),
        titanium_aa_game_master: Some(byte(profile, 13054)? != 0),
        base_attributes: Some(BaseAttributes {
            strength: i32::try_from(word(profile, 2236)?)?,
            stamina: i32::try_from(word(profile, 2240)?)?,
            charisma: i32::try_from(word(profile, 2244)?)?,
            dexterity: i32::try_from(word(profile, 2248)?)?,
            intelligence: i32::try_from(word(profile, 2252)?)?,
            agility: i32::try_from(word(profile, 2256)?)?,
            wisdom: i32::try_from(word(profile, 2260)?)?,
        }),
        spawn_id,
        race: word(profile, 8)?,
        class: Some(word(profile, 12)?).filter(|value| (1..=16).contains(value)),
        deity: Some(word(profile, 124)?).filter(|value| *value != 0),
        skills: Some(
            (0..100)
                .map(|index| word(profile, 4460 + index * 4))
                .collect::<Result<_, _>>()?,
        ),
        practice_points: Some(word(profile, 2224)?),
        languages: Some(
            between(profile, TITANIUM_LANGUAGES.start, TITANIUM_LANGUAGES.end)?.to_vec(),
        ),
        intoxication: Some(word(profile, 128)?),
        disciplines: Some(crate::disciplines::titanium_list(between(
            profile,
            TITANIUM_DISCIPLINES.start,
            TITANIUM_DISCIPLINES.end,
        )?)?),
        gender: word(profile, 4)?,
        level: byte(profile, 20)?,
        position,
        mana: word(profile, 2228)?,
        endurance: Some(word(profile, 6148)?),
        spell_refresh_ms: Some(words(
            profile,
            std::array::from_fn(|index| 132 + index * 4),
        )?),
        memorized_spells: std::array::from_fn(|index| {
            let id = word(profile, 4360 + index * 4).ok()?;
            (id != u32::MAX && id != 0xffff && id != 0).then_some(id)
        }),
        size,
        walk_speed,
        run_speed,
        hp_percent: (byte(spawn, 86)? <= 100).then_some(byte(spawn, 86)?),
        posture: Some(PostureState::from(u32::from(byte(spawn, POSTURE_BYTE)?))),
        appearance: crate::appearance::titanium_spawn(spawn)?,
        listing: crate::listing::titanium_own(profile, spawn)?,
        name_parts: crate::names::titanium_spawn(spawn)?,
    })
}

/// Reads the far clip distance (`maxclip`) from a Titanium zone header
/// (`OP_NewZone`), a float at offset 516; None when missing or not positive.
#[must_use]
pub fn titanium_far_clip(new_zone: &[u8]) -> Option<f32> {
    let bytes = new_zone.get(516..520)?;
    let value = f32::from_le_bytes(bytes.try_into().ok()?);
    (value.is_finite() && value > 0.0).then_some(value)
}

/// Reads the far clip distance from an `EQMac` zone header (572 bytes), a
/// float at offset 512; None for another length, or when not positive.
#[must_use]
pub fn eqmac_far_clip(new_zone: &[u8]) -> Option<f32> {
    if new_zone.len() != crate::zones::EQMAC_HEADER_LENGTH {
        return None;
    }
    let value = crate::read::float(new_zone, 512).ok()?;
    (value.is_finite() && value > 0.0).then_some(value)
}

/// Reads the world's short name from a Titanium log-server settings body
/// (`OP_LogServer`), which carries it NUL-terminated in 32 bytes at offset 32.
///
/// # Errors
/// Rejects truncated bodies and names that are empty or not plain ASCII.
pub fn titanium_world_name(body: &[u8]) -> Result<String> {
    let field = body.get(32..64).context("truncated log-server settings")?;
    let name = until_nul(field);
    ensure!(
        !name.is_empty() && name.iter().all(u8::is_ascii_graphic),
        "invalid world short name"
    );
    Ok(String::from_utf8_lossy(name).into_owned())
}

/// Decode supported ongoing state updates. Unknown opcodes remain available to other codecs.
///
/// # Errors
/// Rejects truncated recognized packets rather than indexing arbitrary bytes.
pub fn titanium_update(opcode: u16, body: &[u8]) -> Result<Option<WorldEvent>> {
    if let Some(event) = titanium_views(opcode, body)? {
        return Ok(Some(event));
    }
    Ok(Some(match opcode {
        0x6a53 => WorldEvent::Buff(crate::buffs::titanium_update(body)?),
        0x6d44 => level_update(body)?,
        0x6a93 => {
            ensure!(body.len() == 8, "invalid skill update length");
            WorldEvent::Skill {
                skill_id: word(body, 0)?,
                value: word(body, 4)?,
            }
        }
        0x667c => WorldEvent::ItemDetails(Box::new(crate::items::response(body)?)),
        0x3397 if body.get(..4) == Some(&[0, 0, 0, 0]) => {
            WorldEvent::ItemDetails(Box::new(crate::items::response(body)?))
        }
        0x6160 => WorldEvent::Death(crate::zoning::death(body)?),
        crate::combat::CONSIDER_OPCODE => {
            WorldEvent::Consideration(crate::combat::consideration(body)?)
        }
        crate::combat::DAMAGE_OPCODE => WorldEvent::Damage(crate::combat::damage(body)?),
        crate::combat::ANIMATION_OPCODE => WorldEvent::Animation(crate::combat::animation(body)?),
        crate::food::STAMINA_OPCODE => {
            WorldEvent::Nourishment(crate::food::decode(opcode, body)?.unwrap_or_default())
        }
        crate::who::RESPONSE_OPCODE => WorldEvent::WhoList(crate::who::decode(body)?),
        crate::clock::TIME_OPCODE => WorldEvent::TimeOfDay(crate::clock::decode(body)?),
        crate::corpses::CONSENT_RESPONSE_OPCODE => {
            WorldEvent::Consent(crate::corpses::decode_consent(body)?)
        }
        crate::pets::BUFFS_OPCODE => WorldEvent::PetBuffs(crate::pets::decode_buffs(body)?),
        crate::listing::LOOKING_OPCODE => {
            let (spawn_id, change) = crate::listing::looking(body)?;
            WorldEvent::Listing { spawn_id, change }
        }
        crate::listing::GUILDS_OPCODE => {
            WorldEvent::GuildNames(crate::listing::titanium_guilds(body)?)
        }
        0x0695 => {
            ensure!(
                body.len() == 3 && byte(body, 2)? <= 100,
                "invalid entity health update"
            );
            WorldEvent::HealthPercent {
                spawn_id: half(body, 0)?,
                percent: byte(body, 2)?,
            }
        }
        0x55bc => {
            ensure!(body.len() == 4, "invalid despawn length");
            WorldEvent::Despawn(u16::try_from(word(body, 0)?)?)
        }
        0x14cb => titanium_position(body)?,
        0x3a2b => p99_compact_position(body)?,
        0x3bcf => {
            ensure!(body.len() == 10, "invalid hit-point update length");
            // Both fields are signed: the server sends only the player's own HP,
            // less what equipped items add, so the current value is negative while
            // dying and also while below that item bonus.
            let [current, maximum] = [signed_word(body, 0)?, signed_word(body, 4)?];
            ensure!(maximum >= 0, "negative maximum hit points");
            WorldEvent::HitPoints {
                current,
                maximum,
                spawn_id: half(body, 8)?,
                items: ItemHitPoints::LeftOut,
            }
        }
        0x4839 => {
            ensure!(body.len() >= 16, "truncated mana update");
            WorldEvent::Resources {
                mana: word(body, 0)?,
                endurance: word(body, 4)?,
            }
        }
        0x267c => WorldEvent::Coins(money_update(body)?),
        crate::banker::CHANGE_OPCODE => WorldEvent::CoinsChanged(crate::banker::decode(body)?),
        crate::tracking::LIST_OPCODE => WorldEvent::Tracking(crate::tracking::titanium_news(body)),
        crate::abilities::BEGGING_OPCODE | crate::abilities::PICK_POCKET_OPCODE => {
            return Ok(
                crate::abilities::titanium_answer(opcode, body)?.map(WorldEvent::AskAnswered)
            );
        }
        0x5ecd => experience_update(body)?,
        crate::control::TITANIUM_BERSERK_START_OPCODE => WorldEvent::Berserk(true),
        crate::control::TITANIUM_BERSERK_END_OPCODE => WorldEvent::Berserk(false),
        _ => return Ok(None),
    }))
}

/// Decodes `LevelUpdate_Struct` (12 bytes): the new level, the old one and
/// the experience, the same bytes on every generation stock `EQEmu` sends
/// it unencoded (Titanium and `RoF2`).
///
/// # Errors
/// Rejects any length but 12, and a level that is zero or past 255.
pub(crate) fn level_update(body: &[u8]) -> Result<WorldEvent> {
    ensure!(body.len() == 12, "invalid level update length");
    let current = u8::try_from(word(body, 0)?)?;
    let previous = u8::try_from(word(body, 4)?)?;
    ensure!(current != 0 && previous != 0, "invalid zero level");
    Ok(WorldEvent::Level {
        current,
        previous,
        experience: word(body, 8)?.min(330),
    })
}

/// TAKP's same 12-byte level record. The Mac handler (0x4e06ef) keeps the
/// experience dword as sent; `previous` is the server's prior high-water
/// level, not necessarily the character's immediately preceding level.
/// Level bounds remain this library's choice instead of the program's byte cast.
pub(crate) fn eqmac_level_update(body: &[u8]) -> Result<WorldEvent> {
    let mut event = level_update(body)?;
    if let WorldEvent::Level { experience, .. } = &mut event {
        *experience = word(body, 8)?;
    }
    Ok(event)
}

/// Decodes `ExpUpdate_Struct`: the experience within the level, on the
/// 0 to 330 scale, the same bytes on every generation stock `EQEmu` sends
/// it unencoded (Titanium and `RoF2`).
///
/// # Errors
/// Rejects a body shorter than 8 bytes.
pub(crate) fn experience_update(body: &[u8]) -> Result<WorldEvent> {
    ensure!(body.len() >= 8, "truncated experience update");
    Ok(WorldEvent::Experience(word(body, 0)?.min(330)))
}

/// How spawns look and their names, effects, popups and marquees, stuns
/// and charms, the end of hiding, a quest's word on the player's stats,
/// disciplines and reuse timers, the target the server sets, rewards,
/// sacrifices and translocates, a player becoming a corpse, doors, ground
/// objects, loot, merchant, exchange, training, resurrection, group, dice,
/// assist, other players' yells, voice macros, inspect requests and duels,
/// guild, game master, raid, book, combine, bandaging, chat server, weather
/// and inventory packets, each owned by its codec.
#[allow(clippy::too_many_lines, reason = "one branch per codec")]
fn titanium_views(opcode: u16, body: &[u8]) -> Result<Option<WorldEvent>> {
    match opcode {
        crate::poisons::TITANIUM_OPCODE => {
            return Ok(Some(WorldEvent::PoisonAnswered(
                crate::poisons::titanium_answer(body)?,
            )));
        }
        crate::boats::TITANIUM_OPCODE => {
            return Ok(Some(WorldEvent::BoatControl(
                crate::boats::ControlBoat::titanium(body)?,
            )));
        }
        crate::rewards::SOUND_OPCODE => {
            return Ok(Some(match crate::rewards::titanium_sound(body)? {
                crate::rewards::Sound::Reward(reward) => WorldEvent::Reward(reward),
                crate::rewards::Sound::Ding => WorldEvent::Ding,
            }));
        }
        crate::rewards::CASH_REWARD_OPCODE => {
            return Ok(Some(WorldEvent::Reward(crate::rewards::cash_reward(body)?)));
        }
        crate::control::STUN_OPCODE => {
            return Ok(Some(WorldEvent::Stun(crate::control::stun(body)?)));
        }
        crate::stats::INCREASE_STATS_OPCODE => {
            return Ok(Some(WorldEvent::StatsChanged(
                crate::stats::titanium_increase(body)?,
            )));
        }
        crate::abilities::CANCEL_SNEAK_HIDE_OPCODE => {
            ensure!(body.is_empty(), "invalid hide end length");
            return Ok(Some(WorldEvent::HideAndSneakEnded));
        }
        crate::targets::TARGET_COMMAND_OPCODE => {
            return Ok(Some(WorldEvent::Target(crate::targets::titanium_target(
                body,
            )?)));
        }
        crate::targets::TARGET_OF_TARGET_OPCODE => {
            return Ok(Some(WorldEvent::TargetOfTarget(
                crate::targets::titanium_target(body)?,
            )));
        }
        crate::control::CHARM_OPCODE => {
            return Ok(Some(WorldEvent::Charm(crate::control::titanium_charm(
                body,
            )?)));
        }
        crate::corpses::BECOME_CORPSE_OPCODE => {
            let (spawn_id, position) = crate::corpses::became_corpse(body)?;
            return Ok(Some(WorldEvent::BecameCorpse { spawn_id, position }));
        }
        crate::confirmations::SACRIFICE_OPCODE => {
            return Ok(Some(WorldEvent::SacrificeOffer(
                crate::confirmations::sacrifice(body)?,
            )));
        }
        _ => (),
    }
    Ok(
        if let Some(event) = crate::appearance::titanium(opcode, body)? {
            Some(event)
        } else if let Some(event) = crate::names::titanium(opcode, body)? {
            Some(event)
        } else if let Some(effect) = crate::effects::titanium(opcode, body)? {
            Some(WorldEvent::Effect(effect))
        } else if let Some(event) = crate::popups::titanium(opcode, body)? {
            Some(event)
        } else if let Some(event) = crate::disciplines::titanium(opcode, body)? {
            Some(event)
        } else if let Some(update) = crate::doors::decode(opcode, body)? {
            Some(WorldEvent::Doors(update))
        } else if let Some(update) = crate::objects::decode(opcode, body)? {
            Some(WorldEvent::Objects(update))
        } else if let Some(update) = crate::loot::decode(opcode, body)? {
            Some(WorldEvent::Loot(update))
        } else if let Some(update) = crate::merchant::decode(opcode, body)? {
            Some(WorldEvent::Merchant(update))
        } else if let Some(update) = crate::exchange::decode(opcode, body)? {
            Some(WorldEvent::Exchange(update))
        } else if let Some(update) = crate::training::decode(opcode, body)? {
            Some(WorldEvent::Training(update))
        } else if let Some(update) = crate::group::decode(opcode, body)? {
            Some(WorldEvent::Group(update))
        } else if let Some(roll) = crate::socials::decode_roll(opcode, body)? {
            Some(WorldEvent::Roll(roll))
        } else if let Some(answer) = crate::socials::decode_assist(opcode, body)? {
            Some(WorldEvent::Assisted(answer))
        } else if let Some(event) = crate::socials::titanium(opcode, body)? {
            Some(event)
        } else if let Some(update) = crate::guild::titanium(opcode, body)? {
            Some(WorldEvent::Guild(update))
        } else if let Some(update) = crate::guild_bank::titanium(opcode, body)? {
            Some(WorldEvent::GuildBank(update))
        } else if let Some(notice) = crate::gm::titanium(opcode, body)? {
            Some(WorldEvent::Gm(notice))
        } else if let Some(update) = crate::raid::decode(opcode, body)? {
            Some(WorldEvent::Raid(update))
        } else if let Some(text) = crate::books::decode(opcode, body)? {
            Some(WorldEvent::BookText(text))
        } else if let Some(update) = crate::tradeskills::decode(opcode, body)? {
            Some(WorldEvent::Combine(update))
        } else if let Some(update) = crate::bind_wound::decode(opcode, body)? {
            Some(WorldEvent::BindWound(update))
        } else if let Some(offer) = crate::channels::titanium(opcode, body)? {
            Some(WorldEvent::ChatServer(offer))
        } else if let Some(weather) = crate::clock::titanium_weather(opcode, body)? {
            Some(WorldEvent::Weather(weather))
        } else {
            crate::inventory::decode(opcode, body)?.map(WorldEvent::Inventory)
        },
    )
}

/// `OP_MoneyUpdate`: carried coins after a purchase, sale or loot.
pub(crate) fn money_update(body: &[u8]) -> Result<Coins> {
    ensure!(body.len() == 16, "invalid money update length");
    let coin = |offset: usize| -> Result<u32> { Ok(u32::try_from(signed_word(body, offset)?)?) };
    Ok(Coins {
        platinum: coin(0)?,
        gold: coin(4)?,
        silver: coin(8)?,
        copper: coin(12)?,
    })
}

/// EQ units per second for one unit of a Titanium motion delta: the program
/// reads each as 1/64 of a unit per 50 ms (Titanium read R2 of 10-31, the
/// decoder 0x465304, 0x645ef8), so 20 / 64 a second.
pub(crate) const DELTA_UNITS_PER_SECOND: f32 = 20.0 / 64.0;

/// The Titanium program's forward input for one unit of a report's
/// animation value: 1/40 (Titanium read R2 of 10-31, 0x641094).
pub(crate) const ANIMATION_INPUT: f32 = 0.025;

/// EQ units per second for one unit of a moving spawn's animation value, which
/// is its speed: `EQEmu` moves NPCs `speed * 0.4 * 1.45` units per second
/// (`zone/mob_movement_manager.cpp`), and P99's recorded NPCs match (0.57).
/// A spawn record's walk or run speed is a speed value over 40 (`EQEmu`'s
/// `Mob::Mob` in `zone/mob.cpp`), so it moves 40 times this a second.
pub const ANIMATION_UNITS_PER_SECOND: f32 = 0.4 * 1.45;

/// A server position update for another spawn.
fn titanium_position(body: &[u8]) -> Result<WorldEvent> {
    ensure!(body.len() == 22, "invalid server position length");
    let (position, velocity, forward, turn) = titanium_motion(words(body, [2, 6, 10, 14, 18])?)?;
    Ok(WorldEvent::Position {
        spawn_id: half(body, 0)?,
        position,
        velocity,
        forward,
        turn,
    })
}

/// A Titanium position block: five words with the position, heading, animation
/// and motion deltas, as in server position updates and spawn records. Gives
/// the position, the velocity in EQ units per second from the deltas, and the
/// forward input from the animation, as the program's decoder writes them
/// (Titanium read R2 of 10-31, 0x465304). Newer `EQEmu` servers send no
/// deltas, and their spawns move on their input alone. Last is the heading
/// rate in heading units per second: the signed low ten bits of the first
/// word, which the program stores as twentieths for each 50 ms
/// (`eqgame.exe` 0x4653cc). The receiver clears it for one paired pattern,
/// both it and the animation raw 66 (0x451b82); \[I\] what else that
/// branch means is unread, and the rest of the record is kept here.
fn titanium_motion(words: [u32; 5]) -> Result<(Position, [f32; 3], f32, f32)> {
    let position = Position {
        x: signed_position(words[0] >> 10),
        y: signed_position(words[1]),
        z: signed_position(words[2]),
        heading: f32::from(u16::try_from((words[3] >> 13) & 0xfff)?) / 4.0,
    };
    let deltas = [
        signed_bits(words[3], 0, 13),
        signed_bits(words[2], 19, 13),
        signed_bits(words[4], 0, 13),
    ];
    let animation = signed_bits(words[1], 19, 10);
    let turn = match signed_bits(words[0], 0, 10) {
        66 if animation == 66 => 0,
        turn => turn,
    };
    Ok((
        position,
        deltas.map(|delta| f32::from(delta) * DELTA_UNITS_PER_SECOND),
        f32::from(animation) * ANIMATION_INPUT,
        f32::from(turn),
    ))
}

/// A two's complement bitfield of at most 16 bits.
fn signed_bits(value: u32, shift: u32, width: u32) -> i16 {
    let bits = (value >> shift) & ((1 << width) - 1);
    let value = i32::try_from(bits).expect("masked to 16 bits")
        - if bits >> (width - 1) == 1 {
            1 << width
        } else {
            0
        };
    i16::try_from(value).expect("a 16-bit field fits i16")
}

/// P99 only (absent from `EQEmu`'s Titanium table): a spawn's position and
/// heading with no motion, as when it stops walking. Its 80 bits hold Y, Z and
/// X as 19-bit fixed-point values, then the heading at bit 64. Checked against
/// official-client recordings: after a standing update it repeats that position
/// exactly.
fn p99_compact_position(body: &[u8]) -> Result<WorldEvent> {
    ensure!(body.len() == 12, "invalid compact position length");
    let mut bits = [0; 16];
    bits[..10].copy_from_slice(rest(body, 2)?);
    let bits = u128::from_le_bytes(bits);
    // Truncation keeps the low 32 bits, which hold each 19-bit field.
    #[allow(clippy::cast_possible_truncation)]
    let field = |shift: u32| (bits >> shift) as u32;
    Ok(WorldEvent::Position {
        spawn_id: half(body, 0)?,
        position: Position {
            x: signed_position(field(38)),
            y: signed_position(field(0)),
            z: signed_position(field(19)),
            heading: f32::from(u16::try_from(field(64) & 0xfff)?) / 4.0,
        },
        velocity: [0.0; 3],
        forward: 0.0,
        turn: 0.0,
    })
}

/// A signed 19-bit position field in eighths of a unit, from the low bits
/// of `value`.
#[allow(clippy::cast_possible_wrap, clippy::cast_precision_loss)]
pub(crate) fn signed_position(value: u32) -> f32 {
    (((value & 0x7ffff) << 13) as i32 >> 13) as f32 / 8.0
}
pub(crate) fn until_nul(bytes: &[u8]) -> &[u8] {
    crate::read::until_nul(bytes)
}
/// A spawn record's speed field, or zero for one that is not a finite,
/// non-negative number, so a bad speed costs the spawn only its speed.
fn speed(record: &[u8], offset: usize) -> f32 {
    float(record, offset)
        .ok()
        .filter(|speed| *speed >= 0.0)
        .unwrap_or(0.0)
}

fn float(bytes: &[u8], offset: usize) -> Result<f32> {
    let value = crate::read::float(bytes, offset)?;
    ensure!(value.is_finite(), "non-finite world field");
    Ok(value)
}

#[cfg(test)]
mod tests;
