- One datagram gets at most 128 answers from a modern session, however many
  packets it combines (a 512-byte one holds at most 72). The first packet a
  session has no room to hold is logged as a warning.
