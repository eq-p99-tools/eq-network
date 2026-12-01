- Finish F4 of the 2026-11-29 architecture review: `Client::run` and
  `Client::run_with_commands` return `client::RunError` instead of an
  `anyhow` error to downcast. A host matches on `Login`, `PlayerAdmission`,
  `Handler` (its own event handler's error, handed back), `Terminated` (the
  server's `SessionTermination`) and `Failed`; each variant's words are the
  ones the old error printed. Hosts that used `downcast_ref::<LoginError>()`
  or `<PlayerAdmissionError>()` on the result must match instead. The login
  reply's reader returns a refused account as a value, which removes the
  last downcast for a refusal inside the session.
