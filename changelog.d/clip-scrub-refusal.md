- `eq-clip cut` refuses what it can't scrub: a clip of any generation but
  Titanium, whose spawn and character list names it doesn't know how to find,
  and a clip with a spawn or character list packet that doesn't read. It used
  to write both with the player names still in them. The replay test holds
  every kept clip to the same rule.
