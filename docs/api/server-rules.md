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
| `list_polls` | Whether a list notice may be answered | yes | no | no | no |
| `spell_tables` | Where spell definitions come from | `Project1999` | `Installed` | `Installed` | `Installed` |
| `gameplay_departures` | Whether options the original client lacks are offered | yes | yes | yes | yes |
| `event_saves` | Whether the client asks for a save after certain events | yes | yes | no | no |
| `peer_close` | What a close without a reason means | `CampDone` | `Failure` | `Failure` | `Failure` |
| `same_zone_line` | Whether a zone line inside the zone moves the player locally | yes | yes | no | no |
| `same_zone_bind_reply` | The zone number that stands for this zone when a bind move is approved | none | none | none | `185` |
| `bind_offer_means_death` | Whether an unasked move to the bind point says the player died | no | no | no | yes |
| `spell_landing_flag` | The effect flag that says a spell landed | `4` | `4` | `0` | `0` |
| `considers_by_level` | Whether an NPC's consider color is worked out from its level | no | no | no | no |
| `chat_link_growth` | How much the server grows an item link in chat | none | `LinkExpansion { per_link: 11, limit: 4095 }` | none | none |
| `eqmac_item_records` | What says an EQMac item stacks | `Takp` | `Takp` | `Takp` | `Quarm` |
| `inventory_moves` | Where items may go, and what silence after a move means | `EqEmu` | `EqEmu` | `Takp` | `Quarm` |
| `coin_split` | Whether a split of coins is answered | `Silent` | `Silent` | `Answered` | `Answered` |
| `loot_empty_cursor` | Whether looting needs an empty cursor | no | no | yes | yes |
| `loot_item_pace` | The least time between two item requests on a corpse | none | none | `10ms` | `10ms` |
| `station_items` | Which items may go into a world container | `Ordinary` | `All` | `All` | `All` |
| `combine_clear` | When a combine clears its container | `AfterReset` | `AfterReset` | `BeforeReset` | `BeforeReset` |
| `ranged_rank` | What a ranged attack needs to know of the skill | `ReportedRank` | `ServerCap` | none | none |
| `bandage_stock` | Whether the inventory waits for the bandage to leave it | `Followed` | `Unwatched` | `Unwatched` | `Unwatched` |
| `knight_reuse` | How long Lay on Hands and Harm Touch take to come back | `4320s` | `4300s` | none | none |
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
<!-- end of rules -->
