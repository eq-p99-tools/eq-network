- Fix movement freezing after a run speed change mid-session (Spirit of Wolf,
  snare, bard songs, root and its end): every ground frame after the change was
  refused, so the player snapped back until a relog. A ground frame across the
  change is now measured as the ordinary request path measures it, each grant
  over its own span, and its velocity is capped by the grant in force when the
  frame was made (rooted, none). Nothing earns more than its own speed allows.
