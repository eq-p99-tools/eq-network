- Ask a Titanium world for one guild's members: `WhoFilter::guild` goes into
  the `/who all` request at offset 84, as the program does for the word
  `guild` (0x49c800). The `EQMac` request leaves it out.
  - **Breaking:** `WhoFilter` has the new field `guild`; None asks about any
    guild, as before.
