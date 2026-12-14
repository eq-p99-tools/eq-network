- Add `StepCommand::Turn { heading, update }`: the player keeps the point the
  session holds and only faces a heading. It stands no one, ends no camp and
  cancels no memorization, and it is paced and reported as a still ground
  frame at the session's point. A host sends a seated player's turns and
  still updates this way and names no point.
- A host's own still frame now leaves a seated player and a camp alone only
  at the session's point to the bit. The allowance for a floor height one
  float away (`idle_floor_roundoff`) and the camp's two separate comparisons
  are replaced by that one rule.
