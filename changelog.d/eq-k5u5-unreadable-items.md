- Keep the inventory when one item in it does not read. The odd item's slot
  is marked unreadable: it stays taken, is never treated as empty, and
  refuses every action in one place (`Inventory::usable`). Before, the whole
  snapshot was rejected and every feature that needs a current inventory was
  off until the next zone. An odd delete or a count the model cannot follow
  now puts one slot in doubt instead of the whole inventory. One odd spawn
  record no longer hides the rest of its packet's spawns. Each packet tells
  of what it skipped in one gap.
  - **Breaking:** `ItemPlacement` has the new field `unreadable`, and
    `InventoryUpdate` the new variant `Unknown(slot)`. Match it where `Used`
    is matched.
  - **Breaking:** `message::Part` has the new variant `Item`: single items
    did not read and the inventory still stands. Only `Part::Inventory`
    withdraws it.
  - **Breaking:** `world::titanium_spawns` and `quarm::spawns` return a
    `SpawnBatch` of the readable spawns and the skipped records.
    `titanium_update` and `quarm::updates` no longer take the spawn opcodes;
    `message::titanium` and `message::eqmac` read them.
