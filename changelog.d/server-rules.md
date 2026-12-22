- What differs from one server to another has one home,
  `eq_network_game::server_rules`: a file for each server, each rule with what
  it rests on, printed in `docs/api/server-rules.md`. No server is played
  differently for it.
  - `WorldEvent::Entered` says which `Server` the character entered, and
    `Client::server_rules()` answers before connecting.
  - Two rules only a front end acts on are in the list too: `gem_press`, when a
    spell gem may be pressed again, and `held_item_look`, when a moved item is
    drawn in the hand.
  - **Breaking:** `WorldEvent::Entered` has `server` in place of
    `spell_landing_flag`; read `server.rules().spell_landing_flag.value`.
  - **Breaking:** `Client::consider_npcs_by_level`,
    `Client::titanium_chat_link_expansion`, `Client::inventory_move_rules` and
    `Client::spell_table_policy` are gone, for `considers_by_level`,
    `chat_link_growth`, `inventory_moves` and `spell_tables` in
    `Client::server_rules()`.
  - **Breaking:** `ProviderPolicy` is no longer re-exported from
    `eq_network::client`; it is `eq_network_game::spell_tables::ProviderPolicy`.
  - A P99 world is no longer offered, and is refused when it is configured,
    while another server is chosen: it would be played under the wrong rules.
  - Two more rules: `spell_deletion`, and `hungry_at` for the food or drink level at which the
    session eats or drinks by itself. No server's answer changes.
  - P99's `list_polls` and `gem_press` are marked assumed: nothing recorded shows them decided or
    checked there.
