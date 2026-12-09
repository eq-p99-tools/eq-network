### Fixed

- `/camp` typed while a turn key is held no longer waits for the turn to end before the camp goes out and its countdown starts. The Titanium client sends a camp whatever the player is doing (0x49dda6) and a turn never ends one; a camp still waits for travel to stop.
