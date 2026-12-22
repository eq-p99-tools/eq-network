- `eq-clip cut` scrubs the names in the client's own packets (zone entry, zone
  change, world entry, chat), and refuses a client packet it doesn't know. A
  wrong `--stage` no longer hides a name. It also clears what a player profile
  tells of its player besides names, and leftover bytes after a name.
- The publish workflow says so when a crate was never published, and stops when
  it can't read the published versions.
