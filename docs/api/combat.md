# Combat, abilities and duels

[API contract](../../API-CONTRACT.md)

- [Combat requests](#combat-requests)
- [The last hit](#the-last-hit)
- [Titanium hit roll](#titanium-hit-roll)
- [Manual Titanium ranged attacks](#manual-titanium-ranged-attacks)
- [Pet orders](#pet-orders)
- [Shielding](#shielding)
- [Weapon stances](#weapon-stances)
- [Applying a poison](#applying-a-poison)
- [P99 bandage stock](#p99-bandage-stock)
- [Bind Wound posture](#bind-wound-posture)
- [Duel challenges](#duel-challenges)

## Combat requests

Normal combat requests emit `combat::CombatAnswer::Request { request,
status }`. `combat::CombatRequest` distinguishes `Consider { target_id }` from
`AutoAttack { enabled }`; `CombatRequestStatus::Sent` means transport submission
only. `Refused(reason)` means nothing was sent, including an expired request,
an obsolete admission or a server policy that does not offer combat. The reason
is display text; applications must use the status variant for control flow.
Exhaustive `WorldEvent` matches must add the new event. These are unreleased
API additions, not a compatible published patch.

No authoritative autoattack acknowledgment exists on the inspected EQMac path.
A host may display its requested toggle separately; it must not label `Sent`
as server-confirmed combat, a hit or a successful consideration. Only existing
`Consideration`, `Damage` and `Animation` events carry server results. A consider
answer names its own target; it must not be applied to whichever target the host
has since selected. Unknown con/damage values remain observable. Neither target
range nor weapon eligibility is recalculated by the normal toggle owner.
See [combat evidence and limits](../quarm-combat.md).

`considers_by_level` in the [server's rules](../../API-CONTRACT.md#server-rules) says
whether the color is worked out from the level instead. On every server today
the reply's color is preferred. The rule affects display
only and leaves the received color and faction available separately. The
`combat::Consideration::faction` docs give the wire order and cite the pinned
server swaps.

Hosts can round-trip `abilities::Ability` and `combat::ConColor` through Serde,
including an unknown color carried by `ConColor::Other`. To check an inclusive
difficulty limit, call `color.at_most(limit)`. Colors increase from gray through
green, light blue, blue, white and yellow to red. The check returns `false`
when either color is `Other`, even if the two codes match.

For a ground distance in EQ units, use `abilities::melee_reach(own, target)`.
It uses the same body sizes and target race adjustments as `EQEmu`'s
`Mob::CombatRange`. Use `abilities::in_melee_range` for the decision. It compares
squared distances directly to preserve the exact boundary.

## The last hit

On Titanium, `WorldEvent::Death` carries the killing blow. The original
client passes the hit to its ordinary damage display before it names the
corpse. A host can call `Death::display_damage()` at that point and apply
the usual range and chat filters. This uses the low 16 bits of the victim
and killer IDs for display only. The death keeps their full IDs.

`Death::killing_blow` holds the type, the raw spell field and the signed
amount. The SDK emits just the death. Do not apply a second hit, push or
animation. A separate damage record still stands on its own, even with
the same amount. Both the field and the display helper give `None` on
`EQMac` and `RoF2`, where this display rule has not been established.

For compatibility `bind_zone_id` still holds the word at byte 20 on
Titanium and `RoF2`. Titanium reads its low byte as the attack type.
Use the actual zone transfer to decide where to go.

## Titanium hit roll

On the Titanium generation the session rolls the program's own roll when a
bash or a kick hits the player (0x41c905, reads R49-50 and R49-50b). It
rolls for a hit over 0 to the player from a player's bash (damage kind 10)
or from a kick (kind 30) by a class 1 spawn above level 54, unless the
player's race is 10 or 93. The session sends nothing for it, as the program
sends nothing. Its stun branch puts a 2000 ms stun into the one own-player
stun slot, with the same rules as a server stun: the first stun stands, and
the result reaches the host as `control::ControlAnswer::Stun`. When one of the
player's stun resists saves them instead, `control::ControlAnswer::StunSaved` names the
line (0x1679 or 0x2375), which the program prints in colour 10.

The roll's interrupt branch clears locally what the player casts or sings,
sending nothing: a Bard's song of the class's spell ends with
`spells::CastAnswer::SongStopped` and line 0x318e, and a cast the session held ends
with `spells::CastAnswer::Cleared` (no line). A song still in its cast window
is both, so it sends both events. Hosts should drop their cast bar on
`spells::CastAnswer::Cleared` and treat that `SongStopped` as any song stop. The server
may still finish the cast or keep the song going.

The chance and the resists are totals over the player's buffs, from
`SightCatalog::effect_total` (default 0). The host gets every buff record and
every landing without a slot in one call, and answers as the program's buff
cache would: a record's type and bard modifier count, and an SPA the program
keeps the strongest of (such as the stun resist 0xc3) isn't added up. Worn
items aren't counted and count 0. A host that knows a spell's SPA values
should implement it with `buffs::Carried`, which holds the cache's rule, and
`buffs::total_with`, which adds one amount to a total.
A hit that kills the player rolls too: the session can't yet tell one. `EQMac` and RoF2 roll nothing.

## Manual Titanium ranged attacks

An admission offering `Capability::RangedCombat` can take
`CombatCommand::Ranged(RangedAttack)`. Pass the current available
`TargetState` from `targets::TargetAnswer::Changed` and a `RangedLoadout::current` snapshot
from the same admission's inventory, under a stamp of the admission ID and
input time. Reconciled target identity
includes its revision. Any intervening inventory revision invalidates the
queued loadout, including a same-ID replacement or ammo update.

The zone checks readiness, posture, casting/inventory holds, equipped items and
range before it sends. Stock EQEmu applies its class/level skill cap, so a raw
rank of zero or an unavailable rank does not settle eligibility locally. P99
retains a conservative positive-rank prerequisite in the recognized 1–252
range while its first-use behavior is unverified. Local recovery compares
time since the last submission with the current weapon delay. Bows use the
first confirmed eligible quiver in general inventory when its reduction
leaves more than one second. Haste and slow remain outside the local
estimate. The server applies its own timers,
targeting rules and combat resolution. The `CombatRequest` disposition reports
only local submission or refusal. Existing received damage, inventory and chat events
carry the outcomes. The server chooses whether and from which stack to consume
a projectile. Hosts should issue a fresh intent for each explicit input.

## Pet orders

`pets::PetAnswer::Own` reports the current pet's `PetIdentity` (spawn ID and
an admission-scoped revision) whenever the session resolves exactly one
living spawn the server marks as owned by the player. The revision changes
on every owned re-spawn, death, charm or ownership change, including a
duplicate spawn report of the same ID. Pass the latest identity in
`PetRequest::Order { pet }` and the current `TargetState` for orders that
name the target; the session refuses an order whose identity or target no
longer matches ("Your pet has changed") before anything is sent, and
`TargetCommand::Select::expected_pet` pins a pet-specific selection the same way.
That guard is the session's own, not the program's, and it only ever refuses.
An order with no pet (`pet: None` while the session knows of none) goes out:
the program sends every `/pet` order without asking whether there is a pet
(eqgame.exe 0x49975b, read R49-22a), and EQEmu's, Quarm's (fc75fcf) and
TAKP's (44afcbf) handlers return in silence when there is none. The Mac
program is inferred the same (6.610).

The Titanium session ignores a `WorldEvent::Charm` whose pet spawn's race is
in `control::CHARM_IGNORED_RACES` (108, 216 and 472), as the program's
`OP_Charm` handler does (0x453d7b), and says so in a diagnostic. The handler
also ignores a pet whose byte +0x1b3 is set; that field is unread (row
22a-i). The handler prints no line and changes no target, and neither does
the session. `EQMac` and RoF2 keep applying every charm until their
programs are read.
`PetCommand::GuardMe` is Titanium command 6. The Project 1999 provider
selects the classic order set, which excludes Hold, Feign, NoCast and Focus.
The EQEmu provider selects the expanded set. Local submission leaves
execution and any further restrictions to the server.

`PetCommand::project1999_available` is deprecated in favor of
`PetCommand::in_classic_order_set`. The compatibility alias returns the
same classification. The provider chooses the order set for each admission.

## Shielding

Where the server type takes `/shield` (`Capability::Shielding`: stock
`EQEmu`, TAKP and Quarm, each from its own source, none checked live yet;
TAKP's and Quarm's `OP_Shielding` is the 16-bit spawn id alone), send
`CombatCommand::Shield` with the spawn id of the player to shield. The server
checks the level (30), the class (Warrior), its rule, the 3-minute recast,
the target (no NPC, not oneself) and the distance (15), and answers each
refusal, the start and the end with a line of its own; nothing answers on
`OP_Shielding`. The session refuses only spawn id 0 and a shield within
500 ms of the last one (`socials::SocialAnswer::Refused`, nothing sent). Checks
the original makes before it sends (oneself, the class, the level) are the
host's: they may only be stricter than the server's.

P99's `/shield` does nothing, so a host tells the player that and sends
nothing.

## Weapon stances

Where the server type takes them (`Capability::WeaponStances`: stock
`EQEmu` and P99, with attended P99 verification pending; not on the
Mac servers, whose program forms are unread), `SocialCommand::ToggleStance`
is `/sheathe` (`Stance::Sheathed`, state bit 2) or `/aggressive`
(`Stance::Aggressive`, bit 8). The session flips that bit in the player's
state word and sends `OP_PlayerStateAdd` (0x63da) or
`OP_PlayerStateRemove` (0x381d), 8 bytes {own spawn, bit}, as the program
does (R49-6n). Nothing answers and no line is shown. The server passes it
to the others and not back, so the session keeps the player's word itself, in
the player's record. The server's own word on the player's states joins it
there, and so does what the hands hold
([What the player wears](items.md#what-the-player-wears)).

## Applying a poison

`Capability::ApplyingPoison` gates `PoisonCommand::Apply { slot }`. The
inventory feature offers it with `Inventory`, on Titanium and `EQMac`
admissions; RoF2 offers no features. The session follows the Titanium
program's flow (read R49-1, recording checklist 6.493); `EQMac` takes the
same flow, inferred, as its program is not read.

- It refuses, with `poisons::PoisoningAnswer::Refused` and nothing sent, in this
  library's words with no `string_id`: while the inventory is not current,
  while the slot has moves unconfirmed, when the slot holds no item of type
  42, when the slot is inside a bag (the program's item use passes only
  top-level slots, the cursor included), and while the player's skills are
  not yet known.
- With the Apply Poison skill at 0 it refuses with `string_id` 0x305f.
- A standing player is sat down through the usual posture request and
  `WorldEvent::Posture`. A player still not sitting (ducking, lying,
  feigning) is refused with `string_id` 0x305d.
- A command while a poison is waiting or in flight is ignored, as the
  program ignores it: a diagnostic, and no world event. It is ignored only
  after the sit and the 0x305d refusal, in the program's order, so a
  standing player's click while one is in flight still sits them. One left
  unanswered for 10 s is in flight no more, and for 10 s after that another
  is refused, as the server may yet use the first up. The program waits
  without a limit; this one is ours.
- Otherwise the wait starts, with `poisons::PoisoningAnswer::Started { slot,
  string_id: 0x305e }`. The request goes out once the seated wait passes
  the delay, read each tick as the program reads it (read R49-1f): effect
  234's total in ms where that is not 0, else 10 s. A negative total never
  sends; the wait then ends only with a posture or zone change.
- The host reports that total with `PoisonCommand::Wait { total_ms }`
  (6.493b), offered with `Capability::ApplyingPoison`, whenever it changes
  and after each admission: effect 234 from every active buff at its
  caster's level (type-4 records negated) and every AA the class may use at
  its level; worn items do not count. It is the host's own report, never a
  script's. `None` means something that could carry the effect is unknown,
  such as a buff's spell. Untold or `None`, the session waits 10 s, which
  departs where a total is not 0: slower below 10 s, faster above it or when
  negative.
- Any posture change before the send, a stand and re-sit between two ticks
  included, cancels it with `poisons::PoisoningAnswer::Interrupted { string_id:
  0x30d1 }` and nothing sent. A click checks this first, so a stand and a
  click before the next tick cancel and start anew. Leaving the zone drops
  it silently, as the program's zoning does.

It never removes the poison itself: the server's own inventory record does,
applied or not. `WorldEvent::PoisonAnswered { slot, applied }` is the
server's answer and ends the request in flight; the program says 0x3269 when
`applied`, else 0x326a, in colour 0x10e. The program's lines for 0x305f,
0x305d, 0x305e and 0x30d1 are in colour 0x111.

## P99 bandage stock

A P99 Bind Wound request on the explicitly selected self or nearby player
can hold inventory while awaiting
stock evidence. A terminal reply or local expiry releases that hold.
`InventoryUpdate::BandageStockUncertain` lists possible spent slots still
awaiting a covering update. `Inventory::bandage_stock_uncertain` includes
a parent bag when any of its contents are uncertain. The older item count
stays visible and bounds carried weight from above. An expiry reports
`BindWoundUpdate::Unconfirmed { stock_uncertain }`. A received stock change
can settle the inventory side without resolving the bandaging outcome.
After an expiry another bandage waits until the untagged reply arrives or the
request is [given up](../../API-CONTRACT.md#requests-waiting-for-an-answer), 10 s later. The stock
shown is then the stock held, which `InventoryUpdate::BandageStockPending(false)`
says: it also clears `Inventory::bandage_stock_uncertain`. Neither wait extends
the inventory action hold.

## Bind Wound posture

A successfully submitted Titanium Bind Wound from standing sends the bandage
request followed by its kneeling posture. The local `PostureState::Bandaging`
refuses voluntary movement until a terminal bandage reply or the existing
result safety timeout releases it. The timeout is not a confirmed outcome and
settles neither the stock nor the untagged reply. A seated start sends
no extra posture and stays seated on the reply. Other generations retain their
existing posture behavior. Feign and stay-seated-on-hit options do not bypass
this standing-player kneel.

## Duel challenges

Where the server type answers duels (`Capability::Dueling`: Titanium EQEmu
and P99, and TAKP and Quarm as below), the session keeps a duel as the Titanium program does (read
R49-6): the challenge the player sent, the one waiting for them, and
whether a duel is on. It tells the host what happened in
`WorldEvent::DuelNews` with a `socials::DuelNews`, one for each line the
program shows; the host words them from the installed string table.

`DuelCommand::Challenge` is `/duel`. Put the player's target in
`target`, or 0 for none. It always acts on that target:

- At no player, or at the player themself, it sends nothing and tells
  `NoPlayerTarget` or `NotYourself`.
- During a duel it sends nothing and tells `AlreadyDueling`.
- At the player who challenged them, it accepts: `OP_RequestDuel`, then
  `OP_DuelAccept`, each naming the challenger and then the player. The
  news is `Accepting`.
- While another player's challenge waits, it sends nothing and tells
  `ConsideringAnother`.
- Otherwise it challenges (`OP_RequestDuel` only) and tells `Challenging`.
  A second challenge replaces the first. The program has no distance test
  and no time-out, so neither does the session.

A challenge reaching the player is `Challenged`, unless the program would
turn it down on its own. Then the session sends the program's 12-byte
`OP` 0x3ea0 refusal (`socials::DUEL_AUTO_DECLINE_OPCODE`) with a reason:
1 while a duel is on, 2 while another challenge waits or the player has
challenged someone else. Reason 0, the ignore list, is not taken, because
the session keeps no ignore list. The same challenger again, or the
opponent during the duel, changes nothing. A challenge from the one the
player challenged starts the duel with nothing sent (`Begun`).

The player's side of the duel is the one they challenged or accepted
(read R49-6d), and only it ends one:

- **Its death:** `Won` when the player killed them during the duel, and
  the session sends the program's 8-byte 0x3bad {opponent, player}
  (`socials::titanium_duel_over`). Otherwise `Ended`, which also covers a
  challenge that was never accepted. A challenger's death changes nothing.
- **Its leaving the zone:** `Forfeited` during the duel, also with 0x3bad,
  or `Lapsed` before it.
- **Its own program's refusal** (0x3ea0, `DuelUpdate::AutoDeclined`):
  `TurnedDown`, with the reason. This ends the player's side and keeps a
  challenge waiting for the player. `EQEmu` never passes this on.

`EQEmu` takes 0x3bad as its 12-byte decline, so it drops the 8-byte form.
The player's own death, zoning and logging out forget the duel.

A waiting challenge also comes as `WorldEvent::DuelOffer` with a
`socials::DuelQuestion`. The program has no such window, so the host shows
it only as a setting that says it departs from the original. Answer it
with `DuelCommand::Answer`, copying `id` into `offer_id`. A yes sends
exactly what `/duel` at the challenger sends. A no forgets the challenge
here and sends nothing: Titanium has no decline. If a waiting challenger
leaves the zone, the session also forgets that unanswered challenge locally.
This lets the host take a fresh challenge without sending a refusal or
announcing a forfeit. The question closes with
`WorldEvent::ConsentClosed`, `AnswerSent` after an answer and
`Interrupted` when the duel state is forgotten. A stale answer, or one naming a
challenger gone from the zone, is refused and sends nothing (ours:
`EQEmu` looks the one named up without checking they exist). Outside a zone, `/duel` and the answer are refused;
the session makes no posture or motion test, as the program makes none. `Request::AnswerDuel` with `accept: false` is refused
on Titanium.

`EQEmu` maps 0x3bad, not 0x3ea0, to its decline, so on stock `EQEmu` a
refusal the program sends is never told to the challenger. The challenger
stays challenging until they zone or die, as with the original client.
The first P99 use of 0x3ea0 and of the two-packet accept is attended.

### On TAKP and Quarm

TAKP and Quarm offer the `EQMac` program's duel (TAKP program reads 11g
and 11h, checklist 6.622), source-derived from each server's handlers
(TAKP 44afcbf, Quarm fc75fcf), not live; the first public use is attended.
It keeps the same three facts and tells the same `DuelNews`, with these
differences:

- `/duel` takes any spawn that isn't a corpse, NPCs included, and tests
  for no target (`NoPlayerTarget`) before the player themself.
- Its packets are 16-bit ids: `OP_RequestDuel` 0xcf40 {other, player},
  and to accept, 0xcf40 then `OP_DuelAccept` 0x5d41 {challenger, player}.
- Its own refusals are `OP_DuelResponse` 0xd040, 6 bytes {challenger,
  player, reason}, with the same reasons 1 and 2.
- TAKP relays the other client's 0xd040 as `DuelUpdate::Refused`; from the
  one the player challenged it is `TurnedDown`, reason 0 (their `/decline`
  or ignore list), 1 or 2, as Titanium's refusal is. Quarm sends a line of
  text instead.
- `Capability::DecliningDuels` and `DuelCommand::Decline` are its
  `/decline`: during a duel it tells `DecliningWhileDueling` and sends
  nothing; with a challenge waiting it sends 0xd040 with reason 0, forgets
  the challenge, closes the question and tells `Declining`; otherwise it
  tells `NothingToDecline`. Titanium refuses it.
- A kill of the opponent during the duel sends 0x5e41 (the program's
  0x415e), 4 bytes {opponent, player}. Neither server names that opcode, so
  both drop it.
- The opponent leaving the zone, and the player's own death, change
  nothing; zoning and logging out forget the duel.

The `DuelOffer` question works as on Titanium: a yes sends what `/duel`
sends, and a no stays local.
