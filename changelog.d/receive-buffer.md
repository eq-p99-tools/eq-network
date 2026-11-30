- Each UDP session keeps one 64 KiB receive buffer instead of allocating and
  zeroing a new one for every datagram and every read timeout (architecture
  review 2026-11-29, F2). No behavior change is intended.
