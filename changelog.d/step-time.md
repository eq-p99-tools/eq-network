- F6 of the 2026-11-29 architecture review: session features no longer
  read the clock. The zone loop reads it once for each step (the turn's
  timers, the turn's batch of commands, one packet's messages) and every
  feature sees that one time as `out.now`; `explain` and `admit`, which
  have no `Out`, take it as a parameter like `tick`, `holds` and `refusal`
  do. Of 180 clock reads in the session's code 130 are gone, every one in
  a feature's handling path, so a test chooses the time of a step instead
  of sleeping. Nothing a host calls changed. Times a feature records are
  now the step's, so up to the step's own length earlier than before.
