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
