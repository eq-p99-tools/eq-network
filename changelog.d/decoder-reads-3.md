- Read the record fields of fifty more decoder files through the
  bounds-checked reader (architecture review 2026-11-29, F3), among them
  the group, raid, guild, resurrection, banker, merchant and who records
  and the `RoF2` world, pool and looks records. About 290 more index
  expressions on a record's bytes are `read::` calls. The name readers of
  the group, raid and resurrection records, the group action, the short
  guild record and the banker's coins return an error for a short record.
  No behavior change is intended for records of the right length.
