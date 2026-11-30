- Carry ten families of session events under one admission each
  (architecture review 2026-11-29, D2). What each event means, its other
  fields and the wire behaviour are unchanged.
  - **Breaking:** 39 `WorldEvent` variants that had a `session_id` field
    become `WorldEvent::<Feature>Answer(Admitted<E>)`: `TaskAnswer`,
    `TargetAnswer`, `ReportAnswer`, `MerchantAnswer`, `CorpseAnswer`,
    `ListingAnswer`, `CastAnswer`, `ZoningAnswer`, `AdvancementAnswer` and
    `AbilityAnswer`. `API-CONTRACT.md` lists each group's answers beside the
    names they had.
