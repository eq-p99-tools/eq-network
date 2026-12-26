- A second press of Sneak ends it on TAKP and Quarm. The session refused it as
  "You are already sneaking", so the player went on at the sneaking speed until
  they attacked, cast a spell or left the zone. It now tells the server, as the
  client must there, and the host hears `AppearanceChange::Sneaking(false)`.
  **Breaking:** the new `Request::StopSneaking` needs an arm in an exhaustive
  match; `quarm::stop_sneaking` encodes it.
