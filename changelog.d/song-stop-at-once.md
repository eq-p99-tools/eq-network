- **Breaking:** let the next cast go as soon as a Bard's song stop is sent, as
  the Titanium program does. The session used to hold casting for up to a second
  for the server's answer. A late answer to the stopped cast is kept from the
  host and is never taken for the next cast's (`docs/api/spells.md`).
  `spells::CastAnswer::Superseded` is gone, since no stopped cast is held.
