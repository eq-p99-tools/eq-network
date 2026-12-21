- Test sessions over a simulated bad connection: delay, jitter, loss,
  duplicates, reordering and outages from a seed, for both client
  generations' transports, plus a login and a zone stay through a lossy relay
  on this computer. The transport crate's new `test-link` feature, off by
  default, offers the link (`bad_link`) and a server's side of a session
  (`modern::Session::serve`) to other crates' tests.
