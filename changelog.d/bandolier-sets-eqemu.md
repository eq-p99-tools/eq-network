- Offer bandolier sets on stock `EQEmu`'s Titanium servers:
  `Capability::Bandoliers` (saving and clearing) and
  `Capability::BandolierSwap`. P99, Quarm and TAKP have no bandolier and
  offer neither; the potion belt stays unoffered.
  - A save or a swap no longer waits until the server next sends every slot
    the player moved an item in, which `EQEmu` never does. It waits until
    the inventory is settled, the new `Inventory::moves_settled`.
  - As in the Titanium program, neither waits for a cast, and a swap goes
    while stunned, trading or at a merchant, takes from the cursor and may
    put an item there. Two swaps may follow each other at once; a save after
    a swap waits until the server can no longer refuse the swap.
  - Breaking: `BandolierAnswer::Refused` has the program's string,
    `string_id`: 9342 where a swap finds no room.
  - A swap that the server refuses inside its `Character:BandolierSwapDelay`
    is undone, with every swap sent after it, so no item shows twice.
  - `bandolier::swap` follows the inventory as shown. A caller that has moves
    in flight asks `Inventory::moves_settled` first. The words for an
    inventory it can't follow are `bandolier::SWAP_WAITS`.
- Fix the cursor staying in doubt until the next zone. When the server
  changed or emptied a slot the player had once filled from the cursor (the
  last arrow or reagent used, more bought onto a stack), or refused a move
  from the cursor, station withdrawals and bandolier swaps were refused from
  then on. Only a record inside the move's refusal window raises that doubt
  now, and the end of the window ends it.
