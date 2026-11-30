- Carry the three movement frames under one stamp (architecture review
  2026-11-29, D2). Diagnostic names, capabilities, refusals, expiry and wire
  behaviour are unchanged.
  - **Breaking:** `Move`, `SwimFrame` and `GroundFrame` become
    `Step(Stamped<movement::StepCommand>)` with `Move`, `Swim` and `Ground`.
  - **Breaking:** `MovementRequest` loses its `session_id` and `created`
    fields, and `MovementRequest::new` takes the mode and the position. The
    stamp's time is the moment of the sample, which the movement guard
    measures the step over.
  - **Breaking:** `MovementGuard::accept` and the `MotionSession` calls that
    take a sample (`send_move`, `send_move_sample`, `send_swim_sample`,
    `try_send_ground_sample`, `inspect_swim_replay`, `is_passive`,
    `is_trailing_stop`) take it as `Stamped<&MovementRequest>`.
  - `Stamped` is `Copy` where its command is, and gains `as_ref` and `map`.
