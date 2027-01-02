# Adding a client generation

What it takes to add a third client generation (RoF2 is the planned one) or a new server type
next to Titanium (P99, stock `EQEmu`) and `EQMac` (Project Quarm, TAKP). These are pointers to
where each piece goes. They aren't facts about any generation.

## Two enums, one rule

- `GameDialect` (`eq-network-game/src/lib.rs`) is the client generation: the official program
  whose packets and rules we follow.
- `ServerProtocol` (`eq-network/src/client.rs`) is the server type. It is the server software
  together with the generation it speaks. `From<ServerProtocol> for GameDialect` maps each server
  type to its generation.

Both are exhaustive on purpose (API-CONTRACT.md, "Public API evolution"). Adding a variant breaks
every `match` on it in this repository and in eq-client, and each broken `match` is a decision
the new variant needs. `crates/eq-network/tests/exhaustive_checks.rs` refuses comparisons on one
variant, so no decision can hide behind a `==`, `!=`, `matches!` or `if let`. A yes/no rule
belongs in a named predicate whose body is an exhaustive `match`.

## Client-program rules and server-software rules

Keep the two kinds of rules apart. Two server types running the same server software with
different generations (for example stock `EQEmu` with Titanium and with RoF2) must **share** the
server's rules, not copy them.

- **Client-program rules** follow the official program of one generation: packet layouts, how far
  the player reaches, falls and jumps, posture and Feign Death, water, buff slots and targeting.
  They live on `GameDialect` accessors and on the generation's `Wire`
  (`eq-network/src/client/session/wire.rs`). Under the parity rule, each value comes from a read
  of that program. Until a read exists, the value is absent (`None`, or the `Wire` method's
  refusal), or it is labelled inferred with a recording checklist item.
- **Server-software rules** follow what the server does with what it is sent: how inventory moves
  settle (`MoveRules`), how it interprets item records (`ItemRules`), its spell landing flag, chat
  link growth. They are fields of `ServerRules` (`eq-network-game/src/server_rules.rs`), answered
  for each server in a file of its own beside it, each with what the answer rests on. A second
  server type for the same software takes its answers from the first one's file, as P99's takes
  stock `EQEmu`'s, and marks them `assumed` until they are checked there.
- **What is offered** stays with the `ServerType` (`eq-network/src/client/session/servers.rs`).
  Feature constructors used by more than one server type sit in that file's `shared` module.

## Steps

1. **The variant.** Add it to `GameDialect`, then follow the compiler through every `match` in
   eq-network-game and eq-network. Each accessor on `GameDialect` answers from a program read,
   or as absent, or as labelled inferred (see above).
2. **The wire.** Implement `Wire` for the generation (`wire.rs`). Every stage has a default that
   reads nothing or refuses ("this client generation cannot log in yet"). So a generation can be
   built one stage at a time: login, world, zone connection, admission, then messages, chat,
   coverage and encoding. The generation's reach, how it closes a trade window and how it numbers
   the player's own updates have no default: it states its own.
3. **Opcodes and codecs.** A coverage table next to `coverage/titanium.rs` and `coverage/eqmac.rs`
   (what the session does with each message the generation's servers send). A message decoder
   next to `message::titanium` and `message::eqmac_with`, and a request encoder next to
   `request::titanium` and `request::eqmac`. Opcodes stay in the generation's own modules.
4. **Login and world.** Next to `login::titanium` and `login::eqmac::login`, and next to
   `world::titanium`, with admission next to `TitaniumAdmission` and `EqMacAdmission`.
5. **The server type.** A `ServerProtocol` variant (with `default_endpoint`, and a `FromStr` name
   once it can log in), a `Server` variant with its generation in `Server::dialect` and its file in
   `server_rules/`, which doesn't build until every rule is answered, and a `ServerType`
   implementation whose `wire()` returns the new wire and whose `rules()` returns that file's
   value. Give a feature that goes by the generation `self.dialect()`, which is the wire's; add the
   type to the test in `servers/tests.rs` that holds it to `Server::dialect`. Offer a feature once
   the server's source, a recording or a live check shows how that server handles it, and say which
   in the method's comment. A missing live check is noted there and does not withhold the feature on
   its own. The README's capability table needs a column for the type, and `zone/readme_tests.rs`
   holds it to the code.
6. **eq-client.** Repin, then follow the compiler there too. See eq-client's ARCHITECTURE.md,
   "Client generations".

## RoF2 status: placeholder

`GameDialect::Rof2` and `ServerProtocol::EqEmuRof2` exist in every build, so every decision above
has an answer. What has been written for RoF2 beyond those answers is behind the Cargo feature
`rof2`, off by default, in eq-network-game and eq-network:

- Behind the feature: the `rof2_*` packet modules, `message/rof2.rs`, `characters/rof2.rs`, `chat/rof2.rs`,
  `world_login.rs`, the login, world and admission stages, the coverage table, and the matching
  methods of the `Rof2` wire. A new RoF2 file goes behind it too.
- Without the feature, the wire keeps the trait's refusals, and `rof2_off.rs` stands in for the
  readers shared code calls. No `match` differs between the two builds, so an ordinary change
  still answers for RoF2 and never needs a `cfg`.
- `contrib/check.ps1` lints and tests both builds, so neither can rot. eq-client and its releases
  use the default one.
- A configuration for `EqEmuRof2` is refused without the feature, and the refusal names it. With
  the feature it is accepted, and a session reaches the zone. To work on RoF2, build with
  `--features rof2` and follow the list below.

With the feature on, the state is:

- `ClientConfig` validation accepts `EqEmuRof2`, and its `FromStr` names are `eqemu_rof2` and
  `rof2`. Server filters pass for it only when none is set, since it has no filter packet. A
  session logs in, chooses a character, follows the handoff and enters the zone, which a live
  run on a RoF2 `EQEmu` world showed (`tests/live_rof2.rs`, ignored; it reads the server and
  login from `EQ_LIVE_*`). The only thing that run changed was the login info's length. The
  zone's other messages the session does not read yet are counted as gaps.
- The `Rof2` wire keeps the refusing defaults for what is not built. `EqEmuRof2` offers seventeen
  features: the spawn table, moving, targeting, combat, looting, casting, the spell book, inventory (with its merchants), talking, camping,
  doors, who, pets, groups, raids, guilds and posture. It copies no `EqEmu` rule except the stock combat rules, the move rule (its `RoF2` patch only
  renumbers the slots) and the two looting rules (the server's own), shared until a `RoF2`
  server is read.
- Sent so far (`rof2_requests.rs`, `chat/rof2.rs`): camp, logout, sit and stand, say, shout,
  tell and the other chat channels, the player's own position on `OP_ClientUpdate`, a target
  (`OP_TargetMouse`), a consider (`OP_Consider`, exactly 20 bytes) and auto-attack
  (`OP_AutoAttack`) and a memorized gem's cast (`OP_CastSpell`, 44 bytes), a corpse's open and close (`OP_LootRequest`, `OP_EndLootRequest`, the
  corpse's entity) and an item taken from it (`OP_LootItem`, 20 bytes, the first place being the
  server's slot 23), and a merchant's window, purchase, sale and close (`rof2_merchant`:
  `OP_ShopRequest` 24 bytes, `OP_ShopPlayerBuy` 32, `OP_ShopPlayerSell` 20 with the item's place as a
  typeless slot, `OP_ShopEnd` 8) and a coin move (`OP_MoveCoin`, 20 bytes, Titanium's body under `RoF2`'s opcode, since its patch leaves the struct untranslated), all inferred from
  `EQEmu`'s source. A door click goes out on `OP_ClickDoor` (0x3a8f, the same 16 bytes as
  Titanium's, inferred) and carries the cursor item; it was not tried live. `/who all` goes out on `OP_WhoAllRequest` (156 bytes, 64 more than
  Titanium's, with a closing scope word) and its answer (`OP_WhoAllResponse`, `rof2_who`) reads
  through Titanium's player reader with the one extra word `RoF2` writes after each line's
  string number; a live run on a `RoF2` `EQEmu` world answered with the one player online,
  read as the test character's own class, level and race. Songs, disciplines, item clicks and class abilities are not built. The
  speeds come from `titanium_speeds`, inferred for `RoF2` like the update counter. A live
  run on a `RoF2` `EQEmu` world showed the camp timer, the posture and the chat echoed back,
  and a walk the server saved as the character's position. A target was sent and accepted
  there; the reply to a consider was not identified among the messages the session does not
  read yet, and auto-attack and casting were not tried (the test character is a warrior
  with no spells).
- Inventory (`rof2_inventory.rs`, inferred from `EQEmu`'s `SerializeItem` and the `RoF2` slot
  structs): `OP_CharInventory` and the item packets for the character, the cursor and a world
  container are read, and a move goes out on `OP_MoveItem` (28 bytes). `InventorySlot` stays the one
  public type: `from_rof2` and `to_rof2` translate to and from the `RoF2` numbers (cursor 33, ammo
  22, bag contents behind each bag), as `from_eqmac` does for `EQMac`. A place the vocabulary has
  no address for (the power source, general slots 9 and 10, the sixth augment socket) is counted in
  the gap log, not guessed. A live run on a `RoF2` `EQEmu` world loaded the test character's seven
  items with no gap; a move was not tried live. A merchant's stock is read from item packets of kind 0x64 (list slot, price and
  units left in the header; the server's -1 for an unlimited supply is read as no count), and its window,
  purchase, sale and removal answers from `rof2_merchant`; none was tried live. Destroying coins from the cursor is not offered, because that way of sending it
  is evidenced only for Titanium. Poison and trading are not built.
- Groups: an invitation (`OP_GroupInvite`), joining (`OP_GroupFollow`) and leaving (`OP_GroupDisband`) go out as 148-byte
  name records from `rof2_group`; the invitation, the roster (`OP_GroupUpdateB`, where the first record is the player's
  own), a join, a departure and the player's own disband are read. Declining is not sent, because the patch gives
  `OP_GroupCancelInvite` no number (0 in `patch_RoF2.conf`). All inferred from `EQEmu`'s source; none was tried live
  (the rule `group_requests` is answered as stock `EQEmu`).
- Pets: an order goes out on `OP_PetCommands` as the 8-byte `PetCommand_Struct`, numbered as the server numbers it
  (`PetCommand` in `common/emu_constants.h`; the patch copies the struct through, so these are not Titanium's numbers).
  Sit and stand use the explicit `SitDown` and `StandUp` numbers, not the toggle. The pet's buffs were already read. Inferred
  from `EQEmu`'s source; no order was tried on a live pet (`rofcheck` has none). The rule `pet_orders` is answered as stock
  `EQEmu` (every order).
- Raids: `OP_RaidInvite` (0x55ac) carries every command and `OP_RaidUpdate` (0x3973) every update. `RoF2`'s
  `RaidGeneral_Struct` is Titanium's with one extra word after the player's name (`unknown68`), so the leader's name, the
  parameter and the member, message and note bytes lie four bytes later. `rof2_raid` widens a command built in Titanium's
  layout and narrows an update before the shared reader takes it; the action numbers are the server's own
  (`common/raid.h`). Invite, accept, leave, remove, lock, move, make leader, the message of the day and a member's note are
  sent, and the invitation, creation, joins, removals, disband, lock, leader, message and note are read. The loot rules,
  early looters, delegation, Find PC, the leadership banks and the refusal of a second invitation have no `RoF2` layout in
  the patch and are neither sent nor read (a refusal is a `Request::RaidRefuse` that only Titanium encodes). All inferred
  from `EQEmu`'s source; none was tried on a live raid.
- Requests in Titanium's body: `rof2_same_body.rs` holds a table of Titanium's opcode and `RoF2`'s number for each message the `RoF2` patch has no
  `DECODE` for (jump, safe fall, assist, surname, the title list, yelling for help, the appearance changes, looking for a group, tracking, `/random`,
  corpse drag, drop and summon, consent and its denial, depart, rewind, the trade request, answer, accept and cancel, and the abilities). The request is built by Titanium's encoder and sent under
  `RoF2`'s opcode. A message the patch decodes (animation, emote, reading a book, a poison, a consumed item) or leaves unnumbered stays refused until
  its `RoF2` layout is read. Inferred from `EQEmu`'s source; none of it was tried on a live `RoF2` character.
- Spell book: the 720-slot book is read from the profile (the encoder writes the book as an array of spell numbers, an
  empty slot as `0xffffffff`; inferred from `EQEmu`'s source) and handed over once at the entry. Memorizing, forgetting, scribing and moving
  a spell send Titanium's `MemorizeSpell_Struct` and `SwapSpell_Struct` bodies under `RoF2`'s opcodes (0x217c, 0x0efa), since the `RoF2`
  patch has no encoder or decoder for them. Deleting a spell is not offered, because its server rule is not answered. Not tried on a live character.
- Guilds: the guild's own messages keep Titanium's layouts apart from three differences, all inferred from `EQEmu`'s source.
  A member-list record has three more words (one before the total, two after the zone), so a record is 12 bytes longer,
  and the list starts with the guild's number, which the encoder leaves unset. The ranks are numbered 1 leader, 3 officer,
  5 member (`common/guilds.h`) where Titanium has 2, 1 and 0, so `rof2_guild` maps them in both directions and reads a
  player's guild and rank from the spawn's two words. The requests that the patch gives no decoder keep the sizes the
  handlers demand: an invitation and its answer are 136 bytes (the answer's word is the rank, or 9 and over to decline),
  a removal 140, a demotion 132 (its word is the rank to set), a public note 388, the message of the day 648. War and peace
  are not sent: `EQEmu` only logs them and the patch gives them no layout. None was tried on a live guild.
- Every other packet layout refuses it ("not built for RoF2 yet"). Program rules without a read are
  `None`, or Titanium's value on an arm of its own commented `inferred for RoF2 (6.489)`.
  Recording checklist item 6.489 is the list of those reads: grep the token. A read replaces one
  arm. Where a function carries `#[expect(clippy::match_same_arms)]` for its RoF2 arms, the
  expectation fails once no arm matches Titanium's any more, so it leaves with the last one.

Built since, from `EQEmu`'s public source and labelled inferred for `RoF2` (6.497), and now
reached by a session in the feature build:

- The login stage: Titanium's exchange read through `RoF2`'s login server opcodes
  (`LoginOpcodes::ROF2`), skipping the expansion list newer clients may be sent. It is tested
  over a socket inside the crate.
- The character list (`characters::decode` for `Rof2`) and the 464-byte world login info (length watched on a `RoF2` `EQEmu` world)
  (`world_login::rof2`). The session keeps only names from a `RoF2` list (`without_look`), since
  the layout is not checked against the client.
- The world stage against stock `EQEmu` (`world::rof2`, 6.499): the login info, the list, the
  entry (`OP_EnterWorld`) and the handoff (`OP_ZoneServerInfo`) or the zone-unavailable notice.
  Between zones it enters once the world's post-entry message arrives. It sends nothing stock
  `EQEmu` ignores; what the `RoF2` program sends there is a read still owed.
- The zone connection and entry (`admission::rof2`, 6.501): the entry, the zone's unasked
  description (its short name read), the spawn request, and the ready after the zone's objects.
  What the `RoF2` program sends during entry, and what prompts its spawn request and ready, is a
  read still owed. The handoff between zones still refuses.
- The player profile and own spawn (`rof2_player`, 6.502), each walked whole as the encoder
  writes it: every count the encoder's constant, every string ended in its field, and an exact
  end. The entry completes with the player read from them, or without either with no player
  (the session then only records). An admitted `RoF2` session still sends nothing in the zone:
  `EqEmuRof2` offers no feature, server filters or departures, and `Rof2::encode` refuses, so
  every command is refused. Gems 9 to 12, appearance and the `/who` listing are not read, and
  what the `RoF2` program reads in each field is a read still owed.
- Its spawn records (`rof2_player::spawn`, 6.510): stock `EQEmu` sends every spawn as one
  `OP_ZoneEntry` record, and one walker reads every branch the encoder writes (player,
  creature, corpse, treasure chest, destructible object, and the three-texture non-player
  races), with the packed position from the active `Spawn_Struct_Position`. `Rof2::messages`
  makes each record a spawn, its first zone decoder. The entry keeps the first record, the
  player's own, to itself, and any later one with the player's id, so the player is never
  another spawn. With no feature offered, a spawn read during the entry reaches no one yet.
  The motion deltas, animation and angle are not read, and velocity and forward input stay
  zero.
- Its spawns' movement and removal (`rof2_player::position` and `despawn`, 6.514): stock
  `EQEmu` sends the server's 24-byte `PlayerPositionUpdateServer_Struct` unencoded under
  `OP_ClientUpdate`, its five words laid out as the spawn record's position, which one table
  reads for both; the velocity and forward input are Titanium's scales, inferred. The 5-byte
  `OP_DeleteSpawn` gives the spawn id; its last byte is the encoder's constant. The delta
  heading and the vehicle id are not read. `OP_MobUpdate` and `OP_NPCMoveUpdate` stay unlisted,
  since stock `EQEmu` sends neither.
- How its spawns look and how hurt they are (`rof2_looks`, 6.518): the appearance, through the
  reader every generation shares with `RoF2`'s dialect (its invisibility values read as
  Titanium's, inferred; kind 20 through the `/who` listing as everywhere); `OP_ChangeSize`, the
  encoder's rewrite of a size appearance; the player's own hit points with the spawn id first;
  the health percent; the wear change with its 32-bit material; the animation with the action
  before the speed (Titanium's speed scale, inferred); and the player states, through the shared
  reader with `RoF2`'s opcode pair. Each keeps the refusals of Titanium's reader for the same
  values. What the `RoF2` program does with the invisibility values, the appearance kinds, the
  elite material and hero's forge model, the size message's constants and the animation speed
  is a read still owed. `OP_Illusion` is the casting batch's (6.522).
- The player's own news and the combat records (`rof2_news`, 6.519): the death, level,
  experience, food and water, coins and time of day go out unencoded, the bytes Titanium gets,
  and Titanium's readers read them; the mana change is the server's 20 bytes with the slot that
  Titanium's encoder drops (not read); the damage record carries a 32-bit spell id, refused past
  16 bits, and the push at 13; the consider answer carries no hit points; the skill update ends
  in four constants. The death record's bind zone and attack skill sit the other way round on
  stock `EQEmu` from where both programs' structs declare them. Only Titanium's use
  of the type for the last hit is established. The mana
  and endurance updates with their maxima, and the group and raid percents, stay unlisted.
- Its chat and the server's own lines (`chat`'s `RoF2` reading, 6.521): the channel message is
  its own layout, two NUL-ended names, five fixed fields, the text and a 15-byte zero tail;
  every other line keeps Titanium's shape under `RoF2`'s numbers. Links are 56 characters,
  passed through unchanged, with the item at Titanium's digits. Outbound chat still refuses
  `RoF2`.
- Its casting, stuns and illusions (`rof2_casting`, 6.522): the begin-cast record with the spell
  in 32 bits first; the action in its 56-byte form, whose instrument modifier is a float the
  encoder makes from the server's integer, read back as that integer, with the server's 0 to 9
  wrapped alike and read 0; the interruption, unencoded, through Titanium's reader; the stun's
  duration and four constants; the illusion's 336 bytes with a 16-bit race; and the face change
  as its own message with both eye colors, where Titanium's encoder sends an illusion of race
  -1. What the `RoF2` program does with the action's gem, slot and item-cast type, the stun's
  constants, the illusion's bytes 70 and 71 and its constant, and the Drakkin words is a read
  still owed.
- Its buffs (`rof2_buffs`, 6.527): the buff update in its 100-byte form, whose fade word the
  encoder narrows to 1 or 2 (read as Titanium's 1 and 0, inferred) and which carries no
  counters; the icon messages, its own window and a target's, which Titanium is not sent and
  which give `WorldEvent::BuffIcons`; and the pet's window in the icon messages' shape, read
  into Titanium's pet buffs. The server's buff slots are `RoF2`'s own. How the `RoF2` program
  applies the fade words, and what it does with the update's hit count, location and slot
  data, is a read still owed.
- Its spell book and gems (`rof2_spellbook`, 6.532): the memorize, swap and deletion messages go
  out unencoded, the server's own structs, and Titanium's readers read them with a 720-slot book.
  A bar refresh's slot is the server's casting slot, which Titanium's encoder renumbers, and it
  carries the reduction Titanium's encoder drops. The profile's book and gems 9 to 12 stay the
  profile's planned part.
- Its mana and endurance pools (`rof2_pools`, 6.538): the pool updates with their maxima and the
  group's and raid's percents, which the server sends SoD and later clients only, unencoded, and
  which give events of their own, since Titanium is sent nothing like them.
- Its doors, ground objects and weather (`rof2_world`, 6.539): the door table and the ground
  object have encoders of their own, and Titanium's readers take the door table by record length
  and size width; the door's move, the click and the weather go out unencoded. The door record's
  constants, the ground object's tilts and size, and the zone-in weather are reads still owed.
- Its rolls, assists, yells for help and effects (`rof2_socials`, 6.541): seven messages with no
  encoder for either generation, read by Titanium's readers under `RoF2`'s numbers. Whether the
  program reads the spell effect's last fields and plays the sound file as Titanium does is a
  read still owed.
- Its targets, charms, rewards, reuse timers and skill answers (`rof2_answers`, 6.544): eight
  messages with no encoder for either generation, read by Titanium's readers under `RoF2`'s
  numbers. Whether the program reads the pick pocket answer's skill word and the begging
  answer's first words is a read still owed.
- Its quest rewards, renames, new titles notice and banker's change (`rof2_notices`, 6.549):
  four messages with no encoder for either generation, read by Titanium's readers under
  `RoF2`'s numbers. Whether the program reads the reward's faction words and the rename's two
  words is a read still owed.
- Its corpse money and loot close, surname answer and titles (`rof2_loot_titles`, 6.552): five
  messages with no encoder for either generation, read by Titanium's readers under `RoF2`'s
  numbers, but for the Loot All marker that ends a SoD and later listing, which gives no event
  until the loot listing is read and blocks lifting validate. How the program shows that marker
  is a read still owed.
- Its coverage table (`coverage::rof2`, 6.508): a row for each message a `RoF2` stage reads,
  and nothing else, so the gap log tells every other message as unlisted. A test holds the
  rows to the stages' own opcodes in both directions.

Server-software checks follow the same rule. A comparison such as
`protocol == ServerProtocol::EqEmu` would silently answer "no" for a second `EQEmu` server type.
So these are exhaustive matches too, and the guard test covers `ServerProtocol` as well.
