- Give the Titanium buff cache's rule for what an effect adds one home:
  `buffs::Carried` and `buffs::total_with`. A host supplies an effect's amount
  at a level and gets the record's direction, the instrument's scaling, the
  effects kept by strength and the raised resist penalties of a server with
  player killing.
  - **Breaking:** `vision::Application` is `#[non_exhaustive]`. Turn one into a
    `buffs::Carried` instead of matching it.
