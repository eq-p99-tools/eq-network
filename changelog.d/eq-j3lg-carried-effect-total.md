- Total the player's stun-bash chance and stun saves as the Titanium program's
  buff cache does. The host now sees every buff record and landing at once, so
  a record's type and bard modifier count and the stun resist takes the
  strongest value, where values were added up one spell at a time.
  - **Breaking:** `SightCatalog::effect_total` takes `&[vision::Application]`,
    the player's buff records and landings, in place of one spell's ID, level
    and landed flag.
