# Architecture

How the SDK is put together: the crates, the threads, what happens from login to
play, and where a change belongs. The [README](README.md) says how to use it,
[API-CONTRACT.md](API-CONTRACT.md) what a host may rely on, and
[docs/adding-a-generation.md](docs/adding-a-generation.md) how to add a client
generation or a server type.

## Crates

| Crate | Owns | May depend on |
| --- | --- | --- |
| `eq-network-transport` | The reliable UDP session: framing, sequencing, fragments, compression, checksums, and the socket. Nothing in it knows what a message means. | None of the others |
| `eq-network-login` | Login packets, credential encryption and the server list. | `eq-network-transport` |
| `eq-network-game` | World and zone packets, and the rules that follow from them: layouts, opcodes, validation, chat. Values in, values out; no sockets, threads or session state. | None of the others |
| `eq-network` | The session: what is sent when, what the server's answers mean for the player's state, and the commands and events a host sees. | All three |
| `eq-network-replay` | `eq-clip`, which cuts and scrubs clips from packet captures, and the test that replays them through the decoders. Not published. | `eq-network-transport`, `eq-network-game` |

`fuzz/` holds the fuzz targets, outside the workspace. The library depends on no
engine and no user interface. A host is any program that gives it commands and
takes its events.

## Threads

- **The host's thread.** `Client::run` and `Client::run_with_commands` do not
  return until the run ends. The host picks the thread. Login, world and zone all
  run on it, one after another, and the host's event handler is called on it, so a
  slow handler delays the session.
- **`eq-udp-receive`.** One for each connection the session waits on. It moves
  datagrams from the socket to an inbox, so that a wait can end on a datagram, a
  deadline or the host's `Wake`, whichever is first.
- **`client file checks`.** Reads and hashes installed files when the server asks for
  them, while the session keeps its connection alive.
- **`chat-link`.** The chat server's connection, where the server type opens one. It
  talks to the zone session through two bounded queues, and losing it ends nothing
  else.

Session state belongs to the first thread alone. Commands arrive on an `mpsc`
channel the host owns; events leave through the handler.

## From login to play

`client/session.rs` runs one attempt:

1. **Login** (`session/login.rs`): check the account, then take the configured world or
   let the player choose from the list.
2. **World** (`session/world.rs`): validate the client, list, create or delete
   characters, enter one, and take the address of its zone.
3. **Zone** (`session/zone.rs`): the handshake (`session/admission.rs`), then play until
   the zone session ends.

How the zone session ends says what follows. The server hands the character to the
next zone directly or by way of the world, the player camps to the character list, or
the host stops the run. A `CharacterSession` keeps what outlives a zone, such as the
chat link and the server filters.

An error ends the attempt. `Client::run_inner` in `client.rs` then starts a fresh
login if the host asked for reconnects, never after rejected credentials, and tells
the host about each command it dropped.

## Inside a zone

The loop in `session/zone.rs` takes turns. Each turn it:

1. runs the features' timers;
2. takes up to 64 commands from the host, refuses those the player's state does not
   allow, and gives each of the rest to the one feature that owns it;
3. waits for a packet, the host's wake or the end of the turn;
4. decodes the packet into messages and lets every feature hear each one, then sends
   the host the events.

These are the types it is built from:

- **`Feature`** (`session/feature.rs`) is one part of the game, such as doors, looting
  or pets. It hears messages, carries out the commands it owns, runs its timers, and
  names the `Capability` values it offers.
- **`World`** (same file) is the state the features share. Each value has one writer:
  an `Owned<T, Owner>` can only be written with its owner's token, so a write from
  another module does not compile.
- **`Resource`** (`session/actions.rs`) is what an action in flight holds. A command
  that needs something held is refused with the reason.
- **`Out`** carries the way out: the connection, the event log and the generation's
  packets.

Decoders never guess. A message that cannot be read, that no table lists, or that
nothing took is told to the host as a `ClientEvent::Gap` (`client/gaps.rs`); the
[kinds of gap](docs/api/world.md#server-message-gaps) say which. `session/coverage/`
has one table for each generation, with a row for every message its servers are known
to send and what the session does with it. A test holds the tables to the decoders.

## Generations and server types

Four kinds of difference have four places:

- **`GameDialect`** and **`Wire`** (`session/wire.rs`): what the player's client program
  does. Titanium for P99 and stock EQEmu, EQMac for Quarm and TAKP. Packet layouts,
  opcodes and the program's own limits. RoF2 is a third, unfinished one: its code is
  behind the `rof2` build feature, off by default, and no session starts with it
  ([RoF2 status](docs/adding-a-generation.md#rof2-status-placeholder)).
- **`ServerRules`** (`server_rules` in `eq-network-game`): how one server behaves where
  servers differ. One file for each server answers every rule and says what the answer
  rests on, and [docs/api/server-rules.md](docs/api/server-rules.md) prints them.
- **`ServerType`** (`session/servers.rs`): which features one server offers. A default of
  "none" means the server type does not have the feature.
- **`Feature`**: how a part of the game works, the same for every server type that
  offers it. A feature takes its rules when the server type builds it, so a new rule that
  differs by server goes in `ServerRules` and not in a check inside the feature.

The [README's table](README.md#server-types) lists every capability by server type,
and `session/zone/readme_tests.rs` fails when it differs from the code.

## Where a change goes

| Change | Place |
| --- | --- |
| A packet's layout or a value's valid range | `eq-network-game`, in the module for that part of the game |
| Retransmission, ordering, compression | `eq-network-transport` |
| When something is sent, or what an answer changes | The feature in `eq-network/src/client/session/` |
| How a server behaves where servers differ | A rule in `eq-network-game/src/server_rules.rs`, answered in every server's file |
| Offering a feature on a server type | That type's method in `session/servers.rs`, and the README's row |
| A fact two features need | A field in `World`, with one owner |
| A new command or event | `eq-network-game`, a page in [docs/api](docs/api), and a fragment in [changelog.d](changelog.d/README.md) |
