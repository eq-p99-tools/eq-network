# The rules of each server

What differs between the servers a player can log in to, beyond the packets each client generation
speaks and the features each server type offers (the README's table). A test prints the table from
the code and fails when the two differ.

<!-- rules -->
| Rule | Question | P99 | EQEmu | TAKP | Quarm |
| --- | --- | --- | --- | --- | --- |
| `worlds` | Which worlds of the login server's list the player is shown | `StartingWith(["project 1999", "an interesting"])` | `Every` | `Every` | `Every` |
| `creation` | Which characters can be created | `Classic` | `Titanium` | `EqMac` | `EqMac` |
| `deletion` | How a character is deleted | `Titanium` | `Titanium` | `EqMac` | `EqMac` |
| `start_choice` | Whether the start zone is chosen right after creation | yes | yes | no | no |
| `character_preview` | Whether the character list carries each character's look | yes | yes | yes | yes |
| `saved_heading_turn` | A full turn in a saved profile's headings | `256.0` | `512.0` | `512.0` | `512.0` |
| `system_info` | Whether the client reports the player's machine | yes | no | no | no |
| `list_polls` | Whether the player can opt in to confirmation of list checks after any required input | yes | no | no | no |
| `item_lists` | Whether the player can use item lists | yes | no | no | no |
| `spell_tables` | Where spell definitions come from | `Project1999` | `Installed` | `Installed` | `Installed` |
| `spell_deletion` | Whether a spell can be deleted from the spellbook | no | yes | yes | yes |
| `report_meditation` | Whether the spellbook reports changes in meditation | yes | no | no | no |
| `gameplay_departures` | Whether options the original client lacks are offered | yes | yes | yes | yes |
| `event_saves` | Whether the client asks for a save after certain events | yes | yes | no | no |
| `peer_close` | What a close without a reason means | `CampDone` | `Failure` | `Failure` | `Failure` |
| `held_until_close` | Whether an account stays taken after a logout until the zone closes | no | no | yes | yes |
| `same_zone_line` | Whether a zone line inside the zone moves the player locally | yes | yes | no | no |
| `same_zone_bind_reply` | The zone number that stands for this zone when a bind move is approved | none | none | none | `185` |
| `bind_offer_means_death` | Whether an unasked move to the bind point says the player died | no | no | no | yes |
| `spell_landing_flag` | The effect flag that says a spell landed | `4` | `4` | `0` | `0` |
| `considers_by_level` | Whether an NPC's consider color is worked out from its level | no | no | no | no |
| `chat_link_growth` | How much the server grows an item link in chat | none | `LinkExpansion { per_link: 11, limit: 4095 }` | none | none |
| `eqmac_item_records` | What says an item in the Mac client's packets stacks | `Takp` | `Takp` | `Takp` | `Quarm` |
| `inventory_moves` | Where items may go, and what silence after a move means | `EqEmu` | `EqEmu` | `Takp` | `Quarm` |
| `hungry_at` | At how much food or drink the client eats or drinks by itself | `3000` | `3000` | `2999` | `2999` |
| `coin_split` | Whether a split of coins is answered | `Silent` | `Silent` | `Answered` | `Answered` |
| `loot_empty_cursor` | Whether looting needs an empty cursor | yes | yes | yes | yes |
| `loot_item_pace` | The least time between two item requests on a corpse | `10ms` | `10ms` | `10ms` | `10ms` |
| `station_items` | Which items may go into a world container | `Ordinary` | `All` | `All` | `All` |
| `combine_clear` | When a combine clears its container | `AfterReset` | `AfterReset` | `BeforeReset` | `BeforeReset` |
| `ranged_rank` | What a ranged attack needs to know of the skill | `ReportedRank` | `ServerCap` | none | none |
| `bandage_stock` | Whether the inventory waits for the bandage to leave it | `Followed` | `Unwatched` | `Unwatched` | `Unwatched` |
| `knight_reuse` | How long Lay on Hands and Harm Touch take to come back | `4320s` | `4300s` | none | none |
| `disciplines_by_name` | Whether a typed discipline is picked by name from the spell file | yes | no | no | no |
| `luclin_port_begins` | Whether the server renames the start of some Luclin port spells | no | no | yes | no |
| `buff_cancel` | What cancels a buff | `FadeThenClear` | `OneRecord` | `MacRecord` | `MacRecord` |
| `skill_training` | When a practice is paid for | `AtPress` | `OnSkillUp` | `OnSkillUpMac` | `OnSkillUpMac` |
| `own_death_report` | The hit points at which the client reports its own death | none | none | `-11` | none |
| `corpse_consent` | What a second consent does | `GivenAndTaken` | `GivenAndTaken` | `Toggles` | `Toggles` |
| `corpse_drop` | Whether a dragged corpse can be dropped | yes | yes | no | yes |
| `corpse_summon_pace` | The least time between two corpse summons | none | none | `250ms` | `250ms` |
| `resurrection_question` | Which resurrection offers are shown | `Addressed` | `Any` | `Any` | `Any` |
| `resurrection_yes` | Who moves the player after a yes to a resurrection | `ServerMoves` | `ServerMoves` | `ClientFollows` | `ClientFollows` |
| `resurrection_wait` | How long a resurrection offer waits | `300s` | `300s` | `3600s` | `3600s` |
| `translocate_question` | Which translocate offers are shown | `Addressed` | `Any` | `Any` | `Any` |
| `translocate_yes` | Who moves the player after a yes to a translocate | `ClientFollows` | `ServerMoves` | `ServerMoves` | `ServerMoves` |
| `translocate_wait` | How long a translocate offer waits | `300s` | `300s` | `3600s` | `3600s` |
| `sacrifice_wait` | How long a sacrifice offer waits | none | `3600s` | `3600s` | `3600s` |
| `assist_answer` | How the answer to an assist is taken | `Guarded` | `Applied` | `OneAtATime` | `OneAtATime` |
| `roll_ends` | Which ends a roll may have | `UpTo32000` | `Open` | `UpTo32000` | `UpTo32000` |
| `emote_text` | How an emote's text is sent | `Escaped` | `AsTyped` | `AsTyped` | `AsTyped` |
| `surname_limits` | What the client checks of a surname before asking | none | none | `SurnameLimits { level: 20, longest: 19 }` | `SurnameLimits { level: 20, longest: 19 }` |
| `anonymity_change` | When a change of anonymity counts | `WhenReported` | `AtOnce` | `AtOnce` | `AtOnce` |
| `group_requests` | How group requests are sent | `Native` | `Stock` | `Stock` | `Stock` |
| `pet_orders` | Which pet orders are taken | `Classic` | `Expanded` | `EqMac` | `EqMac` |
| `gem_press` | When a spell gem may be pressed again | `WithinCastTime` | `WhenRefreshed` | `WhenRefreshed` | `WhenRefreshed` |
<!-- end of rules -->

## What each rule rests on

A rule rests on the server's own source, on the client program that decides it, on something watched
on that server, or on the project owner's decision. "Assumed" marks a rule taken from another server
or guessed and not checked on this one. "Not used" marks one nothing asks for there. The rules live in
`eq-network-game/src/server_rules/`, a file for each server.

<!-- evidence -->

### P99

| Rule | Rests on | Evidence |
| --- | --- | --- |
| `worlds` | owner's decision | the login server lists other servers' worlds too, which this client can't play on |
| `creation` | assumed | the classic era's races and classes, in the Titanium program's packets |
| `deletion` | client program | the Titanium program's request with the character's name |
| `start_choice` | assumed | as on EQEmu |
| `character_preview` | watched there | recorded lists agree with the profiles and spawns that followed, worn looks and tints too |
| `saved_heading_turn` | watched there | a recorded profile agrees with the position that followed only on this scale |
| `system_info` | watched there | the original client sends the report once a week |
| `list_polls` | owner's decision | the player may choose confirmation of list checks after any required input |
| `item_lists` | client program | the player requests a list, chooses whether to join and answers presence checks |
| `spell_tables` | watched there | recorded registrations and replays; the order of a replay's two numbers is inferred |
| `spell_deletion` | watched there | the official client could move a spell there but not delete one, 2026-10-03 |
| `report_meditation` | owner's decision | report the player's Meditate choice on Project 1999 |
| `gameplay_departures` | owner's decision | offered on every server while they are being tested |
| `event_saves` | assumed | as on EQEmu; the Titanium program sends them |
| `peer_close` | watched there | a finished camp ends in a close with no reason |
| `held_until_close` | not used | the close itself ends a camp there |
| `same_zone_line` | client program | the Titanium program moves the player itself (0x48aaa6) |
| `same_zone_bind_reply` | assumed | as on EQEmu |
| `bind_offer_means_death` | assumed | as on EQEmu |
| `spell_landing_flag` | assumed | as on EQEmu |
| `considers_by_level` | assumed | as on EQEmu: the reply carries the color |
| `chat_link_growth` | not used | how its chat handler treats a link is not known, so nothing is held back |
| `eqmac_item_records` | not used | only EQMac items are read by it |
| `inventory_moves` | assumed | as on EQEmu |
| `hungry_at` | assumed | as on EQEmu |
| `coin_split` | assumed | as on EQEmu |
| `loot_empty_cursor` | assumed | as on EQEmu |
| `loot_item_pace` | assumed | as on EQEmu |
| `station_items` | assumed | stricter than EQEmu until a combine in a station is seen there |
| `combine_clear` | assumed | as on EQEmu |
| `ranged_rank` | assumed | whether a first use at rank zero is allowed there is not known, so none is sent |
| `bandage_stock` | assumed | stricter than EQEmu until a bandage is seen to leave the inventory there |
| `knight_reuse` | assumed | once in a game day, as the classic abilities were (6.399) |
| `disciplines_by_name` | assumed | the first spell of the name that costs no mana, cast on oneself; not yet watched there |
| `luclin_port_begins` | assumed | as on EQEmu |
| `buff_cancel` | client program | the Titanium program sends both; what the server makes of them is not checked |
| `skill_training` | client program | the Titanium program pays at the press (0x56b48e) |
| `own_death_report` | not used | the session makes no such report there |
| `corpse_consent` | assumed | as on EQEmu |
| `corpse_drop` | assumed | as on EQEmu |
| `corpse_summon_pace` | assumed | as on EQEmu |
| `resurrection_question` | assumed | stricter than EQEmu until an offer is seen there |
| `resurrection_yes` | assumed | as on EQEmu |
| `resurrection_wait` | client program | the Titanium program's dialog (0x459b61, 0x547f0a) |
| `translocate_question` | assumed | stricter than EQEmu until an offer is seen there |
| `translocate_yes` | assumed | from the Titanium program, which takes a completion; whether one comes is not checked |
| `translocate_wait` | client program | the Titanium program's dialog (0x4561bd, 0x547f0a) |
| `sacrifice_wait` | not used | sacrifice offers are not taken there |
| `assist_answer` | assumed | stricter than EQEmu until an answer is seen there |
| `roll_ends` | client program | the Titanium program's random command (0x4669ab) |
| `emote_text` | assumed | from the escapes of ordinary chat there; whether an emote takes them is not checked |
| `surname_limits` | assumed | as on EQEmu |
| `anonymity_change` | client program | the Titanium program's slash commands (0x472546, 0x46a302) |
| `group_requests` | client program | the Titanium program's senders (0x49d3cc, 0x49d654, 0x49d7b6, 0x49d8bd) |
| `pet_orders` | assumed | the classic orders; whether hold, feign, no cast and focus work there is not checked |
| `gem_press` | assumed | a press goes out early; whether the server always takes it is not checked |

### EQEmu

| Rule | Rests on | Evidence |
| --- | --- | --- |
| `worlds` | owner's decision | the player picks any world listed that is not named as another server's |
| `creation` | client program | the Titanium program's own choices, Frogloks and Berserkers among them |
| `deletion` | client program | the Titanium program's request with the character's name |
| `start_choice` | server source | the world expects the choice before the new character enters |
| `character_preview` | server source | world/worlddb.cpp GetCharSelectInfo fills the worn looks |
| `saved_heading_turn` | server source | the saved profile keeps the 512-unit heading |
| `system_info` | not used | the Titanium program can send it, but it was never watched leaving for a stock server |
| `list_polls` | not used | only Project 1999 offers item list checks |
| `item_lists` | not used | only P99 is known to send list notices |
| `spell_tables` | server source | a stock server sends no spell definitions |
| `spell_deletion` | server source | Client::Handle_OP_DeleteSpell |
| `report_meditation` | owner's decision | offer the meditation report only on Project 1999 |
| `gameplay_departures` | owner's decision | offered on every server while they are being tested |
| `event_saves` | server source | zone/client_packet.cpp saves on any OP_Save |
| `peer_close` | server source | the server answers a logout, and that reply ends the camp |
| `held_until_close` | server source | world/client.cpp HandleSendLoginInfoPacket lets the account in at once |
| `same_zone_line` | client program | the Titanium program moves the player itself (0x48aaa6) |
| `same_zone_bind_reply` | assumed | no other number was ever read or seen |
| `bind_offer_means_death` | assumed | a death is named by its own packet; what else moves a player home is not read |
| `spell_landing_flag` | server source | Mob::SpellOnTarget sends 4 for each target it lands on |
| `considers_by_level` | server source | the reply carries the color |
| `chat_link_growth` | server source | TitaniumToServerSayLink grows each link, and ChannelMessageReceived has a 4,096-byte buffer |
| `eqmac_item_records` | not used | only EQMac items are read by it |
| `inventory_moves` | server source | Client::SwapItem |
| `hungry_at` | server source | Client::Hungry |
| `coin_split` | server source | Client::Handle_OP_Split and Group::SplitMoney |
| `loot_empty_cursor` | server source | the rule Character:CheckCursorEmptyWhenLooting defaults to true; Corpse::LootCorpseItem ends the loot |
| `loot_item_pace` | server source | zone/corpse.cpp m_loot_cooldown_timer; Corpse::LootCorpseItem ends the loot for one sooner |
| `station_items` | server source | Object::HandleCombine takes what the container holds |
| `combine_clear` | server source | Object::HandleCombine |
| `ranged_rank` | server source | the server checks the skill's cap for the class and level |
| `bandage_stock` | assumed | the server's own inventory updates are taken to be enough |
| `knight_reuse` | server source | common/features.h LayOnHandsReuseTime and HarmTouchReuseTime |
| `disciplines_by_name` | server source | Client::SendDisciplineUpdate lists the ones the player knows |
| `luclin_port_begins` | assumed | no renamed start was ever seen |
| `buff_cancel` | server source | Client::Handle_OP_Buff |
| `skill_training` | server source | Client::OPGMTrainSkill |
| `own_death_report` | not used | the session makes no such report there |
| `corpse_consent` | server source | Client::Handle_OP_Consent |
| `corpse_drop` | server source | Client::Handle_OP_CorpseDrop |
| `corpse_summon_pace` | server source | Client::Handle_OP_GMSummon |
| `resurrection_question` | assumed | every offer read so far named the player |
| `resurrection_yes` | server source | Client::Handle_OP_RezzAnswer |
| `resurrection_wait` | client program | the Titanium program's dialog (0x459b61, 0x547f0a) |
| `translocate_question` | assumed | every offer read so far named the player |
| `translocate_yes` | server source | Client::Handle_OP_Translocate |
| `translocate_wait` | client program | the Titanium program's dialog (0x4561bd, 0x547f0a) |
| `sacrifice_wait` | client program | the Titanium program's dialog (0x453062) |
| `assist_answer` | watched there | checked on a local server with two characters |
| `roll_ends` | watched there | checked on a local server with two characters |
| `emote_text` | watched there | checked on a local server with two characters |
| `surname_limits` | server source | Client::Handle_OP_Surname answers every refusal itself |
| `anonymity_change` | watched there | checked on a local server with two characters |
| `group_requests` | watched there | checked on a local server with two characters |
| `pet_orders` | server source | Client::Handle_OP_PetCommands |
| `gem_press` | client program | the Titanium program's own gem clocks |

### TAKP

| Rule | Rests on | Evidence |
| --- | --- | --- |
| `worlds` | owner's decision | the player picks any world listed that is not named as another server's |
| `creation` | client program | the EQMac program's own choices, through Luclin |
| `deletion` | client program | the EQMac program's request with the character's name |
| `start_choice` | client program | the EQMac program's creation request already names the start zone |
| `character_preview` | server source | world/worlddb.cpp GetCharSelectInfo fills look, level and zone |
| `saved_heading_turn` | not used | the EQMac admission does not scale the profile's heading |
| `system_info` | not used | never seen from the EQMac program |
| `list_polls` | not used | only Project 1999 offers item list checks |
| `item_lists` | not used | only P99 is known to send list notices |
| `spell_tables` | server source | the server sends no spell definitions |
| `spell_deletion` | server source | Client::Handle_OP_DeleteSpell |
| `report_meditation` | owner's decision | offer the meditation report only on Project 1999 |
| `gameplay_departures` | owner's decision | offered on every server while they are being tested |
| `event_saves` | not used | whether the EQMac program saves on events is not read |
| `peer_close` | server source | the server answers a logout, and that reply ends the camp |
| `held_until_close` | server source | Client::Logout answers, then FinishDisconnect saves, tells the world and closes; the world refuses until told |
| `same_zone_line` | not used | what the EQMac program does there is not read, so it is refused |
| `same_zone_bind_reply` | assumed | not read; Quarm's stand-in was read in its own source only |
| `bind_offer_means_death` | assumed | not read; a death packet is waited for |
| `spell_landing_flag` | server source | zone/spells.cpp sends 0 to everyone near as a spell lands, before its last checks |
| `considers_by_level` | server source | the reply carries the color |
| `chat_link_growth` | not used | how its chat handler treats a link is not read |
| `eqmac_item_records` | server source | the item's type and charges say whether it stacks |
| `inventory_moves` | server source | ItemInstance::IsSlotAllowed, and Client::SwapItemResync disconnects after a refused move |
| `hungry_at` | server source | Client::Hungry, whose comment has its client eat below 3000 |
| `coin_split` | server source | Client::Handle_OP_Split: a refusal's line, then four additions to the purse |
| `loot_empty_cursor` | server source | the rule CheckCursorEmptyWhenLooting defaults to true |
| `loot_item_pace` | server source | zone/corpse.cpp loot_cooldown_timer; Corpse::LootCorpseItem ends the loot for one sooner |
| `station_items` | server source | Object::HandleCombine takes what the container holds |
| `combine_clear` | server source | Object::HandleCombine sends the clear and then the reset |
| `ranged_rank` | not used | ranged attacks are not offered there yet |
| `bandage_stock` | assumed | the server's own inventory updates are taken to be enough |
| `knight_reuse` | not used | the session has no such timer there |
| `disciplines_by_name` | server source | Client::Handle_OP_Discipline takes a number for the class, and no list is sent |
| `luclin_port_begins` | server source | Mob::DoCastSpell reports them as 2935 |
| `buff_cancel` | server source | Client::Handle_OP_Buff |
| `skill_training` | server source | Client::OPGMTraining and Client::OPGMTrainSkill |
| `own_death_report` | server source | zone/attack.cpp Mob::HasDied takes below -10 as dead; no report goes out yet |
| `corpse_consent` | server source | Client::Handle_OP_Consent |
| `corpse_drop` | server source | the server has no such request |
| `corpse_summon_pace` | assumed | this client's own pace (6.591c) |
| `resurrection_question` | assumed | every offer read so far named the player |
| `resurrection_yes` | server source | Client::Handle_OP_RezzAnswer sends its kept offer again on OP_RezzComplete |
| `resurrection_wait` | server source | PendingConfirmationTimeoutMs, an hour for the dialog |
| `translocate_question` | assumed | every offer read so far named the player |
| `translocate_yes` | server source | Client::Handle_OP_Translocate sends the offer back, which is read as the server's move |
| `translocate_wait` | server source | PendingConfirmationTimeoutMs, an hour for the dialog |
| `sacrifice_wait` | server source | PendingConfirmationTimeoutMs, an hour for the dialog |
| `assist_answer` | assumed | this client's own pace; the Mac program's is not read (6.585c) |
| `roll_ends` | assumed | this client's own bounds; the Mac program's are not read (6.585b) |
| `emote_text` | server source | Client::Handle_OP_Emote |
| `surname_limits` | server source | Client::Handle_OP_Surname refuses the rest, and says the client does so first |
| `anonymity_change` | server source | Client::Handle_OP_SpawnAppearance |
| `group_requests` | watched there | checked on a local server with two characters |
| `pet_orders` | server source | Handle_OP_PetCommands and zone/pets.h |
| `gem_press` | assumed | this client's own clocks; the Mac program's are not read |

### Quarm

| Rule | Rests on | Evidence |
| --- | --- | --- |
| `worlds` | owner's decision | the player picks any world listed that is not named as another server's |
| `creation` | client program | the EQMac program's own choices, through Luclin |
| `deletion` | client program | the EQMac program's request with the character's name |
| `start_choice` | client program | the EQMac program's creation request already names the start zone |
| `character_preview` | server source | GetCharSelectInfo fills look, level and zone |
| `saved_heading_turn` | not used | the EQMac admission does not scale the profile's heading |
| `system_info` | not used | never seen from the EQMac program |
| `list_polls` | not used | only Project 1999 offers item list checks |
| `item_lists` | not used | only P99 is known to send list notices |
| `spell_tables` | server source | the server sends no spell definitions |
| `spell_deletion` | server source | Client::Handle_OP_DeleteSpell |
| `report_meditation` | owner's decision | offer the meditation report only on Project 1999 |
| `gameplay_departures` | owner's decision | offered on every server while they are being tested |
| `event_saves` | not used | whether the EQMac program saves on events is not read |
| `peer_close` | server source | the server answers a logout, and that reply ends the camp |
| `held_until_close` | server source | Handle_OP_Logout answers, then ~Client tells the world, saves and closes; the world refuses until told |
| `same_zone_line` | not used | what the EQMac program does there is not read, so it is refused |
| `same_zone_bind_reply` | server source | zone/worldserver.cpp puts zone 185 in the approval of a bind move within the zone |
| `bind_offer_means_death` | server source | its only unasked move to the bind point is the one a death makes |
| `spell_landing_flag` | assumed | as on TAKP, whose server this one comes from |
| `considers_by_level` | server source | the reply carries the color |
| `chat_link_growth` | not used | how its chat handler treats a link is not read |
| `eqmac_item_records` | server source | byte 276 of the item says whether it stacks |
| `inventory_moves` | server source | its own SwapItem checks |
| `hungry_at` | assumed | as on TAKP |
| `coin_split` | server source | Client::Handle_OP_Split: a refusal's line, then four additions to the purse |
| `loot_empty_cursor` | server source | the rule CheckCursorEmptyWhenLooting defaults to true |
| `loot_item_pace` | server source | zone/corpse.cpp loot_cooldown_timer; Corpse::LootCorpseItem ends the loot for one sooner |
| `station_items` | server source | Object::HandleCombine takes what the container holds |
| `combine_clear` | server source | Object::HandleCombine sends the clear and then the reset |
| `ranged_rank` | not used | ranged attacks are not offered there yet |
| `bandage_stock` | assumed | the server's own inventory updates are taken to be enough |
| `knight_reuse` | not used | the session has no such timer there |
| `disciplines_by_name` | server source | Client::Handle_OP_Discipline takes a number for the class, and no list is sent |
| `luclin_port_begins` | assumed | not read there, though TAKP's server does it |
| `buff_cancel` | server source | Client::Handle_OP_Buff |
| `skill_training` | server source | Client::OPGMTraining and Client::OPGMTrainSkill |
| `own_death_report` | not used | whether it leaves deaths to the client is not read |
| `corpse_consent` | server source | Client::Handle_OP_Consent |
| `corpse_drop` | server source | the server's own opcode 0x1337 |
| `corpse_summon_pace` | assumed | this client's own pace (6.591c) |
| `resurrection_question` | assumed | every offer read so far named the player |
| `resurrection_yes` | assumed | Client::Handle_OP_RezzAnswer moves the player itself; a completion is followed if one comes |
| `resurrection_wait` | assumed | TAKP's hour; the server keeps an offer with no limit (6.596a) |
| `translocate_question` | assumed | every offer read so far named the player |
| `translocate_yes` | server source | Client::Handle_OP_Translocate |
| `translocate_wait` | assumed | TAKP's hour; the server's own limit is none |
| `sacrifice_wait` | assumed | TAKP's hour |
| `assist_answer` | assumed | this client's own pace; the Mac program's is not read (6.585c) |
| `roll_ends` | assumed | this client's own bounds; the Mac program's are not read (6.585b) |
| `emote_text` | server source | Client::Handle_OP_Emote |
| `surname_limits` | server source | Client::Handle_OP_Surname refuses the rest, and says the client does so first |
| `anonymity_change` | server source | Client::Handle_OP_SpawnAppearance |
| `group_requests` | server source | Client::Handle_OP_GroupInvite2 and its neighbours |
| `pet_orders` | server source | Handle_OP_PetCommands and zone/pets.h |
| `gem_press` | assumed | this client's own clocks; the Mac program's are not read |

<!-- end of evidence -->
