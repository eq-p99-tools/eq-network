- Carry a feature's commands under one stamp instead of repeating the
  admission in every variant (architecture review 2026-11-29, D2). New:
  `stamp::Stamp { session_id, created }`, `stamp::Stamped<C>` and
  `stamp::Admitted<E>`. Raids are the first group moved onto them; wire
  behaviour, refusals and diagnostic names are unchanged.
  - **Breaking:** `GameCommand::RaidInvite`, `RaidAccept`, `RaidDecline`,
    `RaidLeave`, `RaidLock`, `RaidMove`, `RaidMakeLeader` and `RaidRemove`
    become `GameCommand::Raid(Stamped<raid::RaidCommand>)`.
  - **Breaking:** `WorldEvent::RaidRefused { session_id, reason, string_id,
    arguments }` becomes `WorldEvent::RaidRefused(Admitted<raid::RaidRefusal>)`.
