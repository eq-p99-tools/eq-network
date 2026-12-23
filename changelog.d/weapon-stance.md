- Tell the zone how the items in the player's hands have them stand, as the
  Titanium client does with a change in the hands and on the way into a zone:
  the instrument and weapon states, and the main hand's weapon's number for its
  clips (0x6c5e). An original client nearby moves the player by them.
  - The player's state word has one home, their record, where `/sheathe`,
    `/aggressive`, the server's updates and the hands all meet. An update from
    the server no longer undoes a stance the player took.
  - A wear change of Titanium's slot 9 is another player's face, no longer an
    unreadable message.
  - New `Inventory::titanium_stance`, `HandStance`, `HeldWeapon` and
    `appearance::titanium_weapon_clips`.
  - **Breaking:** `AppearanceChange` gains `Face`, `Request` gains
    `WeaponClips`, `ItemPlacement` gains `titanium_weapon`, and
    `Request::PlayerState` carries `states` instead of `stance`.
