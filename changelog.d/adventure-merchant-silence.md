- Stop a silent adventure merchant from blocking every other one until the next
  zone. `EQEmu` sends no list from a merchant who is closed, gone or out of
  reach. Adventure merchants can now be asked again 10 seconds after the 5
  seconds the session waits for the list.
  - **Breaking:** `waits::WaitedRequest` gained `AdventureOpening`.
