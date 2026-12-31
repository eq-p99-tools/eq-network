# Items, coin and tradeskills

[API contract](../../API-CONTRACT.md)

- [Ordered host inventory projections](#ordered-host-inventory-projections)
- [Inventory planning policy and arrival weight bounds](#inventory-planning-policy-and-arrival-weight-bounds)
- [Equipment contribution uncertainty](#equipment-contribution-uncertainty)
- [Unreadable items and spawns](#unreadable-items-and-spawns)
- [Augments](#augments)
- [EQMac inventory decoding policy](#eqmac-inventory-decoding-policy)
- [Retained base held models](#retained-base-held-models)
- [What the player wears](#what-the-player-wears)
- [EQMac wear updates](#eqmac-wear-updates)
- [Ordinary cursor drops](#ordinary-cursor-drops)
- [Local loot request disposition](#local-loot-request-disposition)
- [Quarm loot receipt and delivery](#quarm-loot-receipt-and-delivery)
- [Meal command availability](#meal-command-availability)
- [P99 readable items](#p99-readable-items)
- [EQMac note and book reading](#eqmac-note-and-book-reading)
- [Carried combines and world containers](#carried-combines-and-world-containers)
- [Station custody](#station-custody)
- [Bandolier sets and the potion belt](#bandolier-sets-and-the-potion-belt)
- [Bazaar search](#bazaar-search)
- [Browsing a trader](#browsing-a-trader)
- [Guild bank](#guild-bank)

## Ordered host inventory projections

`InventoryMove::sequence` optionally names a monotonically increasing local
request and its preceding queued move. Snapshot-based callers set it to `None`.
Projected callers advance the same `Inventory` planner locally after enqueue,
retain exact revision checks, and submit commands in order. A failed predecessor
cannot authorize a descendant whose revision happens to match a later update.
These identities are admission-local host metadata and add no wire fields.

`inventory::InventoryAnswer::Action` now carries the echoed sequence and an optional
post-send prediction. Apply that prediction once on successful local submission;
the worker no longer emits it as a separate `WorldEvent::Inventory` event.
Refusals have no prediction. Neither a local result nor the ordering identity
confirms server acceptance. Downstream request literals and event matches must
be migrated; this is a breaking development API change for the next minor
pre-1.0 release. Authoritative inventory updates remain ordinary inventory
events, with existing uncertainty, correction and snapshot rules unchanged.

## Inventory planning policy and arrival weight bounds

`inventory_moves` in the [server's rules](../../API-CONTRACT.md#server-rules) is an
`Option<MoveRules>`, and the session plans moves by the same value. Hosts must
use it for queued placement projections, rather than
assuming `EqEmu` rules from the installed generation. None means there is no
inventory movement policy; it is not permission to choose a fallback.

`Inventory::carried_weight_tenths` can retain a conservative upper bound after
a distinct plain cursor arrival follows a recorded weight-neutral history. An
originally occupied cursor additionally needs a plain whole-item relocation trace.
`carried_weight_is_conservative()` identifies that property state and does not
grant readiness. A server prefix where the arrival remains queued weighs less.
`can_rebase_cursor_arrival(update)` exposes the same read-only classification
to the session's resync check; callers still apply the actual update through
Inventory and retain all other correction guards. It is not move permission.
The old item's endpoint remains speculative: Cursor leaves its placement
origins intact; Set covers only its observed slot. Neither resolves other
prediction journals or equipment contribution history.

Every recorded prediction must preserve item weight and the coin-purse
coefficient in both dialects before this bound can be used. Affecting intermediate
histories remain unavailable even after equal endpoints; a full Snapshot or an
existing policy-driven Settled establishes a new baseline. Repeated IDs,
non-plain arrivals and ambiguous occupied-cursor traces cannot start this rebase. Later
unsupported changes to rebased slots invalidate the bound. No new silence
timer, packet meaning or per-move acknowledgement is introduced.

## Equipment contribution uncertainty

`Inventory::equipment_stats_uncertain()` tracks stat-bearing equipment histories
whose decoded direct bonuses or worn effects might change. Only readable rules,
explicitly zero direct bonuses and no worn effect establish neutrality. Affecting
or missing metadata stays uncertain through all intermediate local moves, even
when final placement equals its origin. Partial slot records carry no operation
revision and cannot retire this history, even when matching current placement.
A full `Snapshot` or existing policy-driven `Settled` starts a new contribution
baseline; this adds no EQMac settlement timer. Existing origins and ordered
predictions keep their slot-coverage behavior independently. The gap for affecting
or unreadable equipment remains conservative until such a baseline. The accessor
never establishes carried weight, receipt or server acceptance. It must be used
with a received, non-stale model whose complete history was recorded from its
baseline; cloning preserves that history, endpoint reconstruction does not.

## Unreadable items and spawns

An item that does not read keeps its slot and costs no other item. It is an
ordinary entry of `Inventory::items()` whose `ItemPlacement::unreadable` says
why (`InventoryItem::is_unreadable()`), with the id, name, icon and weight the
record still gave. **Such a slot is taken, never empty.** The item can do
nothing: `Inventory::usable(slot)` is the one place that refuses it, with
words for the player, for moves to and from it, item casts, sales, trades,
combines and destroying it. The rest of the inventory stays current. The
session tells of the packet's unreadable items in one `Part::Item` gap.

- A host that acts on an item asks `usable`; one that asks whether a slot is
  taken asks `items`.
- What an unreadable bag holds stays in its slots and weighs in full, and
  nothing moves in or out of it.
- `carried_weight_tenths` is `Err(WeightUnavailable::Inventory)` while it
  counts an item whose weight did not read.
- `equipment_stats_uncertain()` is true while one is worn.
  `equipment_history_uncertain()` is its part for unsettled moves alone.
- `InventoryUpdate::Unknown(slot)`: the server used up part of what one slot
  holds and how much did not read, or used what the model does not have
  there. The slot becomes unreadable. The next `Set`, `Remove` or `Snapshot`
  for a slot replaces an unreadable item. A `Consume`, `Used` or `Deduct` does
  not: how much is left of it is not known.
- A bag that holds an unreadable item can still be moved between the player's
  own slots. It cannot be traded, neither to a player nor to an NPC.

The whole inventory is still untrusted (`Invalidated`, or a `Part::Inventory`
gap) when what did not read cannot be tied to one slot: a packet that is cut
short or too large, an item that names no slot, two items in one slot, a move
or delete that names two slots, or an odd change to the cursor, behind
which more items may wait. Loot, merchant and trade views refuse an unreadable
item as before.

A spawn record that does not read is left out, and the packet's other spawns
arrive. `world::titanium_spawns` and `quarm::spawns` return a `SpawnBatch`
with both, and the session tells of the skipped records in one `Part::World`
gap. A batch whose length is wrong is still refused whole.

## Augments

Titanium serializes a common item's augment sockets as the item's children
(`EQEmu`'s `GetAugment` is `GetItem` on a common item; 5 sockets), on a
worn or carried item and two deep on an item in a bag. The reader keeps
each socket's augment id in `InventoryItem::augments` and places no
augment in the inventory (6.570). A child of a common record is read as an
augment even where the record claims room (ours, 6.570 G1: only a bag has
contents in `EQEmu`). An augment past socket 4, an augment with children,
or a child of any other non-bag class makes that item unreadable. An augmented
record carries no link hash. **What augments add is not summed yet, so
anything derived from an augmented item reads as unknown, never as less**:
`Inventory::carried_weight_tenths` is `Err(WeightUnavailable::Augments)`
while any counted item is augmented (the Titanium program adds augments'
weight), and `equipment_stats_uncertain()` is true while any worn item is.
`EQMac` has no augments.

## EQMac inventory decoding policy

`inventory::ItemRules` selects the server's interpretation of the shared EQMac
item layout. `Takp` derives stackability from item type and maximum charges;
`Quarm` uses the flag at byte 276 and retains the same stack-capacity rule.
`inventory::decode_eqmac_with(opcode, body, rules)` and
`message::eqmac_with(opcode, body, rules)` accept that policy explicitly. The
session obtains it from its server type and uses one EQMac generation wire.

These APIs are additive. `inventory::decode_eqmac` and `message::eqmac` keep
TAKP semantics; `inventory::decode_quarm` and `message::quarm` keep Quarm
semantics. Both policies retain raw stack and GM observations in
`inventory::EqMacItemRules`, including unknown values. Decoding policy does
not enable inventory capabilities, grant a move, or change pacing, prediction
or reconciliation. Existing move rules remain responsible for validation.

## Retained base held models

`ItemDetails.base_held_model` keeps the checked optional base held model from
a Titanium item definition. A later item packet for the same slot with an
empty model field replaces it with `None`; the received wear appearance stays
separate and takes precedence in hosts.

## What the player wears

A Titanium server names a texture slot to others only when an item lands in
it: never one an item left, nor a change in the hands (`EQEmu`'s
`Client::SwapItem` and `SlotConvert2`). The Titanium client works out what a
worn slot shows from the item, redraws its own character and tells the zone.
Where `Capability::TellingGear` is offered, on both Titanium server types, the
session does the same:

- Any change of what a worn slot shows reaches the host as
  `WorldEvent::WearChange` for the player's own spawn, whatever changed it: a
  move, its refusal, a destroyed item, a bandolier set. A host that applies
  wear changes to the player needs no estimate of its own. What the server
  says of a slot stands until that slot's item changes again.
- `inventory::Inventory::titanium_worn` is what one worn slot shows: a held
  item's model, armor's material with its color or the profile's dye, and the
  model of a helm that has one of its own (240 and up). Both wrists show on
  one texture slot, where the last change stands.
- The zone hears of the hands always, of both when either changes, of the head while the helm shows, and
  of the other armor only after `SettingCommand::TellArmor { on: true }`.
  Under an illusion that draws no armor (`appearance::draws_armor`) it hears
  of the hands alone.

The Titanium client tells of armor below the neck where its character draws
with one of the newer models (Luclin's), and never with a classic one, so a
host that matches it sends `TellArmor` with that fact after each admission.
Without it, other players keep seeing armor that came off until they meet the
player anew.

`SettingCommand::ShowHelm` tells of the head too, in the client's order: bare
before the option goes off, and the helm after it comes on.

With a change in the hands the session first tells how the player stands, as
the program does (program read of 0x48083a; recordings of it on P99). An
original client nearby picks the player's clips by it: empty hands, one weapon
or two. `inventory::Inventory::titanium_stance` works it out:

- An instrument in either hand (item types 23 to 26), a weapon in the main hand
  and one in the other are states 16, 64 and 128 of the player's state word. A
  weapon is an item that does damage, by itself or by an augment, and is not of
  type 27, 28, 43 or 44. Each state that changed goes out in that order, as
  `OP_PlayerStateAdd` (0x63da) or `OP_PlayerStateRemove` (0x381d).
- The main hand's weapon has a number of its own for its clips, -1 without a
  weapon there. Where it changed it follows in 0x6c5e, 12 bytes {own spawn, 0,
  number}.

The session tells the same once on the way into a zone where a hand holds
something, as the server starts every zone with the word clear (0 in 18
recorded entries). It follows the entry's last message, 0x0c11, where the
program sends it just before. No event goes to the host for it.

The program also tells the zone of the player's face and of what its slots show
at every zone-in. The session does not: the server has both already. Another
player's face in such a message (slot 9) reaches the host as
`AppearanceChange::Face`.

## EQMac wear updates

`appearance::EQMAC_WEAR_CHANGE_OPCODE` and `eqmac_wear_change` decode the
12-byte `EQMac` record into the existing `WearChange`/`WorldEvent::WearChange`.
The shared EQMac message path delivers it for TAKP and Quarm. The player's
record and named spawns apply the received slot's material/model and tint;
zero selects bare armor or an empty held slot. Hosts consuming the typed event need
no new event variant. A visible equipment update does not acknowledge an
inventory move or create an inventory item.

The slot is byte 2, the 16-bit material/model is at 4, and the tint is at 8;
alignment bytes are ignored. Length must be exactly 12, the spawn ID nonzero,
and the texture slot 0 through 8. Titanium retains its separate 9-byte codec
and slot validation. See TAKP's
[`WearChange_Struct`](https://github.com/EQMacEmu/Server/blob/e517d0bdbca302d94ff6979cd6c6028ddf2b9a4f/common/eq_packet_structs.h)
and [`Mob::GetEquipmentMaterial`/`SendWearChange`](https://github.com/EQMacEmu/Server/blob/e517d0bdbca302d94ff6979cd6c6028ddf2b9a4f/zone/mob.cpp).

## Ordinary cursor drops

`Capability::GroundDropping` offers `InventoryCommand::Drop` on Project 1999
and Titanium EQEmu. The session uses provider policy because
it has no negotiated drop flag. Check the admission's capability before
offering the control. Mac providers do not offer it.

After explicit user consent, pass the own spawn, inventory revision and
exact received cursor item in `InventoryDrop` under the current admission's
stamp. Submission requires current
carried item and coin evidence sufficient to bound the load.
`Inventory::plan_ground_drop` requires a positively identified droppable
instance on the visible cursor. Other items waiting behind it do not
prevent a drop. Titanium checks the visible group (`eqgame.exe` 0x4a93aa)
and advances the next waiting group when the cursor clears (0x499650).
Each drop needs a new selection at the current revision. A waiting no-drop
item remains protected when it reaches the front. The next item appearing
does not confirm server acceptance. P99 behavior with queued items still
needs an attended check.

A container goes empty or full, as in the
original program (`eqgame.exe` 0x4b1ee3), and everything in it, past its size
too, must be positively droppable: EQEmu
[deletes a container](https://github.com/EQEmu/EQEmu/blob/4aceae18b94ffaafc08e2b17bc41cd72c77f795d/zone/inventory.cpp#L684-L717)
with its contents when one of them, or an augment in one, is no-drop. `Inventory::cursor_no_drop`
says which of the two is known to be no-drop or attuned, for the program's own
refusal: string 12921 for the item, 12922 for its contents. An attuneable item
(`ItemPlacement::attuneable`) counts as attuned once it was put on: EQEmu
[attunes it then](https://github.com/EQEmu/EQEmu/blob/4aceae18b94ffaafc08e2b17bc41cd72c77f795d/zone/inventory.cpp#L2079-L2092)
without a word, and only the item's next record shows it. After a move or a destroy
settles, the owner must still know the cursor instance; an item that reaches the
cursor after a destroy is known like any other. A missing serial, an unknown drop flag or an
unsettled move prevents submission.
[EQEmu move and persistence](https://github.com/EQEmu/EQEmu/blob/4aceae18b94ffaafc08e2b17bc41cd72c77f795d/zone/inventory.cpp#L2210-L2230)

Titanium sends an empty `OP_GroundSpawn`. The server chooses the cursor item
and position. Apply `InventoryUpdate::GroundDropProjected` once at the
matching admission and revision. It removes the submitted instance and what
it holds locally, and retains their possible mass as it was carried until the
server says the item lies on the ground: the session matches the first loose
item of its model that appears where the player stood, and applies
`InventoryUpdate::GroundDropLanded`. Of several drops it could be, it takes the
nearest. An item without a readable model keeps
its mass until a fresh snapshot. A different verified item can be dropped
through the same checks. A transport failure can leave delivery uncertain.
`GroundDropUncertain` retains the removal and withdraws inventory readiness.
Never retry automatically. A bare slot mutation can refer to another item
after a silent drop. An ambiguous update makes inventory stale until fresh
evidence arrives.

Both drop submission and bound calculations require known purse and cursor
coin balances. The worker receives the cursor balance with the bank balance
and forwards them in `CoinsElsewhere`. Bank coins add no carried
weight. On a complete, otherwise unambiguous inventory,
`Inventory::carried_weight_tenths` takes the heaviest of the displayed and
queued cursor groups, plus the ordinary non-cursor load. It counts one
possible cursor group. The worker validates fresh speed inputs against that
bound before granting active movement. A conflicting cursor update or
invalidation withdraws active movement until received recovery. Supported
passive descent and ordinary completed-fall reporting continue during the hold.
For a landing, `Inventory::ground_drop_weight_tenths` also preserves the
bound through slot-only reductions and complete cursor-only replacements,
including a temporary resync token. It retains the heaviest candidate seen.
An unreadable inventory update or a carried-slot change that can increase
weight invalidates this proof. A host with unknown load can report only a
landing cost established independently of load. A landing whose cost
depends on an unknown load during the hold is not reported. This limitation applies on both providers.
Attended checks on Project 1999 should verify serialized cursor identity,
inventory updates and retained weight independently of the ground spawn.
[EQEmu cursor buffer](https://github.com/EQEmu/EQEmu/blob/4aceae18b94ffaafc08e2b17bc41cd72c77f795d/zone/inventory.cpp#L916-L957)
[EQEmu weight calculation](https://github.com/EQEmu/EQEmu/blob/4aceae18b94ffaafc08e2b17bc41cd72c77f795d/zone/client_mods.cpp#L720-L784)

Process received ground spawns and removals through the existing object
owner. The spawn carries no cursor instance correlation, and pickup delivery
still comes from received inventory. Downstream exhaustive command, capability
and inventory-update matches and `ItemPlacement` literals need migration.

## Local loot request disposition

`loot::LootAnswer::Request` adds an exhaustive event variant. Its `LootRequest`
describes the original open, item or close action, retaining corpse ID and every
item-request parameter; `session_id` is the requested admission, even for a stale
command. `created` echoes the original open/item creation `Instant` for local host
correlation. Close has no creation time in its existing command. The process-local
`created` field is omitted from serialized event logs; it is not a wire timestamp
or a new transaction identifier.

`LootRequestStatus::Refused` means nothing was sent. Shared admission/freshness/
policy checks, corpse/list/cursor guards and generation encoding all use this
single result path. The existing diagnostic is retained once for logging; hosts
should handle the typed result once rather than also presenting the diagnostic.
`Sent` follows successful transport submission only and proves no server
acceptance, inventory delivery or coin change. Transport failure remains an error,
without fabricating either disposition.

Hosts should match the admission, original action and available creation time
before clearing a pending request, and keep stale results from changing a newer
request. Local refusal must not retire an item-view row, fabricate a closed
corpse or trigger an automatic retry. Server `LootUpdate::Opened` denials,
`Taken { accepted: false }`, EQMac receipt echoes and completion remain on their
existing server-update path; an unqualified completion does not identify a cause.
Ordinary inventory/coin events remain the only holdings authority. No packet,
capability, inventory owner or automatic EQMac loot-all behavior changes here.

## Quarm loot receipt and delivery

`LootUpdate::Acknowledged { place }` is a new exhaustive-enum variant and
requires downstream match updates in the next minor pre-1.0 release. EQMac
servers echo item requests before checking whether they can deliver them.
Consumers must not treat this event as `Taken { accepted: true }`: ordinary
`InventoryUpdate` events establish received items, including late deliveries
after the loot window closes. No destination or successful transfer is
predicted by the loot feature. The existing inventory feature owns items and
coin grants. See `docs/eqmac-looting.md` for evidence and remaining live checks.

The loot controller correlates a visible corpse request, successful grant and
completed listing in one admission. It refuses stale-session commands, places
outside that listing and repeat requests for a place already submitted. Close
waits for the server's completion; death, zoning, corpse removal and reconnect
discard access state. No timeout or receipt echo fabricates item delivery.

## Reviewing an exchange before acceptance

`TradeCommand::OfferObserved` checks the exact visible partner, settled
inventory revision and cursor item or coins before it asks to trade.
The opening answer is asynchronous. Recheck what the cursor holds
before moving anything into the open window.

In an open window, send `TradeCommand::Review` for the named partner.
This local request sends no packet. Show the full `TradeAnswer::Reviewed`
to the player, including both sides, charges, quantities and coins in
each denomination. Unsupported items, including containers, unreadable
and augmented items, preclude a review. After explicit confirmation of
those terms, submit the same partner and review ID in
`TradeCommand::AcceptReviewed`. It expires after 15 seconds and can
authorize at most one click. A new review replaces the previous one.
Changing either side, the inventory, the partner or the admission
invalidates the review.

`TradeAnswer::ReviewRefused` leaves the current window alone. Neither
a review nor an acceptance establishes a transfer. A later server
update can race an acceptance on the wire. Await ordinary exchange
and inventory messages and never retry an uncertain acceptance.

## Rechecking a manual meal or merchant selection at submission

Use `FoodCommand::ConsumeObserved` to bind a manual meal to a positive
item ID, a top-level pack slot and the worker revision. This refuses
unsettled moves, a nonempty item cursor and items with a click effect.
It still uses ordinary meal validation and manual submission feedback.

`MerchantCommand::Observed` requires the current player and merchant,
a settled inventory at the named worker revision, the current purse in
copper and the exact bits of the window rate. The command accepts only
prices quoted with the rate. A purchase also names the listed item and
unit price. A sale names a carried item and its base price. Check that a
sale offer is available before asking for confirmation. A base price
is not a payout. The merchant chooses the actual price. The command
does not set a wire price limit. Reobserve after any change or refusal.
Use the ordinary trade, inventory and coin updates for evidence of a
transfer. Neither a timeout nor a local submission authorizes a retry.

## Meal command availability

`Capability::Meals` is separate from `Inventory`: it gates `FoodCommand::Consume`,
`FoodCommand::ConsumeObserved` and `FoodCommand::AutoEat`. The inventory feature offers it exactly when its existing
`Allowances::meals` is enabled. Hosts retain the local automatic-food preference
but post it only for an admission offering meals. Protocol and server-specific
allowance policies remain with the existing inventory owner.

A manual request that passes validation and sends successfully produces
`FoodAnswer::ManualSubmitted { meal, name }` for the current admission.
The name comes from the item before deduction. Treat this as local feedback
only. The usual inventory update owns the deduction. Automatic meals do
not produce this notice. Exhaustive matches on `FoodAnswer` need the new arm.

## P99 readable items

`ItemCommand::Read { revision, slot }` now binds the
intent to the worker inventory revision and enqueue time. `Book::from_item`
preserves numeric kind values rather than coercing nonzero flags into a book.
Actual Titanium item decoding retains unsupported read metadata for refusal or
rejects malformed numeric fields. Titanium text decoding requires a supported
note/book kind and terminating NUL. Submission does not supply `BookText`;
supported server text opens the result. See `docs/p99-reading.md`.

## EQMac note and book reading

TAKP and Quarm now offer `Capability::Reading`. Existing `ReadItem`,
`books::ReadAnswer::Refused` and `BookText` events are reused. New game codecs are
`books::eqmac_request`, `books::eqmac_text` and `EQMAC_READ_OPCODE`.
EQMac item decoding takes the raw kind byte from BookType at offset 228 rather
than deriving it from Book at 230; unknown kind bytes remain numeric.
Only received text populates reading state. Encoding refusal remains a
local `books::ReadAnswer::Refused`; transport errors remain errors, and submission does
not produce a fabricated read-success event or change holdings.

## Carried combines and world containers

`Capability::Tradeskills` offers carried manual combines, and
`Capability::WorldContainers` the ones in world containers such as forges; `ContainerCommand::Open`, `ContainerCommand::Close` and
`ContainerCommand::Combine` on `WORLD_CONTAINER`
require `WorldContainers`. `tradeskills::combine_capability` supplies the
same distinction to frontends. EQEmu offers both; P99 offers carried combines
and the guarded ordinary forge (`WorldContainers` scoped to one-unit placements
into empty forge slots and whole withdrawals to an empty cursor). TAKP and
Quarm offer both from 6.598. Station controls ask for `WorldContainers`.

`titanium_combine` retains its signature but writes the native full 32-bit
slot, replacing the old invented high-word sentinel, and rejects nonpack,
nonworld slots. Additive
`tradeskills::{check_carried, CarriedRefusal}` exposes the source-backed local
metadata/identity prerequisites without changing any inventory.
`CombineUpdate::Answered` means a received local transaction reset, not a
successful craft or item-move acknowledgment. Components, returned tools and
products require separate authoritative inventory updates. A combine whose
reset never comes frees the items after 10 seconds without an `Answered`: the
`RequestWait` for `WaitedRequest::Combine` tells of it. See
[the source contract and limits](../p99-manual-combines.md).

## Station custody

`InventoryUpdate::WorldDetached` retires the displaced station's local
inventory. A matching `ObjectUpdate::Closed` retires an open view.
Carried slots remain provisional until covered by received inventory.
A pack receipt for the same serialized whole item can resolve a single
direct cursor-to-station route, separately from the station clear.

## Bandolier sets and the potion belt

Every Titanium server's profile, P99's included, carries the player's four
bandolier sets and four potion belt slots (`EQEmu`'s
`PlayerProfile_Struct`: `bandoliers` at byte 6164, 320 bytes each;
`potionbelt` at 12564, 72 bytes a slot). At each admission the session
reads them into `WorldEvent::Bandoliers` and `WorldEvent::PotionBelt`
(6.559). A set is its name and its primary, secondary, range and ammo
items; an item is its id, icon and name. An item numbered 0 is `None`
whatever its name (`EQEmu`'s remove leaves the name), and a set with
neither a name nor an item is `None`. A name with no end within its field
gives one unreadable gap and withdraws only these two events; the rest of
the profile still reads, and the session tells the new
`WorldEvent::BandoliersUnknown` instead of the two. Both are told at the
admission, after `Entered`. P99's era has no bandolier and its bytes
there are unverified, so a host shows them only with the windows that come
later. `EQMac` has neither, and RoF2's 20 sets and 5 slots are owed.

Saving and clearing a set (`BandolierCommand::Save`, `Clear`,
under `Capability::Bandoliers`) is offered on stock `EQEmu`'s Titanium
servers alone; P99 never offers it. Setting and clearing a belt slot
(`SetPotion`, `ClearPotion`, under `Capability::PotionBelt`) is
built and tested from stock `EQEmu`'s source (6.564), and no server type
offers it until its local live rows pass. Sets and
slots are numbered 0 to 3. Titanium sends `OP_Bandolier` (0x6f0c, 40
bytes) and `OP_PotionBelt` (0x0719, 12 bytes). A save stores the name (1
to 31 printable ASCII bytes) and the id, icon and name of what is worn in
the primary, secondary, range and ammo slots; a belt slot takes an item
the player wears or carries in a pack or a bag in one (never the cursor or
a bank) that is a potion (item type 21) or carries the item's potion-belt
flag (`ItemPlacement::potion_belt`). The server answers none of them, so
after each send the session tells the whole new `WorldEvent::Bandoliers`
or `WorldEvent::PotionBelt`. **That event is the session's own mirror of
what it sent; the next admission's profile is the server's word.** A
refusal is `bandolier::BandolierAnswer::Refused` in the session's words, with
the program's string where it has one, and nothing sent: sets unknown, a set,
slot or name out of bounds, a save while the inventory is not settled (below),
a clear of a set or slot already empty, and a belt item not carried or not for
the belt. Using the belt is described below.

Swapping to a set (`BandolierCommand::Swap`, under its own
`Capability::BandolierSwap`) is offered on stock `EQEmu`'s Titanium servers
alone (6.566). It sends `OP_Bandolier`
action 2. Stock `EQEmu` then moves up to eight items (`SetBandolier`,
`MoveItemToInventory`) and sends no item update, so the session works out
every move (`bandolier::swap`) and tells the host the whole result as
`WorldEvent::Inventory(InventoryUpdate::Prediction(..))`, settled by the
ordinary refusal window. A host may send a swap from a click, a key, a
social or a script, since a script may do whatever the player can. The swap
is refused, with nothing sent (`bandolier::BandolierAnswer::Refused`), when any move can't be
worked out exactly: an inventory not settled, more on the cursor than the
item shown, or an item record lacking what the moves read. It is refused too
for an empty set, for the dead, and when a worn item finds no room, the
cursor being the last place it may go. For that last one the program refuses
as well, with its string 9342 (`EQEmu` would queue the item behind the
cursor's). Like the program (0x4bf5ba), it does not mind a cast, a stun, a
trade or a merchant's window; it waits only for a request that is pending.
`EQEmu`'s `HasItem` also matches an augment socketed in an
item, so a set naming an id in any worn or carried item's
`InventoryItem::augments` is refused, and so is a pack item that is not a
bag but has room or contents (6.570 G3).

A save and a swap need the inventory **settled** (`Inventory::moves_settled`):
received, current, with every move past the refusal window, and with no
station, trade, drop or bandage leaving open what a slot holds. They do not
need `Inventory::custody_known`, because `EQEmu` confirms no move: the slots of
the player's own moves would keep projected custody until the next zone. A
record that contradicts a move from the cursor leaves the cursor open
(`Inventory::projected_cursor_known`) only inside that move's refusal window,
and until the window ends or the server names the cursor's item. A later one is
what became of the slot since, such as the last arrow shot. Another swap may
follow a swap at once, as long as nothing else has changed the inventory since.
A save waits out the refusal window: the server saves what is really worn and
says nothing of it, so a set saved after a refused swap would differ from the
session's.

A server that sets `Character:BandolierSwapDelay` makes none of a swap's moves
inside that delay, and sends every item the player holds again, though not
which slots are empty. When a record inside the refusal window shows a changed
slot holding what it held before the swap, and not what the last swap to change
it put there, the session puts all the swap's slots back, and those of every
swap sent after it, and tells the host as another `Prediction`. One case stays
open until the next zone or the next record of the slots: a swap is refused
just before the delay ends, and one sent before that answer came is made just
after it. The session then shows neither.

Using a belt slot (`InventoryCommand::UseBelt(BeltUse)`, under its own
`Capability::UsingPotionBelt`) is built and tested from source (6.568) and
offered by no server type until its local live rows pass; P99 never. The
host names only the belt slot (0 to 3); the item is the one the session's
belt holds there, so a host can't use an item the belt does not name. The
session casts it from the first slot holding that item, worn 0 to 21 and
then packs 22 to 29 (inferred until read R49-45 c), by Titanium's
`OP_CastSpell` on casting slot 11 (`EQEmu`'s `CastingSlot::PotionBelt`).
**Stock `EQEmu` casts the item at whatever slot that names, the bank and the
cursor included; the session never names a bank, the cursor or a bag**,
since an item click is never sent from a bag either. Past the choice of
slot it is the whole item-use path of `InventoryCommand::Use`: the same
holds (`Casting`, `Inventory`), the same checks of charges, click effect,
level, song class and target, and the same answers
(`inventory::InventoryAnswer::ItemUse`, then the cast's own events). A refresh on
slot 11 answers the cast; one on the item slot (10) does not. It is refused
in the session's words, with nothing sent, when the belt is unknown or not
yet read, the belt slot is out of bounds or empty, the inventory is not
known or is stale, the item is not worn or in a pack, or the first slot
holding it has custody unknown (as after an `EQEmu` move until the server
sends it again). Hosts and scripts get no wider rule than for `InventoryCommand::Use`.

## Bazaar search

Stock `EQEmu` on Titanium has a Bazaar, and TAKP and Quarm have the
Mac-era one (below); P99's era has none, and RoF2's search is unread.
`Capability::BazaarSearching` is built and tested from each server's
source. All three offer it from source, not live yet (6.550a and 6.580a
stay open, and the first use on each is attended). No buy, browse or trader mode is
sent: a later buy must send the listed price exactly, since stock `EQEmu`
charges the price the client sends.

`BazaarCommand::Search { criteria }` sends `OP_BazaarSearch` (0x1ee9)
action 7 as `BazaarSearch_Struct`, 108 bytes. Each `BazaarCriteria` field
left `None` is sent as the value the server takes as open: all ones for
the class, race, stat, slot and item type, 0 for a price, 1 and 100 for the
levels (what the official client sends for an open criterion is owed to
read R49-42a). The trader is a spawn id, 0 for all. The name is at most 63
bytes of printable ASCII; prices are whole platinum from 1 (the server
counts them in thousands of copper); levels are 1 to 100; each least must
not pass its most. `BazaarCommand::Welcome` sends action 9, padded to
20 bytes (inferred). Each is refused with `bazaar::BazaarAnswer::Refused` and
nothing is sent outside the Bazaar (zone 151; `EQEmu` searches only the
player's own zone and instance, so elsewhere it finds nothing, and where
the original lets a player search is owed to R49-42), while another is in
flight (until its answer, a zone change, a new admission or 10 s), within
2 s of the last (ours, inferred), or when the criteria are out of bounds.

The server's answers come as `WorldEvent::Bazaar`: `Results` with each
`BazaarListing` (the trader's spawn, item id, serial number, name and the
count the server adds as `"Name(count)"`, `None` where the field cut it
off, the price in copper and the searched stat), then `SearchDone`, which
alone answers a search that found nothing; and `Welcome { traders, items }`.
The host names traders from its own spawn list. Results that are not whole
96-byte rows, more than 1000 rows, a row of another action or of a spawn past
16 bits, and an action no server is known to send are gaps; an answer
nobody asked for is withheld and a gap too. The bazaar's and traders'
gaps keep no sample, only opcode and length. The parcel delivery costs
`EQEmu` sends after results (action 29) are read and dropped: only RoF and
later have parcels.

### On TAKP and Quarm

TAKP's and Quarm's servers share `Client::Handle_OP_BazaarSearch` and
`Client::SendBazaarResults` (EQMacEmu `zone/client_packet.cpp`,
`zone/trading.cpp`), and the same commands send their records on
`OP_BazaarSearch` (0x1142). The search is `BazaarSearch_Struct`, 88 bytes:
action 7, then the trader, class, race, stat, slot and item type as 16-bit
fields, the name, and the least and most price in whole platinum (0 for
no bound). The server reads class, race and slot as bit positions in the
item's masks, counted from 1 for the class and race (the race is its
mask bit, Human 1 to Iksar 13) and from 0 for the slot, all ones as any, the stat as 0 to 20, and the
item type with its own special values (0, 31, 46 to 49). Its record has no
level bound, so a search with either level is refused, as is a criterion
past 16 bits or equal to all ones. The welcome request is action 9 in 20
bytes. The handler drops any other size. Neither server refuses a search
from outside the Bazaar: the handler builds a "Bazaar Search hack" note
when the zone is not 151 (`Zones::BAZAAR`) and answers all the same. The
session sends one only in zone 151, our own stricter rule, taken because
the servers flag it; the same one in flight, 10 s wait and 2 s floor hold.

Each result comes in a packet of its own, a 76-byte row, and the end after
the last (20 bytes, action 12). So the host hears one `Results` with one
`BazaarListing` per row, then `SearchDone`. A Mac row's listing has
`serial` and `stat` `None`, since the row carries neither; `trader` is
`None` where the server sends 0, a trader not in the zone; `listings` is
how many listings the server grouped in the row; the name's `" (N)"`
gives `count`, as on Titanium. **The item id is as the server sent it:
`SendBazaarResults` stores it through a 16-bit signed field, so an id past
32767 arrives wrapped and can't be trusted as an id** (nor the count, which
the server picks by that id's stacking). Rows past 1000 in one search are
withheld and a gap. When a search reaches `Bazaar:MaxSearchResults`, the
server's yellow line comes as ordinary chat.

## Browsing a trader

`Capability::BazaarBrowsing` is built and tested from stock `EQEmu`'s
source and offered by no server type until its local live row passes
(6.558a). Nothing is bought.

`BazaarCommand::Browse { trader }` sends `OP_TraderShop` (0x35e8) as
Titanium's `TraderClick_Struct` `{trader, 0, 0, 0}`, 16 bytes. It is
refused with `bazaar::BazaarAnswer::Refused`, nothing sent, outside the Bazaar;
for a spawn that is not a player the session saw turn their trader sign on
(`OP_BecomeTrader`) or a search answer named as a trader since the zone-in,
and has not seen leave; beyond the generation's merchant reach, or 20 in
3-D where that is unread (inferred, R49-42 d; `EQEmu` checks no distance);
while a browse or a merchant's window is open, or a merchant's opening
waits for its answer; while another click waits (10 s); and within 1 s of
the last click (ours, inferred). A merchant may
not open while a browse is open or a click waits. `EQEmu` does not check
that the spawn clicked is a trader, and records the player as their one
customer until the browse ends, which is why the session clicks only known
traders and ends every browse it closes.

The server's admission comes as `BazaarEvent::Admitted { trader, approved }`
(a refusal's line is chat). After an approval, the trader's items come as
`BazaarEvent::Listed(TraderListing)`: the trader, the item's serial number
(the seventh field of the merchant item header), the price in copper, the
count and the item. A listing of a serial already listed replaces it (a
price cut or a re-list). `BazaarEvent::Delisted { trader, serial }` takes
one out (`OP_TraderDelItem`, or a price of 0). Outside a browse these
packets stay the merchant's, unchanged. `BazaarCommand::EndBrowse` sends
`OP_Trader` (0x524e) action 4 as `Trader_ShowItems_Struct`, 20 bytes, which
the server does not answer, and `BazaarEvent::BrowseEnded { trader }`
follows at once. A zone offer, answer or handoff also ends an open browse
with our end, sent while this zone's connection still carries it, since a
refused zone change keeps the player as the trader's customer; a click in
flight then stops waiting. A browse ends without our end when the server's
`OP_ShopEnd` says the trader left trader mode (our end would free the
trader's next customer), when their sign goes off or they despawn, and at a
new admission (the server forgets the customer with the zone, inferred). A
list past 80 items or an item that cannot be read is a gap and ends the
browse with our end, so no half list is kept. An admission no click asked
for is withheld and a gap; an approval that comes after its click stopped
waiting is ended at once. After either approval, the run of merchant item
packets that follows is that trader's list: it is withheld, and told once
as a gap.

Other players' signs come as `BazaarEvent::TraderSign { spawn, on }`; their
name is not read. Titanium's spawn records carry no trader flag, so a
trader who began before the player zoned in is known only from a search
answer until their sign changes (inferred; how the program knows them is
owed to R49-42 d). The trader rows' gaps keep no sample.

## Guild bank

Stock `EQEmu` keeps a guild bank only in the guild hall (zone 345), and
never sends a Titanium client the bank's list: `SendGuildBank` sends a
client before RoF the slots of its inventory type sizes, which are 0 for
Titanium. What the server does send, to every guild member in the zone, is
one slot at a time as an item arrives, leaves or changes there
(`SendGuildBankItemUpdate`). The session reads `OP_GuildBank` (0xb4ab) into
`WorldEvent::GuildBank` (6.563):

- `Shown(GuildBankEntry)`: a slot of the deposit or main area holds this
  item now, replacing what it held. `quantity` is the stack's count, or 1
  for an item with charges (the server sends 1). `usable_for_actor` is the
  server's `is_useable`, worked out for the player whose action caused the
  update, so for anyone else it is not this player's answer; nothing should
  act on it for this player.
- `Removed { area, slot, item_id }`: that slot is empty now.
- `DepositAnswered { taken }` and `Acknowledged`: the server's answers to a
  deposit and to the other requests. Neither names the request it answers.
  The session sends no guild bank request yet and acts on neither; in
  particular a taken deposit moves no cursor item until the deposit slice.
- `Cleared { deposit_slots, main_slots }`: read as its layout says; nothing
  on stock `EQEmu` sends it.
- `Banker(bool)`: the player's own banker flag from the profile's
  `guildbanker` word (byte 13056), which `EQEmu` sets only in the guild
  hall. A word other than 0 or 1 is an unreadable gap, never "banker". In
  the guild hall the flag also changes through `OP_SetGuildRank`
  (`GuildUpdate::MemberRank` with no guild); a host takes the latest of the
  two.

**The view is never complete.** A host's view of the bank is the slots it
has seen through `Shown` and `Removed` since it entered the guild hall; it
starts empty at every zone change. A slot never seen may hold anything.

`GuildBankEntry`'s `donor` and `permitted` are players' names. They are in
the event only: its `Debug` output leaves them out, and a host should not
log them either. Any other action, a known action at another length, an
area other than 0 or 1, and a `display` or `Fail` word other than 0 or 1
are unreadable gaps. P99's era has no guild bank; `EQMac` has no such
message, and RoF2's bank is another layout, owed.
