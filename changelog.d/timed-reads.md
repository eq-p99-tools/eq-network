- On Windows a session no longer loses a datagram that arrives just as a read
  of its socket times out. A reliable packet came again a second later, but a
  lost position update or the server's goodbye did not.
