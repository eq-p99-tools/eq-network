- Fix the zone session's wake, which never reached the connection: the zone
  loop holds its connection in a `Box`, and `Transport for Box<T>` did not
  pass on `receive_until` and `waker`, so every turn still ended at a packet
  or after 50 ms. The box now passes both on. A zone session that is given a
  wake and cannot be woken says so once in its diagnostics.
