# The world around the player

[API contract](../../API-CONTRACT.md)

- [Door clicks and the clicked point](#door-clicks-and-the-clicked-point)
- [The item held in a door click](#the-item-held-in-a-door-click)
- [Titanium lifts and door mechanisms](#titanium-lifts-and-door-mechanisms)
- [EQMac doors and ground items](#eqmac-doors-and-ground-items)
- [Titanium liquid reports and their damage record (read R49-3)](#titanium-liquid-reports-and-their-damage-record-read-r49-3)
- [Reporting drowning and lava on Titanium](#reporting-drowning-and-lava-on-titanium)
- [Local Titanium environmental AA observations](#local-titanium-environmental-aa-observations)
- [Titanium observer sight](#titanium-observer-sight)
- [Titanium event saves](#titanium-event-saves)
- [File warnings at world login](#file-warnings-at-world-login)
- [Weekly machine report](#weekly-machine-report)
- [Server filters](#server-filters)
- [Server message gaps](#server-message-gaps)
- [Local EQEmu fixture cleanup](#local-eqemu-fixture-cleanup)

## Door clicks and the clicked point

`DoorCommand::Click` carries `point: Option<Position>`: where the host's own
click ray hit the door's model as drawn, in server axes. A host must send a point
only from its own ray hit on the door it names, never a made-up one. On Titanium
(and RoF2, inferred, 6.489) the session admits the click when the 3-D distance from
that point to the player is no more than the player's size and 20, the program's
rule (0x49812e, 0x4906c5, 0x435b55, 0x644368; read R16b, R16e; checklist 6.530).
The size is the player's own spawn's size as the server told it, kept through size
appearances and illusions; where that is 0 or not yet heard, `EQEmu`'s size for
the race (inferred for the program's model default), and 0 for an unlisted race.
Past the limit it answers `doors::DoorAnswer::Action` with string 1462, as before.

A point that is not finite, or lies more than 200 and the player's size from the
door's origin where it stands now, is refused in our own words with no string
(our guard, not the program's). With no point (a key, a script) the reach is
today's: 3-D to the door's origin where it stands now, within 20, which is
stricter than the program. `EQMac` ignores the point and keeps its read 2-D rule.

## The item held in a door click

A Titanium door click names what the player holds on the cursor, as read R49-22b
reads the program (checklist 6.537; 0x49812e and 0x4906c5).
`Request::ClickDoor { door_id, held }` and
`doors::titanium_click(id, player_id, held: Option<HeldItem>)` write 16 bytes:
- the door at +0;
- the skill at +4, at most 254;
- the cursor item's ID at +8, or -1 for an empty cursor;
- the clicker at +12.

`HeldItem::skill` is the player's Pick Lock value when the cursor holds a
lockpick (`LOCKPICK_ITEM_TYPE`, 12, and not a container). Anything else, keys
included, carries 0. Bytes 1 to 3 are not a field: the program leaves stack
contents there. The official client's recordings show 3 in byte 1, and the
encoder keeps it.

The session takes the item and the skill from its own tracked inventory and
profile, never from the host. No item on the cursor, or an inventory not yet
loaded or made stale, sends -1, and a stack or an item with charges is named by
its ID alone. The click never moves, drops or gives the item, and the ID appears
in no event or diagnostic the host hears. The program refuses no keyed or locked
door itself, and neither does the session: the lock lines are the server's.

Not yet built:
- A trapped door type sends item -1 and the Disarm Traps value. The read names
  only part of that list of types, so a follow-up waits for the rest.
- A type 57 door's contact click. Door +0xa4, +0xb4 and +0xb8 are not key
  data, which corrects R16e.

Stock `EQEmu` reads none of these fields: it takes the key from its own copy of
the inventory and the key ring, and answers with its own lines and
`OP_MoveDoor`. `EQMac`'s program asks for a clear cursor first, so its session
still refuses a click with an item there, and its encoder refuses a `held` item.
RoF2 sends -1 until its click is read.

## Titanium lifts and door mechanisms

`doors::titanium` holds Titanium's own door rules, read from `eqgame.exe`:
`Vertical::of` (rise or sink, travel and speeds by open type, 0x4368b3), `Slide::of`
(sideways, by each sliding type, 0x4366e8), `Turn::of` (a hinged door about the
vertical, a drawbridge, lever or pendulum about its own level axis), `Solidity::of` (whether the floor sweep stands a
player on a door, 0x490370, and whether it stops them: every door does,
0x42cdb1),
`returns_after` and `returns_at` (the client's own return, 0x48faa5) and `field`
(door +0x66, the param's low 16 bits as an i16). The field stays as spawned; the
server message that changes it later (0x45e626) is not traced. `Solidity` is a
Titanium rule only; another generation keeps its own (`Solidity::BOTH`).

`Lifts` steps every vertical door from the received spawn and actions with the
program's rule, including the client's own return, so the session and a frontend
that follow the same updates agree on a door's height. Motion starts only on the
server's 0x700d action; a click sends 0x043b and predicts nothing. The return is
local and sends nothing, except for types 40 and 45, whose return the session sends
as `Request::ReturnDoor`: 0x043b with the door id, 0xfe and zeros, naming no player
(0x490b20, read R1c).

`MovementRequest::support` names what the frontend's floor sweep stands the
player on, as a `Support` (non-exhaustive; `Support::Door(id)` or `Support::Spawn(sample)`), set with
`MovementRequest::supported_by`. While a request names the same lift, the session
keeps an account with it: the rider may rise in all as far as the lift has risen
since they first named it, less what they have risen while naming it, so a
frontend whose lift runs behind the session's spends late what it did not spend
early and never rises past the lift (`MovementGuard::lift_since`,
`MovementGuard::allow_lift_rise`, `Lifts::carry`). The door must be a floor the
program stands players on, with the last accepted position within `RIDER_REACH`
(310 units in 3D) of where the door stood at that sample, so a lift taller than
the reach carries its rider all the way. A request naming nothing, another door, or a lift that
sank over the interval closes the account; only a request that names a support
spends any of it. The rise composes with the ordinary grant: horizontal motion
keeps its speed budget, a still rider is passive, and a lift carries (or holds
at its top) a player whose input is withdrawn only straight up. Nothing
lift-specific is sent; the risen height goes out by the generation's ordinary
gate. `Lifts::returns_at` and `Lifts::sinks` give a vertical door's own return
time, from where it stood, and whether it sank over an interval.

## EQMac doors and ground items

`doors::eqmac::decode` and `objects::eqmac::decode` expose EQMac layouts through
the existing typed door/object updates; `message::eqmac` routes them on the
generation wire. `objects::eqmac::pickup` and `request::eqmac(Request::PickUp)`
encode the established EQMac click body. Server policy still controls whether
the session offers pickup or door interaction. This adds no event variants or
inventory writer. EQMac's refusal sentinel becomes the existing
`ObjectUpdate::Kept`, which identifies the actor but cannot identify the object.
`objects::ObjectAnswer::Action { error: None }` still means transport submission, and disappearance
still means visibility changed; only authoritative item packets grant inventory.
Requests older than an object's replacement are refused without a send. See
[the evidence and activation limits](../eqmac-world-objects.md).
One unresolved EQMac pickup holds only further pickup requests; unrelated
inventory actions retain their existing guards. Another actor's or unattributed
removal of the pending object, an authoritative inventory snapshot, or a
three-second local wait expiry cancels that hold without acknowledging success,
granting an item, settling a move, or sending a retry. Expiry is a local
duplicate-suppression bound, not a server response guarantee. After cancellation,
constant-size admission-scoped state records that late untagged/cursor results
cannot uniquely answer a newer pickup, even with a reused object ID. The newer
wait can still be cancelled by an authoritative snapshot or its own expiry;
ambiguous removal packets cannot cancel it. Only a new admission restores unique
result attribution.
The result rule is selected through the generation interface; the established
Titanium path is preserved. TAKP and Quarm offer `GroundItems` with this rule.
Their door definitions/actions are replayed at admission. Both offer `Doors`
with a click owner restricted to ordinary EQMac types 0--8 and the documented
definition, empty-cursor, freshness, motion and reach guards. Hidden server
locks, movability and scripts retain authority; submission is not an opening.
Additive APIs `doors::eqmac::click` and `request::eqmac(Request::ClickDoor)`
encode the eight-byte ordinary no-held-item request with the player's ID.
`doors::eqmac::ordinary` identifies supported definitions, and `Hinge` exposes
their local motion/return clocks for the network guard and frontend pose.
Only received definitions/actions set those targets; a click predicts no state.
Specialized or unknown mechanisms remain visible without ordinary use. No
event variants or definition fields change.


## Titanium liquid reports and their damage record (read R49-3)

Every Titanium session, `EQEmu` local or not and P99, offers `Drowning` and
`LavaHeat`, as the Titanium program reports them on any server. After each
accepted Titanium report, the session sends `OP_EnvDamage` and then the
program's damage record, `OP_Damage` 0x5c78
(`hazards::titanium_damage_record`, read R49-3 c). Falls get the same
record (R49-3a). `EQEmu` relays the record to every client in the zone,
the sender included for every type but a fall, and applies nothing. P99's
handling is unknown, and its first use there is the attended liquid row.
The record is skipped where the player's HP,
less the amount, would be below -10, the program's death path. The session
judges that from the server's last HP plus what the items add, and only
where it can count the items (inferred, 6.491b). No Titanium server type
counts them yet, so the record goes.

On Titanium the session also refuses any report in the freeze stance
(posture 102) and for a carrier race (0x8d, 0x48, 0x49, 0x72, 0x194), as
the program's shared report function does (R49-3 d, R49-3a).

`hazards::HazardAnswer::Reported { hazard, amount, record }` follows
every report the session sent, falls included, so a front end can print the
program's own line (R49-3 e). `record` says whether the damage record
followed, so a front end can expect its echo.

Zone 200's lava is `LiquidHazard::ZoneHeat`, sent as type 244 under
`LavaHeat`. Velious water's cold is `LiquidHazard::Cold`, sent as
`Hazard::Freezing`, Titanium type 246, under the new `Capability::ColdWater`.
It's offered on every Titanium session and shares the feet tick with lava
(reads R49-3 b and R49-26: region kind 8, `VW`, at the origin). The host
works out the amount, 50 − cold resist / 3 with a floor of 10. TAKP and Quarm
don't offer it until a Mac read. **Breaking:** `LiquidHazard::Cold` and
`Capability::ColdWater` on exhaustive enums; `Capability::ALL` grows to 91.

**Breaking:**
- `hazards::HazardAnswer::Reported`;
- `LiquidHazard::ZoneHeat` and `Hazard::ZoneHeat` on exhaustive enums;
- `Hazard` is now `Serialize`.

## Reporting drowning and lava on Titanium

`Capability::Drowning` and `Capability::LavaHeat` cover the two liquid
reports. `HazardCommand::Liquid { hazard, amount, observation }` sends one, and
`hazards::HazardAnswer::LiquidRevision { revision }` tells the revision the
observation must name; the admission is in the event's envelope.
Every Titanium policy, `EQEmu` local or not and P99, offers the two
capabilities (see "Titanium liquid reports and their damage record"); Quarm
and TAKP keep falls only and refuse `HazardCommand::Liquid` before anything is sent. `HazardCommand::Environmental` keeps the completed-fall path and
refuses every other hazard.

The session raises `hazards::HazardAnswer::LiquidRevision` at admission and whenever an input
of the air or heat calculation changes: the player's own position, hit
points, appearance, posture, buffs and spell effects, death, inventory and
level updates, and zone transfer state. A `HazardCommand::Liquid` report is accepted
only when its stamp names the current admission, its `revision` is the
latest one raised, its `observation.position` equals the session body's
current X, Y and Z bit for bit, its `observation.sampled_at` is within 250
milliseconds, the player is admitted and not dead or transferring, its
`amount` is positive, and at least one second has passed since the last
accepted report of the same hazard. Anything else is refused with a
diagnostic and no wire change; the next revision is the host's signal to
sample again. An accepted report is sent as the Titanium environmental
record with damage type 251 (drowning) or 250 (lava), 244 for zone 200's
lava, laid out as the Titanium program builds it (read R49-3 c). `PlayerState.titanium_environment` carries the profile's
zone, base fire and cold resistance and whether any alternate advancement
rank is present. Titanium `eqgame.exe` copies them from its record's dwords
0x324c (0x4b9f3c) and 0x3248 (0x4b9f1e). The record starts behind the
profile's 4-byte checksum, so they are the profile's bytes 12880 and 12876.
The cited EQEmu Titanium encoder writes a constant 25 in both through its
`unknown12864` block copy. The decoder retains the received dwords. The
server owns effective resistance, health
and death. The same record gives the base magic, disease and poison resists
(bytes 12884, 12888 and 12892) and what the profile adds to the shown armor
class and attack (12924 and 12928). [Profile layout][titanium-profile] [EQEmu encoder][titanium-encoder]

[titanium-profile]: https://github.com/EQEmu/EQEmu/blob/4aceae18b94ffaafc08e2b17bc41cd72c77f795d/common/patches/titanium_structs.h#L883
[titanium-encoder]: https://github.com/EQEmu/EQEmu/blob/4aceae18b94ffaafc08e2b17bc41cd72c77f795d/common/patches/titanium.cpp#L1600-L1606

## Local Titanium environmental AA observations

The local-endpoint EQEmu policy publishes read-only
`alternate_advancement::AdvancementAnswer::Updated { updates }` ordered facts. The complete
profile AA selection array and `OP_RespondAA` replace selected records;
`OP_SendAATable` supplies individual definitions with required level, class
mask and signed effects. Exact selected definition IDs determine membership.
The raw selection value is retained and never used as an effect multiplier.
An unowned definition grants no rank, and a partial table does not establish
missing selected definitions. Pre-admission facts are staged and then stamped
with the receiving admission in one batch, after `Entered` and before `Ready`.
Core applies every fact in order, including withdrawals; the batch is not a
complete-table assertion. One `hazards::HazardAnswer::LiquidRevision` follows the whole batch.
Post-admission facts publish immediately as singleton batches. This reduces
admission event amplification without enlarging the viewer queue or proving
that all possible queue saturation is prevented.

Since checklist 6.547 the facts also carry the rest of the Titanium AA
state, each field raw under its wire name: every `OP_SendAATable` header
field (the string ids, `cost`, `cost2`, the prerequisite pair, `type`,
`spellid`, the timer id `spell_type`, `spell_refresh`, `max_level`,
`last_id`, `next_id`); the profile's `aapoints_spent`, `aapoints` and `expAA`
as `Update::Points`; the 12-byte `OP_AAExpUpdate` 0x5f58 as
`Update::Progress` (experience as the server scales it to 0..330, unspent
points and the split percentage); and the server's 12-byte `OP_AAAction`
0x0681 as `Update::Timer` {`begin`, `ability`, `end`}, where `ability` is a
definition's `spell_type` and `end` is the server's clock when it sent the
timer, not a deadline. The session does no timer arithmetic and keeps no
timers; it publishes each as received. Points, experience and timers change
no effect, so they bring no `hazards::HazardAnswer::LiquidRevision`.

Since checklist 6.548 a TAKP session publishes `EQMac`'s AA facts the
same way, from TAKP's layouts, keyed by the Mac AA id the client knows:
`OP_RespondAA` 0x1542 (227 bytes: a first byte TAKP fills with the points
spent, inferred from its use, then 226 rank bytes, id `r + 1` at `r + 1`;
id 211's constant 3, TAKP's Fleet of Foot workaround, is passed through) as
`Update::MacRanks`; the profile's AA array (nonzero ids only, the value as
sent, which TAKP makes the rank times 16) as `Update::MacSelections` and its
`aapoints`, `expAA` and `perAA` as `Update::MacPoints`; `OP_AAExpUpdate`
0x2342 (8 bytes) as `Update::MacProgress`; and the server's 12-byte
`OP_AAAction` 0x1442, keyed by the Mac AA id, as `Update::MacTimer`. `EQMac`
servers send no definitions, so no Mac fact enters the environmental sums.
Quarm shares the decoding, assumed as TAKP, but isn't offered it until its
own attended row. An unreadable Mac
packet withdraws as its Titanium kind does, and a timer withdraws nothing.

Since checklist 6.556 the session can send Titanium's AA requests. Since
6.581 `Capability::AlternateAdvancement` is listed on every stock `EQEmu`
and TAKP session, from source; their live rows (6.556, 6.562) are owed. P99,
Quarm and RoF2 never list it, and there the three commands are refused as
not offered. On TAKP only the split goes (below): Train and
Activate stay refused until the client's AA data is read (R49-41b).
`AdvancementCommand::Train { rank_id }` buys a
rank, `AdvancementCommand::Activate { rank_id, target }` uses an owned
rank's ability, and `AdvancementCommand::SetSplit { percentage }` sets the
share of experience that goes to AAs, each as one 16-byte `OP_AAAction`
0x0681 {action, ability, target, exp}: train is action 3 with the rank id,
activate action 0 with the owned rank id and the target's spawn or 0, a
split of 1 to 100 action 1, and 0 action 2 (off). Which ids and actions the
program itself sends is read R49-39, inferred until then.

The session checks each request against a bounded, never published view of
what this admission's facts said: the definitions offered (at most 4096;
one past that is not kept, so a train for it is refused), the latest
selections and the latest unspent points (`Update::Points` or
`Update::Progress`, whichever came last). It follows every withdrawal and a
new admission starts it afresh. Each check is one EQEmu makes too, and what
is not known refuses. A train goes only for an offered rank the player does
not own, whose rank before it the table shows owned, which costs no more
than the unspent points, whose level is no higher than the player's current
level and whose class mask has the player's class. EQEmu's table offers each
ability's owned rank and the next, or its first, so a rank another offered
rank follows is owned; otherwise the selections name it, by exact id in
`OP_RespondAA` and by an ability's first rank in the profile. So a maxed
ability above rank one, which has no following rank in the table and which
the profile names only by its first rank, reads as not owned until an
`OP_RespondAA` names its exact rank: until then it can't be activated. The
local live row checks that the zone entry brings an `OP_RespondAA` (our
client sends `OP_UpdateAA`); if it brings none, the offer waits on a fix.
Prerequisite abilities are left to the server. One train is in flight at a time, until
EQEmu's answer (`OP_RespondAA`, then `OP_AAExpUpdate`) or 5 seconds. An
activation goes for an owned rank with an ability (`spellid` not -1), at
most one a second; a split change at most one a second, and above 100 is
refused where EQEmu would quietly set 0. The waits and paces are ours,
inferred. A refusal is `alternate_advancement::AdvancementAnswer::Refused
{ reason, refusal }`: `refusal` is an
`alternate_advancement::Refusal` for the host to word, and None where the
session refused the command as it refuses any (an earlier admission, not
offered); `reason` says the same in this library's words. The server's own
answers (the gain line, the reuse wait, the split's on and off lines) reach
the host as its other lines do.

Since checklist 6.562 the same three commands also encode for the `EQMac`
generation, still listed by no server type: TAKP's `OP_AAAction` 0x1442 is
256 bytes of text, NUL-padded and built from fixed words and numbers only:
`buy N`, `activate N` (N the Mac AA id, 1 to 226, as `Update::MacRanks`
names it; TAKP picks the rank to buy itself), `on N` for a split of 1 to
100 and `off` for 0. The exact bytes are read R49-41a, inferred until then.
On `EQMac` the session sends only the split for now. TAKP's buy checks
neither level nor class, which the Mac client keeps itself (read R49-41b),
so a train is refused as `Refusal::Unknown` until the session has the
client's AA data; an activation is refused the same way, since which ids
are passive is that data too and TAKP answers a passive one with a line
while the player sits, feigns or rides a boat. An activation's `target`
must be None on `EQMac`, refused as `Refusal::OutOfRange` otherwise: TAKP's
text names no target and uses the server's stored one, which the session's
own selection does not prove. Turning the split on needs a known level of
51 or more (`Refusal::LevelTooLow`, or `Refusal::Unknown` when the level
isn't known): TAKP takes `on N` at any level and turns it off again below
51 at the next experience change, so ours is 51, inferred until R49-41.
Turning it off goes at any level. TAKP offers it from source, its live row
owed; Quarm, assumed as TAKP, waits for its own attended row, and P99 is
never offered it.

Malformed packets withdraw their affected observation. An unreadable
profile withdraws its points with its selections (`Update::Points(None)`),
unreadable experience withdraws the last (`Update::Progress(None)`), and an
unreadable timer withdraws nothing: no timer id in it can be trusted. Each
unreadable line carries no payload bytes; the profile, experience and
timer lines name the length. An unidentified
malformed definition withdraws cached definitions; `OP_ClearAA` withdraws the
whole AA view until replacement facts arrive. These withdrawals never supply
an empty selection. The local effect-list bound is 256 records per definition;
staging and definition retention are separately bounded at 4096. Exceeding a
bound withholds observations.

[EQEmu Titanium AA layouts](https://github.com/EQEmu/EQEmu/blob/f5ec714c8835b2afd2be1812bb9033ff70a17a64/common/patches/titanium_structs.h#L3229-L3261)
[EQEmu AA encoders](https://github.com/EQEmu/EQEmu/blob/f5ec714c8835b2afd2be1812bb9033ff70a17a64/common/patches/titanium.cpp#L1749-L1816)

## Overlapping zone offers on Titanium and EQMac

After the client requests a zone change, a second move or bind offer before
the answer does not start another transfer, move the player locally or extend
the wait. The host receives one `WorldEvent::ZoneTransfer`. The server's answer
decides where the player goes. If the server refuses, a death received during
the wait still holds movement. The client does not retry the skipped offer.

Titanium filters the second offer before dispatch. On Quarm and TAKP the
session keeps the first request as a client policy. If Quarm sends the first
notice of a death in a move home, the host still receives
`ZoningAnswer::DeathBind` even when another transfer is pending.

The session emits a `ClientEvent::Diagnostic` for each move or bind offer
and each zone answer. The offer includes `skipped_pending=true` when the
first request is still waiting for an answer. Each line gives the zone,
instance and coordinates when available. The answer also includes the
server's result code. Use the next admission to check where the character
actually arrived.

## Titanium observer sight

`WorldEvent::Visibility` retains the dialect and raw invisibility value.
Titanium spawn appearance carries optional raw invisibility and GM fields.
Hosts can install a `vision::SightCatalog` with `Client::with_sight_catalog`
to evaluate observed own buffs using their effective spell definitions.
`vision::SightAnswer::Observer` reports a change within one admission. Reset
this projection on entry or loss of the world. A known ordinary invisible
player or NPC with a known non-GM flag can be visible to an observer with
See Invisible. Other values and incomplete metadata stay conservative.

## Titanium event saves

On stock `EQEmu` Titanium, four existing actions now put one more packet on
the wire, after their own: `ListingCommand::ToggleRoleplay` and
`ListingCommand::ToggleAnonymous` (after the appearance update), the player's
`MerchantCommand::Shop` close of an open merchant's window (after the close),
and the server's end of an open loot (`LootUpdate::Closed`). Each sends
`OP_Save` (0x736b, 192 bytes): the zone save's body with the event's reason
at +4 (`zoning::save_reason`: 0x0a, 0x0b, 0x14, 0x15), carrying the own
spawn's place at that moment, the heading cut to a whole number. Both Titanium
policies offer these existing event paths; P99 attended verification is pending.
Quarm, TAKP and RoF2 send none, and `Request::EventSave` is
refused on `EQMac`. It is withheld, with a diagnostic and nothing sent, when
the player has no own spawn or place yet, is dead, or has a merchant's window
or a trade open. A refused or paced toggle, and a loot close with no loot
open, send no save. Stock `EQEmu` saves the character on any `OP_Save` and
reads nothing in the body. Reads R49-22g and R49-22h, checklist 6.615.

### A bind landing (slice 2)

A spell that takes hold on the player (`WorldEvent::SpellEffect`, kind 231,
the took-hold flag, target the own spawn) and that the host's
`SightCatalog::bind_slot` names a bind (Titanium SPA 25) goes through the
Titanium program's decision (`binding::titanium_landing`, reads R49-22i and
R49-22j): a zone with the table's no-bind flag says line 0x69; a self bind,
or a GM caster's, sends `OP_Save` with reason 0x0e (`save_reason::BIND_LANDED`)
where the zone permits it, and otherwise says line 0x103; anyone else's bind
sends nothing and says 0x103 unless the zone's time type is 2-4 or the player
stands in one of the program's bind areas. A line reaches the host as
`binding::BindAnswer::Refused { string_id }`, to show in colour 0x121
with no arguments, on every Titanium server type; the save follows the event
saves' server types and gates above. The catalog's default (`None`) keeps
this off, and the `EQMac` and RoF2 generations get no catalog here. The
server's `OP_LogServer` words, which the program reads for the zone term,
are taken as 0 (stock `EQEmu`'s) until they reach the zone session.

## File warnings at world login

On a Titanium world connection, `ClientEvent::FilesOutdated` means the world
warned about the installation. Show the player the names in `files`, or a
general warning if that list is empty. The next login rereads the named
files. With no recognized names it rereads all files checked in that attempt.

A warning lets login continue even when it names a required file. A late
warning leaves character selection alone. A refusal or an empty reply still
ends the attempt.

## Waiting at character selection

On a Titanium world connection the session allows three minutes without
a reply or other incoming traffic. This lets a quiet character selection
survive a lost statistics request or reply. The client still asks at the
ordinary interval. Login steps, reliable sends and zone entry keep their
own deadlines. Hosts using the transport directly can select this limit
after negotiation with `Session::set_titanium_world_timeouts`.

## A legacy server closes the connection

When a TAKP or Quarm server closes the connection, the session still
delivers earlier messages and lets the host answer them. On the first
read past the last available message, the error keeps its text
`server closed session` and carries `eq_network::old_transport::ServerClosed`.
With reconnects off, match `RunError::Failed(error)` and check
`error.is::<ServerClosed>()`. A local stop, silence alone or another read
after the end does not carry this type. The flags give no reason for the close.

## Local addresses at world login

On a P99 world login request the session asks the configured
`Machine::login_ipv4` for a fresh list, independently of the weekly report.
Supply the addresses the player intends to share, including loopback.
The session skips unspecified addresses, sorts in network byte order,
keeps duplicates and takes the first 493. With no machine, the default
method, or no usable entries, the list remains loopback followed by the
connection's own non-loopback IPv4 address when available. Other server
types do not request the list.

## Weekly machine report

Only P99 uses `ClientConfig::sysinfo`. The host supplies a `Machine` and
keeps its last report time. The session asks for the measurements just
before character entry when the report is due.

The host selects one of three profiles. Measurements from a 32-bit
program running on Windows 11 with the two XP compatibility modes and
without a compatibility mode gave these limits.

| WindowsVersion | Reported version | Service pack | Physical limit | Virtual space |
| --- | --- | --- | --- | --- |
| `XpServicePack2` (default) | 5.1 | Service Pack 2 | 1,024 MiB | 2,048 MiB |
| `XpServicePack3` | 5.1 | Service Pack 3 | 1,024 MiB | 2,048 MiB |
| `Windows11` (Windows 10/11) | 6.2 | none | 2,048 MiB | 2,048 MiB |

Supply installed memory in `physical_mb`. Encoding applies the profile
limit even if the host supplies more. The `virtual_mb` field remains for
existing callers. Its value cannot override `WindowsVersion::VIRTUAL_MB`.
Hosts that need to display the capped value can use
`WindowsVersion::physical_mb`. Exhaustive matches must handle the new
`XpServicePack3` variant. It shares the XP SP2 display layout by inference.

For every profile, supply the game window size in
`screen_width` and `screen_height` and the monitor mode in `desktop_width`,
`desktop_height` and `refresh_hz`. The window goes first. With
`WindowsVersion::Windows11`, the adapter description ends at the first NUL
or the last complete character within 64 bytes. The device name is unused. The version fields carry 6.2, the
answer observed by a 32-bit program with Titanium's manifest settings on
Windows 11. The XP profiles keep the separate adapter and device fields.
The logger supplies 800 by 600 for both sizes, so its bytes stay the same.

## Server filters

`ClientConfig::server_filters` is the set a character starts with; the
default is the packet each generation's client is known to send.
`ClientConfig::validate` refuses a mode the generation's packet cannot say
(`ServerFilters::check`), as do both commands below, so a kept set always
encodes at zone-in. `FilterCategory::modes(dialect)` is the one statement of
which kinds and modes a generation takes: empty for a kind its packet lacks
(left out, whatever its mode) and for RoF2. `ServerFilters::fitted(dialect)`
returns a set reset to each kind's default wherever the generation cannot
say its mode.

At the character list, `GameCommand::ChooseServerFilters { selection_id,
filters }` keeps a set for the character entered next; send it before
`SelectCharacter`. The character's first zone-in sends it on every server
type. A return to the character list restores the config's set, so the host
sends `ChooseServerFilters` again before each entry. In a zone,
`SettingCommand::ServerFilters { filters }` keeps a change for
every later zone-in of the character. It goes to the zone at once where
the session offers `Capability::ServerFiltersAtOnce`: every Titanium server
type, since the Titanium client sends the packet again on every change in
its Options window (`filters::sent_on_every_change`). The `EQMac` client's
side is unread, so there the next zone-in carries a change. Every server
type offers `Capability::ServerFilters`.
Each command answers `WorldEvent::ServerFiltersKept { session_id, sent }`
(`session_id` is `None` at the character list) or
`WorldEvent::ServerFiltersRefused`, after which the prior set stands.

The kinds are named for what the servers do with each word. On Titanium
each kind is one row of the client's filter table (eqgame.exe 0x66cd78), in
the table's order, and each mode is the index of that row's choice in the
client's own order: `FilterCategory::modes(Titanium)` lists the choices in
that order, so a host can store and show the index. `ServerFilters::default()`
is the table's defaults: every kind shown but bad words, whose filter
starts on. Word 0, an ini-only switch defaulting to 0, stays 0. The
`EQMac` client's options are unread, so its kinds keep the values the
servers read.

## Server message gaps

`ClientEvent::Gap(Box<Gap>)` tells of a server message the session dropped
or could not read. A packet is judged once everything has had its chance to
take it: whatever nothing took is a gap, and the generation's table only says
why. `Gap` names its `stage` (login, world or zone), the configured `server`,
its `dialect`, the short `zone` (empty at the login and the world, and at a
zone until that zone has named itself), the `opcode`, the generation's table
`name` where one lists it, and the `kind`:

- `Unlisted`: no table row lists the opcode.
- `Unread { reason }`: listed, and left unread for the row's reason.
- `ReadElsewhere`: listed as read only at another stage.
- `PartlyRead { parts }`: read all but these parts, which work to come reads.
  Counted once a stage, since every arrival leaves the same parts.
- `UnknownKind { kind }`: a kind of the message nothing reads.
  A stage counts at most `MOST_KINDS` (4,096) kinds apart; the rest are
  counted under `MORE_KINDS`.
- `Unreadable { part, error }`: the decoders could not read it.
- `Dropped { reason }`: the stage reads it, but nothing took this one, or the
  part that reads it turned it away: a repeat, an answer to nothing asked, a
  message in the wrong phase. The reason is fixed words, and the record never
  carries a sample.
- `Unanswered`: no message at all: the answer to the player's own request did
  not come [within its limit](../../API-CONTRACT.md#requests-waiting-for-an-answer).
  It carries the opcode and length of the request, the name of its kind, and
  no `sample`.
- `Skipped { reason }`: listed as holding nothing worth reading. Counted, but
  `GapKind::is_gap` is false.

Each record counts arrivals (`count`, `min_length`, `max_length`). The first
arrival of a gap (stage, opcode and `GapKind::key`) in a stage is told at once;
repeats are counted in the session and told at most every `GAP_INTERVAL`
(10 s) and when the stage ends. A host sums the counts. The first record of a
gap in an attempt carries `sample`, the first `SAMPLE_BYTES` (256) of the body
in hex, at the zone only; login and world records never carry one, and their
`Unreadable` errors are the decoders' fixed words. A zone sample may hold what
other players said or their names, so a host keeps it local. No record names
a host, an address, the account or a character. The first message of an opcode
that nothing took also writes a diagnostic line.


## Local EQEmu fixture cleanup

`TargetCommand::DepopLocalNpc` carries the current admission, creation time
and reconciled `TargetState`. The chat owner accepts it only when the session
uses `ServerProtocol::EqEmu` with `ClientConfig::local_only`. At the send it
requires the same available target revision and a visible NPC. The normal
admission and freshness guards also apply. A local refusal is diagnostic.

The wire command is the fixed `#depop` chat line. The server acts on its
current target and sends any resulting world changes independently. The
target guard covers state the session has observed at the send. A caller
must verify ownership and observe the exact fixture's removal.
