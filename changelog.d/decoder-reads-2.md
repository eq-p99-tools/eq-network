- Read twenty more decoders' record fields through the bounds-checked reader
  (architecture review 2026-11-29, F3), among them `characters`, `clock`,
  `combat`, `corpses`, `doors`, `loot`, `names`, `objects`, `world` and the
  `RoF2` casting, buff and player records. About 260 more index expressions
  on a record's bytes are `read::` calls. The spawn name and damage readers
  and the Titanium hazard inputs return an error for a short record.
  `clock::Fog` gains `Default`. No behavior change is intended for records
  of the right length.
