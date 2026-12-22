- Answer each login, world and zone-entry message in its own phase only, so a
  repeated, early or late one is left unread instead of sending the client's
  part again. A Titanium zone entry can no longer finish on two early object
  messages without the player's profile.
- Tell every command dropped at world or character selection as
  `ClientEvent::CommandDropped`. Only a dropped `Move` got an answer before.
