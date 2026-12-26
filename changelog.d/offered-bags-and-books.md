- On TAKP, show the bags and books another player puts in a trade. TAKP cuts
  their item records to the part the original client copies, and the session
  knew only that the slot was taken. An offered item whose record can't be read
  now comes as an unreadable item with its name and picture, as in the inventory.
  - **Breaking:** `ExchangeUpdate::Unread`, `exchange::eqmac::TradeMessage` and
    `exchange::eqmac::TradeItem` are gone. `exchange::eqmac::decode` returns the
    `ExchangeUpdate` itself.
