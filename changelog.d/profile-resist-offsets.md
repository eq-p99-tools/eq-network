- Read the Titanium profile's base fire and cold resists from the right bytes
  (12880 and 12876). Both were 4 bytes low, because the program numbers its
  record from behind the checksum. Cold read an unrelated base of 1050 on
  stock `EQEmu`, so every cold tick in icy water was the floor of 10; fire read
  the cold resist.
