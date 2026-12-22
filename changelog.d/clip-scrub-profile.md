- `eq-clip cut` takes the names in a player profile (the player's, the group's)
  out of a clip too, and refuses a profile that doesn't read and a spawn
  without a name. It used to leave a name that only a profile showed. It also
  zeroes the profile's checksum, and `--generation` has no default any more.
