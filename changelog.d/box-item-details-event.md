- **Breaking:** `WorldEvent::ItemDetails` holds a box, so an event takes at most
  168 bytes again instead of 288 and a client's queue of them stays small.
