- `eq-clip cut` scrubs chat that isn't plain ASCII, clears the leftover memory
  the original client sends in its packets, and takes a client packet only at
  the length whose layout is known.
