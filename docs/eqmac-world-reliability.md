# EQMac world selection reliability

## Cause and source evidence

The legacy client previously sent its first reliable application at ARQ zero
with `SEQStart`. During selection, that application is the world login. The
world loop continues calling the transport while selection or an unsubmitted
creation form is open; opening or changing that form sends no application.

The inspected Quarm source is SecretsOTheP/EQMacEmu at
[`c2cd2651045ab063b236b08f3a9e83cbf10289e9`](https://github.com/SecretsOTheP/EQMacEmu/tree/c2cd2651045ab063b236b08f3a9e83cbf10289e9):

- [`EQOldPacket::ReturnPacket`, lines 768-782](https://github.com/SecretsOTheP/EQMacEmu/blob/c2cd2651045ab063b236b08f3a9e83cbf10289e9/common/eq_packet.cpp#L768)
  omits ARSP when `CACK.dwARQ` is zero. Its `0xffff` exception does not repair
  idle world login: [`MakeEQPacket`, lines 2292-2305](https://github.com/SecretsOTheP/EQMacEmu/blob/c2cd2651045ab063b236b08f3a9e83cbf10289e9/common/eq_stream.cpp#L2292)
  constructs the pure ACK without setting that opcode.
- [`ProcessPacket`, lines 2002-2014](https://github.com/SecretsOTheP/EQMacEmu/blob/c2cd2651045ab063b236b08f3a9e83cbf10289e9/common/eq_stream.cpp#L2002)
  also drops `SEQStart` when its ARQ equals the expected next value. A new
  stream has last CACK zero, so starting at **one with SEQStart is rejected**.
  Starting at two establishes last CACK one, then accepts and acknowledges two.
- [`IncomingARQ`, lines 1918-1932](https://github.com/SecretsOTheP/EQMacEmu/blob/c2cd2651045ab063b236b08f3a9e83cbf10289e9/common/eq_stream.cpp#L1918)
  records the next reliable request. A later nonzero client request therefore
  permits a cumulative ACK that retires login as well.
- Retrying the original zero-valued sequence-start login resets the server's
  receive origin again. [`HandleSendLoginInfoPacket`, lines 303-326](https://github.com/SecretsOTheP/EQMacEmu/blob/c2cd2651045ab063b236b08f3a9e83cbf10289e9/world/client.cpp#L303)
  then sends world settings, approval, entry, expansions and character list
  again. This explains the repeated bootstrap messages without assuming that
  repeated application opcodes alone establish an ACK defect.

TAKP was compared separately at EQMacEmu/Server
[`e517d0bdbca302d94ff6979cd6c6028ddf2b9a4f`](https://github.com/EQMacEmu/Server/tree/e517d0bdbca302d94ff6979cd6c6028ddf2b9a4f).
That revision uses rdplib, rather than Quarm's old stream implementation.
[`rdp.c`, lines 458-478](https://github.com/EQMacEmu/Server/blob/e517d0bdbca302d94ff6979cd6c6028ddf2b9a4f/submodules/rdplib/src/rdp.c#L458)
requires SYN/sequence-start to establish a connection;
[`rx.c`, lines 371-375](https://github.com/EQMacEmu/Server/blob/e517d0bdbca302d94ff6979cd6c6028ddf2b9a4f/submodules/rdplib/src/rx.c#L371)
derives the receive origin from that first message ID. The nonzero startup
therefore retains the sequence-start flag. Shared ancestry is not evidence
that TAKP has Quarm's omitted-zero-ACK behavior.

These are pinned source findings and synthetic validation. The deployed public
server revision is unknown. Earlier private official-client capture/decompile
notes cover Titanium/P99 and do not prove an EQMac startup value. No live
transport capture is used as a fixture or claimed as packet-level proof here.

## Change and offline coverage

`OldSession` starts outgoing reliable ARQ at two. Incoming ARQ zero remains
valid, including after wraparound. A repeated sequence-start at the same ARQ
does not rewind delivery or clear buffered successors; a distinct sequence-start
still establishes a new origin. New world connections use new sockets/state.
No retry interval, retry budget, selection deadline or creation deadline changes.
Titanium/P99's modern transport is unchanged.

The synthetic world peer models both Quarm startup checks and drives the actual
world loop and UDP transport. Separate initial-selection and camp-return-context
cases each idle for 31 seconds, beyond the existing send retry budget, while
reliable keepalives exercise ACK pumping. They then approve and create a synthetic
cleric, reassemble the 8452-byte request, publish the refreshed list, select the
new character, and accept the zone destination. A third world case uses TAKP's
policy, requires SYN on connection startup, and sends a SYN at a distinct server
origin before the same dwell/creation/handoff flow. It models the inspected
rdplib handshake constraints, not the entire rdplib implementation.
Camp-return coverage starts at
the fresh world stage with the previous character in logging context; it does
not simulate the preceding zone's camp countdown or drive the graphical form.

Transport regressions cover a nonzero sequence-start, server startup at zero
without sequence-start, reordered fragments, duplicate starts, distinct starts,
cumulative/selective ACKs, wraparound, retries without consuming ARQ, and
exhaustion of the unchanged retry budget. Mutation checks restore
startup zero, startup one, and the former duplicate-start handling independently;
the corresponding regression fails for each.

## Lost packets on TAKP

rdplib is a reconstruction of the EQMac and TAKP clients' own transport, with
a [protocol description](https://github.com/solar984/rdp/blob/4de42fed009da7e999326ab27df36185c9b2b562/docs/PROTOCOL.md).
Its source in EQMacEmu/Server at
[`c905527b09e5681e77b209fadaf12531e13e7cde`](https://github.com/EQMacEmu/Server/tree/c905527b09e5681e77b209fadaf12531e13e7cde)
has two rules for what follows a lost packet:

- **Every send has its own packet number, a repeat too.**
  [`rx_validate_seqnum_arrival`, `rx.c` lines 223-260](https://github.com/EQMacEmu/Server/blob/c905527b09e5681e77b209fadaf12531e13e7cde/submodules/rdplib/src/rx.c#L223-L260)
  drops a number it has seen, and one more than 64 behind the newest, before
  it reads the rest. A repeat under its old number never brings back a lost
  acknowledgement. The world hears nothing else from a player who is choosing
  a character, so the session gave up 30 seconds after its last message.
  `OldSession` now numbers each repeat anew. The ARQ stays, and so do the
  retry interval and budget.
- **An acknowledgement after a gap names one packet, not all up to it.**
  [`rx_append_ack`, `rx.c` lines 454-512](https://github.com/EQMacEmu/Server/blob/c905527b09e5681e77b209fadaf12531e13e7cde/submodules/rdplib/src/rx.c#L454-L512)
  sets flag 0x08 in place of 0x04 when the packets it acknowledges begin more
  than eight after the last one without a gap. The number that follows is
  acknowledged itself, and the bit field counts on from it
  ([`tx_record_ack_arrival`, `tx.c` lines 556-572](https://github.com/EQMacEmu/Server/blob/c905527b09e5681e77b209fadaf12531e13e7cde/submodules/rdplib/src/tx.c#L556-L572)).
  `OldSession` had counted that field from packet one, and early in a session
  could take a packet for acknowledged that the server never got.

Quarm's old stream compares the packet number with nothing
([`ProcessPacket`, line 2016](https://github.com/SecretsOTheP/EQMacEmu/blob/c2cd2651045ab063b236b08f3a9e83cbf10289e9/common/eq_stream.cpp#L2016))
and never sends the second form
([`ReturnPacket`, line 752](https://github.com/SecretsOTheP/EQMacEmu/blob/c2cd2651045ab063b236b08f3a9e83cbf10289e9/common/eq_packet.cpp#L752)).

## Live retest still required

Use the single consolidated build after integrating the profile-skills fix:

1. Dwell at Quarm selection for at least 90 seconds; check no disconnect or
   repeated login/bootstrap cycle.
2. Open the actual creation form, select Cleric and edit choices for at least
   90 seconds. Complete the user-authorized creation, confirm the new list and
   enter the character normally.
3. Exercise normal admission and ordinary zone traffic, then normal camp.
   Dwell at returned selection for at least 90 seconds; reopen the form and
   enter normally. Retain clean zone/camp behavior.
4. Check P99 login, selection dwell, admission and normal camp with its unchanged
   modern transport. Separately exercise TAKP startup/dwell when its fixture is
   available; source comparison is not live compatibility validation.

## The server's closing packet

TAKP and Quarm close a session right behind their last message, without
waiting until that is acknowledged. TAKP's world sends the zone's address and
closes
([`Clearance`, lines 1074-1084](https://github.com/EQMacEmu/Server/blob/c905527b09e5681e77b209fadaf12531e13e7cde/world/client.cpp#L1074-L1084)),
and the zones of both answer a camp and close. The closing packet has its
number in the reliable order, after everything sent before it:
[`tx_send_fin`](https://github.com/EQMacEmu/Server/blob/c905527b09e5681e77b209fadaf12531e13e7cde/submodules/rdplib/src/tx.c#L791-L823)
on TAKP, and
[`MakeClosePacket`](https://github.com/SecretsOTheP/EQMacEmu/blob/c2cd2651045ab063b236b08f3a9e83cbf10289e9/common/eq_stream.cpp#L2246-L2258)
on Quarm. Both go on repeating what is missing after it.

`OldSession` had ended the session with the closing packet, whatever was still
on its way. Where the zone's address was lost or slower than the closing
packet, the zone change failed. Now the closing packet waits for everything
before it, as in the original clients: a FIN "is held until every reliable ID
through the FIN is present"
([rdplib's protocol description](https://github.com/solar984/rdp/blob/4de42fed009da7e999326ab27df36185c9b2b562/docs/PROTOCOL.md#receiving-stop-and-fin)).
Until the owner has taken the last message it can still send, so a feature
that answers one of them does not end the session early.

A server that is gone never fills the gap. The session then ends after five
seconds without any datagram. That limit is our choice: Quarm repeats every
450 ms while it closes, and TAKP after a few round trips.
