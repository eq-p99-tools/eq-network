- Let a host bind a manual meal or merchant trade to the item and price
  inputs it observed before enqueueing the request.
  - **Breaking:** Exhaustive matches on `FoodCommand` and `MerchantCommand`
    must handle `ConsumeObserved` and `Observed`, respectively. Existing
    command constructors and wire packets are unchanged.
