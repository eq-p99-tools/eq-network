- Titanium's `/guilddelete`: `GuildCommand::Disband` sends `OP_GuildDelete`
  (0x6cce, 0x44 bytes: the guild, then the player's name), as the program's
  Yes does (0x499a49). Only the guild's leader is sent; anyone else gets
  eqstr 9059 and nothing goes (0x49c472).
