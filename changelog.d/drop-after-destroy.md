- Let an item that reaches the cursor after a destroyed one be dropped on the
  ground, once the destroy has settled. `Inventory::plan_ground_drop` refused
  every later cursor item until a move or a snapshot named it. An item the
  server sends back to refuse a destroy can be dropped again too.
