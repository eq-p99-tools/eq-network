# eq-network-transport

SOE reliable-UDP framing and sessions used by EverQuest-compatible login,
world, and zone protocols. It owns sequence handling, acknowledgements,
fragmentation, compression, keyed CRCs, retransmission, and session statistics.

Application opcodes and packet bodies belong in the login and game crates.

## Crate family

| Crate | Role |
| --- | --- |
| [`eq-network`](https://crates.io/crates/eq-network) | High-level client that composes the protocol layers into complete sessions. |
| [`eq-network-transport`](https://crates.io/crates/eq-network-transport) | Reliable UDP framing and transport sessions. |
| [`eq-network-login`](https://crates.io/crates/eq-network-login) | Login, server-list, and world-selection codecs built on the transport crate. |
| [`eq-network-game`](https://crates.io/crates/eq-network-game) | World and zone codecs used by the high-level client. |

## Reassembling a single application

Use `FragmentAssembler::starting_at(first_seq)` if a continuation can arrive
before the header. Supply the expected first reliable sequence from the
transport, and pass only fragments of that application. The default assembler
expects the header first. Both accept reordered continuations within the
forward half of the sequence space. Completion and `reset` clear the expected
sequence. Read the application opcode from the assembled bytes since the
first arrival can be a continuation.

## Testing over a bad connection

`src/bad_link.rs` simulates delay, jitter, loss, duplicates, reordering and
outages from a seed. This crate's `bad_link` tests run two sessions against
each other through it on a clock held by hand, so minutes of retries take no
real time and a seed always gives the same run. A failure prints its seed,
the conditions, and where each side stood; run that seed again, or many more
of them, with:

```console
EQ_BAD_LINK_SEED=17 cargo test -p eq-network-transport bad_link
EQ_BAD_LINK_SEEDS=500 cargo test --release -p eq-network-transport bad_link
```

The `test-link` feature offers the same link to other crates' tests:
`bad_link::Relay` puts it between a client and a server on this computer,
and `modern::Session::serve` plays the server's side. A relay refuses any
server that is not on the loopback, and nothing changes the computer's
network settings.
