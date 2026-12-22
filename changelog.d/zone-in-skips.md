- Count the appearance update that gives a Titanium client its own spawn ID at
  every zone-in, and a trade's cancel with no trade open, which `EQEmu` sends at
  every departure, as `Skipped` and not as `Dropped`. Neither loses anything.
