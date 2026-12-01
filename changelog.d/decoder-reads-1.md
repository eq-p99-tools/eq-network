- Read eight more decoders' record fields through the bounds-checked reader
  (architecture review 2026-11-29, F3): `appearance`, `buffs`, `chat`,
  `inventory/titanium`, `quarm`, `spells`, `training` and `zones`. About 250
  index expressions on a record's bytes are now `read::` calls, so a record
  that ends early is an unreadable-message report where a length check was
  all that stood between it and a panic. `read` gains `between` (the bytes
  from one offset to another) and `each` (an array built from fallible
  reads). The chat text scanners use checked slices. No behavior change is
  intended for records of the right length.
