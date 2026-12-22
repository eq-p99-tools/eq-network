- Carry the session's admission-bound events under one admission each
  (architecture review 2026-11-29, D2). What each event means, its other
  fields and the wire behaviour are unchanged.
  - **Breaking:** 92 `WorldEvent` variants that had a `session_id` field
    become `WorldEvent::<Feature>Answer(Admitted<E>)` in 41 groups, each
    feature's answers in an enum of its own module. `docs/api/renamed.md` lists
    every group's answers beside the names they had.
  - `Entered`, `ServerFiltersKept` and `ServerFiltersRefused` keep their own
    admission field.
