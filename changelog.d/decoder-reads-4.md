- Read the item, character, task, who and guild records' cursors through
  the bounds-checked reader, Titanium's split item text through a checked
  field lookup, and every lookup in a module's own tables through `get`
  (architecture review 2026-11-29, F3). About 155 more index expressions
  are gone; what is left are writes in encoders. `Appearance::material` and
  `Appearance::tint` are no longer `const`. No behavior change is intended
  for records of the right length.
