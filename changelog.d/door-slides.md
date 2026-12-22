- Slide doors of types 10-12, 16, 17, 20-22, 25-27, 45, 109, 115, 116, 125 and
  150-152 as Titanium does: each type's own distance, speed and axis (program
  read 2026-12-22). `Slide::of` knew only types 15 and 78-81, so a host drew
  the others shut for good and kept its player out.
  - **Breaking:** `doors::titanium::Slide::speed` is replaced by `open_speed`
    and `close_speed`, which differ for types 125 and 150.
