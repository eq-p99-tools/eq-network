- P99 takes disciplines by name: the new server rule `disciplines_by_name`
  tells the host to pick a typed one from the spell file, and the session
  sends it whether the server listed it or not. `AskDisciplineReuse` asks P99
  when one may next be used. Not yet checked there.
- P99 no longer offers `Capability::Shielding`: its `/shield` does nothing.
