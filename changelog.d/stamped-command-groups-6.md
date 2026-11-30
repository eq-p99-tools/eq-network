- Carry seven requests that held their own admission and time under the
  command's stamp (architecture review 2026-11-29, D2): item use, belt use,
  the inventory move, destroy and drop, the ranged attack and the buff
  cancellation. Diagnostic names, capabilities, refusals, expiry and wire
  behaviour are unchanged.
  - **Breaking:** `UseItem`, `UseBeltItem`, `MoveInventory`, `DestroyItem`
    and `DropItem` become `Inventory(Stamped<inventory::InventoryCommand>)`
    with `Use`, `UseBelt`, `Move`, `Destroy` and `Drop`; `RangedAttack`
    becomes `CombatCommand::Ranged` and `CancelBuff` becomes
    `BuffCommand::Cancel`.
  - **Breaking:** `ItemUse`, `BeltUse`, `InventoryMove`, `InventoryDestroy`,
    `InventoryDrop`, `RangedAttack` and `buffs::cancel::Request` lose their
    `session_id` and `created` fields; the stamp carries both.
    `buffs::cancel::Request::update` takes the admission.
