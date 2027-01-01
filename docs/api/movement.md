# Movement, posture and travel

[API contract](../../API-CONTRACT.md)

- [Movement inputs are the host's, by revision](#movement-inputs-are-the-hosts-by-revision)
- [Movement-input acceptance](#movement-input-acceptance)
- [Movement proposal results](#movement-proposal-results)
- [Observed ordinary movement paths (6.659)](#observed-ordinary-movement-paths-6659)
- [Checked local movement preparation](#checked-local-movement-preparation)
- [Own-player update gates](#own-player-update-gates)
- [Independent posture and locomotion](#independent-posture-and-locomotion)
- [Titanium swimming bound](#titanium-swimming-bound)
- [Session-owned EQMac fatigue](#session-owned-eqmac-fatigue)
- [Titanium carrier support](#titanium-carrier-support)
- [Boat acquire/release](#boat-acquirerelease)
- [Boat riding](#boat-riding)
- [Same-zone zone lines](#same-zone-zone-lines)
- [Authored exit destination zones (6.686)](#authored-exit-destination-zones-6686)
- [EQMac admission zone identity](#eqmac-admission-zone-identity)
- [Camping and the movement owner's pending stop](#camping-and-the-movement-owners-pending-stop)
- [Camp completion evidence](#camp-completion-evidence)
- [Quarm death-bind handoff](#quarm-death-bind-handoff)

## Movement inputs are the host's, by revision

The session grants no walking, turning or jumping until the host answers the
latest `movement::MotionAnswer::SpeedInputsRequired` revision with `MotionCommand::SpeedInputs`.
A host answers every request, with `SpeedInputState::Unavailable` and its
reason when it cannot yet calculate; an unanswered or older revision keeps the
player still, which is the slow side, never zero load. Hosts should surface the
`SpeedInputUnavailable` reason to the player. Exhaustive matches add
`SpeedInputsRequired` and `SkillReset`; `ItemPlacement` literals add `eqmac`
and `bag_weight_reduction`.

A reported weight below what the session's own inventory and coins weigh is
raised to it, and the report counts as `Bounded`. A jump made no more than
`GameDialect::jump_gate().spacing` after the last one is refused; both times are
the commands' stamps. `movement::MAX_SAMPLE_INTERVAL`, `MIN_SAMPLE_INTERVAL`,
`SAMPLE_FRESHNESS` and `FRAME_CAP` are the guard's own limits; pace samples by
them rather than by copies.

## Movement-input acceptance

`MotionCommand::SpeedInputs` carries the current admission, the opaque revision
from `movement::MotionAnswer::SpeedInputsRequired`, an opaque host `report_id`, and a typed
ready/unavailable state. Give each new logical report a fresh report identity;
retain that identity when retrying a full local queue. Recovery to identical
ready values after an unavailable report is a new report. Neither identity is
a wire counter, and consumers must not derive movement permission from it.

A change in the player's belongings (inventory, purse or cursor coins) while
the player holds a grant asks for the inputs again without withdrawing: the
last inputs stay in force until the answer to the new revision lands; health,
stance and fatigue changes still apply at once. An answer the session refuses, or no answer within one
second, withdraws movement as any other input requirement does. Every other
input requirement withdraws at once.

After normal admission/revision validation and generation-rule evaluation,
`WorldEvent::SpeedInputsAccepted(SpeedInputAcceptance)` echoes the exact ready
inputs and report identity with `granted`. A new report is acknowledged even
when its numeric calibration is unchanged. A later change in the accepted
report's grant publishes a new outcome; unchanged ticks do not repeat it.
Unavailable or obsolete reports never produce a ready acceptance. `granted`
is false without a current positive calibration or while lifecycle blocks
movement. This is a local session receipt, not a remote server acknowledgement.

Keep this receipt separate from `movement::MotionAnswer::State`, which alone carries movement
speeds. `MotionAnswer::State`'s `jump_factor` is the share of the generation's
jump speed a jump starts with now (the health and weight factor, 1 where the
session does not work speeds out itself); a frontend launches its jumps at it,
and the session's guard bounds an announced jump's rise by the factor the jump
started with. `MotionAnswer::State`'s `strafe_walk_units_per_second`, where present, is
the strafe rate with walking selected: Titanium strafes on the selected base
speed, so `strafe_units_per_second` is then the running rate. A frontend
names the pace selected in `MovementMode::Strafe(Pace)`: the guard bounds a
`Strafe(Pace::Walk)` sample by the walking rate where the grant has one, and by
the one strafe rate where it has none (`EQMac`), and a `Strafe(Pace::Run)`
sample by the running rate (checklist 6.540). The pace changes nothing on the
wire. **Breaking (6.540):** `MovementMode::Strafe` became `Strafe(Pace)`. A ducking player's grant already carries the ducked rates
where the generation moves them ducked (see below), so a frontend halves
nothing for ducking. On Titanium a ducking or sneaking player strafes on the
selected base halved, both rates given as standing, and a grounded diagonal's
sideways rates are the standing ones (program read R28).
`MotionAnswer::State`'s `swim_backward_units_per_second`, where present, is how fast the
player backs up in water, in the land's units per second before the water's
share (`movement::swim_speed`) applies: Titanium backs up in water, unless
ducking or sneaking, only by the buffs' speed modifier, so 0 without one. The
guard bounds the component of a `MovementMode::Swim` stroke behind the
heading it ends facing by it; a frontend keeps backing up in water to it. A
ducking or sneaking player's backing in water goes as a
`MovementMode::Backward` sample and takes the land's backward rule by its
mode.
Withdrawals, input requirements and admission/lifecycle resets invalidate
cached acceptance. A frontend may clear a waiting status only for the exact
posted admission/revision/report/input identity with a current positive grant;
a cached prior speed, successful enqueue, or mismatching receipt is insufficient.

Migration: add `report_id` to speed-input command literals and handle the new
world-event variant in exhaustive matches. This changes the unreleased public
API and requires downstream validation; it is not a compatible 0.1.x patch.

## Movement proposal results

A grounded host at rest posts `MotionCommand::AtRest { position }` with
its current heading and a fresh stamp, at least `MIN_SAMPLE_INTERVAL`
apart. No receipt is required. Only a matching, newer fact for a pending
stop goes through the usual unasked move checks and update gate. A refusal
leaves the next fact free to retry. A mismatch logs the two positions once
per outstanding sample and never moves the player. Idle heartbeats are unchanged.

`movement::MotionAnswer::Sent` reports the worker's current accepted position and
the local outcome of the proposal. A locally accepted sample can be submitted
immediately, held for pacing, or left unchanged by the update gate. The event
describes worker state only. `movement::MotionAnswer::Refused` reports a discard
without an accepted position to publish. Both events carry the original
admission and process-local `created` stamp. The stamp is omitted from
serialized logs. Match both fields to complete a pending proposal. A Move
dequeued by zone dispatch or selection has one local terminal result while
the event handler can receive it. A fatal zone error refuses Moves already
drained into the abandoned batch. Commands still in the host queue when the
worker stops have no per-request result. Exhaustive consumers must handle
`movement::MotionAnswer::Refused`. `movement::MotionAnswer::Sent` constructors and exact field patterns must
include `created`.

## Observed ordinary movement paths (6.659)

`MovementRequest::history` is optional recording data. `MovementRequest::new`
defaults it to `None`; complete struct literals must supply the new field.
`MovementPath::new` retains two to eight finite, ordered actor-origin vertices
over the original sample span (at most 250 ms). It does not create a jump,
move permission, collision proof, extra time budget or packet schedule.

The final request first passes the existing movement guard. The session also
checks trace anchors/span, vertices against the same proposal guard, and total
horizontal travel against that proposal's existing budget. If any trace check
fails, only the trace is discarded: the ordinarily admitted move proceeds and
history uses the existing endpoint interpolation. Water, flight and moving
supports likewise ignore this ordinary-world-frame trace. The diagnostic-only
`MotionSession::discarded_history_paths` reports the count and latest reason
for a committed fallback in this admission. No behavior depends on that count.
History and diagnostics commit only with the accepted move (and after transport
success if a send is due). Ordinary move refusals and failed sends commit neither.

The existing history counter samples the accepted piecewise-linear path; an
omitted path retains endpoint interpolation. The actor's final state, update
flags, `0x14cb` fields, sequence counter and eligibility gate are unchanged.
The trace intentionally changes `0x6a1b` frame positions/duplicate suppression;
the recorder's cause, lift, order, report eligibility and delivery rules stay
the same. Actual drawing/physics timestamps and the counter's inferred fixed
frame rate remain distinct; no native runtime frame-rate claim is added.

## Checked local movement preparation

`eq_network_game::buffs::scale_instrument_effect` takes an already evaluated
signed magnitude and a received modifier. The result is a host projection
for movement-related effects. An unresolved modifier returns `None`. The
host's neutral handling of a received zero is a compatibility inference.
Unpatched Titanium scales a stored zero to zero at `eqgame.exe` 0x4102a6–0x4102cb.
The zero-modifier recording case compares the received action and buff slot
with the movement effect on the deployed client.

`MotionSession::send_move_sample` keeps its existing signature and result
semantics. Internally it prepares one checked candidate while exclusively
borrowing its owner. Validation and the generation release decision precede
any send. Held and unchanged candidates commit locally without sending;
immediate candidates commit movement only after the existing send callback
succeeds. A checked candidate is not yet an accepted move or a server receipt.
Dropping it or failing the callback leaves motion state untouched; external
callback effects cannot be rolled back. No public observer/transaction API is
introduced, and the private plan certifies no external body or scene identity.

### Absolute Titanium heading samples

`MovementRequest` has a typed `heading` field. Existing callers using struct
literals can set `HeadingUpdate::Rate` or use `MovementRequest::new` to keep the
existing elapsed-time turn check. `HeadingUpdate::Snapshot` carries a completed
mouse turn as an absolute heading with a zero continuing-turn hint. The zone
owner enables it for Titanium. It shares the existing packet cadence, admission,
position and calibration checks. If both ground axes are active after the turn
has completed, the snapshot may carry a grounded diagonal step. The same signed
longitudinal and lateral limits apply in the snapshot heading. A rate sample
keeps the prior accepted heading when it uses those limits.

## Ground frames (`StepCommand::Ground`)

A host that runs the program's own per-frame ground step reports each frame
with its velocity and held input apart from its position. **Breaking:**

- `MotionSession::try_send_ground_sample` takes `Forward`, `Walk`, `Backward`,
  `Strafe` and `GroundedDiagonal` requests; it took `Forward` alone. The mode
  names the movement whose keys are down.
- `GroundState::forward` is `GroundState::held`: whether a key of that movement
  is down. The session's grant for the movement gives the forward field sent,
  and nothing held sends 0. After a release any of the modes may be named.
- `MotionSession::observe_ground_input` takes the frame's `Stamp`, its mode and
  whether it is held.
- A frame is held to the program's step (`eqgame.exe` 0x4bfe0f): at most 0.625
  of the last frame's speed plus 0.375 of the speed its held movement leads to,
  nothing with no key down. A sample goes no further than the frames since the
  last accepted one could, each at that speed for its own time. Before, any
  frame could go at the granted run speed, also with no key down.

So a host gives the session **every** frame it simulates, in order, those
inside the shortest interval too. Its first frame after a step of another kind
starts from that step's own speed, and from rest after a correction, a new
admission or a root. A frame that repeats the last one's place and velocity is
a wait: it always passes, and earns no travel. The speed a movement leads to
comes from the session's grant, never from the frame; for a diagonal it is both
granted parts together. A slower grant made in place starts to hold 250 ms
later, since a host goes on at the old speed until it hears of the new one. A
root holds at once.

## Own-player update gates

`UpdateGate::Flagged` applies the generation's `FlagRule` and packet packing.
The provisional `UpdateGate::Changed` has been removed. Titanium uses
`TITANIUM_FLAGS`, and the Mac-era generation uses `EQMAC_FLAGS`; neither
production rule changes in this cleanup. A gate holds an accepted sample
until it is due and more than its spacing has passed. A later host sample
replaces the held one without advancing the outgoing counter; that counter
is sampled only when the update goes out. Exhaustive host matches on
`UpdateGate` need a fallback because the enum is non-exhaustive.

## Independent posture and locomotion

`PostureCommand::Set` requires `Capability::Posture`. `Moving` covers
locomotion and its speed inputs; it must not be required for sitting, standing
or ducking. All current server policies offer posture independently of
movement readiness. Hosts should gate stance buttons and hotkeys
using the command capability, and send the usual sit then camp sequence.

A step the player asked for (`StepCommand::asked`) stands a seated player
first, even one that gets nowhere; any other step leaves the posture alone,
however far it moves the player. A ducking player moves ducked where
`GameDialect::ducking().moves_ducked` holds (Titanium and Mac, read 2026-11-24): the
step sends no stand, and the grant follows the stance when it changes, in
place, at the sneaking speeds (`SpeedState::ducking`), so a frontend moves at
the `movement::MotionAnswer::State` it then receives. A stand from a duck goes back the same
way. `jump_attempts_stand` tells the host to attempt a tested stand at a ducked
jump's launch. `PostureCommand::Jump::posture` carries the host's answer as
`JumpPosture::StandIfDucked` or `Keep`. The first sends the standing report
before the jump if the player still ducks; the second sends the jump alone.
The host hears an actual stand through `WorldEvent::Posture`. A jump refused
for its usual control/admission/spacing rules stands no one. A refused
**stand** does not cancel an otherwise eligible jump: send `Keep` and launch
ducked. The worker has no geometry and never chooses this answer. Sitting
and other existing stand-to-move rules are unchanged.

`PostureCommand::FeignLanded` also requires `Capability::Posture`. It is the
host's statement that a spell with the feign effect (74) landed on the
player: only the host holds spell data. Send it only for a
`WorldEvent::SpellEffect` on the player's own spawn for which
`SpellEffect::took_hold()` holds (the one landing test: kind 231 and the
flag carrying 0x04, as Titanium's handler 0x47f614 tests it), whose spell
carries effect 74, and where `GameDialect::spell_feign_lies()` holds. A
server's `spell_landing_flag` rule answers a different question, which
servers have been checked. The session changes the posture only: one
lying report, or none when the player already lies, with the movement in
hand stopped; no feign request and no auto attack change. With
`PostureOptions::feign_standing` it sends nothing and owes the next
stand. Another spawn's id is refused.

At admission, where `GameDialect::entry_stand().stands` holds (Titanium,
program reads R24 and R24b), the player stands. The posture before that
stand is a report staged before admission, else the own record's
`PlayerState::posture`. After the other staged postures the session
reports, for the player:
- a lone `WorldEvent::Posture` of `Standing` when the posture before was
  standing: the posture the player enters with, not a change, and nothing
  is sent;
- otherwise that posture, then `Standing`: the program's stand, which is a
  change of posture like any other (the program clears the autorun latch
  on it), with one standing report sent where the rule sends.
A report after admission replaces either as usual. The Mac-era client's
program is unread: its own posture stays unknown until set.

## Titanium swimming bound

Titanium EQEmu and Project 1999 offer `Capability::Swimming`. Quarm and
TAKP reject `MovementMode::Swim` samples. A swim sample is refused while
flying or stunned, and takes no run boost.

On Titanium the grant carries `MotionCalibration::swim` (and
`MotionAnswer::State`'s `swim`): the swimmer's forward, walking, strafe and
backing inputs in the program's speed units, and the water set of the
zone's `WT` regions (`movement::water`, from `GameDialect::water`). A
standing swimmer's forward inputs add the Swimming skill (skill 50) x 0.01,
an unknown skill adding nothing; sneaking or ducked inputs keep the land
speeds (`eqgame.exe` 0x4a1d74, read R33). A stroke is bounded on each axis
by `SwimCalibration::caps`: horizontally by `c s / (1 - h)`, rising by the
stroke and the damped jump push, sinking by the stroke and the water's
gravity over this client's 1/60 s frame, all from the step at 0x4bfe0f
(reads R33, R39 and R41). The bound has no carry term: a frontend that
integrates `movement::water::WetVelocity` clamps the velocity it enters
water with to the caps. A rooted swimmer keeps sinking within the gravity
term. After a swim sample, a land-mode or `MovementMode::Fall` sample may
rise as a body leaving the water at the rising cap would under the jump's
gravity.

Without `swim` (`EQMac`, and streams from before it) a swim sample keeps one
three-dimensional budget of `movement::swim_speed` of the unboosted grant
(recording checklist 6.390). A submitted sample establishes neither server
acceptance nor water state. The host asserts water from the installed zone.

## Session-owned EQMac fatigue

`SpeedInputs` adds optional `eqmac_fatigue: Option<EqMacFatigueInputs>` with
signed unpenalized `strength: i64` and effective `stamina: Option<u8>`.
Existing rate, weight and final capacity (including the explicit zero sentinel)
retain their meaning. Only EQMac with this component derives capacity from
current session fatigue; legacy absent components retain the existing host
refresh/withdrawal path. Other generations use final capacity directly.

Known stamina is capped to 1..=255; missing/zero stamina or missing fatigue
retains the conservative maximum ten-point penalty. Subtract with saturation
before the final 1..=255 cap. Known nonpositive strength never becomes the
zero/no-encumbrance sentinel. The host supplies one proven prerequisite
baseline and a stable conservative fallback capacity. Session-derived
capacity does not rewrite the exact accepted host report or its receipt.
Unchanged fatigue/derived speed stays quiet; true prerequisite invalidation,
root, correction, death and transfers retain their guards.

## Titanium carrier support

`movement::Carriers` holds only received Titanium carrier reports for the races
read at `eqgame.exe` 0x47a741. The session publishes `WorldEvent::Carriers` after
the ordinary spawn event, preserving its receipt clock for a delayed frontend.
`CarrierSample` names the spawn, report serial and incarnation; duplicate spawn
IDs follow the ordinary table's last-record rule. Replacement, death, despawn
and a new admission retire the old identity.

`CarrierSample`, `CarrierReport` and `CarrierUpdate` are non-exhaustive. Hosts
obtain the sample from `CarrierReport::sample` and include a fallback when
matching carrier updates; report identities are not assembled from spawn IDs.

`Support::Spawn(sample)` names the report actually used by a frontend's floor
sweep. The session resolves that report itself, calls `allow_carrier`, and
checks both accepted world points in their own carrier frames. Only the rider's
relative movement spends the ordinary budget. First attachment gets no carrier
allowance; walking off names the old support for that final step and the next
unsupported sample closes it. A rigid boat turn changes absolute world heading
without creating player yaw or raising the heading-input flag.

Inferred bounds and behavior: the actual model's authored collision is a
frontend choice (6.467); the existing spawn carry step evaluated in fixed 50 ms
calls, with a 12 s hold, supplies the shared between-report pose (6.468); rider
reach is 600 units and superseded reports remain usable for at most 2 s after
their successor, within a 64-report history (6.469). A still rider's existing
1 s tick sends ordinary world coordinates with zero own velocity, yaw and
animation (6.470). No piloting opcode or route is invented. Pitch and continuing
boat yaw are absent from the decoded position API. Boat zoning is described
under [boat riding](#boat-riding); source and synthetic coverage do not
establish a witnessed ride.

The worker calls stand-to-move only for a step the player asked for, never for
a fall, a lift, a carrier, the floor or a server move. Titanium's movement, vehicle and physics paths do not call its
posture setter at `eqgame.exe` 0x483556 (read 6.475, including movement step
0x4bfe0f and vehicle placement 0x4aba14), nor do its floor clamp (0x48b6c5) and
its gravity (0x48bb83) for a seated player. This read establishes no Mac-era
rule.

Positive own damage has a separate stand path for sitting or kneeling players
(0x4a56e3, call at 0x4a6d6c); lying is left alone. Both received damage and a
successfully submitted local fall, drowning or lava report use that posture
policy and the stay-seated option. The native local reporter also calls that
path (0x41c905, read R31 / 6.475). Refused, unencodable and unsent reports do not
stand the player; zero damage, including a fall fully absorbed by Safe Fall,
does not stand them either. A later server damage event does not send a second
stand while they already stand. Local reporting creates no received damage
event, hit-point change or acknowledgement. This Titanium read establishes no
Mac-era rule. The native early return for spawn+0x244 > 1 remains unidentified,
and mounted state is not supplied to the session; these remain damage-parity
gaps.

## Boat acquire/release

`BoatCommand::Control` is offered by `Capability::BoatControl` on EQEmu
and P99.
`boats::Request::Acquire` binds the current floor report and accepted rider
position; `Release` withdraws local control; `Support` refreshes or withdraws
the floor link. `WorldEvent::BoatControl` is only a decoded packet.
`boats::BoatAnswer::ControlState` carries the admission-scoped correlated state.
No state enables vessel position requests. An `Acquire` for the incarnation
already being taken sends the same take again and changes nothing else: the
pending request, its deadline and its fence stay the first one's, one echo
grants, and later echoes change nothing (6.533, inferred from read R35). A
take for another vessel while one is pending is still refused. See
[boat control](../boat-control.md) for echo ambiguity, timeout policy and
source/validation limits.

## Boat riding

`Capability::BoatRiding` is offered on EQEmu and P99. The session names the
boat underfoot to the server on its own, and zones with a boat when the
server's vehicle transfer names the saved one; hosts send nothing for either.
When a received profile names a vehicle, the session publishes
`boats::BoatAnswer::Arrival` and holds movement:

- `Arrival::Aboard` names the boat, the received report of the spawn found,
  the profile's position fields as received (`profile`) and the restore
  point in the boat's frame that the program's loader makes of them
  (`local`). The host stands the player at `local`,
  floor-sweeps from one unit above, retries at (0, 0, 25) in the frame, and
  sends one `ZoningCommand::Arrival` with the result. It must send
  `None` when it found no floor, or when the floor its sweep found is not
  the named carrier's: the session cannot see the link, and the program
  takes only a floor that links the carrier. The session takes only a placement where that sweep could
  land, then publishes `Arrival::Placed`; any other answer, a second one, or
  one after death changes nothing or ends at the safe point. With no answer
  within 60 s the session uses the safe point.
- `Arrival::Waiting` means the boat was not found and the server was asked for
  it. The session ends the hold itself, by a transfer or after 60 s.
- `Arrival::SafePoint` gives the position the session placed the player at.

Moves sent while an arrival is held are refused. See
[boat riding](../boat-riding.md) for the wire and the inferred bounds.

## Same-zone zone lines

A P99 or stock EQEmu (Titanium) host can provide `InstalledZoneBoundaries`
in `ClientConfig`; Quarm, TAKP and RoF2 refuse a same-zone line.
The worker corroborates the entered boundary with the current approach,
admission and indexed zone-point record where required. A same-zone pad
submits an ordinary position report at entry and stages a local landing.
`LocalPadCrossed` describes that placement. Continue to use received
relocation events for server-directed placement.

## Authored exit destination zones (6.686)

`zoning::ZoningAnswer::LineZones { zones, pads }` projects the received
table's boundary reference and destination zone ID. `pads` tells which lines
lead within the current zone and instance: `PadLines::landing(line, entry)`
gives the position a player who crosses there is moved to, by the rule the
crossing itself uses, for a reference or a line that carries its own
destination. It gives none where the session takes no same-zone line, so a
planner may treat a landing as one the session will make. The event follows
`Entered`, replaces the whole prior mapping, and is empty after an unreadable
or empty table. A new zone session starts with an empty table. Hosts must
discard old admission events and clear their view on zone reset. The mapping
does not describe local source volumes, arrival coordinates in other zones,
reachability or permission to transfer. Navigation still obtains its goal from
installed authored source geometry; crossing uses the existing zone-line
command.

**Breaking change.** `LineZones` has the new field `pads`. Hosts matching it
name the field or end the pattern with `..`.

## EQMac admission zone identity

`quarm::profile_zone` reads the current zone from the supported encrypted
profile. Zero or a value outside the transfer interface's `u16` range returns
`None`, never a truncated alias. Malformed compression/layouts remain errors. The
bind point and zone-description name do not substitute for missing identity.
EQMac admission keeps an otherwise valid profile when its current zone is
unknown, and commits representable current zones with no instance field
before zone-line commands can run. Unknown identity retains the existing
transfer refusal. No transfer packet layout or server policy changes.

## Camping and the movement owner's pending stop

`MotionSession::stop_pending` observes movement, a held moving update, and a
last moving submission whose real stop has not yet succeeded. Stationary
heartbeat repeats do not block camping. `is_trailing_stop` classifies a newer
same-admission request at the owner's exact point/heading; normal guard,
codec and submission checks still apply. Neither method sends traffic or
establishes a server acknowledgement.

`stop_context` supplies an equality-only admission/input-epoch guard for a
waiting intent. `accepted_stop` observes the real committed request stamp,
so a rejected trailing stop cannot later start camping on an idle heartbeat.
An accepted held stop still waits for its actual submission. These queries
do not infer success from the host's `movement::MotionAnswer::Sent` notification.

A moving player stops only by the host's own request at the current point
(zero displacement and no turn), or by a stun, withdrawal or correction,
each of which holds a stop for the update gate. A gap without input, however
long, sends nothing new: the program's movement and sending share one loop,
so a stall there only delays the next update. A host that stops driving
movement while the player moves must submit that stop first.

Camp retains its own waiting intent while the existing paced stop is pending,
then starts its countdown only after camp submission succeeds. A new step the
player asks for, a change of posture, refusal, withdrawal or admission/lifecycle loss cancels that waiting intent.
Cancellation reports `CampStatus::Abandoned { by: CampEnd::Other }` when its
admission/movement context is lost or a transfer arrives. It clears the local
intent before notification, so overlapping invalidation/transfer/death events
report once and a failing callback leaves no intent to replay. Player actions
retain their existing typed causes; no cancellation sends a camp packet.
The established motion timer precedes the camp timer. Official stop/camp
ordering remains unverified under recording checklist 6.380; no spacing,
repeat, wire format or movement authority changes.

## Camp completion evidence

`CampStatus::Camped` now means an actual `Message::LoggedOut` was received.
On TAKP and Quarm the account stays taken until the zone closes the connection
(`held_until_close` in [the rules](server-rules.md)). There the session waits
for that after `Camped`, for 10 seconds at most, and then half a second more for
the zone's word to reach the world server, before it logs in there again.
On P99, a matching no-reason peer disconnect after successful Logout submission
ends the local camp with `CampStatus::ServerClosedWithoutReply`. This is distinct
from a received LogoutReply and the local close deadline: it does not confirm
server application acceptance or cleanup. Idle, cancelled and preparing camps,
opaque reason codes, out-of-session and other failures retain their error path.
Applications after a terminal control remain unread, including later logout
replies in the same combined datagram (6.695).

The additive `CampStatus::ClosedWithoutReply` instead names the documented local
logout-close deadline, with unchanged timing and local selection/desktop routing.
It does not confirm server logout, cleanup or a reconnect cooldown waiver.
Consumers must handle both local completion destinations and keep their evidence
distinct. Ordinary camp preparation and the explicit ExitAtOnce opt-in still
share the same logout/reply owner. A terminal error outside the documented
peer-close case continues through the session error path.

## Where an approved transfer leads

The server's approval stands, whatever zone and instance it names, as in the
official client (`eqgame.exe` 0x4ab056). EQEmu sends a player who names no
instance to the public one that runs the version of the zone it serves. The next
admission says where the player is.

One answer is read otherwise: an approval of a crossing the player began that
names the zone they are in, with its instance or without one, is how EQEmu
cancels. The player stays, where the official client would leave.

## Quarm death-bind handoff

Quarm's source-defined death-only bind offer produces admission-scoped
`zoning::ZoningAnswer::DeathBind` before the transfer. It carries lifecycle knowledge,
not a death packet: no killer, corpse or kill credit is synthesized. Ordinary
death packets retain their full details. Duplicate bind offers do not repeat
death or departure; dead state survives an approved departure. This
classification is enabled by the Quarm provider, not generic bind offers.

For Quarm only, approval of a solicited pending bind transfer to the exact
current zone reads its documented reply stand-in 185 as that zone. The stand-in
is not stored as the real destination.
