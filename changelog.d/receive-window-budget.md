- Bound what a server can make a modern session hold in memory. Packets that
  wait for a missing one are kept up to a whole window of the negotiated
  datagram size (1 MiB at the usual 512 bytes) and never past 16 MiB; one that
  does not fit is left for the server to resend. One compressed datagram may
  inflate to 64 KiB, not 16 MiB.
