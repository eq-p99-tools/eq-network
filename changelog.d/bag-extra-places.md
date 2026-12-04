- Let Titanium-rule moves use all ten places of a bag, past the bag's
  reported size, as skins that name bag slots directly do with the
  original client. `EQEmu`'s `Client::SwapItem`, which P99 shares, does
  not compare the place with the bag's size. TAKP and Quarm keep to it.
  - New `MoveRules::bag_places(bag)` names how many places a move may use.
  - A Titanium bag record whose contents sit past its size now reads
    instead of failing the whole bag; weight counts those items as
    `Client::CalcCurrentWeight` does, and books there can be read.
  - Auto-inventory, automatic storage and auto-eat still use only the
    bag's own places, like the original's scans.
  - Moving or trading a bag keeps what its extra places hold, as the
    original client does. `EQEmu` drops those items at its next save of
    the bag (`SharedDatabase::UpdateInventorySlot`); P99's rule is not
    known.
