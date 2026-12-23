- A gem cast and an item click may go out with nothing targeted: a
  `target_id` of 0 is sent as the Titanium program sends it (0x413605, read
  R48b a), as a discipline's already was. The host refuses a spell that needs
  a target from its own spell data. A named target the player doesn't see is
  still refused, and TAKP and Quarm still refuse 0, as the Mac-era program's
  cast without a target is unread.
  - **Breaking:** `Inventory::check_item_cast` no longer takes a target,
    which it only compared with 0.
