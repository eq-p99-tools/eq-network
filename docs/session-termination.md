# Modern session termination

The modern SOE transport reports explicit peer termination as
`modern::SessionTermination` through its `anyhow::Result` return type.
It ends the transport attempt, discards incomplete fragments, reorder data and
retransmissions, and immediately prevents further application sends and network
I/O. Complete applications already ordered before the terminal control drain
exactly once before its error. A combined suffix after termination is ignored.
An explicit local close still refuses staged applications. A
duplicate cannot replace the first reason. Closing an already terminated session
sends no reply. This is transport evidence, not an acknowledgement or outcome of
a gameplay, creation or deletion request.

`Client::run` emits its ordinary Disconnected status once for that attempt. With
`RunOptions::reconnect` disabled, it returns `RunError::Terminated` with it. With reconnect
enabled, the existing configured delay precedes a fresh login; no terminal
packet shortens it. An opaque disconnect reason or out-of-session reply does not
prove permanent refusal. The existing InvalidCredentials rule still prevents
automatic retries. Cancellation, normal local closing, retry timings and the
legacy EQMac transport retain their existing contracts. The desktop already
disables automatic reconnect. The read-only `Transport::termination()` accessor
lets the zone stop timers, queued commands and automatic replies while draining
the completed prefix. Observer sends still fail; only a failure matching that
latched terminal reason is deferred so remaining observers and applications can
be read. It is recorded as not submitted. Other errors continue to propagate.

The camp feature emits `CampStatus::Camped` only for a received logout reply.
Its existing local close deadline instead emits `ClosedWithoutReply`, keeping
the normal timing and local destination without asserting server cleanup or a
reconnect cooldown waiver. A peer termination before a reply remains an error.

## When the computer loses its network

While a computer is without a network, as when Wi-Fi drops for a moment, its
system refuses to send. Linux says "Network is unreachable" as soon as the
address or the route is gone. Sessions of both kinds count such a datagram as
lost on its way (`send` in `socket.rs`), and the host sees the silence that any
outage brings. The session goes on once the network is back with the same address.
On Linux the same socket simply works again. Windows gives a connected socket up
with its address and refuses for good with "An invalid argument was supplied", so
there it is connected again as soon as the way to the server starts at the same
address as before. A network that stays away ends the session by the limits
every outage has: 180 seconds in an established Titanium zone, 15 sends a second
apart in other modern sessions, and ten sends three seconds apart on Quarm and
TAKP. Any other failure to send ends the session at once. So does a login or a
zone's connection that starts without a network, since `connect` fails there.

This is our choice for Quarm and TAKP: the original Mac transport ends its session
at the first refused send that is not "would block"
([`usend.c` lines 30-54](https://github.com/EQMacEmu/Server/blob/c905527b09e5681e77b209fadaf12531e13e7cde/submodules/rdplib/src/usend.c#L30-L54)
and [`tx.c` lines 1777-1780](https://github.com/EQMacEmu/Server/blob/c905527b09e5681e77b209fadaf12531e13e7cde/submodules/rdplib/src/tx.c#L1777-L1780),
built with `RDPLIB_SOURCE_FAITHFUL`). What Titanium's program does is open.

## Accepted inbound controls

| Control | Established form and checks |
| --- | --- |
| Session disconnect (`0x0005`) | Negotiated CRC/compression framing, a four-byte big-endian connection code matching this session, and optionally a two-byte opaque reason. Only four/six-byte decoded bodies are accepted. |
| Out of session (`0x001d`) | Standalone six-byte datagram: opcode and zero connection code, from the UDP socket's connected peer. It is read before negotiated CRC/compression, which do not apply to this stateless reply. |

Malformed or wrong-code disconnects do not terminate or refresh receive liveness.
Malformed, nonzero-code, encoded and nested out-of-session forms are ignored.
An out-of-session datagram arriving before matching session negotiation does not
establish a session and is ignored. The zero-code reply has no authenticated
current-session identity: it cannot distinguish every stale packet if an endpoint
is reused. No invented request ID or timing heuristic is added to claim that it
can. Peer filtering is the UDP socket's existing endpoint restriction.

## Evidence and remaining limits

The pinned public SOE [connection implementation](https://github.com/EQEmu/EQEmu/blob/4aceae18b94ffaafc08e2b17bc41cd72c77f795d/common/net/reliable_stream_connection.cpp#L295)
sends out-of-session directly from its manager when no connection exists, with
code zero. Its [field serializer](https://github.com/EQEmu/EQEmu/blob/4aceae18b94ffaafc08e2b17bc41cd72c77f795d/common/net/reliable_stream_structs.h#L89)
and [packet writer](https://github.com/EQEmu/EQEmu/blob/4aceae18b94ffaafc08e2b17bc41cd72c77f795d/common/net/packet.h#L56)
produce six serialized bytes. The structure's `size()` constant is not the
serialized field count. The same connection source
[excludes this opcode from negotiated encoding](https://github.com/EQEmu/EQEmu/blob/4aceae18b94ffaafc08e2b17bc41cd72c77f795d/common/net/reliable_stream_connection.cpp#L944).
Native static inspection independently supports the encoding exception,
connection-code comparison and optional disconnect reason. Its optional session
resume branch requires another sender; this remains an open parity requirement.
Recognizing termination and starting a fresh login do not implement native resume.

The public connection implementation dispatches complete reliable applications
through its [application callback](https://github.com/EQEmu/EQEmu/blob/4aceae18b94ffaafc08e2b17bc41cd72c77f795d/common/net/reliable_stream_connection.cpp#L814)
while processing combined parts in order. A later disconnect changes connection
status without withdrawing an already dispatched application. Retaining that
completed prefix lets an actual logout reply reach the camp consumer; a terminal
control without that reply remains transport evidence only. For a matching
peer close after logout submission, see the distinct [camp completion outcomes](api/movement.md#camp-completion-evidence).

Synthetic regressions cover framing variants, malformed/current/wrong codes,
peer filtering, duplicates, complete-prefix delivery, incomplete-work removal,
combined suffix rejection, local close, application send guards, a loopback camp
consumer, retry policy and fresh-attempt reset. Test preparation
does not establish execution or live P99 compatibility. Public P99 loss/refusal
scenarios and additional control layouts remain unverified. No further world
refusal opcode, session-resume sender, private movement/history/system packet or
creation-policy change is enabled by this work.


## Optional live receive clock

`Client::with_transport_freshness` registers an `Arc<dyn Fn(TransportFreshness) + Send + Sync>`
observer. Existing run methods and the fallible `ClientEvent` handler are unchanged.
The synchronous observer must be cheap, nonblocking and never panic; only replace
a latest value in a worker-bound cell. It receives no gameplay events or logs.

`eq_network::client::TransportFreshness` carries `run_id` and `clock`:
`ReceiveClock::Unavailable` or `Active { session_id, received_at: Instant }`.
The timestamp is the real transport owner's last accepted receive processing,
including transport-only traffic, not kernel arrival, a rounded age or server
acceptance of an application command. Modern and legacy retain their existing,
different receive validation semantics. Unknown transports default to no clock;
boxed transports forward the exact optional timestamp.

Only a usable admitted zone exposes a live clock. It retires on a pending transfer,
termination, cancellation and every ordinary zone-owner exit, including event-handler
failure, without calling the failed handler again. Transfer rejection can restore
the same live owner timestamp without a new receive. Recording-only admission stays
unavailable. Notifications follow actual clock/ownership changes, not a timer; no
traffic means no invented refresh. Existing timeouts and status cadence are unchanged.

This is in-process monotonic data, with no new serialized event tag. A consumer must
match the current run/admission and live worker, and read its latest cell outside
the gameplay FIFO. Worker completion/unwind must clear or suppress that cell even
if the observer itself panics; the SDK does not invoke observers while unwinding.
An idle or stalled owner cannot prove wire silence from unprocessed traffic.
