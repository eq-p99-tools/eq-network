- Offer AA requests, the Bazaar search and ground drops on every stock EQEmu
  session, and AAs on every TAKP session. They were offered only with
  `ClientConfig::local_only`. That setting now limits addresses, and what it
  still allows is what could harm another's server: task requests, which can
  crash a stock EQEmu zone, and `TargetCommand::DepopLocalNpc`.
