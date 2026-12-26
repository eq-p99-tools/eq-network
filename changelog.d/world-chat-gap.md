- A chat packet the client cannot read no longer ends a Titanium login while
  the world connection is open. It leaves a gap and a decode error record, as
  it already did in a zone and with the other client generations.
