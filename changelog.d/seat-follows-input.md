- Nothing that merely moves a seated player stands them up or ends their camp
  any more: not uneven ground, a fall, a change of size, a ship, a lift or a
  server move. As in Titanium, only the player's own movement (0x4a1d74),
  damage (0x4a56e3) and commands change the posture, and a camp ends when the
  posture changes (0x483556). This one rule replaces the separate allowances
  for turning in place, for a still frame at the session's exact point, for a
  body settling on the ground and for a rider who keeps their place. A
  memorization follows the same rule.
  - **Breaking:** `MovementRequest` has a new field `asked`, whether the
    player asked for the step. `MovementRequest::new` sets it, and
    `MovementRequest::unasked` clears it for falls, carriers, floor
    corrections, still frames and the stop that ends a walk. A host that never
    clears it stands a seated player with every `Move` or `Swim` frame,
    still ones included. `StepCommand::asked` reads it, and a `Ground` frame's
    Forward input answers instead.
