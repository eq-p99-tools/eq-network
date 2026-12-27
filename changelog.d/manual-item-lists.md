- Request item list status, choose whether to join and answer presence checks
  on Project 1999. The session keeps typed numbers local. Answer List
  Presence Polls now confirms only plain checks, immediately and locally.
  The option stays off by default.
  - **Breaking:** handle the new `ItemList` variants of `GameCommand`,
    `Message` and `WorldEvent`. Use `Capability::ItemLists` for the dialogs
    and keep `AnsweringListPolls` for the optional confirmations. Use the
    `item_list` codec in place of `list_poll`. Server rules gain `item_lists`.
