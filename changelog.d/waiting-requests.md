- Stop waiting for an answer the server never sends. Training, spellbook
  edits, merchant trades, crafting stations, combines, assists, bandages,
  poisons, begging and picking pockets each wait a limited time, then let the
  player go on. Before, one unanswered request could lock its feature until the
  next zone. A request that could act twice goes again only once the server was
  heard from after the limit, 10 seconds later at the soonest, and a late answer
  still counts. No limit passes while the server leaves what was sent
  unacknowledged, so an outage is not taken for a missing answer; a server that
  is only quiet does not hold it up.
  - Every such request that goes unanswered is recorded as a gap, once.
  - A merchant trade that goes unanswered no longer leaves the purse unknown
    for the rest of the zone stay.
  - A combine frees the inventory after 10 seconds on `EQEmu` and Project 1999
    too, as it did on TAKP and Quarm, and another waits 10 seconds more.
  - Begging and picking pockets hold what the Titanium program holds, for
    10 seconds at most. The program has no such limit.
  - **Breaking:** `WorldEvent::RequestWait(Admitted<waits::RequestWait>)` tells
    how each kind of request stands. `WaitState` may gain states, so a match
    on it needs a catch-all arm. `GapKind` gained `Unanswered`.
  - **Breaking:** `TrainingUpdate::Practice` and `training::PracticeUpdate` are
    gone: nothing hides the practice points any more while a practice is under
    way. `TrainingUpdate::PointsUncertain` says when they are unknown.
  - **Breaking:** `InventoryUpdate::BandageStockPending(false)` now also clears
    the uncertain slots, and is sent when an unanswered bandage is given up.
