- Carry eleven more features' commands under one stamp (architecture review
  2026-11-29, D2): guilds, groups, the bandolier and potion belt, corpses, the
  spellbook, alternate advancement, the listing toggles, looting, socials,
  tasks and reports. Diagnostic names, capabilities, refusals, expiry and wire
  behaviour are unchanged. New: `Stamp::now(session_id)`, and an `expires`
  rule on each group where only some commands grow stale (`SpellbookCommand`,
  `LootCommand`, `SocialCommand`, `TaskCommand`).
  - **Breaking:** 52 `GameCommand` variants become eleven groups:
    `Guild(Stamped<guild::GuildCommand>)`,
    `Group(Stamped<group::GroupCommand>)`,
    `Bandolier(Stamped<bandolier::BandolierCommand>)`,
    `Corpse(Stamped<corpses::CorpseCommand>)`,
    `Spellbook(Stamped<spells::SpellbookCommand>)`,
    `Advancement(Stamped<alternate_advancement::AdvancementCommand>)`,
    `Listing(Stamped<listing::ListingCommand>)`,
    `Looting(Stamped<loot::LootCommand>)`,
    `Social(Stamped<socials::SocialCommand>)`,
    `Task(Stamped<tasks::TaskCommand>)` and
    `Report(Stamped<reports::ReportCommand>)`. `docs/api/renamed.md` lists each
    group's sub-commands.
