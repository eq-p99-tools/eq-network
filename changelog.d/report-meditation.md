- Report changes to the spellbook's Meditate button on Project 1999.
  - **Breaking:** handle `Capability::Meditation`, `SpellbookCommand::Meditate`
    and the `MeditationReported` and `MeditationRefused` spellbook answers in
    exhaustive matches. Include `report_meditation` when constructing `ServerRules`.
