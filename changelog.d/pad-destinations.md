- Tell the host where the zone's own teleporter pads land: `LineZones` carries
  `pads`, which gives the landing of any line that leads within the current
  zone, so a route can be planned across them.
  - **Breaking:** `ZoningAnswer::LineZones` has the new field `pads`. Hosts
    matching it name the field or end the pattern with `..`.
