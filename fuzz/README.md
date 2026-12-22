# Fuzzing eq-network's decoders

[cargo-fuzz](https://rust-fuzz.github.io/book/cargo-fuzz.html) targets that
feed malformed packets to the decoders. A server, a proxy or a damaged
datagram must never crash or hang the client: every decoder returns an error
for bytes it cannot read.

| Target           | What it reads |
| ---------------- | ------------- |
| `titanium_zone`  | One zone packet (opcode, then body) through the Titanium decoders, as P99 and `EQEmu` send them, and the chat decoder |
| `titanium_world` | One world packet through the Titanium world decoders |
| `eqmac_zone`     | One zone packet through the `EQMac` decoders (Project Quarm) |
| `transport`      | Datagrams through the reliable transport session the client runs live: combined datagrams, ordering, fragments, compression |
| `login`          | Session responses, combined datagrams, fragments, login requests and results, and the server list, as the login stage and the login proxy read them |

The fuzz crate is not a member of the workspace: running a target needs nightly
Rust and cargo-fuzz. `contrib/check.ps1 -Test` still compiles every target with
stable Rust, so a decoder change can't break them unseen.

```console
cargo install cargo-fuzz
cargo run -p eq-network-replay --bin eq-clip -- seeds fuzz/corpus/titanium_zone
cd fuzz
cargo +nightly fuzz run titanium_zone -a -- -dict=opcodes.dict -max_len=20000
```

`-a` keeps debug assertions, so an arithmetic overflow fails too.
`opcodes.dict` lists every opcode the decoders name, which helps the fuzzer
reach each one. A crash leaves its input under `artifacts/<target>/`;
`cargo +nightly fuzz run <target> artifacts/<target>/<file>` replays it.
Turn each crash into a unit test beside the decoder it broke, with synthetic
bytes, before fixing it.
