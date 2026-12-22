- Decode what Titanium's inventory window adds up for AC, ATK and the
  resists: an item's armor class, attack, avoidance, disease, poison and
  magic resistance and skill modifier (`ItemBonuses`), and the profile's base
  magic, disease and poison resists and its armor class and attack adds
  (`TitaniumEnvironment`). Titanium's berserk pair (0x02fe, 0x5225) now
  arrives as `WorldEvent::Berserk`.
- Show Titanium's own whole weight: `Inventory::titanium_display_weight` adds
  up in single precision as the program does, counts the coin purses and takes
  off the weight-reduction effect. Movement keeps the server's heavier rule.
  - **Breaking:** the method was `titanium_display_weight_tenths` and takes
    effect 221's percentage; `DisplayWeight` has a `whole` field.
  - **Breaking:** `ItemBonuses` and `TitaniumEnvironment` have new fields, and
    `rof2_casting::Casting::Event` holds a box.
