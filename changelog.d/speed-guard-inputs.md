- Hold the host's movement reports to what the session itself knows.
  - A carried weight below the weight of the session's own inventory and coins
    is raised to it on every report. Until now this held only while a ground
    drop was pending, and with Titanium's coin and bag rules on every
    generation; it now uses the connected generation's.
  - A jump made within 1500 ms of the last one is refused, the spacing both
    programs keep (`feign::JumpGate::spacing`). A host could start a jump
    inside another and rise without ever touching ground.
  - `movement::{MAX_SAMPLE_INTERVAL, MIN_SAMPLE_INTERVAL, SAMPLE_FRESHNESS,
    FRAME_CAP}` name the guard's limits, so a frontend paces itself by them
    instead of by copies. Their values are unchanged.
