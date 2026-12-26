- Give hosts the last hit on a Titanium death. `Death::display_damage()`
  reads it for display before the corpse is named.
  - **Breaking:** Add `killing_blow: None` to `Death` literals without hit data.
