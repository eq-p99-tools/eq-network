- A container can be dropped on the ground, empty or full, when it and
  everything in it is positively droppable; a dropped book is offered too.
  `Inventory::cursor_no_drop` tells a no-drop or attuned cursor item
  (`NoDrop::Item`) from one in the container (`NoDrop::Contents`).
  Breaking: `ItemPlacement` gains the public field `no_drop`.
