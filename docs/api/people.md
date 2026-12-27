# Chat, groups and other people

[API contract](../../API-CONTRACT.md)

- [Admission-scoped chat](#admission-scoped-chat)
- [Chat server channels](#chat-server-channels)
- [Chat pacing](#chat-pacing)
- [Spoken languages](#spoken-languages)
- [Language-zero name selector](#language-zero-name-selector)
- [Friends who, guild requests, splitting and banker change](#friends-who-guild-requests-splitting-and-banker-change)
- [Raid delegation and Find PC](#raid-delegation-and-find-pc)
- [Looking for a group](#looking-for-a-group)
- [Project 1999 item lists](#project-1999-item-lists)
- [Incoming player trade and automatic corpse consent](#incoming-player-trade-and-automatic-corpse-consent)
- [Resurrection and translocate consent](#resurrection-and-translocate-consent)
- [Titanium dialogs and player inspection](#titanium-dialogs-and-player-inspection)
- [EQMac inspection answers](#eqmac-inspection-answers)
- [Surnames](#surnames)
- [Titles](#titles)
- [Task journal](#task-journal)
- [Petitions, bug reports and feedback](#petitions-bug-reports-and-feedback)
- [Named character deletion at world selection](#named-character-deletion-at-world-selection)

## Admission-scoped chat

`ChatCommand::InAdmission { message, tongue }` binds queued chat to
the originating zone admission. The session refuses a mismatched admission
before notifying or invoking features, and the talk handler checks again before
encoding. This is a local queue guard; the message uses the ordinary chat wire
layout, capability and timing. It adds no server acknowledgement or retry.
`SendChat` remains available for callers intentionally using unscoped chat,
always in the common tongue.
The pure `encode` helper does not own a session and cannot perform this guard;
hosts using it directly must validate their own admission first.

## Chat server channels

Where the server type opens one (`EQEmu` Titanium only), the world's
Titanium chat-channel offer opens one chat server link for the character,
kept across zones and ended by the character list, a camp, a stop or the
session's end; a later offer replaces it, and nothing retries.
`Capability::ChatChannels` is part of a zone's `Entered` capabilities only
when its world opened a link; it is never added or removed mid-zone.
Whether the link is up is told by `WorldEvent::ChannelLink`: `Up` once the
chat server takes the login, `Lost { reason }` once when it ends (the
reason names no address). A login unanswered for 30 seconds ends the link.
Once logged in, the link checks about every 5 seconds whether a reliable
packet has waited more than 30 seconds since its first send for an
acknowledgment. If so, it ends with `Lost { reason: Dropped }`.
A retry or unrelated traffic does not restart the timer. A quiet link with
nothing outstanding stays up. Each event
is told once, in the zone that hears it, and not again at the next zone's
`Entered`: the host keeps the link's state across zones until `Lost` or the
character list. `ChatCommand::Channel { text }` carries the chat server's own command text (`join a, b`,
`leave a`, `leaveall`, `list`, `announce on`, `2 hello`, and the owner and
moderator words, passed through unchecked); it is refused with
`chat::ChatAnswer::ChannelRefused { reason }` before the login is
taken, after the link is lost, for another admission, empty or over the
zone chat's length, or when 16 commands already wait, and is never queued
for later. `WorldEvent::Channel` carries `ChannelEvent::Message { channel,
sender, text }` (the sender without the `<world>.` the server puts first,
an inferred strip), `Notice { text }` (the server's own lines, as sent),
`Joined { channels }` (slot order: the first is `/1`), and `MemberJoined`
/ `MemberLeft { channel, name }`. All text is the server's and untrusted:
print it through the host's ordinary chat path. Hosts receive
`WorldEvent::ChatServer` as before; it carries the offered host and port,
so a host that records events should not publish it.

## Chat pacing

One pace holds all the chat a host asks for: `SendChat` and `SendChatInAdmission`
on every zone channel and tells, and `ChatChannel` commands and messages on the chat
server link, whether typed, from a social or hotbutton, or from a script. It is the
character's, so it spans zones. At most 10 lines of any chat go in any 5 s, and at most
12 shout, auction, out-of-character, tell and channel messages (`2 hello`, `#name hello`)
and chat server commands in any 60 s; only `join`, `leave`, `leaveall`, `list`, `listall`
and `announce`, which reach no one else, are left out of that count, and an unknown word
is counted. Both windows slide, so any span of that length holds no more; stock
`EQEmu` counts those kinds 4 to 12 a minute and disconnects a client past 20. The
numbers are this library's, inferred until the official client's own chat pacing is
read (recording checklist 6.523, R49-17); the official client has no known limiter, so
this is a departure that only makes the client slower, on every server type.

A paced line is refused, never kept for later, and a refused line is not counted.
Zone chat is told by `chat::ChatAnswer::Refused { reason }`, a channel
command by `chat::ChatAnswer::ChannelRefused`; the reason says how many whole seconds to wait (never
0) and never repeats the line. Only what a host asked for is counted: the chat link's
own login and the local fixture's depop are not.

## Spoken languages

`chat::Tongue` is the language a message is spoken in and the skill it carries.
Its fields are private: a tongue is `Tongue::COMMON` (language 0, skill 100),
`Tongue::spoken(&PlayerState, language, Speaker)` for a typed line, or
`Tongue::unslurred(&PlayerState, language, game_master)` for the away reply.
Both are `None` when the profile lacks the language or holds no skill in it.
No caller can send a language or a skill of its own.

The skill is worded as the Titanium program words it (read R49-4b):
- the profile's skill less `PlayerState::intoxication >> 2`, never below 0,
  language 0 included (`unslurred` takes nothing off);
- 100 when `Speaker::game_master`;
- -1 (`u32::MAX`) when the speaker is a game master and
  `Speaker::log_server_word_zero` is set.

`Tongue::skill()` is the wire's u32. `SendChatInAdmission` carries one;
`chat::encode_outbound_in` writes it (Titanium: language u32 at 128, skill u32
at 144; `EQMac`: u16s at 128 and 134, the skill cut to 16 bits, inferred);
`encode_outbound_for` and `SendChat` write the common tongue. RoF2 is refused.
The program sends the same tongue on every channel: `EQEmu` and TAKP take the
language from every channel, use their own record of the skill, and turn OOC,
GM, broadcast and petition chat back to the common tongue themselves.

`PlayerState::intoxication: Option<u32>` is the profile's (Titanium u32 at
128, `EQMac` byte at 4968; `None` on RoF2). No later change of it is decoded.

`WorldRules::listener_garble: Option<bool>` is Titanium's `OP_LogServer` word
at 16, which turns on the program's second garble stage by the listener's own
skill (read R49-4c). `EQEmu` leaves it 0. The `EQMac` word at the same offset
is `WorldRules::gibberish`, which TAKP's program reads the same way (read
R49-4m).

A received `OP_ChannelMessage` now fills `ChatEvent::language` and
`ChatEvent::language_skill` on both generations, as sent: `EQEmu` sends 27 for a
tongue the listener knows too little of (skill under 24) and the lower of the
two skills; TAKP sends the language and the speaker's skill. Values past 254
read 255. No garbling or learning happens here: the servers raise language
skill themselves and send the skill update `PlayerState::languages` follows.
The JSON of a channel message gains the keys `language` and `language_skill`.

## Language-zero name selector

`WorldRules::language_zero_selector: Option<rules::LanguageZeroSelector>`
retains the complete received Titanium `OP_LogServer` first dword. The
wrapper's zero/nonzero test chooses between installed language-name strings;
no broader server feature is inferred. `None` is absence, while
`Some(LanguageZeroSelector(0))` is a received zero. Consumers must not use the
separate PvP or no-drop-trading values as substitutes.

The existing `WorldEvent::Rules` route carries this field. The EQMac decoder
leaves it absent pending verified wire mapping. Consumers retain the setting
with the same world's rules across zone/character admissions, replace it on
a received value, and clear it when that rules owner starts a new session.
An absent field in a later partial rules copy does not erase a received value.
Installed data remains the source of text. Complete `WorldRules` literals
must add the field or use its default for absence; this source API addition
requires downstream consumer validation before publication.

## Friends who, guild requests, splitting and banker change

`EQEmu` and Project 1999 offer `Capability::FriendsWho`, `GuildRoster`,
`GuildManagement`, `BankerChange` and `Splitting`. Each sends what the
Titanium program sends, and the server decides what it allows.

- `WhoCommand::Friends` carries the host's friends list. The answer is an
  ordinary `WorldEvent::WhoList`. A list the packet cannot carry is not sent.
- `CoinCommand::Split` names platinum, gold, silver and copper. It is
  refused outside a group, for nothing, and for more of a kind than the purse
  holds, each with the official client's string ID on `money::CoinAnswer::Refused`. It is
  withheld without a word while a banker's change is unanswered. A sent split
  takes the coins from the purse at once, as the official client does, and
  reports `WorldEvent::Coins`. If no money update follows within the wait,
  the purse becomes uncertain (`PurseUncertain`).
- `CoinCommand::SetAutoSplit` sends the appearance update and reports
  `money::CoinAnswer::AutoSplitSet`, as the server answers nothing. The Titanium
  profile's setting arrives at admission as `WorldEvent::AutoSplit`, so a
  host can toggle it as the official client does.
- `WorldEvent::BoundIn { zone_id }` tells the zone of the player's primary
  bind point, once after each admission, from that zone-in's profile, on
  both generations (Titanium's `binds[0]` at byte 24, `EQMac`'s first bind).
  It needs no capability and sends nothing. A zone the reader can't take
  gives none, and the zone-in goes on. The server sends no change when a
  bind lands mid-session, so a host should take it as current only until
  the next zone-in (inferred, pending R49-6m).
- `CoinCommand::Change` needs a banker within the bank reach. It holds
  coin moves until `WorldEvent::CoinsChanged` arrives, which the worker
  follows with `Coins` and `CoinsElsewhere`. If no answer arrives within the
  wait, `money::CoinAnswer::Refused` reports it and the coins stay as they were.
- `CoinCommand::Destroy` destroys coins of one kind from the cursor,
  under `Capability::DestroyingCoins`, which stock `EQEmu` and P99 offer
  (`Client::OPMoveCoin` takes slot -1 as destroyed). It must name exactly
  what the cursor holds of that kind; anything else is refused on
  `money::CoinAnswer::Refused` and nothing is sent. A host destroying several kinds sends
  one command per kind. No answer comes, so the worker takes the coins from
  the cursor at once and reports `CoinsElsewhere`. It waits, refused, while a
  banker's change is unanswered. The host asks the player first.
- `GuildCommand::RequestMotd` names the player's guild; outside one it
  is refused with the official string ID. The reply arrives as chat on
  `ChannelName::GuildMotdReply`, which the official client always shows.
  `ChannelName::GuildMotd` arrives unasked, and the official client shows
  it only when its text differs from the one shown last.
- `GuildCommand::AnswerInvite` answers the invitation of the inviter it
  names, once, with an `InviteAnswer`: accept, decline, or one of the
  official client's automatic answers (in another guild, another dialog
  open, the rank already held). The host decides which, as the official
  client does from its dialog and its state. `GuildCommand::Invite`
  says whether it offers an officer's rank. `GuildCommand::SetMotd` with 512 bytes or
  more sends an empty message, as the official client does. Guild removal, leader and demote requests name a member of the
  list the server sent, spelled as it spells them. The server decides who
  may do what and says so in its own lines.

Received listing changes for the current player's spawn also update the
worker's admitted guild membership. Joining or leaving during an admission
therefore changes the guild used by ordinary requests without requiring a
relog. Another spawn's listing cannot change the player's membership; guild
names and permission outcomes still require their own received evidence.

## Raid delegation and Find PC

### Raid delegation authority and received roles

Titanium EQEmu `RaidCommand::Delegate { role, name }` requests Raid Main Assist
or Mark NPC delegation for an explicitly selected current roster member. This
is independent of ordinary assist and target marking. The session resolves the
canonical received name and requires current admission, unchanged queued
prerequisites, raid leadership, 18–72 received members, a known enabled profile
expansion bit, and a supported nonzero effective raid leadership rank. Purchased
leadership ranks do not supply the effective raid bank. Each explicit stamped
action submits at most once. A fresh deliberate action
does not require a response to its predecessor; submission emits no role grant.
No P99 Raid capability is added.

`RaidUpdate::Leadership` replaces the effective delegation ranks. `None` means
unknown and invalidates earlier projected roles too. Native full-data action15
and standalone bank opcode0x0844 are recognized to withdraw authority; their
complete role/name mapping is not implemented and cannot enable a request.
`Leader` withdraws the previous ranks before the same packet's following
`Leadership` update. `DelegationExpansion` is admission profile eligibility;
a profile replacement also invalidates old effective ranks and role projections.
Setup facts are staged in order before admission, bounded locally at256; overflow
fails admission instead of applying a partial grant. Unready consent prompts
are not staged. Real roster replacement, own removal, disband and connection
end expire the old roster's authority. A resolved member move preserves roles;
a real member removal withdraws that member's role.

`RaidUpdate::Delegation(Update)` preserves raw ability, slot, action, entity,
name and three uninterpreted words. Only abilities3/4, actions0/1 and direct
native cache indices0–2 have verified projected role semantics. No slot is
renumbered to match a server convention; unrecognized values establish no role.
A received entity0 establishes no live delegate. These are protocol/source
contracts, not attended server compatibility results.

Repeated queued role/member input is rejected at the latest successful submission stamp,
not a persistent pending-response flag. Chat-only refusal, silence and unrelated
role news do not become ACKs, success or automatic retries; a fresh explicit
action may submit again if all current authority and freshness checks still pass.
Malformed delegation news withdraws authority after preserving the diagnostic.

`raid::delegation::eligibility(role, player, leader, members, expansion, ranks)`
is the pure shared button/session predicate, returning `Result<(), Unavailable>`.
It takes an iterator of received member names and counts unique nonempty ASCII
case-folded names. `Unavailable::reason()` gives the same local refusal wording
to rendering and the session. Callers still own selected-member identity; only
the session performs admission, chronology, duplicate-stamp and transport checks.

`raid::delegation::Roles` is the shared pure received-assignment reducer.
Use `receive(&Update)`, `remove_member(&str)`, `clear()`,
`lookup(Role, raw_slot: u32) -> Option<&Update>`,
`for_member(Role, &str) -> Option<&Update>` and `assignments()`.
Only direct bounded known assignments enter it. A missing lookup is not proof
that the server has no delegate; unknown fields stay in the raw update.
Requests never enter it. The session uses this same reducer and the host should
apply the documented roster/profile/unknown-bank invalidation with it.


### Selected Raid Find PC and unattributed geometry

`RaidCommand::FindPc { name, spawn_id }` is an explicit EQEmu Titanium request
for the selected canonical current Raid member. The session requires current
admission, an unchanged received roster and effective rank28, known enabled
expansion eligibility, 18�72 unique received members, and an exact unique
current living same-zone player entity. Unlike Assist/Mark, Find PC does not
require the caller to be the Raid leader. Unknown facts stay blocked. Owned
purchased ranks cannot supply the effective bank. `RaidUpdate::FindPcRank`
replaces that projected effective rank; unknown bank/profile/leader changes
withdraw the old projection. The pure shared button predicate is
`raid::find_pc::eligibility(members, expansion, rank) -> Result<(), Unavailable>`.
The ordinary session retains freshness, selected entity, transport and duplicate
queued-input checks. A fresh deliberate action need not await any reply.

A received spawn record establishes a local receive-turn fence even when its
ID and name repeat. Despawn/death retire it; position updates do not renew it.
This is not a protocol incarnation token: the host must also invalidate a stale
selected row/entity incarnation before stamping a new deliberate command.
The sender uses the current local player position and never selects a combat,
nearest or name-only substitute for the explicitly selected entity.

`Request::RaidFindPc { spawn_id, from }` emits the native low16 entity ID and
raw EQ y/x/z coordinates. The upper ID word is deterministically zero for the
EQEmu uint32 reader; this is a compatibility policy, not a proved native padding
value. Group-rank13 Find fallback is outside this Raid-specific API.

`WorldEvent::FindGeometry(Admitted<raid::find_pc::Geometry>)` belongs only to
the currently receiving admission. Geometry carries no member, request token,
correlation, ACK or success verdict. It may arrive without a preceding local
request or Raid roster. Pre-admission geometry is not staged or replayed.
The first raw triple is the destination; remaining triples retain their exact
wire order and duplicates. Fewer than two valid triples means `NoPath`;
malformed data produces a diagnostic and `Unknown`. The 4096-row bound is a
local resource policy. Hosts perform renderer coordinate conversion and own
any display/route lifecycle. The SDK neither follows nor moves toward it.

No P99 capability or automatic request is added. Independent local `/find`
remains separate. A request is not guaranteed to be visual-only on every
EQEmu deployment: when Find pathing is disabled and Bazaar trader warp is
enabled, server code can warp the requester to a trader/buyer. Those effective
server rules and attended compatibility remain unverified here.

## Looking for a group

Where the server type takes `/lfg` (`Capability::LookingForGroup`: stock
`EQEmu` and P99, from `EQEmu`'s source and not yet checked live), send
`SettingCommand::LookForGroup` with `on: Some(true)` or `Some(false)` to set
the flag, or `None` to turn it over. The session sends Titanium's 80-byte
`OP_LFGCommand` with only the flag set; no level range or comment. `EQEmu`
tells every other client and never the sender, so the session keeps the
player's flag itself: from the admission's spawn record, then each change it
sent, or the server's own word for the player's spawn. A change is told with
`listing::ListingAnswer::Set { change: ListingChange::Looking(on) }`; asking for
the state the player is already in sends again but tells nothing. Two
changes are at least 500 ms apart; a refusal is
`listing::ListingAnswer::Refused` and sends nothing (checklist 6.515).

## Project 1999 item lists

Only Project 1999 offers `Capability::ItemLists`. Send
`ClientCommand::ItemList` with a stamped `item_list::ItemListCommand` for
the current admission. Show the player each `WorldEvent::ItemList`
for that admission. Use the prompt ID on screen for every response.
Discard both dialogs when the admission ends.

- For `/list`, send `Status`. A `Population` event gives the number of
  players on the list. Ask whether to join. Submit `Join` with the
  player's decision. Only explicit acceptance sends a request.
- Show a `Check` immediately. If it includes a number, ask the player to
  type `/list afk <number>`. Submit the number they actually typed as
  `Answer`. The session compares it locally and sends nothing. Keep
  the dialog open even after a correct answer.
- On the player's acknowledgment, submit `Confirm`. If a number is
  still needed, the same `Check` returns. Never fill in the answer or
  send a dialog response on a timer.

A new offer replaces the previous offer. A new check replaces the previous
check independently. `Resolved` closes the named dialog. `Refused` gives a
reason and leaves any current dialog open. Neither result confirms list
membership.

If another check arrives before confirmation, the session sends one fixed
message, whether or not the player has already typed the number. The dialog
stays open. If the player acknowledges it before a new check replaces it,
`Removed` asks the host to close it and show the local removal notice. The
server's decision is unknown.

### Optional plain check confirmation

`Capability::AnsweringListPolls` offers a departure from the original
client. `ClientConfig::answer_list_polls` starts false.
`SettingCommand::ListPolls { enabled }` changes it for the current
character, even while dead. The choice survives zoning. Character
selection and a fresh login restore the configured value. Neither this
setting nor a dialog response expires by age. Both require the current
admission and a response must still name the current dialog.

When enabled, the session immediately confirms plain checks locally,
including a plain check already open. Show one line for `Confirmed`
and no prompt. It supersedes every check with an equal or smaller ID
in this admission. It sends nothing and has no delay. Numbered checks
still require both steps from the player, even if the setting changes
after they type the number. This choice never accepts an offer or
dismisses a missed check. Turning it off leaves future plain checks
to the player.

## Incoming player trade and automatic corpse consent

The host includes a character's incoming trade setting in `SelectCharacter`.
Hosts automatically entering a configured character can supply an
`InitialPlayerTrade` provider. The provider can read the character's policy
once the world reports its short name. `TradeCommand::SetPolicy` changes the setting
for the current character and survives zone transfers. The exchange worker
uses the received group roster for party-only requests. Outgoing offers and
NPC hand-ins retain their established custody rules.

On both Titanium policies, `CorpseAutoConsent` allows three scoped
`CorpseCommand::SetAutoConsent` requests. `WorldEvent::CorpseAutoConsent` is reported by
the profile. `corpses::CorpseAnswer::AutoConsentSent` reports a sent request scoped
to its zone visit. Hosts must treat the two observations separately.

## Resurrection and translocate consent

A live session exposes `WorldEvent::Resurrection` and
`WorldEvent::TranslocateOffer` with `confirmations::ConsentOffer<T>` where
its server policy supports the operation. Read the decoded fields from
`offer`. Copy `id` into `AnswerCommand::Resurrection::offer_id` or
`ConsentCommand::Translocate`'s `offer_id` and use the admission from the same token as
`session_id`. A fresh admission can reuse a sequence. The ID combines its
admission, question kind and sequence and has no wire representation.

An identical pending offer keeps its original token and deadline. A distinct
offer of the same kind replaces it. On P99, an exact packet already issued
as a question is withheld for the rest of that admission, including after a
replacement, answer, expiry or interrupted transfer. The packet has no
established discriminator for an identical new offer. Each kind retains
up to 1,024 identities and withholds new questions after that limit. A stale
or repeated answer produces a refusal naming the attempted token and leaves
a replacement untouched.
Death, an outstanding zone transfer and logout invalidate old consent.
The in-process `expires_at` is a monotonic local deadline omitted from
serialization. The Titanium EQEmu and P99 policies use a five-minute local answer
window and submits a decline when it elapses during the same live admission.
Titanium `eqgame.exe` sets the timer at 0x4561bd (translocate) and 0x459b61
(resurrection). Expiry at 0x547f0a passes dismissal result 2 at 0x547eff.
The translocate and resurrection callbacks send a decline at 0x499ef3
and 0x499f3a, respectively. TAKP translocate retains its one-hour
window (6.253). A server may apply its own timing rule.

`ConsentClosed` distinguishes a submitted answer, a local expiry with a
submitted decline, and a lifecycle interruption. Movement and recovery
follow the ordinary server messages and admission. EQEmu translocate uses
the server's pending destination and resurrection echoes the offered packet with
the answer selected. P99 uses the same offer-bound consent controls. An
exact named translocate completion can enter the regular zone transfer
path after a matching Yes during the original offer lifetime. Bind spell
consent follows explicit server-directed moves. A bind completion alone
does not establish the current bind coordinates.

Raw wire readers should use `message::titanium` or `message::eqmac`
for consent records. The corresponding `Message::Resurrection` or
`Message::TranslocateOffer` carries decoded facts without a session
token. `Message::TranslocateCompleted` carries a Titanium continuation for
session correlation. `world::titanium_update` leaves consent to the session.
TAKP's distinct server move still enters the existing zone-transfer path.

See EQEmu's [resurrection offer routing](https://github.com/EQEmu/EQEmu/blob/master/zone/worldserver.cpp#L865-L893),
[resurrection processing](https://github.com/EQEmu/EQEmu/blob/master/zone/client_process.cpp#L971-L1055)
and [translocate processing](https://github.com/EQEmu/EQEmu/blob/master/zone/client_packet.cpp#L14888-L14952).

## Titanium dialogs and player inspection

Project 1999 and EQEmu offer `Capability::ServerDialogs` and
`Capability::PlayerInspection`. Present a `PopupOpened` offer using its
admission and serial. Pass both to `AnswerCommand::Popup`.
`popups::PopupAnswer::Closed` identifies which presentation to dismiss. The worker sends a
reply only for a supported choice with a nonzero response ID. Use
`Popup::asks_question()` to choose between Yes and No (first byte nonzero)
or OK (first byte zero). For example, 100 offers Yes and No, while 256
offers OK. `Popup::shows_sound_controls()` reads the second byte independently.
The raw `buttons` word is unchanged. Dismissal is local. Expiration uses only
the timer's own nonzero response ID. A send does not establish a quest outcome.

`InspectCommand::Player` uses the current available `TargetState`.
`InspectCommand::Spawn` inspects a spawn by its ID without selecting it,
as the Titanium program's right-click on a player or on the player's own
spawn does (read R49-16, R49-16e; checklist 6.644). It needs
`Capability::PlayerInspection` and has the same rules: a visible player or
the player's own spawn, closer than 20 units, one outstanding request per
player. A spawn out of reach is refused; the caller says the program's
too-far line (0x305a) before asking. Its answer arrives as
`WorldEvent::PlayerInspection`, as `InspectPlayer`'s does.
`WorldEvent::PlayerInspection` carries the equipment names, icons and note
received for the matching nearby player. These fields carry no inventory
custody. `InspectCommand::SetNote` supplies the admission's known note
for automatic replies; it needs `Capability::InspectAnswer`, which both
Titanium types offer with `PlayerInspection`. A known empty string can be
sent. An absent note leaves the automatic reply withheld.

## EQMac inspection answers

TAKP and Quarm offer `Capability::InspectAnswer` alone (6.621,
source-derived, not live). The player's program answers each relayed
request itself, at most once a second, with the worn places' item names
and icons and the note from `SetInspectNote`; an absent note answers with an
empty message, as the program always answers. Each answer emits
`inspection::InspectionAnswer::InspectedBy` with line 0x57c and the asker's name when the
asker is a known spawn other than the player. `InspectPlayer`, `InspectSpawn`
and received answers are not offered on `EQMac`.

## Surnames

Where the server type takes `/surname` (`Capability::Surnaming`: stock
`EQEmu` and P99 from `EQEmu`'s source, TAKP and Quarm each from its own, none
checked live yet), send
`NameCommand::SetSurname` with the word the host's `/surname` settled on (the
Titanium program's is the first word, quotes taken whole, cut to 19 bytes:
read R49-10). It goes as given, a quoted word's spaces included, its case
left for the server to set. Only what the record cannot carry is refused
(`socials::SocialAnswer::Refused`): an empty word, a control character, anything
outside ASCII, or 32 bytes and more. Nothing holds a second request: the
program paces it by its own question. The server answers with
`WorldEvent::SurnameAnswer` (`accepted`, any word but 0 as the program reads
it, and the surname it names) or with a line of its own for each refusal;
every answer reaches the host, asked or not, as the program shows each. The name a taken surname gives the spawns comes from the zone's
own `WorldEvent::LastName`, not from the answer. `EQMac`'s request and
answer (100 bytes) are listed by TAKP and Quarm (6.604 E5), and `EQMac`'s
`OP_GMLastName` gives `WorldEvent::LastName` too. There the session also
refuses first what the servers' comments say the `EQMac` program refuses
(inferred, never more than the server does): a character under level 20,
and a surname over 19 characters. A character who already has a surname is
the server's to refuse, with its own line. A surname stays for
good, or for days, so a host sends it only on the player's own word,
answered yes.

## Titles

Where the server type offers titles (`Capability::Titling`: stock `EQEmu`
so far, from its source and not yet checked live), send
`NameCommand::RequestTitles` to ask for the list the character may choose
from. It goes with an empty body (inferred, pending read R49-14b; the server
reads none of it). One request waits at a time, until its answer, a zone
change, or 10 s, and the next waits the session's 500 ms settling after an
answer. The answer is `WorldEvent::TitleList`: each `TitleChoice` has a
nonzero `id`, a `prefix` and a `suffix`, either possibly empty, each at most
63 bytes, with text read as the `TitleChanged` decoder reads it. A repeated
id keeps its first entry. A list that is short, overruns, lacks a NUL, holds
a zero id or has trailing bytes is refused whole and goes to the gap log by
opcode and length; a list no request asked for is withheld and goes there
too. `NameCommand::SetTitle { title_id, suffix }` chooses from the latest
list of this admission: the id must be on it and have text of the kind
asked (`suffix` true for the suffix, false for the title), or it is refused
with `socials::SocialAnswer::Refused` and nothing is sent. `title_id` 0 clears
either kind and needs no list. Each choice the server takes it tells the
whole zone, so two choices, clears included, go at least 500 ms apart; one
sooner is refused and nothing is sent. A new admission forgets the list and any
request in flight. The server says nothing back to a choice it ignores; the
name a choice gives the spawn comes from the zone's own
`WorldEvent::TitleChanged`. Nothing in the client calls `SetTitle` until the
program's title window is read (R49-14). `EQMac` and RoF2 build neither
request: `EQMac` has no titles, and RoF2's numbers are owed (inferred for
RoF2, 6.489).

## Task journal

Stock `EQEmu` sessions (Titanium) read the task journal the zone sends
(gap list section 5, recording checklist 6.546, from `EQEmu`'s source and
not yet checked live). P99, TAKP, Quarm and RoF2 keep none; there is no
capability and nothing is sent. The host hears, each with the admission's
`session_id`:

- `tasks::TaskAnswer::Described { generation, description }`: an entry's `TaskDescription`
  in its `TaskSlot` (the one `TaskKind::Task` slot 0, or a `TaskKind::Quest`
  slot 0 to 18), with its title, the server's open-journal flag, duration,
  duration code and start time as sent (the session does no clock
  arithmetic), description and `Rewards`. A description of another task in
  a slot forgets that slot's earlier steps. The generation names the entry
  within the admission: it stays while the server describes the same entry
  again, and is new once the slot was emptied or holds another task, even
  when the same task is taken again.
- `tasks::TaskAnswer::StepUpdated { activity }`: one step, `Step::Hidden` or
  `Step::Shown(Objective)` with its goal and count, for an entry the
  session holds. `EQEmu` sends a description before its steps every time,
  so a step for a slot holding no entry of its task is stale: the host
  does not hear it, and it goes to the gap log by opcode and length.
- `tasks::TaskAnswer::Concluded { completion }`: a step ended
  (`stage_completed`), or the whole task completed or failed. `EQEmu` then
  sends the entry again (a step) or takes it out (the task).
- `tasks::TaskAnswer::Removed { at }`: the server took the entry out
  (`OP_CancelTask`), the only way an entry leaves the journal here.
- `tasks::TaskAnswer::Completed { list }`: the tasks finished, at most 50,
  replacing the earlier list. EQEmu counts up to 50 recent completions but
  skips missing task definitions when writing the rows. If the packet ends
  between rows, the session keeps the complete rows in order, even if none
  remain. The low-level decoder reports `tasks::News::CompletedWithOmissions`
  when the announced count exceeds the number of rows. A partial row still
  invalidates the whole list.

What the zone sends before it admits the player is told at the admission,
the task first, then the quests by slot, each description before its
steps, then the finished list. Up to 64 stale messages heard before the
admission go to the gap log there; past that only their count is told, as
one diagnostic. Each zone starts empty and sends the whole journal again. A message that is short, overruns, has a string without its
end or too long, exceeds a count limit, names a shared task (kind 1,
after Titanium), a slot past the journal or a step past 20 is refused
whole, never cut, and goes to the gap log by opcode and length only: no
journal message's gap keeps a sample, and no diagnostic or error carries a
task's words. Inferred until read R49-38: the official program's use of
each field, and whether it clears its journal at zone-in.

### Offers and requests

The same sessions read an NPC's offer and a finished task's steps
(checklist 6.555, from `EQEmu`'s source and not yet checked live), each
heard only after the admission, its words in the event alone:

- `tasks::TaskAnswer::Offered { generation, offers }`: `TaskOffers` from `OP_TaskSelectWindow`,
  1 to 40 `OfferedTask`s from the giver's spawn, with the steps the window
  shows. It replaces any earlier offer, which stands until the player takes
  one or declines, the next offer, or the zone's end. Each admitted offer
  gets a new generation, even if its contents match the previous offer.
  Copy that generation into the answer when queuing it. An answer for a
  replaced offer is refused and leaves the current offer intact.
- `tasks::TaskAnswer::History { history }`: a finished task's done steps, as
  asked for.

`Capability::Tasks` covers five commands, on every stock `EQEmu` session.
Each refusal is `tasks::TaskAnswer::Refused { reason }`, and nothing is sent:

- `TaskCommand::Accept { generation, task_id }` sends `OP_AcceptNewTask` (12 bytes:
  the kind as offered, the task and the giver) only for a task in the
  current offer, not already held, while the giver is an NPC spawn the
  session holds or the player's own character, in whose name a player's or an
  item's quest offers tasks. A giver gone from the zone is refused here. One
  that leaves between this check and the server's read can't be guarded: a
  normal `EQEmu` build drops that acceptance, and one built with `_EQDEBUG`
  crashes its zone (from source).
  One send ends the offer, as `EQEmu` clears its own.
- `TaskCommand::DeclineAll { generation }` sends `OP_AcceptNewTask` once for
  the matching offer with task zero, the kind and giver as offered, as
  Titanium does whenever its window hides, and ends the offer. `EQEmu` stops
  at task zero, so it needs no giver check. Send it when the player closes the
  window, or is over 60 units from the giver or has lost it; Titanium sends
  none for an offer a new one replaces or a zone's end closes.
- `TaskCommand::Cancel { generation, at }` sends `OP_CancelTask` (8 bytes)
  only for a slot that exists and still holds the entry of that generation,
  once until the server's removal or the zone's end. Copy the generation
  from the `Described` the player was shown: the packet names a slot alone,
  so a request for an entry since replaced is refused here. `EQEmu`'s
  `RemoveTask` doesn't check the slot, so a quest
  slot past 18 or a second cancel would corrupt its count of quests.
- `TaskCommand::AskHistory { index }` sends `OP_TaskHistoryRequest`
  for an index in the last finished list. If the list omitted rows, the
  session refuses history requests until a complete list arrives. EQEmu
  indexes the original completions, so a displayed row could otherwise
  retrieve another task's history. See
  [the list writer](https://github.com/EQEmu/EQEmu/blob/4aceae18b94ffaafc08e2b17bc41cd72c77f795d/zone/task_manager.cpp#L912-L966)
  and [the history lookup](https://github.com/EQEmu/EQEmu/blob/4aceae18b94ffaafc08e2b17bc41cd72c77f795d/zone/task_client_state.cpp#L65-L90).
  `TaskCommand::ListTimers`
  sends `/tasktimers` with an empty body, which `EQEmu` doesn't read (the
  program's body is inferred until read R49-38); the server answers in
  chat. Each is paced at one per second, this library's floor (inferred).

A host may send `TaskCommand::Accept` and `Cancel` from a click, a social, a
hotbutton or a script, since a script may do whatever the player can. A
cancel loses the entry's progress, so a host confirms a click first.

## Petitions, bug reports and feedback

`ReportCommand::Petition { text }`,
`ReportCommand::Bug { report }` and
`ReportCommand::Feedback { text, place }` send a report to
the server's staff (`eq_network_game::reports`), under
`Capability::Petitioning`, `Capability::ReportingBugs` and
`Capability::SendingFeedback`. A person reads each one. A host may send one
the player types or one from a script, since a script may do whatever the
player can; the pace below holds either way.
Stock `EQEmu` lists petitions and bug reports, and so do Quarm and TAKP from
their own handlers (6.604 E6, source-derived, not yet checked live). Stock
`EQEmu` also lists feedback: it has no handler and drops it, but Titanium's
program sends it all the same (read R49-23). The Mac servers list no
feedback. P99 offers the same existing Titanium report paths, including the
petition queue commands; attended verification remains pending. On Titanium,
feedback carries the sender's
name, the place and rounded heading the host gives, and the text, in the
program's 1148 bytes.

How Titanium's program takes `/petition` follows the world's petition-window
byte (`WorldRules::petition_window`): with the window on it shows the window
and ignores the words, and otherwise it sends them.
`reports::petition_form(dialect, rules)` says which, per generation; `EQMac`
and RoF2 take the text form until their programs are read.

On `EQMac` a petition is the text and a
NUL; a bug report is the servers' 1131-byte short record, carrying only the
reporter's name and the player's text, and the servers fill in the place and
target themselves. Quarm runs with petitions off, and answers with a line.

A `BugReport` carries its category (the servers' names), the player's text,
and, when the host knows them, the player's place and heading and the
target's spawn and name, and the window's other three check boxes
(`repeatable`, `crash`, `character_flags`). On Titanium the four boxes set
the mask at 532 as the program's Send does (1, 2, 4 for the target, 8; read
R49-23). The session names the reporter. The fields the program fills from
what this library lacks (the 128 bytes at 160, time played, and the word at
464) go zero. The system information, where the program names the machine's
processor, video card and driver, always stays empty. Text is trimmed,
must not be empty or hold a NUL, and must fit what the program sends (a
petition 1023 bytes, a bug report 1024 on Titanium and 1023 on `EQMac`,
feedback 1023);
longer text is refused, never cut. RoF2 refuses every report.

The session sends one report of a kind and refuses another of that kind for
10 seconds (inferred). A sent report answers
`reports::ReportAnswer::Sent { report }`; a refused one
`reports::ReportAnswer::Refused { report, reason }`, whose reason
never repeats the text. The servers' own answers arrive as chat: stock
`EQEmu` says nothing to the player when a petition or bug report is taken,
so a host may show its own line on `reports::ReportAnswer::Sent`, and the server's refusals
(a petition already queued, bug reporting off) follow as ordinary lines.

## Named character deletion at world selection

`WorldEvent::CharacterSelection` now requires the actual `connection_id` and
`deletion: Option<deletion::Rules>`. Each world connection has a checked,
process-monotonic generation; each published list has a fresh monotonic identity.
Hosts must preserve both in `deletion::Scope`, invalidate unanswered confirmations
on any new list, and invalidate all prior intents on reconnect. Do not invent a
default scope. `GameCommand::DeleteCharacter(Request)` requires a positive local
request ID, an encodable name and an exact repeated confirmation. The world owner
checks that scope, capability, exact unique listed identity and selection-stage
ownership before sending. IDs and confirmation text are never wire fields.

`WorldEvent::CharacterDeletion(Update)` carries the full original request and
`Progress`: `NotSent(Refusal)`, `Pending(Option<Observation>)`,
`Unconfirmed { reason, observation }`, or `ObservedAbsent { scope }`. An observation
names the received list and connection. Still present is not a correlated refusal;
absent is not a deletion ACK, causal success or database purge. No transport send,
silence, timeout or disconnect establishes absence. Exact intent replays never
resend. Ambiguous attempts hold creation/entry; the host must retain explicit
Back/Disconnect recovery. Ending the connection reports unconfirmed. The frontend
may report `NotSent(QueueUnavailable)` if it could not enqueue a request at all.
Exhaustive command/event matches and complete selection literals must migrate.

Pinned public source: [EQEmu world handler](https://github.com/EQEmu/EQEmu/blob/4aceae18b94ffaafc08e2b17bc41cd72c77f795d/world/client.cpp),
[TAKP world handler](https://github.com/EQMacEmu/Server/blob/e517d0bdbca302d94ff6979cd6c6028ddf2b9a4f/world/client.cpp),
and [Quarm world handler](https://github.com/SecretsOTheP/EQMacEmu/blob/c2cd2651045ab063b236b08f3a9e83cbf10289e9/world/client.cpp)
refresh the character list after an ownership-checked operation, without a
correlated deletion response. TAKP/Quarm may mark instead of purge characters.
The native request is the selected ASCII name followed by NUL, not a padded
64-byte record (Titanium sender address 0x4f0e94; EQMac sender 0x53b21b). Titanium
uses application opcode 0x26c9. The library's big-endian legacy application writer
uses 0x5a40, producing bytes 5a40; current TAKP spells the host opcode 0x405a and
writes it little-endian. P99 server internals and live behavior are unverified;
its policy uses the evidenced Titanium request with observation-only outcomes.
