- Take the host's commands at once in a zone instead of at the next packet
  or after up to 50 ms (architecture review 2026-11-29, F1). New:
  `client::Wake`, `client::CommandSender`, `Client::with_wake` and
  `ClientConfig::wake`; `eq_network_transport::Waker`, and
  `Transport::receive_until` and `Transport::waker` with defaults, also on
  `modern::Session` and `legacy::OldSession`. A zone session's connection now
  reads its socket on a thread of its own. A host that passes no wake keeps
  the earlier pacing. See API-CONTRACT.md, "Waking the zone session for a
  command".
