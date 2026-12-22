- Carry nine more features' commands under one stamp (architecture review
  2026-11-29, D2): the character's server settings, fights, targets, posture
  and jumps, zone arrivals and boundaries, camping and leaving at once, food
  and drink, doors and the host's motion reports. Diagnostic names,
  capabilities, refusals, expiry and wire behaviour are unchanged.
  - **Breaking:** 26 `GameCommand` variants become nine groups:
    `Setting(Stamped<settings::SettingCommand>)`,
    `Combat(Stamped<combat::CombatCommand>)`,
    `Target(Stamped<targets::TargetCommand>)`,
    `Posture(Stamped<command::PostureCommand>)`,
    `Zoning(Stamped<zoning::ZoningCommand>)`,
    `Leave(Stamped<zoning::LeaveCommand>)`,
    `Food(Stamped<food::FoodCommand>)`,
    `Door(Stamped<doors::DoorCommand>)` and
    `Motion(Stamped<movement::MotionCommand>)`. `docs/api/renamed.md` lists each
    group's sub-commands.
