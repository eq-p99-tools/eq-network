- A build with the `rof2` feature now accepts `ServerProtocol::EqEmuRof2`
  (named `eqemu_rof2` or `rof2`): a session logs in, chooses a character and
  enters its zone on a RoF2 `EQEmu` server, recording what the zone sends and
  sending no commands. The world login info is 464 bytes, the length a RoF2
  world answered on a live server; the 488 bytes built before drew no answer.
  The default build still refuses RoF2.
- A `RoF2` session sends camp, logout, sit and stand, chat, a target, a consider,
  auto-attack, a cast, a spell memorized, forgotten, scribed or moved, a jump, an assist, a surname, an ability, tracking, consent and a corpse drag, drop or summon, a door click, a corpse's open, take and close, a merchant's open, buy, sell and close, a coin move, a group invitation, join and leave, a pet order, a raid invitation, accept, leave, lock, move, lead, removal, message and note, a guild invitation and its answer, a removal, a note, the message of the day, a new leader, a demotion and a disbanding, a `/who all`, an item move and the player's own position, reads
  the character's items, and is offered the spawn table, moving, targeting, combat, looting,
  casting, the spell book, inventory (with merchants), talking, camping, doors, who, raids, guilds and posture. Its speeds follow Titanium's rule, inferred.
  The other commands are still refused.
