- Sessions keep their round trip times for `/netstats` (`PingTimes`, served
  by `Transport::ping_times` and carried on every `SessionStatus` as `ping`):
  the 30-second statistics exchange gives the latest, lowest, highest and
  mean round trip (`master` is the value the session itself reports first
  in that exchange, the latest), and reliable packets acknowledged on their
  first send give `reliable_average`. Every value is 0 until measured; the
  EQMac transport measures none (`None`).
