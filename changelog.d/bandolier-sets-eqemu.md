- Offer bandolier sets on stock `EQEmu`'s Titanium servers:
  `Capability::Bandoliers` (saving and clearing) and
  `Capability::BandolierSwap`. P99, Quarm and TAKP have no bandolier and
  offer neither; the potion belt stays unoffered.
  - A save or a swap no longer waits until the server next sends every slot
    the player moved an item in, which `EQEmu` never does. It waits until
    the inventory is settled, the new `Inventory::moves_settled`, and may
    follow another swap at once.
  - As in the Titanium program, neither waits for a cast, and a swap goes
    while stunned, trading or at a merchant, takes from the cursor and may
    put an item there. Two may follow each other at once.
  - Breaking: `BandolierAnswer::Refused` has the program's string,
    `string_id`: 9342 where a swap finds no room.
  - A swap that the server refuses inside its `Character:BandolierSwapDelay`
    is undone, so no item shows twice.
  - `bandolier::swap` follows the inventory as shown. A caller that has moves
    in flight asks `Inventory::moves_settled` first. The words for an
    inventory it can't follow are `bandolier::SWAP_WAITS`.
