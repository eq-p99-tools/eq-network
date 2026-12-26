# Quarm and TAKP: what each server's source says

[API contract](../../API-CONTRACT.md)

## Offers read from the servers' own source

A Mac server type may also list a feature from a read of that server's own
handlers at a named commit, never from another server's: the offer is
labelled "source-derived, not live" in its server type, its checklist row
stays open until a live row, and a live defect withdraws the offer on that
server first. Quarm's source is public (SecretsOTheP/EQMacEmu). Quarm offers
`Giving`, `Grouping`, `Listing` and `Translocate` this way, from its handlers
at fc75fcf (6.576). Its own refusals (self-found and challenge modes, Iksar
zones, GM checks) answer as its lines. A Quarm translocate is answered as on
TAKP, but Quarm sends no second offer after a yes: it moves the player with
its ordinary zone change.

What Quarm sends back on those four, from the same commit: its group packets
use the same layouts as TAKP's. Its trade cancel names who closed at +0 and
carries a fixed 1665 at +2, which is not read. It echoes the player's own
cancel back to them (with their own ID, or the NPC's on a give window), and
echoes the `EQMac` program's second cancel too; the window is already closed,
so the session withholds each echo and sends nothing more. On an NPC's give
window it sends an empty `OP_TradeReset` (0x1040) before the NPC's
acknowledgement and after a cancel; nothing reads it yet, so it is recorded
as the planned exchanges gap, never as an error.

TAKP offers `Looting` the same way, from its handlers at EQMacEmu/Server
44afcbf (6.577): the same 2-byte open and close, 12-byte item request, echo
before the checks and empty-cursor rule as Quarm's. Both servers end the loot
for an item request sooner than 10 ms after the last on the corpse
(`loot_cooldown_timer`), so the session never sends one sooner and refuses
one asked sooner. Delivery and coins stay with the inventory owner.

Quarm and TAKP offer `Who` and `FriendsWho` the same way, each from its own
handlers (6.583): the 140-byte `Who_All_Struct` of 16-bit fields, and the
friends' comma list ending in its only NUL (Quarm `strcpy`s it), with no name
past the 64 bytes the worlds read. The answer, `OP_WhoAllResponse` (0x0b20),
is read into the same `WorldEvent::WhoList`; when nobody matched, the zone
sends string 5029 instead, which reaches the host as chat. Its account name,
sent only to a game master, stays out of `WhoPlayer`'s `Debug`, and an answer
that doesn't read is a gap with no sample. One who or friends query is in
flight at a time: the next waits for the answer, the 5029 line or 5 seconds,
and comes at least a second after the last, a pace of the session's own (open
row 6.583a for the program's). One asked sooner is refused and may be asked
again. A plain `/who` stays the host's own list of the zone, as on Titanium
(open row 6.583b).

Quarm and TAKP offer `Rolling`, `Assisting` and `Splitting` the same way
(6.585), from handlers the two servers share at Quarm fc75fcf and TAKP 44afcbf.
- **Rolling.** A roll is Titanium's 8 bytes on the `EQMac` opcode (0xe741). Its
  `OP_RandomReply` (0x1640) is read into the same `WorldEvent::Roll`. The
  session sends ends of 0 to 32000, in order; that limit is ours, as P99's
  program sets it (open row 6.585b for the `EQMac` program's).
- **Assisting.** An assist is 2 bytes (0x0042). The server always answers on
  the same opcode, into `WorldEvent::Assisted`, with the assistee's target, or
  with the player's own spawn when there is none or the assistee stands past
  250. That spawn is passed on as named (open row 6.585a). Only one assist is
  in flight at a time, for up to 5 seconds, and another waits up to 10 more
  for the answer to one left unanswered.
- **Emotes and yells** go out in each server's own messages, from
  `Handle_OP_Emote` and `Handle_OP_YellForHelp`, not yet checked live.
- **Splitting.** `/split` is the 16-byte record on 0x3141, and `/autosplit` is
  appearance type 28. The profile's byte at 3348 says whether automatic
  splitting is on.
  - Like the program, the session takes the coins from the purse first.
  - A refusal sends its line (12328 or 13112, which arrives as
    `Message::SplitRefused`) and then four purse additions, platinum to
    copper, zeros included. The purse is known again only if each kind came
    back as asked.
  - A split that goes through takes the coins' worth from copper first and
    makes change upward without telling the client
    (`split::eqmac_take`). It then pays the share as the same four additions,
    so the purse becomes what the take left plus the share.
  - With fewer than four additions within 3 seconds, the purse is unknown.
    Quarm pays a self-found splitter nothing.
  - One split is in flight at a time; another asked before the answer is
    refused. The purse settles only if nothing else moved it during the
    wait, and is otherwise unknown.
  - What the `EQMac` program's purse shows after a split that made change is
    unread (open row 6.585d).

Titanium accepts a selected player or NPC corpse for summon and drag requests.
The server decides ownership, consent and movement permission.

A corpse request names the corpse as the server does, also when the session saw
the player die (`world::corpse_name`): `Name's corpse12`. `EQEmu`, TAKP and Quarm
find the corpse by that name and ignore any other without a word.

Quarm and TAKP offer `Corpses` the same way (6.591), from Quarm fc75fcf and TAKP
44afcbf.
- **Consent.** A consent is the name and its NUL on 0xb740. It toggles on
  these servers, and neither has a deny, so `CorpseCommand::Consent { given:
  false }` is refused (open row 6.591a). The answer on 0xd540 is the same
  161 bytes, read into `WorldEvent::Consent`, and only the player consented
  gets it.
- **`/corpse`** is `OP_GMSummon` (0xc540, 152 bytes). It is sent only for a
  player's corpse the session sees in the zone, and at most every 250 ms. A
  `/corpse` sooner than that is withheld without a refusal. That floor is ours
  (open row 6.591c), and the Mac program's `/corpse` opcode is open row
  6.591b.
- **`/corpsedrag`** is 152 bytes on 0x1441.
- **`/corpsedrop`** is offered on Quarm alone, on its own opcode (0x1337 on its
  wire): one byte drops all corpses, and the 152-byte record drops one. TAKP
  refuses it.
- **Refusals.** The local refusals of a consent cite no string numbers here.

Quarm and TAKP offer `Pets` the same way (6.595), from both servers' identical
`Handle_OP_PetCommands` and `zone/pets.h` at Quarm fc75fcf and TAKP 44afcbf.
- **Commands.** Each is the 8-byte command and target on 0x4542, with
  Titanium's numbers. Taunt on (13), no cast (18) and focus (19) fall to the
  servers' default and are refused locally. Hold and feign go as asked, and
  the server decides by the player's AAs.
- **Ownership.** A spawn's owner comes from its record's `petOwnerId` (+18)
  in the zone's spawn list and in a new spawn, and from charm.
- **Quarm alone** refuses every command but get lost while the player is
  invisible or hidden, in the pet's own words.
- **Pace.** None (open row 6.595a).

Quarm and TAKP offer `Resurrection` and `Sacrifice` the same way (6.596), from
`Handle_OP_RezzAnswer` and `Handle_OP_Sacrifice` at Quarm fc75fcf and TAKP
44afcbf.
- **Resurrection.** The offer (0x2a41) and the answer (0x9b41) are
  Titanium's 228-byte `Resurrect_Struct`, with no instance. The answer is the
  offer byte for byte, with only the choice set: Quarm takes the zone and place
  from it. Quarm moves the player itself on a yes.
- **TAKP's completion.** TAKP sends its kept offer again with the answer 1
  (0xec41), and the client moves itself. The session follows it only for the
  offer it accepted in this admission, at the same zone and place, as a
  solicited transfer with reason 9 and heading 0 (inferred). Anything else is
  recorded as a gap. TAKP's rez effect, which the `EQMac` program applies
  itself, is not shown (open row 6.596b).
- **Time limit.** A question stays open an hour, then the session declines it
  (inferred, open row 6.596a).
- **Sacrifice.** The 12-byte offer is returned with only the answer set (1 or
  0), on the player's word alone. The Mac program's no is inferred as 0 (open
  row 6.596c).

Quarm and TAKP offer `Training` the same way (6.597), from the identical
`Client::OPGMTraining`, `OPGMTrainSkill` and `OPGMEndTraining` at Quarm
fc75fcf and TAKP 44afcbf.
- **Packets.**
  - Open and answer (0x9c40): 244 bytes, the guildmaster's and player's 16-bit
    spawns. The answer adds each skill's most as a 16-bit value, the price
    scale (f32 at +204), `success` (+208) and 32 language flags.
  - Practice (0x4041): Titanium's 12 bytes with the player's spawn at +2.
  - Goodbye (0x9d40): 4 bytes.
- **Results.** A practice is answered by `OP_SkillUpdate2` (0xbe41), read as
  the player's skill only when it names their spawn.
- **Cost and points.** The server takes the cost and a point without a word.
  - The cost is the cube of the value over 10, times the price scale, times
    0.0099999998, cut to a whole number. A new skill (254) costs nothing.
  - The session projects the purse as the server's copper-first take, or
    leaves it uncertain.
  - Points come from the profile (+156), and each level adds 5.
- **Languages** follow the `EQMac` program (0x47ea1f, 0x4efc95, 0x4ef6c7;
  read 6.597). Both servers accept any language 0 to 25, check no race,
  class or coins, take the server's cost and a point silently and answer
  with only string 449 (`IncreaseLanguageSkill`), so the program's gate is
  the only one.
  - The host hands in the program's minimum-level table as
    `ClientConfig::installed_language_levels`, read from the installed
    program and checked by `LanguageLevels::checked`. Without it, language
    training stays shut.
  - The offer lists only the languages the player already speaks, each to
    the guildmaster's byte for it.
  - A practice runs the gate in the program's order, each refusal a
    `training::TrainingAnswer::Refused` with the program's line and nothing sent: too young
    for the table (0x327c), no points (0x327d), mastered at 100 (0x327e,
    naming the language's number), at the guildmaster's limit (0x327f),
    then short of the program's figure in coins (0x2f21, naming the
    guildmaster).
  - A sent practice is resolved at once, as the program does:
    `Trained { skill: 100 + n, value: from + 1, cost }`, with the server's
    figure as the cost, a point spent and the purse paid. This is a
    prediction; the next profile replaces it either way.
- **Caps.** An offer's caps are each skill's most at the server's top level,
  not at the player's level, so a host shows a larger number than the player
  can reach now. A practice at the player's current most is refused with the
  value repeated, which closes it with no spend.
- **Unanswered.** The server takes the cost and the point without a word, so
  those of a practice left unanswered for 5 s are kept back from other
  practices for 10 s more. An answer until then is still the practice's;
  without one the practice was refused, and nothing was spent. An untrained
  skill the player's level has not reached is likely dropped without an
  answer (`MaxSkill` 0); the `EQMac` program would not ask (open row 6.597d).

Quarm and TAKP offer `Tradeskills` and `WorldContainers` (6.598), from
`Object::HandleCombine`, `Object::HandleClick` and
`Handle_OP_ClickObjectAction` at Quarm fc75fcf and TAKP 44afcbf.
- **Combine (0x0541).** 32 bytes (`Combine_Struct`). Both servers read only
  the container's slot, a 16-bit value at +4: 1000 for the open world
  container, else the pack slot. The other fields are left zero; what the
  `EQMac` program writes there is unread (open row 6.598a). The answer is
  always empty.
- **Open (0xd740).** The click is the 8-byte `OP_ClickObject`. The 20-byte
  answer carries the player, the container, `open` (0 when another player
  uses it), the type at +10, 10 places at +12 and the icon at +16. An answer
  with `open` 0 holds nothing. The items arrive as `OP_ObjectItemPacket`
  (0xfb40) at places 0 to 9, which moves name 4000 to 4009.
- **Close.** The session repeats the answer with `open` cleared. Both servers
  answer with an empty `OP_ClickObjectAction` (`Message::ContainerReleased`).
  Unlike `EQEmu`, neither returns the container's items: they stay in it,
  and its places leave the view. The session closes the container when the
  player dies, as neither server does before the player leaves the zone
  (inferred, open row 6.598d).
- **Combine results.** In a world container, `OP_ClearObject` (8 bytes,
  `Clear` 1) comes before the reset; in a carried kit each component is
  deleted with `OP_MoveItem`, and a recipe that replaces its kit deletes the
  kit too. Refusals for class, race or (Quarm only) era send a line and no
  reset. The session frees the player after 10 s, by time alone (open row
  6.598c), as it does on every server, and refuses another combine for 10 s
  after that.
- **Moves.** Into a world container only whole from the cursor, and out only
  onto the empty cursor. Quarm refuses other world moves as a possible hack;
  TAKP accepts them, so this stricter rule holds on both. A cursor item over
  a different one in a place swaps, as both servers do; the same stack is
  refused rather than predicted, because both servers move it whole.
- **Lore.** A pickup the server refuses with a delete of its destination and
  the duplicate-lore line leaves the item in its place, on every server.

TAKP's and Quarm's boat control is read but not offered (6.602), from the
identical `Handle_OP_BoardBoat`, `Handle_OP_LeaveBoat` and
`Handle_OP_ControlBoat` at Quarm fc75fcf and TAKP 44afcbf.
- **Control (0x2641).** 4 bytes: the boat's 16-bit spawn, 1 to take or 0 to
  give up, and a byte the servers only echo (sent as zero, open row 6.602b).
  A grant or a release is echoed; a take while another player steers is
  refused with the `IN_USE` line and no echo, so the take's wait runs out and
  the session gives it up. Leaving the boat, a zone offer and the player's
  death each give control back.
- **Not offered.** `BoatControl` stays off on both server types: read 9c
  found no boat steering in the `EQMac` program (its controlled spawn is a
  horse). `BoatRiding` stays off until an attended first ride on each
  server; the offer is its own change.
- **Board and leave (built, not offered; 6.618).** The `EQMac` program's
  frame routine (TAKP `eqgame.exe` 0x4c131d, read 9a) sends `OP_BoardBoat`
  (the program's 0x41bb; 0xbb41 in this crate's byte order, as Quarm's
  table lists it) reliable on the first frame its vehicle pointer is set,
  with the boat's name, its NUL and three record bytes, and an empty
  `OP_LeaveBoat` (0x41bc; 0xbc41 here) unreliable once two frames in a row
  have none.
  `boats::riders::{eqmac_board, eqmac_leave}` encode them, sending the
  three bytes as zero (inferred, as on Titanium). The riders feature
  checks for them on each accepted motion sample on the Mac era, where
  Titanium uses its 1 s tick. Samples standing in for the program's frames
  is inferred.
- **Arrival (built, not offered; 6.641).** With a boat named in the
  profile, the `EQMac` program finds that spawn by name and stands the
  player at the profile's position, linked to the boat (TAKP `eqgame.exe`
  0x53df6e, read 9c). Both servers write that position as a world point: a
  zone line's target, the safe point, or the boat's own place (`SendToBoat`
  and zoning; source-derived). So the riders feature takes the profile's
  position as a world point, publishes `Arrival::Aboard` with it in the
  boat's frame as the boat stands at the arrival, and accepts the host's
  placement at the first try only: Titanium's second try has no Mac read.
  With the boat not in, it sends nothing (no 0x3710), publishes
  `Arrival::Waiting`, looks for the boat again on each tick and holds the
  player aboard once it comes in; after 60 s it uses the zone's safe point.
  The bound and the safe point are inferred from Titanium. A Mac rider
  crosses the zone line standing on the deck; there is no carry-on
  transfer. In Timorous Deep and Firiona Vie the servers blank the name and
  place the rider themselves, so that arrival is an ordinary one.
- **Profile.** The Mac profile's `boat` (+3256, 32 bytes) arrives as
  `Message::VehicleName`, last among the profile's messages. Both servers
  keep it across zones and clear it on `OP_LeaveBoat` and in a zone without
  boats.
- **Casting aboard.** Both servers interrupt every cast while the profile
  names a boat (`Handle_OP_CastSpell`). Whether the `EQMac` program refuses
  first is unread (open row 9c).

