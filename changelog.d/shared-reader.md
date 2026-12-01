- Read record fields through one bounds-checked reader, `read`, in 36
  decoder modules (architecture review 2026-11-29, F3). In 32 of them a
  private reader indexed the record and could panic on a short one; the
  others already returned an error and now share the one reader. A field
  outside its record is now an error (`read::Short`), or no value where the
  caller already returned an `Option`. A test per generation feeds hostile
  bodies to every opcode and requires that nothing panics. No behavior
  change is intended for records of the right length.
