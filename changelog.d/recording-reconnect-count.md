- A run that can only record a zone (`ConnectionStage::Recording`) now starts
  the reconnect count again once it has stayed for the reconnect delay, as
  `RunOptions::reconnect_attempts` says. It used to end for good after five
  lost connections in all, however far apart.
