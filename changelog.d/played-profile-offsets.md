- `/played` reads the Titanium profile's birthday, played minutes and
  entitled days 4 bytes later: the read counted from after the body's
  leading checksum, so the birthday came from the guild id and the total
  from the last login time (live test on EQEmu).
