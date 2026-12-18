- Replay labeled clips of real captures through the decoders, and fuzz the
  decoders. New crate `eq-network-replay` (not published): its `eq-clip` tool
  lists a pcap or pcapng file's SOE sessions, reads each through the same
  transport session the client runs live, and cuts a few packets into a
  small labeled `.clip` with every player name, player chat text and network
  address scrubbed to the same length; the replay test compares what the
  decoders read from every kept clip with its `.expected` file
  (`BLESS=1` rewrites them). New `fuzz/` cargo-fuzz targets: Titanium zone
  and world packets, `EQMac` zone packets, transport datagrams, and the login
  stage's parsing. New, behind the transport's `replay` feature:
  `modern::Session::replay` and `Session::replay_datagram`.
- Refuse a login server list of 20 or 21 bytes instead of panicking
  (`eq_network_login::parse_server_list`): it passed the length check but
  held no whole server count after its opcode. Found by the `login` fuzz
  target; the login proxy reads lists through the same function.
