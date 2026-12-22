- Ground frames carry every way to walk: `StepCommand::Ground` and
  `MotionSession::try_send_ground_sample` take walking, backing up, strafing and
  diagonals as well as a forward run.
  - **Breaking:** `GroundState::forward` is `GroundState::held`, whether a key
    of the request's movement is down, and `MotionSession::observe_ground_input`
    takes the frame's `Stamp`, its mode and whether it is held.
  - **Breaking:** the session holds each ground frame to the Titanium program's
    own step, from the last frame's speed and the granted speed of the held
    movement, and a sample's travel to those frames. A host must give it every
    frame it simulates. See `docs/api/movement.md`.
