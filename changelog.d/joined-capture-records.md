- `eq-clip` reads every datagram of a capture record that holds several joined
  together, instead of dropping the record and stopping the session early, and
  `list` counts the records it could not read. `modern::Session::sealed` says
  whether a datagram carries the session's CRC.
