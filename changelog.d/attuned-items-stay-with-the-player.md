- An attuned item, an item with a no-drop augment and a bag holding either are
  refused before they go into the trade window with another player, as NO DROP
  items are: `EQEmu` deletes the item with all it holds and disconnects the
  player. An attuneable item counts as attuned as soon as it was put on, which
  `EQEmu` doesn't tell, so it is no longer offered for a ground drop either.
  Breaking: `ItemPlacement` gains the public field `attuneable`.
