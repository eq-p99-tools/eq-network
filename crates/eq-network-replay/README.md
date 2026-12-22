# eq-network-replay

Short, labeled clips cut from packet captures, kept in the repository, and
replayed through eq-network's decoders by `cargo test`.

A capture of a play session is large and full of names. A clip is the few
packets that show one thing, such as a zone change, a bandage or a loot,
labeled for what it shows, so a test (or a person) can go straight to it:

```text
clips/titanium/zoning/felwithe-out.clip       the packets
clips/titanium/zoning/felwithe-out.expected   what the decoders read from them
```

The replay test (`tests/replay.rs`) reads every clip again and fails when
what the decoders read changes. When the change is intended, rewrite the
`.expected` files and review their diff:

```console
BLESS=1 cargo test -p eq-network-replay
```

## Cutting a clip

Captures stay where they were made: they are never committed (the
repository ignores `*.pcap` and `*.pcapng`). The `eq-clip` tool reads one.

```console
cargo run -p eq-network-replay --bin eq-clip -- list capture.pcapng
cargo run -p eq-network-replay --bin eq-clip -- packets capture.pcapng 3
cargo run -p eq-network-replay --bin eq-clip -- cut capture.pcapng 3 \
    --generation titanium \
    --from 812 --to 840 --label zoning/felwithe-out \
    --about "Running out of Felwithe through its zone line." \
    --source "P99 capture 3, zone session 3"
```

`--generation` is what the server speaks. `cut` has no default for it: read as
another generation's, a packet's names would stay in the clip.

`--source` names the capture by a plain number and the session, as in
`P99 capture 2, zone session 2`: no date, clock time, file name or path. Keep
the list of which number is which capture beside the captures, not here.

`list` numbers the capture's SOE sessions and says whether each is a login,
world or zone server's. `packets` shows one line per application packet of a
session with what it reads as, to find the packets worth keeping. `cut`
writes those packets as a clip under `clips/<generation>/<label>.clip`, and
what the decoders read from them beside it.

Every datagram goes through `eq_network_transport::modern::Session`, the
transport the client runs live (behind its `replay` feature): CRCs,
compression, combined datagrams, ordering and fragments are undone exactly as
they are in play, and a datagram the live session would refuse is refused
here too. A capture can hold several datagrams that arrived together as one
record; `eq-clip` takes those apart by their CRCs first. That needs a session
with a CRC, and with a one-byte CRC a damaged record can pass for a joined one.
`list` says what of a session is missing: records it could not read, and
reliable packets it could not read because one before them is not in the
capture. `packets` and `cut` warn about such a session.

## What a clip never holds

- Login sessions: they carry account names and credentials. `cut` refuses
  them.
- The world packet that carries the account's login key (`0x4dd0`).
- Names. Every player in the clip's spawns, player profile (with its group),
  character list, zone changes and chat, and each `--name` given, becomes a
  made-up name of the same length (`Aaaaaa`, `Baaaaa`, ...), in every packet,
  so each field keeps its size and the decoders read the same layout. What is
  left over in a name's field after its end becomes zero.
  `cut` knows where Titanium world and zone packets carry names. It refuses
  every other generation until the scrub learns its packets, and it refuses a
  cut with a name-carrying packet that doesn't read, such as Project 1999's
  while they are still encoded.
- Client packets the scrub doesn't know. Besides chat it takes those listed in
  `CLIENT_PACKETS`, each at its one length, and reads the names that some of
  them carry. A cut with any other stops: use `--server-only`, or add the
  packet once its layout is checked.
- Leftover memory: the original client sends some in packets such as its
  saves. The bytes no layout accounts for, and what follows the end of a chat
  line's texts, become zero, and so does a save's boat name.
- What else a player profile tells of its player: weapon set names, when the
  character was made and last played and for how long, the account's age and
  the player-against-player record all become zero.
- What players say: a player's chat text, every emote's and a guild's message
  of the day become same-length filler, whatever their characters. Another
  packet that shows text loses them too, where it repeats them; a text under
  four bytes only where it stands alone, since it can be part of any word. In a
  packet that shows no text only plain text of four bytes or more goes, and any
  text of eight or more, because anything else could be a number. Chat that
  doesn't read stops the cut.
- Network addresses: a dotted address becomes `127.0.0.1`, padded.
- Item serial numbers: the seventh `|` field of every Titanium item record,
  the server's number for that one item, becomes zeros of the same length.
- Checksums: the first four bytes of a client's Titanium save (`0x1540`,
  `0x736b`) and of a player profile (`0x75df`) become zero.

`eq-clip rescrub <file.clip>...` applies the rules that need no names
(addresses, item serials, checksums, leftover bytes, and what else a profile
tells) to kept clips again, so a new rule reaches old clips.

`cut` prints the names it replaced and every capitalized word still in the
bodies. Read that list before committing the clip: NPC and zone names are
fine to keep, a guild name or anything personal is not (add it with
`--name`).

## Clip format

```text
# comments start with a hash
label: zoning/felwithe-out
about: Running out of Felwithe through its zone line.
generation: titanium
stage: zone
source: P99 capture 3, zone session 3
---
0.000 S 0920 0a0b0c
0.120 C 0d0e -
```

Each packet line gives the seconds since the clip's first packet, the
direction (`S` from the server, `C` from the client), the opcode in hex and
the body in hex (`-` when empty). Only server packets are decoded; the
client's are kept as context.

## Fuzzing

The clips seed the decoder fuzz targets in `fuzz/` (see its README):

```console
cargo run -p eq-network-replay --bin eq-clip -- seeds fuzz/corpus/titanium_zone
```
