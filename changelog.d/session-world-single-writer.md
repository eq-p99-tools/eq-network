- Make each fact in the zone session's shared state single-writer by type
  (architecture review 2026-11-29, D5). A shared fact is now an owned value
  keyed by its feature's token: only the owning module can write it, what
  it lets other features ask is a named method beside it, and a change that
  spans owners is one of the shared state's own methods. A write from any
  other feature no longer compiles. No behaviour or public API change.
