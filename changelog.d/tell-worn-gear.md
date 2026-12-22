- Redraw the player and tell other players when gear comes off or a held item
  changes, as the Titanium client does. `EQEmu` tells nobody of either.
  - The player's own look now follows every worn item: the session sends the
    host a `WorldEvent::WearChange` for it. New `Inventory::titanium_worn`,
    `WornLook`, `Dyes`, `InventorySlot::SHOWN` and `TextureSlot::of_worn`.
  - Other players hear of the hands always, and of the head while the helm
    shows. They hear of other armor only where the host sends the new
    `SettingCommand::TellArmor`; the Titanium client tells of it with the
    newer character models alone.
  - Showing or hiding the helm tells of the head too, in the client's order.
  - **Breaking:** `Capability` gains `TellingGear`, `SettingCommand` gains
    `TellArmor`, `Request` gains `Wear`, `Message` gains `Dyes`, and
    `ItemPlacement` gains `titanium_worn`. The server rule `held_item_look`
    and `HeldItemLook` are gone: the session shows a held item at once
    wherever the rule said a host should.
