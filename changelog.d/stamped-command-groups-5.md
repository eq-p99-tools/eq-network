- Carry ten more groups of commands under one stamp (architecture review
  2026-11-29, D2): admission-bound chat, item links, reading and picking up,
  the host's life reports, fall and liquid damage, abilities with tracking
  and training, the resurrection and popup answers, vessel control, pet
  orders, point purchases and dropping invisibility. Diagnostic names,
  capabilities, refusals, expiry and wire behaviour are unchanged.
  - **Breaking:** 18 `GameCommand` variants become ten groups:
    `Chat(Stamped<chat::ChatCommand>)`, `Item(Stamped<items::ItemCommand>)`,
    `Vitals(Stamped<control::VitalsCommand>)`,
    `Hazard(Stamped<hazards::HazardCommand>)`,
    `Skill(Stamped<abilities::SkillCommand>)`,
    `Answer(Stamped<confirmations::AnswerCommand>)`,
    `Boat(Stamped<boats::BoatCommand>)`, `Pet(Stamped<pets::PetRequest>)`,
    `Purchase(Stamped<purchases::PurchaseCommand>)` and
    `Buff(Stamped<buffs::BuffCommand>)`. `docs/api/renamed.md` lists each
    group's sub-commands.
