- Add explicit selected-member Raid Find PC requests for Titanium EQEmu with
  effective rank, current roster, living same-zone entity and receive-turn
  checks. Expose current-admission incoming geometry without attributing it to
  a request or member. Keep raw coordinate order, reject malformed data, and
  preserve P99 hold and independent local `/find`. No automatic movement or ACK
  is inferred; deployment-specific trader-warp server rules still apply.
  - **Breaking:** Add `RaidCommand::FindPc`, `Request::RaidFindPc`,
    `RaidUpdate::FindPcRank`, `message::Message::FindGeometry` and
    `WorldEvent::FindGeometry`. Update exhaustive SDK adapter and eq-client
    Raid reducer, renderer and script matches when adopting this layer.
