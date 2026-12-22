- `eq-clip` reads every datagram of a capture record that holds several joined
  together, instead of dropping the record and stopping the session early.
  `list` says what of a session it could not read, and `packets` and `cut` warn
  about it. The transport's `replay` feature gains
  `modern::Session::recorded_datagrams` and `held_behind_a_gap`.
