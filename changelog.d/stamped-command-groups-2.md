- Carry seven more features' commands under one stamp (architecture review
  2026-11-29, D2): guilds, groups, the bandolier and potion belt, corpses, the
  spellbook, alternate advancement and the listing toggles. Diagnostic names,
  capabilities, refusals, expiry and wire behaviour are unchanged. New:
  `Stamp::now(session_id)`, and `SpellbookCommand::expires`, the first group
  rule for commands that grow stale.
  - **Breaking:** 34 `GameCommand` variants become seven groups:
    `Guild(Stamped<guild::GuildCommand>)`,
    `Group(Stamped<group::GroupCommand>)`,
    `Bandolier(Stamped<bandolier::BandolierCommand>)`,
    `Corpse(Stamped<corpses::CorpseCommand>)`,
    `Spellbook(Stamped<spells::SpellbookCommand>)`,
    `Advancement(Stamped<alternate_advancement::AdvancementCommand>)` and
    `Listing(Stamped<listing::ListingCommand>)`. `API-CONTRACT.md` lists each
    group's sub-commands.
