# Spells, songs and advancement

[API contract](../../API-CONTRACT.md)

- [Casting, spellbook edits and Bard song stop](#casting-spellbook-edits-and-bard-song-stop)
- [Reporting meditation](#reporting-meditation)
- [Local casting action policy](#local-casting-action-policy)
- [A Bard's song under the Titanium program's rules](#a-bards-song-under-the-titanium-programs-rules)
- [An item's song and the host's spell data](#an-items-song-and-the-hosts-spell-data)
- [Disciplines on TAKP and Quarm](#disciplines-on-takp-and-quarm)
- [Disciplines by name](#disciplines-by-name)
- [Typed spell-provider policy and attempt identity](#typed-spell-provider-policy-and-attempt-identity)
- [P99 spell-table facts and host providers](#p99-spell-table-facts-and-host-providers)
- [Titanium alternate advancement window](#titanium-alternate-advancement-window)

## Casting, spellbook edits and Bard song stop

The worker emits `spells::CastAnswer::Pending` with the submitted spell and
admission. When a received spell update answers that request, the worker
clears the pending notice before forwarding the update on the same ordered
event stream. A cast may begin under a different spell ID and end under the
requested ID. After five seconds without a matching update, the worker
instead emits `spells::CastAnswer::RequestUnconfirmed` for the unanswered
request and allows a fresh manual attempt. That event reports only the end
of the local wait. It precedes any later submission in that admission,
including a manual retry of the same spell. The worker retains the last
timed-out spell and gem/item source until a compatible own start, an
answering result naming the spell, a fresh submission, death, or the end of
the admission. An unrelated own start can hold casting independently.
An own interruption carries no spell ID. It releases the active hold
and leaves any separate timed-out request intact. Timed-out provenance has
no wall-clock expiration within those lifecycle bounds.

A cast or an item click may name no target: `target_id` 0, which goes out as
the Titanium program sends it with nothing targeted (0x413605, read R48b a).
The session has no spell table, so the host refuses a spell that needs a
target. Stock `EQEmu` takes the caster for target types 2, 3, 4, 6, 40, 41, 44
and 45 and ends any other such cast without a line (`Mob::DoCastSpell`,
`Mob::DoCastingChecksOnTarget`). TAKP and Quarm casts still need a target
here, as the Mac-era program's cast without one is unread.

A late start matches the request by spell ID. Stock TAKP also accepts
the documented Luclin port rewrite from 2062 or 2706–2709 to 2935. The
rewrite is unverified on Project 1999 and Quarm. A late 2935 there begins
an independent hold that can end on a result for 2935, own interruption,
death, or departure. The late-port recording case captures the requested
spell, own start, and spell-bearing result or interruption on each server.

The worker emits `spells::CastAnswer::LateBegin` with the request spell before
forwarding the compatible own `SpellUpdate::Began`. Starts carry no
request ID, so overlapping retries with the same spell or alias remain
ambiguous. An already begun cast still awaits a matching result. Own
death clears cast state through the death event. Exhaustive `WorldEvent`
matches must handle `spells::CastAnswer::LateBegin` and `spells::CastAnswer::RequestUnconfirmed`.
[EQMacEmu start](https://github.com/EQMacEmu/Server/blob/d8d589a0ce486ee47ec990d3c3bbbf604b2572a1/zone/spells.cpp#L501-L511),
[EQMacEmu port spell IDs](https://github.com/EQMacEmu/Server/blob/d8d589a0ce486ee47ec990d3c3bbbf604b2572a1/common/spdat.cpp#L1305-L1311)

Stock EQEmu and EQMacEmu use spell-bearing `SpellUpdate::Mana` to
re-enable ordinary casts, including item clicks. That update settles a
matching cast when `keep_casting` is false. Standalone item-slot
`BarRefresh` remains a worker compatibility path. The paired host's
refresh handling covers memorized gems, so standalone item refresh is
outside the delayed-item completion contract.
[EQEmu spell bar](https://github.com/EQEmu/EQEmu/blob/4aceae18b94ffaafc08e2b17bc41cd72c77f795d/zone/spells.cpp#L5377-L5390),
[EQMacEmu spell bar](https://github.com/EQMacEmu/Server/blob/d8d589a0ce486ee47ec990d3c3bbbf604b2572a1/zone/spells.cpp#L3945-L3957)

An unanswered book edit emits terminal `BookActionStatus::Unconfirmed` once
after 30 seconds and releases the spellbook hold. A fresh edit can proceed
if its expected reply is distinguishable from every timed-out edit the server
may still answer. The worker refuses a wire-identical retry until the reply
comes or the edit is [given up](../../API-CONTRACT.md#requests-waiting-for-an-answer), 10 seconds
later. That includes a forget of the same gem even when the spell changed,
because an empty sentinel identifies only the gem. An in-zone slot update or
book snapshot changes the current state without retiring that reply ambiguity.
Late updates still go through the ordinary state appliers and produce no
result for the timed-out edit. A mode-2 update clears its valid gem slot
independently of spell identity, and repeating it against an empty gem keeps
that gem empty. Only the matching gem and spell or an empty sentinel can
confirm an active forget. A repeated application-level book swap can apply
the same delta again because its wire record carries only the two slots.
An unconfirmed scribe holds the inventory until a received whole-slot
removal or replacement accounts for the cursor scroll, its edit reaches the
30-second `Unconfirmed`, or the admission ends. A unit decrement or late
book insertion alone cannot release custody. The timeout releases only the
custody of the scribe that timed out (inferred, recording checklist 6.462).
After it, the exact late book insertion holds the cursor again for the
removal that follows; that removal becomes `InventoryUpdate::Consume` while
the model still holds the scroll on the cursor at the scribe's revision, and
`InventoryUpdate::Invalidated` otherwise, marking the inventory stale until
the next zone-in's inventory (nothing refreshes it mid-zone on either
generation). The late hold passes updates that leave the cursor alone (a
`Set`, `Remove`, `Consume`, `Used`, `Deduct` or `Unknown` of another slot), since the
server sends the confirmation and the removal from one handler and answers
later requests after both; anything else naming the cursor, a `Snapshot`,
an `Invalidated`, or 5 s since the confirmation ends it, and the update then
passes unchanged (recording checklist 6.526).

The server's level refusal (Titanium formatted string 12048, decoded as
`Message::BookLevelRefused { arguments }`) is a definite answer to an
outstanding scribe or memorization: the worker reports
`BookActionStatus::Rejected` naming that line and its arguments, releases
the book and the scribe's cursor custody, and retires nothing, so the same
request can be sent again. It is the only answer that frees such a retry.
With no scribe or memorization outstanding, or a scribe already confirmed,
the line changes nothing. The `EqMac` wire's refusal is unread and falls to
the timeout.

Both Titanium policies offer `Capability::StoppingSongs` and handle an explicit
`CastCommand::StopSong` for the current Bard.
The wire request is empty `OP_ManaChange` (`0x4839`), as implemented by the
[server handler](https://github.com/EQEmu/EQEmu/blob/master/zone/client_packet.cpp)
and [Titanium opcode table](https://github.com/EQEmu/EQEmu/blob/master/utils/patches/patch_Titanium.conf).
The program forgets its cast as it sends the stop (0x40f06d), and so does the
worker: the next cast can go at once. It emits
`spells::CastAnswer::SongStopUnconfirmed` with the admission and the spell
released, and settles that press as `Unconfirmed`. When no cast is held, the
event has no spell. It reports local state only. It leaves buffs and cooldowns
to the existing server updates, and a retry requires a fresh user command. A
second stop finds no song and sends nothing. P99 also offers the existing
Titanium `Capability::StoppingCasts` path; attended verification remains
pending.

### Answers to a stopped cast

No answer names the request it is for. The server takes requests in order,
though, so all its answers to a stopped cast come before its first answer to
the cast after it. `EQEmu` can stop a song without a word; how P99 answers
one is unread. The worker therefore looks for answers to a stopped cast for
five seconds, or until the server answers a later cast. A cast that goes out a
second or more after the stop takes the next answer that fits it, as if nothing
had been stopped. Before that, once another cast has gone out:

- A start that the stopped cast still owes is withheld, also when the new cast
  is of the same spell. A stopped cast that the server refused owes none.
- An end that names the stopped spell is withheld. A gem refresh is withheld
  only when the new cast is of the same spell, since otherwise it says when its
  own gem is ready and nothing more.
- An own interrupt, or an end for spell -1, names no spell. It is withheld while
  the new cast has no answer yet.

Withheld means that neither the host nor the session's own state sees it; it is
counted like any dropped message.

An end of the same spell, or one that names no spell, can also be the server's
refusal of the new cast, such as a missed note, and the two look the same. Time
tells them apart. The server answers the stop and the new cast about as far
apart as they were sent, so if the new cast's start hasn't come that long after
such an answer, and 250 ms more, the answer was the new cast's. A song can also
end by itself just before the stop reaches the server, and that answer comes
early, so the worker waits at least the connection's round trip, and 250 ms
more, from when the new cast was sent. It then hands the answer to the host and
the session as if it came at that moment. This takes a second at most, and an
end that names another stopped spell settles it at once.
A missed note right after stopping the same song is thus heard that much later,
and casting is held until then.

## Reporting meditation

Only Project 1999 offers `Capability::Meditation`. With the spellbook open
and the player seated, send `SpellbookCommand::Meditate { request_id, enabled }`
under the current admission. Give each request its own ID. Send false on
release. The session never sits the player for this command. It rejects
stale starts, but a stop can wait in the queue. An older request cannot
undo a newer one. Equal timestamps follow queue order.

A change sent to the server yields `SpellbookAnswer::MeditationReported`
with the request ID. Repeating a state sends nothing and gives no second
report. A refusal yields `MeditationRefused` with the ID and reason. These
are local results. The session makes no prediction about mana recovery.

Closing the book, leaving the seat or dying stops meditation. The session
sends nothing during a zone change. If the last report was on, it sends
one stop on admission to the next zone. These automatic stops carry no
request ID. A new character or a new connection after link loss starts
off without sending a stop.

## Local casting action policy

`spells::CastCommand::SetOptions { request_id, act_while_casting }` changes
only the current admission's local policy. It is stamped, age-exempt and requires
`GameplayDepartures`. It sends no packet and is not a server permission.
Every new admission starts with `spells::CastingOptions::default()` (off).

The session emits admission-stamped `CastAnswer::OptionsApplied { request_id,
options }` only after installing a choice, or `OptionsRefused { request_id,
reason }` while retaining the prior choice. Older same-admission stamps cannot
replace a newer applied choice; ordered choices with equal stamps remain valid.
Hosts reset their applied policy on admission and wait for the matching request
and admission before using the returned policy. An intended persisted preference
alone is not evidence that the session installed it. These are local responses,
not server acknowledgments or cast transitions.

The single session action table distinguishes mandatory `Casting` restrictions
from optional `CastingCourtesy` restrictions. The opt-in releases only the latter
after an ordinary cast is acknowledged: memorization, scribing and cursor
ground drop. An unacknowledged cast request
still holds the prior restrictions independently of the option. Another cast,
item use, strikes, ranged attacks and non-cursor inventory moves retain their
cast gate. Independent inventory, book, pending-request, admission and capability
checks are unchanged. Bard song eligibility is unchanged under both settings.

Book-slot swap and confirmed deletion do not wait on casting under either
setting; they retain their ordinary eligibility checks. Gem forgetting keeps
its pending-cast gate. There is no gem-exchange command or automatic retry queue.
A refused press is discarded; changing options never retries it.

The host uses `CastingOptions::holds_courtesy(cast_held)` for acknowledged
ordinary casts, retaining the unacknowledged-request hold separately. Bag opening,
book reading, /loot, right-click loot and Raid-origin targets require host input
provenance; their general SDK commands retain their prior needs. The option must
not restrict unrelated left-click, auto-loot, ordinary target or direct SDK input.
Existing song rules and independent pending requests remain separate.


### Bandaging input origin

`bind_wound::BandageInput::{SkillButton, Hotbutton, DoAbility}` provides one pure
`cast_refusal(options, active, exempt)` gate for the host before common dispatch.
A direct skill button has no cast veto. Hotbuttons deliberately remain available
during casting under either option, a departure from Titanium. Each action
still applies its own restrictions. The host checks unrelated pending requests
separately. `/doability` refuses an active non-exempt spell with string ID 12938
unless the applied option releases the courtesy check. Only the qualifying
class-8 spell receives the exemption.

The common SDK Bind Wound request needs Inventory only because it has no input
origin. This does not waive stock, readiness, range, session or server checks,
and does not change any other skill's casting rules. No new wire command is added.

## A Bard's song under the Titanium program's rules

The Titanium server types (P99 and Titanium EQEmu) follow read R49-21 while
a Bard sings, that is, while the session keeps a song of the class's spell
(a gem's, once its own cast start kept it, or an item's):

- **The song holds less than another cast.** A strike, any
  `InventoryCommand::Move`, `UseBelt` and `CombatCommand::Ranged` (both
  inferred), and `SpellbookCommand::Memorize` and `Forget` (both inferred,
  R49-48 a) go at once. The rest that wait on a cast still wait. Any other
  cast, including a belt item's started alongside the song, holds as before.
- **An item's click effect (`InventoryCommand::Use`) is refused while the
  song is kept**, between its pulses too, as the program does (0x51a2f5). It
  says string 12082 in colour 264 (0x51a306), which is the host's to show.
- **A gem cast (`CastCommand::Spell`) while singing stops the song** (the
  empty `0x4839`, as `CastCommand::StopSong` sends) **and casts nothing.** The host gets the
  stop's `spells::CastAnswer::SongStopped` (below) and no `CastAnswer::Rejected`. The gem
  timers the program resets on a stop are the host's to reset (6.542).
- **A forget's answer** (the server's gem clear, mode 2) **stops the song**
  the same way. A memorize's answer leaves it.
- **A belt item's cast goes alongside the song**, which stays kept
  (inferred). When the server ends an item cast of over 100 ms (the program's item flag), the
  song ends too, with nothing sent; an instant item's end leaves it (read
  R49-21e).

- **Each song stop says the program's line** (0x40f06d, read R49-21):
  `spells::CastAnswer::SongStopped` carries the song's spell and `string_id`
  0x318f. That covers the player's stop (`CastCommand::StopSong`, a Bard's
  `CastCommand::Stop`, a gem click while singing, a forget's answer) and the
  server's cast update ending the song for the song's own spell, the
  current one, or a memorized spell (taken as a song). A stop the
  program's non-song path makes says nothing: another class's song stopped
  here, a Bard's other spell, such as a timed item cast, ending the song,
  or the end of an item's own cast where its spell isn't the class's
  (read R49-21e). Of these the host hears only `Singing` none. The read has the program print it
  unless its Bard songs filter holds 1 (mine only, in read R49-2's values);
  the host decides by its own filter. The
  program's mode-1 stops (its own interrupt roll on a hit, and two
  others) print 0x318e; the session makes none of those, so it never
  sends that line.

The Mac-era server types keep the earlier rules: the song holds what any
cast holds, a gem click casts, the book's answers leave the song alone, and
no `SongStopped` is sent.
The Mac-era program is unread. First use on P99 is attended.

`Capability::Melody` says where the server type takes a Bard's `/melody`
(read R49-33 c): the Titanium server types, P99 (by the owner's word) and
stock `EQEmu`. The Mac-era program is unread, so TAKP and Quarm don't. The host keeps the melody
list and runs each step on the player's own gem refresh as `CastCommand::StopSong` then
the next gem's `CastCommand::Spell`; the session adds no command for it. The stop
ends the song, so the press that follows casts.

`Capability::BardRefreshTimers` says where the Titanium program's gem
timers for a Bard apply (read R49-21 c): a refresh of the Bard's own gem
starts no wait before the next spell, where anyone else's starts the
spell's recovery. It comes with the Titanium song rules (P99 and stock
`EQEmu`); the Mac-era program is unread, so TAKP and Quarm don't offer it.
The host keeps the timers.

## An item's song and the host's spell data

`ItemUse::installed_class_spell: Option<bool>` is the host's word, from its
installed spell data, on whether the clicked item's spell is the player's
class's: the class's level for it (spells fields 104-119) is neither 0 nor
255, read R49-21b's song test. The program also needs the spell's byte
+0x1c4 clear, which no spells field is mapped to yet (R49-48 c). A host
without an installed record (no spell data, or P99's replayed definitions)
sends `None`. The session uses it only for a song it is already keeping
from that click: to choose between sending the Bard's stop and ending the
song here, and, under the Titanium song rules below, whether that song is
one a Bard is singing. It never starts a song, names a spell or sends a
stop with no song. `None` keeps the memorized test (6.442, 6.542).
**Breaking:** every `ItemUse` literal names the field.

## Disciplines on TAKP and Quarm

TAKP and Quarm send a Mac player no list of disciplines and no reuse
timers. Where they are offered (`Capability::UsingDisciplines`, from both
servers' own `Handle_OP_Discipline`, not yet checked live), send
`CastCommand::Discipline` by spell as on Titanium. The session sends the
servers' number for that spell and the player's class (`OP_Discipline`,
the number and three zero bytes), and refuses only a spell with no number
for the class (`spells::CastAnswer::Rejected`, nothing sent) and a second try
within one second. The server judges the level, its reuse timer, any
discipline still active and the player's state, and answers each with a
line of its own. `OP_DisciplineChange` reports the discipline begun and
ended. Nothing waits for a cast.

`CastCommand::AskDisciplineReuse` (`Capability::DisciplineReuse`) is the
bare `/disc`: it sends the number 0, under the same one-second guard. The
server answers with a line either way; the one that says a discipline is
ready reaches the host as chat with string 393 and the server's color.

## Disciplines by name

Where `disciplines_by_name` in the
[server's rules](../../API-CONTRACT.md#server-rules) says so (P99, not yet
checked live), the host picks a typed discipline from the spell file: the
first spell, by number, whose name begins with the word, that costs no mana
and that the player's class gets. At too low a level it tells the player so.
Otherwise it sends `CastCommand::Discipline` with the player as the target.
The session sends any spell but 0, whether the server listed it or not, and
refuses only a second try within one second. The server judges the rest, and
nothing waits for a cast.

`CastCommand::AskDisciplineReuse` (`Capability::DisciplineReuse`) is the bare
`/disc` there too: the same request with spell 0.

## Typed spell-provider policy and attempt identity

`spell_tables` in the [server's rules](../../API-CONTRACT.md#server-rules) is the
`ProviderPolicy` the session itself sends tables by.
Hosts bind this value when creating their producer; no protocol-name branch
or first-table ordering assumption is needed. Other policies retain installed
definitions without inheriting a replay overlay.

`ProviderPolicy::requires_server_tables()` is the network-owned semantic
predicate for whether installed mechanics require registration/replay facts.
Hosts use it for lifecycle routing and initial readiness instead of matching
a provider variant. This additive const method preserves the enum variants,
serialization and existing policy accessor.

`SessionStatus::run_id: Option<u64>` carries the numeric attempt ID shared with
`spell_tables::Context::run_id`. A real Connecting notification establishes
the attempt; a table's ID alone cannot rebind the host. It remains stable
across world/zone transports and changes on an actual retry. Provider epoch
is independent and source snapshots survive same-provider transport changes.

The string-taking `SessionStatus::new(state, session_id)` is already present in
the [v0.1.2 release source](https://github.com/eq-p99-tools/eq-network/blob/v0.1.2/crates/eq-network/src/client.rs).
Its signature and display label are preserved. It leaves `run_id` unknown;
`with_run_id(id)` supplies independently known identity. The extensible status
struct gains an additive field; display-only serialization omits that field.
There is no text parsing, hashing, default numeric ID or fabricated authority.
The production emitter always supplies Some from the attempt's sequence owner.

Known consumers checked here are the network production status emitter, network
synthetic lifecycle tests, and the graphical client's three bridge fixtures.
The latter now supply explicit typed IDs. The older standalone logger defines
its own status type rather than calling this constructor. Other external
consumers remain compatible with the old string constructor but must opt into
typed identity before using it as run authority. Hosts must treat an unknown
ID as unavailable for identity-dependent actions, without aborting chat or
other connection processing. `session_id` remains display/logging text only.

## P99 spell-table facts and host providers

`spell_tables::decode` reads variable-length P99 source-ID registration and
destination/source replay records. `SpellId` validates the known 10,000-entry
registry domain for these messages only. Counts, full lengths and every ID
are validated before output allocation. Entry order and duplicates are kept;
an error returns no valid prefix. The packets carry IDs, not definition values.

`WorldEvent::SpellTable(spell_tables::Event)` is a new exhaustive-enum variant;
consumers must handle it. The P99 server policy emits complete tables or typed
unavailability directly from world and zone receive paths, before ordinary
profile/admission filtering. Other server policies do not consume these opcodes.
A failed event callback remains a session failure. No packets are sent for
these messages, and no capabilities or motion rules change.

An event's run ID/revision describes network order, not an installed-provider
epoch. It spans successive world/zone transports in one attempt; zone context
already names the admission session before its profile arrives. A new network
attempt may start new ordering without clearing the host's provider snapshots.
The run ID formatted as sixteen lower-case hexadecimal digits equals that
attempt's `SessionStatus.session_id`. The actual Connecting notification follows
the run reset; a host binds a successor from that lifecycle fact, never merely
from a new run ID appearing in table data. Producer epoch/policy must already
be captured before enqueue so a stale Connecting cannot rebind a replacement.

The host owns its installed-spell provider, typed cached projections, effective
definitions and a separate epoch/policy binding on its event bridge. Under the
chosen lifecycle policy, snapshots survive zone/world transport reconnects in
the same logical provider lifetime. Explicit provider replacement starts a new
epoch requiring actual registration and must not leak overlays to another
installation or server policy. This is an application lifecycle policy, not
a claim that every native teardown path was established.

Registration snapshots a first-seen source's CURRENT effective projection;
duplicates do not refresh it. Replay uses cached source projections in wire
order, retains destination ID/text and every excluded field, and must validate
the entire batch before atomically publishing changes. It must not copy an
entire source definition, chase live aliases or restore omitted destinations. Missing
source data and malformed events must surface as unavailable, never a silent
fallback or partial application. Hosts must route these facts before their
own player/profile gates. This networking API applies no installed definitions.

## Titanium alternate advancement window

`PlayerState::titanium_profile_expansions` carries the character profile's
expansion mask for the current admission. A received zero is `Some(Expansions(0))`.
`PlayerState::titanium_aa_game_master` starts with the profile GM flag, which
can differ from the spawn listing. Hosts maintaining a local copy should use
`PlayerState::apply_own_listing` for the player's listing updates and handle
levels as before. Other generations supply `None` for both fields.

Discard both values when the admission ends. Keep the login mask separate
and continue checking the session's capabilities for requests. Neither
display input gives the player any new permission.

**Breaking change.** Hosts constructing a complete `PlayerState` literal
must include both fields. Use `None` for unavailable values.
