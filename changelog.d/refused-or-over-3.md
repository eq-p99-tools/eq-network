- Continue F4 of the 2026-11-29 architecture review: a command the server's
  client generation cannot carry is refused and the session goes on, where
  it used to end the session in the features that sent through
  `Out::request`. `Out::encode` answers `Refused`, `Out::request` answers a
  refusal or the session's end, and the requests made on the session's own
  account (from the server's news or a timer) end the session as before
  through `Out::request_or_end`, which says so by name. A connection lost
  during a Bazaar search or browse ends the session at once instead of
  first being reported as a refused search.
