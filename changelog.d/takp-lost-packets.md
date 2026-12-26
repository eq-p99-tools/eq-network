- Keep the session on TAKP when a packet is lost. A reliable packet that goes
  out again now has a packet number of its own, without which TAKP's server
  ignores it: one lost acknowledgement ended the wait at character selection
  after 30 seconds. An acknowledgement after a gap is read as TAKP means it.
