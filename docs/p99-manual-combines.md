# P99 carried manual combines

P99 offers manual combines in carried tradeskill containers and ordinary
world stations. The server must open the requested placement for this
player with the expected container type. Live P99 verification is pending.

## Native request and reset

The inspected Titanium manual-combine sender at `0x4fc106` writes a full
32-bit inventory slot and sends four bytes with application opcode `0x0b40`.
Its send wrapper (`0x4912b1`) and serializer (`0x6007f0`) copy that word;
ordinary slot 23 is `17 00 00 00`, not `17 00 ff ff`. World-slot 1000
names the server-opened world container.
The codec now accepts only carried pack slots or the world-container slot.
No EQMac sender or capability is added.

The native receive dispatch at `0x45bf96` recognizes this opcode and branches
to `0x45e922`, which only decrements/clamps the local transaction counter.
It does not provide a success verdict, consume a component or grant a product.
The existing decoder recognizes the empty reset used by the inspected server
reference; a nonempty body remains unavailable instead of acquiring guessed
fields or meaning. P99's deployed response shape/order still needs controlled
verification. No captured bytes or installed assets are regression fixtures.

The independently inspected public reference,
[`Object::HandleCombine`](https://github.com/EQEmu/EQEmu/blob/master/zone/tradeskills.cpp),
emits an empty reset on refusal paths and before its ordinary consumption and
result handling. It logs the high half of the four-byte structure as a tribute
slot but does not use it to determine a normal manual combine. This supports
stock-emulator compatibility of the native zero upper word; it does not prove
the revision or implementation deployed by P99.

## Prerequisites and inventory authority

The carried owner rechecks current loaded inventory, known player, pack slot,
container capacity/type, empty cursor and cursor coins. The native research
class and cultural race restrictions use decoded identity and container metadata,
not names or a recipe whitelist. Stacked components are refused separately
from a nonstackable tool's charges. An empty container is refused. The server
still decides recipe eligibility, restrictions, consumption, skill gains and
the final verdict.

A request older than an intervening inventory/coin update is refused rather
than applied to a replacement. Another combine cannot replace a pending one.
The owner holds item actions until a received reset, for 10 seconds at most.
After that silence the items are free again and unchanged, and another combine
waits 10 seconds more, since the first may yet use its components up. This
limit is ours and unchecked on P99. No guessed completion or automatic retry
follows it. This is a local operation gate, not positive item-move acknowledgment.

Only the existing inventory owner applies authoritative consumption, returned
components or cursor products. Sending, waiting, a reset and ordinary chat
create no inventory changes. A reset can accompany a refused recipe with no
inventory update. If no reset arrives, the outcome remains unknown and is not
reported as success.

## Availability and frontend

`Tradeskills` covers carried manual combines. `WorldContainers` independently
covers opening, closing and world-slot combines. EQEmu offers its typed
stations. P99 offers ovens (15), forges (17), brew barrels (19), pottery
wheels (21) and kilns (22). A type-zero placement with an explicit station
name can be chosen for a click. A numbered type-zero item model remains
ambiguous. A current reply for the same placement, player and expected type
opens the ten world slots. Reach, cursor and inventory checks apply to both
UI and scripted requests.

Opening a P99 station requires an empty visible cursor and settled ordinary
moves. A whole loose item or stack can be placed in an empty station slot.
Click a matching stack to fill it up to capacity; the remainder stays on the
cursor. Click an unlike item to exchange it with the held item. Withdrawals
move the whole item or stack to an empty cursor. Split ingredients in carried
inventory first. An actual combine still requires one unit in each used slot.
Titanium resolves the open container in both directions at `0x51ac9f` and
`0x51af54`, fills matching stacks at `0x464d65`, and exchanges the two item
pointers at `0x51b124`. Source checks cover only ordinary ten-slot stations.
The cursor queue, cursor coins, drops, destruction, unresolved trade placement
or a contradictory item update can still prevent a move. The visible cursor
projection does not confirm server item placement. The `0x3397` kind `0x6a` append can join a queue
and cannot confirm an earlier move.

Stock EQEmu's world-slot withdrawal uses the cursor queue when the
destination is the cursor. The ordinary withdrawal disables the separate
item update. Its cursor append path sends an item record only when the
caller requests an update. [World-slot move](https://github.com/EQEmu/EQEmu/blob/4aceae18b94ffaafc08e2b17bc41cd72c77f795d/zone/inventory.cpp#L1772-L1781)
[Cursor queue](https://github.com/EQEmu/EQEmu/blob/4aceae18b94ffaafc08e2b17bc41cd72c77f795d/zone/inventory.cpp#L959-L981)

Moves into the station are provisional. The station's separate item
updates and whole or single-place clears establish its contents. The
close request names the same open instance. Inspect subsequent inventory
updates for returns. If the P99 station stream cannot be attributed after
close, another station opens 8 seconds later. EQEmu's ordered
open reply can fence an earlier station's stream after a close and clear.
Project 1999 has documented returning remaining items on close.
[Project 1999 patch notes](https://www.project1999.com/forums/showthread.php?mode=threaded&p=21513)

EQEmu can send a combine reset before the full clear, or a reset alone
when preconditions fail, including insufficient skill or a recipe the
character has yet to learn. The no-recipe notice is `TRADESKILL_NOCOMBINE`
(string 334). After another reset, unrelated inventory moves can resume
while the station and cursor wait for the clear, an explicit close or 10
seconds.
The ordinary move timer leaves affected station origins pending even if
the lease is displaced. A clear or a reset alone does not establish a
return or product. [EQEmu combine](https://github.com/EQEmu/EQEmu/blob/4aceae18b94ffaafc08e2b17bc41cd72c77f795d/zone/tradeskills.cpp)
[EQEmu string IDs](https://github.com/EQEmu/EQEmu/blob/master/zone/string_ids.h#L122)
[EQEmu close](https://github.com/EQEmu/EQEmu/blob/master/zone/object.cpp#L412-L435)

Combine waits for queued local item-move results before operating on the
worker's container state. Buttons grey while those moves or a combine wait;
script Combine clicks use the same queue prerequisite. Neither clearing a
local move queue nor a combine reset confirms server item placement.

Regression source covers the native word, metadata/identity/quantity guards,
real P99 policy and station reply matching, no retry after silence, reset versus
separate inventory updates, fresh admissions and frontend queue/offer gates.
Controlled P99 checks remain: a cheap carried success and refusal, empty/full
hands, authoritative consumption/return/product, response ordering and the
station after an unanswered operation. For a forge, a bounded Metal Bits
combine uses two individual Small Pieces of Ore and a Water Flask in three
slots. Verify the actual placement, reset, consumption, cursor product and
close or return events separately. [Metal Bits recipe](https://wiki.project1999.com/Metal_Bits)
