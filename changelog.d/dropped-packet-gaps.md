- Record a gap for every server message nothing took. Whether a packet is a
  gap is now decided after everything has had its chance to take it, instead
  of from the coverage table before anything reads it, so the table explains
  a drop and no longer decides it. These drops had left no record: another
  server type's messages, messages no feature of the server type reads,
  login, world and zone-entry messages that come again or out of turn, news
  before the admission that no feature stages, and messages a feature turns
  away as stale, repeated or unasked for.
  - **Breaking:** `GapKind::Dropped { reason }`, in fixed words and never with
    a sample, and `message::Message::Dropped` and `Message::Skipped`.
  - `GapKind::PartlyRead` is counted once a stage, not at every arrival, and
    Titanium's item packets and raid updates tell of an unread kind as
    `UnknownKind` only when one arrives. A raid update's gap keeps no sample,
    and the one `EQEmu` sends at every zone-in is skipped.
  - A stage tells of at most `MOST_KINDS` unread kinds in its diagnostics.
