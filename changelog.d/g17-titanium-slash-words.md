- Send Titanium's `/rewind`, `/guildwar`, `/guildpeace`, `/viewpetition`
  and `/deletepetition` as the program sends them (program read
  2026-12-08). Stock `EQEmu` only: P99 waits for an attended check, and
  the `EQMac` program's forms are unread.
  - `/rewind`: `OP_Rewind` 0x4cfa, empty (`Capability::Rewinding`). The
    server answers with its own line and moves the player.
  - `/guildwar` and `/guildpeace`: 0x0c81 and 0x215a, 0x8c bytes (the
    other guild's leader, the player, the guild, the days and a 1;
    `Capability::GuildWars`). A war goes at any rank with 1 to 14 days
    (anything else sends 14); peace goes only from the guild's leader and
    is otherwise refused with eqstr 0x2ff6. Stock `EQEmu` logs both and
    does nothing.
  - `/viewpetition` and `/deletepetition` from a player who is not a GM:
    0x19d8 and 0x5692, the player's name and its NUL
    (`Capability::PetitionQueue`, `ReportKind::PetitionQueue`). Stock
    `EQEmu` drops both.
  - **Breaking:** new variants `SocialCommand::Rewind`,
    `GuildCommand::DeclareWar`, `GuildCommand::MakePeace`,
    `ReportCommand::ViewPetition`, `ReportCommand::DeletePetition`,
    `ReportKind::PetitionQueue` and three capabilities at the end of
    `Capability::ALL`.
