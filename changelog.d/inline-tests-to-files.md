- Move every inline test module of 300 lines or more to a file of its own
  beside its parent, as `<parent>/tests.rs` (architecture review 2026-11-29,
  R3): 52 modules, about 37,800 lines. The tests themselves are unchanged.
