- Add Raid Main Assist and Mark NPC delegation with raw received role updates,
  shared eligibility and role reducers, and native leader, roster, expansion and
  effective-rank prerequisites. Unknown eligibility stays blocked and requests
  grant no role. Suppress duplicate queued input while allowing fresh deliberate
  actions after chat-only, absent or unrelated replies. Keep P99 Raid support held.
  - **Breaking:** Add `RaidCommand::Delegate`, `Request::RaidDelegate` and
    `RaidUpdate::{Leadership, Delegation, DelegationExpansion}`. Update exhaustive
    matches in SDK adapters and eq-client's Raid state reducer, renderer controls
    and script command consumers when adopting this API.
