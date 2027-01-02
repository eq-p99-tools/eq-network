# eq-network

Reusable Rust networking crates for native EverQuest-compatible clients. The
workspace holds the protocol code shared by
[`eq-client`](https://github.com/eq-p99-tools/eq-client), the graphical desktop
client,
[`p99-login-proxy`](https://github.com/eq-p99-tools/p99-login-proxy),
[`p99-logger-client`](https://github.com/eq-p99-tools/p99-logger-client), and the
native mobile client.

The high-level client logs in, plays on the configured world or the one the
player chooses from the login server's list, lists, creates and enters
characters, and runs a zone session: it reports typed world state
(`WorldEvent`, in a `ClientEvent::World`) and carries out typed commands
(`ClientCommand`), reconnects, and shuts down cooperatively. Chat arrives
structured, with item-link data, for consumers that only talk.

## Server types

| Server type | Protocol | For |
| --- | --- | --- |
| `Project1999` | Titanium, with P99's protection | Project 1999 |
| `EqEmu` | Titanium | A stock EQEmu server |
| `Quarm` | Windows TAKP/`EQMac` | Project Quarm |
| `Takp` | Windows TAKP/`EQMac` | A stock TAKP server |
| `EqEmuRof2` | RoF2 (placeholder) | In a build with the `rof2` feature (off by default) a session logs in, chooses a character and enters its zone, then camps, sits, talks, walks, targets, considers, toggles auto-attack, casts memorized spells, clicks doors and lists who is online; the rest of its commands are refused. Without the feature a configuration naming it is refused before anything is sent |

Each server type names the client generation's wire it speaks and provides the
features it offers. Every session reports the `Capability` values it offers,
so a front end can grey out the rest. The session answers each server the way
that server's original client does.

### What each server type offers

This table lists every capability and what each server type's sessions list on
`main`. A test (`session/zone/readme_tests.rs`) holds it to
[`servers.rs`](crates/eq-network/src/client/session/servers.rs), which decides,
so a change there edits a row here. **Yes** is offered, and **Left to the
player** is listed among the player's choices.

P99 offers the existing Titanium features without waiting for a check on P99;
[P99 Titanium feature offers](docs/p99-feature-offers.md) lists the ones whose
check there is pending. A front end goes by the capabilities its own session
reports, from the revision of this library that its lockfile resolves. Offered
is not the same as verified live: the
[public-server gap report](docs/public-server-gaps.md) separates implemented,
disabled, unverified and server-restricted features, with the evidence for
each.

| Capability | What it covers | P99 | EQEmu | Quarm | TAKP |
| --- | --- | :-: | :-: | :-: | :-: |
| **Moving and the world** | | | | | |
| `Moving` | Walking and running | Yes | Yes | Yes | Yes |
| `Jumping` | Jumping | Yes | Yes | Yes | Yes |
| `Falling` | Falling, which the server takes from the client | Yes | Yes | Yes | Yes |
| `Posture` | Sitting, standing and ducking | Yes | Yes | Yes | Yes |
| `Swimming` | Swimming in the zone's water | Yes | Yes | – | – |
| `EnvironmentalDamage` | Reporting falls, and drowning or lava where offered | Yes | Yes | Yes | Yes |
| `Drowning` | Reporting drowning, through `EnvironmentalDamage` | Yes | Yes | – | – |
| `LavaHeat` | Reporting lava's heat, through `EnvironmentalDamage` | Yes | Yes | – | – |
| `ColdWater` | Reporting the cold of Velious water, through `EnvironmentalDamage` | Yes | Yes | – | – |
| `Zoning` | Crossing zone lines and being moved between zones | Yes | Yes | Yes | Yes |
| `Camping` | Camping to the character list | Yes | Yes | Yes | Yes |
| `Doors` | Opening doors | Yes | Yes | Yes | Yes |
| `GroundItems` | Picking up items from the ground | Yes | Yes | Yes | Yes |
| `GroundDropping` | Putting an item from the cursor on the ground | Yes | Yes | – | – |
| `BoatRiding` | Riding a boat and zoning with it | Yes | Yes | – | – |
| `BoatControl` | Taking and releasing a boat you stand on | Yes | Yes | – | – |
| `Map` | The in-game map, drawn from the installation's map files | Left to the player | Yes | – | – |
| `GameplayDepartures` | Opt-in departures from the original client's movement, memorization and casting rules, listed while they are under test | Yes | Yes | Yes | Yes |
| **Combat, abilities and spells** | | | | | |
| `Targeting` | Choosing a target | Yes | Yes | Yes | Yes |
| `Combat` | Considering and attacking | Yes | Yes | Yes | Yes |
| `RangedCombat` | Firing a bow or throwing a weapon | Yes | Yes | – | – |
| `WeaponStances` | `/sheathe` and `/aggressive` | Yes | Yes | – | – |
| `Shielding` | A Warrior's `/shield` (source-derived) | – | Yes | Yes | Yes |
| `ApplyingPoison` | A Rogue's Apply Poison (the EQMac flow is inferred from Titanium's) | Yes | Yes | Yes | Yes |
| `Abilities` | Kick, bash, taunt, hide, sneak, forage and the like | Yes | Yes | Yes | Yes |
| `KnightAbilities` | Lay on Hands and Harm Touch | Yes | Yes | – | – |
| `UsingDisciplines` | Disciplines the server lists, for every melee class; on P99 any the host picks by name; on TAKP and Quarm by the server's number for the class (source-derived) | Yes | Yes | Yes | Yes |
| `DisciplineReuse` | A bare `/disc`, asking when a discipline may next be used (source-derived; not yet checked on P99) | Yes | – | Yes | Yes |
| `Tracking` | The tracking window | Yes | Yes | – | – |
| `Pets` | Commanding a pet (source-derived on TAKP and Quarm, not yet checked live) | Yes | Yes | Yes | Yes |
| `Casting` | Casting memorized spells | Yes | Yes | Yes | Yes |
| `StoppingCasts` | `/stopcast`, ending your own cast without moving | Yes | Yes | – | – |
| `Spellbook` | Memorizing, scribing and forgetting spells | Yes | Yes | Yes | Yes |
| `Meditation` | Reporting the Meditate button in the spellbook | Yes | – | – | – |
| `MovingSpells` | Moving a spell within the spellbook (source-derived on TAKP and Quarm, not yet checked live) | Yes | Yes | Yes | Yes |
| `DeletingSpells` | Deleting a spell from the spellbook (source-derived on TAKP and Quarm, not yet checked live) | – | Yes | Yes | Yes |
| `CancellingBuffs` | Cancelling a beneficial buff (source-derived on TAKP and Quarm, not yet checked live) | Yes | Yes | Yes | Yes |
| `StoppingSongs` | Stopping a Bard song | Yes | Yes | – | – |
| `Melody` | A Bard's `/melody`, played by the host | Yes | Yes | – | – |
| `BardRefreshTimers` | The Titanium program's gem timers for a Bard, kept by the host | Yes | Yes | – | – |
| `SpellScribeUtility` | Titanium's guarded `/spellscribe` (see [the note](docs/spellscribe.md)) | Yes | Yes | – | – |
| `AlternateAdvancement` | Training and activating AAs and setting the experience split; on TAKP only the split (source-derived, not yet checked live) | – | Yes | – | Yes |
| `PointPurchases` | Adventure and leadership point purchases | – | Yes | – | – |
| **Items and coin** | | | | | |
| `Inventory` | Moving and using items in the inventory and the bank | Yes | Yes | Yes | Yes |
| `Meals` | Eating and drinking | Yes | Yes | Yes | Yes |
| `Trading` | Buying from and selling to merchants | Yes | Yes | Yes | Yes |
| `MerchantOffers` | Showing what a merchant pays | Yes | Yes | – | – |
| `Giving` | Handing items to NPCs and trading with players | Yes | Yes | Yes | Yes |
| `Looting` | Looting corpses | Yes | Yes | Yes | Yes |
| `Corpses` | Consenting, summoning and dragging corpses (source-derived on TAKP and Quarm, not yet checked live; /corpsedrop on Quarm only, /deny on neither) | Yes | Yes | Yes | Yes |
| `Tradeskills` | Combining in your own containers (source-derived on TAKP and Quarm, not yet checked live) | Yes | Yes | Yes | Yes |
| `WorldContainers` | Combining in world containers such as forges (source-derived on TAKP and Quarm, not yet checked live; a close leaves the items inside there) | Yes | Yes | Yes | Yes |
| `Reading` | Reading books and notes | Yes | Yes | Yes | Yes |
| `BankerChange` | Changing coins at a banker | Yes | Yes | – | – |
| `DestroyingCoins` | Destroying coins on the cursor | Yes | Yes | – | – |
| `Splitting` | Sharing coin with the group (source-derived on TAKP and Quarm, not yet checked live) | Yes | Yes | Yes | Yes |
| `BazaarSearching` | Searching the Bazaar's traders, read only (source-derived, not yet checked live) | – | Yes | Yes | Yes |
| `BazaarBrowsing` | Browsing a trader's wares, read only | – | – | – | – |
| `Bandoliers` | Saving and clearing bandolier sets | – | Yes | – | – |
| `BandolierSwap` | Swapping to a bandolier set | – | Yes | – | – |
| `PotionBelt` | Setting and clearing the potion belt's slots | – | – | – | – |
| `UsingPotionBelt` | Using the item a potion belt slot names | – | – | – | – |
| **People** | | | | | |
| `Talking` | Chat channels and item links | Yes | Yes | Yes | Yes |
| `ChatChannels` | The chat server's channels, once the world has offered a chat server | Yes | Yes | – | – |
| `Who` | `/who` | Yes | Yes | Yes | Yes |
| `FriendsWho` | Friends online | Yes | Yes | Yes | Yes |
| `Grouping` | Groups | Yes | Yes | Yes | Yes |
| `LookingForGroup` | `/lfg` | Yes | Yes | – | – |
| `Raiding` | Raids | Yes | Yes | – | – |
| `RaidGroupLeaders` | Taking a raid group leader's mark from a member; no server handles it | – | – | – | – |
| `Listing` | AFK, anonymous and roleplaying | Yes | Yes | Yes | Yes |
| `AnsweringListPolls` | Optional silent automatic handling of item list offers and checks | Yes | – | – | – |
| `Rolling` | `/random` (source-derived on TAKP and Quarm, not yet checked live) | Yes | Yes | Yes | Yes |
| `Emoting` | `/emote` (source-derived on TAKP and Quarm, not yet checked live; animations Titanium only) | Yes | Yes | Yes | Yes |
| `Yelling` | `/yell`, a call for help to players nearby (source-derived on TAKP and Quarm, not yet checked live) | Yes | Yes | Yes | Yes |
| `Assisting` | `/assist` (source-derived on TAKP and Quarm, not yet checked live) | Yes | Yes | Yes | Yes |
| `Petitioning` | Petitions to the server's staff (source-derived on TAKP and Quarm, not yet checked live; Quarm runs with petitions off and says so) | Yes | Yes | Yes | Yes |
| `PetitionQueue` | `/viewpetition` and `/deletepetition` | Yes | Yes | – | – |
| `ReportingBugs` | Bug reports (source-derived on TAKP and Quarm, not yet checked live) | Yes | Yes | Yes | Yes |
| `SendingFeedback` | Feedback, which stock EQEmu drops unread, as it drops the original client's | Yes | Yes | – | – |
| `PlayerInspection` | Inspecting other players | Yes | Yes | – | – |
| `InspectAnswer` | Answering another player's inspection (source-derived on TAKP and Quarm, not yet checked live) | Yes | Yes | Yes | Yes |
| `GuildRoster` | A guild member's side of a guild | Yes | Yes | – | – |
| `GuildManagement` | An officer's and a leader's side of a guild | Yes | Yes | – | – |
| `GuildWars` | `/guildwar` and `/guildpeace` | – | Yes | – | – |
| `Surnaming` | `/surname` (source-derived) | Yes | Yes | Yes | Yes |
| `Titling` | Choosing a title or a suffix (source-derived) | – | Yes | – | – |
| **Server prompts and events** | | | | | |
| `Training` | Training skills at a guildmaster (source-derived on TAKP and Quarm, not yet checked live; languages held there) | Yes | Yes | Yes | Yes |
| `Resurrection` | Accepting or declining a resurrection (source-derived on TAKP and Quarm, not yet checked live) | Yes | Yes | Yes | Yes |
| `Translocate` | Accepting or declining a translocate | Yes | Yes | Yes | Yes |
| `Sacrifice` | Accepting or declining a sacrifice (source-derived on TAKP and Quarm, not yet checked live) | – | Yes | Yes | Yes |
| `Dueling` | Challenging to a duel and answering a challenge (source-derived on TAKP and Quarm, not yet checked live) | Yes | Yes | Yes | Yes |
| `DecliningDuels` | EQMac's `/decline` of a waiting challenge (source-derived) | – | – | Yes | Yes |
| `CorpseAutoConsent` | Corpse consent for the whole group, raid or guild | Yes | Yes | – | – |
| `ServerDialogs` | Answering server dialogs | Yes | Yes | – | – |
| `Tasks` | Taking and cancelling tasks and asking for task timers (source-derived) | – | Yes | – | – |
| `BleedingOut` | Reporting a death the server leaves to the client | – | – | – | Yes |
| `ServerTicks` | Showing when the regeneration tick lands | Yes | Yes | – | – |
| `ShowingHelm` | Showing or hiding your helm to others | Yes | Yes | – | – |
| `TellingGear` | Telling others what you put on and take off | Yes | Yes | – | – |
| `ServerFilters` | Keeping the server filters for every zone-in | Yes | Yes | Yes | Yes |
| `ServerFiltersAtOnce` | Sending a change of the server filters at once | Yes | Yes | – | – |
| `Rewinding` | `/rewind` | Yes | Yes | – | – |
| `ServerReports` | `/movelog` and `/webupdate` | Yes | Yes | – | – |
| `ItemLists` | Requesting item list status, joining and answering checks by hand | Yes | – | – | – |

Some capabilities depend on the session, not only on the server type:

- `GameplayDepartures`: every server type lists them today while they are
  under test. Each starts off.
- `AnsweringListPolls`: off by default. A player who enables this departure
  handles item lists without dialogs: joins offered lists, confirms plain
  checks and answers numbered checks by supplying the requested number locally
  before confirming. Show one line for `Confirmed`. See [Project 1999 item lists](docs/api/people.md#project-1999-item-lists).
- `ChatChannels`: listed only when the world offered a chat server at login.
- `Talking`: all chat a host asks for is paced, at most 10 lines in any 5 s
  and 12 shout, auction, out-of-character, tell, channel messages and chat
  server commands but those that reach no one else in any
  60 s, on every server type. The numbers are inferred, and the pace is a
  departure that only makes the client slower; see
  [Chat pacing](docs/api/people.md#chat-pacing).
- `Petitioning`, `ReportingBugs` and `SendingFeedback`: a person reads every
  report. See [petitions, bug reports and feedback](docs/api/people.md#petitions-bug-reports-and-feedback).

On P99 the map is left to the player: the session runs it but lists it among
the player's choices. The world is also told what machine the player entered
on, once a week, just before entering the world, when the host supplies it
(`ClientConfig::sysinfo`). No other server type sends that report.

The [API contract](API-CONTRACT.md) describes command and event semantics.
Use the following guides for implementation details and evidence.

| Area | Guides |
| --- | --- |
| Movement | [Input readiness](docs/movement-input-readiness.md), [movement history](docs/protocol/movement-history.md), [horizontal swimming](docs/protocol/owned-swimming.md), [boat riding](docs/boat-riding.md), [boat control](docs/boat-control.md) |
| Character and spells | [Training](docs/training.md), [EQMac profile skills](docs/eqmac-profile-skills.md), [memorization](docs/memorization-updates.md), [beneficial buff cancellation](docs/buff-cancellation.md), [Quarm combat](docs/quarm-combat.md) |
| Inventory and trade | [Carried-stack mass](docs/carried-stack-mass-bound.md), [cursor destruction](docs/cursor-destruction.md), [P99 manual combines](docs/p99-manual-combines.md), [EQMac world objects](docs/eqmac-world-objects.md), [EQMac looting](docs/eqmac-looting.md), [Quarm merchants](docs/quarm-merchants.md) |
| Reading, meals and consumption | [P99 reading](docs/p99-reading.md), [EQMac reading](docs/eqmac-reading.md), [Quarm scribe consumption](docs/quarm-consumption.md), [Quarm meals](docs/quarm-meals.md), [EQMac stamina](docs/protocol/eqmac-stamina.md) |
| Sessions | [EQMac world selection](docs/eqmac-world-reliability.md), [session termination](docs/session-termination.md) |

## Crates

| Crate | Responsibility |
| --- | --- |
| [`eq-network-transport`](crates/eq-network-transport) | SOE reliable-UDP framing, sequencing, fragmentation, compression, CRCs, and session I/O |
| [`eq-network-login`](crates/eq-network-login) | Login application packets, legacy credential encryption, and server-list codecs |
| [`eq-network-game`](crates/eq-network-game) | World and zone packets, validation, chat codecs, and protocol dialects |
| [`eq-network`](crates/eq-network) | Credentials, configuration, session lifecycle, commands, events, and bundled validation assets |

Applications normally depend only on `eq-network`. Proxies and protocol tools
can use the lower-level crates without pulling in the character-session engine.

A consumer that only listens runs the client with `Client::run`; one that
plays passes a command queue to `Client::run_with_commands`, whose commands the
session takes once the zone admits the player. Before that, the queue carries
the player's choices from the lists the session sends: the world from the login
server's (`WorldEvent::ServerSelection`, answered with
`ClientCommand::SelectServer`) when the configuration names none, and the
character from the world's (`WorldEvent::CharacterSelection`, answered with
`ClientCommand::SelectCharacter`) when it names none.

In a zone the session takes commands once a turn, and a turn ends at the next
packet or after 50 ms. A consumer that sends through a `CommandSender`, made
with the `Wake` it gave `Client::with_wake`, ends that wait as it sends, so
the session takes each command at once.

```rust,no_run
use eq_network::client::{
    CancellationToken, Client, ClientConfig, ClientIdentity, RunOptions,
};

# fn main() -> anyhow::Result<()> {
let config = ClientConfig::new(
    "EXAMPLE_ACCOUNT",
    "EXAMPLE_PASSWORD",
    "Project 1999: Green (Velious, PvE)",
    "ExampleCharacter",
);
let client = Client::new(config, ClientIdentity::new("example-host", "example-user"))?;
let cancel = CancellationToken::default();
client.run(&cancel, RunOptions::default(), |event| {
    println!("{event:?}");
    Ok(())
})?;
# Ok(())
# }
```

## Architecture and extension points

Hosts with an installed client can use
`Client::with_installed_assets(directory, settings_directory)` to defer file
checks until a server actually requests them. A nonempty world manifest also
needs the current spell-file CRC and byte size. Hashing runs on a cancellable
worker while the session continues servicing transport; `FilesChecking`
events report numeric progress, independently of admission.

On every server, P99 included, a requested file is answered from the
settings-directory cache when its installation, relative path, size and
modification time all match the cached entry; any other requested file is read
in full. Without a settings directory nothing is cached and every requested
file is read.

- **Limitation:** the cache cannot see an edit that keeps the file's size and
  restores its modification time. Such a file is answered from the cache until
  the server refuses it.
- **Refusal:** a generic integrity refusal ends the attempt and invalidates that
  challenge's operands. The next login rereads them (and its spell operand).
  The error names the files the server blamed, where it named any. No automatic reconnect or
  resubmission is added. Credential and world-play refusals do not touch the
  cache.
- **Warning:** login continues even when the world names a required file.
  `FilesOutdated` lists the files for the host to show and the next login
  rereads them. If the warning names no known file, the host shows a general
  warning and the next login rereads every file the world asked to check.
- **Unsaved invalidation:** if the invalidation cannot be saved, the provider
  deletes the cache file (best effort), keeps the diagnostic and reads every
  requested file for the rest of its life.
- **Clearing it by hand:** delete `asset-checksums-v1.json`
  (`eq_network::assets::CHECKSUM_CACHE_FILE`) from the settings directory
  passed to `with_installed_assets`. The next check rereads every file it
  requests.

Each layer owns one kind of change. Wire framing belongs in
`eq-network-transport`; login opcodes belong in `eq-network-login`; game packet
layouts and per-client-generation differences belong in `eq-network-game`;
connection policy and state transitions belong in `eq-network`.

The zone session is built from features, one per part of the game (doors,
looting, pets and so on), each implementing the session's `Feature` trait: it
records what the server says about its part, carries out the host's commands
for it, and reports what changed. Each server type (`client/session/servers.rs`)
names the client generation's wire it speaks and provides the features it
offers; a new server type starts with every feature off. See
[ARCHITECTURE.md](ARCHITECTURE.md) for the crates, the threads and the stages
of a session.

New client actions follow one path:

1. Add a typed request and its packet codec to `eq-network-game`, for each
   client generation that has it.
2. Add a `ClientCommand` variant that describes the action without exposing an
   opcode or byte layout to applications, and the `Capability` it needs.
3. Carry the command out in the feature that owns that part of the game, and
   report typed `WorldEvent` changes or results. A refusal says why, and names
   the official client's string for it where it has one.
4. Provide the feature from each server type that has it. `Project1999` offers
   what `EqEmu`'s Titanium path does unless P99's era lacks the feature or P99
   is known to refuse it; a Mac-era server type offers one from a read of that
   server's own handlers, labelled source-derived until it is checked live.
   Edit the README's row; its test says which.
5. Add packet fixtures or synthetic unit tests at the codec boundary, then a
   session test for the state transition.

A server-directed zone handoff is a connection-state transition: the game codec
decodes the offer, while the session engine closes the old zone session,
connects to the assigned endpoint, and reports `ConnectionState::Zoning` until
the new zone is ready.

The library carries no text from the official client's string table
(`eqstr_us.txt`). Where the game words something, such as a refusal or a `/who`
list, events name the string's eqstr id, so a front end shows the official
words from the player's own installation, with the library's own words as the
fallback.

The enums a front end matches to stay in step with the game, `WorldEvent`,
`GameCommand` (`ClientCommand`) and `ClientEvent`, are exhaustive on purpose: a
new event or command is a breaking change that names itself in the consumer's
build, rather than news a wildcard arm silently ignores. Configuration, status
and other protocol enums are non-exhaustive, and consumers should include a
wildcard arm when matching them. New server families should be represented as
explicit dialect/profile variants rather than conditionals in application code.

## Character creation

`WorldEvent::CharacterSelection.creation` offers a list-scoped `creation::Rules`
policy: classic P99, Titanium EQEmu, or EQMac TAKP/Quarm. Frontends use its race,
class, deity and starting-city choices with the world's expansion and PvP reports.
Titanium sends a city-choice index; EQMac sends the actual starting zone. The
server remains authoritative, including custom database restrictions.

`NewCharacter.face` is the base face. `cosmetics` holds hair, beard, eye and tattoo
choices. `Rules::appearance(race, gender)` offers valid controls, reconciles race
changes and composes the packed face detail for each wire format. Zero cosmetics
retain the default look for existing callers. `tutorial` opts into the Titanium
world's tutorial for the created character's first entry.

`ClientCommand::GenerateName` and `WorldEvent::NameSuggestion` carry both list and
request identities. Titanium uses the world's 72-byte name request; EQMac policies
select `creation::names::local`, because their worlds have no mapped opcode for
that request. The local phonemes are original data, not the official client tables.
Suggestions do not reserve names. World requests are single-flight; after a timeout,
a late response must be consumed before another request can go out.
Name approval precedes creation, and success requires the new name in a refreshed
list. A 60-second unanswered attempt ends the connection: reconnect to inspect
whether it succeeded before retrying. The wire has no request ID for late replies.

The Quarm path was checked independently against
[`SecretsOTheP/EQMacEmu`'s world handlers](https://github.com/SecretsOTheP/EQMacEmu/blob/main/world/client.cpp)
and [creation record](https://github.com/SecretsOTheP/EQMacEmu/blob/main/common/eq_packet_structs.h).
Its 76-byte approval body, 8452-byte creation body and refusal/list sequence match
this codec. This source and synthetic-test evidence is not a live creation check.

## Compatibility and safety

- The minimum supported Rust version is 1.99.
- Public APIs follow semantic versioning. The crates stay at `0.1.x` while the
  extracted interfaces settle.
- Credentials are redacted from `Debug` output and zeroized when their owners
  are dropped. Applications remain responsible for secure persistence.
- Packet captures, logs, environment files, credentials, and official game
  text do not belong in the repository. Tests use synthetic values, made-up
  string tables, and generated packet bodies. The one exception is the short
  scrubbed replay clips that [CONTRIBUTING.md](CONTRIBUTING.md) describes.
- Legacy DES-CBC exists only for wire compatibility and provides no modern
  confidentiality or integrity.

Before you send a change, read [AGENTS.md](AGENTS.md), also if a coding agent
writes it for you. [CONTRIBUTING.md](CONTRIBUTING.md) has the details of the checks.

## Publishing

The crates are published in dependency order: `eq-network-transport`,
`eq-network-login`, `eq-network-game`, then `eq-network`. Their initial releases
were bootstrapped with a crates.io token because trusted publishing requires an
existing crate. Later releases use the manual `publish.yml` workflow and
short-lived crates.io OIDC credentials. It publishes main only, asks for the
version to publish, and runs the full checks and a dry run of all four crates
first. Restrict the repository's `crates-io` environment to main as well: a
dispatch from another branch runs that branch's copy of the workflow.

A version can't be published twice, so the workflow refuses one that any of the
crates already has. If a run stops with only some of them published, raise the
workspace version on main and run it again for all four.

[`eq-client`](https://github.com/eq-p99-tools/eq-client) pins this repository
by Git revision instead, so changes reach it without a release.

## License

MIT. See [LICENSE](LICENSE).

This project is not affiliated with Daybreak Game Company, Project 1999, The
Al'Kabor Project, or Project Quarm.
