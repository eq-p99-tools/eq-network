- Continue F4 of the 2026-11-29 architecture review: the rules that decide
  whether a command may go out return `Refused` in eleven more places of
  the zone session (item use, world containers and combines, boats, buff
  cancellation, disciplines, knight abilities, movement options and jumps,
  ground pickups, reading, spellbook edits and zone lines), so none of
  them can end the session and none can hide a failed send.
  `Inventory::check_item_use` and `check_item_cast` return `Refused`, which
  names the Titanium program's line where it says one; `inventory::ItemRefusal`
  is gone and the last downcast for a refusal with it. What a host hears
  for a refused command does not change.
