- Turn drawbridges, levers and pendulums (door types 30, 35, 36, 40 and 130) as
  Titanium does, with the new `doors::titanium::Turn`, which also gives the
  hinged types 0-8 their turn and speed (program read 2026-12-22).
  - `Door::tipped` gives a door's `incline` as the angle it stands tipped at.
  - `returns_at` counts a turning or sliding door's delay from the end of its
    motion, and sends one of types 110-152 back as it stands open: a hinged
    door shuts 0.8 s later than before, and a pendulum keeps swinging.
