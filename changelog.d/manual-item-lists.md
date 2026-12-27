- Request item list status, choose whether to join and answer presence checks
  by hand on Project 1999. The session keeps typed numbers local.
  - **Breaking:** remove `ClientConfig::answer_list_polls` and
    `SettingCommand::ListPolls`. Replace `AnsweringListPolls` with
    `Capability::ItemLists`, `ServerRules::list_polls` with `item_lists` and
    the `list_poll` codec with `item_list`. Handle the new `ItemList` variants
    of `GameCommand`, `Message` and `WorldEvent`. Keep each prompt and its ID
    until the player finishes it, a newer prompt replaces it or the zone
    admission ends.
