- Keep zone changes on TAKP, and camps on TAKP and Quarm, when the packet
  before the server's closing one is lost or arrives after it. The old
  transport ended the session as soon as it saw the closing packet. That now
  waits its turn like every reliable packet, as in the original client. If
  the rest never comes, the session ends once the server has been silent for
  five seconds.
