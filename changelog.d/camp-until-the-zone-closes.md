- On TAKP and Quarm a camp no longer ends in an error now and then. Both answer
  the logout before their world server knows of it, and that server refuses the
  account until then. The session now waits for the zone to close, for 10
  seconds at most, and half a second more before it logs in again (new server
  rule `held_until_close`).
