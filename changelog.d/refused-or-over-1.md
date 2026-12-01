- Start F4 of the 2026-11-29 architecture review: a refused command and the
  end of a session are two types now. `eq_network_game::refusal::Refused`
  says why a command may not be carried out and is not an error, so `?`
  cannot turn a refusal into the end of a zone session, and a rule cannot
  swallow a lost connection. A session feature's `carry_out` returns done,
  refused or fatal, and one place tells the command's caller about a
  refusal. The door click rules return `Refused` (`Doors::check_click`,
  `check_click_raised`, `check_click_at`, `click_packet`);
  `doors::OutOfReach` and `doors::Ignored` are gone, and the program's
  string for a door out of reach is `doors::OUT_OF_REACH`. What a host
  hears for a refused command does not change.
