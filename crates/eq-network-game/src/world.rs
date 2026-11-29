//! Typed, credential-free world state decoded from Titanium zone packets.

use anyhow::{ensure, Context, Result};
use serde::Serialize;

/// Server appearance stance, distinct from one-shot animation IDs.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum PostureState {
    /// Normal upright stance.
    Standing,
    /// Animation frozen by the server.
    Frozen,
    /// Kneeling to loot.
    Looting,
    /// Seated stance.
    Sitting,
    /// Crouched stance.
    Ducking,
    /// Prone stance, which does not by itself establish death.
    Lying,
    /// Unsupported server posture, preserving its wire value.
    Unknown(u32),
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
/// client generation's rule. On Titanium servers it is `EQEmu`'s
/// `Corpse::CalcCorpseName` form: the living name without its digits, then
/// `'s corpse` for a player's or `` `s_corpse `` for anything else's, then the
/// spawn ID, within 63 characters. That the official client shows the same
/// name is inferred. None where a generation's rule is not checked: `EqMac`
/// until it is seen on TAKP, and `RoF2`.
#[must_use]
pub fn corpse_name(
    dialect: crate::GameDialect,
    living: &str,
    kind: SpawnKind,
    spawn_id: u16,
) -> Option<String> {
    match dialect {
        crate::GameDialect::Titanium => {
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
        crate::GameDialect::EqMac | crate::GameDialect::Rof2 => None,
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

/// Decode a decrypted Titanium spawn batch, without accepting partial records.
///
/// # Errors
/// Rejects malformed lengths, invalid identifiers, and non-finite sizes.
pub fn titanium_spawns(body: &[u8]) -> Result<Vec<SpawnState>> {
    ensure!(
        body.len().is_multiple_of(385) && body.len() / 385 <= 4096,
        "invalid Titanium spawn batch length"
    );
    body.as_chunks::<385>()
        .0
        .iter()
        .map(|record| {
            let spawn_id = u16::try_from(word(record, 340))?;
            ensure!(spawn_id != 0, "invalid spawn ID");
            let size = float(record, 75)?;
            ensure!(size >= 0.0, "negative spawn size");
            let name = &record[7..71];
            let end = name.iter().position(|b| *b == 0).unwrap_or(name.len());
            // Inferred: that the program takes a spawn record's motion
            // block, its forward input among it, as it does an update's
            // (checklist 6.327, which Decompile read R4 of spawn-record
            // motion answers).
            let (position, velocity, forward) =
                titanium_motion([94, 98, 102, 106, 110].map(|at| word(record, at)))?;
            Ok(SpawnState {
                class: Some(record[331]),
                spawn_id,
                name: String::from_utf8_lossy(&name[..end]).into_owned(),
                kind: match record[83] {
                    0 => SpawnKind::Player,
                    1 => SpawnKind::Npc,
                    2 => SpawnKind::PlayerCorpse,
                    3 => SpawnKind::NpcCorpse,
                    other => SpawnKind::Unknown(other),
                },
                race: word(record, 284),
                gender: u32::from(record[334]),
                size,
                invisible: record[84] != 0,
                position,
                velocity,
                forward,
                // The same fields the own spawn record's are read from.
                walk_speed: speed(record, 324),
                run_speed: speed(record, 233),
                appearance: crate::appearance::titanium_spawn(record),
                level: record[151],
                listing: crate::listing::titanium_spawn(record),
                pet_owner: crate::pets::titanium_owner(record),
                hp_percent: (record[86] <= 100).then_some(record[86]),
                posture: Some(PostureState::from(u32::from(record[POSTURE_BYTE]))),
                name_parts: crate::names::titanium_spawn(record),
                body_type: Some(word(record, BODY_TYPE)),
            })
        })
        .collect()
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
        platinum: word(profile, 4428),
        gold: word(profile, 4432),
        silver: word(profile, 4436),
        copper: word(profile, 4440),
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
    u16::try_from(word(profile, 24)).context("Titanium bind zone out of range")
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
    /// ([`crate::command::GameCommand::BledOut`]): the client's own report of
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
    /// Opt-in automatic P99 list presence replies, independently of joining.
    AnsweringListPolls,
    /// Explicit cancellation of an ordinary beneficial buff.
    CancellingBuffs,
    /// Opt-in gameplay departures from the official client (movement and
    /// memorization options), offered only where the server type permits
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
    /// ([`crate::command::GameCommand::SetServerFilters`]); every server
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
    /// ([`crate::command::GameCommand::Surname`]).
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
    /// ([`crate::command::GameCommand::DestroyCoins`]).
    DestroyingCoins,
    /// Saying the player looks for a group, `/lfg` ([`crate::listing`]).
    LookingForGroup,
    /// A Warrior's `/shield` of another player
    /// ([`crate::command::GameCommand::Shield`]).
    Shielding,
    /// Asking which titles the player may choose, and choosing one or a
    /// suffix ([`crate::command::GameCommand::RequestTitles`],
    /// [`crate::command::GameCommand::SetTitle`]).
    Titling,
    /// Searching the Bazaar for traders' items, and asking how many traders
    /// and items there are ([`crate::command::GameCommand::BazaarSearch`],
    /// [`crate::command::GameCommand::BazaarWelcome`]). No money moves.
    BazaarSearching,
    /// Browsing a trader's wares in the Bazaar, read only
    /// ([`crate::command::GameCommand::BrowseTrader`],
    /// [`crate::command::GameCommand::EndBrowse`]). No money moves.
    BazaarBrowsing,
    /// Saving and clearing bandolier sets
    /// ([`crate::command::GameCommand::SaveBandolier`],
    /// [`crate::command::GameCommand::ClearBandolier`]). No swap.
    Bandoliers,
    /// Swapping to a bandolier set
    /// ([`crate::command::GameCommand::SwapBandolier`]), on the player's own
    /// click or key only.
    BandolierSwap,
    /// Using the item a potion belt slot names
    /// ([`crate::command::GameCommand::UseBeltItem`]).
    UsingPotionBelt,
    /// Setting and clearing the potion belt's slots
    /// ([`crate::command::GameCommand::SetPotionBelt`],
    /// [`crate::command::GameCommand::ClearPotionBelt`]). No use from it.
    PotionBelt,
    /// Taking offered tasks, cancelling journal entries, a finished task's
    /// steps and `/tasktimers` ([`crate::tasks::offers`]).
    Tasks,
    /// Training, activating and setting the experience split of the
    /// player's AAs ([`crate::command::GameCommand::TrainAlternateAdvancement`],
    /// [`crate::command::GameCommand::ActivateAlternateAdvancement`],
    /// [`crate::command::GameCommand::SetAlternateAdvancementSplit`]).
    AlternateAdvancement,
    /// Asking when a discipline may next be used
    /// ([`crate::command::GameCommand::AskDisciplineReuse`]): `EQMac`'s
    /// bare `/disc`.
    DisciplineReuse,
    /// Titanium's `/sheathe` and `/aggressive`
    /// ([`crate::command::GameCommand::ToggleStance`]).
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
    /// ([`crate::command::GameCommand::DeclineDuel`]).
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
}

impl Capability {
    /// Every capability, in order: what a session offers when its server and
    /// client generation support everything.
    pub const ALL: [Self; 97] = [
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
    /// How the player arrives aboard the vehicle the profile names,
    /// scoped to its zone admission.
    Arrival {
        /// The admission it belongs to.
        session_id: u64,
        /// The step reached.
        arrival: crate::boats::riders::Arrival,
    },
    /// Correlated boat control knowledge, scoped to its zone admission.
    BoatControlState {
        /// Admission whose control owner produced this state.
        session_id: u64,
        /// Explicit pending, acquired or unconfirmed state.
        state: crate::boats::ControlState,
    },
    /// Received AA environmental inputs belonging only to this admission.
    AlternateAdvancement {
        /// Admission that received the profile/definition/update.
        session_id: u64,
        /// Ordered read-only facts or withdrawals, not a complete-table assertion.
        updates: Vec<crate::alternate_advancement::Update>,
    },
    /// The worker has delivered its changed inputs for a liquid sample.
    LiquidHazardRevision {
        /// The admission whose inputs changed.
        session_id: u64,
        /// Opaque revision to echo when reporting the sample.
        revision: u64,
    },
    /// The session sent a report of damage the world did to the player, as
    /// the server type takes it. The Titanium program prints its own line
    /// for each such report (read R49-3 e), so a front end can too.
    HazardReported {
        /// The admission that sent the report.
        session_id: u64,
        /// What did the damage.
        hazard: crate::hazards::Hazard,
        /// The amount reported.
        amount: u32,
        /// Whether the damage record followed the report (Titanium's falls,
        /// drowning, lava and cold, R49-3a). `EQEmu` echoes the record to
        /// its sender for every type but a fall.
        record: bool,
    },
    /// P99 spell-table facts, delivered in world/zone receive order even
    /// before profile admission. Installed definitions and provider epochs
    /// remain host-owned; unavailable updates must not fall back silently.
    SpellTable(crate::spell_tables::Event),
    /// A server spell action; icon flags do not establish an authoritative buff slot.
    SpellEffect(crate::buffs::SpellEffect),
    /// Admission buff slots; holes retain their original indexes.
    BuffSnapshot(Vec<Option<crate::buffs::Buff>>),
    /// Worker projection of received own buffs using the host's effective Titanium spell data.
    ObserverSight {
        /// Admission that supplied the buffs.
        session_id: u64,
        /// Whether a known active effect grants ordinary see-invisibility.
        sees_invisible: bool,
    },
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
    /// Local item-use validation/submission result, not proof that its effect landed.
    ItemUseAction {
        /// Admission from the request.
        session_id: u64,
        /// Caller-generated correlation ID.
        request_id: u64,
        /// None means transport submission succeeded; otherwise a local rejection.
        error: Option<String>,
        /// The installed client's own line for a rejection (`eqstr_us.txt`),
        /// where the program says one.
        string_id: Option<u32>,
    },
    /// Server-defined doors and their latest action instructions.
    Doors(crate::doors::DoorUpdate),
    /// Received destination zones by authored boundary reference. Replaces the
    /// previous mapping; an unreadable or empty table supplies an empty map.
    ZoneLineZones {
        /// Admission owning the received table.
        session_id: u64,
        /// Boundary reference to destination zone ID, never local source geometry.
        zones: std::collections::BTreeMap<u32, u16>,
    },
    /// Result of validating/submitting a door request, not proof that the door opened.
    DoorAction {
        /// Current admission.
        session_id: u64,
        /// Requested door identifier.
        door_id: u8,
        /// Local rejection; None means submission to transport succeeded.
        error: Option<String>,
        /// The program's string for the rejection, where it says one: 1462
        /// for a door out of reach ([`crate::doors::OutOfReach`]).
        string_id: Option<u32>,
    },
    /// Items on the ground and world containers.
    Objects(crate::objects::ObjectUpdate),
    /// Result of validating/submitting a pickup, not proof that the item was taken.
    ObjectAction {
        /// Current admission.
        session_id: u64,
        /// Requested object.
        drop_id: u32,
        /// Local rejection; None means submission to transport succeeded.
        error: Option<String>,
    },
    /// A boundary request failed local admission or destination validation.
    ZoneLineRejected {
        /// Admission that submitted the request.
        session_id: u64,
        /// Credential-free reason for the rejection.
        reason: String,
    },
    /// Received movement within this exact zone admission.
    SameZoneRelocated(crate::zoning::SameZoneRelocation),
    /// A local WLD pad snap, independent of any received move.
    LocalPadCrossed(crate::zoning::LocalPadCrossing),
    /// The pending local pad's first physics step was accepted by this
    /// movement owner, independently of any packet or server acknowledgment.
    LocalPadCompleted(crate::zoning::LocalPadCompletion),
    /// A local pad first-step completion was refused; it cannot settle
    /// another crossing or completion in the same admission.
    LocalPadRefused {
        /// Current zone admission.
        session_id: u64,
        /// The completion revision that was refused.
        revision: u64,
        /// Local validation reason, not a server reply.
        reason: String,
    },
    /// Complete indexed spellbook for the current admission.
    SpellBook(crate::spells::SpellBook),
    /// Local progress of a spellbook request, separate from server confirmation.
    BookAction(crate::spells::BookActionStatus),
    /// Local worker-owned memorization gauge, not a server result.
    MemorizationProgress {
        /// Admission owning this preparation.
        session_id: u64,
        /// Actual countdown snapshot; None ends or cancels preparation.
        progress: Option<crate::spells::MemorizationProgress>,
    },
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
    /// Local transport submission awaiting acknowledgement; never implies casting began.
    CastPending {
        /// Zone admission that owns this request.
        session_id: u64,
        /// Pending spell, or None before the answering spell update.
        /// Own death clears the hold as part of the death event.
        spell_id: Option<u32>,
        /// The submitted gem, when this is a gem cast. Item/ability casts
        /// and clear notices carry None; consumers must not infer a gem
        /// merely because its spell matches an item effect.
        gem: Option<u8>,
    },
    /// A submitted cast received no matching update during the local acknowledgement wait.
    CastRequestUnconfirmed {
        /// Zone admission that owns the request.
        session_id: u64,
        /// Spell named by the unanswered request.
        spell_id: u32,
    },
    /// Local request context for the following compatible own `SpellUpdate::Began`.
    /// The received start may use the provider's known spell alias.
    CastLateBegin {
        /// Zone admission that owns the cast.
        session_id: u64,
        /// Spell of the latest unanswered submission, before any retry.
        requested_spell: u32,
    },
    /// A different own cast began while a song stop was pending.
    /// Discard this hold before applying the new start.
    CastSuperseded {
        /// Zone admission that owns the hold.
        session_id: u64,
        /// Spell that was held before the new start.
        spell_id: u32,
    },
    /// The local `EQEmu` song stop has no matching server confirmation.
    SongStopUnconfirmed {
        /// Zone admission that owns the request.
        session_id: u64,
        /// The cast released locally, or None if there was no cast to release.
        spell_id: Option<u32>,
    },
    /// Whether the player, a Bard, is singing a song under the Titanium
    /// program's rules (read R49-21), each time it changes: its spell, or
    /// None once it ends. While one is sung, the session holds nothing
    /// because of it and a gem cast stops it instead (see API-CONTRACT.md),
    /// so a host's own gates can follow. Each admission starts with none;
    /// the Mac-era server types never send it.
    Singing {
        /// Zone admission whose song it is.
        session_id: u64,
        /// The song's spell, or None when no song is sung.
        spell_id: Option<u32>,
    },
    /// A Bard's song stopped under the Titanium program's rules (read
    /// R49-21): the player's stop (`StopSong`, `/stopcast`, a gem click
    /// while singing, a forget's answer) or the server's cast update ending
    /// it. `string_id` is the line the program prints at the stop, 0x318f;
    /// the host shows it under its Bard songs filter. A gem click that stops
    /// the song gets this and no `CastRejected`. The Mac-era server types
    /// never send it.
    SongStopped {
        /// Zone admission whose song it was.
        session_id: u64,
        /// The song's spell.
        spell_id: u32,
        /// The program's line for the stop.
        string_id: u32,
    },
    /// A cast request failed local validation; existing cast state is unchanged.
    CastRejected {
        /// Admission identifier from the rejected request.
        session_id: u64,
        /// Spell requested by the caller.
        spell_id: u32,
        /// Human-readable local rejection reason.
        reason: String,
        /// The installed client's own line for the refusal (`eqstr_us.txt`),
        /// where the program says one.
        string_id: Option<u32>,
    },
    /// Result of local validation and transport submission, not a server acknowledgment.
    InventoryAction {
        /// Admission identifier from the request.
        session_id: u64,
        /// Inventory revision the request referenced.
        revision: u64,
        /// Local projection identity echoed from the request, never a wire ACK.
        sequence: Option<crate::inventory::MoveSequence>,
        /// The worker's post-send prediction, applied exactly once by the host.
        /// None on refusal. This replaces a separate Inventory prediction event.
        update: Option<crate::inventory::InventoryUpdate>,
        /// Validation failure; None means the request was handed to transport.
        error: Option<String>,
    },
    /// Server inventory snapshot or incremental update.
    Inventory(crate::inventory::InventoryUpdate),
    /// Recalculate host-owned inputs after admission or an authoritative change.
    /// Reports for any older revision are refused, even in the same admission.
    SpeedInputsRequired {
        /// Current zone admission.
        session_id: u64,
        /// Opaque revision to echo in `GameCommand::SpeedInputs`.
        revision: u64,
    },
    /// The local session accepted exact ready inputs and evaluated their grant,
    /// including when numeric speeds did not change. This never grants movement
    /// by itself; consumers still honor `MotionState` and lifecycle withdrawals.
    SpeedInputsAccepted(crate::movement::SpeedInputAcceptance),
    /// Local session movement gate; None clears pending input and disables walking.
    MotionState {
        /// Current zone admission.
        session_id: u64,
        /// Calibrated forward world units per second, if movement is enabled.
        units_per_second: Option<f32>,
        /// Independently calibrated backward speed; None disables backing up.
        backward_units_per_second: Option<f32>,
        /// Optional separately calibrated walking speed.
        walk_units_per_second: Option<f32>,
        /// Optional separately calibrated sideways speed; with
        /// `strafe_walk_units_per_second`, the rate running.
        strafe_units_per_second: Option<f32>,
        /// The sideways speed with walking selected, where it is slower
        /// (`movement::StrafeCalibration::walk_units_per_second`); None
        /// strafes at `strafe_units_per_second` either way.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        strafe_walk_units_per_second: Option<f32>,
        /// Backing up in water, in the land's units per second before the
        /// water's share applies
        /// (`movement::MotionCalibration::swim_backward_units_per_second`):
        /// 0 backs up not at all. None backs up in water as any swim stroke.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        swim_backward_units_per_second: Option<f32>,
        /// Swimming as the generation's program moves it
        /// (`movement::MotionCalibration::swim`): the swimmer's inputs and
        /// the zone's water set. None swims at the conservative 3-axis rate.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        swim: Option<crate::movement::SwimCalibration>,
        /// Lateral rates while longitudinal input is active.
        #[serde(skip_serializing_if = "crate::movement::DiagonalRates::is_unavailable")]
        diagonal: crate::movement::DiagonalRates,
        /// Whether this server's session accepts `MovementMode::Fall` samples.
        falls: bool,
        /// The share of the generation's jump speed a jump starts with now:
        /// the health and weight factor that also slows running
        /// (`movement::Speeds::jump_factor`); 1 where the session does not
        /// work speeds out itself.
        #[serde(default = "crate::movement::full_jump")]
        jump_factor: f32,
    },
    /// The worker's local result for a movement sample. Accepted samples may
    /// be held for pacing or left unchanged by the update gate.
    MotionSent {
        /// Current zone admission.
        session_id: u64,
        /// Original process-local request stamp, omitted from serialized logs.
        #[serde(skip)]
        created: std::time::Instant,
        /// Position accepted by local motion validation; after a refusal, the last
        /// accepted one.
        position: Position,
        /// Why the worker refused the sample. None means locally accepted.
        refused: Option<String>,
    },
    /// Process-local owned swim continuity, queued after its correction or
    /// local movement result. It is not a server acknowledgment.
    SwimState {
        /// Current admission.
        session_id: u64,
        /// Exact accepted position associated with this receipt.
        position: Position,
        /// Matching local proposal, absent for a real reset/grant observation.
        #[serde(skip)]
        created: Option<std::time::Instant>,
        /// Opaque state receipt, absent when continuity was withdrawn.
        #[serde(skip)]
        basis: Option<crate::movement::SwimBasis>,
    },
    /// The worker discarded a movement request without publishing a position.
    MotionRefused {
        /// Admission named by the original request.
        session_id: u64,
        /// Process-local request stamp, omitted from serialized logs.
        #[serde(skip)]
        created: std::time::Instant,
        /// Why the request was refused.
        reason: String,
    },
    /// Server-provided item definition for a clicked chat link.
    ItemDetails(crate::items::ItemDetails),
    /// Server death notification; consumers compare its ID with their own spawn.
    Death(crate::zoning::Death),
    /// The server's death-only bind path identifies the player's death,
    /// without a death packet or any killer/corpse details. Never creates a
    /// corpse or a kill record; only the named admission's lifecycle changes.
    DeathBind {
        /// Admission receiving the server's death-only bind offer.
        session_id: u64,
    },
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
    /// The server rejected the pending transfer.
    ZoneTransferRejected {
        /// Admission whose pending transfer was rejected.
        session_id: u64,
        /// Server response code or explicit position-restoring cancellation.
        reason: crate::zoning::ZoneRejection,
    },
    /// Selection request was handed to transport; this is not a server acknowledgment.
    TargetSent {
        /// Admission in which this choice was sent.
        session_id: u64,
        /// Host choice whose submission completed.
        request_id: u64,
        /// Session target after submission, not server acceptance.
        state: crate::targets::TargetState,
    },
    /// Admission-scoped session projection of a server-directed target, a
    /// correlated assist selection, or a change to the selected incarnation.
    /// Never echo this as a request.
    TargetChanged {
        /// Current admission.
        session_id: u64,
        /// Last local choice processed before this update.
        request_id: u64,
        /// Raw ID, availability and command-freshness revision.
        state: crate::targets::TargetState,
    },
    /// The player's target as the server set it, or none: `EQEmu` as a sense
    /// spell or a corpse locator picks a spawn, TAKP and Quarm as they refuse
    /// a mouse target, putting back the last one, and as they echo the
    /// player's clearing of it ([`crate::targets`]).
    /// This raw decoder fact has no admission identity; hosts consume the
    /// session's [`Self::TargetChanged`] projection instead.
    Target(Option<u16>),
    /// Whom the player's target targets, or no one (`EQEmu`).
    TargetOfTarget(Option<u16>),
    /// Local validation rejected a target request before transmission.
    TargetRejected {
        /// Admission that originated the request.
        session_id: u64,
        /// Host choice rejected locally.
        request_id: u64,
        /// Requested selection, or clearing the current target.
        spawn_id: Option<u16>,
        /// Still-current session target, when the target owner supplied it.
        state: Option<crate::targets::TargetState>,
        /// Validation reason; this is not a server rejection packet.
        reason: String,
    },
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
    /// The identified dialog was closed by the worker.
    PopupClosed {
        /// The admission that owned the dialog.
        session_id: u64,
        /// The dialog that closed.
        serial: u64,
    },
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
    /// answer to [`crate::command::GameCommand::RequestTitles`]
    /// (`names::title_list`).
    TitleList(Vec<crate::names::TitleChoice>),
    /// What the server says of the player's Bazaar search
    /// ([`crate::command::GameCommand::BazaarSearch`],
    /// [`crate::command::GameCommand::BazaarWelcome`]), of a browse of a
    /// trader ([`crate::command::GameCommand::BrowseTrader`]), and of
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
    /// A bandolier set or potion belt change was not sent, and why.
    BandolierRefused {
        /// Admission from the request.
        session_id: u64,
        /// Why not.
        reason: String,
    },
    /// A Bazaar search, welcome request, click on a trader or end of a
    /// browse was not sent, and why.
    BazaarRefused {
        /// Admission from the request.
        session_id: u64,
        /// Why not.
        reason: String,
    },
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
        /// The effect flag of a spell action (`SpellEffect::effect_flag`)
        /// that says the spell landed on its target, so a front end can draw
        /// the landing; None where it is unchecked for the server type, and
        /// then no action says so.
        spell_landing_flag: Option<u8>,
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
        pool: crate::rof2_pools::Pool,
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
        pool: crate::rof2_pools::Pool,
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
    /// Local submission or refusal of a normal combat request. A sent toggle
    /// does not establish authoritative attack state or predict any result;
    /// only the server's consideration, damage and animation records report those.
    CombatRequest {
        /// The zone admission the request was made for.
        session_id: u64,
        /// What the host requested.
        request: crate::combat::CombatRequest,
        /// Whether it was submitted or refused locally.
        status: crate::combat::CombatRequestStatus,
    },
    /// The local session installed explicit movement policy. This is not a
    /// server acknowledgment or a new speed grant.
    MovementOptionsApplied {
        /// Current zone admission.
        session_id: u64,
        /// Identity of the caller's option request.
        request_id: u64,
        /// Policy now installed in the movement owner.
        options: crate::movement::MovementOptions,
    },
    /// The local session refused an option request; prior policy remains.
    MovementOptionsRefused {
        /// Admission from the request.
        session_id: u64,
        /// Identity of the caller's option request.
        request_id: u64,
        /// Why it was not installed.
        reason: String,
    },
    /// Camp progress for the current admission.
    Camp(CampStatus),
    /// Carried coins, from admission or a server money update.
    Coins(Coins),
    /// The current purse cannot be established; keep it unknown until an
    /// authoritative purse update or a new admission supplies it.
    PurseUncertain {
        /// Admission whose purse projection became uncertain.
        session_id: u64,
    },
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
    /// An admission-scoped point-purchase update from the worker.
    PointPurchases {
        /// Zone admission this state belongs to.
        session_id: u64,
        /// The observed state or request outcome.
        update: crate::purchases::Update,
    },
    /// The worker sent a corpse auto-consent setting. This is not a server answer.
    CorpseAutoConsentSent {
        /// Admission in which the request went out.
        session_id: u64,
        /// The scope requested.
        audience: crate::corpses::ConsentAudience,
        /// The requested value.
        enabled: bool,
    },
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
    /// The player turned the sharing of looted coins on or off
    /// (`/autosplit`); the server answers nothing.
    AutoSplitSet {
        /// Admission from the request.
        session_id: u64,
        /// Whether looted coins are now shared.
        on: bool,
    },
    /// A guild request that was not sent, and why.
    GuildRefused {
        /// Admission from the request.
        session_id: u64,
        /// Why it was not sent.
        reason: String,
        /// The official client's line for it, an `eqstr_us.txt` string ID,
        /// where it says one.
        string_id: Option<u32>,
    },
    /// A coin move that was not sent, and why.
    CoinsRefused {
        /// Admission from the request.
        session_id: u64,
        /// Why it was not sent.
        reason: String,
        /// The official client's line for it, an `eqstr_us.txt` string ID,
        /// where it says one.
        string_id: Option<u32>,
    },
    /// What a quest or a task gives the player: coins the server added to
    /// the purse with no money update, and the experience and items it gave,
    /// which come with messages of their own.
    Reward(crate::rewards::Reward),
    /// The sound the official client plays for a quest's `ding`
    /// ([`Sound::Ding`](crate::rewards::Sound::Ding)).
    Ding,
    /// Local disposition of an original loot action. Server denials remain
    /// loot updates, and only ordinary inventory/coin updates establish holdings.
    LootRequest {
        /// Admission named by the original command, including stale commands.
        session_id: u64,
        /// Original local creation time for open/item requests; close has none.
        /// This process-local correlation value is omitted from serialized logs.
        #[serde(skip)]
        created: Option<std::time::Instant>,
        /// Original action and its corpse/player/place/placement parameters.
        request: crate::loot::LootRequest,
        /// Whether the action reached transport or was refused locally.
        status: crate::loot::LootRequestStatus,
    },
    /// Corpse loot session changes.
    Loot(crate::loot::LootUpdate),
    /// Merchant window changes.
    Merchant(crate::merchant::MerchantUpdate),
    /// A purchase or sale that was not sent, or that the merchant explicitly refused.
    MerchantRefused {
        /// Admission from the request.
        session_id: u64,
        /// Why nothing was bought or sold.
        reason: String,
    },
    /// A sent purchase or sale whose outcome is still unknown after waiting.
    /// This does not establish an item or coin change, or authorize a retry.
    MerchantUnanswered {
        /// Admission from the request.
        session_id: u64,
        /// Why the outcome remains unknown.
        reason: String,
    },
    /// Give and trade window changes.
    Exchange(crate::exchange::ExchangeUpdate),
    /// A request to trade that was not sent, or that went unanswered.
    ExchangeRefused {
        /// Admission from the request.
        session_id: u64,
        /// Why no window opened.
        reason: String,
    },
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
    /// An item was not eaten or drunk, and why.
    ConsumeRefused {
        /// Admission from the request.
        session_id: u64,
        /// Why not.
        reason: String,
        /// The official client's own words for this refusal, as an
        /// `eqstr_us.txt` string ID, for a host with the installed strings;
        /// `reason` says the same in this library's words.
        string_id: Option<u32>,
    },
    /// The server's answer to a poison put on ([`crate::poisons`]): where it
    /// sat and whether it took. The server's own inventory record removes
    /// it. The program says 0x3269 when it took, else 0x326a, in colour
    /// 0x10e (read R49-1 d).
    PoisonAnswered(crate::poisons::PoisonAnswer),
    /// A poison started going on (read R49-1): the player sits for it, and
    /// its request goes out when the program's wait ends. The host says
    /// `string_id` (0x305e).
    PoisonStarted {
        /// Admission from the request.
        session_id: u64,
        /// Where the poison sits.
        slot: crate::inventory::InventorySlot,
        /// The program's line for it, as an `eqstr_us.txt` string ID.
        string_id: u32,
    },
    /// A poison waiting to go out was stopped by a posture change before
    /// its request went (read R49-1 d); nothing was sent. The host says
    /// `string_id` (0x30d1), in colour 0x111 (read R49-1f).
    PoisonInterrupted {
        /// Admission from the request.
        session_id: u64,
        /// The program's line for it, as an `eqstr_us.txt` string ID.
        string_id: u32,
    },
    /// A bind spell landed on the player and the Titanium program refused
    /// it ([`crate::binding`]): the host says `string_id` (0x69 in a no-bind
    /// zone, else 0x103) in colour [`crate::binding::LINE_COLOUR`], with no
    /// arguments. Nothing was sent.
    BindRefused {
        /// The admission it happened in.
        session_id: u64,
        /// The program's line for it, as an `eqstr_us.txt` string ID.
        string_id: u32,
    },
    /// What the chat server told about its channels
    /// ([`crate::chat_server`]).
    Channel(crate::chat_server::ChannelEvent),
    /// The chat server link came up or ended.
    ChannelLink(crate::chat_server::ChannelLink),
    /// A task journal entry's description, as stock `EQEmu` sends it as
    /// the entry is taken, at each zone-in and after each step's end
    /// (gap list section 5, recording checklist 6.546). Its steps follow
    /// as [`WorldEvent::TaskStepUpdated`].
    TaskDescribed {
        /// Admission it arrived in.
        session_id: u64,
        /// The entry.
        description: crate::tasks::TaskDescription,
    },
    /// One step of a journal entry the session holds, hidden or with its
    /// objective and count.
    TaskStepUpdated {
        /// Admission it arrived in.
        session_id: u64,
        /// The step.
        activity: crate::tasks::TaskActivity,
    },
    /// A step or a whole journal entry ended. `EQEmu` takes a whole
    /// entry out with a [`WorldEvent::TaskRemoved`] right after.
    TaskConcluded {
        /// Admission it arrived in.
        session_id: u64,
        /// How and where.
        completion: crate::tasks::TaskCompletion,
    },
    /// The server took a journal entry out.
    TaskRemoved {
        /// Admission it arrived in.
        session_id: u64,
        /// The emptied slot.
        at: crate::tasks::TaskSlot,
    },
    /// The tasks the player has finished, the 50 most recent, replacing
    /// any earlier list.
    CompletedTasks {
        /// Admission it arrived in.
        session_id: u64,
        /// The list, oldest first, as sent.
        list: Vec<crate::tasks::CompletedTask>,
    },
    /// An NPC offers the player tasks, replacing any earlier offer. The
    /// offer stands until the player takes one or declines, the next offer,
    /// or the zone's end.
    TasksOffered {
        /// Admission it arrived in.
        session_id: u64,
        /// The offer, as sent.
        offers: crate::tasks::offers::TaskOffers,
    },
    /// A finished task's done steps, as asked for.
    TaskHistory {
        /// Admission it arrived in.
        session_id: u64,
        /// The steps.
        history: crate::tasks::offers::TaskHistory,
    },
    /// A task request was not sent, and why.
    TaskRefused {
        /// Admission from the request.
        session_id: u64,
        /// Why not.
        reason: String,
    },
    /// A chat line was not sent, and is not kept for later: the session's
    /// pace for all chat held it (recording checklist 6.523).
    ChatRefused {
        /// Admission the line was asked in.
        session_id: u64,
        /// Why not, in this library's words, never the line itself.
        reason: String,
    },
    /// A chat channel command was not sent, and is not kept for later.
    ChatChannelRefused {
        /// Admission from the request.
        session_id: u64,
        /// Why not, in this library's words.
        reason: String,
    },
    /// A poison was not put on: nothing was sent.
    ApplyPoisonRefused {
        /// Admission from the request.
        session_id: u64,
        /// Why not.
        reason: String,
        /// The official client's own words for this refusal, as an
        /// `eqstr_us.txt` string ID (read R49-1 b): 0x305f without the
        /// Apply Poison skill, 0x305d when the player is still not sitting.
        /// None where the refusal is this library's own.
        string_id: Option<u32>,
    },
    /// The player used an ability; its timer runs this long before the
    /// server takes the next use.
    AbilityUsed {
        /// Admission from the request.
        session_id: u64,
        /// The ability.
        ability: crate::abilities::Ability,
        /// How long its recovery takes, at most.
        ready_in: std::time::Duration,
        /// The line the official client prints as it uses it, as an
        /// `eqstr_us.txt` string ID: Titanium's cast of a fishing pole.
        string_id: Option<u32>,
    },
    /// The abilities this server type offers, as the zone admits the player;
    /// a host greys the rest, which the session refuses.
    AbilitiesOffered(Vec<crate::abilities::Ability>),
    /// The HP at or below which this server type leaves the player's death
    /// to the client, as the zone admits the player; named only where the
    /// session takes that report: it offers [`Capability::BleedingOut`] and
    /// counts what the player's items add on this server type. A host whose
    /// own HP, with what equipped items add, reaches it on the server's
    /// report, with no death named for the player, reports the death
    /// ([`crate::command::GameCommand::BledOut`]); with no threshold named,
    /// a host asks for none.
    DeathThreshold(i32),
    /// An ability was not used, and why: the server would have ignored it.
    AbilityRefused {
        /// Admission from the request.
        session_id: u64,
        /// Why not.
        reason: String,
        /// The official client's own words for this refusal, as an
        /// `eqstr_us.txt` string ID, for a host with the installed strings;
        /// `reason` says the same in this library's words.
        string_id: Option<u32>,
        /// What the official words name, in order, such as the player too
        /// far away to bandage.
        arguments: Vec<String>,
    },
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
    /// A consent, summon or drag was not sent, and why.
    CorpseRefused {
        /// Admission from the request.
        session_id: u64,
        /// Why not.
        reason: String,
        /// The official client's own words for this refusal, as an
        /// `eqstr_us.txt` string ID, for a host with the installed strings;
        /// `reason` says the same in this library's words.
        string_id: Option<u32>,
    },
    /// A spawn became someone's pet, as a charm takes hold, or no one's, as
    /// it breaks.
    PetOwner {
        /// The spawn.
        spawn_id: u16,
        /// Its new owner's spawn, if any.
        owner: Option<u16>,
    },
    /// The session's current commandable pet, derived from zone ownership.
    OwnPet {
        /// The admission that owns this observation.
        session_id: u64,
        /// The sole known living pet, if resolved.
        pet: Option<crate::pets::PetIdentity>,
    },
    /// The player's pet's buffs.
    PetBuffs(crate::pets::PetBuffs),
    /// A command to the pet was not sent, and why.
    PetRefused {
        /// Admission from the request.
        session_id: u64,
        /// Why not.
        reason: String,
        /// The official client's own words for this refusal, as an
        /// `eqstr_us.txt` string ID, for a host with the installed strings;
        /// `reason` says the same in this library's words.
        string_id: Option<u32>,
    },
    /// Training at a guildmaster opened, took a practice or ended.
    Training(crate::training::TrainingUpdate),
    /// A training request was not sent, and why.
    TrainingRefused {
        /// Admission from the request.
        session_id: u64,
        /// Why not.
        reason: String,
        /// The official client's own words for this refusal, as a string ID
        /// of its installed strings, for a host that has them; `reason` says
        /// the same in this library's words.
        string_id: Option<u32>,
        /// What the official words name, in order: the guildmaster's name,
        /// or for the `EQMac` program's maxed-language line (0x327e) the
        /// language's number, which the host names from its own list.
        arguments: Vec<String>,
    },
    /// How many practice points the player has left.
    PracticePoints(u32),
    /// A resurrection was cast on the player's corpse; the player may accept
    /// or decline it.
    Resurrection(crate::confirmations::ConsentOffer<crate::resurrection::ResurrectionOffer>),
    /// An answer to a resurrection was not sent, and why.
    ResurrectionRefused {
        /// The offer the command named.
        offer_id: crate::confirmations::ConsentId,
        /// Admission from the request.
        session_id: u64,
        /// Why not.
        reason: String,
    },
    /// A sacrifice was cast on the player; the player may accept, giving
    /// their life for the caster's gain, or decline it.
    SacrificeOffer(crate::confirmations::SacrificeOffer),
    /// An answer to a sacrifice was not sent, and why.
    SacrificeRefused {
        /// Admission from the request.
        session_id: u64,
        /// Why not.
        reason: String,
    },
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
    /// An answer to a translocate was not sent, and why.
    TranslocateRefused {
        /// The offer the command named.
        offer_id: crate::confirmations::ConsentId,
        /// Admission from the request.
        session_id: u64,
        /// Why not.
        reason: String,
    },
    /// News of groups: the server's word (an invitation, an answer to the
    /// player's, who joined or left, the group's members and leader, or its
    /// end) and the requests the session sent for the player.
    Group(crate::group::GroupUpdate),
    /// A group request was not sent, and why.
    GroupRefused {
        /// Admission from the request.
        session_id: u64,
        /// Why not.
        reason: String,
        /// The official client's own words for this refusal, as an
        /// `eqstr_us.txt` string ID, for a host with the installed strings;
        /// `reason` says the same in this library's words.
        string_id: Option<u32>,
    },
    /// The session changed how `/who` lists the player, which the server
    /// does not echo.
    ListingSet {
        /// Admission from the request.
        session_id: u64,
        /// What changed.
        change: crate::listing::ListingChange,
    },
    /// A listing update submitted on Project 1999. The received listing
    /// changes only on a separate appearance or admission update.
    ListingRequested {
        /// Admission from the request.
        session_id: u64,
        /// The requested value.
        change: crate::listing::ListingChange,
    },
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
    /// A listing change was not sent, and why.
    ListingRefused {
        /// Admission from the request.
        session_id: u64,
        /// Why not.
        reason: String,
        /// The official client's own words for this refusal, as an
        /// `eqstr_us.txt` string ID, for a host with the installed strings;
        /// `reason` says the same in this library's words.
        string_id: Option<u32>,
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
    /// The player's program answered another player's inspection (the
    /// `EQMac` program's line 0x57c, %1 their name, colour 0x111; shown
    /// always, its option being unread: 6.621).
    InspectedBy {
        /// The admission that answered.
        session_id: u64,
        /// Who asked.
        inspector_id: u16,
        /// Their name, as the spawn table has it.
        name: String,
        /// The line, as an `eqstr_us.txt` string ID.
        string_id: u32,
    },
    /// A decoded Titanium inspection response.
    InspectAnswer(crate::inspection::Inspection),
    /// A received response matched to the host's current inspection request.
    PlayerInspection(crate::inspection::PlayerInspection),
    /// The worker could not send the requested inspection.
    PlayerInspectionRefused {
        /// The requesting admission.
        session_id: u64,
        /// The local refusal reason.
        reason: String,
    },
    /// News of a duel: a challenge or its acceptance, its start, or a
    /// client turning it down ([`crate::socials`]). Where the server type
    /// answers duels, a challenge also comes as a [`WorldEvent::DuelOffer`].
    Duel(crate::socials::DuelUpdate),
    /// A challenge to a duel the player may accept or decline, once.
    DuelOffer(crate::socials::DuelQuestion),
    /// What a Titanium duel means to the player, as the official program
    /// words it (R49-6 a, e, h); the session tells it.
    DuelNews(crate::socials::DuelNews),
    /// An answer to a duel was not sent, and why.
    DuelRefused {
        /// The offer the command named.
        offer_id: crate::confirmations::ConsentId,
        /// Admission from the request.
        session_id: u64,
        /// Why not.
        reason: String,
    },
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
    /// A raid request was not sent, and why.
    RaidRefused {
        /// Admission from the request.
        session_id: u64,
        /// Why not.
        reason: String,
        /// The official client's own words for this refusal, as an
        /// `eqstr_us.txt` string ID, for a host with the installed strings;
        /// `reason` says the same in this library's words.
        string_id: Option<u32>,
        /// What the official string names, in its order: a member's name.
        arguments: Vec<String>,
    },
    /// A petition, bug report or feedback went to the server. The servers
    /// answer some of these themselves and not others; a host shows its own
    /// line only where the server sends none (recording checklist 6.511b).
    ReportSent {
        /// Admission from the request.
        session_id: u64,
        /// Which report.
        report: crate::reports::ReportKind,
    },
    /// A petition, bug report or feedback was not sent, and why. The reason
    /// never repeats the report's text.
    ReportRefused {
        /// Admission from the request.
        session_id: u64,
        /// Which report.
        report: crate::reports::ReportKind,
        /// Why not.
        reason: String,
    },
    /// An AA train, activation or split was not sent, and why.
    AlternateAdvancementRefused {
        /// Admission from the request.
        session_id: u64,
        /// Why not, in this library's words.
        reason: String,
        /// Why not, for a host to word; None where the session refused it
        /// as it refuses any command (an earlier admission, not offered).
        refusal: Option<crate::alternate_advancement::Refusal>,
    },
    /// A roll, emote, assist or surname was not sent, and why.
    SocialRefused {
        /// Admission from the request.
        session_id: u64,
        /// Why not.
        reason: String,
        /// The official client's own words for this refusal, as an
        /// `eqstr_us.txt` string ID, for a host with the installed strings;
        /// `reason` says the same in this library's words.
        string_id: Option<u32>,
    },
    /// A book's or note's text, to read.
    BookText(crate::books::BookText),
    /// A request to read was not sent, and why.
    ReadRefused {
        /// Admission from the request.
        session_id: u64,
        /// Why not.
        reason: String,
    },
    /// A tradeskill combine started, or the server judged it.
    Combine(crate::tradeskills::CombineUpdate),
    /// A combine was not sent, and why.
    CombineRefused {
        /// Admission from the request.
        session_id: u64,
        /// Why not.
        reason: String,
        /// The official client's own words for this refusal, as an
        /// `eqstr_us.txt` string ID, for a host with the installed strings;
        /// `reason` says the same in this library's words.
        string_id: Option<u32>,
    },
    /// A melee, skill or spell damage record for any nearby entities.
    Damage(crate::combat::Damage),
    /// A one-shot motion for a nearby spawn, the player's own included, such
    /// as a swing as an attack goes out.
    Animation(crate::combat::Animation),
    /// A raw own-player stun duration, or received zero (`None`). Zero is
    /// not a portable release rule; see [`crate::control::stun`].
    Stun(Option<std::time::Duration>),
    /// The session's interpreted own-player stun state. Revisions increase
    /// within this admission, including expiry, so a delayed projection
    /// cannot restore an old hold or release.
    OwnStun {
        /// The admission that owns this state.
        session_id: u64,
        /// Monotonic state revision within this admission.
        revision: u64,
        /// A verified stun state, not generic control ownership.
        state: crate::control::StunState,
    },
    /// The posture owner's accepted HP count and unconscious state. Only
    /// Titanium has this rule; death remains separate server lifecycle news.
    OwnUnconscious {
        /// The zone admission that owns this state.
        session_id: u64,
        /// Increases on each unconscious/awake transition this admission.
        revision: u64,
        /// Whether the accepted signed HP count is below 1.
        unconscious: bool,
        /// The accepted received report and host equipment contribution.
        basis: crate::control::HitPointBasis,
    },
    /// The Titanium program's own roll on a hit cleared the player's cast
    /// locally (mode 1 of 0x40f8a0, read R49-50), with no line: the server
    /// was not told and may still finish it. A song's clear says
    /// [`WorldEvent::SongStopped`]; a song still in its cast window, which
    /// the session also holds as a cast, sends both.
    CastCleared {
        /// The admission whose cast was cleared.
        session_id: u64,
        /// The spell the player was casting.
        spell_id: u32,
    },
    /// The Titanium program's own stun roll on a bash or a kick (its hit
    /// routine 0x41c905, read R49-50) was saved by one of the player's stun
    /// resists, which the program says in colour 10. The session rolls it,
    /// as the program does, and sends nothing for it.
    StunSaved {
        /// The admission whose player was saved.
        session_id: u64,
        /// The line: 0x1679 for the frontal stun resist, 0x2375 for the
        /// stun resist.
        string_id: u32,
    },
    /// A player's charm takes hold or ends, or the server gives a player
    /// back the control it took for a charm or a fear.
    Charm(crate::control::Charm),
    /// `EQMac`'s servers took the player's control (true), for a charm, a
    /// fear or link death, or gave it back (false). `EQEmu` says the same
    /// to Titanium with the player's own posture: [`PostureState::Frozen`],
    /// then the posture they had.
    Controlled(bool),
    /// `EQMac`'s servers: the player, a warrior, went berserk (true) or
    /// calmed down (false).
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
    /// The player started or stopped carrying more than they can, as the
    /// generation's client counts it; once each way.
    Encumbrance {
        /// Current zone-admission identifier.
        session_id: u64,
        /// Whether they now carry too much.
        encumbered: bool,
        /// The official client's line for it, an `eqstr_us.txt` string ID.
        string_id: u32,
    },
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
    /// Ability-slot recovery from the server profile or a local estimate.
    KnightReuse {
        /// Admission that owns the estimate or received the profile.
        session_id: u64,
        /// Remaining time, including an explicit zero.
        remaining: std::time::Duration,
        /// Profile observation or local estimate.
        source: crate::knights::ReuseSource,
    },
    /// A reuse timer a group of spells shares, as the server set it.
    LinkedReuse(crate::disciplines::Reuse),
    /// `EQMac`'s servers: the discipline the player began, by the servers'
    /// number for it, or none as it ends.
    Discipline(Option<u8>),
    /// Discipline state observed before admission and published separately
    /// from the general buff-slot snapshot.
    DisciplineAdmission {
        /// Admission that owns the observation.
        session_id: u64,
        /// Received active state as of admission.
        state: crate::disciplines::Active,
    },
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
    let spawn_id = u16::try_from(word(spawn, 340))?;
    ensure!(spawn_id != 0, "invalid own-spawn ID");
    let size = float(spawn, 75)?;
    let walk_speed = float(spawn, 324)?;
    let run_speed = float(spawn, 233)?;
    ensure!(
        size >= 0.0 && walk_speed >= 0.0 && run_speed >= 0.0,
        "invalid spawn dimensions or speeds"
    );
    Ok(PlayerState {
        name: String::from_utf8_lossy(until_nul(&profile[12940..13004])).into_owned(),
        titanium_environment: Some(crate::hazards::titanium_environment(profile)),
        base_attributes: Some(BaseAttributes {
            strength: i32::try_from(word(profile, 2236))?,
            stamina: i32::try_from(word(profile, 2240))?,
            charisma: i32::try_from(word(profile, 2244))?,
            dexterity: i32::try_from(word(profile, 2248))?,
            intelligence: i32::try_from(word(profile, 2252))?,
            agility: i32::try_from(word(profile, 2256))?,
            wisdom: i32::try_from(word(profile, 2260))?,
        }),
        spawn_id,
        race: word(profile, 8),
        class: Some(word(profile, 12)).filter(|value| (1..=16).contains(value)),
        deity: Some(word(profile, 124)).filter(|value| *value != 0),
        skills: Some(
            (0..100)
                .map(|index| word(profile, 4460 + index * 4))
                .collect(),
        ),
        practice_points: Some(word(profile, 2224)),
        languages: Some(profile[TITANIUM_LANGUAGES].to_vec()),
        intoxication: Some(word(profile, 128)),
        disciplines: Some(crate::disciplines::titanium_list(
            &profile[TITANIUM_DISCIPLINES],
        )?),
        gender: word(profile, 4),
        level: profile[20],
        position,
        mana: word(profile, 2228),
        endurance: Some(word(profile, 6148)),
        spell_refresh_ms: Some(std::array::from_fn(|index| word(profile, 132 + index * 4))),
        memorized_spells: std::array::from_fn(|index| {
            let id = word(profile, 4360 + index * 4);
            (id != u32::MAX && id != 0xffff && id != 0).then_some(id)
        }),
        size,
        walk_speed,
        run_speed,
        hp_percent: (spawn[86] <= 100).then_some(spawn[86]),
        posture: Some(PostureState::from(u32::from(spawn[POSTURE_BYTE]))),
        appearance: crate::appearance::titanium_spawn(spawn),
        listing: crate::listing::titanium_spawn(spawn),
        name_parts: crate::names::titanium_spawn(spawn),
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
    let value = f32::from_le_bytes(new_zone[512..516].try_into().ok()?);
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
                skill_id: word(body, 0),
                value: word(body, 4),
            }
        }
        0x667c => WorldEvent::ItemDetails(crate::items::response(body)?),
        0x3397 if body.get(..4) == Some(&[0, 0, 0, 0]) => {
            WorldEvent::ItemDetails(crate::items::response(body)?)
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
                body.len() == 3 && body[2] <= 100,
                "invalid entity health update"
            );
            WorldEvent::HealthPercent {
                spawn_id: u16::from_le_bytes([body[0], body[1]]),
                percent: body[2],
            }
        }
        0x2e78 | 0x1860 => WorldEvent::Spawns(titanium_spawns(body)?),
        0x55bc => {
            ensure!(body.len() == 4, "invalid despawn length");
            WorldEvent::Despawn(u16::try_from(word(body, 0))?)
        }
        0x14cb => titanium_position(body)?,
        0x3a2b => p99_compact_position(body)?,
        0x3bcf => {
            ensure!(body.len() == 10, "invalid hit-point update length");
            // Both fields are signed: the server sends only the player's own HP,
            // less what equipped items add, so the current value is negative while
            // dying and also while below that item bonus.
            let [current, maximum] =
                [0, 4].map(|offset| i32::from_le_bytes(word(body, offset).to_le_bytes()));
            ensure!(maximum >= 0, "negative maximum hit points");
            WorldEvent::HitPoints {
                current,
                maximum,
                spawn_id: u16::from_le_bytes([body[8], body[9]]),
                items: ItemHitPoints::LeftOut,
            }
        }
        0x4839 => {
            ensure!(body.len() >= 16, "truncated mana update");
            WorldEvent::Resources {
                mana: word(body, 0),
                endurance: word(body, 4),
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
    let current = u8::try_from(word(body, 0))?;
    let previous = u8::try_from(word(body, 4))?;
    ensure!(current != 0 && previous != 0, "invalid zero level");
    Ok(WorldEvent::Level {
        current,
        previous,
        experience: word(body, 8).min(330),
    })
}

/// TAKP's same 12-byte level record. The Mac handler (0x4e06ef) keeps the
/// experience dword as sent; `previous` is the server's prior high-water
/// level, not necessarily the character's immediately preceding level.
/// Level bounds remain this library's choice instead of the program's byte cast.
pub(crate) fn eqmac_level_update(body: &[u8]) -> Result<WorldEvent> {
    let mut event = level_update(body)?;
    if let WorldEvent::Level { experience, .. } = &mut event {
        *experience = word(body, 8);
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
    Ok(WorldEvent::Experience(word(body, 0).min(330)))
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
    let coin = |offset: usize| u32::try_from(word(body, offset).cast_signed());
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
    let (position, velocity, forward) =
        titanium_motion([2, 6, 10, 14, 18].map(|at| word(body, at)))?;
    Ok(WorldEvent::Position {
        spawn_id: u16::from_le_bytes([body[0], body[1]]),
        position,
        velocity,
        forward,
    })
}

/// A Titanium position block: five words with the position, heading, animation
/// and motion deltas, as in server position updates and spawn records. Gives
/// the position, the velocity in EQ units per second from the deltas, and the
/// forward input from the animation, as the program's decoder writes them
/// (Titanium read R2 of 10-31, 0x465304). Newer `EQEmu` servers send no
/// deltas, and their spawns move on their input alone.
fn titanium_motion(words: [u32; 5]) -> Result<(Position, [f32; 3], f32)> {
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
    Ok((
        position,
        deltas.map(|delta| f32::from(delta) * DELTA_UNITS_PER_SECOND),
        f32::from(animation) * ANIMATION_INPUT,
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
    bits[..10].copy_from_slice(&body[2..]);
    let bits = u128::from_le_bytes(bits);
    // Truncation keeps the low 32 bits, which hold each 19-bit field.
    #[allow(clippy::cast_possible_truncation)]
    let field = |shift: u32| (bits >> shift) as u32;
    Ok(WorldEvent::Position {
        spawn_id: u16::from_le_bytes([body[0], body[1]]),
        position: Position {
            x: signed_position(field(38)),
            y: signed_position(field(0)),
            z: signed_position(field(19)),
            heading: f32::from(u16::try_from(field(64) & 0xfff)?) / 4.0,
        },
        velocity: [0.0; 3],
        forward: 0.0,
    })
}

/// A signed 19-bit position field in eighths of a unit, from the low bits
/// of `value`.
#[allow(clippy::cast_possible_wrap, clippy::cast_precision_loss)]
pub(crate) fn signed_position(value: u32) -> f32 {
    (((value & 0x7ffff) << 13) as i32 >> 13) as f32 / 8.0
}
pub(crate) fn until_nul(bytes: &[u8]) -> &[u8] {
    &bytes[..bytes
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(bytes.len())]
}
fn word(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(
        bytes[offset..offset + 4]
            .try_into()
            .expect("layout checked by caller"),
    )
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
    let value = f32::from_bits(word(bytes, offset));
    ensure!(value.is_finite(), "non-finite world field");
    Ok(value)
}

#[cfg(test)]
mod tests {
    #[test]
    #[expect(clippy::too_many_lines, reason = "one arm per capability")]
    fn every_capability_is_listed_once_in_order() {
        use super::Capability;
        // A new capability is a compile error here until it has a place.
        let place = |capability| match capability {
            Capability::Casting => 0,
            Capability::Spellbook => 1,
            Capability::Inventory => 2,
            Capability::Trading => 3,
            Capability::Giving => 4,
            Capability::Moving => 5,
            Capability::Falling => 6,
            Capability::Targeting => 7,
            Capability::Combat => 8,
            Capability::Looting => 9,
            Capability::Talking => 10,
            Capability::Camping => 11,
            Capability::Doors => 12,
            Capability::GroundItems => 13,
            Capability::Zoning => 14,
            Capability::Abilities => 15,
            Capability::Who => 16,
            Capability::Corpses => 17,
            Capability::Pets => 18,
            Capability::Training => 19,
            Capability::Resurrection => 20,
            Capability::Reading => 21,
            Capability::Tradeskills => 22,
            Capability::Map => 23,
            Capability::DeletingSpells => 24,
            Capability::MovingSpells => 25,
            Capability::MerchantOffers => 26,
            Capability::Grouping => 27,
            Capability::Listing => 28,
            Capability::Rolling => 29,
            Capability::Emoting => 30,
            Capability::Assisting => 31,
            Capability::Raiding => 32,
            Capability::RaidGroupLeaders => 33,
            Capability::EnvironmentalDamage => 34,
            Capability::BleedingOut => 35,
            Capability::Sacrifice => 36,
            Capability::Translocate => 37,
            Capability::ServerTicks => 38,
            Capability::Jumping => 39,
            Capability::ShowingHelm => 40,
            Capability::Posture => 41,
            Capability::Meals => 42,
            Capability::WorldContainers => 43,
            Capability::AnsweringListPolls => 44,
            Capability::CancellingBuffs => 45,
            Capability::GameplayDepartures => 46,
            Capability::RangedCombat => 47,
            Capability::StoppingSongs => 48,
            Capability::Swimming => 49,
            Capability::Drowning => 50,
            Capability::LavaHeat => 51,
            Capability::GroundDropping => 52,
            Capability::KnightAbilities => 53,
            Capability::UsingDisciplines => 54,
            Capability::ServerDialogs => 55,
            Capability::PlayerInspection => 56,
            Capability::FriendsWho => 57,
            Capability::GuildRoster => 58,
            Capability::GuildManagement => 59,
            Capability::BankerChange => 60,
            Capability::Splitting => 61,
            Capability::Tracking => 62,
            Capability::BoatControl => 63,
            Capability::BoatRiding => 64,
            Capability::Yelling => 65,
            Capability::StoppingCasts => 66,
            Capability::ApplyingPoison => 67,
            Capability::ServerFilters => 68,
            Capability::ServerFiltersAtOnce => 69,
            Capability::Dueling => 70,
            Capability::Surnaming => 71,
            Capability::Petitioning => 72,
            Capability::ReportingBugs => 73,
            Capability::SendingFeedback => 74,
            Capability::ChatChannels => 75,
            Capability::DestroyingCoins => 76,
            Capability::LookingForGroup => 77,
            Capability::Shielding => 78,
            Capability::Titling => 79,
            Capability::BazaarSearching => 80,
            Capability::Tasks => 81,
            Capability::AlternateAdvancement => 82,
            Capability::BazaarBrowsing => 83,
            Capability::Bandoliers => 84,
            Capability::PotionBelt => 85,
            Capability::BandolierSwap => 86,
            Capability::UsingPotionBelt => 87,
            Capability::DisciplineReuse => 88,
            Capability::WeaponStances => 89,
            Capability::Melody => 90,
            Capability::ColdWater => 91,
            Capability::InspectAnswer => 92,
            Capability::DecliningDuels => 93,
            Capability::BardRefreshTimers => 94,
            Capability::CorpseAutoConsent => 95,
            Capability::PointPurchases => 96,
        };
        for (index, capability) in Capability::ALL.into_iter().enumerate() {
            assert_eq!(place(capability), index, "{capability:?}");
        }
    }

    #[test]
    fn appearance_postures_preserve_known_and_unknown_states() {
        use super::PostureState;
        let mut packet = [0u8; 8];
        packet[..2].copy_from_slice(&73u16.to_le_bytes());
        packet[2..4].copy_from_slice(&14u16.to_le_bytes());
        for (value, expected) in [
            (100u32, PostureState::Standing),
            (102, PostureState::Frozen),
            (105, PostureState::Looting),
            (110, PostureState::Sitting),
            (111, PostureState::Ducking),
            (115, PostureState::Lying),
            (999, PostureState::Unknown(999)),
        ] {
            packet[4..].copy_from_slice(&value.to_le_bytes());
            assert!(matches!(super::titanium_update(0x7c32, &packet).unwrap(),
                Some(super::WorldEvent::Posture { spawn_id: 73, posture }) if posture == expected));
            assert_eq!(
                crate::quarm::updates(0xf540, &packet).unwrap(),
                vec![super::WorldEvent::Posture {
                    spawn_id: 73,
                    posture: expected
                }]
            );
        }
        assert!(crate::quarm::updates(0xf540, &packet[..7]).is_err());
        packet[..2].fill(0);
        assert!(crate::quarm::updates(0xf540, &packet).is_err());
    }
    #[test]
    fn listing_news_says_how_who_lists_a_player() {
        use crate::listing::ListingChange;
        let mut packet = [0u8; 8];
        packet[..2].copy_from_slice(&73u16.to_le_bytes());
        packet[2..4].copy_from_slice(&24u16.to_le_bytes());
        packet[4..].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(
            super::titanium_update(0x7c32, &packet).unwrap(),
            Some(super::WorldEvent::Listing {
                spawn_id: 73,
                change: ListingChange::Away(true)
            })
        );
        let mut looking = 73u32.to_le_bytes().to_vec();
        looking.extend_from_slice(&[1, 0, 0, 0]);
        assert_eq!(
            super::titanium_update(crate::listing::LOOKING_OPCODE, &looking).unwrap(),
            Some(super::WorldEvent::Listing {
                spawn_id: 73,
                change: ListingChange::Looking(true)
            })
        );
        let mut guilds = vec![0; 64 * 3];
        guilds[128..132].copy_from_slice(b"Riot");
        assert_eq!(
            super::titanium_update(crate::listing::GUILDS_OPCODE, &guilds).unwrap(),
            Some(super::WorldEvent::GuildNames(vec![(1, "Riot".into())]))
        );
        let mut record = vec![0; 385];
        record[340..344].copy_from_slice(&73u32.to_le_bytes());
        record[151] = 42;
        record[237] = 1;
        let spawns = super::titanium_spawns(&record).unwrap();
        assert_eq!(spawns[0].level, 42);
        assert!(spawns[0].listing.away);
    }

    #[test]
    fn a_titanium_spawn_carries_the_body_type_dword_the_program_copies() {
        let mut record = vec![0; 385];
        record[340..344].copy_from_slice(&73u32.to_le_bytes());
        record[335] = 11;
        assert_eq!(
            super::titanium_spawns(&record).unwrap()[0].body_type,
            Some(11)
        );
        // The program copies all four bytes (0x48175d), so a set high byte
        // is not body type 11.
        record[338] = 1;
        assert_eq!(
            super::titanium_spawns(&record).unwrap()[0].body_type,
            Some(0x0100_000b)
        );
        record[335..339].fill(0);
        assert_eq!(
            super::titanium_spawns(&record).unwrap()[0].body_type,
            Some(0)
        );
    }

    #[test]
    fn titanium_visibility_updates_require_complete_appearance_packets() {
        let mut packet = [0u8; 8];
        packet[..2].copy_from_slice(&73u16.to_le_bytes());
        packet[2..4].copy_from_slice(&3u16.to_le_bytes());
        for value in [0u32, 1, 2] {
            packet[4..].copy_from_slice(&value.to_le_bytes());
            assert!(matches!(super::titanium_update(0x7c32, &packet).unwrap(),
                Some(super::WorldEvent::Visibility { spawn_id: 73, state }) if state == crate::vision::Invisibility::Titanium(value)));
        }
        for length in 0..8 {
            assert!(super::titanium_update(0x7c32, &packet[..length]).is_err());
        }
        assert!(super::titanium_update(0x7c32, &[0; 9]).is_err());
        packet[2..4].copy_from_slice(&99u16.to_le_bytes());
        assert_eq!(
            super::titanium_update(0x7c32, &packet).unwrap(),
            Some(super::WorldEvent::Appearance {
                spawn_id: 73,
                change: crate::appearance::AppearanceChange::Other { kind: 99, value: 2 }
            })
        );
        packet[2..4].copy_from_slice(&3u16.to_le_bytes());
        packet[..2].fill(0);
        assert!(super::titanium_update(0x7c32, &packet).is_err());
    }
    #[test]
    fn level_updates_support_gains_and_losses_and_reject_invalid_layouts() {
        for (current, previous) in [(2u8, 1u8), (1, 2)] {
            let body: Vec<_> = [u32::from(current), u32::from(previous), 99]
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect();
            assert_eq!(
                super::titanium_update(0x6d44, &body).unwrap(),
                Some(super::WorldEvent::Level {
                    current,
                    previous,
                    experience: 99
                })
            );
            for length in 0..12 {
                assert!(super::titanium_update(0x6d44, &body[..length]).is_err());
            }
        }
        for levels in [[0u32, 1], [1, 0], [256, 1], [1, 256]] {
            let body: Vec<_> = levels
                .into_iter()
                .chain([0])
                .flat_map(u32::to_le_bytes)
                .collect();
            assert!(super::titanium_update(0x6d44, &body).is_err());
        }
        assert!(super::titanium_update(0x6d44, &[0; 13]).is_err());
    }
    use super::*;
    #[test]
    #[allow(clippy::float_cmp)] // Exactly representable fixed-point fixture values.
    fn decodes_signed_coordinates_and_distinguishes_heading_scale() {
        let mut body = [0; 22];
        body[..2].copy_from_slice(&42u16.to_le_bytes());
        body[2..6].copy_from_slice(&((0x7ffffu32 - 7) << 10).to_le_bytes());
        body[6..10].copy_from_slice(&80u32.to_le_bytes());
        body[14..18].copy_from_slice(&(1024u32 << 13).to_le_bytes());
        let Some(WorldEvent::Position {
            spawn_id,
            position,
            velocity,
            ..
        }) = titanium_update(0x14cb, &body).unwrap()
        else {
            panic!("position");
        };
        assert_eq!(spawn_id, 42);
        assert_eq!(position.x, -1.0);
        assert_eq!(position.y, 10.0);
        assert_eq!(position.heading, 256.0);
        assert_eq!(velocity, [0.0; 3]);
        assert!(titanium_update(0x14cb, &body[..21]).is_err());
    }
    #[test]
    fn position_updates_carry_velocity_from_deltas_and_input_from_animation() {
        let motion = |deltas: [i32; 3], animation: i32, heading: u32| {
            let bits = |value: i32, width: u32| u32::try_from(value & ((1 << width) - 1)).unwrap();
            let mut body = [0; 22];
            body[6..10].copy_from_slice(&(bits(animation, 10) << 19).to_le_bytes());
            body[10..14].copy_from_slice(&(bits(deltas[1], 13) << 19).to_le_bytes());
            body[14..18].copy_from_slice(&(bits(deltas[0], 13) | heading << 13).to_le_bytes());
            body[18..22].copy_from_slice(&bits(deltas[2], 13).to_le_bytes());
            let Some(WorldEvent::Position {
                velocity, forward, ..
            }) = titanium_update(0x14cb, &body).unwrap()
            else {
                panic!("position");
            };
            (velocity, forward)
        };
        let close = |(velocity, forward): ([f32; 3], f32), (want, input): ([f32; 3], f32)| {
            velocity.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-3)
                && (forward - input).abs() < 1e-6
        };
        // P99 sends deltas, 1/64 of a unit per 50 ms each, and the animation
        // value in fortieths of an input.
        assert!(close(
            motion([64, -32, 8], 20, 0),
            ([20.0, -10.0, 2.5], 0.5)
        ));
        // Newer EQEmu sends no deltas, only the animation value, whatever
        // the heading.
        assert!(close(motion([0; 3], 20, 512), ([0.0; 3], 0.5)));
        assert!(close(motion([0; 3], -8, 0), ([0.0; 3], -0.2)));
        // Standing still.
        assert!(close(motion([0; 3], 0, 512), ([0.0; 3], 0.0)));
    }
    #[test]
    #[allow(clippy::float_cmp)] // Exactly representable fixed-point fixture values.
    fn p99_compact_positions_carry_coordinates_and_heading_without_motion() {
        // Coordinates in eighths of a unit, as 19-bit two's complement.
        let field = |eighths: i32| u128::try_from(eighths & 0x7ffff).unwrap();
        let bits = field(100) | field(-24) << 19 | field(-2002) << 38 | 512u128 << 64;
        let mut body = [0; 12];
        body[..2].copy_from_slice(&42u16.to_le_bytes());
        body[2..].copy_from_slice(&bits.to_le_bytes()[..10]);
        assert_eq!(
            titanium_update(0x3a2b, &body).unwrap(),
            Some(WorldEvent::Position {
                spawn_id: 42,
                position: Position {
                    x: -250.25,
                    y: 12.5,
                    z: -3.0,
                    heading: 128.0,
                },
                velocity: [0.0; 3],
                forward: 0.0,
            })
        );
        assert!(titanium_update(0x3a2b, &body[..11]).is_err());
    }
    #[test]
    fn profile_and_spawn_keep_distinct_axes_and_allow_default_model_size() {
        // Entirely synthetic data: never embed profiles captured from a real account.
        let mut profile = vec![0; 19592];
        let mut spawn = vec![0; 385];
        for (offset, value) in [
            (13116, 11.0f32),
            (13120, 22.0),
            (13124, 33.0),
            (13128, 28.125),
        ] {
            profile[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        profile[8..12].copy_from_slice(&1u32.to_le_bytes());
        profile[20] = 3;
        for (index, value) in [71u32, 82, 93, 104, 115, 126, 137].into_iter().enumerate() {
            let offset = 2236 + index * 4;
            profile[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        profile[124..128].copy_from_slice(&215u32.to_le_bytes());
        profile[4548..4552].copy_from_slice(&75u32.to_le_bytes());
        for index in 0..8 {
            let offset = 132 + index * 4;
            profile[offset..offset + 4]
                .copy_from_slice(&(1000u32 + u32::try_from(index).unwrap()).to_le_bytes());
        }
        profile[4360..4364].copy_from_slice(&42u32.to_le_bytes());
        profile[4364..4368].copy_from_slice(&u32::MAX.to_le_bytes());
        spawn[340..344].copy_from_slice(&7u32.to_le_bytes());
        spawn[0x57] = 110;
        profile[12940..12947].copy_from_slice(b"Example");
        let mut player = titanium_player(&profile, &spawn, 256.0).unwrap();
        assert_eq!(player.name, "Example");
        assert_eq!(player.posture, Some(PostureState::Sitting));
        // Stock EQEmu saves the heading on the 512-unit scale itself.
        let stock = titanium_player(&profile, &spawn, 512.0).unwrap();
        assert!((stock.position.heading - 28.125).abs() < 0.001);
        assert_eq!(
            player.base_attributes,
            Some(BaseAttributes {
                strength: 71,
                stamina: 82,
                charisma: 93,
                dexterity: 104,
                intelligence: 115,
                agility: 126,
                wisdom: 137,
            })
        );
        assert!((player.position.x - 11.0).abs() < 0.001);
        assert!((player.position.y - 22.0).abs() < 0.001);
        assert!((player.position.heading - 56.25).abs() < 0.001);
        assert_eq!(player.memorized_spells[0], Some(42));
        assert_eq!(player.memorized_spells[1], None);
        assert_eq!(player.deity, Some(215));
        assert_eq!(player.skills.as_ref().unwrap().len(), 100);
        assert_eq!(player.skills.as_ref().unwrap()[22], 75);
        player.apply_skill(22, 1);
        assert_eq!(player.skills.as_ref().unwrap()[22], 1);
        player.apply_skill(u32::MAX, 999);
        assert_eq!(player.skills.as_ref().unwrap().len(), 100);
        player.apply_skill(22, 0);
        assert_eq!(player.skills.as_ref().unwrap()[22], 0);
        assert_eq!(
            player.spell_refresh_ms,
            Some([1000, 1001, 1002, 1003, 1004, 1005, 1006, 1007])
        );
        profile[13116..13120].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(titanium_player(&profile, &spawn, 256.0).is_err());
    }

    #[test]
    fn the_titanium_profile_lists_languages_and_disciplines() {
        let mut profile = vec![0; 19592];
        let mut spawn = vec![0; 385];
        spawn[340..344].copy_from_slice(&7u32.to_le_bytes());
        // The Common Tongue at 100 and Vah Shir, language 24, at 25.
        profile[13084] = 100;
        profile[13084 + 24] = 25;
        // A discipline in the list's first slot.
        profile[5508..5512].copy_from_slice(&4585u32.to_le_bytes());
        let mut player = titanium_player(&profile, &spawn, 256.0).unwrap();
        let mut languages = player.languages.clone().unwrap();
        assert_eq!(languages.len(), 28);
        assert_eq!((languages[0], languages[24]), (100, 25));
        assert_eq!(player.disciplines.as_ref().unwrap()[..2], [4585, 0]);
        // A language's skill update names skill 100 plus its number.
        player.apply_skill(LANGUAGE_SKILLS + 24, 26);
        languages[24] = 26;
        assert_eq!(player.languages.as_ref(), Some(&languages));
        // Beyond the list, or beyond a byte, it changes nothing.
        player.apply_skill(LANGUAGE_SKILLS + 28, 5);
        player.apply_skill(LANGUAGE_SKILLS + 24, 256);
        assert_eq!(player.languages.as_ref(), Some(&languages));
        // The skills stay apart.
        assert_eq!(player.skills.as_ref().unwrap()[24], 0);
    }

    #[test]
    fn the_far_clip_comes_from_the_zone_header() {
        // Synthetic header shaped like Titanium's 700-byte OP_NewZone.
        let mut header = vec![0; 700];
        header[516..520].copy_from_slice(&450.0f32.to_le_bytes());
        assert_eq!(titanium_far_clip(&header), Some(450.0));
        assert_eq!(titanium_far_clip(&header[..519]), None);
        header[516..520].copy_from_slice(&0.0f32.to_le_bytes());
        assert_eq!(titanium_far_clip(&header), None);
        // EQMac's 572-byte header keeps it 4 bytes sooner.
        let mut header = vec![0; 572];
        header[512..516].copy_from_slice(&300.0f32.to_le_bytes());
        assert_eq!(eqmac_far_clip(&header), Some(300.0));
        assert_eq!(eqmac_far_clip(&header[..571]), None);
        header[512..516].copy_from_slice(&f32::INFINITY.to_le_bytes());
        assert_eq!(eqmac_far_clip(&header), None);
    }

    #[test]
    fn world_short_names_come_from_log_server_settings() {
        // Synthetic body shaped like a captured Titanium OP_LogServer (266 bytes).
        let mut body = vec![0; 266];
        body[32..44].copy_from_slice(b"ExampleWorld");
        assert_eq!(titanium_world_name(&body).unwrap(), "ExampleWorld");
        assert!(titanium_world_name(&body[..63]).is_err());
        body[32..44].fill(0);
        assert!(titanium_world_name(&body).is_err());
        body[32..36].copy_from_slice(b"a b\x01");
        assert!(titanium_world_name(&body).is_err());
    }

    #[test]
    fn skill_updates_preserve_unknown_ids_and_reject_partial_packets() {
        let body = [22, 0, 0, 0, 75, 0, 0, 0];
        assert_eq!(
            titanium_update(0x6a93, &body).unwrap(),
            Some(WorldEvent::Skill {
                skill_id: 22,
                value: 75
            })
        );
        for length in 0..8 {
            assert!(titanium_update(0x6a93, &body[..length]).is_err());
        }
        let mut unknown = body;
        unknown[..4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(
            titanium_update(0x6a93, &unknown).unwrap(),
            Some(WorldEvent::Skill {
                skill_id: u32::MAX,
                value: 75
            })
        );
    }

    #[test]
    fn target_health_preserves_id_and_rejects_invalid_percentages() {
        assert_eq!(
            titanium_update(0x0695, &[0x34, 0x12, 75]).unwrap(),
            Some(WorldEvent::HealthPercent {
                spawn_id: 0x1234,
                percent: 75
            })
        );
        for body in [&[][..], &[1], &[1, 2], &[1, 2, 101], &[1, 2, 100, 0]] {
            assert!(titanium_update(0x0695, body).is_err());
        }
    }

    #[test]
    fn resource_updates_reject_truncation_and_preserve_values() {
        let mut hp = [0; 10];
        hp[..4].copy_from_slice(&27u32.to_le_bytes());
        hp[4..8].copy_from_slice(&40u32.to_le_bytes());
        hp[8..].copy_from_slice(&7u16.to_le_bytes());
        assert_eq!(
            titanium_update(0x3bcf, &hp).unwrap(),
            Some(WorldEvent::HitPoints {
                spawn_id: 7,
                current: 27,
                maximum: 40,
                items: ItemHitPoints::LeftOut,
            })
        );
        // Negative HP, dying or below the equipped item bonus, stays negative.
        hp[..4].copy_from_slice(&(-2i32).to_le_bytes());
        assert_eq!(
            titanium_update(0x3bcf, &hp).unwrap(),
            Some(WorldEvent::HitPoints {
                spawn_id: 7,
                current: -2,
                maximum: 40,
                items: ItemHitPoints::LeftOut,
            })
        );
        hp[4..8].copy_from_slice(&(-1i32).to_le_bytes());
        assert!(titanium_update(0x3bcf, &hp).is_err());
        for (opcode, minimum) in [(0x3bcf, 10), (0x4839, 16), (0x5ecd, 8)] {
            for length in 0..minimum {
                assert!(titanium_update(opcode, &vec![0; length]).is_err());
            }
        }
        let mut experience = [0; 8];
        experience[..4].copy_from_slice(&165u32.to_le_bytes());
        assert_eq!(
            titanium_update(0x5ecd, &experience).unwrap(),
            Some(WorldEvent::Experience(165))
        );
    }

    #[test]
    fn batched_spawn_decode_preserves_ids_kinds_and_negative_coordinates() {
        let mut body = vec![0; 385 * 2];
        for (index, record) in body.as_chunks_mut::<385>().0.iter_mut().enumerate() {
            record[7..14].copy_from_slice(b"Fixture");
            record[83] = if index == 0 { 1 } else { 3 };
            record[86] = if index == 0 { 64 } else { 200 };
            // The posture byte: standing, and a corpse's 120.
            record[87] = if index == 0 { 100 } else { 120 };
            record[331] = if index == 0 { 40 } else { 255 };
            record[75..79].copy_from_slice(&6f32.to_le_bytes());
            record[284..288].copy_from_slice(&42u32.to_le_bytes());
            record[340..344].copy_from_slice(&u32::try_from(index + 10).unwrap().to_le_bytes());
            record[94..98].copy_from_slice(&((0x7ffffu32 - 7) << 10).to_le_bytes());
            record[106..110].copy_from_slice(&(1024u32 << 13).to_le_bytes());
            // An animation value of 12 on the first.
            if index == 0 {
                record[98..102].copy_from_slice(&(12u32 << 19).to_le_bytes());
            }
            // A default NPC's walk and run, and a second record's bad speeds.
            let (walk, run) = if index == 0 {
                (0.45f32, 1.25f32)
            } else {
                (f32::NAN, -1.0)
            };
            record[324..328].copy_from_slice(&walk.to_le_bytes());
            record[233..237].copy_from_slice(&run.to_le_bytes());
        }
        // Synthetic credentials only; prove the odd record length does not reset XOR phase.
        let clear = body.clone();
        crate::p99::session_xor(&mut body, b"FAKEKEY123").unwrap();
        let mut wrong_phase = body.clone();
        for record in wrong_phase.as_chunks_mut::<385>().0 {
            crate::p99::session_xor(record, b"FAKEKEY123").unwrap();
        }
        assert_ne!(wrong_phase, clear);
        crate::p99::session_xor(&mut body, b"FAKEKEY123").unwrap();
        assert_eq!(body, clear);
        let spawns = titanium_spawns(&body).unwrap();
        assert_eq!(spawns.len(), 2);
        assert_eq!(spawns[0].kind, SpawnKind::Npc);
        assert_eq!(spawns[0].class, Some(40));
        assert_eq!(spawns[1].class, Some(255));
        assert_eq!(spawns[1].kind, SpawnKind::NpcCorpse);
        assert_eq!(spawns[1].spawn_id, 11);
        // The record's speeds, and none for a bad one rather than no spawn.
        assert_eq!((spawns[0].walk_speed, spawns[0].run_speed), (0.45, 1.25));
        assert_eq!((spawns[1].walk_speed, spawns[1].run_speed), (0.0, 0.0));
        // Health out of range is no health at all.
        assert_eq!(
            (spawns[0].hp_percent, spawns[1].hp_percent),
            (Some(64), None)
        );
        // The byte after health is the program's posture (R24).
        assert_eq!(
            (spawns[0].posture, spawns[1].posture),
            (
                Some(PostureState::Standing),
                Some(PostureState::Unknown(120))
            )
        );
        assert!((spawns[0].position.x + 1.0).abs() < 0.001);
        assert!((spawns[0].position.heading - 256.0).abs() < 0.001);
        // The record's forward input, from its animation value.
        assert!((spawns[0].forward - 0.3).abs() < 1e-6);
        assert!(spawns[1].forward.abs() < 1e-6);
        assert!(titanium_spawns(&body[..769]).is_err());
        assert_eq!(
            titanium_update(0x55bc, &11u32.to_le_bytes()).unwrap(),
            Some(WorldEvent::Despawn(11))
        );
        assert!(titanium_update(0x55bc, &[0; 3]).is_err());
        body[75..79].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(titanium_spawns(&body).is_err());
    }

    #[test]
    fn a_stun_and_a_charm_are_read_from_titaniums_messages() {
        assert_eq!(
            titanium_update(0x1e51, &1500u32.to_le_bytes()).unwrap(),
            Some(WorldEvent::Stun(Some(std::time::Duration::from_millis(
                1500
            ))))
        );
        assert_eq!(
            titanium_update(0x1e51, &[0; 4]).unwrap(),
            Some(WorldEvent::Stun(None))
        );
        let mut charm = [0u8; 12];
        charm[..4].copy_from_slice(&553u32.to_le_bytes());
        charm[4..8].copy_from_slice(&581u32.to_le_bytes());
        charm[8..].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(
            titanium_update(0x12e5, &charm).unwrap(),
            Some(WorldEvent::Charm(crate::control::Charm {
                owner_id: Some(553),
                pet_id: 581,
                charmed: true,
            }))
        );
        assert!(titanium_update(0x1e51, &[0; 8]).is_err());
        assert!(titanium_update(0x12e5, &[0; 6]).is_err());
    }

    #[test]
    fn the_target_the_server_sets_and_the_targets_target_are_read() {
        assert_eq!(
            titanium_update(0x1477, &581u32.to_le_bytes()).unwrap(),
            Some(WorldEvent::Target(Some(581)))
        );
        assert_eq!(
            titanium_update(0x1477, &[0; 4]).unwrap(),
            Some(WorldEvent::Target(None))
        );
        assert_eq!(
            titanium_update(0x6a12, &553u32.to_le_bytes()).unwrap(),
            Some(WorldEvent::TargetOfTarget(Some(553)))
        );
        assert!(titanium_update(0x1477, &[0; 2]).is_err());
        assert!(titanium_update(0x6a12, &[0; 8]).is_err());
    }

    #[test]
    fn rewards_and_eqemus_ding_are_read() {
        let mut quest = vec![0; 68];
        quest[..4].copy_from_slice(&581u32.to_le_bytes());
        quest[32..36].copy_from_slice(&2u32.to_le_bytes());
        assert_eq!(
            titanium_update(0x541e, &quest).unwrap(),
            Some(WorldEvent::Reward(crate::rewards::Reward {
                giver_id: Some(581),
                coins: Coins {
                    platinum: 2,
                    ..Coins::default()
                },
                ..crate::rewards::Reward::default()
            }))
        );
        assert_eq!(
            titanium_update(0x541e, &crate::rewards::DING).unwrap(),
            Some(WorldEvent::Ding)
        );
        let mut cash = [0; 16];
        cash[..4].copy_from_slice(&7u32.to_le_bytes());
        assert_eq!(
            titanium_update(0x4c8c, &cash).unwrap(),
            Some(WorldEvent::Reward(crate::rewards::Reward {
                coins: Coins {
                    copper: 7,
                    ..Coins::default()
                },
                ..crate::rewards::Reward::default()
            }))
        );
        assert!(titanium_update(0x541e, &quest[..64]).is_err());
        assert!(titanium_update(0x4c8c, &[0; 12]).is_err());
    }

    #[test]
    fn a_player_becoming_a_corpse_is_read() {
        let mut body = 7u32.to_le_bytes().to_vec();
        for value in [1748.0f32, 263.0, 27.0] {
            body.extend_from_slice(&value.to_le_bytes());
        }
        assert_eq!(
            titanium_update(0x4dbc, &body).unwrap(),
            Some(WorldEvent::BecameCorpse {
                spawn_id: 7,
                position: [263.0, 1748.0, 27.0],
            })
        );
        assert!(titanium_update(0x4dbc, &body[..12]).is_err());
    }

    #[test]
    fn a_sacrifice_offer_is_read() {
        let sacrifice: Vec<u8> = [581u32, 7, 0]
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        assert!(matches!(
            titanium_update(0x727a, &sacrifice).unwrap(),
            Some(WorldEvent::SacrificeOffer(offer)) if offer.caster_id == 581
        ));
        assert!(titanium_update(0x727a, &sacrifice[..8]).is_err());
    }

    #[test]
    fn a_stat_increase_is_read_as_the_program_reads_it_and_eqemus_form_is_not() {
        let body: Vec<u8> = [7u32, 1, 5]
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect();
        assert_eq!(
            titanium_update(0x5b7b, &body).unwrap(),
            Some(WorldEvent::StatsChanged(crate::stats::StatIncrease {
                spawn_id: 7,
                stat: 1,
                amount: 5,
            }))
        );
        assert!(titanium_update(0x5b7b, &[0; 141]).is_err());
    }

    #[test]
    fn disciplines_and_reuse_timers_are_read() {
        let record = |fields: &[u32]| -> Vec<u8> {
            fields
                .iter()
                .flat_map(|field| field.to_le_bytes())
                .collect()
        };
        let mut slots = [0; 100];
        slots[0] = 4585;
        assert!(matches!(
            titanium_update(0x7180, &record(&slots)).unwrap(),
            Some(WorldEvent::Disciplines(list)) if list[..2] == [4585, 0]
        ));
        assert!(matches!(
            titanium_update(0x53df, &record(&[2, 1800, 0])).unwrap(),
            Some(WorldEvent::DisciplineReuse(reuse)) if reuse.timer == 2
        ));
        assert!(matches!(
            titanium_update(0x6a00, &record(&[7, 5030, 5000])).unwrap(),
            Some(WorldEvent::LinkedReuse(reuse))
                if reuse.remaining == std::time::Duration::from_secs(30)
        ));
        assert!(titanium_update(0x7180, &record(&slots[..99])).is_err());
        assert!(titanium_update(0x53df, &record(&[2, 1800])).is_err());
        assert!(titanium_update(0x6a00, &record(&[7, 5030])).is_err());
    }

    #[test]
    fn the_end_of_hiding_is_read_and_carries_nothing() {
        assert_eq!(
            titanium_update(0x48c2, &[]).unwrap(),
            Some(WorldEvent::HideAndSneakEnded)
        );
        assert!(titanium_update(0x48c2, &[0]).is_err());
    }

    #[test]
    fn unknown_packet_is_not_misclassified() {
        assert!(titanium_update(0xffff, &[]).unwrap().is_none());
    }

    #[test]
    fn deaths_turn_entities_into_matching_corpses_and_coins_total_copper() {
        assert_eq!(SpawnKind::Npc.corpse(), SpawnKind::NpcCorpse);
        assert_eq!(SpawnKind::Player.corpse(), SpawnKind::PlayerCorpse);
        assert_eq!(SpawnKind::NpcCorpse.corpse(), SpawnKind::NpcCorpse);
        assert_eq!(SpawnKind::Unknown(9).corpse(), SpawnKind::Unknown(9));
        let mut money = [0u8; 16];
        money[..4].copy_from_slice(&1i32.to_le_bytes());
        money[12..].copy_from_slice(&5i32.to_le_bytes());
        let Some(WorldEvent::Coins(coins)) = titanium_update(0x267c, &money).unwrap() else {
            panic!("money update");
        };
        assert_eq!(coins.total_copper(), 1005);
        money[4..8].copy_from_slice(&(-1i32).to_le_bytes());
        assert!(titanium_update(0x267c, &money).is_err());
        let mut profile = vec![0; 19592];
        profile[4432..4436].copy_from_slice(&3u32.to_le_bytes());
        assert_eq!(titanium_coins(&profile).unwrap().gold, 3);
        assert!(titanium_coins(&profile[1..]).is_err());
    }
}
