# API and integration contracts

What a host of `eq-network` can rely on: how a session runs, how commands and
their answers travel, who owns what, and how the API changes. What one part of
the game does is in the pages under [docs/api](docs/api):

| Page | Covers |
| --- | --- |
| [Movement, posture and travel](docs/api/movement.md) | Speeds and inputs, posture, swimming, boats, zone lines, camping |
| [The world around the player](docs/api/world.md) | Doors, ground items, liquids, sight, server filters, message gaps |
| [Combat, abilities and duels](docs/api/combat.md) | Combat requests, ranged attacks, pets, poison, Bind Wound, duels |
| [Spells, songs and advancement](docs/api/spells.md) | Casting, songs, disciplines, spell tables, AAs |
| [Items, coin and tradeskills](docs/api/items.md) | Inventory, loot, meals, reading, combines, the Bazaar |
| [Chat, groups and other people](docs/api/people.md) | Chat, raids, consent, inspection, names, tasks, reports, character deletion |
| [The rules of each server](docs/api/server-rules.md) | Every rule that differs by server, and what each answer rests on |
| [Old names of grouped commands and answers](docs/api/renamed.md) | The flat names commands and answers had before they were grouped |
| [Quarm and TAKP: what each server's source says](docs/api/quarm-and-takp.md) | What each Mac-era server's own handlers do with what is sent |

A new note about one part of the game goes in its page, and only a rule every
host must follow goes here. [ARCHITECTURE.md](ARCHITECTURE.md) says how the
library is built, and the changelog says what changed.

## Contents

- Running a session
  - [Server rules](#server-rules)
  - [Zone handshake and player admission](#zone-handshake-and-player-admission)
  - [Waking the zone session for a command](#waking-the-zone-session-for-a-command)
  - [Reconnect count and queued commands](#reconnect-count-and-queued-commands)
  - [Modern session termination](#modern-session-termination)
- Commands and answers
  - [Stamped command groups and admitted answers](#stamped-command-groups-and-admitted-answers)
  - [Command diagnostic identity](#command-diagnostic-identity)
  - [Feature ownership and recovery](#feature-ownership-and-recovery)
  - [Error contracts](#error-contracts)
  - [Explicit session control options](#explicit-session-control-options)
- Changing the API
  - [Public API evolution](#public-api-evolution)
  - [Validation and release integration](#validation-and-release-integration)

## Server rules

What differs from one server to another is one value,
`eq_network_game::server_rules::ServerRules`, with a file for each server. The
host picks the server with `ClientConfig::protocol`, and that choice alone
decides the rules: nothing is guessed from the client generation or from what
a server sends. A world named as another server's own (P99's are known by
name) is refused, or left out of the list with a diagnostic, because it would
be played under the wrong rules. `Client::server_rules()` answers before connecting, and
`WorldEvent::Entered` names the `Server` again when the character enters the
world, so a front end can act on `entered.server.rules()` without keeping the
choice itself.

Each `Rule` has its value and a `Basis`: what the value rests on. `Assumed`
marks one that is borrowed from another server or guessed and not checked on
this one. [docs/api/server-rules.md](docs/api/server-rules.md) lists them all.
A host asks the rule, never which server it is, and keeps no copy of a value.

What a server is offered at all (`Capability`) is a different question, and
the README's table answers it.

## Zone handshake and player admission

`Client::run_with_commands` requires a usable player snapshot after each zone
handshake, including transfers. The worker delivers `WorldEvent::Entered` and
staged world updates before `ConnectionStage::Ready`. If the wire handshake
completes but the player snapshot cannot be decoded, the worker closes the zone
without taking player commands, reports `ConnectionState::Disconnected`, and
returns `RunError::PlayerAdmission` without an automatic retry.

The receiver belongs to the host. Pending commands stay queued at the failed
admission and get no per-command refusal from that attempt. Use a fresh command
queue for a separate run. While the player chooses a world or character, any
other command, or a choice from an earlier list, is dropped and told once as
`ClientEvent::CommandDropped { command, reason }`. If a pending
gameplay command reaches a ready zone, the worker rejects old admission IDs
where the command carries one. Legacy `SendChat` carries neither an admission
ID nor a creation time and can be sent from the later zone if it reaches that
zone's queue drain.

`Client::run` can still deliver communications from that zone. It sends the
additive `ConnectionStage::Recording` milestone with `Connected` transport
health. This outcome has no `Entered`, `Ready`, or live gameplay feature
processing. Servers offering movement retain the stationary heartbeat only
with the nonzero own-spawn ID and position read during the handshake (Titanium's
validated own spawn and saved profile position, or EQMac's assigned ID and own
spawn position). Transfer traffic or a death, despawn, or position update for
an already known own spawn withdraws the position repeat for that zone, even
if it arrived before handshake completion. The first zone offer in recording
mode yields a diagnostic, including when the offer cannot be decoded. The
listener continues on its current connection while the transport remains
active. The progress enum is non-exhaustive, and its new serialized value is
`recording`. Errors in the handshake itself continue to follow the existing
session error policy.

## Waking the zone session for a command

The zone session takes the host's commands and serves its timers once a
turn. A turn ends when a packet arrives, when the host wakes the session, or
after 50 ms, whichever is first. A host that wants its commands taken at once
gives `Client::with_wake` a `client::Wake` and either calls `Wake::wake`
after queueing a command or sends through a `client::CommandSender`, which
wraps the queue's `SyncSender` with the same `try_send` and `send` and wakes
after each. A wake outside a zone session does nothing: the login, world and
character stages read the queue as before.

A host without a wake keeps the earlier pacing, where a command waits for
the next packet or for at most 50 ms. Either way the order of commands and
the 64 taken per turn do not change.

From its first wait a zone session's connection has a thread of its own
(`eq-udp-receive`) that reads the socket, so the session can wait for a
packet, a wake or a deadline together. `eq_network_transport::Transport`
gains `receive_until(deadline)` and `waker()` for this, both with defaults
that keep a transport's old behaviour. The login, world and chat connections
do not start that thread.

The session's 30-second diagnostic tells how the loop was paced: the gaps
between turns, a bound on how long commands waited, and how fast wakes were
answered.

## Reconnect count and queued commands

With `RunOptions::reconnect` on (the default), `Client::run` and
`run_with_commands` try at most `RunOptions::reconnect_attempts` fresh logins in
a row, 5 by default (our bound, 6.534: no read or server source gives one),
then return the last failure; the count starts again once a run has stayed in
its zone for at least the reconnect delay, so a server that admits and drops at
once is still bounded. Each `ClientEvent::Reconnecting` says which `attempt` it
is of how many (`attempts`); the last before the run ends says `attempt ==
attempts`. Just before each fresh login says `ConnectionState::Connecting`,
every command still in the host's queue is dropped unread and told once as
`ClientEvent::CommandDropped { command, reason }`, with the command's kind and
our reason only, never its text, recipient or a character name: nothing asked
for in the ended session acts in the next one. A command sent after that point
is read by the new login, even one composed before the host saw
`Reconnecting`, so hosts should send the admission-scoped forms (such as
`SendChatInAdmission`). When the run ends instead (reconnect off, a confirmed
rejection or the end of the count), the queue stays the host's. The eq-client
viewer turns reconnect off; the loop runs for hosts that keep the default, such
as headless or scripted runs and this crate's tests.

## Modern session termination

`eq_network_transport::modern::SessionTermination` is an additive typed error
inside the transport's `anyhow::Result` APIs. `PeerDisconnected` retains an opaque
optional native reason; `OutOfSession` reports the established stateless control.
Neither reports acceptance or failure of an application request.

Once observed, the first termination immediately prevents all sends and network
I/O, and discards incomplete fragment/reorder and outbound work. Fully completed,
ordered applications before the terminal control drain exactly once in order;
later combined suffixes are ignored. After that prefix, repeated receives retain
the same terminal error. Explicit local close still refuses staged applications.
`Client::run` reports Disconnected once for an attempt ending in that error. With
reconnect disabled it returns `RunError::Terminated` with it; with reconnect enabled it retains
the configured delay before starting a fresh login. Unknown terminal reasons do
not establish permanent refusal. The existing permanent credential-refusal rule,
other retry timings and legacy EQMac contracts are unchanged.
Hosts can match on the returned `RunError` or show its credential-free Display text.
`Transport::termination()` is an additive read-only accessor, defaulting to None
for other transports and forwarded by boxed transports. The zone stops timers,
queued actions and automatic replies while draining. A matching latched typed
send refusal from an observer is noted as not submitted and deferred until the
prefix drains; unrelated failures still propagate. Existing receive signatures
are unchanged. See
[evidence and packet limits](docs/session-termination.md).

## Stamped command groups and admitted answers

A feature's commands are one group: a variant of `GameCommand`
(`ClientCommand`) that carries the feature's own enum under one stamp, such as
`GameCommand::Raid(Stamped<raid::RaidCommand>)`. `stamp::Stamp { session_id,
created }` is what a host puts on everything it asks of one zone admission.
`Stamp::on(command)` makes the envelope, and `Stamp::now(session_id)` makes a
stamp for a host that asks at once. The session judges the stamp once: a
command for an earlier admission is refused before any feature sees it.

`created` always travels, and whether a command grows stale with age is its
group's rule. `GameCommand::created` answers it, with `None` for a command
that never does:

| Grows stale | Groups |
| --- | --- |
| Every command | `Boat`, `Combat`, `Container`, `Inventory`, `Leave`, `Merchant`, `Pet`, `Posture`, `Report`, `Step`, `Vitals`, `Zoning` |
| Those the group's `expires` names | `Answer`, `Buff`, `Casting`, `Chat`, `Coins`, `Door`, `Duel`, `Food`, `Inspect`, `Item`, `Looting`, `Motion`, `Poison`, `Skill`, `Social`, `Spellbook`, `Target`, `Task`, `Trade` |
| No command | `Advancement`, `Bandolier`, `Bazaar`, `Consent`, `Corpse`, `Group`, `Guild`, `ItemList`, `Listing`, `Name`, `Purchase`, `Raid`, `Setting`, `Who` |

`Hazard` is its own case: `Environmental` never grows stale, and `Liquid` is as
old as its `observation.sampled_at`. Each `expires` names every command of its
group, so a new one must choose. A test holds the table to the code.

The commands outside a group are the world-stage choices (`SelectServer`,
`SelectCharacter`, `ChooseServerFilters`, `GenerateName`, `CreateCharacter`
and `DeleteCharacter`) and `SendChat`, which have no admission.

What the session answers travels the same way:
`WorldEvent::<Feature>Answer(Admitted<E>)`, where `E` is the feature's own
enum and `stamp::Admitted<E> { session_id, event }` names the admission. A
front end compares the admission once and drops an answer meant for an earlier
one. This contract names an answer by its enum, such as
`spells::CastAnswer::Pending`. Not every one answers a request: some are what
the session read from the server for that admission, such as the task journal
and a zone's line table. The envelope says only which admission they belong
to. `RaidRefused(Admitted<raid::RaidRefusal>)`,
`FindGeometry(Admitted<raid::find_pc::Geometry>)`,
`ProfileTypeInvalidated(Admitted<u32>)` and
[`RequestWait(Admitted<waits::RequestWait>)`](#requests-waiting-for-an-answer)
ride the same envelope without the `Answer` name.

Three events keep an admission field of their own. `Entered` is the admission
itself, not an answer within one, and `ServerFiltersKept` and
`ServerFiltersRefused` carry an optional admission because the filters can be
chosen before a zone is entered.

The rustdoc of each enum lists its commands or answers.
[Old names of grouped commands and answers](docs/api/renamed.md) maps the
flat names they had before.

### Steps and turns

The movement frames are the group `Step(Stamped<movement::StepCommand>)`.
In `StepCommand::Turn { heading, update }` the player keeps the point the
session holds and only faces `heading`; the host names no point. A still update between turns is a turn to
the heading already held. A turn asks nothing of the legs: it stands no one,
ends no camp and cancels no memorization, as Titanium's turn keys only rotate
a seated player (`eqgame.exe` 0x4a2019, 0x4a2347). The session makes the still
ground frame itself, at its own point, so a turn is validated, paced, packed,
reported and answered (`MotionAnswer::Sent`) as that frame is, and is refused
where it would be. A rider's turn is refused: a rider's point is its carrier's
to move, and a rider keeps sending frames.

`MovementRequest::asked` says whether the player asked for a step: a held
movement key, autorun, a script's walk or a follow drives it, even one that
gets nowhere. `MovementRequest::new` says yes; `MovementRequest::unasked` says
no, for a fall, the floor, a ship, a lift, a current, a change of the body's
size, a still frame and the stop that ends a walk. A `Ground` frame answers by
its state's observed Forward input instead (`StepCommand::asked`).

Only an asked step stands a seated player, ends a camp and cancels a
memorization, as only movement input does in Titanium (0x4a1d74); its floor
clamp and gravity never touch the posture (0x48b6c5, 0x48bb83). The session
never works it out from positions: a seated player may be carried, lifted,
dropped or moved by the server any distance and stays seated. Besides input,
damage and the player's own commands change the posture. A camp ends whenever
the posture changes, whoever changed it (`CampEnd::Other` where no command of
the player's did).

The stamp's admission ties a step to the zone session, and the stamp's time is
the moment of the sample: the movement guard measures the step over it, and
every step grows stale. `MovementGuard::accept` and the `MotionSession` calls
that take a sample take it as `Stamped<&MovementRequest>`; `Stamped::as_ref`
borrows one from an owned stamped request, and `Stamped::map` changes the
command under the same stamp.

## Command diagnostic identity

`GameCommand::name()` returns its exhaustive variant name as a static string,
without command fields. Shared refusal diagnostics use that name; their
structured result events retain the original reason and request identity.

## Feature ownership and recovery

Inventory moves do not hold the inventory while awaiting another move's reply.
`MoveRules::settles_by_silence()` preserves the legacy Titanium refusal window;
both EQMac policies require authoritative evidence and never settle on a timer.
`Inventory::unresolved_predictions()` counts ordered changed-slot projections
whose uncertainty remains, not positive move acknowledgments. A covering slot
update resolves only its slots across affected projections; it never confirms
an unrelated move by order. An EQMac refusal, or a contradiction that may be one
or be older than a move, invalidates until `Snapshot`. News from after the moves
does not: the update before it states what they left in its slot.
See [inventory prediction semantics](docs/inventory-move-predictions.md).

One feature owns each command and its state. Wire generation determines layout;
server policy determines availability. New features start absent, and a frontend
must honor the session's offered capabilities and explicit player choices.

Resource holds cover an operation until its answer settles it. Where a server
refuses with silence, as `EQEmu` refuses a merchant offer, the hold ends after a
timeout, and the operation is remembered with what it acted on so that a late
answer still settles it. One unit in the session does this for every feature; see
[Requests waiting for an answer](#requests-waiting-for-an-answer). A late reply must not mutate an unrelated replacement
slot or release a newer operation's hold. When the wire cannot distinguish
outcomes, invalidate and reconcile rather than guess, replay, or invent a server
request identifier.

Closing a window, dying, zoning and reconnecting need explicit feature reset
semantics. A new admission invalidates old commands and proposals; a UI close
does not by itself prove that a server transaction failed. Tests should cover
late replies after each reset and successful recovery from authoritative state.

### Requests waiting for an answer

No request holds its feature for the rest of a zone stay. Each kind below waits a
limited time, and `WorldEvent::RequestWait(Admitted<waits::RequestWait>)` tells the
host when the state of a kind changes:

- `Waiting`: one waits for its answer, and the feature holds what it holds for one.
- `Late`: the limit passed. The hold is over, and a `GapKind::Unanswered` record says
  so once. The request is remembered with what it asked, so an answer that still comes
  settles that request and no other. While the server may yet carry it out, a request
  that would spend, use up or do the same thing twice is refused with a sentence that
  says why.
- `Settled`: answered or given up. The same request may go again.

| `WaitedRequest` | Limit | The same again after | An answer after the limit |
| --- | --- | --- | --- |
| `TrainingOpening` | 5 s | at once | still opens training, unless the player asked elsewhere or left |
| `Practice` | 5 s | at once for a skill, 10 s more for a language | taken for the practice until then, then plain skill news |
| `SpellbookEdit` | 30 s | 10 s more | changes the book; the edit stays `Unconfirmed` |
| `MerchantTrade` | 3 s | 10 s more | counted once, whenever it comes |
| `StationOpening` | 8 s | at once | still opens the station, unless the player asked for another or closed it |
| `StationClosing` | 8 s | at once | belongs to the station that closed |
| `Combine` | 10 s | 10 s more | belongs to that combine until then |
| `Assist` | 5 s | 10 s more | dropped, as an answer to nothing asked is |
| `Bandage` | 12 s | 10 s more | settles the bandage until then |
| `Poison` | 10 s | 10 s more | settles the poison until then |
| `Ask` (beg, pick pocket) | 10 s | when the skill's own timer allows, answered or not | settles the attempt for 10 s more |
| `GroupJoin` (accept an invitation) | 10 s | at once | still puts the player in the group |
| `AdventureOpening` | 5 s | 10 s more, and so for any other adventure merchant | dropped, since it doesn't name its merchant |

The session never sends a request again by itself. Giving one up rests on the
server's stream being reliable and ordered: once the server has acknowledged a
request, an answer it sent is on its way, not lost, so a long silence about that
request means that the server dealt with it and said nothing.

A broken link must not be taken for that. While the server leaves anything the
session sent unacknowledged for 2 s, and for 2 s after it acknowledges it, no limit
passes. A request is given up only once anything at all has arrived from the server
after the limit, and 2 s after that at the soonest. One datagram is enough. A quiet
server therefore ends the hold on time and only delays when the same request may go
again. Quiet is ordinary: a Project 1999 zone has gone 145 s without a word.

Two limits of this are known. A link that breaks just after the server acknowledged a
request ends the hold during the outage, and a combine then frees its items; the
answer still counts when it comes. And when a late answer opens one station while the
player has asked for another, the session cannot tell their contents apart: it blocks
both for up to 8 s and closes neither, and the player asks again.

What a late request may have taken is not spent on anything else. While a merchant
trade is late the purse is unknown (`CoinAnswer::PurseUncertain`), and while a bandage
is, the bandage stock (`InventoryUpdate::BandageStockUncertain`). Each is known again
when the server states it or answers, or when the request is given up; a purse known
again is told as `WorldEvent::Coins`. The point and the cost of a practice under way
or late are kept back from other practices, and the balances shown stay as they are.

The limit on `Ask` is a deliberate departure: the Titanium program holds
spells, items and more until the answer comes, however long that takes. What the
session holds before the limit is unchanged.

So is the limit on `GroupJoin`. After a join that came to nothing, the Titanium
program seems to refuse other invitations until the server reports a change in the
player's group. A limited search found no time limit in it.

Use `Instant` for elapsed time and command age, wall time for log records.
Transport/event callbacks must return promptly. Ordered inventory and lifecycle
events cannot be silently dropped; a callback error is a session failure, not a
cosmetic warning. Hosts need a bounded event bridge with explicit overload
behavior, independent of asset decoding and rendering.

## Error contracts

`Client::run` and `Client::run_with_commands` return `client::RunError`, which
a host matches on and never downcasts: `Login` (a confirmed rejection, never
retried), `PlayerAdmission` (never retried), `Handler` (the host's own error
from its event handler, returned to it), `Terminated` (the server ended the
modern session) and `Failed` (the connection, the protocol or the run's
configuration, in its own words). The enum is non-exhaustive. Its Display text
is what the `anyhow` error's was, so a host that only shows it shows the same
words. Inside the crate the end of a session stays one contextual `anyhow`
error, sorted into a `RunError` in one place as the run returns; a refused
command is a different type (`refusal::Refused`) that cannot become one.

Keep contextual `anyhow` errors at connection, I/O and executable boundaries.
Use typed refusal/validation reasons where an application needs a behavioral
decision. Applications must not parse a diagnostic sentence to decide whether
to retry or replay an action. Preserve unknown wire values when they are useful
for forward compatibility; reject malformed lengths and invalid domain values.

Incoming world-update rejection diagnostics retain the original reason and
append `opcode` and `payload_len` for passive diagnosis. The length covers the
application body only, excluding opcode and transport framing. No body bytes are
added; message counts, typed events and decoder acceptance rules are unchanged.

Report a refusal only where the server refused, or where its silence is how it
refuses, and never treat transport send success as authoritative completion. A
timeout never authorizes resending a non-idempotent action.

## Explicit session control options

`Capability::GameplayDepartures` gates every explicit departure from the
official client's behaviour. Only a server type whose
`gameplay_departures` rule ([server rules](#server-rules)) is yes offers it.
`MotionCommand::Options` and `SpellbookCommand::SetOptions` carry that
capability, and a zone session that does not offer it refuses them with
"Gameplay departures are not offered on this server" through the command's
ordinary refusal event, before any owner sees them. A host greys the controls
out there like any other unoffered command. Every checked server type offers
the departures while the owner tests them (2026-11-06); a departure on a
public server is faster or more permissive than the official client, and the
accessor is the one place to withhold it per server type.

One departure is not opt-in and not gated:
[chat pacing](docs/api/people.md#chat-pacing), inferred, which only ever makes
the client slower and holds on every server type.

`movement::MovementOptions` starts with both toggles off and ordinary running
speed. The admission-scoped
`MotionCommand::Options { request_id, options }` command keeps ordinary movement
unchanged when off. `walk_while_stunned` permits fresh movement input during a
current stun without clearing it or admitting pre-transition input; casting,
items and jumping retain their independent stun gates. `run_speed_multiplier`
scales forward running, including the forward component of grounded diagonals,
and the horizontal budget for a Fall sample. `RunSpeedMultiplier` holds 100
through 140 percent in one-percentage-point steps, with 100 as the default.
Calibration events retain the source-derived speeds. The host applies the
same multiplier when proposing running movement. `fly` permits ascent/descent
within the current mode's unscaled elapsed speed budget. `posture`
(`PostureOptions`) holds two departures, on both generations: with
`feign_standing` the Feign Death press sends the feign request alone,
without the lying posture report both programs send first, so the player
stays standing and moves as any standing player, and a feign spell's
landing (`PostureCommand::FeignLanded`) sends nothing; with
`stay_seated_when_hit` an `OP_Damage` hit or submitted local environmental
report leaves a sitter or a looter seated where the generation's program stands
them (`GameDialect::lying()`).
These options never
bypass session identity, input freshness, finite coordinates, fixed bounds, current
known speed, corrections, death or transfer gates. Changes invalidate pre-toggle queued input using the caller stamp and preserve
the accepted sample time for same-frame FIFO movement. A change of flight or
stun permissions keeps the ordinary paced stop; a speed-only change leaves a
held moving sample on its send schedule and applies the new budget to later
samples. Flight toggles preserve a tracked jump, so switching back to
grounded movement cannot qualify a sample for diagonal credit during that
ascent. The tracker expires as accepted samples pass the jump apex. It does
not establish a landing. None represents a native movement
rule, safe server threshold or detection guarantee.

A sample's velocity fields carry the player's own velocity in the
generation's wire scale (checklist 6.617). A swim stroke carries all three,
as before. On land, `MovementRequest::vertical_speed` is the host's own
vertical speed at the moment of the sample, in units a second with up
positive: some while the host has the player in the air, and none on the
ground and on the sample that lands. A rider's speed is its own and leaves
out the boat. Where the generation sends it
(`GameDialect::sends_airborne_speed`: Titanium, and RoF2 inferred), the
session sends that speed. It is bounded up to the read jump's take-off speed
(0 without a read jump) and down to the fall limit derived from the zone's
gravity (`movement::fall_speed`), and a non-number is refused. With none
given, the session sends 0.

Titanium builds its update from the actor's own velocity fields
(`eqgame.exe` 0x465244, read R49-27 (c)), and other clients' pickers draw the
rise and the fall from that vertical speed (0x44fa8f). Capture-derived from
kept official recordings: the field is the speed at the moment of each
update (a jump sends +1.968, then -0.341 a tick, where the interval means
were +0.994 and -0.497), and it is 0 on every grounded update and on the
landing.

Departures and unread cases:
- **Bumpy ground:** the program also sends small values (-0.11 to -0.72 a
  tick) while walking over bumpy ground. The session sends 0 there.
- **Flight and levitation:** the session sends 0, unread.
- **Mac era:** the program's field is unread, so the session keeps sending 0
  on land.

Sending 0 in the air was our departure until now, and the change applies on
every Titanium server type, P99 included.

`SpellbookCommand::SetOptions { memorize_without_sitting }` is an explicit
memorization departure. It bypasses automatic sitting and local preparation.
For ordinary memorization, hosts supplying preparation inputs poll the worker
and receive progress. Omitting the inputs retains the legacy worker delay.
See [Memorization updates](docs/memorization-updates.md) for timing, fallback
and confirmation. Scribing retains its existing posture and delay. Spell ownership,
current book, gem, inventory, action holds, stun and server-reply handling
remain. A changed option cancels pending preparation rather than converting
it in flight. A new admission starts with default book and movement choices,
so a frontend reapplies its saved options after admission.

The native Titanium memorization sender (`0x556b72`) owns a variable local
countdown before sending ordinary mode-1 `OP_MemorizeSpell`; skipping our
local timer is an application departure. The inspected public
[EQEmu request handler](https://github.com/EQEmu/EQEmu/blob/4aceae18b94ffaafc08e2b17bc41cd72c77f795d/zone/client_process.cpp#L1145)
checks packet/spell/class/level/ownership and does not reject on posture or
preparation time. Its
[timing detector](https://github.com/EQEmu/EQEmu/blob/4aceae18b94ffaafc08e2b17bc41cd72c77f795d/zone/cheat_manager.cpp#L318)
can record a rule-gated fast-memorization event; the packet handler then calls
the normal action handler. This does not establish deployed server behavior,
absence of monitoring or safe timing. Confirmation still requires server
book/gem state; public-server acceptance remains unverified.

`LeaveCommand::AtOnce` is an explicit immediate departure. It
sends the ordinary Logout request without Camp, automatic sitting or the
countdown, then uses the same reply/close owner as normal camping. It does
not bypass admission, life state, session identity or freshness checks and
never resends while already logging out. Neither submission nor the local
close timeout establishes deployed server acceptance. Public-server behavior
and server-side cleanup remain live-validation items.

Movement policy changes report `movement::MotionAnswer::OptionsApplied {
request_id, options }` after local installation or `OptionsRefused {
request_id, reason }` on refusal, in an envelope naming the admission. The host gates opt-in motion on
confirmed local worker policy and matches its own request identity; enqueue
alone establishes nothing. Identical reassertions can produce feedback but
never reset input epochs. These events are not server acknowledgments and
never imply a movement speed grant. Expired changes can be retried with a new
identity and caller stamp without accepting old motion or reasserting policy
on every render frame.

## Public API evolution

The published 0.1.x line and the repository's unreleased development head are
different compatibility targets. Compare with the latest published API before
releasing; the workspace version alone is not evidence of compatibility.

- Preserve exhaustive command/event enums in the current API. Adding a variant
  can break downstream exhaustive matches and must be treated as an API change.
- Compatible 0.1.x fixes may use a patch release. Accumulated breaking changes
  require the next minor pre-1.0 line, migration notes and consumer validation.
- Do not retrofit `#[non_exhaustive]` as a supposedly compatible fix. Adding it
  is itself a breaking change. Choose it deliberately for extensible public
  boundaries in the next version; keep internal dispatch exhaustive.
- `GameDialect` (the client generation) and `ServerProtocol` (the server
  type) are deliberately exhaustive. Adding a variant to either is a breaking
  change by design: every host and library `match` on them must then decide
  what the new generation or server type does. Do not put `#[non_exhaustive]`
  back on them. Decisions on them are exhaustive matches, or named predicates
  whose bodies are; a comparison on one variant (`==`, `!=`, `matches!`,
  `if let`) is refused by `crates/eq-network/tests/exhaustive_checks.rs`.
  [docs/adding-a-generation.md](docs/adding-a-generation.md) lists what a new
  generation needs.
- Carry typed payloads, quantities, slots and capabilities. Introduce an ID
  newtype where it prevents meaningful mixing; avoid wrappers without an invariant.

## Validation and release integration

This library workspace leaves `Cargo.lock` to downstream applications.
The automatic Windows checks cover formatting and dependency policy. The
manual workflow defaults to Windows with Rust 1.99.0 and runs strict Clippy,
all-target tests and rustdoc with all features. It also accepts Linux as an
explicit platform choice. See [Contributing](CONTRIBUTING.md) for local commands. A fresh
downstream resolution and packaged-crate consumer remain release checks,
because a downstream application owns its dependency lockfile.

For each changed feature, record protocol generation, server policy, repository
revision, capability and scenario. Separate source-derived behavior, synthetic
codec/state-machine tests, and live evidence. A check on one server type is not
evidence for another: one checked on TAKP waits for its own check on Quarm.

Applications using a Git branch still resolve a specific commit in their
`Cargo.lock`. A networking merge is not integrated into an application until its
lockfile changes and that combination passes checks. Coordinate related open PRs
before advancing the pin. Never commit credentials, raw game captures, extracted
assets, or identifying account data as fixtures; construct synthetic records.
