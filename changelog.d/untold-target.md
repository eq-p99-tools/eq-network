- `TargetCommand::SelectUntold` moves the session's target without telling the
  server, as the Titanium program does when a pet's spell leaves the pet
  targeted (0x41287a) and a potion its drinker (0x412e11). The cast request
  alone names them (0x413689). The checks and the answer are those of `Select`.
