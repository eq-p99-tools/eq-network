- Use `FragmentAssembler::starting_at` with the expected first sequence to
  buffer continuations that arrive before their header. The default assembler
  requires the header first. Old retransmissions no longer reset an assembly.
