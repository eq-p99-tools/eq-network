- A turn in place no longer abandons a camp or stands the player. The
  Titanium program's turn keys only rotate a seated player (0x4a2019,
  0x4a2347, no posture call), and its camp ends only when the player stops
  sitting (0x423003) or changes posture (0x483556). Before, holding a turn
  key through /camp sat the player, stood them again, and abandoned the
  camp. A step that goes anywhere still abandons it.
