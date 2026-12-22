- Carry twelve more features' commands under one stamp (architecture review
  2026-11-29, D2): merchants, player trade, coins, the bazaar, duels,
  inspection, who, titles and surnames, casting, tradeskill containers,
  poison and the sacrifice and translocate answers. Diagnostic names,
  capabilities, refusals, expiry and wire behaviour are unchanged. Every
  `expires` rule, the four older ones included, now names each command of its
  group, so a new command must choose whether it grows stale.
  - **Breaking:** 40 `GameCommand` variants become twelve groups:
    `Merchant(Stamped<merchant::MerchantCommand>)`,
    `Trade(Stamped<exchange::TradeCommand>)`,
    `Coins(Stamped<money::CoinCommand>)`,
    `Bazaar(Stamped<bazaar::BazaarCommand>)`,
    `Duel(Stamped<confirmations::DuelCommand>)`,
    `Inspect(Stamped<inspection::InspectCommand>)`,
    `Who(Stamped<who::WhoCommand>)`,
    `Name(Stamped<names::NameCommand>)`,
    `Casting(Stamped<spells::CastCommand>)`,
    `Container(Stamped<tradeskills::ContainerCommand>)`,
    `Poison(Stamped<poisons::PoisonCommand>)` and
    `Consent(Stamped<confirmations::ConsentCommand>)`. `docs/api/renamed.md` lists
    each group's sub-commands.
